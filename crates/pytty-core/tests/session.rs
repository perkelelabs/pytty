//! Headless harness: real child processes on a real PTY (ConPTY on Windows), waiting on the
//! session's wakeup callback (never sleeping) and asserting on the rendered frame.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{script, without_pty};
use parking_lot::{Condvar, Mutex};
use pytty_core::frame_types::{Attrs, OverlayKind};
use pytty_core::{
    CellPoint, Event, Frame, GridSize, KeyCode, KeyEvent, LinkTarget, Mods, MouseAction,
    MouseButton, MouseEvent, MouseOutcome, MouseShape, ScreenPoint, Scroll, SearchQuery, Session,
    SessionConfig, Theme,
};

const CELL_W: u32 = 8;
const CELL_H: u32 = 16;
/// Long: PowerShell can need more than 10 s to start on a busy CI machine.
const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Signal {
    fired: Mutex<bool>,
    cv: Condvar,
}

struct Harness {
    session: Session,
    signal: Arc<Signal>,
    frame: Frame,
    events: Vec<Event>,
}

/// Prints `row 0` to `row 59`, then waits for input behind a `$ ` prompt. Wait for the
/// prompt: ConPTY scrolls for the line after `row 59` only once something is printed there.
fn sixty_rows() -> Vec<&'static str> {
    script(
        "i=0; while [ $i -lt 60 ]; do echo \"row $i\"; i=$((i+1)); done; printf '$ '; read x",
        "(for /l %i in (0,1,59) do @echo row %i)& set /p \"x=$ \"",
    )
}

impl Harness {
    /// `None` where no working PTY exists (the test then passes without running).
    fn spawn(command: &[&str]) -> Option<Self> {
        Self::spawn_with(command, |_| {})
    }

    fn spawn_with(command: &[&str], configure: impl FnOnce(&mut SessionConfig)) -> Option<Self> {
        if without_pty() {
            return None;
        }
        let signal = Arc::new(Signal::default());
        let wakeup = {
            let signal = signal.clone();
            Arc::new(move || {
                *signal.fired.lock() = true;
                signal.cv.notify_all();
            })
        };
        let mut config = SessionConfig {
            command: command.iter().map(|s| (*s).to_owned()).collect(),
            // A quiet, predictable interactive sh, and cmd.exe with the same `$ ` prompt.
            env: vec![
                ("PS1".into(), "$ ".into()),
                ("ENV".into(), String::new()),
                ("HISTFILE".into(), "/dev/null".into()),
                ("PROMPT".into(), "$$$S".into()),
            ],
            size: GridSize {
                cell_width: CELL_W,
                cell_height: CELL_H,
                ..GridSize::new(80, 24)
            },
            ..SessionConfig::default()
        };
        configure(&mut config);
        Some(Self {
            session: Session::spawn(config, wakeup).expect("spawn"),
            signal,
            frame: Frame::default(),
            events: Vec::new(),
        })
    }

    fn shell() -> Option<Self> {
        let shell: &[&str] = if cfg!(windows) {
            &["cmd.exe", "/d"]
        } else {
            &["/bin/sh"]
        };
        let mut h = Self::spawn(shell)?;
        h.wait_for("the prompt", |h| {
            h.lines().iter().any(|l| l.starts_with('$'))
        });
        Some(h)
    }

    fn lines(&self) -> Vec<String> {
        self.frame
            .rows
            .iter()
            .map(|row| {
                row.cells
                    .iter()
                    .map(|c| {
                        if c.text.is_empty() {
                            " "
                        } else {
                            c.text.as_str()
                        }
                    })
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    /// Re-render after every wakeup until `done` holds.
    fn wait_for(&mut self, what: &str, done: impl Fn(&Harness) -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            self.session.fill_frame(&mut self.frame).unwrap();
            self.events.extend(self.session.poll_events());
            if done(self) {
                return;
            }
            let mut fired = self.signal.fired.lock();
            if !*fired {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() || self.signal.cv.wait_for(&mut fired, left).timed_out() {
                    panic!(
                        "timed out waiting for {what}\nscreen:\n{}\nevents: {:?}",
                        self.lines().join("\n"),
                        self.events
                    );
                }
            }
            *fired = false;
        }
    }

    fn wait_for_text(&mut self, text: &str) {
        self.wait_for(&format!("{text:?} on screen"), |h| {
            h.lines().iter().any(|l| l.contains(text))
        });
    }

    fn type_text(&self, text: &str) {
        for c in text.chars() {
            let event = match c {
                '\n' => KeyEvent::press(KeyCode::Enter, Mods::empty()),
                c => KeyEvent::text(KeyCode::Unidentified, Mods::empty(), &c.to_string()),
            };
            assert!(self.session.key(&event).unwrap());
        }
    }

    fn click(&self, action: MouseAction, col: u16, row: u16) -> MouseOutcome {
        self.mouse(MouseButton::Left, Mods::empty(), action, col, row)
    }

    fn mouse(
        &self,
        button: MouseButton,
        mods: Mods,
        action: MouseAction,
        col: u16,
        row: u16,
    ) -> MouseOutcome {
        self.session
            .mouse(&MouseEvent {
                action,
                button: Some(button),
                mods,
                // Press on the left part of a cell and drag to the right part, so both
                // end cells are inside the selection (the threshold is 60% of a cell).
                x: (f32::from(col)
                    + if action == MouseAction::Press {
                        0.2
                    } else {
                        0.8
                    })
                    * CELL_W as f32,
                y: (f32::from(row) + 0.5) * CELL_H as f32,
            })
            .unwrap()
    }
}

#[test]
fn renders_output_with_theme_colours() {
    let Some(mut h) = Harness::spawn(&script(
        "printf 'hello \\033[31mred\\033[0m\\n'",
        "echo hello \u{1b}[31mred\u{1b}[0m",
    )) else {
        return;
    };
    h.wait_for_text("hello red");
    let theme = Theme::default();
    let row = &h.frame.rows[0];
    assert_eq!(row.cells[6].text, "r");
    assert_eq!(row.cells[6].style.fg, theme.palette[1]);
    assert_eq!(row.cells[0].style.fg, theme.foreground);
    assert_eq!(row.cells[0].style.bg, theme.background);
    assert_eq!(h.frame.background, theme.background);
    assert_eq!(h.frame.cols, 80);
    assert_eq!(h.frame.rows.len(), 24);
}

#[test]
fn typed_keys_run_commands() {
    let Some(mut h) = Harness::shell() else {
        return;
    };
    h.type_text(if cfg!(windows) {
        "set /a 6*7\n"
    } else {
        "echo $((6 * 7))\n"
    });
    h.wait_for("the result and the next prompt", |h| {
        let lines = h.lines();
        let Some(at) = lines.iter().position(|l| l == "42") else {
            return false;
        };
        // cmd.exe leaves a blank line before its prompt.
        h.frame.cursor.is_some_and(|c| {
            let row = usize::from(c.row);
            row > at && lines[row] == "$"
        })
    });
}

#[test]
fn resize_reaches_the_program() {
    let Some(mut h) = Harness::shell() else {
        return;
    };
    h.session
        .resize(GridSize {
            cell_width: CELL_W,
            cell_height: CELL_H,
            ..GridSize::new(100, 30)
        })
        .unwrap();
    if cfg!(windows) {
        h.type_text("mode con\n");
        h.wait_for("the console size", |h| {
            let lines = h.lines();
            let field = |name: &str, value: &str| {
                lines.iter().any(|l| {
                    l.trim_start().starts_with(name) && l.split_whitespace().last() == Some(value)
                })
            };
            field("Lines:", "30") && field("Columns:", "100")
        });
    } else {
        h.type_text("stty size\n");
        h.wait_for_text("30 100");
    }
    assert_eq!(h.frame.cols, 100);
    assert_eq!(h.frame.rows.len(), 30);
}

#[test]
fn reports_title_cwd_notification_and_exit() {
    // ConPTY's console host keeps OSC 7 and OSC 9 to itself and reports the title on its
    // own schedule, so the program waits for a line before it exits. The title can arrive
    // before cmd.exe reads, and `pause` discards keys typed ahead, `set /p` keeps them.
    let Some(mut h) = Harness::spawn(&script(
        "printf '\\033]2;my title\\007\\033]7;file://host/tmp/a%%20b\\007\\033]9;done\\007'; read x; exit 7",
        "title my title& set /p x=& exit 7",
    )) else {
        return;
    };
    // An elevated cmd.exe (as on CI runners) puts "Administrator: " before its titles.
    h.wait_for("the title", |h| {
        h.events
            .iter()
            .any(|e| matches!(e, Event::TitleChanged(title) if title.ends_with("my title")))
    });
    h.type_text("\n");
    h.wait_for("the exit event", |h| {
        h.events.iter().any(|e| matches!(e, Event::ChildExited(_)))
    });
    if cfg!(unix) {
        assert!(h.events.iter().any(|e| matches!(
            e,
            Event::CwdChanged(cwd) if cwd.path == std::path::Path::new("/tmp/a b")
        )));
        assert!(h.events.contains(&Event::Notification {
            title: String::new(),
            body: "done".into()
        }));
    }
    let Some(Event::ChildExited(status)) = h.events.last() else {
        panic!("exit is last: {:?}", h.events);
    };
    assert_eq!(status.code, Some(7));
    assert_eq!(h.session.exit_status(), Some(*status));
    assert!(
        h.session.title().ends_with("my title"),
        "{}",
        h.session.title()
    );
}

/// What Windows users run: PowerShell sets the title through the console, which ConPTY
/// reports.
#[cfg(windows)]
#[test]
fn reports_a_powershell_title() {
    let Some(mut h) = Harness::spawn(&[
        "powershell.exe",
        "-NoLogo",
        "-NoProfile",
        "-Command",
        "$Host.UI.RawUI.WindowTitle = 'my title'; [Console]::ReadLine() | Out-Null",
    ]) else {
        return;
    };
    h.wait_for("the title", |h| {
        h.events
            .iter()
            .any(|e| matches!(e, Event::TitleChanged(title) if title.ends_with("my title")))
    });
    h.session.write(b"\r");
}

// cmd.exe can neither switch terminal modes nor show the raw bytes it reads, so the
// bracketed paste, mouse report and alternate screen tests are Unix only.

#[cfg(unix)]
#[test]
fn paste_is_bracketed_when_asked_and_guarded() {
    use pytty_core::PasteOutcome;

    let Some(mut h) = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "echo plain; read a; printf '\\033[?2004h'; echo bracketed; cat -v",
    ]) else {
        return;
    };
    h.wait_for_text("plain");
    assert_eq!(
        h.session.paste("echo one\necho two\n").unwrap(),
        PasteOutcome::NeedsConfirmation
    );
    h.session.write(b"\n");
    h.wait_for("bracketed paste mode", |h| {
        h.lines().iter().any(|l| l == "bracketed")
    });
    // cat -v makes the bracket markers visible once the line is complete.
    assert_eq!(h.session.paste("pasted\n").unwrap(), PasteOutcome::Pasted);
    h.wait_for_text("^[[200~pasted");
}

