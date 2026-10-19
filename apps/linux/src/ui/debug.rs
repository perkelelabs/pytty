//! Test hooks driven by environment variables (used by `docker/screenshot.sh`):
//!
//! - `KUKKA_DEBUG_ACTIONS`: `;`-separated detailed action names run once the first window maps,
//!   e.g. `win.split-right;win.focus-pane('left');app.preferences`.
//! - `KUKKA_SCREENSHOT`: after a few frames, render the window to this PNG and quit.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use super::app::KukkaApplication;
use super::window::KukkaWindow;

/// Frames to wait after the actions ran, so allocation, idle focus and animations settle.
const SETTLE_FRAMES: u32 = 30;

pub fn install(app: &KukkaApplication, win: &KukkaWindow) {
    let actions = std::env::var("KUKKA_DEBUG_ACTIONS").unwrap_or_default();
    let screenshot = std::env::var_os("KUKKA_SCREENSHOT");
    if actions.is_empty() && screenshot.is_none() {
        return;
    }
    let started = Rc::new(Cell::new(false));
    win.connect_map(glib::clone!(
        #[weak]
        app,
        move |win| {
            if started.replace(true) {
                return;
            }
            for action in actions.split(';').map(str::trim).filter(|a| !a.is_empty()) {
                if let Err(err) = run_action(&app, win.upcast_ref(), action) {
                    eprintln!("KUKKA_DEBUG_ACTIONS: {action}: {err}");
                }
            }
            let Some(path) = screenshot.clone() else {
                return;
            };
            let frames = Cell::new(0);
            win.add_tick_callback(glib::clone!(
                #[weak]
                app,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move |win, _| {
                    frames.set(frames.get() + 1);
                    if frames.get() < SETTLE_FRAMES {
                        return glib::ControlFlow::Continue;
                    }
                    // Dialogs (preferences, about) are part of the window's widget tree.
                    if let Err(err) = save_png(win.upcast_ref(), &path) {
                        eprintln!("KUKKA_SCREENSHOT: {err}");
                    }
                    app.quit();
                    glib::ControlFlow::Break
                }
            ));
        }
    ));
}

fn run_action(
    app: &KukkaApplication,
    win: &gtk::Widget,
    detailed: &str,
) -> Result<(), glib::Error> {
    let (name, target) = gio::Action::parse_detailed_name(detailed)?;
    match name.strip_prefix("app.") {
        Some(app_action) => app.activate_action(app_action, target.as_ref()),
        None => win
            .activate_action(&name, target.as_ref())
            .map_err(|e| glib::Error::new(glib::FileError::Inval, &e.to_string()))?,
    }
    Ok(())
}

fn save_png(win: &gtk::Window, path: &std::ffi::OsStr) -> Result<(), String> {
    let (width, height) = (f64::from(win.width()), f64::from(win.height()));
    let paintable = gtk::WidgetPaintable::new(Some(win));
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, width, height);
    let node = snapshot.to_node().ok_or("empty snapshot")?;
    let renderer = win.renderer().ok_or("window has no renderer")?;
    let texture = renderer.render_texture(&node, None);
    texture.save_to_png(path).map_err(|e| e.to_string())
}
