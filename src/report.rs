//! Human-readable console tables and machine-readable JSON reports.

use crate::compare::Comparison;
use crate::store::RunRecord;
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

fn fmt_metric_value(name: &str, v: f64) -> String {
    if name.contains("bytes") {
        fmt_bytes(v as u64)
    } else if name.contains("cpu_time_ms") || name.contains("wall_time_ms") {
        format!("{v:.1} ms")
    } else {
        format!("{v:.2} ms")
    }
}

/// Plain-text comparison table with per-metric verdicts.
pub fn render_comparison_console(cmp: &Comparison) -> String {
    let mut s = String::new();
    s.push_str(&format!(
        "BuildBench comparison  (threshold: +{:.1}% regression)\n",
        cmp.threshold_pct
    ));
    s.push_str(&format!("  baseline:  {} ({})\n", cmp.baseline_id, "saved baseline"));
    s.push_str(&format!("  candidate: {}\n\n", cmp.candidate_id));
    s.push_str("  metric                  baseline        candidate       delta    verdict\n");
    s.push_str("  ----------------------  --------------  --------------  -------  -------\n");
    for r in &cmp.rows {
        let verdict = if r.regressed { "REGRESS" } else { "ok" };
        s.push_str(&format!(
            "  {:<22}  {:>14}  {:>14}  {:>+6.1}%  {}\n",
            r.name,
            fmt_metric_value(r.name, r.baseline),
            fmt_metric_value(r.name, r.candidate),
            r.delta_pct,
            verdict
        ));
    }
    s.push('\n');
    if cmp.passed {
        s.push_str("Result: PASS - no regressions detected.\n");
    } else {
        s.push_str(&format!(
            "Result: FAIL - regressions in: {}\n",
            cmp.regressions.join(", ")
        ));
    }
    s
}

/// Machine-readable JSON comparison report.
pub fn comparison_json(cmp: &Comparison) -> Value {
    json!({
        "tool": "buildbench",
        "version": env!("CARGO_PKG_VERSION"),
        "passed": cmp.passed,
        "threshold_pct": cmp.threshold_pct,
        "baseline_id": cmp.baseline_id,
        "candidate_id": cmp.candidate_id,
        "regressions": cmp.regressions,
        "metrics": cmp.rows.iter().map(|r| json!({
            "name": r.name,
            "baseline": r.baseline,
            "candidate": r.candidate,
            "delta_pct": if r.delta_pct.is_finite() { json!(r.delta_pct) } else { Value::Null },
            "regressed": r.regressed,
        })).collect::<Vec<_>>(),
    })
}

/// Plain-text summary of a single saved run.
pub fn render_run_console(rec: &RunRecord) -> String {
    let m = &rec.metrics;
    let mut s = String::new();
    s.push_str(&format!("Run {}  (tag: {}, profile: {})\n", rec.id, rec.tag, rec.profile));
    s.push_str(&format!("  created:   {}\n", rec.created_at));
    if let Some(g) = &rec.git_commit {
        s.push_str(&format!("  git:       {g}\n"));
    }
    s.push_str(&format!("  hardware:  {}\n", rec.hardware));
    s.push_str(&format!("  command:   {}\n", rec.command.join(" ")));
    s.push_str(&format!(
        "  wall time: {:.1} ms   cpu time: {:.1} ms   exit: {}\n",
        m.wall_time_ms,
        m.cpu_time_ms,
        rec.exit_code.map(|c| c.to_string()).unwrap_or_else(|| "killed".into())
    ));
    if rec.timed_out {
        s.push_str("  note:      TIMED OUT (killed)\n");
    }
    s.push_str(&format!(
        "  working set: peak {} / avg {}   private: peak {}\n",
        fmt_bytes(m.peak_working_set_bytes),
        fmt_bytes(m.avg_working_set_bytes),
        fmt_bytes(m.peak_private_bytes)
    ));
    if let Some(f) = &m.frame {
        s.push_str(&format!(
            "  frames: n={} avg={:.2} p95={:.2} p99={:.2} min={:.2} max={:.2} spikes={}\n",
            f.count, f.avg_ms, f.p95_ms, f.p99_ms, f.min_ms, f.max_ms, f.spikes
        ));
    }
    s
}

/// Machine-readable JSON for a single run.
pub fn run_json(rec: &RunRecord) -> Value {
    serde_json::to_value(rec).unwrap_or(Value::Null)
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
            peak_working_set_bytes: 50_000_000,
            ..Default::default()
        };
        RunRecord::new(tag, "default", vec!["x".into()], RunConfig::default(), m, false, Some(0), &cwd)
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
    }

    #[test]
    fn json_report_shape() {
        let base = rec("b", 1000.0);
        let cand = rec("c", 1000.0);
        let cmp = compare(&base, &cand, Threshold::default());
        let v = comparison_json(&cmp);
        assert_eq!(v["passed"], true);
        assert_eq!(v["regressions"].as_array().unwrap().len(), 0);
        assert!(v["metrics"].as_array().unwrap().len() >= 5);
    }

    #[test]
    fn run_console_includes_fields() {
        let r = rec("v1", 123.4);
        let text = render_run_console(&r);
        assert!(text.contains("123.4 ms"));
        assert!(text.contains("working set"));
    }

    #[test]
    fn byte_formatting() {
        assert_eq!(fmt_bytes(512), "512 B");
        assert_eq!(fmt_bytes(2048), "2.00 KB");
        assert_eq!(fmt_bytes(5 * 1024 * 1024), "5.00 MB");
    }
}
