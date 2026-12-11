//! Baseline comparison and regression detection.
//!
//! A comparison ends in one of three states:
//! - **Pass**: the runs can be compared and no metric regressed.
//! - **Fail**: the runs can be compared and a metric regressed.
//! - **Inconclusive**: the runs cannot support a verdict — a run
//!   failed or timed out, the runs do not match (hardware, profile, or
//!   command differ), or data a verdict needs is missing. An
//!   inconclusive comparison never counts as a pass.
//!
//! Every result carries the reason list, the sample counts, and the
//! names of the metrics that were measured, so a reader can see why
//! the verdict came out as it did.

use crate::metrics::FrameStats;
use crate::store::{run_is_clean, RunRecord};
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
        Self {
            pct: 5.0,
            abs: None,
        }
    }
}

/// The verdict of a comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Pass,
    Fail,
    Inconclusive,
}

impl Verdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            Verdict::Pass => "pass",
            Verdict::Fail => "fail",
            Verdict::Inconclusive => "inconclusive",
        }
    }
}

/// One compared metric row. A value is `None` when that run did not
/// measure it; the report shows it as unavailable, never as zero.
/// `delta_pct` is `None` when no percent can be stated, for example
/// when the baseline is zero; `zero_baseline` marks that case.
#[derive(Debug, Clone, Serialize)]
pub struct MetricRow {
    pub name: &'static str,
    pub baseline: Option<f64>,
    pub candidate: Option<f64>,
    pub delta_pct: Option<f64>,
    pub zero_baseline: bool,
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
    /// True only when the verdict is Pass. Kept for older readers.
    pub passed: bool,
    pub verdict: Verdict,
    /// Plain-language reasons for the verdict. A pass has an empty
    /// list or a single "no regressions" note is left to the report.
    pub reasons: Vec<String>,
    /// Metrics that were measured on both runs and compared.
    pub measured: Vec<String>,
    pub baseline_sample_count: u64,
    pub candidate_sample_count: u64,
    pub baseline_frame_count: u64,
    pub candidate_frame_count: u64,
    /// True when hardware, profile, and command all match.
    pub compatible: bool,
}

