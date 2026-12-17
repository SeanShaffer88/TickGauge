# Changelog

## v0.2.2

- The Windows app and shortcuts include the Visual C++ runtime. A separate runtime install is not required.
- The desktop window opens on Windows.
- The run command writes one JSON object with `--json`. If it compares the run, the result is in `comparison`.
- Use a run's full ID or its tag to open a saved report.
- The Windows Setup uses CrimsonInstall. The portable ZIP still contains `buildbench.exe`.
- The installed desktop saves runs in `%LOCALAPPDATA%\TickGauge\.buildbench`. The CLI still uses the working directory or `--store`.
- Before you move from v0.2.1 Setup, back up your `.buildbench` folders outside the install folder. Uninstall v0.2.1 first. The new Setup does not replace the old Inno Setup or move its run folders.

## v0.2.1

- The release workflow no longer builds the MSI file.
- The release workflow no longer publishes the MSI file.
- The WiX source file is removed.
- The Setup.exe installer stays in the release.
- The Portable.zip file stays in the release.
- The portable shape does not change.

## v0.2.0

- TickGauge is now the product name.
- The tool shows the TickGauge name in help text, output, and JSON.
- The package files use the TickGauge name.
- The program file keeps the buildbench name.
- Old scripts keep working.
- Old run files keep loading.
- The runner reads stdout and stderr while the target runs.
- A loud target cannot block the runner.
- Kept output has a size limit.
- The run marks output that passes the limit.
- Kept samples have a count limit.
- A timeout kills the whole target tree.
- A cancel request kills the whole target tree.
- The kill hits no other program.
- A run with no samples reports its values as not available.
- The tool does not report a missing value as zero.
- All frame input paths reject bad samples.
- A bad sample is not finite, is negative, or is too large.
- A failed run cannot become the baseline.
- A timed-out run cannot become the baseline.
- A failed run cannot pass a comparison.
- A comparison can end as pass, fail, or not conclusive.
- The report states the reason for the result.
- The report states the sample counts.
- The report states what was measured.
- Runs with unlike hardware, profile, or command do not compare.
- A zero baseline has a clear label.
- The JSON delta for a zero baseline is null.
- Saves are atomic.
- A save cannot overwrite an old run.
- Two runs in one second get two ids.
- A run id cannot leave the run store.
- Saved records do not hold environment values.
- Saved records mask secret-shaped arguments.
- Exports mask secret values in old records too.
