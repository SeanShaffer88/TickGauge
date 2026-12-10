# TickGauge

Compare frame times, memory use, and speed between software builds.

**On this page:** [Start here](#start-here) · [Guide](#help-and-reference)

## Start here

Download the Windows release. Its files use the older BuildBench name.

[Downloads](https://github.com/SeanShaffer88/TickGauge/releases)

BuildBench measures **frame times, memory footprints, and execution speed** across software and game builds to **flag performance regressions early**. It ships as a single portable Windows executable with both a **headless CLI** (for CI, scripts, and AI coding agents) and a **dark, dockable desktop GUI** with full parity. It runs **100% locally — zero telemetry, zero ads**.

## Help and reference

<details>
<summary>Usage and troubleshooting</summary>

## Features

- Launch any target executable or test command with configurable arguments, working directory, environment variables, and timeouts.
- Sample wall-clock time, CPU time/usage, peak & average working set and private bytes while the target runs.
- Frame/tick timing metrics: average, p50, p95, p99, min/max, and spike counts — ingested from a log file (`--frame-log`) or the target's stdout (`--frames-from-stdout`).
- Save every run as a structured JSON artifact (`.buildbench/runs/*.json`) tagged with build tag, git commit, timestamp, hardware, and profile label.
- Compare any candidate against a saved baseline and flag regressions over a configurable percent/absolute threshold.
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

Dark charcoal/crimson (Gruvbox Dark-inspired) window with a dockable left panel of collapsible drawers (Target, Run options, Actions), a results list, status bar, and plain-English tooltips on every control. Run / Save-as-Baseline / Compare mirror the CLI exactly.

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

## Release packaging

All artifacts are produced from a single release binary; no installer frameworks are required at runtime.

| Artifact | How |
|----------|-----|
| `BuildBench-Setup.exe` | Inno Setup script at `packaging/buildbench.iss` (see notes below) |
| `BuildBench-Setup.msi` | WiX v4/v5 bundle at `packaging/buildbench.wxs` |
| `BuildBench-Portable.zip` | zip the release `buildbench.exe` — fully portable, stores artifacts in `./.buildbench` next to the exe |

```powershell
cargo build --release --features gui --target x86_64-pc-windows-msvc
# Portable:
Compress-Archive target\x86_64-pc-windows-msvc\release\buildbench.exe BuildBench-Portable.zip
# Setup.exe:  iscc packaging\buildbench.iss
# Setup.msi:  candle packaging\buildbench.wxs && light buildbench.wixobj -o BuildBench-Setup.msi
```

Pushing a `v*.*.*` tag triggers `.github/workflows/release.yml`, which builds the Windows binary and publishes all three artifacts (`BuildBench-Setup.exe`, `BuildBench-Setup.msi`, `BuildBench-Portable.zip`) to the GitHub release automatically.

The app is portable by design: it writes only to a `.buildbench/` directory in the current working directory and never touches the network or registry.

## Privacy

Zero telemetry, zero network calls, no accounts. All data stays in local `.buildbench/` JSON artifacts.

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
buildbench report v1.1.0 --json # dump one run as JSON
buildbench gui                  # desktop UI (Windows, --features gui)
```

### Frame log formats

Any of these per line work: `16.7`, `frame_ms=16.7`, `frametime: 16.7`, `frame 16.7`, or JSONL `{"frame_ms": 16.7}`.

### Exit codes

| Code | Meaning |
|------|---------|
| 0 | Success, no regression |
| 1 | Performance regression detected |
| 2 | Usage error / target failed to launch |

### AI-agent / CI workflow

```bash
buildbench run --tag "$GIT_SHA" --baseline -- .
# ... build candidate ...
buildbench run --tag "$CANDIDATE_SHA" --json -- . || echo "REGRESSION: see JSON report above"
```

The JSON report contains `passed`, `regressions[]`, and per-metric `baseline`/`candidate`/`delta_pct`/`regressed` fields.

## Testing

```bash
cargo test                                  # unit + e2e (cross-platform)
cargo check --target x86_64-pc-windows-msvc --features gui   # verify Windows GUI compiles
```

</details>
