//! Target execution and profiling: spawn a process, sample memory/CPU while it
//! runs, enforce timeouts, and ingest frame-time output.
//!
//! TickGauge drains the child's stdout and stderr on their own threads
//! while the child runs, so a noisy child cannot block on a full pipe.
//! Kept output and kept samples both have hard caps. A timeout or a
//! cancel request kills only the child's own process tree.

use crate::metrics::{summarize_frames, valid_frame_sample, FrameStats};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Default cap on kept bytes for each of stdout and stderr (1 MiB).
pub const DEFAULT_MAX_CAPTURE_BYTES: usize = 1 << 20;
/// Default cap on kept resource samples for one run.
pub const DEFAULT_MAX_SAMPLES: usize = 10_000;

fn default_max_capture_bytes() -> usize {
    DEFAULT_MAX_CAPTURE_BYTES
}

fn default_max_samples() -> usize {
    DEFAULT_MAX_SAMPLES
}

/// Configuration for a single profiled run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunConfig {
    /// Command argv (argv[0] is the executable).
    pub command: Vec<String>,
    pub working_dir: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    /// Wall-clock timeout; the child is killed when exceeded.
    pub timeout_secs: Option<u64>,
    /// Memory/CPU sampling interval.
    pub sample_interval_ms: u64,
    /// Optional file containing frame-time lines produced by the target.
    pub frame_log: Option<PathBuf>,
    /// Parse frame times from the child's stdout lines.
    pub frames_from_stdout: bool,
    /// Explicit spike threshold in ms; default is 2x average frame time.
    pub spike_ms: Option<f64>,
    /// Cap on kept bytes per output stream. Output past the cap is
    /// drained and dropped, and the run flags the stream as truncated.
    #[serde(default = "default_max_capture_bytes")]
    pub max_capture_bytes: usize,
    /// Cap on kept resource samples. Sampling stops at the cap and the
    /// run flags the limit.
    #[serde(default = "default_max_samples")]
    pub max_samples: usize,
}

impl Default for RunConfig {
    fn default() -> Self {
        Self {
            command: Vec::new(),
            working_dir: None,
            env: Vec::new(),
            timeout_secs: None,
            sample_interval_ms: 100,
            frame_log: None,
            frames_from_stdout: false,
            spike_ms: None,
            max_capture_bytes: DEFAULT_MAX_CAPTURE_BYTES,
            max_samples: DEFAULT_MAX_SAMPLES,
        }
    }
}

/// Aggregated metrics for one run.
///
/// Memory and CPU fields are `Option`: a run with no samples has no
/// memory or CPU data, and the value is reported as unavailable
/// (`null` in JSON), never as zero. Old records that hold plain
/// numbers still load; the numbers become `Some(value)`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Metrics {
    pub wall_time_ms: f64,
    pub cpu_time_ms: Option<f64>,
    pub cpu_percent: Option<f64>,
    pub peak_working_set_bytes: Option<u64>,
    pub avg_working_set_bytes: Option<u64>,
    pub peak_private_bytes: Option<u64>,
    pub avg_private_bytes: Option<u64>,
    pub sample_count: u64,
    /// True when the sample cap stopped sampling early.
    #[serde(default)]
    pub sample_limit_hit: bool,
    pub frame: Option<FrameStats>,
}

/// Full outcome of a profiled run.
#[derive(Debug, Clone)]
pub struct RunOutcome {
    pub metrics: Metrics,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    /// True when the run ended because a caller set the cancel flag.
    pub cancelled: bool,
    pub stdout: String,
    pub stderr: String,
    /// True when stdout held more than the kept cap.
    pub stdout_truncated: bool,
    /// True when stderr held more than the kept cap.
    pub stderr_truncated: bool,
}

