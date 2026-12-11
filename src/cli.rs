//! Command-line interface for TickGauge.
//!
//! The binary file keeps the old `buildbench` name, so existing
//! scripts and automation keep working. The tool presents itself as
//! TickGauge in help text, output, and JSON.

use crate::compare::Threshold;
use crate::profiler::{run_target, RunConfig};
use crate::report::{comparison_json, render_comparison_console, render_run_console, run_json};
use crate::store::{RunRecord, Store};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "tickgauge",
    visible_alias = "buildbench",
    version,
    about = "TickGauge: measure frame times, memory, and execution speed across builds; flag performance regressions early. 100% local, zero telemetry."
)]
pub struct Cli {
    /// Directory for local artifacts (default: ./.buildbench)
    #[arg(long, global = true, value_name = "DIR")]
    pub store: Option<PathBuf>,
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Run a target executable/command under the profiler, save the run, and
    /// (when a baseline exists) compare and exit non-zero on regression.
    Run {
        /// Tag for this build/run (e.g. v1.4.2 or commit sha)
        #[arg(long, default_value = "run")]
        tag: String,
        /// Hardware/profile label stored with the run
        #[arg(long, default_value = "default")]
        profile: String,
        /// Working directory for the target
        #[arg(long, value_name = "DIR")]
        working_dir: Option<PathBuf>,
        /// Extra environment variables (KEY=VAL, repeatable)
        #[arg(long, value_name = "KEY=VAL")]
        env: Vec<String>,
        /// Kill the target after N seconds
        #[arg(long, value_name = "SECS")]
        timeout: Option<u64>,
        /// Resource sampling interval in milliseconds
        #[arg(long, default_value_t = 100)]
        sample_interval_ms: u64,
        /// File with frame-time output produced by the target (one ms value per line, key=value, or JSONL)
        #[arg(long, value_name = "FILE")]
        frame_log: Option<PathBuf>,
        /// Also parse frame times from the target's stdout
        #[arg(long)]
        frames_from_stdout: bool,
        /// Spike threshold in ms (default: 2x average frame time)
        #[arg(long, value_name = "MS")]
        spike_ms: Option<f64>,
        /// Regression threshold in percent (default 5.0)
        #[arg(long, default_value_t = 5.0)]
        threshold_pct: f64,
        /// Absolute regression floor for small baselines (optional)
        #[arg(long, value_name = "VALUE")]
        threshold_abs: Option<f64>,
        /// Save this run as the baseline
        #[arg(long)]
        baseline: bool,
        /// Compare against the current baseline even if none was just set
        #[arg(long)]
        compare: bool,
        /// Emit machine-readable JSON instead of the console table
        #[arg(long)]
        json: bool,
        /// The command to run (everything after --)
        #[arg(last = true, required = true, value_name = "CMD -- ARGS...")]
        cmd: Vec<String>,
    },
    /// Compare a saved run against the baseline (or another run)
    Compare {
        /// Candidate run id (or tag suffix)
        run_id: String,
        /// Baseline run id (default: current baseline)
        #[arg(long, value_name = "ID")]
        against: Option<String>,
        #[arg(long, default_value_t = 5.0)]
        threshold_pct: f64,
        #[arg(long, value_name = "VALUE")]
        threshold_abs: Option<f64>,
        #[arg(long)]
        json: bool,
    },
    /// List saved runs
    Runs {
        #[arg(long)]
        json: bool,
    },
    /// Show the current baseline
    Baseline {
        #[command(subcommand)]
        action: BaselineAction,
    },
    /// Print a stored run as a console summary or JSON report
    Report {
        run_id: String,
        #[arg(long)]
        json: bool,
    },
    /// Launch the desktop GUI (Windows, built with --features gui)
    Gui,
}

#[derive(Subcommand)]
pub enum BaselineAction {
    /// Show the current baseline id
    Show,
    /// Set a saved run as the baseline
    Set { run_id: String },
    /// Remove the baseline
    Clear,
}

