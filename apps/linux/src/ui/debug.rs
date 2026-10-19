//! Scripted test hooks for headless verification (`docker/screenshot.sh`).
//!
//! `KUKKA_DEBUG_SCRIPT` holds one step per line, run against the first window once it maps:
//!
//! | Step | Does |
//! |---|---|
//! | `do <core action id>` | Perform a core action on the focused pane (`split:right`, `copy`) |
//! | `gaction <app.x / win.x>` | Activate a GTK action (`app.preferences`, `win.tab-overview`) |
//! | `type <text>` | Write to the focused pane as typed (`\n`, `\t`, `\e` escapes) |
//! | `expect <text>` | Wait (up to 15 s) until the focused pane shows `text` |
//! | `windows` | Print every window's id, visibility, mapping and size |
//! | `expect-windows <n>` | Wait until `n` windows exist and every pane in them has drawn |
//! | `select <c1> <r1> <c2> <r2>` | Drag-select from cell to cell with the mouse |
//! | `hover <c> <r>` / `ctrl-click <c> <r>` | Hover a cell with Ctrl held / Ctrl-click it (links) |
//! | `dialog-text <text>` | Type into the focused text field (palette, find dialogs) |
//! | `dialog-response <id>` | Answer the open alert dialog (`close`, `cancel`...) |
//! | `preedit <text>` / `commit <text>` | Simulate input method pre-edit / commit |
//! | `resize <w> <h>` | Resize the window (logical pixels) |
//! | `find <text>` / `find-regex <pattern>` | Search with the find bar |
//! | `exec <shell command>` | Run a command (`sh -c`) and wait; output goes to stderr |
//! | `shot <name>` | Save `<KUKKA_SCREENSHOT stem>-<name>.png` |
//!
//! With `KUKKA_SCREENSHOT=<png>` the app saves a final screenshot there and quits.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gio, glib};
use kukka_core::{MouseAction, MouseButton};

use super::app::{KukkaApplication, with_ws};
use super::window::KukkaWindow;

const EXPECT_TIMEOUT: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(16);
/// Consecutive quiet polls (no pending frame or event) before a screenshot.
const SETTLE_POLLS: u32 = 6;
/// Longer than `GtkSearchEntry:search-delay`.
const SEARCH_DELAY: Duration = Duration::from_millis(250);

pub fn install(app: &KukkaApplication, win: &KukkaWindow) {
    let script = std::env::var("KUKKA_DEBUG_SCRIPT").unwrap_or_default();
    let screenshot = std::env::var_os("KUKKA_SCREENSHOT").map(PathBuf::from);
    if script.trim().is_empty() && screenshot.is_none() {
        return;
    }
    // Only the first window runs the script.
    if app.windows().len() > 1 {
        return;
    }
    let handler = std::rc::Rc::new(std::cell::Cell::new(None));
    let id = win.connect_map(glib::clone!(
        #[weak]
        app,
        #[strong]
        handler,
        move |win| {
            if let Some(id) = handler.take() {
                win.disconnect(id);
            }
            let (win, script, screenshot) = (win.clone(), script.clone(), screenshot.clone());
            glib::spawn_future_local(async move {
                run(&win, &script, screenshot.as_deref()).await;
                if let Some(path) = screenshot {
                    shot(&win, &path).await;
                    app.quit();
                }
            });
        }
    ));
    handler.set(Some(id));
}

async fn run(win: &KukkaWindow, script: &str, screenshot: Option<&std::path::Path>) {
    for line in script.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let (step, arg) = line.split_once(' ').unwrap_or((line, ""));
        settle(win).await;
        let Some(app) = KukkaApplication::get() else { return };
        match step {
            "do" => app.perform(arg, win.focused_pane()),
            "gaction" => {
                let target: &gtk::Widget = win.upcast_ref();
                match arg.strip_prefix("app.") {
                    Some(name) => app.activate_action(name, None),
                    None => {
                        let _ = target.activate_action(arg, None);
                    }
                }
            }
            "type" => {
                if let Some(pane) = win.focused_pane() {
                    with_ws(|ws| ws.session(pane).map(|s| s.write(unescape(arg).as_bytes())));
                }
            }
            "expect" => {
                let start = Instant::now();
                while !win.focused_terminal().is_some_and(|t| t.screen_text().contains(arg)) {
                    if start.elapsed() > EXPECT_TIMEOUT {
                        eprintln!("KUKKA_DEBUG_SCRIPT: timed out waiting for {arg:?}");
                        break;
                    }
                    glib::timeout_future(POLL).await;
                }
            }
            "expect-windows" => {
                let want: usize = arg.trim().parse().unwrap_or(1);
                let start = Instant::now();
                loop {
                    let windows = app.kukka_windows();
                    let drawn = windows.iter().flat_map(KukkaWindow::terminals).all(|t| !t.is_mapped() || t.has_texture());
                    if windows.len() >= want && drawn {
                        break;
                    }
                    if start.elapsed() > EXPECT_TIMEOUT {
                        eprintln!("KUKKA_DEBUG_SCRIPT: timed out waiting for {want} drawn windows");
                        break;
                    }
                    glib::timeout_future(POLL).await;
                }
            }
            "windows" => {
                for w in app.kukka_windows() {
                    eprintln!(
                        "window {:?}: visible={} mapped={} size={}x{} classes={:?}",
                        w.id(),
                        w.is_visible(),
                        w.is_mapped(),
                        w.width(),
                        w.height(),
                        w.css_classes()
                    );
                }
            }
            "select" => select(win, arg),
            "hover" | "ctrl-click" => {
                let v: Vec<u16> = arg.split_whitespace().filter_map(|v| v.parse().ok()).collect();
                if let (Some(term), &[col, row]) = (win.focused_terminal(), v.as_slice()) {
                    if step == "hover" {
                        term.hover_cell(col, row, true);
                    } else if !term.click_link(col, row) {
                        eprintln!("KUKKA_DEBUG_SCRIPT: no link at {col} {row}");
                    }
                }
                app.pump();
            }
            "dialog-response" => match win.visible_dialog().and_downcast::<adw::AlertDialog>() {
                Some(dialog) => {
                    dialog.emit_by_name::<()>("response", &[&arg]);
                    dialog.close();
                }
                None => eprintln!("KUKKA_DEBUG_SCRIPT: no alert dialog open"),
            },
            "dialog-text" => match gtk::prelude::RootExt::focus(win).and_downcast::<gtk::Text>() {
                Some(text) => {
                    text.set_text(arg);
                    // Search fields fire `search-changed` after their search delay (150 ms).
                    glib::timeout_future(SEARCH_DELAY).await;
                }
                None => eprintln!("KUKKA_DEBUG_SCRIPT: no focused text field"),
            },
            "preedit" => win.focused_terminal().iter().for_each(|t| t.set_preedit(Some(arg), arg.chars().count())),
            "commit" => win.focused_terminal().iter().for_each(|t| {
                t.set_preedit(None, 0);
                t.commit_text(arg);
            }),
            "exec" => exec(arg).await,
            "find" | "find-regex" => win.find_text(arg, step == "find-regex"),
            "resize" => {
                let mut size = arg.split_whitespace().filter_map(|v| v.parse().ok());
                if let (Some(w), Some(h)) = (size.next(), size.next()) {
                    win.set_default_size(w, h);
                }
            }
            "shot" => {
                if let Some(base) = screenshot {
                    let stem = base.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    shot(win, &base.with_file_name(format!("{stem}-{arg}.png"))).await;
                }
            }
            _ => eprintln!("KUKKA_DEBUG_SCRIPT: unknown step {line:?}"),
        }
    }
}

