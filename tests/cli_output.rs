use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("tickgauge-json-{}-{nanos}", std::process::id(),));
        std::fs::create_dir(&root).unwrap();
        Self(root)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run_cli(store: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_buildbench"))
        .arg("--store")
        .arg(store)
        .args(args)
        .output()
        .unwrap()
}

fn document(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "expected exactly one JSON value, got {e}: {}",
            String::from_utf8_lossy(&output.stdout)
        )
    })
}

#[test]
fn run_json_has_one_document_and_report_accepts_its_full_id() {
    let scratch = Scratch::new();
    let store = &scratch.0;
    let executable = env!("CARGO_BIN_EXE_buildbench");
    let baseline = run_cli(
        store,
        &[
            "run",
            "--tag",
            "base",
            "--baseline",
            "--json",
            "--",
            executable,
            "--version",
        ],
    );
    assert!(baseline.status.success(), "{:?}", baseline);
    let before = document(&baseline);
    let baseline_id = before["id"].as_str().unwrap();
    assert!(before.get("comparison").is_none());

    let candidate = run_cli(
        store,
        &[
            "run",
            "--tag",
            "candidate",
            "--json",
            "--",
            executable,
            "--version",
        ],
    );
    let after = document(&candidate);
    let candidate_id = after["id"].as_str().unwrap();
    assert_eq!(after["comparison"]["baseline_id"], baseline_id);
    assert_eq!(after["comparison"]["candidate_id"], candidate_id);
    assert_ne!(baseline_id, candidate_id);

    let report = run_cli(store, &["report", candidate_id, "--json"]);
    assert!(report.status.success(), "{:?}", report);
    assert_eq!(document(&report)["id"], candidate_id);

    let alias = run_cli(store, &["report", "candidate", "--json"]);
    assert!(alias.status.success(), "{:?}", alias);
    assert_eq!(document(&alias), document(&report));
}