#[test]
fn mouse_selects_text() {
    let Some(mut h) = Harness::spawn(&script(
        "printf 'select me please'; read x",
        "echo select me please& pause>nul",
    )) else {
        return;
    };
    h.wait_for_text("select me please");
    assert_eq!(h.click(MouseAction::Press, 0, 0), MouseOutcome::Selection);
    assert_eq!(h.click(MouseAction::Motion, 8, 0), MouseOutcome::Selection);
    assert_eq!(h.click(MouseAction::Release, 8, 0), MouseOutcome::Selection);
    assert_eq!(h.session.selected_text().as_deref(), Some("select me"));
    h.wait_for("the selection to render", |h| {
        h.frame.rows[0].cells[0].style.bg == Theme::default().selection_background.unwrap()
    });
    h.session.clear_selection().unwrap();
    assert_eq!(h.session.selected_text(), None);
    h.session.write(b"\n");
}

/// Whether the frame shows its first cell as selected.
fn first_cell_selected(h: &Harness) -> bool {
    h.frame.rows[0].cells[0].style.bg == Theme::default().selection_background.unwrap()
}

#[test]
fn typed_key_clears_the_selection() {
    let Some(mut h) = Harness::spawn(&script(
        "printf 'select me please'; read x",
        "echo select me please& pause>nul",
    )) else {
        return;
    };
    h.wait_for_text("select me please");
    h.session.select_all().unwrap();
    h.wait_for("the selection to render", first_cell_selected);
    h.type_text("x");
    assert_eq!(h.session.selected_text(), None);
    // The frame without the selection must not wait for the echo.
    assert!(h.session.needs_render());
    h.session.write(b"\n");
}

// The kitty keyboard protocol flags 2 and 8 make a program get each key as an escape code,
// also a modifier alone and a key release. These are not typing. cmd.exe cannot set the flags.

#[cfg(unix)]
#[test]
fn modifier_key_alone_keeps_the_selection() {
    let Some(mut h) = Harness::spawn(&["/bin/sh", "-c", "printf '\\033[>10u'; echo ready; read x"])
    else {
        return;
    };
    h.wait_for_text("ready");
    h.session.select_all().unwrap();
    // The start of ctrl+shift+c: the selection must still be there to copy.
    for (code, mods) in [
        (KeyCode::ControlLeft, Mods::CTRL),
        (KeyCode::ShiftLeft, Mods::CTRL | Mods::SHIFT),
    ] {
        assert!(h.session.key(&KeyEvent::press(code, mods)).unwrap());
        assert!(h.session.has_selection());
    }
    h.session.write(b"\n");
}

#[cfg(unix)]
#[test]
fn key_release_keeps_the_selection() {
    use pytty_core::KeyAction;

    let Some(mut h) = Harness::spawn(&["/bin/sh", "-c", "printf '\\033[>10u'; echo ready; read x"])
    else {
        return;
    };
    h.wait_for_text("ready");
    h.session.select_all().unwrap();
    let release = KeyEvent {
        action: KeyAction::Release,
        ..KeyEvent::press(KeyCode::Enter, Mods::empty())
    };
    assert!(h.session.key(&release).unwrap());
    assert!(h.session.has_selection());
    h.session.write(b"\n");
}

#[cfg(unix)]
#[test]
fn reported_mouse_press_clears_the_selection() {
    // Without the tty echo nothing comes back from the program before a line is complete.
    let Some(mut h) = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "stty -echo; printf '\\033[?1000h\\033[?1006h'; echo ready; cat -v",
    ]) else {
        return;
    };
    h.wait_for("mouse reporting", |h| {
        h.lines().iter().any(|l| l == "ready")
    });
    h.session.select_all().unwrap();
    h.wait_for("the selection to render", first_cell_selected);
    // The wheel is reported as a press, but it is not a button.
    let wheel = h.mouse(
        MouseButton::WheelUp,
        Mods::empty(),
        MouseAction::Press,
        4,
        2,
    );
    assert_eq!(wheel, MouseOutcome::Reported);
    assert!(h.session.has_selection());
    assert_eq!(h.click(MouseAction::Press, 4, 2), MouseOutcome::Reported);
    assert_eq!(h.session.selected_text(), None);
    // The program is silent, so only the session can ask for the frame without the selection.
    assert!(h.session.needs_render());
    h.wait_for("the selection to go", |h| !first_cell_selected(h));
    // Both reports reached the program.
    h.session.write(b"\n");
    h.wait_for_text("^[[<64;5;3M^[[<0;5;3M");
}

#[cfg(unix)]
#[test]
fn shift_click_selects_under_mouse_reporting() {
    let Some(mut h) = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "printf '\\033[?1000h\\033[?1006h'; echo ready; read x",
    ]) else {
        return;
    };
    h.wait_for_text("ready");
    for (action, col) in [
        (MouseAction::Press, 0),
        (MouseAction::Motion, 4),
        (MouseAction::Release, 4),
    ] {
        let outcome = h.mouse(MouseButton::Left, Mods::SHIFT, action, col, 0);
        assert_eq!(outcome, MouseOutcome::Selection);
    }
    assert_eq!(h.session.selected_text().as_deref(), Some("ready"));
    h.session.write(b"\n");
}

#[test]
fn copy_mode_selection_survives_a_key_for_the_program() {
    let Some(mut h) = Harness::spawn(&script(
        "echo select me please; read x",
        "echo select me please& set /p x=",
    )) else {
        return;
    };
    h.wait_for_text("select me please");
    assert!(h.session.enter_copy_mode());
    // Up to the output, select its first word.
    for key in ["k", "0", "v", "e"] {
        let event = KeyEvent::text(KeyCode::Unidentified, Mods::empty(), key);
        assert!(h.session.copy_mode_key(&event).is_some());
    }
    assert_eq!(h.session.selected_text().as_deref(), Some("select"));
    // A key typed into the pane's broadcast group skips copy mode and goes to the program.
    h.type_text("x");
    assert_eq!(h.session.selected_text().as_deref(), Some("select"));
    h.session.exit_copy_mode();
    h.session.write(b"\n");
}

#[test]
fn searches_and_scrolls_back() {
    let Some(mut h) = Harness::spawn(&script(
        "i=0; while [ $i -lt 60 ]; do echo \"line $i\"; i=$((i+1)); done; echo needle; read x",
        "(for /l %i in (0,1,59) do @echo line %i)& echo needle& pause>nul",
    )) else {
        return;
    };
    h.wait_for_text("needle");
    let status = h
        .session
        .search_query(&SearchQuery::regex("^nee.le$"))
        .unwrap();
    assert_eq!(status.total_matches, 1);
    h.wait_for("the match highlight", |h| {
        h.frame.overlays.iter().any(|o| {
            matches!(
                o.kind,
                OverlayKind::SearchMatch | OverlayKind::ActiveSearchMatch
            )
        })
    });

    h.session.scroll(Scroll::Top);
    h.wait_for("the top of the scrollback", |h| h.lines()[0] == "line 0");
    assert!(h.frame.full_redraw || h.frame.rows.iter().all(|r| r.dirty));
    // Typing returns to the bottom.
    h.session
        .key(&KeyEvent::press(KeyCode::Enter, Mods::empty()))
        .unwrap();
    h.wait_for("the bottom", |h| h.lines().iter().any(|l| l == "needle"));
}

