//! Scripted self-test (CI and local checks), the Windows counterpart of the macOS and Linux
//! `PYTTY_DEBUG_SCRIPT` hooks. One step per line, run against the first window:
//!
//! | Step | Does |
//! |---|---|
//! | `do <core action id>` | Perform a core action on the focused pane (`split:right`, `new_tab`) |
//! | `type <text>` | Type into the focused pane (`\n` Enter, `\t` Tab, `\e` Escape, `\\`) |
//! | `expect <text>` | Wait (up to 20 s) until the focused pane shows `text`; fails the run otherwise |
//! | `expectlog <text>` | Wait (up to 20 s) until a log line contains `text` (shell-integration marks and finished commands are logged during scripts) |
//! | `select <c1> <r1> <c2> <r2>` | Drag-select from cell to cell with the mouse |
//! | `preedit <text>` / `commit <text>` | Simulate an input method pre-edit / commit |
//! | `resize <w> <h>` | Resize the window's client area (DIPs) |
//! | `bar pin` | Click the pin button on the focused pane's title bar |
//! | `bar move <left/right/up/down>` | Drag the focused pane by its title bar onto that side of the first other pane on screen (not the pinned one); the drop is logged (`pane drop moved: pane N <side> of pane M`, or `refused`) |
//! | `sidebar space <n>` / `sidebar machine <n>` / `sidebar agent <n>` / `sidebar new` / `sidebar sort` | Click row `n` (from 1) of the spaces, the machines or the agents (heading rows count), the New Space button, or the label with the order of the agents |
//! | `sidebar move <n> <m>` / `sidebar width <dip>` / `sidebar split <dip>` | Drag space `n` onto row `m`, the edge of the sidebar to a width, or the divider above the agents down by a distance |
//! | `sidebar drag <n> <m>` | Drag agent row `n` onto space row `m`; the drop is logged (`tab drop moved` or `refused`) |
//! | `sidebar hold <n> <m>` / `sidebar cancel` | The same without the release, for a shot of the drag / end it as Escape does |
//! | `sidebar tab <n>` | Move the active tab to space `n`, as a drop on its row does |
//! | `find <text>` / `findnext` / `findprev` / `findclose` | Drive the find bar |
//! | `settings` / `gear` / `shotsettings <png>` | Open the Settings window / open it with a click on the settings button of the tab strip / capture it |
//! | `update check` | Look for a newer installed build now, as an activated window does |
//! | `update notice <text>` / `update none` | Wait (up to 20 s) until each window shows the row of a newer build with `text` in it / no window shows the row; fails the run otherwise |
//! | `update decline` / `update dismiss` / `update relaunch` | Click the check box, "Dismiss" or "Relaunch to Update" in the row of this window |
//! | `hotkeywindow` | Show or hide the hotkey window, as its shortcut does |
//! | `waitfile <path>` | Wait (up to 2 min) until the file is there: the program that runs the test does something first |
//! | `settle` | Wait until no visible pane has anything left to draw |
//! | `shot <png>` | Capture the window (`PrintWindow`, includes DirectComposition content) |
//! | `quit` | Exit with status 0 (1 if a step failed) |
//!
//! Lines starting with `#` are comments. `PYTTY_SCREENSHOT=<png>` captures a final shot after
//! the script and quits. After Relaunch to Update the new process restores the windows and runs
//! the script in `PYTTY_DEBUG_SCRIPT_2`. `PYTTY_DEBUG_LOG=<file>` gets the log of the two
//! processes. With `PYTTY_DEBUG_NO_ACTIVATE` the windows do not take the focus. Steps run from a 16 ms timer on the UI thread, so the app keeps
//! handling messages (and the render thread keeps drawing) between them.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use pytty_core::{Direction, KeyAction, KeyCode, KeyEvent, Mods, MouseAction, MouseButton};
use windows::Win32::Foundation::LPARAM;
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetWindowRect, KillTimer, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetTimer,
    SetWindowPos,
};

use super::super::capture;
use super::super::ime::Preedit;
use super::super::render;
use super::super::util::log;
use super::Window;
use crate::pane_bar;