impl RunOutcome {
    /// True when the run can serve as a baseline or pass a comparison:
    /// it finished on time, was not cancelled, and exited with code 0.
    pub fn is_clean(&self) -> bool {
        !self.timed_out && !self.cancelled && self.exit_code == Some(0)
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Sample {
    working_set: u64,
    private: u64,
    cpu_time_ms: f64,
}

/// Shared cancel flag for a run. Set it from any thread to stop the run.
pub type CancelFlag = Arc<AtomicBool>;

/// Create a cancel flag in the clear state.
pub fn new_cancel_flag() -> CancelFlag {
    Arc::new(AtomicBool::new(false))
}

/// Run the target under `cfg`, with no cancel flag.
pub fn run_target(cfg: &RunConfig) -> std::io::Result<RunOutcome> {
    run_target_cancellable(cfg, new_cancel_flag())
}

/// Run the target under `cfg`. Setting `cancel` stops the run: the
/// child's process tree is killed and the outcome has `cancelled` set.
pub fn run_target_cancellable(cfg: &RunConfig, cancel: CancelFlag) -> std::io::Result<RunOutcome> {
    if cfg.command.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "empty command",
        ));
    }
    let mut cmd = Command::new(&cfg.command[0]);
    cmd.args(&cfg.command[1..]);
    if let Some(dir) = &cfg.working_dir {
        cmd.current_dir(dir);
    }
    for (k, v) in &cfg.env {
        cmd.env(k, v);
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    // The child leads its own process group on Unix, so a timeout or
    // cancel can kill the whole tree and nothing else.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let mut child: Child = cmd.spawn()?;
    let pid = child.id();

    // Drain both pipes now, while the child runs. Each reader keeps at
    // most `cap` bytes and counts the rest as dropped.
    let cap = if cfg.max_capture_bytes == 0 {
        DEFAULT_MAX_CAPTURE_BYTES
    } else {
        cfg.max_capture_bytes
    };
    let out_reader = child.stdout.take().map(|r| spawn_drain(r, cap));
    let err_reader = child.stderr.take().map(|r| spawn_drain(r, cap));

    let max_samples = if cfg.max_samples == 0 {
        DEFAULT_MAX_SAMPLES
    } else {
        cfg.max_samples
    };
    let samples: Arc<Mutex<Vec<Sample>>> = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let sampler = {
        let samples = Arc::clone(&samples);
        let stop = Arc::clone(&stop);
        let interval = Duration::from_millis(cfg.sample_interval_ms.max(10));
        std::thread::spawn(move || sample_loop(pid, interval, samples, stop, max_samples))
    };

    let start = Instant::now();
    let timeout = cfg.timeout_secs.map(Duration::from_secs);
    let mut timed_out = false;
    let mut cancelled = false;
    let exit_code = loop {
        match child.try_wait()? {
            Some(status) => break status.code(),
            None => {
                if cancel.load(Ordering::SeqCst) {
                    cancelled = true;
                    kill_tree(&mut child);
                    break None;
                }
                if let Some(t) = timeout {
                    if start.elapsed() >= t {
                        timed_out = true;
                        kill_tree(&mut child);
                        break None;
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    };
    let wall = start.elapsed();
    stop.store(true, Ordering::SeqCst);
    let _ = sampler.join();

    let (stdout, stdout_truncated) = out_reader.map(join_drain).unwrap_or_default();
    let (stderr, stderr_truncated) = err_reader.map(join_drain).unwrap_or_default();

    let samples = samples.lock().unwrap().clone();
    let mut metrics = build_metrics(&samples, wall, max_samples);

    let mut frames: Vec<f64> = Vec::new();
    if cfg.frames_from_stdout {
        frames.extend(parse_frame_lines(&stdout));
    }
    if let Some(path) = &cfg.frame_log {
        if let Ok(text) = std::fs::read_to_string(path) {
            frames.extend(parse_frame_lines(&text));
        }
    }
    if !frames.is_empty() {
        metrics.frame = Some(summarize_frames(&frames, cfg.spike_ms));
    }

    Ok(RunOutcome {
        metrics,
        exit_code,
        timed_out,
        cancelled,
        stdout,
        stderr,
        stdout_truncated,
        stderr_truncated,
    })
}

/// Kill the child's whole process tree, then reap the child. Only the
/// tree rooted at this child is touched; no other program is signalled.
fn kill_tree(child: &mut Child) {
    let pid = child.id();
    #[cfg(unix)]
    {
        // The child leads its own process group (see
        // process_group(0) at spawn). Find every process in that
        // group from /proc and kill each one by its own pid. This
        // avoids any doubt about negative-pid kill syntax, and it
        // touches only processes in the child's group.
        let mut members: Vec<String> = Vec::new();
        if let Ok(entries) = std::fs::read_dir("/proc") {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.is_empty() || !name.chars().all(|c| c.is_ascii_digit()) {
                    continue;
                }
                if let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) {
                    if let Some(close) = stat.rfind(')') {
                        let fields: Vec<&str> = stat[close + 2..].split_whitespace().collect();
                        // After the comm field: state, ppid, pgrp, ...
                        if let Some(pgrp) = fields.get(2) {
                            if pgrp.parse::<u32>().ok() == Some(pid) {
                                members.push(name);
                            }
                        }
                    }
                }
            }
        }
        if !members.is_empty() {
            let mut args: Vec<&str> = vec!["-KILL"];
            args.extend(members.iter().map(|m| m.as_str()));
            let _ = Command::new("kill").args(&args).status();
        }
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Read a stream to its end on a helper thread. Keep at most `cap`
/// bytes; count dropped bytes so the caller can flag truncation.
fn spawn_drain<R: Read + Send + 'static>(
    mut reader: R,
    cap: usize,
) -> std::thread::JoinHandle<(String, bool)> {
    std::thread::spawn(move || {
        let mut kept: Vec<u8> = Vec::new();
        let mut buf = [0u8; 8192];
        let mut dropped = false;
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let chunk = &buf[..n];
                    if kept.len() < cap {
                        let room = cap - kept.len();
                        let take = room.min(chunk.len());
                        kept.extend_from_slice(&chunk[..take]);
                        if take < chunk.len() {
                            dropped = true;
                        }
                    } else {
                        dropped = true;
                    }
                }
                Err(_) => break,
            }
        }
        (String::from_utf8_lossy(&kept).into_owned(), dropped)
    })
}

