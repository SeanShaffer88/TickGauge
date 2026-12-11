//! End-to-end tests driving the public library the same way the CLI does.
//! The scenarios shell out to `sh`, so the whole file is Unix-only.
#![cfg(all(unix, not(target_os = "macos")))]

use buildbench::compare::{compare, Threshold};
use buildbench::profiler::{new_cancel_flag, run_target, run_target_cancellable, RunConfig};
use buildbench::store::{RunRecord, Store};
use std::io::Write;
use std::sync::atomic::Ordering;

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
    assert!(
        outcome.metrics.wall_time_ms >= 250.0,
        "wall={}",
        outcome.metrics.wall_time_ms
    );
    assert!(outcome.metrics.sample_count > 0);
    assert!(outcome.metrics.peak_working_set_bytes.unwrap_or(0) > 0);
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
    let rec = RunRecord::new(
        "cand",
        "default",
        cfg.command.clone(),
        cfg,
        cand_metrics,
        false,
        Some(0),
        &cwd,
    );
    store.save_run(&rec).unwrap();

    let base_metrics = buildbench::profiler::Metrics {
        wall_time_ms: 50.0,
        peak_working_set_bytes: Some(1_000_000),
        frame: Some(buildbench::metrics::summarize_frames(
            &[16.6, 16.6, 16.7],
            None,
        )),
        ..Default::default()
    };
    let base = RunRecord::new(
        "base",
        "default",
        vec!["x".into()],
        RunConfig::default(),
        base_metrics,
        false,
        Some(0),
        &cwd,
    );
    let cmp = compare(
        &base,
        &rec,
        Threshold {
            pct: 5.0,
            abs: None,
        },
    );
    assert!(!cmp.passed);
    assert!(cmp.regressions.iter().any(|r| r.starts_with("frame")));

    let _ = std::fs::remove_dir_all(&store.root);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn noisy_child_cannot_stall_the_runner() {
    // Flood both pipes with far more than one pipe buffer holds.
    // Before the concurrent-drain fix this child blocked on write
    // and only the timeout could end the run.
    let script = "i=0; while [ $i -lt 4000 ]; do echo out-$i-aaaaaaaaaaaaaaaaaaaaaaaaaaaa; echo err-$i-bbbbbbbbbbbbbbbbbbbbbbbbbbbb >&2; i=$((i+1)); done";
    let cfg = RunConfig {
        command: vec!["sh".into(), "-c".into(), script.into()],
        timeout_secs: Some(20),
        max_capture_bytes: 4096,
        ..Default::default()
    };
    let outcome = run_target(&cfg).unwrap();
    assert!(!outcome.timed_out, "noisy child stalled the runner");
    assert_eq!(outcome.exit_code, Some(0));
    assert!(
        outcome.stdout_truncated,
        "stdout flood must flag truncation"
    );
    assert!(
        outcome.stderr_truncated,
        "stderr flood must flag truncation"
    );
    assert!(outcome.stdout.len() <= 4096);
    assert!(outcome.stderr.len() <= 4096);
    assert!(outcome.stdout.contains("out-0-"));
}

#[test]
fn cancel_flag_stops_the_run() {
    let cancel = new_cancel_flag();
    let flag = std::sync::Arc::clone(&cancel);
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        flag.store(true, Ordering::SeqCst);
    });
    let cfg = RunConfig {
        command: sleep_cmd("30"),
        sample_interval_ms: 20,
        ..Default::default()
    };
    let outcome = run_target_cancellable(&cfg, cancel).unwrap();
    assert!(outcome.cancelled);
    assert!(!outcome.is_clean());
    assert!(outcome.metrics.wall_time_ms < 10_000.0);
}

#[test]
fn timeout_kills_the_whole_tree() {
    // The child spawns a grandchild that writes a marker after 2s.
    // A tree kill must stop the grandchild too.
    let dir = std::env::temp_dir().join(format!("tickgauge-tree-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let marker = dir.join("grandchild-lived");
    let script = format!("(sleep 2; echo lived > {}) & sleep 30", marker.display());
    let cfg = RunConfig {
        command: vec!["sh".into(), "-c".into(), script],
        timeout_secs: Some(1),
        sample_interval_ms: 50,
        ..Default::default()
    };
    let outcome = run_target(&cfg).unwrap();
    assert!(outcome.timed_out);
    std::thread::sleep(std::time::Duration::from_millis(2500));
    assert!(!marker.exists(), "grandchild survived the timeout kill");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn nonzero_exit_is_not_clean() {
    let cfg = RunConfig {
        command: vec!["sh".into(), "-c".into(), "exit 3".into()],
        ..Default::default()
    };
    let outcome = run_target(&cfg).unwrap();
    assert_eq!(outcome.exit_code, Some(3));
    assert!(!outcome.is_clean());
}

#[test]
fn sample_cap_bounds_the_sampler() {
    let cfg = RunConfig {
        command: sleep_cmd("1"),
        sample_interval_ms: 10,
        max_samples: 5,
        ..Default::default()
    };
    let outcome = run_target(&cfg).unwrap();
    assert!(outcome.metrics.sample_count <= 5);
    assert!(outcome.metrics.sample_limit_hit);
}

#[test]
fn frames_from_stdout_drop_bad_samples() {
    let cfg = RunConfig {
        command: vec![
            "sh".into(),
            "-c".into(),
            "printf 'frame_ms=16.0\nframe_ms=-4\nframe_ms=99999999999\nframetime: 20.0\n'".into(),
        ],
        frames_from_stdout: true,
        ..Default::default()
    };
    let outcome = run_target(&cfg).unwrap();
    let frame = outcome.metrics.frame.as_ref().expect("frame stats");
    assert_eq!(frame.count, 2);
    let _ = std::io::stdout().flush();
}
