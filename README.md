# TickGauge

Compare frame times, memory use, and speed between software builds.

**On this page:** [Start here](#start-here) · [Guide](#help-and-reference)

## Start here

Download the Windows release, or build from source with the steps below.

[Downloads](https://github.com/SeanShaffer88/TickGauge/releases)

Releases up to v0.1.0 use the older BuildBench name for their files. New releases use the TickGauge name for the product and the packages. The program file inside each package keeps the `buildbench.exe` name, so scripts and shortcuts that call it keep working.

TickGauge measures **frame times, memory footprints, and execution speed** across software and game builds to **flag performance regressions early**. It ships as a single portable Windows executable with both a **headless CLI** (for CI, scripts, and AI coding agents) and a **dark, dockable desktop GUI** with full parity. It runs **100% locally — zero telemetry, zero ads**.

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
| `TickGauge-Setup.exe` | Inno Setup script at `packaging/buildbench.iss` (see notes below) |
| `TickGauge-Setup.msi` | WiX v4/v5 bundle at `packaging/buildbench.wxs` |
| `TickGauge-Portable.zip` | zip the release `buildbench.exe` — fully portable, stores artifacts in `./.buildbench` next to the exe |

> Packaging note: this repo ships an MSI and a plain zip portable. That shape differs from the owner's standard release shape (Setup.exe + a PortableApps `.paf.exe` + SHA256SUMS.txt, no MSI). The three formats above stay as they are until the owner picks a new shape for this repo. No format was swapped in silence.

```powershell
cargo build --release --features gui --target x86_64-pc-windows-msvc
# Portable:
Compress-Archive target\x86_64-pc-windows-msvc\release\buildbench.exe TickGauge-Portable.zip
# Setup.exe:  iscc packaging\buildbench.iss
# Setup.msi:  candle packaging\buildbench.wxs && light buildbench.wixobj -o TickGauge-Setup.msi
```

Pushing a `v*.*.*` tag triggers `.github/workflows/release.yml`, which builds the Windows binary and publishes all three artifacts (`TickGauge-Setup.exe`, `TickGauge-Setup.msi`, `TickGauge-Portable.zip`) to the GitHub release automatically.

The app is portable by design: it writes only to a `.buildbench/` directory in the current working directory and never touches the network or registry.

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
buildbench report v1.1.0 --json # dump one run as JSON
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

The JSON report contains `status` (`pass`, `fail`, or `inconclusive`), `passed`, `reasons[]`, `measured[]`, sample counts, and per-metric `baseline`/`candidate`/`delta_pct`/`regressed` fields. A metric a run did not measure reports `null`, never zero. A metric with a zero baseline carries `"zero_baseline": true` and a `null` delta, because no honest percent exists.

## Testing

```bash
cargo test                                  # unit + e2e (cross-platform)
cargo check --target x86_64-pc-windows-msvc --features gui   # verify Windows GUI compiles
```

</details>

## Tested platforms and limits

- The CLI core and the full test suite run on Linux. The Windows GUI code compiles for `x86_64-pc-windows-msvc` and its unit tests run in CI on Windows.
- Not yet proven on a real Windows 11 x64 machine: the packaged GUI and CLI running the same fixture, and install, upgrade, uninstall, and portable-move tests with saved runs kept. Treat the Windows package proof as open until that test runs.
- Resource sampling reads process data on Linux and Windows. Other Unix systems run the target and time it, but memory and CPU fields report as unavailable.
- A run's kept stdout and stderr each cap at 1 MiB by default. Output past the cap is drained and dropped, and the run flags the stream as truncated.
- Frame samples must be finite, not negative, and at most 3,600,000 ms. Bad samples are dropped on every input shape.