pub const TIMER_SCRIPT: usize = 2;
const TICK_MS: u32 = 16;
const EXPECT_TIMEOUT: Duration = Duration::from_secs(20);
const FILE_TIMEOUT: Duration = Duration::from_secs(120);
const SETTLE_TIMEOUT: Duration = Duration::from_secs(10);
/// Consecutive quiet ticks before the window counts as settled.
const SETTLE_TICKS: u32 = 6;

enum Waiting {
    None,
    Expect {
        text: String,
        since: Instant,
    },
    ExpectLog {
        text: String,
        since: Instant,
    },
    Settle {
        quiet: u32,
        since: Instant,
    },
    /// The row of a newer build with this text in each window; `None`: no row.
    Notice {
        text: Option<String>,
        since: Instant,
    },
    File {
        path: PathBuf,
        since: Instant,
    },
}

/// After Relaunch to Update: the script of the old process is done, so this one runs
/// `PYTTY_DEBUG_SCRIPT_2`. Call it before the first thread starts.
pub fn take_second_script() {
    if std::env::var_os("PYTTY_DEBUG_SCRIPT").is_none() {
        return;
    }
    let second = std::env::var_os("PYTTY_DEBUG_SCRIPT_2").unwrap_or_else(|| "quit".into());
    // SAFETY: the process has one thread.
    unsafe {
        std::env::set_var("PYTTY_DEBUG_SCRIPT", second);
        std::env::remove_var("PYTTY_DEBUG_SCRIPT_2");
    }
}

pub struct Script {
    steps: VecDeque<String>,
    waiting: Waiting,
    failed: bool,
}

impl Script {
    /// From `PYTTY_DEBUG_SCRIPT` / `PYTTY_SCREENSHOT`; `None` when neither is set.
    pub fn from_env() -> Option<Self> {
        let script = std::env::var("PYTTY_DEBUG_SCRIPT").unwrap_or_default();
        let screenshot = std::env::var_os("PYTTY_SCREENSHOT").map(PathBuf::from);
        if script.trim().is_empty() && screenshot.is_none() {
            return None;
        }
        let mut steps: VecDeque<String> = script
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(str::to_owned)
            .collect();
        if let Some(path) = &screenshot {
            steps.push_back("settle".into());
            steps.push_back(format!("shot {}", path.display()));
            steps.push_back("quit".into());
        }
        Some(Self {
            steps,
            waiting: Waiting::None,
            failed: false,
        })
    }
}

impl Window {
    /// Logs are already being captured (`run_app` starts that when a script is set).
    pub(super) fn start_script(&self, script: Script) {
        log!("debug script: {} steps", script.steps.len());
        *self.script.borrow_mut() = Some(script);
        // SAFETY: timer on our own window.
        unsafe { SetTimer(Some(self.hwnd()), TIMER_SCRIPT, TICK_MS, None) };
    }

    /// One timer tick: finish a pending wait, or run the next step.
    pub(super) fn script_tick(self: &Rc<Self>) {
        let Some(mut script) = self.script.borrow_mut().take() else {
            return;
        };
        let done = self.advance(&mut script);
        if done {
            // SAFETY: our own timer.
            let _ = unsafe { KillTimer(Some(self.hwnd()), TIMER_SCRIPT) };
            let code = i32::from(script.failed);
            log!("debug script finished (exit {code})");
            self.app.quit(code);
            return;
        }
        *self.script.borrow_mut() = Some(script);
    }

