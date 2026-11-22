//! kukka Linux frontend: GTK 4 + libadwaita around `kukka-core` and `kukka-render`.
//!
//! `a11y_text`, `logger` and `shell` are plain Rust (unit-tested on any host); `ui` is GTK and
//! Linux-only.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

mod a11y_text;
mod logger;
mod shell;
#[cfg(target_os = "linux")]
mod ui;

/// Reverse-DNS application id: D-Bus name, desktop file and icon (same as the macOS bundle id).
pub const APP_ID: &str = "dev.kukka.Kukka";

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    logger::init();
    // `kukka <subcommand>` is the scripting CLI (docs/scripting.md); anything else is the app.
    if let Some(code) = kukka_cli::run(std::env::args_os()) {
        return code;
    }
    ui::run()
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("kukka-linux only runs on Linux; build it with scripts/linux.sh");
    std::process::ExitCode::FAILURE
}