#[test]
fn searches_the_history_in_the_background() {
    let Some(mut h) = Harness::spawn(&script(
        "i=0; while [ $i -lt 6000 ]; do echo \"row $i\"; i=$((i+1)); done; echo done; read x",
        "(for /l %i in (0,1,5999) do @echo row %i)& echo done& pause>nul",
    )) else {
        return;
    };
    h.wait_for("all the output", |h| h.lines().iter().any(|l| l == "done"));
    let first = h
        .session
        .search_query(&SearchQuery::regex(r"^row \d*7$"))
        .unwrap();
    assert!(!first.complete, "{first:?}");
    // The worker searches the rest and reports it.
    h.wait_for("the finished search", |h| {
        h.events
            .iter()
            .any(|e| matches!(e, Event::SearchUpdated(status) if status.complete))
    });
    let done = h.session.search_status().unwrap();
    assert_eq!((done.total_matches, done.complete), (600, true));
    h.session.write(b"\n");
}

/// The find panel covers part of the pane (ADR 0003): to open it, search, select a match
/// under it and close it changes neither the grid nor the size that the program sees.
#[cfg(unix)]
#[test]
fn the_find_panel_leaves_the_grid_and_the_pty_alone() {
    let Some(mut h) = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "trap 'echo winch' WINCH; i=0; while [ $i -lt 60 ]; do echo \"row $i\"; i=$((i+1)); done; read x; stty size; read y",
    ]) else {
        return;
    };
    h.wait_for_text("row 59");
    let before = h.session.size();
    h.session.set_search_cover(Some(pytty_core::SearchCover {
        left: 70 * CELL_W,
        bottom: 2 * CELL_H,
    }));
    h.session
        .search_query(&SearchQuery::literal("row 5"))
        .unwrap();
    h.session.search_next(true).unwrap();
    h.session.search_match_covered();
    h.session.set_search_cover(None);
    h.session.search_query(&SearchQuery::default()).unwrap();
    assert_eq!(h.session.size(), before);
    h.session.write(b"\n");
    h.wait_for_text("24 80");
    assert!(!h.lines().iter().any(|l| l == "winch"), "{:?}", h.lines());
    h.session.write(b"\n");
}

#[test]
fn links_are_underlined_opened_and_smart_selected() {
    let Some(mut h) = Harness::spawn(&script(
        "printf 'go to https://example.com/a_(b). now'; read x",
        "echo go to https://example.com/a_(b). now& pause>nul",
    )) else {
        return;
    };
    h.wait_for_text("now");
    let url = "https://example.com/a_(b)";
    let at = CellPoint { col: 10, row: 0 };
    let hit = h.session.hit_test(at).unwrap();
    assert_eq!(
        (hit.text.as_str(), hit.start, hit.end, hit.rule.as_str()),
        (url, ScreenPoint::new(6, 0), ScreenPoint::new(30, 0), "url")
    );
    assert_eq!(hit.target, Some(LinkTarget::Url(url.into())));

    // Hovering underlines exactly the link's cells.
    assert!(h.session.set_hover(Some(at)).is_some());
    assert_eq!(h.session.mouse_shape(), MouseShape::Pointer);
    let hovered = |h: &Harness| {
        h.frame.rows[0]
            .cells
            .iter()
            .map(|c| c.style.attrs.contains(Attrs::HOVERED_LINK))
            .collect::<Vec<_>>()
    };
    h.wait_for("the underline", |h| hovered(h)[6..=30].iter().all(|&u| u));
    assert!(!hovered(&h)[5] && !hovered(&h)[31]);
    assert!(h.session.open_link(None));
    h.wait_for("the open request", |h| {
        h.events.contains(&Event::OpenUrl(url.into()))
    });
    assert_eq!(h.session.set_hover(None), None);
    h.wait_for("no underline", |h| hovered(h).iter().all(|&u| !u));

    // Four clicks in a row select the link (two: a word, three: the line).
    for _ in 0..4 {
        h.click(MouseAction::Press, 10, 0);
        h.click(MouseAction::Release, 10, 0);
    }
    assert_eq!(h.session.selected_text().as_deref(), Some(url));
    h.session.write(b"\n");
}

#[test]
fn quadruple_click_falls_back_to_the_whitespace_bounded_token() {
    let Some(mut h) = Harness::spawn(&script(
        "printf 'say key:value PATH=/a:/b ok'; read x",
        "echo say key:value PATH=/a:/b ok& pause>nul",
    )) else {
        return;
    };
    h.wait_for_text("ok");

    // Double click stays word selection (stops at ':').
    for _ in 0..2 {
        h.click(MouseAction::Press, 9, 0);
        h.click(MouseAction::Release, 9, 0);
    }
    assert_eq!(h.session.selected_text().as_deref(), Some("value"));

    // Four clicks on key:value select the whole token instead of the line.
    for _ in 0..4 {
        h.click(MouseAction::Press, 5, 0);
        h.click(MouseAction::Release, 5, 0);
    }
    assert_eq!(h.session.selected_text().as_deref(), Some("key:value"));

    // Four clicks on PATH=/a:/b select the whole token.
    for _ in 0..4 {
        h.click(MouseAction::Press, 16, 0);
        h.click(MouseAction::Release, 16, 0);
    }
    assert_eq!(h.session.selected_text().as_deref(), Some("PATH=/a:/b"));

    // Four clicks on whitespace leave the triple-click line selection intact.
    for _ in 0..4 {
        h.click(MouseAction::Press, 13, 0);
        h.click(MouseAction::Release, 13, 0);
    }
    assert_eq!(
        h.session.selected_text().as_deref(),
        Some("say key:value PATH=/a:/b ok")
    );
    h.session.write(b"\n");
}

#[cfg(unix)]
#[test]
fn opening_an_osc8_link_runs_the_handler_with_the_original_uri() {
    let output = std::env::temp_dir().join(format!("pytty-link-click-{}", std::process::id()));
    let _ = std::fs::remove_file(&output);
    let mut config = pytty_core::Config::default();
    config.links.handlers.insert(
        "example".into(),
        vec![
            "/bin/sh".into(),
            "-c".into(),
            r#"printf '%s\n' "$1" > "$2""#.into(),
            "sh".into(),
            "{url}".into(),
            output.to_str().unwrap().into(),
        ],
    );
    let uri = "Example:abc%20d?x=$HOME&y=2";
    let Some(mut h) = Harness::spawn_with(
        &[
            "/bin/sh",
            "-c",
            r#"mkfifo "$2" && printf '\033]8;;%s\007open\033]8;;\007\n' "$1"; cat "$2"; read x"#,
            "sh",
            uri,
            output.to_str().unwrap(),
        ],
        |session| session.link_rules = config.link_rules(),
    ) else {
        return;
    };
    h.wait_for_text("open");
    assert!(h.session.open_link(Some(CellPoint { col: 1, row: 0 })));
    // The handler writes its argument to the pipe the terminal is reading.
    h.wait_for_text(uri);
    assert!(
        !h.events
            .iter()
            .any(|event| matches!(event, Event::OpenUrl(_)))
    );
    std::fs::remove_file(output).unwrap();
}

#[cfg(unix)]
#[test]
fn a_handler_that_cannot_start_is_reported() {
    let mut config = pytty_core::Config::default();
    let missing = "/no/such/handler";
    (config.links.handlers).insert("example".into(), vec![missing.into()]);
    let Some(mut h) = Harness::spawn_with(
        &[
            "/bin/sh",
            "-c",
            r"printf '\033]8;;example:x\007open\033]8;;\007'; read x",
        ],
        |session| session.link_rules = config.link_rules(),
    ) else {
        return;
    };
    h.wait_for_text("open");
    assert!(h.session.open_link(Some(CellPoint { col: 1, row: 0 })));
    h.wait_for("the failure", |h| {
        h.events.iter().any(
            |event| matches!(event, Event::ProgramFailed { program, .. } if program == missing),
        )
    });
    h.session.write(b"\n");
}

