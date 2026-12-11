//! End-to-end tests that drive the real CLI binary, the same entry
//! point a user or a CI job runs. Unix-only: the fixtures use `sh`.
#![cfg(all(unix, not(target_os = "macos")))]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn tmp_dir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "tickgauge-cli-{tag}-{}-{nanos}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn cli(store: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_buildbench"));
    cmd.arg("--store").arg(store).args(args);
    cmd.output().unwrap()
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn sleep_run_args(tag: &str) -> Vec<&str> {
    vec![
        "run",
        "--tag",
        tag,
        "--sample-interval-ms",
        "20",
        "--",
        "sh",
        "-c",
        "sleep 0.3",
    ]
}

#[test]
fn cli_run_baseline_compare_and_report_flow() {
    let dir = tmp_dir("flow");
    let store = dir.join("store");

    // Baseline run through the real binary.
    let mut args = sleep_run_args("v1");
    args.insert(3, "--baseline");
    args.insert(4, "--json");
    let out = cli(&store, &args);
    assert!(
        out.status.success(),
        "baseline run failed: {}",
        stdout(&out)
    );
    let baseline_text = std::fs::read_to_string(store.join("baseline.json")).unwrap();
    assert!(baseline_text.contains("v1"));

    // Candidate run with a huge threshold, so the verdict rests on
    // the comparison state, not on timing noise on a shared machine.
    let out = cli(
        &store,
        &[
            "run",
            "--tag",
            "v2",
            "--sample-interval-ms",
            "20",
            "--threshold-pct",
            "100000",
            "--json",
            "--",
            "sh",
            "-c",
            "sleep 0.3",
        ],
    );
    assert!(
        out.status.success(),
        "candidate run failed: {}",
        stdout(&out)
    );
    let text = stdout(&out);
    assert!(
        text.contains("\"tool\": \"tickgauge\""),
        "comparison JSON must name TickGauge: {text}"
    );
    assert!(
        text.contains("\"status\": \"pass\""),
        "comparison must pass: {text}"
    );
    assert!(
        text.contains("\"zero_baseline\""),
        "rows must carry the zero-baseline label: {text}"
    );

    // Explicit compare through the binary.
    let out = cli(
        &store,
        &[
            "compare",
            "v2",
            "--against",
            "v1",
            "--threshold-pct",
            "100000",
            "--json",
        ],
    );
    assert!(out.status.success(), "compare failed: {}", stdout(&out));
    assert!(stdout(&out).contains("\"status\": \"pass\""));

    // Report and runs list work.
    let out = cli(&store, &["report", "v1", "--json"]);
    assert!(out.status.success());
    let out = cli(&store, &["runs"]);
    assert!(out.status.success());
    assert!(stdout(&out).contains("v1"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_timed_out_run_never_becomes_baseline() {
    let dir = tmp_dir("timeout");
    let store = dir.join("store");

    let mut args = sleep_run_args("good");
    args.insert(3, "--baseline");
    let out = cli(&store, &args);
    assert!(out.status.success(), "{}", stdout(&out));
    let before = std::fs::read_to_string(store.join("baseline.json")).unwrap();

    let out = cli(
        &store,
        &[
            "run",
            "--tag",
            "slow",
            "--baseline",
            "--timeout",
            "1",
            "--",
            "sh",
            "-c",
            "sleep 5",
        ],
    );
    assert!(!out.status.success(), "a timed-out run must not exit clean");
    let after = std::fs::read_to_string(store.join("baseline.json")).unwrap();
    assert_eq!(before, after, "the timed-out run replaced the baseline");
    // The run itself is still saved as diagnostics.
    let out = cli(&store, &["runs"]);
    assert!(stdout(&out).contains("slow"));

    // Setting it as baseline by hand is refused too.
    let out = cli(&store, &["baseline", "set", "slow"]);
    assert!(
        !out.status.success(),
        "baseline set accepted a timed-out run"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_rejects_path_traversal_ids() {
    let dir = tmp_dir("traversal");
    let store = dir.join("store");
    let mut args = sleep_run_args("v1");
    args.insert(3, "--baseline");
    let out = cli(&store, &args);
    assert!(out.status.success());
    for bad in ["../baseline", "..\\..\\secret", "/etc/passwd"] {
        let out = cli(&store, &["report", bad]);
        assert!(!out.status.success(), "id {bad:?} was accepted");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_never_saves_env_secrets() {
    let dir = tmp_dir("secrets");
    let store = dir.join("store");
    let out = cli(
        &store,
        &[
            "run",
            "--tag",
            "sec",
            "--env",
            "MY_TOKEN=supersecretvalue",
            "--",
            "sh",
            "-c",
            "exit 0",
        ],
    );
    assert!(out.status.success(), "{}", stdout(&out));
    let runs_dir = store.join("runs");
    for entry in std::fs::read_dir(&runs_dir).unwrap() {
        let path = entry.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains("supersecretvalue"),
            "secret leaked into {}",
            path.display()
        );
        assert!(text.contains("MY_TOKEN"), "env key should stay visible");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
