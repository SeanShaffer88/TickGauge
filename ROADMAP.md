# Roadmap

TickGauge compares local performance runs. It reports an inconclusive result when runs cannot be compared. Version 0.2.1 ships Windows Setup and a portable ZIP, not an MSI. Inside either package, the program is still named `buildbench.exe` so existing scripts work.

## Next checks

- Repeat a fixed workload on the same machine. Record how much frame times and memory vary before choosing thresholds that flag a real slowdown without flagging normal noise.
- Compare the desktop and command-line reports for the same data. Both should explain missing samples and why a run cannot be compared.
- Check that old saved runs and scripts still work after a Windows update install.

[Usage and comparison rules](README.md) | [Change notes](CHANGELOG.md)
