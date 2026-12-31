//! GTK 4 + libadwaita user interface (Linux only).

mod access;
mod app;
mod color_schemes;
mod composer;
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
mod notice_rows;
mod palette;
mod pane;
mod pane_status;
mod pinned;
mod preferences;
mod problems_page;
mod profile_picker;
mod profile_rules;
mod profiles_page;
mod program_chooser;
mod program_field;
mod quick;
mod read_view;
mod relaunch;
mod render;
mod scheme_preview;
mod send_bindings;
mod shortcuts_overlay;
mod shortcuts_page;
mod sidebar;
mod sidebar_lists;
mod sidebar_look;
mod sidebar_split;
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
    relaunch::capture();
    let code = app::PyTTYApplication::new().run().report();
    // Relaunch to Update: the installed build replaces this process, or starts beside it.
    match relaunch::start_new_build() {
        Ok(()) => code,
        Err(err) => {
            log::error!("relaunch: pytty cannot start again: {err}");
            std::process::ExitCode::FAILURE
        }
    }
}
