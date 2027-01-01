//! Everything that touches Win32. See docs/windows.md for the design.

mod app;
mod capture;
mod clipboard;
mod composer;
mod compositor;
mod dialogs;
mod download;
mod dragdrop;
mod explorer;
mod findbar;
mod fonts;
mod frame;
mod hotkey;
mod ime;
mod import;
mod input;
mod name_dialog;
mod notify;
mod paint;
mod palette;
mod relaunch;
mod render;
mod send_dialog;
mod settings;
mod shortcuts_overlay;
mod theme;
mod uia;
mod util;
mod window;

pub use app::{fatal, run};
