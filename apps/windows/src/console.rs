//! `bin\pytty.exe` in the Windows packages: the console-subsystem front door on PATH. CLI
//! subcommands run here, so shells wait for them and see their output (the release app is a
//! GUI binary and gets neither). Anything else (`pytty`, `pytty --cwd .`) starts the app,
//! `..\pytty.exe`, with the same arguments and returns at once, as `code .` does.

use std::process::ExitCode;

fn main() -> ExitCode {
    if let Some(code) = pytty_cli::run(std::env::args_os()) {
        return code;
    }
    match start_app() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("pytty: {message}");
            ExitCode::FAILURE
        }
    }
}

fn start_app() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|err| format!("cannot find myself: {err}"))?;
    let app = exe
        .parent()
        .and_then(|bin| bin.parent())
        .map(|root| root.join("pytty.exe"))
        .filter(|app| app.is_file())
        .ok_or_else(|| format!("no pytty.exe in the folder above {}", exe.display()))?;
    // Detached from this console: the app outlives it and must not hold its handles.
    std::process::Command::new(&app)
        .args(std::env::args_os().skip(1))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|err| format!("cannot start {}: {err}", app.display()))
}