fn join_drain(handle: std::thread::JoinHandle<(String, bool)>) -> (String, bool) {
    handle.join().unwrap_or_default()
}

fn build_metrics(samples: &[Sample], wall: Duration, max_samples: usize) -> Metrics {
    let wall_ms = wall.as_secs_f64() * 1000.0;
    if samples.is_empty() {
        // No samples means no data. The fields stay empty so reports
        // show the values as unavailable, never as zero.
        return Metrics {
            wall_time_ms: wall_ms,
            sample_count: 0,
            sample_limit_hit: false,
            ..Default::default()
        };
    }
    let cpu_time_ms = samples.last().map(|s| s.cpu_time_ms);
    let cpu_percent = cpu_time_ms.map(|cpu| {
        if wall_ms > 0.0 {
            (cpu / wall_ms * 100.0).min(100.0 * num_cpus_hint())
        } else {
            0.0
        }
    });
    let peak_ws = samples.iter().map(|s| s.working_set).max();
    let avg_ws = Some(samples.iter().map(|s| s.working_set).sum::<u64>() / samples.len() as u64);
    let peak_priv = samples.iter().map(|s| s.private).max();
    let avg_priv = Some(samples.iter().map(|s| s.private).sum::<u64>() / samples.len() as u64);
    Metrics {
        wall_time_ms: wall_ms,
        cpu_time_ms,
        cpu_percent,
        peak_working_set_bytes: peak_ws,
        avg_working_set_bytes: avg_ws,
        peak_private_bytes: peak_priv,
        avg_private_bytes: avg_priv,
        sample_count: samples.len() as u64,
        sample_limit_hit: samples.len() >= max_samples,
        frame: None,
    }
}

