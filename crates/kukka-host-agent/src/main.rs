//! `kukka-host-agent --socket-fd=N`: started on the host by a sandboxed kukka through
//! `flatpak-spawn --host --forward-fd=N`, it opens PTYs and runs shells on the host and
//! answers over the socket until kukka goes away. The protocol lives in
//! `kukka_pty::flatpak`, next to the client that speaks it.

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    let served = kukka_pty::flatpak::socket_from_args(std::env::args_os().skip(1))
        .and_then(kukka_pty::flatpak::serve);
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
