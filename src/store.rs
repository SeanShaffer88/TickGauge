//! Local artifact store: structured JSON run records plus a baseline pointer.
//! Everything lives under a `.buildbench` directory (portable, zero telemetry).
//!
//! Store rules:
//! - Saves are atomic: write a temp file in the same directory, then rename.
//! - A save never overwrites an existing run. Run ids carry a time stamp,
//!   the process id, a counter, and a sub-second part, so two runs in the
//!   same second still get distinct ids.
//! - Every id that reaches the file system passes a guard. An id with a
//!   path separator or a parent step is refused, so file access stays
//!   inside the run store.
//! - Records never hold secret values. Env values are dropped and
//!   secret-shaped arguments are masked at record creation and again
//!   on export (see [`redact_record`]).

use crate::profiler::{Metrics, RunConfig};
use crate::util::{git_commit, hardware_label, rfc3339_now};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Marker that stands in for a masked value in a saved record.
pub const REDACTED: &str = "<redacted>";

static ID_COUNTER: AtomicU64 = AtomicU64::new(0);

/// True when a name marks a value as secret-bearing. The check is a
/// plain word match on the upper-case name.
fn is_secret_name(name: &str) -> bool {
    let up = name.to_ascii_uppercase().replace('-', "_");
    [
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "API_KEY",
        "APIKEY",
        "PRIVATE_KEY",
        "ACCESS_KEY",
        "AUTH",
    ]
    .iter()
    .any(|w| up.contains(w))
}

/// Mask secret-shaped arguments in an argv list. The command shape
/// stays useful: program names, flags, and plain values stay as they
/// are. A `KEY=value` part with a secret key keeps the key and masks
/// the value. An argument right after a secret-named flag is masked.
pub fn redact_command(argv: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(argv.len());
    let mut mask_next = false;
    for arg in argv {
        if mask_next {
            out.push(REDACTED.to_string());
            mask_next = false;
            continue;
        }
        if let Some((key, _value)) = arg.split_once('=') {
            if is_secret_name(key) {
                out.push(format!("{key}={REDACTED}"));
                continue;
            }
        }
        if arg.starts_with('-') && is_secret_name(arg) {
            mask_next = true;
        }
        out.push(arg.clone());
    }
    out
}

/// Drop env values from a config copy. Keys stay, so a record still
/// shows which variables were set. Values never reach the disk.
pub fn redact_config(cfg: &RunConfig) -> RunConfig {
    let mut clean = cfg.clone();
    clean.command = redact_command(&cfg.command);
    clean.env = cfg
        .env
        .iter()
        .map(|(k, _)| (k.clone(), REDACTED.to_string()))
        .collect();
    clean
}

/// Return a copy of a record with all secret-shaped data masked. Used
/// at creation and again on export, so old records that were saved
/// before this rule also export clean.
pub fn redact_record(rec: &RunRecord) -> RunRecord {
    let mut clean = rec.clone();
    clean.command = redact_command(&rec.command);
    clean.config = redact_config(&rec.config);
    clean
}

/// True when a run may serve as a baseline: it finished on time and
/// exited with code 0. A failed or timed-out run is diagnostics only.
pub fn run_is_clean(rec: &RunRecord) -> bool {
    !rec.timed_out && rec.exit_code == Some(0)
}

/// A saved benchmark run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecord {
    pub id: String,
    pub tag: String,
    pub created_at: String,
    pub git_commit: Option<String>,
    pub hardware: String,
    pub profile: String,
    pub command: Vec<String>,
    pub config: RunConfig,
    pub metrics: Metrics,
    pub timed_out: bool,
    pub exit_code: Option<i32>,
}

impl RunRecord {
    pub fn new(
        tag: &str,
        profile: &str,
        command: Vec<String>,
        config: RunConfig,
        metrics: Metrics,
        timed_out: bool,
        exit_code: Option<i32>,
        cwd: &Path,
    ) -> Self {
        let now = std::time::SystemTime::now();
        let stamp = crate::util::rfc3339(now).replace([':', '-'], "");
        let sub = now
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let seq = ID_COUNTER.fetch_add(1, Ordering::SeqCst);
        let safe_tag: String = tag
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        // Stamp + pid + counter + sub-second part: ids stay unique
        // even for two runs with the same tag in the same second.
        let unique = format!("{}-{}-{:09}", std::process::id(), seq, sub);
        let id = if safe_tag.is_empty() {
            format!("{stamp}_{unique}")
        } else {
            format!("{stamp}_{safe_tag}_{unique}")
        };
        let clean_config = redact_config(&config);
        Self {
            id,
            tag: tag.to_string(),
            created_at: rfc3339_now(),
            git_commit: git_commit(cwd),
            hardware: hardware_label(),
            profile: profile.to_string(),
            command: redact_command(&command),
            config: clean_config,
            metrics,
            timed_out,
            exit_code,
        }
    }
}

