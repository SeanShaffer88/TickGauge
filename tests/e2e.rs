//! End-to-end tests driving the public library the same way the CLI does.
//! The scenarios shell out to `sh`, so the whole file is Unix-only.
#![cfg(all(unix, not(target_os = "macos")))]

use buildbench::compare::{compare, Threshold};
use buildbench::profiler::{run_target, RunConfig};
use buildbench::store::{RunRecord, Store};

fn tmp_store(tag: &str) -> Store {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("buildbench-e2e-{tag}-{nanos}"));
    let _ = std::fs::remove_dir_all(&dir);
    Store::new(dir)
}

#[cfg(all(unix, not(target_os = "macos")))]
fn sleep_cmd(secs: &str) -> Vec<String> {
    vec!["sh".to_string(), "-c".to_string(), format!("sleep {secs}")]
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn run_sleep_measures_wall_time_and_memory() {
    let cfg = RunConfig {
        command: sleep_cmd("0.3"),
        sample_interval_ms: 20,
        ..Default::default()
    };
    let outcome = run_target(&cfg).unwrap();
    assert!(!outcome.timed_out);
    assert_eq!(outcome.exit_code, Some(0));
    assert!(outcome.metrics.wall_time_ms >= 250.0, "wall={}", outcome.metrics.wall_time_ms);
    assert!(outcome.metrics.sample_count > 0);
    assert!(outcome.metrics.peak_working_set_bytes > 0);
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn timeout_kills_and_marks_run() {
    let cfg = RunConfig {
        command: sleep_cmd("5"),
        timeout_secs: Some(1),
        sample_interval_ms: 50,
        ..Default::default()
    };
    let outcome = run_target(&cfg).unwrap();
    assert!(outcome.timed_out);
    assert!(outcome.metrics.wall_time_ms < 4000.0);
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn frame_log_ingest_flows_into_comparison() {
    let dir = std::env::temp_dir().join(format!("buildbench-frames-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("frames.log");
    std::fs::write(&log, "frame_ms=16.6\nframe_ms=16.7\n{\"frame_ms\": 90.0}\n").unwrap();

    let cfg = RunConfig {
        command: sleep_cmd("0.05"),
        frame_log: Some(log.clone()),
        ..Default::default()
    };
    let outcome = run_target(&cfg).unwrap();
    let frame = outcome.metrics.frame.as_ref().expect("frame stats");
    assert_eq!(frame.count, 3);
    assert!(frame.max_ms >= 90.0);
    assert!(frame.spikes >= 1);

    let store = tmp_store("frames");
    let cwd = std::env::current_dir().unwrap();
    let cand_metrics = outcome.metrics.clone();
    let rec = RunRecord::new("cand", "default", cfg.command.clone(), cfg, cand_metrics, false, Some(0), &cwd);
    store.save_run(&rec).unwrap();

    let base_metrics = buildbench::profiler::Metrics {
        wall_time_ms: 50.0,
        peak_working_set_bytes: 1_000_000,
        frame: Some(buildbench::metrics::summarize_frames(&[16.6, 16.6, 16.7], None)),
        ..Default::default()
    };
    let base = RunRecord::new("base", "default", vec!["x".into()], RunConfig::default(), base_metrics, false, Some(0), &cwd);
    let cmp = compare(&base, &rec, Threshold { pct: 5.0, abs: None });
    assert!(!cmp.passed);
    assert!(cmp.regressions.iter().any(|r| r.starts_with("frame")));

    let _ = std::fs::remove_dir_all(&store.root);
    let _ = std::fs::remove_dir_all(&dir);
}
