//! Local artifact store: structured JSON run records plus a baseline pointer.
//! Everything lives under a `.buildbench` directory (portable, zero telemetry).

use crate::profiler::{Metrics, RunConfig};
use crate::util::{git_commit, hardware_label, rfc3339_now};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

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
    pub fn new(tag: &str, profile: &str, command: Vec<String>, config: RunConfig, metrics: Metrics, timed_out: bool, exit_code: Option<i32>, cwd: &Path) -> Self {
        let stamp = rfc3339_now().replace([':', '-'], "");
        let safe_tag: String = tag
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '_' })
            .collect();
        let id = if safe_tag.is_empty() {
            stamp
        } else {
            format!("{stamp}_{safe_tag}")
        };
        Self {
            id,
            tag: tag.to_string(),
            created_at: rfc3339_now(),
            git_commit: git_commit(cwd),
            hardware: hardware_label(),
            profile: profile.to_string(),
            command,
            config,
            metrics,
            timed_out,
            exit_code,
        }
    }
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

    /// Persist a run record as `runs/<id>.json`; returns the record id.
    pub fn save_run(&self, rec: &RunRecord) -> io::Result<String> {
        self.ensure()?;
        let path = self.runs_dir().join(format!("{}.json", rec.id));
        let json = serde_json::to_string_pretty(rec)
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        fs::write(path, json)?;
        Ok(rec.id.clone())
    }

    pub fn load_run(&self, id: &str) -> io::Result<RunRecord> {
        let path = self.runs_dir().join(format!("{id}.json"));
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
                if entry.path().extension().map(|e| e == "json").unwrap_or(false) {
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

    pub fn set_baseline(&self, id: &str) -> io::Result<()> {
        self.ensure()?;
        let rec = self.load_run(id)?;
        let json = serde_json::to_string_pretty(&serde_json::json!({
            "run_id": rec.id,
            "tag": rec.tag,
            "created_at": rec.created_at,
            "set_at": rfc3339_now(),
        })).map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        fs::write(self.baseline_file(), json)
    }

    pub fn baseline_id(&self) -> io::Result<Option<String>> {
        let path = self.baseline_file();
        if !path.exists() {
            return Ok(None);
        }
        let text = fs::read_to_string(path)?;
        let v: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        Ok(v.get("run_id").and_then(|s| s.as_str()).map(|s| s.to_string()))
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
        let dir = std::env::temp_dir().join(format!("buildbench-test-{}-{nanos}", std::process::id()));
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
}