/// Guard for any id or name that becomes a file name inside the store.
/// Only plain file-name characters pass. Separators, parent steps, and
/// empty names are refused.
pub fn validate_store_id(id: &str) -> io::Result<()> {
    let bad = id.is_empty()
        || id == "."
        || id == ".."
        || id.contains('/')
        || id.contains('\\')
        || id.contains("..")
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.');
    if bad {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid run id '{id}': ids are plain file names inside the run store"),
        ));
    }
    Ok(())
}

/// Write `text` to `path` in one atomic step: write a temp file in the
/// same directory, flush it, then rename it over the target. When
/// `overwrite` is false and the target exists, the write fails and the
/// old file stays as it is.
fn atomic_write(path: &Path, text: &str, overwrite: bool) -> io::Result<()> {
    if !overwrite && path.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} already exists; refusing to overwrite", path.display()),
        ));
    }
    let dir = path.parent().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "path has no parent directory")
    })?;
    let seq = ID_COUNTER.fetch_add(1, Ordering::SeqCst);
    let tmp = dir.join(format!(
        ".tmp-{}-{}-{}",
        std::process::id(),
        seq,
        path.file_name().and_then(|n| n.to_str()).unwrap_or("out")
    ));
    {
        use std::io::Write;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
    }
    if overwrite {
        fs::rename(&tmp, path)?;
    } else {
        // Link-then-remove is a no-overwrite rename on one file system:
        // the link fails when the target already exists.
        match fs::hard_link(&tmp, path) {
            Ok(()) => {
                let _ = fs::remove_file(&tmp);
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                return Err(e);
            }
        }
    }
    Ok(())
}

/// Filesystem-backed store rooted at a directory (default `./.buildbench`).
pub struct Store {
    pub root: PathBuf,
}

impl Store {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn discover(start: &Path) -> Self {
        Self::new(start.join(".buildbench"))
    }

    pub fn runs_dir(&self) -> PathBuf {
        self.root.join("runs")
    }

    fn baseline_file(&self) -> PathBuf {
        self.root.join("baseline.json")
    }

    fn ensure(&self) -> io::Result<()> {
        fs::create_dir_all(self.runs_dir())
    }