/// Exit code for a comparison verdict: 0 pass, 1 fail, 2 inconclusive.
fn verdict_exit_code(cmp: &crate::compare::Comparison) -> ExitCode {
    match cmp.verdict {
        crate::compare::Verdict::Pass => ExitCode::SUCCESS,
        crate::compare::Verdict::Fail => ExitCode::from(1),
        crate::compare::Verdict::Inconclusive => ExitCode::from(2),
    }
}

fn parse_env(pairs: &[String]) -> Result<Vec<(String, String)>, String> {
    pairs
        .iter()
        .map(|p| {
            p.split_once('=')
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .ok_or_else(|| format!("invalid --env entry '{p}' (expected KEY=VAL)"))
        })
        .collect()
}

fn resolve_run_id(store: &Store, id_or_tag: &str) -> Result<String, String> {
    // Match against the saved records only. Raw input never becomes a
    // file path here; the store guard checks ids again on load.
    let mut matches: Vec<String> = store
        .list_runs()
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|r| r.id.ends_with(&format!("_{id_or_tag}")) || r.tag == id_or_tag)
        .map(|r| r.id)
        .collect();
    match matches.len() {
        1 => Ok(matches.remove(0)),
        0 => Err(format!("no run found matching '{id_or_tag}'")),
        _ => Err(format!(
            "'{id_or_tag}' is ambiguous ({} matches)",
            matches.len()
        )),
    }
}

pub fn run() -> ExitCode {
    match run_inner() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("tickgauge: error: {e}");
            ExitCode::from(2)
        }
    }
}

