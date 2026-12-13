//! Human-readable console tables and machine-readable JSON reports.
//!
//! Reports state what was measured, how many samples were taken, and
//! why a comparison passed, failed, or stayed inconclusive. A missing
//! value prints as "unavailable" in text and `null` in JSON, never as
//! zero. Run JSON passes through the store redaction first, so an old
//! record with secret values still exports clean.

use crate::compare::{Comparison, Verdict};
use crate::store::{redact_record, RunRecord};
use serde_json::{json, Value};

fn fmt_bytes(b: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    const GB: u64 = MB * 1024;
    if b >= GB {
        format!("{:.2} GB", b as f64 / GB as f64)
    } else if b >= MB {
        format!("{:.2} MB", b as f64 / MB as f64)
    } else if b >= KB {
        format!("{:.2} KB", b as f64 / KB as f64)
    } else {
        format!("{b} B")
    }
}

fn fmt_metric_value(name: &str, v: Option<f64>) -> String {
    match v {
        None => "unavailable".to_string(),
        Some(v) => {
            if name.contains("bytes") {
                fmt_bytes(v as u64)
            } else if name.contains("cpu_time_ms") || name.contains("wall_time_ms") {
                format!("{v:.1} ms")
            } else {
                format!("{v:.2} ms")
            }
        }
    }
}

fn fmt_opt_bytes(v: Option<u64>) -> String {
    v.map(fmt_bytes)
        .unwrap_or_else(|| "unavailable".to_string())
}

fn fmt_opt_ms(v: Option<f64>) -> String {
    v.map(|x| format!("{x:.1} ms"))
        .unwrap_or_else(|| "unavailable".to_string())
}

/// Plain-text comparison table with per-metric verdicts and reasons.
pub fn render_comparison_console(cmp: &Comparison) -> String {
    let mut s = String::new();
    s.push_str(&format!(
        "TickGauge comparison  (threshold: +{:.1}% regression)\n",
        cmp.threshold_pct
    ));
    s.push_str(&format!("  baseline:  {}\n", cmp.baseline_id));
    s.push_str(&format!("  candidate: {}\n", cmp.candidate_id));
    s.push_str(&format!(
        "  measured:  {}\n",
        if cmp.measured.is_empty() {
            "none".to_string()
        } else {
            cmp.measured.join(", ")
        }
    ));
    s.push_str(&format!(
        "  samples:   baseline {} resource samples / {} frame samples; candidate {} resource samples / {} frame samples\n\n",
        cmp.baseline_sample_count, cmp.baseline_frame_count, cmp.candidate_sample_count, cmp.candidate_frame_count
    ));
    s.push_str("  metric                  baseline        candidate       delta    verdict\n");
    s.push_str("  ----------------------  --------------  --------------  -------  -------\n");
    for r in &cmp.rows {
        let verdict = if r.baseline.is_none() || r.candidate.is_none() {
            "no data"
        } else if r.regressed {
            "REGRESS"
        } else {
            "ok"
        };
        let delta = match r.delta_pct {
            Some(d) => format!("{d:>+6.1}%"),
            None => {
                if r.zero_baseline {
                    "  zero-base".to_string()
                } else {
                    "     n/a".to_string()
                }
            }
        };
        s.push_str(&format!(
            "  {:<22}  {:>14}  {:>14}  {}  {}\n",
            r.name,
            fmt_metric_value(r.name, r.baseline),
            fmt_metric_value(r.name, r.candidate),
            delta,
            verdict
        ));
    }
    s.push('\n');
    match cmp.verdict {
        Verdict::Pass => s.push_str("Result: PASS - no regressions detected.\n"),
        Verdict::Fail => s.push_str(&format!(
            "Result: FAIL - regressions in: {}\n",
            cmp.regressions.join(", ")
        )),
        Verdict::Inconclusive => {
            s.push_str("Result: INCONCLUSIVE - the runs do not support a verdict.\n")
        }
    }
    if !cmp.reasons.is_empty() {
        s.push_str("Reasons:\n");
        for r in &cmp.reasons {
            s.push_str(&format!("  - {r}\n"));
        }
    }
    s
}

