//! A result (`done`) in the focused pane stays until the user acts on the pane, leaves it, or
//! comes back to its window. The reports come from `Session::report_status`, as from
//! `pytty report`, so that the tests do not wait for a program.
#![cfg(unix)]

use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use pytty_core::{
    Action, AgentPaneState, AgentsScope, AgentsSort, Config, Direction, Event, KeyAction, KeyCode,
    KeyEvent, Mods, MouseAction, MouseButton, MouseEvent, Notify, PaneId, PasteOutcome,
    ProgramState, ProgramStatusReport, SpawnOptions, TabOrder, WindowId, Workspace, WorkspaceEvent,
};

const TIMEOUT: Duration = Duration::from_secs(10);

struct Harness {
    ws: Workspace,
    woken: mpsc::Receiver<()>,
    window: WindowId,
    /// The focused pane of `window`, which has the keyboard focus. It runs sh, an agent
    /// program here.
    pane: PaneId,
}

impl Harness {
    fn new() -> Self {
        Self::with("read x", |_| {})
    }

    /// Panes run `script` in sh.
    fn with(script: &str, change: impl FnOnce(&mut Config)) -> Self {
        let mut config = Config::default();
        config.terminal.command = vec!["/bin/sh".into(), "-c".into(), script.into()];
        config.window.confirm_close = false;
        config.sidebar.agent_programs.push("sh".into());
        config.sidebar.agents_scope = AgentsScope::All;
        config.sidebar.agents_sort = AgentsSort::Priority;
        change(&mut config);
        let (wake, woken) = mpsc::channel();
        let (mut ws, problems) = Workspace::new(
            config,
            Arc::new(move |_: Notify| {
                let _ = wake.send(());
            }),
        );
        assert!(problems.is_empty(), "{problems:?}");
        ws.set_shows_spaces(true);
        let window = ws.open_window(None).unwrap();
        ws.set_window_focused(window, true);
        let pane = ws.focused_pane(window).unwrap();
        let mut h = Self {
            ws,
            woken,
            window,
            pane,
        };
        h.wait_for_agent(pane);
        h
    }

    fn wait_until(&mut self, what: &str, done: impl Fn(&Workspace) -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            self.ws.poll_events();
            if done(&self.ws) {
                return;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            let _ = self.woken.recv_timeout(Duration::from_millis(20));
        }
    }

    fn wait_for_agent(&mut self, pane: PaneId) {
        self.wait_until("the name of the program", |ws| {
            ws.agent_pane(pane).is_some_and(|agent| agent.name == "sh")
        });
    }

    /// The program in `pane` reports `state` for the record `id`; the workspace handles it.
    fn report_as(
        &mut self,
        pane: PaneId,
        id: Option<&str>,
        state: ProgramState,
    ) -> Vec<WorkspaceEvent> {
        let session = self.ws.session(pane).unwrap();
        session.report_status(ProgramStatusReport {
            id: id.map(str::to_owned),
            state,
            kind: None,
            progress: None,
            app: None,
            title: None,
            msg: None,
        });
        self.ws.poll_events()
    }

    fn report(&mut self, pane: PaneId, state: ProgramState) -> Vec<WorkspaceEvent> {
        self.report_as(pane, None, state)
    }

    /// New work in the focused pane ends with a result.
    fn finish(&mut self) {
        self.report(self.pane, ProgramState::Working);
        self.report(self.pane, ProgramState::Done);
        self.assert_state(AgentPaneState::Done, "the new result");
    }

    /// The state of the pane, also after two more polls.
    fn assert_state(&mut self, state: AgentPaneState, what: &str) {
        self.assert_state_of(self.pane, state, what);
    }

    fn assert_state_of(&mut self, pane: PaneId, state: AgentPaneState, what: &str) {
        for _ in 0..3 {
            assert_eq!(self.ws.pane_state(pane), Some(state), "{what}");
            self.ws.poll_events();
        }
    }

    /// A new tab, which gets the focus.
    fn new_tab(&mut self) -> PaneId {
        let after = self.ws.focused_pane(self.window).unwrap();
        assert!(self.ws.perform(Action::NewTab, after).unwrap());
        let pane = self.ws.focused_pane(self.window).unwrap();
        self.wait_for_agent(pane);
        pane
    }