// Semantic history resolves paths against the directory the shell reports (OSC 7).
#[cfg(unix)]
#[test]
fn file_paths_with_positions_open_in_the_editor() {
    let dir = std::env::temp_dir().join(format!("pytty-semantic-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
    let script = format!(
        "printf '\\033]7;file://localhost{}\\007src/main.rs:12:5: error\\r\\nsrc'; read x",
        dir.display()
    );
    let Some(mut h) = Harness::spawn(&["/bin/sh", "-c", &script]) else {
        return;
    };
    h.wait_for("the folder", |h| h.lines().iter().any(|l| l == "src"));
    let hit = h.session.hit_test(CellPoint { col: 3, row: 0 }).unwrap();
    assert_eq!(hit.text, "src/main.rs:12:5");
    assert_eq!(
        hit.target,
        Some(LinkTarget::File {
            path: dir.join("src/main.rs"),
            line: Some(12),
            column: Some(5),
            directory: false,
        })
    );
    assert!(h.session.open_link(Some(CellPoint { col: 0, row: 0 })));
    h.wait_for("the open request", |h| {
        h.events.iter().any(|e| {
            matches!(
                e,
                Event::OpenFile {
                    line: Some(12),
                    directory: false,
                    ..
                }
            )
        })
    });
    // Not a file: nothing to open there.
    assert!(!h.session.open_link(Some(CellPoint { col: 20, row: 0 })));
    assert!(h.session.open_link(Some(CellPoint { col: 0, row: 1 })));
    h.wait_for("the open request for the folder", |h| {
        h.events.iter().any(|e| {
            matches!(
                e,
                Event::OpenFile {
                    directory: true,
                    ..
                }
            )
        })
    });
    h.session.write(b"\n");
    let _ = std::fs::remove_dir_all(&dir);
}

// cmd.exe sends no OSC 133 marks and ConPTY would not pass them on.
#[cfg(unix)]
#[test]
fn finished_commands_are_timed_and_announced() {
    let Some(mut h) = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "read go; printf '\\033]133;A\\007$ \\033]133;B\\007make all\\r\\n\\033]133;C\\007built\\r\\n\\033]133;D;2\\007'; read x",
    ]) else {
        return;
    };
    // Every finished command is announced while the pane is in the background.
    h.session
        .set_command_notifications(Some(Duration::ZERO), true);
    h.session.focus(false);
    h.session.write(b"\n");
    h.wait_for("the finished command", |h| {
        h.events
            .iter()
            .any(|e| matches!(e, Event::CommandFinished { .. }))
    });
    let Some(Event::CommandFinished {
        exit_code,
        command_line,
        ..
    }) = h
        .events
        .iter()
        .find(|e| matches!(e, Event::CommandFinished { .. }))
    else {
        unreachable!()
    };
    assert_eq!(
        (*exit_code, command_line.as_deref()),
        (Some(2), Some("make all"))
    );
    assert!(h.events.contains(&Event::Notification {
        title: "make all".into(),
        body: "Failed with exit status 2 after 0 s".into()
    }));
    assert!(h.session.has_last_command());
    assert_eq!(
        h.session.last_command_text().unwrap().as_deref(),
        Some("$ make all\nbuilt")
    );
    assert!(h.session.select_command_output(None).unwrap());
    assert_eq!(h.session.selected_text().as_deref(), Some("built"));
    h.session.write(b"\n");
}

// cmd.exe cannot print these sequences, and ConPTY would not pass them on.
#[cfg(unix)]
#[test]
fn programs_report_their_status() {
    use pytty_core::{BlockedKind, ProgramState};

    let Some(mut h) = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "printf '\\033]7501;state=blocked:kind=question:app=agent:msg=UHJvY2VlZD8=\\033\\\\'; read a; printf '\\033]7501;state=done:app=agent\\033\\\\'; read b",
    ]) else {
        return;
    };
    let latest = |h: &Harness| {
        h.events.iter().rev().find_map(|e| match e {
            Event::StatusChanged(status) => Some(status.clone()),
            _ => None,
        })
    };
    h.wait_for("the question", |h| latest(h).is_some());
    let status = h.session.status();
    let record = status.attention().unwrap();
    assert_eq!(
        (
            record.state,
            record.kind,
            record.app.as_deref(),
            record.msg.as_deref()
        ),
        (
            ProgramState::Blocked,
            Some(BlockedKind::Question),
            Some("agent"),
            Some("Proceed?")
        )
    );
    // The answer: the program reports it is done, and the user typing in the pane has
    // seen that.
    h.type_text("y\n");
    h.wait_for("done", |h| {
        latest(h).is_some_and(|s| s.attention().is_some_and(|r| r.state == ProgramState::Done))
    });
    h.type_text("\n");
    h.wait_for("nothing left to see", |h| {
        latest(h).is_some_and(|s| s.records.is_empty())
    });
}

#[test]
fn shows_the_input_method_composition_at_the_cursor() {
    let Some(mut h) = Harness::shell() else {
        return;
    };
    let cursor = h.frame.cursor.map(|c| (c.col, c.row)).unwrap();
    h.session.set_preedit(Some(("\u{65e5}\u{672c}", 3)));
    h.wait_for("the composition", |h| h.frame.preedit.is_some());
    let preedit = h.frame.preedit.clone().unwrap();
    let theme = Theme::default();
    assert_eq!(
        (
            preedit.text.as_str(),
            preedit.cursor_byte,
            (preedit.col, preedit.row)
        ),
        ("\u{65e5}\u{672c}", 3, cursor)
    );
    assert_eq!(
        (preedit.fg, preedit.bg),
        (theme.foreground, theme.background)
    );
    h.session.set_preedit(None);
    h.wait_for("no composition", |h| h.frame.preedit.is_none());
}

// cmd.exe cannot print OSC 11.
#[cfg(unix)]
#[test]
fn reports_the_colours_programs_set() {
    let Some(mut h) = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "printf '\\033]11;#102030\\007done'; read x",
    ]) else {
        return;
    };
    h.wait_for_text("done");
    let colors = h.session.colors();
    assert_eq!(
        colors.background,
        pytty_core::frame_types::Rgb::new(0x10, 0x20, 0x30)
    );
    assert_eq!(colors.foreground, Theme::default().foreground);
    h.session.write(b"\n");
}

#[test]
fn remembers_when_rows_were_written() {
    let Some(mut h) = Harness::spawn(&sixty_rows()) else {
        return;
    };
    h.wait_for_text("$");
    // Every row the output went over has a time, kept whether or not it is shown.
    let stamps = h.session.row_timestamps();
    let rows: Vec<u16> = stamps.iter().map(|(row, _)| *row).collect();
    assert_eq!(rows, (0..24).collect::<Vec<u16>>());
    for (_, text) in &stamps {
        let digits = text.chars().filter(char::is_ascii_digit).count();
        assert!(
            text.len() == 8 && digits == 6,
            "today's time of day: {text:?}"
        );
    }
    assert!(!h.session.timestamps() && h.frame.timestamps.is_none());
    // Shown, they come with the frame.
    h.session.set_timestamps(true);
    assert!(h.session.timestamps() && h.session.needs_render());
    assert!(h.session.fill_frame(&mut h.frame).unwrap());
    let shown = h.frame.timestamps.clone().expect("timestamps in the frame");
    let shown: Vec<_> = shown
        .rows
        .iter()
        .map(|t| (t.row, t.text.to_string()))
        .collect();
    assert_eq!(shown, stamps);
    h.session.set_timestamps(false);
    assert!(h.session.fill_frame(&mut h.frame).unwrap());
    assert!(h.frame.timestamps.is_none());
    h.session.write(b"\n");
}

