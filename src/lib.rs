//! BuildBench: measure frame times, memory footprints, and execution speed
//! across software/game builds to flag performance regressions early.
//! Fully offline, portable, zero telemetry.

pub mod cli;
pub mod compare;
pub mod metrics;
pub mod profiler;
pub mod report;
pub mod store;
pub mod util;

#[cfg(all(windows, feature = "gui"))]
pub mod ui;
