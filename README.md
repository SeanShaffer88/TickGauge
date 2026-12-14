# TickGauge

Compare frame times, memory use, and speed between software builds.

**On this page:** [Start here](#start-here) · [Guide](#help-and-reference)

## Start here

Download the Windows release, or build from source with the steps below.

[Downloads](https://github.com/SeanShaffer88/TickGauge/releases)

Releases up to v0.1.0 use the older BuildBench name for their files. New releases use the TickGauge name for the product and the packages. The program file keeps the `buildbench.exe` name for existing scripts.

TickGauge measures **frame times, memory footprints, and execution speed** across software and game builds to **flag performance regressions early**. It includes a command-line tool for scripts and a desktop interface. TickGauge stores its data locally and has no telemetry.

## Help and reference

<details>
<summary>Usage and troubleshooting</summary>

## Features

- Launch any target executable or test command with configurable arguments, working directory, environment variables, and timeouts.
- Sample wall-clock time, CPU time/usage, peak & average working set and private bytes while the target runs.
- Frame/tick timing metrics: average, p50, p95, p99, min/max, and spike counts — ingested from a log file (`--frame-log`) or the target's stdout (`--frames-from-stdout`).
- Save every run as a structured JSON artifact (`.buildbench/runs/*.json`) tagged with build tag, git commit, timestamp, hardware, and profile label. Saves are atomic, run ids never collide, and a failed or timed-out run can never become the baseline.
- Compare any candidate against a saved baseline and flag regressions over a configurable percent/absolute threshold. A comparison ends as pass, fail, or inconclusive, and the report states the reason, the sample counts, and what was measured. Runs from unlike hardware, profiles, or commands do not compare.
- A noisy target cannot stall the tool: stdout and stderr drain while the target runs, kept output has a size cap, and a timeout or cancel kills only the target's own process tree.
- Human-readable console table **and** machine-readable JSON report; **exit code 1 on regression** so CI/AI agents can react immediately.
- Win32 GUI (Windows, `--features gui`): Gruvbox Dark / charcoal-crimson palette, collapsible drawer dock, plain-English tooltips.

## Install / Build

Requires the Rust toolchain. Windows 10/11 for the GUI and full memory sampling; the CLI core is cross-platform.

```powershell
# CLI only
cargo build --release

# CLI + desktop GUI
cargo build --release --features gui --target x86_64-pc-windows-msvc
```

## GUI

```bash
buildbench gui
```

Dark charcoal/crimson (Gruvbox Dark-inspired) window with a dockable left panel of collapsible drawers (Target, Run options, Actions), a results list, status bar, and plain-English tooltips on every control. The desktop and CLI use the same report code. The packaged desktop still needs a same-record check on Windows 11 x64.

## Project layout

```
src/
  main.rs        entry point
  lib.rs         module root
  cli.rs         clap CLI (run / compare / runs / baseline / report / gui)
  profiler.rs    process runner, memory/CPU sampler, timeout, frame-log ingest
  metrics.rs     percentile + frame statistics aggregation
  store.rs       JSON artifact store + baseline pointer
  compare.rs     baseline comparison & regression thresholds
  report.rs      console table + JSON reporters
  ui.rs          Win32 GUI (Windows, feature "gui")
  util.rs        timestamps, hardware label, git commit capture
tests/e2e.rs     end-to-end runner/compare tests
```

## Windows packages

| Package | Use |
| --- | --- |
| `TickGauge-v0.2.2-x64-Setup.exe` | Install with CrimsonInstall. Start Menu shortcuts open TickGauge or show CLI help. The desktop shortcut is optional. |
| `TickGauge-Portable.zip` | Extract `buildbench.exe` and run it from a writable folder. It saves runs in `.buildbench` under the current working directory unless you set `--store`. |

The installed desktop saves runs in `%LOCALAPPDATA%\TickGauge\.buildbench`. The CLI still uses the working directory or `--store`. There is no MSI.

### Move from v0.2.1 Setup

1. Back up the `.buildbench` folders you want to keep. They are in the folders where you ran TickGauge. Keep the backup outside the install folder.
2. Uninstall v0.2.1 in Windows Settings. The new Setup refuses to replace a registered Inno Setup installation. It does not move the old run folders.
3. Install v0.2.2. To open the old runs from the installed desktop, copy the saved `.buildbench` folder into `%LOCALAPPDATA%\TickGauge` for that Windows account.

### Test a candidate

See [Windows candidate checks](packaging/README.md) for the build and test steps. GitHub Actions stages the Windows packages for testing. The stage workflow does not publish a release.

## Privacy

Zero telemetry, zero network calls, no accounts. All data stays in local `.buildbench/` JSON artifacts.

Saved records do not hold secrets. Environment values are dropped from saved records, and arguments that look like secrets (a value after a flag such as `--token`, or a `KEY=value` part with a secret-shaped key) are masked in saved records and in JSON exports. Records saved by older versions still load, and exports mask their values too.

## License

MIT — see [LICENSE](LICENSE).

</details>

<details>
<summary>Build, tests and automation</summary>

## CLI usage

```bash
# Run a build, save it, and make it the baseline
buildbench run --tag v1.0.0 --baseline -- .

# Run a candidate build; auto-compares against the baseline, exit 1 on regression
buildbench run --tag v1.1.0 --timeout 60 --env MODE=release -- .

# Machine-readable output for agents/CI
buildbench run --tag v1.1.0 --json -- .

# Frame times from a log the engine writes (one ms value per line, key=value, or JSONL)
buildbench run --tag v1.1.0 --frame-log ./logs/frames.log -- .

# Compare any two saved runs explicitly
buildbench compare v1.1.0 --against v1.0.0 --threshold-pct 3.0

# Manage artifacts
buildbench runs                 # list saved runs
buildbench baseline show        # show current baseline
buildbench baseline set v1.0.0  # point baseline at a run
buildbench report v1.1.0 --json # use a tag or the full run ID
buildbench gui                  # desktop UI (Windows, --features gui)
```

### Frame log formats

Any of these per line work: `16.7`, `frame_ms=16.7`, `frametime: 16.7`, `frame 16.7`, or JSONL `{"frame_ms": 16.7}`.

### Exit codes

| Code | Meaning |
|------|---------|
| 0 | Success, no regression |
| 1 | Performance regression detected, or the target run itself failed or timed out |
| 2 | Usage error / target failed to launch, or the comparison was inconclusive |

### AI-agent / CI workflow

```bash
buildbench run --tag "$GIT_SHA" --baseline -- .
# ... build candidate ...
buildbench run --tag "$CANDIDATE_SHA" --json -- . || echo "REGRESSION: see JSON report above"
```

`run --json` writes one JSON object. If the run includes a comparison, its result is in the `comparison` field. `compare --json` writes the comparison by itself.

The JSON comparison contains `status` (`pass`, `fail`, or `inconclusive`), `passed`, `reasons[]`, `measured[]`, sample counts, and per-metric `baseline`/`candidate`/`delta_pct`/`regressed` fields. A metric a run did not measure reports `null`, never zero. A metric with a zero baseline carries `"zero_baseline": true` and a `null` delta, because no honest percent exists.

## Testing

```bash
cargo test                                  # unit + e2e (cross-platform)
cargo check --target x86_64-pc-windows-msvc --features gui   # verify Windows GUI compiles
```

</details>

## Tested platforms and limits

- The CLI core and the full test suite run on Linux. The Windows GUI code compiles for `x86_64-pc-windows-msvc` and its unit tests run in CI on Windows.
- Not yet proven on a real Windows 11 x64 machine: the packaged desktop and CLI running the same fixture, migration from v0.2.1, and install, reinstall, uninstall, and portable-move tests with saved runs kept. Treat the Windows package proof as open until that test runs.
- Resource sampling reads process data on Linux and Windows. Other Unix systems run the target and time it, but memory and CPU fields report as unavailable.
- A run's kept stdout and stderr each cap at 1 MiB by default. Output past the cap is drained and dropped, and the run flags the stream as truncated.
- Frame samples must be finite, not negative, and at most 3,600,000 ms. Bad samples are dropped on every input shape.
