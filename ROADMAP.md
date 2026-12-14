# Roadmap

TickGauge compares local performance runs. It reports an inconclusive result when runs cannot be compared. Version 0.2.1 ships Windows Setup and a portable ZIP, not an MSI. Inside either package, the program is still named `buildbench.exe` so existing scripts work.

## Checks completed here

- [x] Repeat a fixed workload on one machine. On a Linux x64 container,
  20 unchanged runs had 1.63% frame-average CV and 0.11% peak-working-set
  CV; p95, p99, max, and spike counts were much noisier. A controlled 20%
  slowdown was detected in all 20 comparisons at the current 5% threshold.
- [x] Check report parity in source and tests. The CLI and desktop both use
  the shared run and comparison renderers. A regression test checks that
  missing samples and incompatible commands produce an inconclusive reason.

## Still open on Windows 11 x64

- [ ] Calibrate thresholds with a representative Windows 11 workload. The
  synthetic Linux fixture produced false regression flags in 18 of 19
  unchanged-run comparisons at 5%, so this is evidence of noise, not a
  basis for changing the default.
- [ ] Run the same saved records through the desktop and CLI and compare the
  rendered results on Windows 11 x64. Shared code is verified; live GUI
  behavior is not.
- [ ] Install the current release, update it, and confirm old saved runs and
  scripts still work; then check uninstall and portable-move behavior.

[Usage and comparison rules](README.md) | [Change notes](CHANGELOG.md)