/// Machine-readable JSON comparison report.
pub fn comparison_json(cmp: &Comparison) -> Value {
    json!({
        "tool": "tickgauge",
        "version": env!("CARGO_PKG_VERSION"),
        "status": cmp.verdict.as_str(),
        "passed": cmp.passed,
        "compatible": cmp.compatible,
        "reasons": cmp.reasons,
        "measured": cmp.measured,
        "samples": {
            "baseline_resource": cmp.baseline_sample_count,
            "candidate_resource": cmp.candidate_sample_count,
            "baseline_frames": cmp.baseline_frame_count,
            "candidate_frames": cmp.candidate_frame_count,
        },
        "threshold_pct": cmp.threshold_pct,
        "baseline_id": cmp.baseline_id,
        "candidate_id": cmp.candidate_id,
        "regressions": cmp.regressions,
        "metrics": cmp.rows.iter().map(|r| json!({
            "name": r.name,
            "baseline": r.baseline,
            "candidate": r.candidate,
            "delta_pct": r.delta_pct,
            "zero_baseline": r.zero_baseline,
            "regressed": r.regressed,
        })).collect::<Vec<_>>(),
    })
}

/// Plain-text summary of a single saved run.
pub fn render_run_console(rec: &RunRecord) -> String {
    let m = &rec.metrics;
    let mut s = String::new();
    s.push_str(&format!(
        "Run {}  (tag: {}, profile: {})\n",
        rec.id, rec.tag, rec.profile
    ));
    s.push_str(&format!("  created:   {}\n", rec.created_at));
    if let Some(g) = &rec.git_commit {
        s.push_str(&format!("  git:       {g}\n"));
    }
    s.push_str(&format!("  hardware:  {}\n", rec.hardware));
    s.push_str(&format!("  command:   {}\n", rec.command.join(" ")));
    s.push_str(&format!(
        "  wall time: {:.1} ms   cpu time: {}   samples: {}   exit: {}\n",
        m.wall_time_ms,
        fmt_opt_ms(m.cpu_time_ms),
        m.sample_count,
        rec.exit_code
            .map(|c| c.to_string())
            .unwrap_or_else(|| "killed".into())
    ));
    if rec.timed_out {
        s.push_str("  note:      TIMED OUT (killed)\n");
    }
    if m.sample_limit_hit {
        s.push_str("  note:      sample cap reached; sampling stopped early\n");
    }
    s.push_str(&format!(
        "  working set: peak {} / avg {}   private: peak {}\n",
        fmt_opt_bytes(m.peak_working_set_bytes),
        fmt_opt_bytes(m.avg_working_set_bytes),
        fmt_opt_bytes(m.peak_private_bytes)
    ));
    if let Some(f) = &m.frame {
        s.push_str(&format!(
            "  frames: n={} avg={:.2} p95={:.2} p99={:.2} min={:.2} max={:.2} spikes={}\n",
            f.count, f.avg_ms, f.p95_ms, f.p99_ms, f.min_ms, f.max_ms, f.spikes
        ));
    }
    s
}