    /// Returns true when the script is over.
    fn advance(self: &Rc<Self>, script: &mut Script) -> bool {
        match &mut script.waiting {
            Waiting::Expect { text, since } => {
                if self.focused_screen_text().contains(text.as_str()) {
                    script.waiting = Waiting::None;
                } else if since.elapsed() > EXPECT_TIMEOUT {
                    let screen = self.focused_screen_text();
                    let shown: Vec<&str> = screen.lines().filter(|l| !l.is_empty()).collect();
                    log!(
                        "debug script: expected {text:?}, screen was:\n{}",
                        shown.join("\n")
                    );
                    script.failed = true;
                    return true;
                } else {
                    return false;
                }
            }
            Waiting::ExpectLog { text, since } => {
                // Not the script's own lines: they echo every step, `expectlog` included.
                if super::super::util::logged(|l| {
                    !l.starts_with("debug script") && l.contains(text.as_str())
                }) {
                    script.waiting = Waiting::None;
                } else if since.elapsed() > EXPECT_TIMEOUT {
                    log!("debug script: no log line contains {text:?}");
                    script.failed = true;
                    return true;
                } else {
                    return false;
                }
            }
            Waiting::Settle { quiet, since } => {
                *quiet = if self.panes_busy() { 0 } else { *quiet + 1 };
                if *quiet < SETTLE_TICKS && since.elapsed() < SETTLE_TIMEOUT {
                    return false;
                }
                script.waiting = Waiting::None;
            }
            Waiting::Notice { text, since } => {
                let shown = self.app.live_windows().iter().all(|window| {
                    let st = window.state.borrow();
                    match (&st.notice, &*text) {
                        (Some(notice), Some(text)) => {
                            notice.text.contains(text.as_str()) && st.chrome.notice.is_some()
                        }
                        (None, None) => st.chrome.notice.is_none(),
                        _ => false,
                    }
                });
                if shown {
                    script.waiting = Waiting::None;
                } else if since.elapsed() > EXPECT_TIMEOUT {
                    log!("debug script: the row of a newer build is not {text:?} in each window");
                    script.failed = true;
                    return true;
                } else {
                    return false;
                }
            }
            Waiting::File { path, since } => {
                if path.exists() {
                    script.waiting = Waiting::None;
                } else if since.elapsed() > FILE_TIMEOUT {
                    log!("debug script: no file {}", path.display());
                    script.failed = true;
                    return true;
                } else {
                    return false;
                }
            }
            Waiting::None => {}
        }
        let Some(line) = script.steps.pop_front() else {
            return true;
        };
        let (step, arg) = line.split_once(' ').unwrap_or((line.as_str(), ""));
        log!("debug script: {line}");
        match step {
            "do" => self.perform(arg, None),
            "type" => self.script_type(arg),
            "expect" => {
                script.waiting = Waiting::Expect {
                    text: arg.to_owned(),
                    since: Instant::now(),
                }
            }
            "expectlog" => {
                script.waiting = Waiting::ExpectLog {
                    text: arg.to_owned(),
                    since: Instant::now(),
                }
            }
            "settle" => {
                script.waiting = Waiting::Settle {
                    quiet: 0,
                    since: Instant::now(),
                }
            }
            "select" => self.script_select(arg),
            "preedit" => {
                self.set_preedit(Preedit {
                    text: arg.to_owned(),
                    cursor: arg.encode_utf16().count(),
                });
                self.update_ime_position();
            }
            "commit" => {
                self.set_preedit(Preedit::default());
                self.send_text(arg);
            }
            "resize" => self.script_resize(arg),
            "bar" => {
                if let Err(why) = self.script_bar(arg) {
                    log!("debug script: bar {arg}: {why}");
                    script.failed = true;
                }
            }
            "gear" => {
                let rect = self.state.borrow().chrome.settings;
                self.script_click(rect);
            }
            "hotkeywindow" => self.app.toggle_dropdown(),
            "waitfile" => {
                script.waiting = Waiting::File {
                    path: arg.into(),
                    since: Instant::now(),
                }
            }
            "update" => match arg.split_once(' ').unwrap_or((arg, "")) {
                ("check", _) => self.app.ws().check_installed_build(),
                (what @ ("notice" | "none"), text) => {
                    script.waiting = Waiting::Notice {
                        text: (what == "notice").then(|| text.to_owned()),
                        since: Instant::now(),
                    }
                }
                (what @ ("decline" | "dismiss" | "relaunch"), _) => {
                    let row = self.state.borrow().chrome.notice;
                    match row {
                        Some(row) => self.script_click(match what {
                            "decline" => row.decline,
                            "dismiss" => row.dismiss,
                            _ => row.relaunch,
                        }),
                        None => {
                            log!("debug script: no row of a newer build");
                            script.failed = true;
                        }
                    }
                }
                _ => {
                    log!("debug script: unknown step {line:?}");
                    script.failed = true;
                }
            },
            "sidebar" => {
                if let Err(why) = self.script_sidebar(arg) {
                    log!("debug script: sidebar {arg}: {why}");
                    script.failed = true;
                }
            }
            "find" => {
                if let Some(pane) = self.focused_pane() {
                    self.show_find(pane);
                }
                if let Some(bar) = self.find.borrow().clone() {
                    bar.set_text(arg);
                }
            }
            "settings" => self.app.open_settings(),
            "shotsettings" => match self
                .app
                .settings_window()
                .map(|h| capture::window_png(h, &[], arg.as_ref()))
            {
                Some(Ok((w, h))) => log!("debug script: saved {arg} ({w}x{h})"),
                Some(Err(err)) => {
                    log!("debug script: settings screenshot failed: {err}");
                    script.failed = true;
                }
                None => {
                    log!("debug script: no settings window");
                    script.failed = true;
                }
            },
            "findnext" => self.find_step(true),
            "findprev" => self.find_step(false),
            "findclose" => self.close_find(),
            "shot" => match capture::window_png(self.hwnd(), &self.popups(), arg.as_ref()) {
                Ok((w, h)) => log!("debug script: saved {arg} ({w}x{h})"),
                Err(err) => {
                    log!("debug script: screenshot failed: {err}");
                    script.failed = true;
                }
            },
            "quit" => return true,
            other => {
                log!("debug script: unknown step {other:?}");
                script.failed = true;
            }
        }
        false
    }

