# Developer Notes — trustworthy benchmarks batch

Technical notes for the `fix/trustworthy-benchmarks` change set. The
user-facing change list lives in `CHANGELOG.md`; this file holds the
design detail.

## Profiler (`src/profiler.rs`)

- stdout and stderr each get a drain thread at spawn time. The reader
  keeps at most `max_capture_bytes` (default 1 MiB) and flags the rest
  as truncated. The child can never block on a full pipe.
- The sampler stops at `max_samples` (default 10,000) and the run
  sets `sample_limit_hit`.
- `run_target_cancellable` takes a shared `Arc<AtomicBool>`. The old
  `run_target` signature stays and passes a fresh flag.
- On Unix the child spawns with `process_group(0)`, so it leads a new
  group. Tree kill scans `/proc` for that group id and kills each
  member by pid; on Windows it uses `taskkill /T /F`. Only the owned
  tree is touched.
- `Metrics` memory/CPU fields are now `Option`. Serde loads the old
  plain numbers as `Some(..)`, so pre-change records still parse.
  `RunConfig` grew two fields with serde defaults for the same reason.

## Frame samples (`src/metrics.rs`, `src/profiler.rs`)

- One check, `valid_frame_sample`: finite, `0 <= v <= 3_600_000`.
- All parse paths use it, including the `=`/`:` separator path that
  once skipped validation, and `summarize_frames` filters its input
  so a direct caller cannot poison the statistics either.

## Comparison (`src/compare.rs`, `src/report.rs`)

- `Comparison` carries a `Verdict` (pass/fail/inconclusive), a reason
  list, the measured metric names, resource and frame sample counts
  for both runs, and a compatibility flag. `passed` remains for older
  readers and is true only for a pass verdict.
- Gates, in order: run state (timed out or non-zero exit on either
  side), compatibility (hardware, profile, command), frame presence
  mismatch, and sampled-data presence. Any gate failure makes the
  result inconclusive, never a pass.
- Zero baseline: `delta_pct` is `None`, `zero_baseline` is true, and
  a positive candidate still counts as a regression. JSON writes the
  delta as `null` plus the flag; the console prints `zero-base`.
- CLI exit codes: 0 pass, 1 fail (or the target run itself failed),
  2 inconclusive or usage error.

## Store (`src/store.rs`)

- Writes go to a `.tmp-*` file in the same directory, are synced, and
  are renamed into place. Run saves refuse to overwrite: the rename
  step is a hard link, which fails if the target exists.
- Run ids are `stamp_tag_pid_counter_subsec`. The counter is a
  process-wide atomic; the sub-second part comes from the same clock
  read as the stamp.
- `validate_store_id` rejects separators, parent steps, and any
  character outside `[A-Za-z0-9._-]` before an id reaches the file
  system. `resolve_run_id` in the CLI no longer builds a path from
  raw input at all; it matches saved records.
- `set_baseline` refuses a record that timed out or did not exit 0.
  The CLI and the GUI both surface that refusal instead of dropping
  it in silence.
- Redaction runs at record creation and again in `run_json`, so
  records written by older versions export clean. Env values are
  replaced with `<redacted>` (keys stay); secret-shaped argv values
  are masked by `redact_command`.

## Names and packaging

- The crate, library, and binary names stay `buildbench`. That is a
  deliberate compatibility choice: user scripts, the e2e harness, and
  the installer payload all reference the file name. The product
  presents as TickGauge in the CLI name (with `buildbench` as a
  visible alias), the GUI title, JSON (`"tool": "tickgauge"`), and
  the package file names.
- Inno `AppId` and the WiX component GUID did not change, so an
  upgrade from a BuildBench-named install lands in place. The Inno
  install folder and Start menu group now use the TickGauge name.
- Packaging conflict, left open on purpose: the release still builds
  an MSI and a plain zip portable. The owner's standard shape is
  Setup.exe + `.paf.exe` + SHA256SUMS.txt with no MSI. This batch
  renames the three existing artifacts and changes nothing else
  about the packaging system.

## CI

- The Windows job now runs `cargo test` for the MSVC target instead
  of building the tests with `--no-run`. The `sh`-based e2e fixtures
  are Unix-only by `cfg` and say so in the workflow comment.

## Not verified here

- No Windows 11 x64 machine was available. The packaged GUI + CLI
  same-fixture proof and the install/upgrade/uninstall/portable-move
  proof are still owed. `cargo check --target
  x86_64-pc-windows-msvc --features gui` passes from Linux; a compile
  check is not a runtime proof.
- Inno, WiX, and the release workflow were edited as text and not
  executed. The three artifacts were not built from this commit.

## Release v0.2.0

- Release base: main at merge commit 4b685cc (PR #4).
- Version sources: Cargo.toml, Cargo.lock (buildbench package), packaging/buildbench.iss, and packaging/buildbench.wxs, all set to 0.2.0. Prior release was v0.1.0, so 0.2.0 is the next minor.
- Release mechanics: pushing tag v0.2.0 triggers .github/workflows/release.yml on windows-latest. It builds and publishes TickGauge-Setup.exe, TickGauge-Setup.msi, and TickGauge-Portable.zip. The binary inside keeps the buildbench name for compatibility.
- Still Unverified: the packaged Windows 11 x64 proof (GUI and CLI run, save, compare on one fixture; install, upgrade, uninstall, portable move). The tag run is the first build of these artifacts from this code.
- Open call: the artifact set still uses an MSI and a plain zip, not SEAN's standing Setup + .paf.exe + SHA256SUMS shape. Left as-is for this release per the earlier flag.