/// Machine-readable JSON for a single run. The record passes through
/// redaction first: env values and secret-shaped arguments never
/// appear in an export, even for records saved by older versions.
pub fn run_json(rec: &RunRecord) -> Value {
    let clean = redact_record(rec);
    serde_json::to_value(&clean).unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compare::{compare, Threshold};
    use crate::profiler::RunConfig;

    fn rec(tag: &str, wall: f64) -> RunRecord {
        let cwd = std::env::current_dir().unwrap();
        let m = crate::profiler::Metrics {
            wall_time_ms: wall,
            cpu_time_ms: Some(wall / 2.0),
            peak_working_set_bytes: Some(50_000_000),
            avg_working_set_bytes: Some(50_000_000),
            peak_private_bytes: Some(25_000_000),
            avg_private_bytes: Some(25_000_000),
            sample_count: 5,
            ..Default::default()
        };
        RunRecord::new(
            tag,
            "default",
            vec!["x".into()],
            RunConfig::default(),
            m,
            false,
            Some(0),
            &cwd,
        )
    }

    #[test]
    fn console_table_marks_regressions() {
        let base = rec("b", 1000.0);
        let cand = rec("c", 1200.0);
        let cmp = compare(&base, &cand, Threshold::default());
        let text = render_comparison_console(&cmp);
        assert!(text.contains("REGRESS"));
        assert!(text.contains("FAIL"));
        assert!(text.contains("wall_time_ms"));
        assert!(text.contains("samples:"));
    }

    #[test]
    fn inconclusive_report_explains_missing_data_and_incompatibility() {
        let mut base = rec("b", 1000.0);
        let mut cand = rec("c", 1000.0);
        for record in [&mut base, &mut cand] {
            record.metrics.cpu_time_ms = None;
            record.metrics.peak_working_set_bytes = None;
            record.metrics.avg_working_set_bytes = None;
            record.metrics.peak_private_bytes = None;
            record.metrics.avg_private_bytes = None;
            record.metrics.sample_count = 0;
        }
        cand.command = vec!["different-command".into()];

        let cmp = compare(&base, &cand, Threshold::default());
        let text = render_comparison_console(&cmp);

        assert!(text.contains("INCONCLUSIVE"));
        assert!(text.contains("unavailable"));
        assert!(text.contains("different commands"));
        assert!(text.contains("no sampled memory or CPU metric"));
        assert!(text.contains("resource samples"));
    }

    #[test]
    fn json_report_shape() {
        let base = rec("b", 1000.0);
        let cand = rec("c", 1000.0);
        let cmp = compare(&base, &cand, Threshold::default());
        let v = comparison_json(&cmp);
        assert_eq!(v["tool"], "tickgauge");
        assert_eq!(v["status"], "pass");
        assert_eq!(v["passed"], true);
        assert_eq!(v["regressions"].as_array().unwrap().len(), 0);
        assert!(v["metrics"].as_array().unwrap().len() >= 5);
        assert_eq!(v["samples"]["baseline_resource"], 5);
    }

    #[test]
    fn zero_baseline_json_is_labelled() {
        let base = rec("b", 0.0);
        let cand = rec("c", 100.0);
        let cmp = compare(&base, &cand, Threshold::default());
        let v = comparison_json(&cmp);
        let row = v["metrics"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == "wall_time_ms")
            .unwrap();
        assert_eq!(row["zero_baseline"], true);
        assert!(row["delta_pct"].is_null());
    }

    #[test]
    fn run_console_includes_fields() {
        let r = rec("v1", 123.4);
        let text = render_run_console(&r);
        assert!(text.contains("123.4 ms"));
        assert!(text.contains("working set"));
    }

    #[test]
    fn run_console_shows_unavailable_not_zero() {
        let cwd = std::env::current_dir().unwrap();
        let m = crate::profiler::Metrics {
            wall_time_ms: 5.0,
            ..Default::default()
        };
        let r = RunRecord::new(
            "v1",
            "default",
            vec!["x".into()],
            RunConfig::default(),
            m,
            false,
            Some(0),
            &cwd,
        );
        let text = render_run_console(&r);
        assert!(text.contains("unavailable"));
    }

    #[test]
    fn run_json_redacts_old_secrets() {
        // Build a record, then put raw secrets back in by hand to
        // stand in for a record an old version saved.
        let cwd = std::env::current_dir().unwrap();
        let mut r = rec("v1", 10.0);
        let _ = &cwd;
        r.command = vec!["app".into(), "--token".into(), "rawsecret".into()];
        r.config.env = vec![("KEY".into(), "rawenvsecret".into())];
        let v = run_json(&r);
        let text = v.to_string();
        assert!(!text.contains("rawsecret"));
        assert!(!text.contains("rawenvsecret"));
    }

    #[test]
    fn byte_formatting() {
        assert_eq!(fmt_bytes(512), "512 B");
        assert_eq!(fmt_bytes(2048), "2.00 KB");
        assert_eq!(fmt_bytes(5 * 1024 * 1024), "5.00 MB");
    }
}
