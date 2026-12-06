//! Baseline comparison and regression detection.

use crate::metrics::FrameStats;
use crate::store::RunRecord;
use serde::Serialize;

/// Regression threshold: a metric regresses when the relative increase exceeds
/// `pct` percent AND the absolute increase exceeds `abs` (when set).
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Threshold {
    pub pct: f64,
    pub abs: Option<f64>,
}

impl Default for Threshold {
    fn default() -> Self {
        Self { pct: 5.0, abs: None }
    }
}

/// One compared metric row.
#[derive(Debug, Clone, Serialize)]
pub struct MetricRow {
    pub name: &'static str,
    pub baseline: f64,
    pub candidate: f64,
    pub delta_pct: f64,
    pub regressed: bool,
}

/// Result of comparing a candidate run against a baseline.
#[derive(Debug, Clone, Serialize)]
pub struct Comparison {
    pub baseline_id: String,
    pub candidate_id: String,
    pub threshold_pct: f64,
    pub rows: Vec<MetricRow>,
    pub regressions: Vec<String>,
    pub passed: bool,
}

/// Higher-is-worse metrics: regression = candidate significantly greater.
fn compare_metric(name: &'static str, baseline: f64, candidate: f64, th: Threshold) -> MetricRow {
    let delta_pct = if baseline > 0.0 {
        (candidate - baseline) / baseline * 100.0
    } else if candidate > 0.0 {
        f64::INFINITY
    } else {
        0.0
    };
    let abs_ok = th.abs.map(|a| candidate - baseline > a).unwrap_or(true);
    let regressed = delta_pct > th.pct && abs_ok;
    MetricRow {
        name,
        baseline,
        candidate,
        delta_pct,
        regressed,
    }
}

fn frame_row(
    name: &'static str,
    bf: &FrameStats,
    cf: &FrameStats,
    pick: fn(&FrameStats) -> f64,
    th: Threshold,
) -> MetricRow {
    compare_metric(name, pick(bf), pick(cf), th)
}

/// Compare `candidate` against `baseline`. All compared metrics are
/// higher-is-worse (times, memory).
pub fn compare(baseline: &RunRecord, candidate: &RunRecord, th: Threshold) -> Comparison {
    let b = &baseline.metrics;
    let c = &candidate.metrics;
    let mut rows = vec![
        compare_metric("wall_time_ms", b.wall_time_ms, c.wall_time_ms, th),
        compare_metric("cpu_time_ms", b.cpu_time_ms, c.cpu_time_ms, th),
        compare_metric(
            "peak_working_set_bytes",
            b.peak_working_set_bytes as f64,
            c.peak_working_set_bytes as f64,
            th,
        ),
        compare_metric(
            "avg_working_set_bytes",
            b.avg_working_set_bytes as f64,
            c.avg_working_set_bytes as f64,
            th,
        ),
        compare_metric(
            "peak_private_bytes",
            b.peak_private_bytes as f64,
            c.peak_private_bytes as f64,
            th,
        ),
    ];
    if let (Some(bf), Some(cf)) = (&b.frame, &c.frame) {
        rows.push(frame_row("frame_avg_ms", bf, cf, |f| f.avg_ms, th));
        rows.push(frame_row("frame_p95_ms", bf, cf, |f| f.p95_ms, th));
        rows.push(frame_row("frame_p99_ms", bf, cf, |f| f.p99_ms, th));
        rows.push(frame_row("frame_max_ms", bf, cf, |f| f.max_ms, th));
        rows.push(frame_row("frame_spikes", bf, cf, |f| f.spikes as f64, th));
    }
    let regressions: Vec<String> = rows
        .iter()
        .filter(|r| r.regressed)
        .map(|r| r.name.to_string())
        .collect();
    let passed = regressions.is_empty();
    Comparison {
        baseline_id: baseline.id.clone(),
        candidate_id: candidate.id.clone(),
        threshold_pct: th.pct,
        rows,
        passed,
        regressions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::summarize_frames;
    use crate::profiler::RunConfig;

    fn rec(tag: &str, wall_ms: f64, ws: u64, frames: Option<Vec<f64>>) -> RunRecord {
        let cwd = std::env::current_dir().unwrap();
        let mut metrics = crate::profiler::Metrics {
            wall_time_ms: wall_ms,
            peak_working_set_bytes: ws,
            avg_working_set_bytes: ws,
            ..Default::default()
        };
        if let Some(f) = frames {
            metrics.frame = Some(summarize_frames(&f, None));
        }
        RunRecord::new(tag, "default", vec!["x".into()], RunConfig::default(), metrics, false, Some(0), &cwd)
    }

    #[test]
    fn detects_wall_time_regression() {
        let base = rec("base", 1000.0, 100_000, None);
        let cand = rec("cand", 1100.0, 100_000, None); // +10%
        let cmp = compare(&base, &cand, Threshold { pct: 5.0, abs: None });
        assert!(!cmp.passed);
        assert_eq!(cmp.regressions, vec!["wall_time_ms".to_string()]);
    }

    #[test]
    fn passes_when_within_threshold() {
        let base = rec("base", 1000.0, 100_000, None);
        let cand = rec("cand", 1030.0, 103_000, None); // +3%
        let cmp = compare(&base, &cand, Threshold { pct: 5.0, abs: None });
        assert!(cmp.passed);
        assert!(cmp.regressions.is_empty());
    }

    #[test]
    fn abs_threshold_gates_small_bases() {
        let base = rec("base", 10.0, 1_000, None);
        let cand = rec("cand", 12.0, 1_000, None); // +20% but +2ms
        let cmp = compare(&base, &cand, Threshold { pct: 5.0, abs: Some(5.0) });
        assert!(cmp.passed);
        let cmp = compare(&base, &cand, Threshold { pct: 5.0, abs: Some(1.0) });
        assert!(!cmp.passed);
    }

    #[test]
    fn frame_p99_regression_flagged() {
        let base = rec("base", 1000.0, 1000, Some(vec![16.0; 100]));
        let mut cand_frames = vec![16.0; 95];
        cand_frames.extend(vec![80.0; 5]); // p99 spikes
        let cand = rec("cand", 1000.0, 1000, Some(cand_frames));
        let cmp = compare(&base, &cand, Threshold { pct: 5.0, abs: None });
        assert!(!cmp.passed);
        assert!(cmp.regressions.contains(&"frame_p99_ms".to_string()));
    }

    #[test]
    fn memory_growth_flagged() {
        let base = rec("base", 1000.0, 100_000_000, None);
        let cand = rec("cand", 1000.0, 120_000_000, None); // +20% memory
        let cmp = compare(&base, &cand, Threshold { pct: 5.0, abs: None });
        assert!(cmp.regressions.contains(&"peak_working_set_bytes".to_string()));
        assert!(cmp.regressions.contains(&"avg_working_set_bytes".to_string()));
    }

    #[test]
    fn zero_baseline_with_positive_candidate_regresses() {
        let base = rec("base", 0.0, 0, None);
        let cand = rec("cand", 5.0, 0, None);
        let row = compare_metric("wall_time_ms", 0.0, 5.0, Threshold { pct: 5.0, abs: None });
        assert!(row.regressed);
        assert!(row.delta_pct.is_infinite());
        let _ = (base, cand);
    }
}
