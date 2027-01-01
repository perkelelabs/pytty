//! pytty for Windows: Win32 window with a custom Windows 11 title bar (tab strip in the client
//! area, Mica backdrop, snap layouts), DirectComposition visual tree, and the input plumbing a
//! terminal needs. See docs/windows.md.
//!
//! The platform-independent modules build and test on every host; `win` only on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
#![cfg_attr(not(windows), allow(dead_code))]

mod a11y_model;
mod chrome;
mod clipboard_image;
mod dropdown;
mod find_layout;
mod geometry;
mod import_model;
mod insert_path_model;
mod keymap;
mod labels;
mod launch;
mod pane_bar;
mod profile_menu;
mod settings_model;
mod sidebar;
mod sidebar_icons;
mod tab_model;
#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    // `pytty <subcommand>` is the scripting CLI (docs/scripting.md); anything else is the app.
    if let Some(code) = pytty_cli::run(std::env::args_os()) {
        return code;
    }
    let launch = match launch::Launch::parse(std::env::args_os()) {
        Ok(launch) => launch,
        Err(message) => {
            win::fatal(&message);
            return std::process::ExitCode::from(2);
        }
    };
    match win::run(launch) {
        Ok(code) => std::process::exit(code),
        Err(message) => {
            win::fatal(&message);
            std::process::exit(1);
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!(
        "pytty-windows only runs on Windows; build it with `cargo xwin build --target x86_64-pc-windows-msvc -p pytty-windows`"
    );
    std::process::exit(1);
}