/// The window and the web page draw one terminal: each one gets every change, whoever comes
/// first, and the window goes on alone.
#[test]
fn two_readers_get_every_change() {
    let Some(mut h) = Harness::shell() else {
        return;
    };
    let lines = |frame: &Frame| -> Vec<String> {
        let text = |row: &pytty_core::frame_types::Row| {
            row.cells
                .iter()
                .map(|c| c.text.as_str())
                .collect::<String>()
        };
        frame
            .rows
            .iter()
            .map(|r| text(r).trim_end().to_owned())
            .collect()
    };
    let (mut other, mut reader) = (Frame::default(), pytty_core::FrameReader::default());
    assert!(h.session.fill_watched(&mut other, &mut reader).unwrap());
    assert!(other.full_redraw && lines(&other).iter().any(|l| l.starts_with('$')));
    for (round, text) in ["one", "two", "three"].into_iter().enumerate() {
        h.type_text(&format!("echo {text}\n"));
        // The first reader takes the change out of the terminal. The next prompt is part of it:
        // it must not come between the two readers.
        h.wait_for("the output and the prompt", |h| {
            let lines = h.lines();
            let last = lines.iter().rfind(|l| !l.is_empty());
            lines.iter().any(|l| l == text) && last.is_some_and(|l| l == "$")
        });
        if round == 1 {
            // This one missed a round.
            continue;
        }
        assert!(h.session.watched_needs_render());
        assert!(h.session.fill_watched(&mut other, &mut reader).unwrap());
        h.session.fill_frame(&mut h.frame).unwrap();
        h.session.fill_watched(&mut other, &mut reader).unwrap();
        assert_eq!(lines(&other), lines(&h.frame));
        assert!(!other.full_redraw, "only the rows that changed");
    }
    // The other way round.
    h.type_text("echo four\n");
    let deadline = Instant::now() + TIMEOUT;
    while !lines(&other).iter().any(|l| l == "four") {
        assert!(Instant::now() < deadline);
        h.session.fill_watched(&mut other, &mut reader).unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(h.session.needs_render(), "the window was not drawn");
    h.wait_for("the output", |h| h.lines().iter().any(|l| l == "four"));
    h.session.unwatch();
    h.type_text("echo five\n");
    h.wait_for("the output", |h| h.lines().iter().any(|l| l == "five"));
}

/// Each way to the alternate screen (DECSET 47, 1047 and 1049) takes the timestamp column
/// away in the first frame drawn there, and the way back brings it back.
#[cfg(unix)]
#[test]
fn every_alternate_screen_mode_hides_the_timestamp_column() {
    let narrow = 80 - pytty_core::frame_types::TIMESTAMP_COLUMNS;
    let Some(mut h) = Harness::shell() else {
        return;
    };
    h.session.set_timestamps(true);
    h.wait_for("the narrower grid", |h| h.frame.cols == narrow);
    for mode in [47, 1047, 1049] {
        h.type_text(&format!(
            "printf '\\033[?{mode}h\\033[Halt-%s' {mode}; read x; printf '\\033[?{mode}l'\n"
        ));
        h.wait_for_text(&format!("alt-{mode}"));
        assert_eq!(
            (h.frame.cols, h.frame.timestamps.is_some()),
            (80, false),
            "mode {mode}: the frame that shows the program"
        );
        h.type_text("\n");
        h.wait_for("the primary screen", |h| h.frame.cols == narrow);
        assert!(h.frame.timestamps.is_some(), "mode {mode}: back");
    }
}

/// The timestamp column takes its columns from the terminal grid: the program gets the
/// narrower size, and the full width on the alternate screen, where no times show.
#[cfg(unix)]
#[test]
fn the_timestamp_column_takes_columns_from_the_grid() {
    let narrow = 80 - pytty_core::frame_types::TIMESTAMP_COLUMNS;
    let Some(mut h) = Harness::shell() else {
        return;
    };
    h.session.set_timestamps(true);
    h.wait_for("the narrower grid", |h| h.frame.cols == narrow);
    assert_eq!(h.session.size().cols, narrow);
    assert!(h.frame.timestamps.is_some());
    h.type_text("stty size\n");
    h.wait_for_text(&format!("24 {narrow}"));

    // A full-screen program: the whole width, no times.
    h.type_text("printf '\\033[?1049h'; read x; stty size; read y; printf '\\033[?1049l'\n");
    h.wait_for("the alternate screen at full width", |h| h.frame.cols == 80);
    assert!(h.frame.timestamps.is_none());
    h.type_text("\n");
    h.wait_for_text("24 80");
    h.type_text("\n");
    h.wait_for("the primary screen", |h| h.frame.cols == narrow);
    assert!(h.frame.timestamps.is_some());

    // Off: the whole width again.
    h.session.set_timestamps(false);
    h.wait_for("the whole grid", |h| h.frame.cols == 80);
    assert!(h.frame.timestamps.is_none());

    // A pane too narrow for the column keeps its columns and shows no times.
    h.session.set_timestamps(true);
    h.session
        .resize(GridSize {
            cell_width: CELL_W,
            cell_height: CELL_H,
            ..GridSize::new(15, 24)
        })
        .unwrap();
    h.wait_for("the narrow pane", |h| h.frame.cols == 15);
    assert!(h.frame.timestamps.is_none());
}

#[test]
fn exposes_the_screen_to_screen_readers() {
    let Some(mut h) = Harness::spawn(&sixty_rows()) else {
        return;
    };
    h.wait_for_text("$");
    let a11y = h.session.accessibility_text();
    assert_eq!(a11y.line_starts.len(), 24);
    let line = |a11y: &pytty_core::AccessibilityText, row: usize| {
        let start = a11y.line_starts[row];
        a11y.text
            .chars()
            .skip(start)
            .take_while(|&c| c != '\n')
            .collect::<String>()
    };
    assert_eq!(line(&a11y, 22), "row 59");
    // Select two rows; the selection follows the viewport as it scrolls.
    let (start, end) = (CellPoint { col: 0, row: 20 }, CellPoint { col: 5, row: 21 });
    h.session.select(start, end, false).unwrap();
    let selection = h.session.selection().unwrap();
    assert_eq!(
        (selection.start, selection.end, selection.block),
        (start, end, false)
    );
    let selected = h.session.accessibility_text().selection.unwrap();
    assert_eq!(selected.len(), "row 57\nrow 58".chars().count());
    let generation = h.session.content_generation();
    h.session.scroll(Scroll::Lines(-3));
    assert_ne!(h.session.content_generation(), generation);
    assert_eq!(
        h.session.selection().unwrap().start,
        CellPoint { col: 0, row: 23 }
    );
    // Scrolled further, the selection is out of view.
    h.session.scroll(Scroll::Lines(-10));
    assert_eq!(h.session.selection(), None);
}

// An interactive sh runs each command as a foreground job, which cmd.exe does not.
#[cfg(unix)]
#[test]
fn knows_what_runs_and_where() {
    let dir = std::fs::canonicalize(std::env::temp_dir()).unwrap();
    let Some(mut h) = Harness::spawn_with(&["/bin/sh", "-i"], |config| {
        config.cwd = Some(dir.clone());
    }) else {
        return;
    };
    h.wait_for("the prompt", |h| {
        h.lines().iter().any(|l| l.starts_with('$'))
    });
    let until = |what: &str, done: &dyn Fn(&Session) -> bool| {
        let deadline = Instant::now() + TIMEOUT;
        while !done(&h.session) {
            assert!(Instant::now() < deadline, "no {what}");
            std::thread::yield_now();
        }
    };
    until("idle shell", &|s| !s.is_busy());
    assert!(h.session.foreground_process().unwrap().name.ends_with("sh"));
    // Without OSC 7 the shell's own directory.
    assert_eq!(h.session.working_directory(), Some(dir.clone()));
    h.type_text("sleep 30\n");
    // The shell's child takes the foreground before it runs `sleep`.
    until("the job", &|s| {
        s.foreground_process().is_some_and(|p| p.name == "sleep")
    });
    assert!(h.session.is_busy());
    h.session.hangup();
}

#[cfg(unix)]
#[test]
fn reported_directories_count_only_on_this_machine() {
    let Some(mut h) = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "read a; printf '\\033]7;file://elsewhere.example/srv/data\\007remote'; read b; printf '\\033]7;file://localhost/\\007local'; read c",
    ]) else {
        return;
    };
    let shell_dir = h.session.working_directory();
    h.session.write(b"\n");
    h.wait_for_text("remote");
    assert_eq!(
        h.session.working_directory(),
        shell_dir,
        "a remote host's directory is not used"
    );
    h.session.write(b"\n");
    h.wait_for_text("local");
    assert_eq!(h.session.working_directory(), Some("/".into()));
    h.session.write(b"\n");
}

// cmd.exe cannot print OSC 52, and ConPTY would not pass it on.
#[cfg(unix)]
#[test]
fn clipboard_reads_are_answered_once_allowed() {
    use pytty_core::ClipboardTarget;

    // cat -v shows the answer through the terminal's echo.
    let Some(mut h) = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "printf '\\033]52;c;?\\007'; echo asked; cat -v",
    ]) else {
        return;
    };
    h.wait_for("the request", |h| {
        h.events.contains(&Event::ClipboardReadRequest {
            target: ClipboardTarget::Standard,
            confirm: true,
        })
    });
    assert!(
        !h.session
            .answer_clipboard_read(ClipboardTarget::Primary, Some("no"))
    );
    assert!(
        h.session
            .answer_clipboard_read(ClipboardTarget::Standard, Some("hi"))
    );
    h.wait_for_text("52;c;aGk=");
    assert!(
        !h.session
            .answer_clipboard_read(ClipboardTarget::Standard, Some("again")),
        "answered once"
    );
}

#[test]
fn compressed_scrollback_reads_back() {
    let Some(mut h) = Harness::spawn(&script(
        "i=0; while [ $i -lt 3000 ]; do echo \"row $i\"; i=$((i+1)); done; echo done; read x",
        "(for /l %i in (0,1,2999) do @echo row %i)& echo done& pause>nul",
    )) else {
        return;
    };
    h.wait_for("all the output", |h| h.lines().iter().any(|l| l == "done"));
    h.session.compress_scrollback();
    h.session.scroll(Scroll::Top);
    h.wait_for("the oldest row", |h| h.lines()[0] == "row 0");
    let found = h
        .session
        .search_query(&SearchQuery::regex(r"^row \d+$"))
        .unwrap();
    assert!(found.total_matches > 0);
    h.session.write(b"\n");
}

// cmd.exe cannot print OSC 1337.
#[cfg(unix)]
#[test]
fn reports_where_the_shell_runs_and_its_badge() {
    use pytty_core::RemoteHost;

    let Some(mut h) = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "printf '\\033]1337;RemoteHost=ci@build.example\\007\\033]1337;SetBadgeFormat=YnVpbGQ=\\007done'; read x",
    ]) else {
        return;
    };
    h.wait_for_text("done");
    let remote = RemoteHost {
        user: Some("ci".into()),
        host: "build.example".into(),
    };
    assert_eq!(h.session.remote_host(), Some(remote.clone()));
    assert!(h.events.contains(&Event::RemoteHostChanged(Some(remote))));
    assert!(h.events.contains(&Event::BadgeFormat("build".into())));
    h.session.write(b"\n");
}

