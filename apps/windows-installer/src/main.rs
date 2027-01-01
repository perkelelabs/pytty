//! pytty-setup: pytty's Windows installer, upgrader and uninstaller in one self-contained exe.
//! Per user, no elevation, no installer toolchain: the payload (the app's files) is packed into
//! this binary by the build script. See docs/windows.md#packaging.
//!
//! The platform-independent modules build and test on every host; `win` only on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

mod cli;
mod files;
mod folders;
mod message;
mod pathenv;
mod payload;
mod registry;
mod version;
#[cfg(windows)]
mod win;

/// The files to install, packed by build/main.rs (empty: this build only uninstalls).
static PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.bin"));

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    win::main(PAYLOAD)
}

#[cfg(not(windows))]
fn main() {
    eprintln!(
        "pytty-setup only runs on Windows; build it with `cargo xwin build --target x86_64-pc-windows-msvc -p pytty-setup`"
    );
    std::process::exit(1);
}
