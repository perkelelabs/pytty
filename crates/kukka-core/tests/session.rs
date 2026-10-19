//! Headless harness: real child processes on a real PTY, waiting on the session's wakeup
//! callback (never sleeping) and asserting on the rendered frame.

#![cfg(unix)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use kukka_core::frame_types::OverlayKind;
use kukka_core::{
    Event, Frame, GridSize, KeyCode, KeyEvent, Mods, MouseAction, MouseButton, MouseEvent,
    MouseOutcome, PasteOutcome, Scroll, SearchQuery, Session, SessionConfig, Theme,
};
use parking_lot::{Condvar, Mutex};

const CELL_W: u32 = 8;
const CELL_H: u32 = 16;
const TIMEOUT: Duration = Duration::from_secs(10);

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

impl Harness {
    fn spawn(command: &[&str]) -> Self {
        let signal = Arc::new(Signal::default());
        let wakeup = {
            let signal = signal.clone();
            Arc::new(move || {
                *signal.fired.lock() = true;
                signal.cv.notify_all();
            })
        };
        let config = SessionConfig {
            command: command.iter().map(|s| (*s).to_owned()).collect(),
            // A quiet, predictable interactive sh.
            env: vec![
                ("PS1".into(), "$ ".into()),
                ("ENV".into(), String::new()),
                ("HISTFILE".into(), "/dev/null".into()),
            ],
            size: GridSize {
                cell_width: CELL_W,
                cell_height: CELL_H,
                ..GridSize::new(80, 24)
            },
            ..SessionConfig::default()
        };
        Self {
            session: Session::spawn(config, wakeup).expect("spawn"),
            signal,
            frame: Frame::default(),
            events: Vec::new(),
        }
    }

    fn shell() -> Self {
        let mut h = Self::spawn(&["/bin/sh"]);
        h.wait_for("the prompt", |h| {
            h.lines().iter().any(|l| l.starts_with('$'))
        });
        h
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
        self.session
            .mouse(&MouseEvent {
                action,
                button: Some(MouseButton::Left),
                mods: Mods::empty(),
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
    let mut h = Harness::spawn(&["/bin/sh", "-c", "printf 'hello \\033[31mred\\033[0m\\n'"]);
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
    let mut h = Harness::shell();
    h.type_text("echo $((6 * 7))\n");
    h.wait_for("the result and the next prompt", |h| {
        let lines = h.lines();
        let Some(at) = lines.iter().position(|l| l == "42") else {
            return false;
        };
        h.frame
            .cursor
            .is_some_and(|c| usize::from(c.row) == at + 1 && lines[at + 1] == "$")
    });
}

#[test]
fn resize_reaches_the_program() {
    let mut h = Harness::shell();
    h.session
        .resize(GridSize {
            cell_width: CELL_W,
            cell_height: CELL_H,
            ..GridSize::new(100, 30)
        })
        .unwrap();
    h.session.write(b"stty size\n");
    h.wait_for_text("30 100");
    assert_eq!(h.frame.cols, 100);
    assert_eq!(h.frame.rows.len(), 30);
}

#[test]
fn reports_title_cwd_notification_and_exit() {
    let mut h = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "printf '\\033]2;my title\\007\\033]7;file://host/tmp/a%%20b\\007\\033]9;done\\007'; exit 7",
    ]);
    h.wait_for("the exit event", |h| {
        h.events.iter().any(|e| matches!(e, Event::ChildExited(_)))
    });
    assert!(h.events.contains(&Event::TitleChanged("my title".into())));
    assert!(h.events.iter().any(|e| matches!(
        e,
        Event::CwdChanged(cwd) if cwd.path == std::path::Path::new("/tmp/a b")
    )));
    assert!(h.events.contains(&Event::Notification {
        title: String::new(),
        body: "done".into()
    }));
    let Some(Event::ChildExited(status)) = h.events.last() else {
        panic!("exit is last: {:?}", h.events);
    };
    assert_eq!(status.code, Some(7));
    assert_eq!(h.session.exit_status(), Some(*status));
    assert_eq!(h.session.title(), "my title");
}

#[test]
fn paste_is_bracketed_when_asked_and_guarded() {
    let mut h = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "echo plain; read a; printf '\\033[?2004h'; echo bracketed; cat -v",
    ]);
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
    let mut h = Harness::spawn(&["/bin/sh", "-c", "printf 'select me please'; read x"]);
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

#[test]
fn searches_and_scrolls_back() {
    let mut h = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "i=0; while [ $i -lt 60 ]; do echo \"line $i\"; i=$((i+1)); done; echo needle; read x",
    ]);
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
fn wheel_scrolls_the_viewport() {
    let mut h = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "i=0; while [ $i -lt 60 ]; do echo \"row $i\"; i=$((i+1)); done; read x",
    ]);
    h.wait_for_text("row 59");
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

#[test]
fn spawn_failure_is_an_error() {
    let result = Session::spawn(
        SessionConfig {
            command: vec!["/nonexistent/kukka-test".into()],
            ..SessionConfig::default()
        },
        Arc::new(|| {}),
    );
    assert!(matches!(result, Err(kukka_core::Error::Spawn(_))));
}

#[test]
fn precise_scrolling_accumulates_fractions() {
    let mut h = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "i=0; while [ $i -lt 60 ]; do echo \"row $i\"; i=$((i+1)); done; read x",
    ]);
    h.wait_for_text("row 59");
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

#[test]
fn precise_scrolling_reports_wheel_events() {
    // cat -v makes the reports the terminal sends visible through the tty echo.
    let mut h = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "printf '\\033[?1000h\\033[?1006h'; echo ready; cat -v",
    ]);
    h.wait_for("mouse reporting", |h| {
        h.lines().iter().any(|l| l == "ready")
    });
    // Motion is not reported in this mode, but it places the pointer.
    h.click(MouseAction::Motion, 4, 2);
    assert_eq!(h.session.scroll_lines(2.0).unwrap(), MouseOutcome::Reported);
    h.wait_for_text("^[[<65;5;3M^[[<65;5;3M");
}

#[test]
fn precise_scrolling_sends_arrows_on_the_alternate_screen() {
    let mut h = Harness::spawn(&[
        "/bin/sh",
        "-c",
        "printf '\\033[?1049h\\033[?1007h'; echo ready; cat -v",
    ]);
    h.wait_for("the alternate screen", |h| {
        h.lines().iter().any(|l| l == "ready")
    });
    assert_eq!(
        h.session.scroll_lines(-1.0).unwrap(),
        MouseOutcome::Reported
    );
    h.wait_for_text("^[[A");
}