/// Higher-is-worse metrics: regression = candidate significantly greater.
fn compare_metric(
    name: &'static str,
    baseline: Option<f64>,
    candidate: Option<f64>,
    th: Threshold,
) -> MetricRow {
    let (baseline, candidate) = match (baseline, candidate) {
        (Some(b), Some(c)) => (b, c),
        _ => {
            return MetricRow {
                name,
                baseline,
                candidate,
                delta_pct: None,
                zero_baseline: false,
                regressed: false,
            }
        }
    };
    let zero_baseline = baseline == 0.0;
    let delta_pct = if zero_baseline {
        // No honest percent exists against a zero baseline. The row
        // says so with the flag, and the delta stays empty.
        None
    } else {
        Some((candidate - baseline) / baseline * 100.0)
    };
    let abs_ok = th.abs.map(|a| candidate - baseline > a).unwrap_or(true);
    let regressed = if zero_baseline {
        candidate > 0.0 && abs_ok
    } else {
        delta_pct.map(|d| d > th.pct && abs_ok).unwrap_or(false)
    };
    MetricRow {
        name,
        baseline: Some(baseline),
        candidate: Some(candidate),
        delta_pct,
        zero_baseline,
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
    compare_metric(name, Some(pick(bf)), Some(pick(cf)), th)
}

fn run_state_reason(label: &str, rec: &RunRecord) -> Option<String> {
    if rec.timed_out {
        Some(format!(
            "{label} run {} timed out; a timed-out run cannot support a verdict",
            rec.id
        ))
    } else if rec.exit_code != Some(0) {
        Some(format!(
            "{label} run {} did not exit cleanly (exit: {}); a failed run cannot support a verdict",
            rec.id,
            rec.exit_code
                .map(|c| c.to_string())
                .unwrap_or_else(|| "killed".into())
        ))
    } else {
        None
    }
}

/// Compare `candidate` against `baseline`. All compared metrics are
/// higher-is-worse (times, memory).
pub fn compare(baseline: &RunRecord, candidate: &RunRecord, th: Threshold) -> Comparison {
    let b = &baseline.metrics;
    let c = &candidate.metrics;
    let mut reasons: Vec<String> = Vec::new();

    // Run state gate: a failed or timed-out run on either side makes
    // the whole comparison inconclusive. It can never pass.
    if let Some(r) = run_state_reason("baseline", baseline) {
        reasons.push(r);
    }
    if let Some(r) = run_state_reason("candidate", candidate) {
        reasons.push(r);
    }

    // Compatibility gate: runs from unlike setups do not compare.
    let mut compatible = true;
    if baseline.hardware != candidate.hardware {
        compatible = false;
        reasons.push(format!(
            "hardware differs (baseline: {}; candidate: {}); the runs are not compatible",
            baseline.hardware, candidate.hardware
        ));
    }
    if baseline.profile != candidate.profile {
        compatible = false;
        reasons.push(format!(
            "profile differs (baseline: {}; candidate: {}); the runs are not compatible",
            baseline.profile, candidate.profile
        ));
    }
    if baseline.command != candidate.command {
        compatible = false;
        reasons.push("the runs used different commands; the runs are not compatible".to_string());
    }

    let mut rows = vec![
        compare_metric(
            "wall_time_ms",
            Some(b.wall_time_ms),
            Some(c.wall_time_ms),
            th,
        ),
        compare_metric("cpu_time_ms", b.cpu_time_ms, c.cpu_time_ms, th),
        compare_metric(
            "peak_working_set_bytes",
            b.peak_working_set_bytes.map(|v| v as f64),
            c.peak_working_set_bytes.map(|v| v as f64),
            th,
        ),
        compare_metric(
            "avg_working_set_bytes",
            b.avg_working_set_bytes.map(|v| v as f64),
            c.avg_working_set_bytes.map(|v| v as f64),
            th,
        ),
        compare_metric(
            "peak_private_bytes",
            b.peak_private_bytes.map(|v| v as f64),
            c.peak_private_bytes.map(|v| v as f64),
            th,
        ),
    ];

    // Missing core data is stated, not hidden. Wall time always
    // exists; the sampled metrics may not.
    for row in &rows {
        if row.baseline.is_none() || row.candidate.is_none() {
            reasons.push(format!(
                "metric {} is unavailable on one run; that metric was not compared",
                row.name
            ));
        }
        if row.zero_baseline && row.candidate.map(|v| v > 0.0).unwrap_or(false) {
            reasons.push(format!(
                "metric {} has a zero baseline; no percent delta can be stated",
                row.name
            ));
        }
    }

    match (&b.frame, &c.frame) {
        (Some(bf), Some(cf)) => {
            rows.push(frame_row("frame_avg_ms", bf, cf, |f| f.avg_ms, th));
            rows.push(frame_row("frame_p95_ms", bf, cf, |f| f.p95_ms, th));
            rows.push(frame_row("frame_p99_ms", bf, cf, |f| f.p99_ms, th));
            rows.push(frame_row("frame_max_ms", bf, cf, |f| f.max_ms, th));
            rows.push(frame_row("frame_spikes", bf, cf, |f| f.spikes as f64, th));
        }
        (None, None) => {}
        _ => {
            // Once the rows just vanished. Now the gap is a stated
            // reason and the verdict cannot be a clean pass.
            reasons.push(
                "frame data exists on only one run; frame metrics were not compared".to_string(),
            );
        }
    }

    let measured: Vec<String> = rows
        .iter()
        .filter(|r| r.baseline.is_some() && r.candidate.is_some())
        .map(|r| r.name.to_string())
        .collect();
    let regressions: Vec<String> = rows
        .iter()
        .filter(|r| r.regressed)
        .map(|r| r.name.to_string())
        .collect();

    let any_sampled_metric = rows
        .iter()
        .skip(1)
        .take(4)
        .any(|r| r.baseline.is_some() && r.candidate.is_some());
    if !any_sampled_metric {
        reasons.push(
            "no sampled memory or CPU metric exists on both runs; the data is too thin for a pass"
                .to_string(),
        );
    }

    let blocked = !run_is_clean(baseline)
        || !run_is_clean(candidate)
        || !compatible
        || !any_sampled_metric
        || (b.frame.is_some() != c.frame.is_some());
    let verdict = if blocked {
        Verdict::Inconclusive
    } else if regressions.is_empty() {
        Verdict::Pass
    } else {
        Verdict::Fail
    };
    if verdict == Verdict::Fail {
        reasons.push(format!("regressions in: {}", regressions.join(", ")));
    }

    Comparison {
        baseline_id: baseline.id.clone(),
        candidate_id: candidate.id.clone(),
        threshold_pct: th.pct,
        rows,
        passed: verdict == Verdict::Pass,
        verdict,
        reasons,
        measured,
        baseline_sample_count: b.sample_count,
        candidate_sample_count: c.sample_count,
        baseline_frame_count: b.frame.as_ref().map(|f| f.count).unwrap_or(0),
        candidate_frame_count: c.frame.as_ref().map(|f| f.count).unwrap_or(0),
        compatible,
        regressions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::summarize_frames;
    use crate::profiler::RunConfig;

    fn rec(tag: &str, wall_ms: f64, ws: u64, frames: Option<Vec<f64>>) -> RunRecord {
        rec_full(tag, wall_ms, ws, frames, false, Some(0))
    }

    fn rec_full(
        tag: &str,
        wall_ms: f64,
        ws: u64,
        frames: Option<Vec<f64>>,
        timed_out: bool,
        exit_code: Option<i32>,
    ) -> RunRecord {
        let cwd = std::env::current_dir().unwrap();
        let mut metrics = crate::profiler::Metrics {
            wall_time_ms: wall_ms,
            cpu_time_ms: Some(100.0),
            peak_working_set_bytes: Some(ws),
            avg_working_set_bytes: Some(ws),
            peak_private_bytes: Some(ws / 2),
            avg_private_bytes: Some(ws / 2),
            sample_count: 10,
            ..Default::default()
        };
        if let Some(f) = frames {
            metrics.frame = Some(summarize_frames(&f, None));
        }
        RunRecord::new(
            tag,
            "default",
            vec!["x".into()],
            RunConfig::default(),
            metrics,
            timed_out,
            exit_code,
            &cwd,
        )
    }

    #[test]
    fn detects_wall_time_regression() {
        let base = rec("base", 1000.0, 100_000, None);
        let cand = rec("cand", 1100.0, 100_000, None); // +10%
        let cmp = compare(
            &base,
            &cand,
            Threshold {
                pct: 5.0,
                abs: None,
            },
        );
        assert!(!cmp.passed);
        assert_eq!(cmp.verdict, Verdict::Fail);
        assert_eq!(cmp.regressions, vec!["wall_time_ms".to_string()]);
    }

    #[test]
    fn passes_when_within_threshold() {
        let base = rec("base", 1000.0, 100_000, None);
        let cand = rec("cand", 1030.0, 103_000, None); // +3%
        let cmp = compare(
            &base,
            &cand,
            Threshold {
                pct: 5.0,
                abs: None,
            },
        );
        assert!(cmp.passed);
        assert_eq!(cmp.verdict, Verdict::Pass);
        assert!(cmp.regressions.is_empty());
        assert!(cmp.measured.contains(&"wall_time_ms".to_string()));
        assert_eq!(cmp.baseline_sample_count, 10);
    }

    #[test]
    fn abs_threshold_gates_small_bases() {
        let base = rec("base", 10.0, 1_000, None);
        let cand = rec("cand", 12.0, 1_000, None); // +20% but +2ms
        let cmp = compare(
            &base,
            &cand,
            Threshold {
                pct: 5.0,
                abs: Some(5.0),
            },
        );
        assert!(cmp.passed);
        let cmp = compare(
            &base,
            &cand,
            Threshold {
                pct: 5.0,
                abs: Some(1.0),
            },
        );
        assert!(!cmp.passed);
    }

    #[test]
    fn frame_p99_regression_flagged() {
        let base = rec("base", 1000.0, 1000, Some(vec![16.0; 100]));
        let mut cand_frames = vec![16.0; 95];
        cand_frames.extend(vec![80.0; 5]); // p99 spikes
        let cand = rec("cand", 1000.0, 1000, Some(cand_frames));
        let cmp = compare(
            &base,
            &cand,
            Threshold {
                pct: 5.0,
                abs: None,
            },
        );
        assert!(!cmp.passed);
        assert!(cmp.regressions.contains(&"frame_p99_ms".to_string()));
    }

    #[test]
    fn memory_growth_flagged() {
        let base = rec("base", 1000.0, 100_000_000, None);
        let cand = rec("cand", 1000.0, 120_000_000, None); // +20% memory
        let cmp = compare(
            &base,
            &cand,
            Threshold {
                pct: 5.0,
                abs: None,
            },
        );
        assert!(cmp
            .regressions
            .contains(&"peak_working_set_bytes".to_string()));
        assert!(cmp
            .regressions
            .contains(&"avg_working_set_bytes".to_string()));
    }

    #[test]
    fn zero_baseline_is_labelled_not_infinite() {
        let row = compare_metric(
            "wall_time_ms",
            Some(0.0),
            Some(5.0),
            Threshold {
                pct: 5.0,
                abs: None,
            },
        );
        assert!(row.regressed);
        assert!(row.zero_baseline);
        assert_eq!(row.delta_pct, None);
        let zero_zero = compare_metric("wall_time_ms", Some(0.0), Some(0.0), Threshold::default());
        assert!(zero_zero.zero_baseline);
        assert!(!zero_zero.regressed);
        assert_eq!(zero_zero.delta_pct, None);
    }

    #[test]
    fn timed_out_candidate_is_inconclusive_never_pass() {
        let base = rec("base", 1000.0, 100_000, None);
        let cand = rec_full("cand", 900.0, 90_000, None, true, None);
        let cmp = compare(&base, &cand, Threshold::default());
        assert_eq!(cmp.verdict, Verdict::Inconclusive);
        assert!(!cmp.passed);
        assert!(cmp.reasons.iter().any(|r| r.contains("timed out")));
    }

    #[test]
    fn failed_candidate_is_inconclusive_never_pass() {
        let base = rec("base", 1000.0, 100_000, None);
        let cand = rec_full("cand", 900.0, 90_000, None, false, Some(1));
        let cmp = compare(&base, &cand, Threshold::default());
        assert_eq!(cmp.verdict, Verdict::Inconclusive);
        assert!(!cmp.passed);
    }

    #[test]
    fn incompatible_runs_are_inconclusive() {
        let base = rec("base", 1000.0, 100_000, None);
        let mut cand = rec("cand", 1000.0, 100_000, None);
        cand.profile = "other-profile".to_string();
        let cmp = compare(&base, &cand, Threshold::default());
        assert_eq!(cmp.verdict, Verdict::Inconclusive);
        assert!(!cmp.compatible);
        assert!(cmp.reasons.iter().any(|r| r.contains("profile differs")));
    }

    #[test]
    fn frame_data_on_one_side_is_inconclusive() {
        let base = rec("base", 1000.0, 100_000, Some(vec![16.0; 10]));
        let cand = rec("cand", 1000.0, 100_000, None);
        let cmp = compare(&base, &cand, Threshold::default());
        assert_eq!(cmp.verdict, Verdict::Inconclusive);
        assert!(cmp
            .reasons
            .iter()
            .any(|r| r.contains("frame data exists on only one run")));
    }

    #[test]
    fn missing_metrics_are_unavailable_not_zero() {
        let cwd = std::env::current_dir().unwrap();
        let bare = crate::profiler::Metrics {
            wall_time_ms: 100.0,
            ..Default::default()
        };
        let base = RunRecord::new(
            "base",
            "default",
            vec!["x".into()],
            RunConfig::default(),
            bare.clone(),
            false,
            Some(0),
            &cwd,
        );
        let cand = RunRecord::new(
            "cand",
            "default",
            vec!["x".into()],
            RunConfig::default(),
            bare,
            false,
            Some(0),
            &cwd,
        );
        let cmp = compare(&base, &cand, Threshold::default());
        let row = cmp
            .rows
            .iter()
            .find(|r| r.name == "peak_working_set_bytes")
            .unwrap();
        assert_eq!(row.baseline, None);
        assert_eq!(row.candidate, None);
        assert_eq!(cmp.verdict, Verdict::Inconclusive);
    }
}
