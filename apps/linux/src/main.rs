//! kukka Linux frontend: GTK 4 + libadwaita.
//!
//! `layout`, `bindings` and `shell` are plain Rust (unit-tested on any host); `ui` is GTK and Linux-only.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

mod bindings;
mod layout;
mod shell;
#[cfg(target_os = "linux")]
mod ui;

/// Reverse-DNS application id: D-Bus name, desktop file, icon and GSettings path.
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
