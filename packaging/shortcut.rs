//! Installed shortcuts. The portable archive keeps the original buildbench.exe.

use std::{
    env, io,
    path::PathBuf,
    process::{Command, ExitCode},
};

fn launch() -> io::Result<bool> {
    let mut tool = env::current_exe()?;
    tool.set_file_name("buildbench.exe");
    if cfg!(cli_help) {
        return Command::new(tool)
            .arg("--help")
            .status()
            .map(|status| status.success());
    }

    // Do not use the install directory as a run store. A normal user cannot
    // write to Program Files. The portable executable keeps its existing
    // working-directory behavior for old scripts and saved runs.
    let profile = env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA is not set"))?;
    let data = PathBuf::from(profile).join("TickGauge");
    if !data.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "LOCALAPPDATA is not an absolute path",
        ));
    }
    std::fs::create_dir_all(&data)?;
    Command::new(tool).arg("gui").current_dir(data).spawn()?;
    Ok(true)
}

fn main() -> ExitCode {
    match launch() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("TickGauge could not start: {error}");
            ExitCode::FAILURE
        }
    }
}