/// ConPTY re-renders its own screen and drops sequences it does not know, images among
/// them, so this runs on Unix only; the engine's image handling is tested on Windows in
/// pytty-vt.
#[cfg(unix)]
#[test]
fn shows_inline_images() {
    // A 1x1 PNG as an iTerm2 file, then a 16x12 sixel.
    let Some(mut h) = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "printf '\\033]1337;File=inline=1:iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==\\a'; \
         printf 'after\\r\\n\\033Pq#1;2;100;0;0#1!16~-!16~\\033\\\\'; read x",
    ]) else {
        return;
    };
    h.wait_for("both images", |h| h.frame.images.len() == 2);
    h.wait_for_text("after");
    let placements = h.frame.images.clone();
    // Uploaded once, with the frame that first showed them.
    h.session.fill_frame(&mut h.frame).unwrap();
    assert!(h.frame.new_images.is_empty());
    assert_eq!(h.frame.images, placements);
    let mut sizes: Vec<[u32; 2]> = placements.iter().map(|p| p.size).collect();
    sizes.sort();
    assert_eq!(sizes, vec![[1, 1], [16, 12]]);
    // The PNG sits before "after", the sixel on the next row.
    assert_eq!(h.lines()[0], " after");
    assert!(placements.iter().any(|p| (p.col, p.row) == (0, 1)));
    h.session.write(b"\n");
}

/// Rows of the 24-row grid's surface (no padding), in pixels.
const SURFACE_H: f32 = 24.0 * CELL_H as f32;

impl Harness {
    /// A left-button drag event at surface pixels (outside the pane allowed).
    fn drag_px(&self, action: MouseAction, x: f32, y: f32) -> MouseOutcome {
        self.session
            .mouse(&MouseEvent {
                action,
                button: Some(MouseButton::Left),
                mods: Mods::empty(),
                x,
                y,
            })
            .unwrap()
    }

    /// The `N` of the `row N` line at the top of the viewport.
    fn top_row(&mut self) -> u32 {
        self.session.fill_frame(&mut self.frame).unwrap();
        let top = &self.lines()[0];
        top.strip_prefix("row ")
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("top line {top:?} is not a row"))
    }

    /// Autoscroll ticks (as a frontend's timer calls them) until `done`; panics when a
    /// tick says to stop first, or after `max` ticks.
    fn autoscroll_until(&mut self, max: usize, what: &str, done: impl Fn(&Harness) -> bool) {
        for _ in 0..max {
            self.session.fill_frame(&mut self.frame).unwrap();
            if done(self) {
                return;
            }
            assert!(
                self.session.selection_autoscroll_tick().unwrap(),
                "autoscroll stopped before {what}\nscreen:\n{}",
                self.lines().join("\n")
            );
        }
        panic!(
            "{what} not reached in {max} ticks\nscreen:\n{}",
            self.lines().join("\n")
        );
    }
}

/// Dragging a selection below the pane scrolls the view down while the pointer stays there
/// (no more mouse events: the frontend's timer ticks), and the selection follows to the
/// pointer's row: it spans more than a screen.
#[test]
fn selection_drag_below_the_pane_scrolls_down() {
    let Some(mut h) = Harness::spawn(&sixty_rows()) else {
        return;
    };
    h.wait_for_text("$");
    h.session.scroll(Scroll::Top);
    h.wait_for("the top of the history", |h| h.lines()[0] == "row 0");
    let below = (3.5 * CELL_W as f32, SURFACE_H + 2.5 * CELL_H as f32);
    assert_eq!(h.click(MouseAction::Press, 0, 0), MouseOutcome::Selection);
    assert_eq!(
        h.drag_px(MouseAction::Motion, below.0, below.1),
        MouseOutcome::Selection
    );
    assert!(
        h.session.selection_autoscrolling(),
        "a drag below the pane asks for ticks"
    );
    h.autoscroll_until(500, "the bottom", |h| h.lines()[23].starts_with('$'));
    assert_eq!(
        h.drag_px(MouseAction::Release, below.0, below.1),
        MouseOutcome::Selection
    );
    assert!(!h.session.selection_autoscrolling());
    assert!(
        !h.session.selection_autoscroll_tick().unwrap(),
        "ticks stop at the release"
    );
    let text = h.session.selected_text().unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines.len() > 24,
        "selection spans {} lines: {text:?}",
        lines.len()
    );
    assert_eq!(lines.first(), Some(&"row 0"));
    assert!(lines.contains(&"row 59"), "{text:?}");
    h.session.write(b"\n");
}

/// Dragging above the pane scrolls up into the history, the farther out the faster, and
/// the selection grows to the top row of each new view. Back inside, the ticks stop.
#[test]
fn selection_drag_above_the_pane_scrolls_up() {
    let Some(mut h) = Harness::spawn(&sixty_rows()) else {
        return;
    };
    h.wait_for_text("$");
    let bottom = h.top_row();
    let x = 2.5 * CELL_W as f32;
    assert_eq!(h.click(MouseAction::Press, 1, 23), MouseOutcome::Selection);
    // Just above the pane: slow.
    h.drag_px(MouseAction::Motion, x, -0.5 * CELL_H as f32);
    assert!(h.session.selection_autoscrolling());
    for _ in 0..10 {
        assert!(h.session.selection_autoscroll_tick().unwrap());
    }
    let near = bottom - h.top_row();
    assert!(near > 0, "ten ticks just above the pane did not scroll");
    // Five rows above: faster.
    h.drag_px(MouseAction::Motion, x, -5.5 * CELL_H as f32);
    let before = h.top_row();
    for _ in 0..10 {
        assert!(h.session.selection_autoscroll_tick().unwrap());
    }
    let far = before - h.top_row();
    assert!(
        far > near,
        "five rows out scrolled {far} lines in ten ticks, one row out {near}"
    );
    h.autoscroll_until(500, "the top of the history", |h| h.lines()[0] == "row 0");
    // Back inside the pane: no more ticks, the view stays.
    h.drag_px(MouseAction::Motion, x, 2.5 * CELL_H as f32);
    assert!(!h.session.selection_autoscrolling());
    assert!(!h.session.selection_autoscroll_tick().unwrap());
    assert_eq!(h.top_row(), 0);
    // Out again at the left edge: the selection starts the top row.
    h.drag_px(MouseAction::Motion, 0.0, -0.5 * CELL_H as f32);
    h.drag_px(MouseAction::Release, 0.0, -0.5 * CELL_H as f32);
    let text = h.session.selected_text().unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines.len() > 24,
        "selection spans {} lines: {text:?}",
        lines.len()
    );
    assert_eq!(lines.first(), Some(&"row 0"));
    assert!(text.contains("row 59"), "{text:?}");
    h.session.write(b"\n");
}

/// The alternate screen has no scrollback: a drag out of it asks for no ticks.
#[cfg(unix)]
#[test]
fn selection_drag_out_of_the_alternate_screen_does_not_autoscroll() {
    let Some(mut h) = Harness::spawn(&script(
        "printf '\\033[?1049hfull screen'; read x",
        "unused",
    )) else {
        return;
    };
    h.wait_for_text("full screen");
    let below = (3.5 * CELL_W as f32, SURFACE_H + 2.5 * CELL_H as f32);
    assert_eq!(h.click(MouseAction::Press, 0, 0), MouseOutcome::Selection);
    h.drag_px(MouseAction::Motion, below.0, below.1);
    assert!(!h.session.selection_autoscrolling());
    assert!(!h.session.selection_autoscroll_tick().unwrap());
    h.drag_px(MouseAction::Release, below.0, below.1);
    h.session.write(b"\n");
}

#[test]
fn wheel_scrolls_the_viewport() {
    let Some(mut h) = Harness::spawn(&sixty_rows()) else {
        return;
    };
    h.wait_for_text("$");
    let wheel = MouseEvent {
        action: MouseAction::Press,
        button: Some(MouseButton::WheelUp),
        mods: Mods::empty(),
        x: 10.0,
        y: 10.0,
    };
    assert_eq!(h.session.mouse(&wheel).unwrap(), MouseOutcome::Scrolled);
    h.wait_for("scrolled up 3 lines", |h| h.lines()[0] == "row 34");
}

/// The visual bell flashes the pane and fades within a fraction of a second; the cursor
/// guide marks the cursor's row; a badge shows in its corner.
#[test]
fn flashes_guides_and_badges() {
    let Some(mut h) = Harness::spawn_with(
        &script("printf 'ready\\a'; read x", "echo ready\u{7}& pause>nul"),
        |config| {
            config.visual_bell = true;
            config.theme.cursor_guide = Some(pytty_core::frame_types::Rgb::new(1, 2, 3));
        },
    ) else {
        return;
    };
    h.wait_for("the flash", |h| h.frame.flash > 0.0);
    assert!(h.session.needs_render(), "keeps rendering while it fades");
    let deadline = Instant::now() + TIMEOUT;
    while h.frame.flash > 0.0 {
        assert!(Instant::now() < deadline, "the flash never ended");
        h.session.fill_frame(&mut h.frame).unwrap();
        std::thread::yield_now();
    }
    let cursor_row = h.frame.cursor.map(|c| c.row);
    let guide = h
        .frame
        .overlays
        .iter()
        .find(|o| o.kind == OverlayKind::CursorGuide)
        .expect("a cursor guide");
    assert_eq!(Some(guide.rect.row), cursor_row);
    assert_eq!(guide.rect.cols, 80);

    h.session.set_badge(Some("WORK".into()));
    h.session.fill_frame(&mut h.frame).unwrap();
    let badge = h.frame.badge.as_ref().expect("a badge");
    assert_eq!(badge.text, "WORK");
    assert_eq!(badge.color, Theme::default().foreground);
    h.session.set_badge(None);
    h.session.fill_frame(&mut h.frame).unwrap();
    assert!(h.frame.badge.is_none());
    h.session.write(b"\n");
}

