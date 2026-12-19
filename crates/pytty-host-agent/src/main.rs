//! `pytty-host-agent --socket-fd=N`: started on the host by a sandboxed pytty through
//! `flatpak-spawn --host --forward-fd=N`, it opens PTYs and runs shells on the host and
//! answers over the socket until pytty goes away. The protocol lives in
//! `pytty_pty::remote`, next to the client that speaks it.
//!
//! `pytty-host-agent --scope-exec PROGRAM ARGV0 [ARG...]` is the launcher that the agent
//! starts for each pane (see `pytty_pty::scope`).
//!
//! `pytty-host-agent --ptyd --socket PATH` is the persistent daemon (`pytty_pty::daemon`,
//! `pytty-ptyd` in the native packages): the Flatpak has this one static binary to run on
//! the host, so it is the daemon there too.

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    use std::path::Path;

    let mut args = std::env::args_os().skip(1).peekable();
    if args.next_if(|arg| arg == pytty_pty::scope::FLAG).is_some() {
        return pytty_pty::scope::run(args);
    }
    let served = if args.next_if(|arg| arg == "--ptyd").is_some() {
        pytty_pty::daemon::run(args)
    } else {
        // Hosts without systemd have no user manager to ask for scopes.
        let launcher = Path::new("/run/systemd/system")
            .exists()
            .then_some(Path::new("/proc/self/exe"));
        pytty_pty::flatpak::socket_from_args(args)
            .and_then(|socket| pytty_pty::flatpak::serve(socket, launcher))
    };
    match served {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("pytty-host-agent: {err}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("pytty-host-agent is only used by pytty's Flatpak build on Linux");
    std::process::ExitCode::FAILURE
}
