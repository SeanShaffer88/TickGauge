//! Metric aggregation: percentiles, summary statistics, and spike counting.

/// Linear-interpolation percentile over a slice of samples.
/// `p` is clamped to `[0.0, 100.0]`. Returns 0.0 for empty input.
pub fn percentile(samples: &[f64], p: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sorted: Vec<f64> = samples.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let p = p.clamp(0.0, 100.0);
    if sorted.len() == 1 {
        return sorted[0];
    }
    let rank = (p / 100.0) * (sorted.len() - 1) as f64;
    let lo = rank.floor() as usize;
    let hi = rank.ceil() as usize;
    if lo == hi {
        sorted[lo]
    } else {
        let frac = rank - lo as f64;
        sorted[lo] * (1.0 - frac) + sorted[hi] * frac
    }
}

/// Largest frame time (ms) a sample may hold and still count as data.
/// One hour is far above any real frame. A larger value is a bad read,
/// not a slow frame.
pub const MAX_FRAME_MS: f64 = 3_600_000.0;

/// True when `v` is a usable frame-time sample: finite, not negative,
/// and not above [`MAX_FRAME_MS`]. Every parse path and the summary
/// code use this one check, so bad samples cannot enter by any route.
pub fn valid_frame_sample(v: f64) -> bool {
    v.is_finite() && (0.0..=MAX_FRAME_MS).contains(&v)
}

/// Summary statistics for a series of frame/tick times (milliseconds).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct FrameStats {
    pub count: u64,
    pub avg_ms: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub min_ms: f64,
    pub max_ms: f64,
    /// Number of samples above `spike_threshold_ms`.
    pub spikes: u64,
    pub spike_threshold_ms: f64,
}

/// Summarize raw frame-time samples (ms). `spike_threshold_ms` marks spikes;
/// when `None`, a spike is any sample above `2 * average`.
pub fn summarize_frames(samples: &[f64], spike_threshold_ms: Option<f64>) -> FrameStats {
    // Drop bad samples first. A caller may hand in raw parsed values;
    // one bad value must not poison the average or the percentiles.
    let clean: Vec<f64> = samples
        .iter()
        .cloned()
        .filter(|&v| valid_frame_sample(v))
        .collect();
    if clean.is_empty() {
        return FrameStats::default();
    }
    let samples = &clean[..];
    let sum: f64 = samples.iter().sum();
    let avg = sum / samples.len() as f64;
    let threshold = spike_threshold_ms
        .filter(|t| valid_frame_sample(*t))
        .unwrap_or(avg * 2.0);
    let spikes = samples.iter().filter(|&&s| s > threshold).count() as u64;
    FrameStats {
        count: samples.len() as u64,
        avg_ms: avg,
        p50_ms: percentile(samples, 50.0),
        p95_ms: percentile(samples, 95.0),
        p99_ms: percentile(samples, 99.0),
        min_ms: samples.iter().cloned().fold(f64::INFINITY, f64::min),
        max_ms: samples.iter().cloned().fold(f64::NEG_INFINITY, f64::max),
        spikes,
        spike_threshold_ms: threshold,
    }
}

/// Mean of a slice; 0.0 for empty input.
pub fn mean(samples: &[f64]) -> f64 {
    if samples.is_empty() {
        0.0
    } else {
        samples.iter().sum::<f64>() / samples.len() as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentile_basic() {
        let data: Vec<f64> = (1..=100).map(|i| i as f64).collect();
        assert!((percentile(&data, 0.0) - 1.0).abs() < 1e-9);
        assert!((percentile(&data, 100.0) - 100.0).abs() < 1e-9);
        assert!((percentile(&data, 50.0) - 50.5).abs() < 1e-9);
        assert!((percentile(&data, 95.0) - 95.05).abs() < 1e-9);
        assert!((percentile(&data, 99.0) - 99.01).abs() < 1e-9);
    }

    #[test]
    fn percentile_unsorted_and_edges() {
        let data = vec![5.0, 1.0, 3.0];
        assert!((percentile(&data, 50.0) - 3.0).abs() < 1e-9);
        assert_eq!(percentile(&[], 95.0), 0.0);
        assert!((percentile(&[7.0], 99.0) - 7.0).abs() < 1e-9);
    }

    #[test]
    fn summarize_frames_stats() {
        let data: Vec<f64> = (1..=10).map(|i| i as f64 * 2.0).collect();
        let s = summarize_frames(&data, None);
        assert_eq!(s.count, 10);
        assert!((s.avg_ms - 11.0).abs() < 1e-9);
        assert!((s.min_ms - 2.0).abs() < 1e-9);
        assert!((s.max_ms - 20.0).abs() < 1e-9);
        assert_eq!(s.spikes, 0); // max 20 <= 2*avg (22)
    }

    #[test]
    fn summarize_frames_spike_threshold() {
        let data = vec![10.0, 10.0, 10.0, 50.0];
        let s = summarize_frames(&data, Some(16.6));
        assert_eq!(s.spikes, 1);
        assert!((s.spike_threshold_ms - 16.6).abs() < 1e-9);
        let auto = summarize_frames(&data, None); // avg = 20, 2*avg = 40
        assert_eq!(auto.spikes, 1);
    }

    #[test]
    fn summarize_empty() {
        let s = summarize_frames(&[], None);
        assert_eq!(s.count, 0);
        assert_eq!(s.avg_ms, 0.0);
    }

    #[test]
    fn summarize_drops_invalid_samples() {
        let data = vec![
            10.0,
            -5.0,
            f64::NAN,
            f64::INFINITY,
            20.0,
            MAX_FRAME_MS + 1.0,
        ];
        let s = summarize_frames(&data, None);
        assert_eq!(s.count, 2);
        assert!((s.avg_ms - 15.0).abs() < 1e-9);
        assert!((s.max_ms - 20.0).abs() < 1e-9);
    }

    #[test]
    fn summarize_all_invalid_is_empty() {
        let s = summarize_frames(&[-1.0, f64::NAN], None);
        assert_eq!(s.count, 0);
    }

    #[test]
    fn mean_works() {
        assert!((mean(&[2.0, 4.0]) - 3.0).abs() < 1e-9);
        assert_eq!(mean(&[]), 0.0);
    }
}