    fn rows(&self) -> Vec<PaneId> {
        let rows = self.ws.agent_panes(self.window);
        rows.iter().map(|row| row.pane).collect()
    }

    fn tabs(&self) -> Vec<PaneId> {
        let tabs = self.ws.snapshot(self.window).unwrap().tabs;
        tabs.iter().map(|tab| tab.focused).collect()
    }

    /// The `agent_since` lines of the `session.toml` that the workspace saves now.
    fn saved_times(&self, name: &str) -> Vec<String> {
        let name = format!("pytty-finished-{name}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        self.ws.save_session(&dir, false).unwrap();
        let text = std::fs::read_to_string(dir.join("session.toml")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let lines = text.lines().filter(|line| line.contains("agent_since"));
        lines.map(|line| line.trim().to_owned()).collect()
    }
}

fn typed() -> KeyEvent {
    KeyEvent::text(KeyCode::KeyA, Mods::empty(), "a")
}

fn released(event: KeyEvent) -> KeyEvent {
    KeyEvent {
        action: KeyAction::Release,
        ..event
    }
}

fn shift() -> KeyEvent {
    KeyEvent::press(KeyCode::ShiftLeft, Mods::SHIFT)
}

fn mouse(action: MouseAction, button: Option<MouseButton>) -> MouseEvent {
    MouseEvent {
        action,
        button,
        mods: Mods::empty(),
        x: 5.0,
        y: 5.0,
    }
}

fn click() -> MouseEvent {
    mouse(MouseAction::Press, Some(MouseButton::Left))
}

fn wheel() -> MouseEvent {
    mouse(MouseAction::Press, Some(MouseButton::WheelUp))
}

#[test]
fn a_result_in_the_focused_pane_stays_and_the_frontends_get_it() {
    let mut h = Harness::new();
    let pane = h.pane;
    let events = h.report(pane, ProgramState::Done);
    let done = |event: &WorkspaceEvent| {
        matches!(event, WorkspaceEvent::Pane { pane: of, event: Event::StatusChanged(status) }
            if *of == pane && status.records.iter().any(|r| r.state == ProgramState::Done))
    };
    assert!(events.iter().any(done), "{events:?}");
    h.assert_state(AgentPaneState::Done, "in the focused pane");
    assert!(h.ws.activity().iter().any(|entry| entry.pane == pane));
}

#[test]
fn a_result_stays_in_another_application_and_ends_when_the_user_comes_back() {
    let mut h = Harness::new();
    h.finish();
    h.ws.set_window_focused(h.window, false);
    h.assert_state(AgentPaneState::Done, "another application");
    h.ws.set_window_focused(h.window, true);
    h.assert_state(AgentPaneState::Idle, "back in the window");
}

#[test]
fn each_user_action_in_the_pane_ends_its_result() {
    type Act = fn(&mut Workspace, PaneId);
    let actions: [(&str, Act); 15] = [
        ("a key press", |ws, p| {
            assert!(ws.key(p, &typed()).unwrap());
        }),
        ("a paste", |ws, p| {
            assert_eq!(ws.paste(p, "x").unwrap(), PasteOutcome::Pasted);
        }),
        ("a confirmed paste", |ws, p| {
            ws.paste_unchecked(p, "x").unwrap()
        }),
        ("an escaped paste", |ws, p| {
            ws.paste_escaped(p, "x").unwrap();
        }),
        ("the composer", |ws, p| {
            ws.send_composer(p, "x", false).unwrap()
        }),
        ("a click", |ws, p| {
            ws.mouse(p, &click()).unwrap();
        }),
        ("a click on a link", |ws, p| {
            ws.open_link(p, None);
        }),
        ("a wheel event", |ws, p| {
            ws.mouse(p, &wheel()).unwrap();
        }),
        ("a touchpad scroll", |ws, p| {
            ws.scroll(p, -0.5).unwrap();
        }),
        ("the scrollbar", |ws, p| ws.scroll_to_row(p, 0)),
        ("a scroll action", |ws, p| {
            ws.perform(Action::ScrollPageUp, p).unwrap();
        }),
        ("a jump to a prompt", |ws, p| {
            ws.perform(Action::ScrollToPrompt(-1), p).unwrap();
        }),
        ("text of an input method", |ws, p| {
            assert!(ws.text_without_key(p));
        }),
        ("a binding that sends bytes", |ws, p| {
            let key = KeyEvent::press(KeyCode::F9, Mods::empty());
            assert!(ws.key(p, &key).unwrap());
        }),
        ("send_prefix", |ws, p| {
            assert!(ws.perform(Action::SendPrefix, p).unwrap());
        }),
    ];
    let mut h = Harness::with("read x", |config| {
        config.keybindings.insert("f9".into(), "send_text:x".into());
    });
    let working = h.new_tab();
    assert!(h.ws.focus_pane(h.pane));
    h.report(working, ProgramState::Working);
    for (what, act) in actions {
        h.finish();
        act(&mut h.ws, h.pane);
        h.assert_state(AgentPaneState::Idle, what);
        assert_eq!(
            h.rows(),
            [h.pane, working],
            "{what}: the row keeps its place"
        );
    }
}

/// Text that is empty, a scroll of nothing and the end of a gesture are no user actions.
#[test]
fn an_action_that_does_nothing_keeps_the_result() {
    let mut h = Harness::new();
    h.finish();
    h.ws.paste(h.pane, "").unwrap();
    h.ws.paste_unchecked(h.pane, "").unwrap();
    h.ws.send_composer(h.pane, "", false).unwrap();
    h.ws.scroll(h.pane, 0.0).unwrap();
    h.ws.scroll(h.pane, f64::NAN).unwrap();
    h.assert_state(AgentPaneState::Done, "nothing went to the pane");
}

#[test]
fn a_wheel_event_ends_the_result_also_when_the_program_gets_it() {
    let mut h = Harness::with("printf '\\033[?1000h\\033]0;ready\\007'; read x", |_| {});
    let pane = h.pane;
    h.wait_until("mouse reporting", |ws| ws.pane_title(pane) == "ready");
    h.finish();
    let outcome = h.ws.mouse(pane, &wheel()).unwrap();
    assert_eq!(outcome, pytty_core::MouseOutcome::Reported);
    h.assert_state(AgentPaneState::Idle, "the wheel");
}

/// The program asks for all key events (kitty keyboard protocol): a modifier alone and a
/// release go to it, but they are not typing.
#[test]
fn a_modifier_a_release_and_pointer_motion_end_no_result() {
    let mut h = Harness::with("stty raw -echo; printf '\\033[>31u'; read x", |_| {});
    let pane = h.pane;
    h.wait_until("the keyboard protocol", |ws| {
        !ws.session(pane).unwrap().is_primary_legacy_keys()
    });
    for (report, state, after) in [
        (
            ProgramState::Done,
            AgentPaneState::Done,
            AgentPaneState::Idle,
        ),
        // No report is left, and a failure is no result.
        (
            ProgramState::Error,
            AgentPaneState::Error,
            AgentPaneState::Unknown,
        ),
    ] {
        h.report(pane, ProgramState::Working);
        h.report(pane, report);
        assert!(h.ws.key(pane, &shift()).unwrap(), "it goes to the program");
        assert!(h.ws.key(pane, &released(shift())).unwrap());
        assert!(h.ws.key(pane, &released(typed())).unwrap());
        h.ws.mouse(pane, &mouse(MouseAction::Motion, None)).unwrap();
        h.assert_state(state, "no typing");
        assert!(h.ws.key(pane, &typed()).unwrap());
        h.assert_state(after, "a key press");
    }
}

#[test]
fn a_result_ends_when_the_user_goes_to_another_place() {
    type Go = fn(&mut Harness);
    let ways: [(&str, Go); 4] = [
        ("another pane of the split", |h| {
            assert!(
                h.ws.perform(Action::FocusPane(Direction::Right), h.pane)
                    .unwrap()
            );
        }),
        ("another tab", |h| {
            assert!(h.ws.perform(Action::NewTab, h.pane).unwrap());
        }),
        ("another space", |h| {
            assert!(h.ws.perform(Action::NewSpace, h.pane).unwrap());
        }),
        ("another window", |h| {
            let other = h.ws.open_window(None).unwrap();
            h.ws.set_window_focused(h.window, false);
            h.ws.set_window_focused(other, true);
        }),
    ];
    for (what, go) in ways {
        let mut h = Harness::new();
        let (pane, window) = (h.pane, h.window);
        assert!(
            h.ws.perform(Action::Split(Direction::Right), pane).unwrap(),
            "{what}"
        );
        assert!(h.ws.focus_pane(pane));
        assert_eq!(h.ws.focused_pane(window), Some(pane));
        h.finish();
        go(&mut h);
        h.assert_state(AgentPaneState::Idle, what);
    }
}

/// D6: the user did not come back to the pane, so the result is new for them.
#[test]
fn a_result_that_came_without_the_focus_stays_when_another_window_gets_it() {
    let mut h = Harness::new();
    let other = h.ws.open_window(None).unwrap();
    h.ws.set_window_focused(other, false);
    h.ws.set_window_focused(h.window, false);
    h.finish();
    h.ws.set_window_focused(other, true);
    h.assert_state(AgentPaneState::Done, "the other window");
}

/// A frontend can give the focus again to a window that has it, after a layout change.
#[test]
fn the_same_focus_again_keeps_the_result() {
    let mut h = Harness::new();
    h.finish();
    h.ws.set_window_focused(h.window, true);
    h.assert_state(AgentPaneState::Done, "the same window");
}

#[test]
fn a_new_window_ends_the_result_when_it_gets_the_focus() {
    let mut h = Harness::new();
    h.finish();
    let new = h.ws.open_window(None).unwrap();
    h.assert_state(AgentPaneState::Done, "the window opened");
    h.ws.set_window_focused(new, true);
    h.assert_state(AgentPaneState::Idle, "the window has the focus");
}

#[test]
fn the_same_focus_again_keeps_the_result_of_a_pane_that_two_windows_show() {
    let mut h = Harness::new();
    let view = h.ws.open_view().unwrap();
    assert_eq!(h.ws.focused_pane(view), Some(h.pane));
    h.ws.set_window_focused(view, false);
    h.ws.set_window_focused(h.window, true);
    h.finish();
    h.ws.use_view(view);
    h.ws.set_window_focused(h.window, true);
    h.assert_state(AgentPaneState::Done, "the pane shows in the window");
}

/// The browser frontend calls `use_view` before it tells the focus.
#[test]
fn a_result_ends_when_the_user_goes_to_a_view_of_the_same_spaces() {
    let mut h = Harness::new();
    let other = h.new_tab();
    let view = h.ws.open_view().unwrap();
    assert_eq!(h.ws.focused_pane(view), Some(other));
    h.ws.use_view(h.window);
    assert!(h.ws.focus_pane(h.pane));
    h.ws.set_window_focused(h.window, true);
    assert_eq!(h.ws.focused_pane(view), Some(other));
    h.finish();
    h.ws.set_window_focused(h.window, false);
    h.ws.use_view(view);
    h.ws.set_window_focused(view, true);
    h.assert_state(AgentPaneState::Idle, "the view");
}

#[test]
fn a_shared_window_that_opens_in_the_background_ends_no_result() {
    let mut h = Harness::new();
    h.ws.open_view().unwrap();
    h.ws.use_view(h.window);
    h.finish();
    h.ws.set_window_focused(h.window, false);
    let new = h.ws.open_window(None).unwrap();
    assert_ne!(h.ws.focused_pane(new), Some(h.pane));
    h.assert_state(AgentPaneState::Done, "the window opened");
    h.ws.set_window_focused(new, true);
    h.assert_state(AgentPaneState::Idle, "the window has the focus");
}

/// The window with a second space, where the focus is on the pane of the first one.
fn two_spaces() -> (Harness, PaneId) {
    let mut h = Harness::with("read x", |config| config.sidebar.navigation_follows = true);
    assert!(h.ws.perform(Action::NewSpace, h.pane).unwrap());
    let second = h.ws.focused_pane(h.window).unwrap();
    h.wait_for_agent(second);
    let first_space = h.ws.spaces(h.window).unwrap().spaces[0].id;
    assert!(h.ws.select_space(first_space));
    assert_eq!(h.ws.focused_pane(h.window), Some(h.pane));
    (h, second)
}

#[test]
fn navigation_mode_ends_a_result_only_when_it_ends_in_another_pane() {
    for (key, state) in [
        (KeyCode::Escape, AgentPaneState::Done),
        (KeyCode::Enter, AgentPaneState::Idle),
    ] {
        let (mut h, second) = two_spaces();
        h.finish();
        assert!(h.ws.perform(Action::NavigateSidebar, h.pane).unwrap());
        let down = KeyEvent::press(KeyCode::ArrowDown, Mods::empty());
        assert!(h.ws.key(h.pane, &down).unwrap());
        assert_eq!(h.ws.focused_pane(h.window), Some(second));
        h.assert_state(AgentPaneState::Done, "the mode only shows another pane");

        let end = KeyEvent::press(key, Mods::empty());
        assert!(h.ws.key(second, &end).unwrap());
        assert!(h.ws.sidebar_navigation(h.window).is_none());
        h.assert_state(state, &format!("{key:?}"));
    }
}

/// The agent finishes in the pane where the user started the mode, and Esc goes back there.
#[test]
fn a_result_that_comes_during_navigation_mode_stays_after_escape() {
    let (mut h, _) = two_spaces();
    assert!(h.ws.perform(Action::NavigateSidebar, h.pane).unwrap());
    h.finish();
    let escape = KeyEvent::press(KeyCode::Escape, Mods::empty());
    assert!(h.ws.key(h.pane, &escape).unwrap());
    h.assert_state(AgentPaneState::Done, "Esc");
}

/// With `tab_order = "attention"` the tab under the user does not move: not when the result
/// comes or ends, and not at a later report behind another application.
#[test]
fn the_tab_of_a_result_in_the_focused_pane_does_not_move() {
    let mut h = Harness::with("read x", |config| {
        config.window.tab_order = TabOrder::Attention;
    });
    let second = h.new_tab();
    let tabs = [h.pane, second];
    h.pane = second;
    h.finish();
    assert_eq!(h.tabs(), tabs, "the result came");

    h.ws.set_window_focused(h.window, false);
    h.report_as(second, Some("child"), ProgramState::Working);
    h.assert_state(AgentPaneState::Done, "another application");
    assert_eq!(h.tabs(), tabs, "a later report");

    h.ws.set_window_focused(h.window, true);
    h.assert_state(AgentPaneState::Working, "only the child works");
    assert_eq!(h.tabs(), tabs, "the result ended");

    // Without the focus a new result moves the tab, as before.
    h.report_as(second, Some("child"), ProgramState::Clear);
    h.ws.set_window_focused(h.window, false);
    h.finish();
    assert_eq!(h.tabs(), [second, tabs[0]], "a result without the focus");
}

#[test]
fn the_row_keeps_its_place_and_its_time_until_new_work() {
    let mut h = Harness::new();
    let other = h.new_tab();
    assert!(h.ws.focus_pane(h.pane));
    h.report(other, ProgramState::Working);
    h.finish();
    assert_eq!(h.rows(), [h.pane, other]);
    let times = h.saved_times("before");
    std::thread::sleep(Duration::from_millis(5));

    assert!(h.ws.key(h.pane, &typed()).unwrap());
    h.assert_state(AgentPaneState::Idle, "a key press");
    assert_eq!(h.rows(), [h.pane, other], "the place of the result");
    assert_eq!(h.saved_times("after"), times, "the agent finished then");

    // The other one starts to work after it, so it is the newest.
    h.report(h.pane, ProgramState::Working);
    h.report(other, ProgramState::Idle);
    h.report(other, ProgramState::Working);
    assert_eq!(h.rows(), [other, h.pane], "new work");
}

#[test]
fn first_agent_leaves_a_finished_pane_with_the_focus() {
    let mut h = Harness::new();
    let other = h.new_tab();
    assert!(h.ws.focus_pane(h.pane));
    h.finish();
    assert!(h.ws.perform(Action::FirstAgent, h.pane).unwrap());
    assert_eq!(h.ws.focused_pane(h.window), Some(other), "no other result");

    let blocked = h.new_tab();
    assert!(h.ws.focus_pane(h.pane));
    h.report(other, ProgramState::Working);
    h.report(blocked, ProgramState::Blocked);
    h.finish();
    assert!(h.ws.perform(Action::FirstAgent, h.pane).unwrap());
    assert_eq!(h.ws.focused_pane(h.window), Some(blocked));
}

#[test]
fn a_failure_ends_only_when_the_user_types() {
    let mut h = Harness::new();
    h.report(h.pane, ProgramState::Error);
    h.ws.mouse(h.pane, &click()).unwrap();
    h.ws.mouse(h.pane, &wheel()).unwrap();
    h.ws.scroll(h.pane, -1.0).unwrap();
    h.ws.paste(h.pane, "x").unwrap();
    h.ws.set_window_focused(h.window, false);
    h.ws.set_window_focused(h.window, true);
    h.assert_state(AgentPaneState::Error, "no key press");
    assert!(h.ws.key(h.pane, &typed()).unwrap());
    h.assert_state(AgentPaneState::Unknown, "a key press");
}

#[test]
fn a_result_that_answers_the_key_press_stays() {
    let script = "read x; printf '\\033]7501;state=done:app=answer\\033\\\\'; read x";
    let mut h = Harness::with(script, |_| {});
    let pane = h.pane;
    h.finish();
    let enter = KeyEvent::press(KeyCode::Enter, Mods::empty());
    assert!(h.ws.key(pane, &enter).unwrap());
    h.wait_until("the answer", |ws| {
        let records = ws.session(pane).unwrap().status().records;
        records.iter().any(|r| r.app.as_deref() == Some("answer"))
    });
    h.assert_state(AgentPaneState::Done, "the answer");
}

#[test]
fn a_paste_ends_the_result_only_when_the_user_confirms_it() {
    let mut h = Harness::with("while read x; do :; done", |config| {
        config.clipboard.confirm_paste = true;
    });
    h.finish();
    let text = "one\ntwo";
    let outcome = h.ws.paste(h.pane, text).unwrap();
    assert_eq!(outcome, PasteOutcome::NeedsConfirmation);
    h.assert_state(AgentPaneState::Done, "the question");
    h.ws.paste_unchecked(h.pane, text).unwrap();
    h.assert_state(AgentPaneState::Idle, "the paste");
}

#[test]
fn a_scroll_in_a_pane_without_the_focus_keeps_its_result() {
    let mut h = Harness::new();
    let spawn = SpawnOptions::default();
    let split = Action::Split(Direction::Right);
    assert!(h.ws.perform_with(split, h.pane, &spawn).unwrap());
    assert_ne!(h.ws.focused_pane(h.window), Some(h.pane));
    h.finish();
    h.ws.scroll(h.pane, -1.0).unwrap();
    h.ws.scroll_to_row(h.pane, 0);
    h.assert_state(AgentPaneState::Done, "a scroll without the focus");
}

#[test]
fn copy_mode_ends_a_result_and_no_failure() {
    let mut h = Harness::new();
    let down = KeyEvent::text(KeyCode::KeyJ, Mods::empty(), "j");
    for (report, state, after) in [
        (
            ProgramState::Done,
            AgentPaneState::Done,
            AgentPaneState::Idle,
        ),
        (
            ProgramState::Error,
            AgentPaneState::Error,
            AgentPaneState::Error,
        ),
    ] {
        h.report(h.pane, ProgramState::Working);
        h.report(h.pane, report);
        assert!(h.ws.perform(Action::CopyMode, h.pane).unwrap());
        h.assert_state(after, "the start of copy mode");

        h.report(h.pane, ProgramState::Working);
        h.report(h.pane, report);
        h.ws.key(h.pane, &shift()).unwrap();
        h.ws.key(h.pane, &released(shift())).unwrap();
        h.assert_state(state, "a modifier in copy mode");
        assert!(h.ws.key(h.pane, &down).unwrap());
        h.assert_state(after, "a key press in copy mode");
        h.ws.session(h.pane).unwrap().exit_copy_mode();
    }
}

#[test]
fn a_user_action_does_not_change_the_time_of_a_blocked_pane() {
    let mut h = Harness::new();
    h.report(h.pane, ProgramState::Done);
    h.report_as(h.pane, Some("child"), ProgramState::Blocked);
    h.assert_state(AgentPaneState::Blocked, "the more urgent state");
    let times = h.saved_times("blocked");
    assert_eq!(times.len(), 1, "{times:?}");
    std::thread::sleep(Duration::from_millis(5));
    h.ws.mouse(h.pane, &click()).unwrap();
    let records = h.ws.session(h.pane).unwrap().status().records;
    assert_eq!(records.len(), 1, "the result ended: {records:?}");
    h.assert_state(AgentPaneState::Blocked, "a click");
    assert_eq!(h.saved_times("clicked"), times);
}
