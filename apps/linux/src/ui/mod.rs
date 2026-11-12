//! GTK 4 + libadwaita user interface (Linux only).

mod app;
mod debug;
mod global_find;
mod hotkey;
mod keys;
mod menus;
mod palette;
mod pane;
mod pinned;
mod preferences;
mod render;
mod split;
mod tab;
mod terminal;
mod window;

use adw::prelude::*;

pub fn run() -> std::process::ExitCode {
    use std::process::Termination;
    app::KukkaApplication::new().run().report()
}