fn run_inner() -> Result<ExitCode, String> {
    let cli = Cli::parse();
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let store = Store::new(cli.store.clone().unwrap_or_else(|| cwd.join(".buildbench")));

    match cli.command {
        Commands::Run {
            tag,
            profile,
            working_dir,
            env,
            timeout,
            sample_interval_ms,
            frame_log,
            frames_from_stdout,
            spike_ms,
            threshold_pct,
            threshold_abs,
            baseline,
            compare,
            json,
            cmd,
        } => {
            let env = parse_env(&env)?;
            let cfg = RunConfig {
                command: cmd.clone(),
                working_dir,
                env,
                timeout_secs: timeout,
                sample_interval_ms,
                frame_log,
                frames_from_stdout,
                spike_ms,
                ..RunConfig::default()
            };
            let outcome = run_target(&cfg).map_err(|e| format!("failed to run target: {e}"))?;
            let rec = RunRecord::new(
                &tag,
                &profile,
                cmd,
                cfg,
                outcome.metrics,
                outcome.timed_out,
                outcome.exit_code,
                &cwd,
            );
            let id = store.save_run(&rec).map_err(|e| e.to_string())?;

            // A failed or timed-out run is saved as diagnostics only.
            // It never becomes the baseline, even when asked.
            let run_clean = crate::store::run_is_clean(&rec);
            let mut baseline_set = false;
            if baseline {
                if run_clean {
                    store.set_baseline(&id).map_err(|e| e.to_string())?;
                    baseline_set = true;
                } else {
                    eprintln!(
                        "tickgauge: note: run {id} {} and was not set as the baseline; a baseline must finish on time with exit code 0",
                        if outcome.timed_out { "timed out" } else { "did not exit with code 0" }
                    );
                }
            }

            if json {
                println!("{}", serde_json::to_string_pretty(&run_json(&rec)).unwrap());
            } else {
                println!("{}", render_run_console(&rec));
            }
            println!("saved run: {id}");

            let baseline_id = if baseline_set {
                Some(id.clone())
            } else if baseline {
                // The asked-for baseline was refused. Compare against
                // the prior baseline, if one exists.
                store.baseline_id().map_err(|e| e.to_string())?
            } else {
                store.baseline_id().map_err(|e| e.to_string())?
            };
            if compare || baseline_id.is_some() {
                if let Some(bid) = baseline_id {
                    if bid != id {
                        let base = store.load_run(&bid).map_err(|e| e.to_string())?;
                        let cmp = crate::compare::compare(
                            &base,
                            &rec,
                            Threshold {
                                pct: threshold_pct,
                                abs: threshold_abs,
                            },
                        );
                        if json {
                            println!(
                                "{}",
                                serde_json::to_string_pretty(&comparison_json(&cmp)).unwrap()
                            );
                        } else {
                            println!("{}", render_comparison_console(&cmp));
                        }
                        return Ok(verdict_exit_code(&cmp));
                    }
                }
            }
            // A run that failed or timed out, with no comparison to
            // report, still exits non-zero: it did not succeed.
            if outcome.timed_out || outcome.exit_code != Some(0) {
                return Ok(ExitCode::from(1));
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Compare {
            run_id,
            against,
            threshold_pct,
            threshold_abs,
            json,
        } => {
            let cand_id = resolve_run_id(&store, &run_id)?;
            let base_id = match against {
                Some(a) => resolve_run_id(&store, &a)?,
                None => store
                    .baseline_id()
                    .map_err(|e| e.to_string())?
                    .ok_or("no baseline set (use `tickgauge baseline set <id>` or --against)")?,
            };
            let cand = store.load_run(&cand_id).map_err(|e| e.to_string())?;
            let base = store.load_run(&base_id).map_err(|e| e.to_string())?;
            let cmp = crate::compare::compare(
                &base,
                &cand,
                Threshold {
                    pct: threshold_pct,
                    abs: threshold_abs,
                },
            );
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&comparison_json(&cmp)).unwrap()
                );
            } else {
                println!("{}", render_comparison_console(&cmp));
            }
            Ok(verdict_exit_code(&cmp))
        }
        Commands::Runs { json } => {
            let runs = store.list_runs().map_err(|e| e.to_string())?;
            if json {
                let v: Vec<_> = runs.iter().map(run_json).collect();
                println!("{}", serde_json::to_string_pretty(&v).unwrap());
            } else if runs.is_empty() {
                println!("no saved runs in {}", store.root.display());
            } else {
                for r in &runs {
                    let peak = r
                        .metrics
                        .peak_working_set_bytes
                        .map(|v| format!("{v}B"))
                        .unwrap_or_else(|| "unavailable".to_string());
                    println!(
                        "{}  tag={:<16} wall={:.1}ms  peak_ws={}  {}",
                        r.id, r.tag, r.metrics.wall_time_ms, peak, r.created_at
                    );
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Baseline { action } => match action {
            BaselineAction::Show => match store.baseline_id().map_err(|e| e.to_string())? {
                Some(id) => {
                    println!("baseline: {id}");
                    Ok(ExitCode::SUCCESS)
                }
                None => {
                    println!("no baseline set");
                    Ok(ExitCode::SUCCESS)
                }
            },
            BaselineAction::Set { run_id } => {
                let id = resolve_run_id(&store, &run_id)?;
                store.set_baseline(&id).map_err(|e| e.to_string())?;
                println!("baseline set to {id}");
                Ok(ExitCode::SUCCESS)
            }
            BaselineAction::Clear => {
                store.clear_baseline().map_err(|e| e.to_string())?;
                println!("baseline cleared");
                Ok(ExitCode::SUCCESS)
            }
        },
        Commands::Report { run_id, json } => {
            let id = resolve_run_id(&store, &run_id)?;
            let rec = store.load_run(&id).map_err(|e| e.to_string())?;
            if json {
                println!("{}", serde_json::to_string_pretty(&run_json(&rec)).unwrap());
            } else {
                println!("{}", render_run_console(&rec));
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Gui => {
            #[cfg(all(windows, feature = "gui"))]
            {
                crate::ui::run_gui()
            }
            #[cfg(not(all(windows, feature = "gui")))]
            {
                Err("GUI requires Windows and a build with `--features gui`".to_string())
            }
        }
    }
}
