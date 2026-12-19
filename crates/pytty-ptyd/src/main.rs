//! `pytty-ptyd --socket PATH`: the daemon that owns pytty's terminals and the programs in
//! them, so they outlive the app (`[restore] processes`). The app starts it on demand and
//! attaches to it; it exits when its last session ended and no app is connected. All of it
//! lives in `pytty_pty::daemon`, next to the client that speaks to it.
//!
//! `pytty-ptyd --scope-exec PROGRAM ARGV0 [ARG...]` (Linux) is the launcher the daemon
//! starts each program through on a systemd host (see `pytty_pty::scope`).

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    #[allow(unused_mut)]
    let mut args = std::env::args_os().skip(1).peekable();
    #[cfg(target_os = "linux")]
    if args.next_if(|arg| arg == pytty_pty::scope::FLAG).is_some() {
        return pytty_pty::scope::run(args);
    }
    match pytty_pty::daemon::run(args) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("pytty-ptyd: {err}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("pytty-ptyd runs on macOS and Linux only");
    std::process::ExitCode::FAILURE
}