fn num_cpus_hint() -> f64 {
    std::thread::available_parallelism()
        .map(|n| n.get() as f64)
        .unwrap_or(1.0)
}

fn sample_loop(
    pid: u32,
    interval: Duration,
    samples: Arc<Mutex<Vec<Sample>>>,
    stop: Arc<AtomicBool>,
    max_samples: usize,
) {
    while !stop.load(Ordering::SeqCst) {
        if let Some(s) = sample_process(pid) {
            let mut guard = samples.lock().unwrap();
            if guard.len() >= max_samples {
                // Cap reached. Stop sampling; the run flags the limit.
                break;
            }
            guard.push(s);
        }
        std::thread::sleep(interval);
    }
}

#[cfg(windows)]
fn sample_process(pid: u32) -> Option<Sample> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    fn filetime_ms(ft: &FILETIME) -> i64 {
        let v = ((ft.dwHighDateTime as i64) << 32) | ft.dwLowDateTime as i64;
        v / 10_000 // 100-ns units -> ms
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut counters: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let mem_ok = GetProcessMemoryInfo(
            handle,
            &mut counters as *mut _ as *mut _,
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        );
        let mut creation: FILETIME = std::mem::zeroed();
        let mut exit_t: FILETIME = std::mem::zeroed();
        let mut kernel: FILETIME = std::mem::zeroed();
        let mut user: FILETIME = std::mem::zeroed();
        let time_ok = GetProcessTimes(handle, &mut creation, &mut exit_t, &mut kernel, &mut user);
        CloseHandle(handle);
        if mem_ok == 0 {
            return None;
        }
        let cpu_time_ms = if time_ok != 0 {
            filetime_ms(&kernel) + filetime_ms(&user)
        } else {
            0
        };
        Some(Sample {
            working_set: counters.WorkingSetSize as u64,
            private: counters.PrivateUsage as u64,
            cpu_time_ms: cpu_time_ms as f64,
        })
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn sample_process(pid: u32) -> Option<Sample> {
    let statm = std::fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
    let mut parts = statm.split_whitespace();
    let _size = parts.next()?;
    let resident_pages: u64 = parts.next()?.parse().ok()?;
    let page = 4096u64;
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // fields after the comm field in parens: utime(14) stime(15), 1-indexed
    let close = stat.rfind(')')?;
    let fields: Vec<&str> = stat[close + 2..].split_whitespace().collect();
    let utime: u64 = fields.get(11)?.parse().ok()?;
    let stime: u64 = fields.get(12)?.parse().ok()?;
    let hz = 100u64; // typical USER_HZ on Linux
    let cpu_time_ms = (utime + stime) * 1000 / hz;
    // Private bytes are not directly exposed; approximate with resident - shared.
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    let private = status
        .lines()
        .find(|l| l.starts_with("VmRSS:"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(resident_pages * page / 1024) // kB -> bytes
        * 1024;
    Some(Sample {
        working_set: resident_pages * page,
        private,
        cpu_time_ms: cpu_time_ms as f64,
    })
}

#[cfg(not(any(windows, all(unix, not(target_os = "macos")))))]
fn sample_process(_pid: u32) -> Option<Sample> {
    None
}

/// Parse frame times (ms) from log/stdout text.
///
/// Accepted line shapes:
/// - a bare number: `16.7`
/// - `frame_ms=16.7`, `frametime: 16.7`, `frame 16.7` (any token containing "frame")
/// - JSON lines: `{"frame_ms": 16.7}` (also `frametime_ms`, `frame_time_ms`, `ms`)
///
/// Every shape uses the same validity check: finite, not negative,
/// and not above the frame cap. Bad values are dropped, never kept.
pub fn parse_frame_lines(text: &str) -> Vec<f64> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Ok(v) = line.parse::<f64>() {
            if valid_frame_sample(v) {
                out.push(v);
            }
            continue;
        }
        if line.starts_with('{') {
            if let Ok(obj) = serde_json::from_str::<serde_json::Value>(line) {
                for key in ["frame_ms", "frametime_ms", "frame_time_ms", "ms"] {
                    if let Some(n) = obj.get(key).and_then(|v| v.as_f64()) {
                        if valid_frame_sample(n) {
                            out.push(n);
                        }
                        break;
                    }
                }
            }
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if lower.contains("frame") {
            if let Some(n) = extract_number_after_separator(line) {
                out.push(n);
            }
        }
    }
    out
}

fn extract_number_after_separator(line: &str) -> Option<f64> {
    for (i, c) in line.char_indices() {
        if c == '=' || c == ':' {
            if let Ok(v) = line[i + 1..].trim().parse::<f64>() {
                // The same validity check as every other path. This
                // route once skipped it and let bad samples through.
                return valid_frame_sample(v).then_some(v);
            }
        }
    }
    // "frame 16.7" style: last numeric token
    line.split_whitespace()
        .rev()
        .find_map(|tok| tok.parse::<f64>().ok())
        .filter(|v| valid_frame_sample(*v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bare_numbers() {
        assert_eq!(parse_frame_lines("16.7\n8.3\n"), vec![16.7, 8.3]);
    }

    #[test]
    fn parses_key_value_and_json() {
        let text = "frame_ms=12.5\n{\"frame_ms\": 20.0}\nframetime: 9.9\nframe 33.3\nnoise line\n";
        let got = parse_frame_lines(text);
        assert_eq!(got, vec![12.5, 20.0, 9.9, 33.3]);
    }

    #[test]
    fn ignores_negative_and_nonfinite() {
        assert!(parse_frame_lines("-5\n").is_empty());
    }

    #[test]
    fn separator_path_rejects_bad_values() {
        // Regression: the `=` / `:` path once skipped validation.
        assert!(parse_frame_lines("frame_ms=-5\n").is_empty());
        assert!(parse_frame_lines("frame_ms=999999999999\n").is_empty());
        assert!(parse_frame_lines("frametime: -1.5\n").is_empty());
        assert!(parse_frame_lines("{\"frame_ms\": -3}\n").is_empty());
        assert!(parse_frame_lines("999999999999\n").is_empty());
    }

    #[test]
    fn metrics_without_samples_are_unavailable() {
        let m = build_metrics(&[], Duration::from_millis(10), DEFAULT_MAX_SAMPLES);
        assert_eq!(m.cpu_time_ms, None);
        assert_eq!(m.cpu_percent, None);
        assert_eq!(m.peak_working_set_bytes, None);
        assert_eq!(m.avg_working_set_bytes, None);
        assert_eq!(m.peak_private_bytes, None);
        assert_eq!(m.sample_count, 0);
        let v = serde_json::to_value(&m).unwrap();
        assert!(v["peak_working_set_bytes"].is_null());
        assert!(v["cpu_time_ms"].is_null());
    }

    #[test]
    fn old_numeric_metrics_still_load() {
        // Records written before the Option change hold plain numbers.
        let text = r#"{"wall_time_ms": 12.0, "cpu_time_ms": 3.0, "cpu_percent": 25.0,
            "peak_working_set_bytes": 100, "avg_working_set_bytes": 90,
            "peak_private_bytes": 80, "avg_private_bytes": 70,
            "sample_count": 4, "frame": null}"#;
        let m: Metrics = serde_json::from_str(text).unwrap();
        assert_eq!(m.cpu_time_ms, Some(3.0));
        assert_eq!(m.peak_working_set_bytes, Some(100));
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn samples_current_process() {
        let s = sample_process(std::process::id());
        assert!(s.is_some());
        let s = s.unwrap();
        assert!(s.working_set > 0);
    }
}
