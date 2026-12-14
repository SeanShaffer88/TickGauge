# Windows candidate checks

The candidate build does not publish or install TickGauge. Use the exact packages from the stage job, or build from a clean checkout with the pinned installer tool:

```powershell
./packaging/Build-WindowsCandidate.ps1 -CompilerPath <verified-compiler> -OutputDir <new-folder-outside-repo>
```

The portable ZIP still contains only `buildbench.exe`. Setup adds two shortcuts. **TickGauge** opens the desktop interface and uses `%LOCALAPPDATA%\TickGauge\.buildbench` to save runs. **TickGauge CLI** shows help. A desktop shortcut is optional. Scripts that run `buildbench.exe` keep their current work folder and `--store` behavior.

Before changing from the v0.2.1 Inno Setup, back up the existing `.buildbench` folders that you want to keep. Their location depends on where you ran the program. Setup should refuse to install over a registered Inno copy and ask you to uninstall first. It does not move or delete old run folders. To use saved runs in the new desktop shortcut, copy a verified backup to its user data folder.

## Before publication

1. Check the version, source commit, compiler commit, and both package hashes in the stage report.
2. In Windows 11 x64, install v0.2.1. Keep a test run and an unrelated file. Check that the candidate refuses to replace the installed copy. Back up the run, uninstall v0.2.1, and test a clean candidate install.
3. With a normal Windows account, try both Start Menu shortcuts and the optional desktop shortcut. Open the same saved runs from the desktop and CLI. Check the portable ZIP in a new folder.
4. Reinstall and uninstall through Windows Settings. Check that saved runs and unrelated files still exist. Test both install scopes that Setup offers.
5. Measure a representative Windows workload before changing default thresholds. Do not infer runtime behavior from a green build.