async fn exec(command: &str) {
    let flags = gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_MERGE;
    match gio::Subprocess::newv(&["sh".as_ref(), "-c".as_ref(), command.as_ref()], flags) {
        Ok(process) => match process.communicate_utf8_future(None).await {
            Ok((output, _)) => eprint!("{}", output.as_deref().unwrap_or_default()),
            Err(err) => eprintln!("KUKKA_DEBUG_SCRIPT: exec {command:?}: {err}"),
        },
        Err(err) => eprintln!("KUKKA_DEBUG_SCRIPT: exec {command:?}: {err}"),
    }
}

/// `\n` (sent as Enter, i.e. CR), `\t`, `\e` and `\\`; anything else stays as written.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('e') => out.push('\x1b'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Drag-selects between two cells of the focused pane through the core's mouse handling.
fn select(win: &KukkaWindow, arg: &str) {
    let v: Vec<f64> = arg.split_whitespace().filter_map(|v| v.parse().ok()).collect();
    let (Some(term), &[c1, r1, c2, r2]) = (win.focused_terminal(), v.as_slice()) else { return };
    let ((cw, ch), padding) = term.cell_geometry();
    let at = |c: f64, r: f64| (padding + (c + 0.5) * cw, padding + (r + 0.5) * ch);
    let state = gtk::gdk::ModifierType::empty();
    let (x1, y1) = at(c1, r1);
    let (x2, y2) = at(c2, r2);
    term.send_mouse(MouseAction::Press, Some(MouseButton::Left), x1, y1, state);
    term.send_mouse(MouseAction::Motion, Some(MouseButton::Left), (x1 + x2) / 2.0, (y1 + y2) / 2.0, state);
    term.send_mouse(MouseAction::Motion, Some(MouseButton::Left), x2, y2, state);
    term.send_mouse(MouseAction::Release, Some(MouseButton::Left), x2, y2, state);
}

/// Waits until no visible pane (in any window) has a frame pending for a few polls in a row
/// (panes in hidden tabs get no frame clock ticks until shown).
async fn settle(_win: &KukkaWindow) {
    let mut quiet = 0;
    while quiet < SETTLE_POLLS {
        glib::timeout_future(POLL).await;
        let windows = KukkaApplication::get().map(|app| app.kukka_windows()).unwrap_or_default();
        let busy = windows.iter().flat_map(KukkaWindow::terminals).any(|t| t.is_mapped() && t.frame_pending());
        quiet = if busy { 0 } else { quiet + 1 };
    }
}

async fn shot(win: &KukkaWindow, path: &std::path::Path) {
    settle(win).await;
    if let Err(err) = save_png(win.upcast_ref(), path) {
        eprintln!("KUKKA_SCREENSHOT: {err}");
    }
}

fn save_png(win: &gtk::Window, path: &std::path::Path) -> Result<(), String> {
    let (width, height) = (f64::from(win.width()), f64::from(win.height()));
    let paintable = gtk::WidgetPaintable::new(Some(win));
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, width, height);
    let node = snapshot.to_node().ok_or("empty snapshot")?;
    let renderer = win.renderer().ok_or("window has no renderer")?;
    let texture = renderer.render_texture(&node, None);
    texture.save_to_png(path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn unescape() {
        assert_eq!(super::unescape(r"ls\n"), "ls\r");
        assert_eq!(super::unescape(r"printf '\\e[1m\\n'\n"), "printf '\\e[1m\\n'\r");
        assert_eq!(super::unescape(r"a\qb\"), "a\\qb\\");
    }
}