/// A background image is decoded once, sent with the frame that first shows it, and
/// dropped when it goes.
#[test]
fn shows_a_background_image() {
    let Some(mut h) = Harness::spawn(&script("echo ready; read x", "echo ready& pause>nul")) else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("pytty-bg-session-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("bg.png");
    image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 100, 50, 255]))
        .save(&path)
        .unwrap();
    h.session
        .set_background(Some(pytty_core::config::BackgroundImage {
            path,
            opacity: 0.4,
            fit: pytty_core::frame_types::ImageFit::Cover,
        }));
    let mut uploaded = Vec::new();
    h.wait_for("the background image", |h| {
        h.frame.background_image.is_some()
    });
    uploaded.extend(h.frame.new_images.iter().map(|i| i.id));
    let shown = h.frame.background_image.unwrap();
    assert!(
        uploaded.contains(&shown.image_id),
        "sent with its first frame"
    );
    assert_eq!(shown.fit, pytty_core::frame_types::ImageFit::Cover);
    h.session.fill_frame(&mut h.frame).unwrap();
    assert!(h.frame.new_images.is_empty());
    h.session.set_background(None);
    h.session.fill_frame(&mut h.frame).unwrap();
    assert!(h.frame.background_image.is_none());
    assert_eq!(h.frame.dropped_images, vec![shown.image_id]);
    let _ = std::fs::remove_dir_all(&dir);
    h.session.write(b"\n");
}

// The system ConPTY lays clusters out per codepoint, so this is checked on Unix.
#[cfg(unix)]
#[test]
fn clusters_graphemes_by_default() {
    // Man, ZWJ, woman: one wide cell.
    let Some(mut h) = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "printf '\\360\\237\\221\\250\\342\\200\\215\\360\\237\\221\\251x\\n'; read x",
    ]) else {
        return;
    };
    h.wait_for_text("x");
    let x = h.frame.rows[0].cells.iter().position(|c| c.text == "x");
    assert_eq!(x, Some(2));
    h.session.write(b"\n");
}

#[test]
fn spawn_failure_is_an_error() {
    let result = Session::spawn(
        SessionConfig {
            command: vec!["/nonexistent/pytty-test".into()],
            ..SessionConfig::default()
        },
        Arc::new(|| {}),
    );
    assert!(matches!(result, Err(pytty_core::Error::Spawn(_))));
}

#[test]
fn precise_scrolling_accumulates_fractions() {
    let Some(mut h) = Harness::spawn(&sixty_rows()) else {
        return;
    };
    h.wait_for_text("$");
    assert_eq!(h.session.scroll_lines(-0.6).unwrap(), MouseOutcome::Ignored);
    assert_eq!(
        h.session.scroll_lines(-0.6).unwrap(),
        MouseOutcome::Scrolled
    );
    h.wait_for("one line up", |h| h.lines()[0] == "row 36");
    // -1.2 scrolled one line and left -0.2; +1.2 brings exactly one line back.
    assert_eq!(h.session.scroll_lines(1.2).unwrap(), MouseOutcome::Scrolled);
    h.wait_for("back at the bottom", |h| h.lines()[0] == "row 37");
}

#[cfg(unix)]
#[test]
fn precise_scrolling_reports_wheel_events() {
    // cat -v makes the reports the terminal sends visible through the tty echo.
    let Some(mut h) = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "printf '\\033[?1000h\\033[?1006h'; echo ready; cat -v",
    ]) else {
        return;
    };
    h.wait_for("mouse reporting", |h| {
        h.lines().iter().any(|l| l == "ready")
    });
    // Motion is not reported in this mode, but it places the pointer.
    h.click(MouseAction::Motion, 4, 2);
    assert_eq!(h.session.scroll_lines(2.0).unwrap(), MouseOutcome::Reported);
    h.wait_for_text("^[[<65;5;3M^[[<65;5;3M");
}

/// A tap opens the keyboard of a phone, and the terminal gets fewer rows than the tap was at.
#[cfg(unix)]
#[test]
fn scrolling_is_reported_after_the_terminal_got_smaller_than_the_pointer() {
    let Some(mut h) = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "printf '\\033[?1000h\\033[?1006h'; echo ready; cat -v",
    ]) else {
        return;
    };
    h.wait_for("mouse reporting", |h| {
        h.lines().iter().any(|l| l == "ready")
    });
    let size = h.session.size();
    h.click(MouseAction::Motion, 4, size.rows - 1);
    let rows = size.rows / 2;
    h.session.resize(GridSize { rows, ..size }).unwrap();
    assert_eq!(h.session.scroll_lines(1.0).unwrap(), MouseOutcome::Reported);
    h.wait_for_text(&format!("^[[<65;5;{rows}M"));
}

#[cfg(unix)]
#[test]
fn mouse_reporting_shows_the_arrow() {
    let Some(mut h) = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "printf '\\033[?1000h'; echo tracking; read x; \
         printf '\\033]22;pointer\\007'; echo pointer; read x; \
         printf '\\033[?1000l\\033]22;\\007'; echo reset; read x",
    ]) else {
        return;
    };
    h.wait_for_text("tracking");
    assert_eq!(h.session.mouse_shape(), MouseShape::Default);
    // A shape the program asks for (OSC 22) still wins.
    h.session.write(b"\n");
    h.wait_for_text("pointer");
    assert_eq!(h.session.mouse_shape(), MouseShape::Pointer);
    h.session.write(b"\n");
    h.wait_for_text("reset");
    assert_eq!(h.session.mouse_shape(), MouseShape::Text);
    h.session.write(b"\n");
}

#[cfg(unix)]
#[test]
fn precise_scrolling_sends_arrows_on_the_alternate_screen() {
    let Some(mut h) = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "printf '\\033[?1049h\\033[?1007h'; echo ready; cat -v",
    ]) else {
        return;
    };
    h.wait_for("the alternate screen", |h| {
        h.lines().iter().any(|l| l == "ready")
    });
    assert_eq!(
        h.session.scroll_lines(-1.0).unwrap(),
        MouseOutcome::Reported
    );
    h.wait_for_text("^[[A");
}

const GLIDE_FRAME: Duration = Duration::from_millis(16);

/// Ticks the glide at 60 frames per second until it ends; gives the number of ticks.
fn glide_to_the_end(session: &Session) -> usize {
    let mut ticks = 1;
    while session.scroll_glide_tick(GLIDE_FRAME).unwrap() {
        ticks += 1;
        assert!(ticks < 1000, "the glide does not end");
    }
    ticks
}

#[test]
fn glide_scrolls_the_view_and_ends() {
    let Some(mut h) = Harness::spawn(&sixty_rows()) else {
        return;
    };
    h.wait_for_text("$");
    h.wait_for("the bottom", |h| h.lines()[0] == "row 37");
    assert!(h.session.scroll_glide_start(-42.0));
    glide_to_the_end(&h.session);
    // (42 - 4) / 4 = 9.5 lines.
    h.wait_for("nine lines up", |h| h.lines()[0] == "row 28");
    assert!(!h.session.scroll_glide_tick(GLIDE_FRAME).unwrap());
    h.session.write(b"\n");
}

#[test]
fn glide_stops_at_the_top() {
    let Some(mut h) = Harness::spawn(&sixty_rows()) else {
        return;
    };
    h.wait_for_text("$");
    assert!(h.session.scroll_glide_start(-2000.0));
    // The full glide is approximately 97 ticks.
    assert!(glide_to_the_end(&h.session) < 20);
    h.wait_for("the top", |h| h.lines()[0] == "row 0");
    // The glide left no fraction behind.
    assert_eq!(h.session.scroll_lines(0.6).unwrap(), MouseOutcome::Ignored);
    assert_eq!(h.session.scroll_lines(0.6).unwrap(), MouseOutcome::Scrolled);
    h.session.write(b"\n");
}

#[test]
fn input_ends_a_glide() {
    let Some(mut h) = Harness::spawn(&sixty_rows()) else {
        return;
    };
    h.wait_for_text("$");
    let ends_the_glide = |what: &str, input: &dyn Fn()| {
        assert!(h.session.scroll_glide_start(-200.0), "{what}");
        assert!(h.session.scroll_glide_tick(GLIDE_FRAME).unwrap(), "{what}");
        input();
        assert!(!h.session.scroll_glide_tick(GLIDE_FRAME).unwrap(), "{what}");
    };
    ends_the_glide("a precise scroll", &|| {
        h.session.scroll_lines(0.1).unwrap();
    });
    ends_the_glide("a button press", &|| {
        h.click(MouseAction::Press, 2, 2);
    });
    ends_the_glide("a key press", &|| h.type_text("x"));
    h.session.write(b"\n");
}

