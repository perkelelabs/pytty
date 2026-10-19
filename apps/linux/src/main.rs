//! kukka Linux frontend: GTK 4 + libadwaita around `kukka-core` and `kukka-render`.
//!
//! `shell` is plain Rust (unit-tested on any host); `ui` is GTK and Linux-only.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

mod shell;
#[cfg(target_os = "linux")]
mod ui;

/// Reverse-DNS application id: D-Bus name, desktop file and icon (same as the macOS bundle id).
pub const APP_ID: &str = "dev.kukka.Kukka";

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    ui::run()
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("kukka-linux only runs on Linux; build it with scripts/linux.sh");
    std::process::ExitCode::FAILURE
}
