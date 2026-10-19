//! GTK 4 + libadwaita user interface (Linux only).

mod app;
mod debug;
mod hotkey;
mod keys;
mod menus;
mod preferences;
mod render;
mod tab;
mod terminal;
mod window;

use adw::prelude::*;

pub fn run() -> std::process::ExitCode {
    use std::process::Termination;
    app::KukkaApplication::new().run().report()
}
