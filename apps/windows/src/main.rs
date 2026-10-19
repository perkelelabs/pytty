//! kukka for Windows: Win32 window with a custom Windows 11 title bar (tab strip in the client
//! area, Mica backdrop, snap layouts), DirectComposition visual tree, and the input plumbing a
//! terminal needs. See docs/windows.md.
//!
//! The platform-independent modules build and test on every host; `win` only on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#![cfg_attr(not(windows), allow(dead_code))]

mod chrome;
mod geometry;
mod keymap;
mod labels;
#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() {
    match win::run() {
        Ok(code) => std::process::exit(code),
        Err(message) => {
            win::fatal(&message);
            std::process::exit(1);
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("kukka-windows only runs on Windows; build it with `cargo xwin build --target x86_64-pc-windows-msvc -p kukka-windows`");
    std::process::exit(1);
}
