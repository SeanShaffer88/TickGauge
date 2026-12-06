//! Target execution and profiling: spawn a process, sample memory/CPU while it
//! runs, enforce timeouts, and ingest frame-time output.

use crate::metrics::{summarize_frames, FrameStats};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
        }
    }
}

/// Aggregated metrics for one run.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Metrics {
    pub wall_time_ms: f64,
    pub cpu_time_ms: f64,
    pub cpu_percent: f64,
    pub peak_working_set_bytes: u64,
    pub avg_working_set_bytes: u64,
    pub peak_private_bytes: u64,
    pub avg_private_bytes: u64,
    pub sample_count: u64,
    pub frame: Option<FrameStats>,
}

/// Full outcome of a profiled run.
#[derive(Debug, Clone)]
pub struct RunOutcome {
    pub metrics: Metrics,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug, Clone, Copy, Default)]
struct Sample {
    working_set: u64,
    private: u64,
    cpu_time_ms: f64,
}

/// Run the target under `cfg`, sampling resources until exit or timeout.
pub fn run_target(cfg: &RunConfig) -> std::io::Result<RunOutcome> {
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

    let mut child: Child = cmd.spawn()?;
    let pid = child.id();

    let samples: Arc<Mutex<Vec<Sample>>> = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let sampler = {
        let samples = Arc::clone(&samples);
        let stop = Arc::clone(&stop);
        let interval = Duration::from_millis(cfg.sample_interval_ms.max(10));
        std::thread::spawn(move || sample_loop(pid, interval, samples, stop))
    };

    let start = Instant::now();
    let timeout = cfg.timeout_secs.map(Duration::from_secs);
    let mut timed_out = false;
    let exit_code = loop {
        match child.try_wait()? {
            Some(status) => break status.code(),
            None => {
                if let Some(t) = timeout {
                    if start.elapsed() >= t {
                        let _ = child.kill();
                        let _ = child.wait();
                        timed_out = true;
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

    let mut stdout = String::new();
    let mut stderr = String::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_string(&mut stdout);
    }
    if let Some(mut err) = child.stderr.take() {
        let _ = err.read_to_string(&mut stderr);
    }

    let samples = samples.lock().unwrap().clone();
    let metrics = build_metrics(&samples, wall, timed_out);

    let mut frames: Vec<f64> = Vec::new();
    if cfg.frames_from_stdout {
        frames.extend(parse_frame_lines(&stdout));
    }
    if let Some(path) = &cfg.frame_log {
        if let Ok(text) = std::fs::read_to_string(path) {
            frames.extend(parse_frame_lines(&text));
        }
    }
    let mut metrics = metrics;
    if !frames.is_empty() {
        metrics.frame = Some(summarize_frames(&frames, cfg.spike_ms));
    }

    Ok(RunOutcome {
        metrics,
        exit_code,
        timed_out,
        stdout,
        stderr,
    })
}

fn build_metrics(samples: &[Sample], wall: Duration, _timed_out: bool) -> Metrics {
    let wall_ms = wall.as_secs_f64() * 1000.0;
    let cpu_time_ms = samples.last().map(|s| s.cpu_time_ms).unwrap_or(0.0);
    let cpu_percent = if wall_ms > 0.0 {
        (cpu_time_ms / wall_ms * 100.0).min(100.0 * num_cpus_hint())
    } else {
        0.0
    };
    let (peak_ws, avg_ws, peak_priv, avg_priv) = if samples.is_empty() {
        (0, 0, 0, 0)
    } else {
        let peak_ws = samples.iter().map(|s| s.working_set).max().unwrap_or(0);
        let avg_ws = samples.iter().map(|s| s.working_set).sum::<u64>() / samples.len() as u64;
        let peak_priv = samples.iter().map(|s| s.private).max().unwrap_or(0);
        let avg_priv = samples.iter().map(|s| s.private).sum::<u64>() / samples.len() as u64;
        (peak_ws, avg_ws, peak_priv, avg_priv)
    };
    Metrics {
        wall_time_ms: wall_ms,
        cpu_time_ms,
        cpu_percent,
        peak_working_set_bytes: peak_ws,
        avg_working_set_bytes: avg_ws,
        peak_private_bytes: peak_priv,
        avg_private_bytes: avg_priv,
        sample_count: samples.len() as u64,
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
) {
    while !stop.load(Ordering::SeqCst) {
        if let Some(s) = sample_process(pid) {
            samples.lock().unwrap().push(s);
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
pub fn parse_frame_lines(text: &str) -> Vec<f64> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Ok(v) = line.parse::<f64>() {
            if v.is_finite() && v >= 0.0 {
                out.push(v);
            }
            continue;
        }
        if line.starts_with('{') {
            if let Ok(obj) = serde_json::from_str::<serde_json::Value>(line) {
                for key in ["frame_ms", "frametime_ms", "frame_time_ms", "ms"] {
                    if let Some(n) = obj.get(key).and_then(|v| v.as_f64()) {
                        if n.is_finite() && n >= 0.0 {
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
                return Some(v);
            }
        }
    }
    // "frame 16.7" style: last numeric token
    line.split_whitespace()
        .rev()
        .find_map(|tok| tok.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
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

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn samples_current_process() {
        let s = sample_process(std::process::id());
        assert!(s.is_some());
        let s = s.unwrap();
        assert!(s.working_set > 0);
    }
}
