//! GTK 4 + libadwaita user interface (Linux only).

mod app;
mod color_schemes;
mod config_banner;
mod debug;
mod editor_chooser;
mod entry_editor;
mod env_editor;
mod extent_row;
mod file_manager;
mod find_panel;
mod global_find;
mod gnome_extension;
mod gnome_keys;
mod host;
mod hotkey;
mod insert_path;
mod keys;
mod list_editor;
mod menu_bar;
mod menus;
mod palette;
mod pane;
mod pinned;
mod preferences;
mod problems_page;
mod profile_picker;
mod profile_rules;
mod profiles_page;
mod program_chooser;
mod program_field;
mod quick;
mod render;
mod scheme_preview;
mod shortcuts_page;
mod split;
mod swipe_overlay;
mod tab;
mod tab_swipe;
mod terminal;
mod top_row;
mod touch_scroll;
mod watchdog;
mod window;

use adw::prelude::*;

pub fn run() -> std::process::ExitCode {
    use std::process::Termination;
    app::KukkaApplication::new().run().report()
}