    /// A click with the left button on the middle of `rect`, through the handlers of the mouse.
    fn script_click(self: &Rc<Self>, rect: crate::geometry::Rect) {
        let (x, y) = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
        let at = LPARAM((y as isize) << 16 | x as isize);
        self.on_button_down(MouseButton::Left, at);
        self.on_button_up(MouseButton::Left, at);
    }

    fn popups(&self) -> Vec<windows::Win32::Foundation::HWND> {
        self.find.borrow().iter().map(|bar| bar.hwnd()).collect()
    }

    fn focused_screen_text(&self) -> String {
        let st = self.state.borrow();
        let Some(view) = st.focused_pane().and_then(|p| st.panes.get(&p)) else {
            return String::new();
        };
        let mut pane = render::lock(&view.shared);
        // Same frame and lock as the render thread, so dirty tracking stays intact.
        if pane.session.needs_render() {
            pane.refresh();
        }
        pane.screen_text()
    }

    fn panes_busy(&self) -> bool {
        let st = self.state.borrow();
        st.panes.values().filter(|v| v.attached).any(|v| {
            let pane = render::lock(&v.shared);
            pane.renderer.is_some() && (pane.force || pane.session.needs_render())
        })
    }

    fn script_type(&self, text: &str) {
        let mut plain = String::new();
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            let key = match c {
                '\\' => match chars.next() {
                    Some('n') => Some(KeyCode::Enter),
                    Some('t') => Some(KeyCode::Tab),
                    Some('e') => Some(KeyCode::Escape),
                    Some(other) => {
                        plain.push(other);
                        None
                    }
                    None => None,
                },
                c => {
                    plain.push(c);
                    None
                }
            };
            if let Some(code) = key {
                if !plain.is_empty() {
                    self.send_text(&std::mem::take(&mut plain));
                }
                self.send_key(&KeyEvent::press(code, Mods::empty()));
                self.send_key(&KeyEvent {
                    action: KeyAction::Release,
                    ..KeyEvent::press(code, Mods::empty())
                });
            }
        }
        if !plain.is_empty() {
            self.send_text(&plain);
        }
    }

    fn script_select(&self, arg: &str) {
        let n: Vec<f32> = arg
            .split_whitespace()
            .filter_map(|v| v.parse().ok())
            .collect();
        let [c1, r1, c2, r2] = n[..] else {
            log!("debug script: select needs 4 numbers");
            return;
        };
        let Some(pane) = self.focused_pane() else {
            return;
        };
        let cell = {
            let st = self.state.borrow();
            st.panes.get(&pane).and_then(|v| {
                let shared = render::lock(&v.shared);
                let size = shared.session.size();
                shared.renderer.as_ref().map(|r| {
                    (
                        r.cell_size(),
                        (size.padding_x as f32, size.padding_y as f32),
                    )
                })
            })
        };
        let ((cw, ch), (px, py)) = cell.unwrap_or(((8, 16), (0.0, 0.0)));
        let at = |c: f32, r: f32| (px + (c + 0.5) * cw as f32, py + (r + 0.5) * ch as f32);
        let (x1, y1) = at(c1, r1);
        let (x2, y2) = at(c2, r2);
        self.mouse_to_pane(pane, MouseAction::Press, Some(MouseButton::Left), x1, y1);
        self.mouse_to_pane(pane, MouseAction::Motion, Some(MouseButton::Left), x2, y2);
        self.mouse_to_pane(pane, MouseAction::Release, Some(MouseButton::Left), x2, y2);
        self.app.pump();
    }

    /// `bar pin` / `bar move <side>`: the mouse on the focused pane's title bar, through
    /// the same press, move and release handlers as the real pointer (client pixels).
    fn script_bar(&self, arg: &str) -> Result<(), &'static str> {
        let (press, release) = {
            let st = self.state.borrow();
            let top = st.chrome.height();
            let focused = st.focused_pane().ok_or("no focused pane")?;
            let bar = st.bars.get(focused).ok_or("the pane has no title bar")?;
            match arg.split_once(' ').unwrap_or((arg, "")) {
                ("pin", _) => {
                    let pin = bar.pin.ok_or("the title bar has no pin")?;
                    let at = (pin.x + pin.w / 2.0, top + pin.y + pin.h / 2.0);
                    (at, at)
                }
                ("move", side) => {
                    let side = Direction::from_name(side).ok_or("unknown side")?;
                    let pinned = st
                        .snapshot
                        .as_ref()
                        .map(|s| s.pinned.as_slice())
                        .unwrap_or_default();
                    let target = st
                        .pane_rects
                        .iter()
                        .find(|p| p.pane != focused && !pinned.contains(&p.pane))
                        .ok_or("no pane to drop it on")?;
                    let (x, y) = pane_bar::side_point(target.rect.into(), side);
                    (
                        (bar.title.x, top + bar.rect.y + bar.rect.h / 2.0),
                        (x, top + y),
                    )
                }
                _ => return Err("expected `pin` or `move <side>`"),
            }
        };
        if !self.bar_press(MouseButton::Left, press.0, press.1) {
            return Err("the press missed the title bar");
        }
        self.bar_move(release.0, release.1);
        self.bar_release(release.0, release.1);
        // SAFETY: releasing the capture the press took (the real button-up does it).
        let _ = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture() };
        Ok(())
    }

    fn script_resize(&self, arg: &str) {
        let n: Vec<f32> = arg
            .split_whitespace()
            .filter_map(|v| v.parse().ok())
            .collect();
        let [w, h] = n[..] else {
            log!("debug script: resize needs width and height");
            return;
        };
        let s = self.state.borrow().scale();
        let hwnd = self.hwnd();
        // SAFETY: geometry queries and a resize of our own window; no borrows held.
        unsafe {
            let (mut window, mut client) = (Default::default(), Default::default());
            if GetWindowRect(hwnd, &mut window).is_err()
                || GetClientRect(hwnd, &mut client).is_err()
            {
                return;
            }
            let window: windows::Win32::Foundation::RECT = window;
            let client: windows::Win32::Foundation::RECT = client;
            let extra_w = (window.right - window.left) - client.right;
            let extra_h = (window.bottom - window.top) - client.bottom;
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                s.px(w) as i32 + extra_w,
                s.px(h) as i32 + extra_h,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}