    fn run_path(&self, id: &str) -> io::Result<PathBuf> {
        validate_store_id(id)?;
        let path = self.runs_dir().join(format!("{id}.json"));
        // Belt and braces: the joined path must stay in the runs dir.
        if path.parent() != Some(self.runs_dir().as_path()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "run path escapes the run store",
            ));
        }
        Ok(path)
    }

    /// Persist a run record as `runs/<id>.json`; returns the record id.
    /// The write is atomic and never overwrites an existing run.
    pub fn save_run(&self, rec: &RunRecord) -> io::Result<String> {
        self.ensure()?;
        let path = self.run_path(&rec.id)?;
        let clean = redact_record(rec);
        let json = serde_json::to_string_pretty(&clean)
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        atomic_write(&path, &json, false)?;
        Ok(rec.id.clone())
    }

    pub fn load_run(&self, id: &str) -> io::Result<RunRecord> {
        let path = self.run_path(id)?;
        let text = fs::read_to_string(path)?;
        serde_json::from_str(&text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    /// List saved runs, newest first.
    pub fn list_runs(&self) -> io::Result<Vec<RunRecord>> {
        let mut out = Vec::new();
        let dir = self.runs_dir();
        if dir.exists() {
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().into_owned();
                // Skip temp files left by an interrupted atomic write.
                if name.starts_with(".tmp-") {
                    continue;
                }
                if entry
                    .path()
                    .extension()
                    .map(|e| e == "json")
                    .unwrap_or(false)
                {
                    if let Ok(text) = fs::read_to_string(entry.path()) {
                        if let Ok(rec) = serde_json::from_str::<RunRecord>(&text) {
                            out.push(rec);
                        }
                    }
                }
            }
        }
        out.sort_by(|a, b| b.id.cmp(&a.id));
        Ok(out)
    }

    /// Point the baseline at a saved run. A failed or timed-out run is
    /// refused: it may be saved as diagnostics, never as a baseline.
    pub fn set_baseline(&self, id: &str) -> io::Result<()> {
        self.ensure()?;
        let rec = self.load_run(id)?;
        if !run_is_clean(&rec) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "run {} cannot be a baseline: it {} — a baseline must finish on time with exit code 0",
                    rec.id,
                    if rec.timed_out { "timed out" } else { "did not exit with code 0" }
                ),
            ));
        }
        let json = serde_json::to_string_pretty(&serde_json::json!({
            "run_id": rec.id,
            "tag": rec.tag,
            "created_at": rec.created_at,
            "set_at": rfc3339_now(),
        }))
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        atomic_write(&self.baseline_file(), &json, true)
    }

    pub fn baseline_id(&self) -> io::Result<Option<String>> {
        let path = self.baseline_file();
        if !path.exists() {
            return Ok(None);
        }
        let text = fs::read_to_string(path)?;
        let v: serde_json::Value = serde_json::from_str(&text)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        Ok(v.get("run_id")
            .and_then(|s| s.as_str())
            .map(|s| s.to_string()))
    }

    pub fn clear_baseline(&self) -> io::Result<()> {
        let path = self.baseline_file();
        if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_store() -> Store {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("buildbench-test-{}-{nanos}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Store::new(dir)
    }

    fn sample_record(tag: &str) -> RunRecord {
        let cwd = std::env::current_dir().unwrap();
        RunRecord::new(
            tag,
            "default",
            vec!["./app".to_string()],
            RunConfig::default(),
            Metrics::default(),
            false,
            Some(0),
            &cwd,
        )
    }

    #[test]
    fn save_load_list_roundtrip() {
        let store = tmp_store();
        let rec = sample_record("v1");
        let id = store.save_run(&rec).unwrap();
        assert!(id.contains("v1"));
        let loaded = store.load_run(&id).unwrap();
        assert_eq!(loaded.tag, "v1");
        assert_eq!(loaded.command, vec!["./app".to_string()]);
        let all = store.list_runs().unwrap();
        assert_eq!(all.len(), 1);
        let _ = fs::remove_dir_all(&store.root);
    }

    #[test]
    fn baseline_set_get_clear() {
        let store = tmp_store();
        let rec = sample_record("base");
        let id = store.save_run(&rec).unwrap();
        assert!(store.baseline_id().unwrap().is_none());
        store.set_baseline(&id).unwrap();
        assert_eq!(store.baseline_id().unwrap(), Some(id.clone()));
        store.clear_baseline().unwrap();
        assert!(store.baseline_id().unwrap().is_none());
        let _ = fs::remove_dir_all(&store.root);
    }

    #[test]
    fn run_id_sanitizes_tag() {
        let rec = sample_record("release/v2 beta");
        assert!(rec.id.contains("release_v2_beta"));
        assert!(!rec.id.contains('/'));
    }

    #[test]
    fn same_second_ids_do_not_collide() {
        let a = sample_record("dup");
        let b = sample_record("dup");
        assert_ne!(a.id, b.id);
        let store = tmp_store();
        store.save_run(&a).unwrap();
        store.save_run(&b).unwrap();
        assert_eq!(store.list_runs().unwrap().len(), 2);
        let _ = fs::remove_dir_all(&store.root);
    }

    #[test]
    fn save_run_refuses_to_overwrite() {
        let store = tmp_store();
        let rec = sample_record("once");
        store.save_run(&rec).unwrap();
        let again = store.save_run(&rec);
        assert!(again.is_err());
        let _ = fs::remove_dir_all(&store.root);
    }

    #[test]
    fn save_is_atomic_and_leaves_no_temp_files() {
        let store = tmp_store();
        let rec = sample_record("atomic");
        store.save_run(&rec).unwrap();
        let names: Vec<String> = fs::read_dir(store.runs_dir())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|n| !n.starts_with(".tmp-")));
        assert_eq!(names.len(), 1);
        // The saved file is complete JSON, not a torn write.
        let text = fs::read_to_string(store.runs_dir().join(format!("{}.json", rec.id))).unwrap();
        let _: RunRecord = serde_json::from_str(&text).unwrap();
        let _ = fs::remove_dir_all(&store.root);
    }

    #[test]
    fn load_run_rejects_path_traversal() {
        let store = tmp_store();
        for bad in ["../secret", "..\\secret", "a/b", "", "..", "/etc/passwd"] {
            assert!(store.load_run(bad).is_err(), "id {bad:?} must be refused");
        }
        let _ = fs::remove_dir_all(&store.root);
    }

    #[test]
    fn failed_or_timed_out_run_cannot_be_baseline() {
        let store = tmp_store();
        let cwd = std::env::current_dir().unwrap();
        let timed = RunRecord::new(
            "slow",
            "default",
            vec!["x".into()],
            RunConfig::default(),
            Metrics::default(),
            true,
            None,
            &cwd,
        );
        let id = store.save_run(&timed).unwrap();
        assert!(store.set_baseline(&id).is_err());
        let failed = RunRecord::new(
            "bad",
            "default",
            vec!["x".into()],
            RunConfig::default(),
            Metrics::default(),
            false,
            Some(3),
            &cwd,
        );
        let id2 = store.save_run(&failed).unwrap();
        assert!(store.set_baseline(&id2).is_err());
        assert!(store.baseline_id().unwrap().is_none());
        let _ = fs::remove_dir_all(&store.root);
    }

    #[test]
    fn secrets_are_not_saved() {
        let store = tmp_store();
        let cwd = std::env::current_dir().unwrap();
        let cfg = RunConfig {
            command: vec![
                "./app".into(),
                "--api-key".into(),
                "hunter2".into(),
                "API_TOKEN=abc123".into(),
            ],
            env: vec![
                ("MODE".into(), "release".into()),
                ("MY_SECRET".into(), "shhh".into()),
            ],
            ..Default::default()
        };
        let rec = RunRecord::new(
            "sec",
            "default",
            cfg.command.clone(),
            cfg,
            Metrics::default(),
            false,
            Some(0),
            &cwd,
        );
        let id = store.save_run(&rec).unwrap();
        let text = fs::read_to_string(store.runs_dir().join(format!("{id}.json"))).unwrap();
        assert!(!text.contains("hunter2"), "flag value leaked: {text}");
        assert!(!text.contains("abc123"), "KEY=value leaked: {text}");
        assert!(!text.contains("shhh"), "env value leaked: {text}");
        assert!(!text.contains("release"), "env value leaked: {text}");
        assert!(text.contains("MODE"), "env key should stay visible");
        let _ = fs::remove_dir_all(&store.root);
    }

    #[test]
    fn old_record_still_loads() {
        // A record in the shape releases before this change wrote:
        // numeric metric fields, full env values, second-resolution id.
        let store = tmp_store();
        store.ensure().unwrap();
        let old = r#"{
            "id": "20251206T000000Z_legacy",
            "tag": "legacy",
            "created_at": "2025-12-06T00:00:00Z",
            "git_commit": null,
            "hardware": "old-cpu",
            "profile": "default",
            "command": ["./app"],
            "config": {"command": ["./app"], "working_dir": null,
                "env": [["MODE", "release"]], "timeout_secs": null,
                "sample_interval_ms": 100, "frame_log": null,
                "frames_from_stdout": false, "spike_ms": null},
            "metrics": {"wall_time_ms": 42.0, "cpu_time_ms": 10.0, "cpu_percent": 20.0,
                "peak_working_set_bytes": 1000, "avg_working_set_bytes": 900,
                "peak_private_bytes": 800, "avg_private_bytes": 700,
                "sample_count": 3, "frame": null},
            "timed_out": false,
            "exit_code": 0
        }"#;
        fs::write(store.runs_dir().join("20251206T000000Z_legacy.json"), old).unwrap();
        let loaded = store.load_run("20251206T000000Z_legacy").unwrap();
        assert_eq!(loaded.tag, "legacy");
        assert_eq!(loaded.metrics.cpu_time_ms, Some(10.0));
        assert_eq!(loaded.metrics.peak_working_set_bytes, Some(1000));
        let _ = fs::remove_dir_all(&store.root);
    }
}
