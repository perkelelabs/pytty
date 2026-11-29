//! `kukka-host-agent --socket-fd=N`: started on the host by a sandboxed kukka through
//! `flatpak-spawn --host --forward-fd=N`, it opens PTYs and runs shells on the host and
//! answers over the socket until kukka goes away. The protocol lives in
//! `kukka_pty::remote`, next to the client that speaks it.
//!
//! `kukka-host-agent --scope-exec PROGRAM ARGV0 [ARG...]` is the launcher that the agent
//! starts for each pane (see `kukka_pty::scope`).
//!
//! `kukka-host-agent --ptyd --socket PATH` is the persistent daemon (`kukka_pty::daemon`,
//! `kukka-ptyd` in the native packages): the Flatpak has this one static binary to run on
//! the host, so it is the daemon there too.

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    use std::path::Path;

    let mut args = std::env::args_os().skip(1).peekable();
    if args.next_if(|arg| arg == kukka_pty::scope::FLAG).is_some() {
        return kukka_pty::scope::run(args);
    }
    let served = if args.next_if(|arg| arg == "--ptyd").is_some() {
        kukka_pty::daemon::run(args)
    } else {
        // Hosts without systemd have no user manager to ask for scopes.
        let launcher = Path::new("/run/systemd/system")
            .exists()
            .then_some(Path::new("/proc/self/exe"));
        kukka_pty::flatpak::socket_from_args(args)
            .and_then(|socket| kukka_pty::flatpak::serve(socket, launcher))
    };
    match served {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("kukka-host-agent: {err}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("kukka-host-agent is only used by kukka's Flatpak build on Linux");
    std::process::ExitCode::FAILURE
}