/// With mouse reporting, a glide goes to the program as wheel reports, as the momentum
/// events of macOS do: one report for each whole line, at the last pointer position.
#[cfg(unix)]
#[test]
fn glide_sends_wheel_reports_with_mouse_reporting() {
    let Some(mut h) = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "printf '\\033[?1000h\\033[?1006h'; echo ready; cat -v",
    ]) else {
        return;
    };
    h.wait_for("mouse reporting", |h| {
        h.lines().iter().any(|l| l == "ready")
    });
    h.click(MouseAction::Motion, 4, 2);
    assert!(h.session.wheel_reported());
    assert!(h.session.scroll_glide_start(-42.0));
    glide_to_the_end(&h.session);
    // (42 - 4) / 4 = 9.5 lines. The reports wrap, so count them in all rows together.
    let reports = |h: &Harness| h.lines().concat().matches("^[[<64;5;3M").count();
    h.wait_for("nine wheel reports", |h| reports(h) >= 9);
    assert_eq!(reports(&h), 9, "{:?}", h.lines());
}

/// A glide ends when mouse reporting turns on or off: its lines would go to a different
/// place than the fingers sent them.
#[cfg(unix)]
#[test]
fn glide_ends_when_mouse_reporting_changes() {
    let Some(mut h) = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "seq 1 60; printf '\\033[?1000h'; read x; printf '\\033[?1000l'; read x; \
         printf '\\033[?1000h'; read x",
    ]) else {
        return;
    };
    h.wait_for("mouse reporting on", |h| h.session.wheel_reported());
    assert!(h.session.scroll_glide_start(-200.0));
    assert!(h.session.scroll_glide_tick(GLIDE_FRAME).unwrap());
    h.session.write(b"\n");
    h.wait_for("mouse reporting off", |h| !h.session.wheel_reported());
    assert!(!h.session.scroll_glide_tick(GLIDE_FRAME).unwrap());

    assert!(h.session.scroll_glide_start(-200.0));
    assert!(h.session.scroll_glide_tick(GLIDE_FRAME).unwrap());
    h.session.write(b"\n");
    h.wait_for("mouse reporting on again", |h| h.session.wheel_reported());
    assert!(!h.session.scroll_glide_tick(GLIDE_FRAME).unwrap());
    h.session.write(b"\n");
}

#[cfg(unix)]
#[test]
fn glide_sends_arrows_on_the_alternate_screen() {
    let Some(mut h) = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "printf '\\033[?1049h\\033[?1007h'; echo ready; cat -v",
    ]) else {
        return;
    };
    h.wait_for("the alternate screen", |h| {
        h.lines().iter().any(|l| l == "ready")
    });
    assert!(!h.session.wheel_reported());
    assert!(h.session.scroll_glide_start(-42.0));
    glide_to_the_end(&h.session);
    h.wait_for_text(&"^[[A".repeat(9));
    let lines = h.lines();
    assert!(
        !lines.iter().any(|l| l.contains(&"^[[A".repeat(10))),
        "{lines:?}"
    );
}

/// A program that ends right after it started with no input keeps its pane
/// (`Workspace`); a focus report that the program asked for is not input.
#[cfg(unix)]
#[test]
fn focus_reports_are_not_input_but_typing_is() {
    let Some(mut h) =
        Harness::spawn(&["/bin/sh", "-c", "printf '\\033[?1004h'; echo ready; cat -v"])
    else {
        return;
    };
    h.wait_for_text("ready");
    h.session.focus(false);
    h.session.focus(true);
    h.wait_for_text("^[[O^[[I");
    assert!(!h.session.had_input(), "focus reports");

    h.type_text("x");
    assert!(h.session.had_input(), "typing");
}

#[cfg(unix)]
#[test]
fn cursor_blink_resets_on_typing_and_arrows() {
    use pytty_core::KeyAction;

    let Some(mut h) = Harness::spawn_with(
        &["/bin/sh", "-c", "stty -echo; printf 'abc'; cat >/dev/null"],
        |c| {
            c.cursor_blink = true;
        },
    ) else {
        return;
    };
    h.wait_for("blinking cursor after prompt", |h| {
        h.lines().iter().any(|l| l == "abc") && h.session.cursor_blinking()
    });
    assert!(h.frame.cursor.is_some());

    // Toggling the blink phase off hides the cursor without advancing the epoch.
    let epoch = h.session.cursor_blink_epoch();
    h.session.set_cursor_blink_on(false);
    h.session.fill_frame(&mut h.frame).unwrap();
    assert!(h.frame.cursor.is_none(), "cursor hidden in off phase");
    assert_eq!(h.session.cursor_blink_epoch(), epoch);

    // Pressing Left arrow forces the cursor visible and advances the epoch.
    assert!(
        h.session
            .key(&KeyEvent::press(KeyCode::ArrowLeft, Mods::empty()))
            .unwrap()
    );
    let epoch = {
        let next = h.session.cursor_blink_epoch();
        assert!(next > epoch, "Left press must advance blink epoch");
        next
    };
    assert!(h.session.needs_render());
    h.session.fill_frame(&mut h.frame).unwrap();
    assert!(
        h.frame.cursor.is_some(),
        "cursor visible right after Left press"
    );

    // Repeating Right arrow while blinked off also brings the cursor back.
    h.session.set_cursor_blink_on(false);
    h.session.fill_frame(&mut h.frame).unwrap();
    assert!(h.frame.cursor.is_none());
    let mut right_repeat = KeyEvent::press(KeyCode::ArrowRight, Mods::empty());
    right_repeat.action = KeyAction::Repeat;
    assert!(h.session.key(&right_repeat).unwrap());
    let epoch = {
        let next = h.session.cursor_blink_epoch();
        assert!(next > epoch, "Right repeat must advance blink epoch");
        next
    };
    h.session.fill_frame(&mut h.frame).unwrap();
    assert!(
        h.frame.cursor.is_some(),
        "cursor visible right after Right repeat"
    );

    // Key release and lone modifiers must not reset a blinked-off cursor.
    h.session.set_cursor_blink_on(false);
    h.session.fill_frame(&mut h.frame).unwrap();
    assert!(h.frame.cursor.is_none());
    let mut release = KeyEvent::press(KeyCode::ArrowRight, Mods::empty());
    release.action = KeyAction::Release;
    let _ = h.session.key(&release).unwrap();
    let _ = h
        .session
        .key(&KeyEvent::press(KeyCode::ShiftLeft, Mods::SHIFT))
        .unwrap();
    assert_eq!(h.session.cursor_blink_epoch(), epoch);
    h.session.fill_frame(&mut h.frame).unwrap();
    assert!(h.frame.cursor.is_none());

    // Typing a character resets blink back to visible.
    h.type_text("x");
    assert!(h.session.cursor_blink_epoch() > epoch);
    h.session.fill_frame(&mut h.frame).unwrap();
    assert!(h.frame.cursor.is_some());
}

#[cfg(unix)]
#[test]
fn cursor_blink_resets_when_cursor_moves() {
    let Some(mut h) = Harness::spawn_with(
        &[
            "/bin/sh",
            "-c",
            "stty -echo; printf 'abcd'; read x; printf '\\033[D'; read x; \
             printf '\\033[?25l\\033[2;1Hdone\\033[1;4H\\033[?25h'; read x",
        ],
        |c| c.cursor_blink = true,
    ) else {
        return;
    };
    h.wait_for("initial cursor at col 4", |h| {
        h.frame.cursor.is_some_and(|c| c.col == 4 && c.row == 0) && h.session.cursor_blinking()
    });

    // Blink off while stationary, then move the cursor left from program output.
    h.session.set_cursor_blink_on(false);
    h.session.fill_frame(&mut h.frame).unwrap();
    assert!(h.frame.cursor.is_none());
    let epoch = h.session.cursor_blink_epoch();

    h.session.write(b"\n");
    h.wait_for("cursor moved left and turned visible", |h| {
        h.frame.cursor.is_some_and(|c| c.col == 3 && c.row == 0)
    });
    let epoch = {
        let next = h.session.cursor_blink_epoch();
        assert!(next > epoch, "cursor movement must advance blink epoch");
        next
    };

    // A status-bar style redraw that hides the cursor, paints another row, and returns to
    // the same cell before showing it again must not inhibit blinking.
    h.session.set_cursor_blink_on(false);
    h.session.fill_frame(&mut h.frame).unwrap();
    assert!(h.frame.cursor.is_none());

    h.session.write(b"\n");
    h.wait_for_text("done");
    assert_eq!(h.session.cursor_blink_epoch(), epoch);
    assert!(h.frame.cursor.is_none());
    h.session.write(b"\n");
}
