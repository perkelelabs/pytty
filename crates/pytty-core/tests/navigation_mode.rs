//! Navigation mode with the agents list: Tab goes to the agents list and back, Enter goes to
//! an agent pane, also in another window. The agent panes report a state (OSC 7501), so sh
//! only: cmd.exe cannot print the sequence.
#![cfg(unix)]

use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use pytty_core::{
    Action, AgentPaneState, Config, KeyAction, KeyCode, KeyEvent, Mods, Notify, PaneId,
    SidebarItem, SpawnOptions, WindowId, Workspace, WorkspaceEvent,
};

const TIMEOUT: Duration = Duration::from_secs(10);

struct Harness {
    ws: Workspace,
    woken: mpsc::Receiver<()>,
}

impl Harness {
    fn new(follows: bool) -> Self {
        Self::with(follows, &[], "read x")
    }

    /// A harness whose panes run `script` in sh, with the shortcuts `bindings`.
    fn with(follows: bool, bindings: &[(&str, &str)], script: &str) -> Self {
        let mut config = Config::default();
        config.window.confirm_close = false;
        config.terminal.command = vec!["/bin/sh".into(), "-c".into(), script.into()];
        config.sidebar.navigation_follows = follows;
        config.sidebar.agents_scope = pytty_core::AgentsScope::All;
        for (shortcut, action) in bindings {
            config
                .keybindings
                .insert((*shortcut).to_owned(), (*action).to_owned());
        }
        let (wake, woken) = mpsc::channel();
        let (mut ws, problems) = Workspace::new(
            config,
            Arc::new(move |_: Notify| {
                let _ = wake.send(());
            }),
        );
        assert!(problems.is_empty(), "{problems:?}");
        ws.set_shows_spaces(true);
        Self { ws, woken }
    }

    /// Poll as a frontend does until `done` is true. Returns the events of the wait.
    fn wait_until(&mut self, what: &str, done: impl Fn(&Workspace) -> bool) -> Vec<WorkspaceEvent> {
        let deadline = Instant::now() + TIMEOUT;
        let mut events = Vec::new();
        loop {
            events.extend(self.ws.poll_events());
            if done(&self.ws) {
                return events;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            let _ = self.woken.recv_timeout(Duration::from_millis(20));
        }
    }

    /// A new tab after `after`, in its space, whose sh reports the OSC 7501 `state`.
    fn agent_tab(&mut self, after: PaneId, state: &str) -> PaneId {
        let window = self.ws.window_of(after).unwrap();
        let script = format!("printf '\\033]7501;state={state}\\033\\\\'; read x");
        let spawn = SpawnOptions {
            command: Some(vec!["/bin/sh".into(), "-c".into(), script]),
            ..SpawnOptions::default()
        };
        assert!(self.ws.perform_with(Action::NewTab, after, &spawn).unwrap());
        self.ws.focused_pane(window).unwrap()
    }

    /// The panes of the agents list of `window`, in its order.
    fn rows(&self, window: WindowId) -> Vec<PaneId> {
        let rows = self.ws.agent_panes(window);
        rows.iter().map(|row| row.pane).collect()
    }

    /// A press of `code` with no release: the key stays held. A second press of the same key
    /// is a repeat for navigation mode (no wrap, no second Tab); use [`Harness::tap`] for that.
    fn key(&mut self, pane: PaneId, code: KeyCode, text: &str) {
        let event = if text.is_empty() {
            KeyEvent::press(code, Mods::empty())
        } else {
            KeyEvent::text(code, Mods::empty(), text)
        };
        assert!(
            self.ws.key(pane, &event).unwrap(),
            "the mode takes {code:?}"
        );
    }

    /// A press of `code` and its release: a key that the user does not hold.
    fn tap(&mut self, pane: PaneId, code: KeyCode) {
        self.key(pane, code, "");
        let release = KeyEvent {
            action: KeyAction::Release,
            ..KeyEvent::press(code, Mods::empty())
        };
        assert!(
            self.ws.key(pane, &release).unwrap(),
            "the mode took {code:?}"
        );
    }

    /// Poll as a frontend does for `time`, or until the title of `pane` is `title`. Returns
    /// whether it is.
    fn titled_within(&mut self, pane: PaneId, title: &str, time: Duration) -> bool {
        let deadline = Instant::now() + time;
        loop {
            self.ws.poll_events();
            if self.ws.pane_title(pane) == title {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            let _ = self.woken.recv_timeout(Duration::from_millis(20));
        }
    }

    fn selected(&self, window: WindowId) -> Option<SidebarItem> {
        self.ws.sidebar_navigation(window).map(|s| s.item)
    }

    fn active_space(&self, window: WindowId) -> usize {
        self.ws.spaces(window).unwrap().active_space
    }
}

/// Window with the shell `first` in space 1 and the agent pane `agent` in a second tab of
/// space 2. Space 1 shows.
fn window_with_an_agent_pane(h: &mut Harness) -> (WindowId, PaneId, PaneId) {
    let window = h.ws.open_window(None).unwrap();
    let first = h.ws.focused_pane(window).unwrap();
    assert!(h.ws.perform(Action::NewSpace, first).unwrap());
    let second = h.ws.focused_pane(window).unwrap();
    let agent = h.agent_tab(second, "working");
    let space = h.ws.spaces(window).unwrap().spaces[0].id;
    assert!(h.ws.select_space(space));
    h.wait_until("the agent pane", |ws| {
        ws.agent_panes(window).iter().any(|row| row.pane == agent)
    });
    (window, first, agent)
}

#[test]
fn tab_goes_to_the_agents_list_and_enter_goes_to_the_agent_pane() {
    let mut h = Harness::new(false);
    let (window, first, agent) = window_with_an_agent_pane(&mut h);
    let space = h.ws.spaces(window).unwrap().spaces[0].id;
    assert!(h.ws.perform(Action::NavigateSidebar, first).unwrap());

    h.tap(first, KeyCode::Tab);
    assert_eq!(h.selected(window), Some(SidebarItem::AgentPane(agent)));
    // Row 0 is the heading row of space 2.
    assert_eq!(h.ws.sidebar_navigation(window).unwrap().row, 1);
    assert_eq!(h.active_space(window), 0, "the window waits for Enter");
    h.tap(first, KeyCode::Tab);
    assert_eq!(h.selected(window), Some(SidebarItem::Space(space)));
    h.tap(first, KeyCode::Tab);

    h.key(first, KeyCode::Enter, "");
    assert_eq!(h.selected(window), None);
    assert_eq!(h.active_space(window), 1);
    assert_eq!(h.ws.focused_pane(window), Some(agent));
    assert_eq!(h.ws.last_pane(agent), Some(first));
}

/// A held Tab goes to the other list one time. With `navigation_follows` the first Tab gives
/// the focus to the agent pane, and a frontend whose terminal views keep their own held keys
/// (Linux) sends the first repeat in that view as a press.
#[test]
fn a_held_tab_goes_to_the_other_list_one_time() {
    let mut h = Harness::new(true);
    let (window, first, agent) = window_with_an_agent_pane(&mut h);
    assert!(h.ws.perform(Action::NavigateSidebar, first).unwrap());
    let tab = KeyEvent::press(KeyCode::Tab, Mods::empty());

    assert!(h.ws.key(first, &tab).unwrap());
    assert_eq!(h.selected(window), Some(SidebarItem::AgentPane(agent)));
    assert_eq!(h.ws.focused_pane(window), Some(agent), "the window follows");
    for held in [KeyAction::Press, KeyAction::Repeat] {
        let held = KeyEvent {
            action: held,
            ..tab.clone()
        };
        assert!(h.ws.key(agent, &held).unwrap());
        assert_eq!(
            h.selected(window),
            Some(SidebarItem::AgentPane(agent)),
            "a held Tab ({:?}) stays in the agents list",
            held.action
        );
    }
    h.ws.key(
        agent,
        &KeyEvent {
            action: KeyAction::Release,
            ..tab.clone()
        },
    )
    .unwrap();
    h.tap(agent, KeyCode::Tab);
    assert!(matches!(h.selected(window), Some(SidebarItem::Space(_))));
}

/// Up and Down wrap at the ends of the agents list as in the spaces list. A list of one row
/// keeps its selection.
#[test]
fn up_and_down_wrap_at_the_ends_of_the_agents_list() {
    let mut h = Harness::new(false);
    let (window, first, agent) = window_with_an_agent_pane(&mut h);
    assert!(h.ws.perform(Action::NavigateSidebar, first).unwrap());
    h.tap(first, KeyCode::Tab);
    for code in [KeyCode::ArrowDown, KeyCode::ArrowUp] {
        h.tap(first, code);
        assert_eq!(
            h.selected(window),
            Some(SidebarItem::AgentPane(agent)),
            "one row: {code:?} keeps the selection"
        );
    }
    h.ws.end_sidebar_navigation();

    h.agent_tab(agent, "blocked");
    let space = h.ws.spaces(window).unwrap().spaces[0].id;
    h.ws.select_space(space);
    assert_eq!(h.active_space(window), 0);
    h.wait_until("two agent panes", |ws| ws.agent_panes(window).len() == 2);
    let rows = h.rows(window);
    assert!(h.ws.perform(Action::NavigateSidebar, first).unwrap());
    h.tap(first, KeyCode::Tab);
    assert_eq!(h.selected(window), Some(SidebarItem::AgentPane(rows[0])));

    h.tap(first, KeyCode::ArrowUp);
    assert_eq!(h.selected(window), Some(SidebarItem::AgentPane(rows[1])));
    h.tap(first, KeyCode::ArrowDown);
    assert_eq!(h.selected(window), Some(SidebarItem::AgentPane(rows[0])));
    h.tap(first, KeyCode::ArrowDown);
    h.tap(first, KeyCode::ArrowDown);
    assert_eq!(h.selected(window), Some(SidebarItem::AgentPane(rows[0])));
    assert_eq!(h.active_space(window), 0, "the window waits for Enter");
}

/// The heading rows of the grouped agents list are no agent panes: Up and Down skip them,
/// also when they wrap. The row of the selection counts them, as the frontend shows them.
#[test]
fn up_and_down_skip_the_heading_rows() {
    let mut h = Harness::new(false);
    let (window, first, agent) = window_with_an_agent_pane(&mut h);
    let here = h.agent_tab(first, "blocked");
    h.wait_until("two agent panes", |ws| ws.agent_panes(window).len() == 2);
    assert_eq!(h.rows(window), [here, agent]);
    let selection = |h: &Harness| {
        let navigation = h.ws.sidebar_navigation(window).unwrap();
        (navigation.item, navigation.row)
    };
    assert!(h.ws.perform(Action::NavigateSidebar, here).unwrap());
    h.tap(here, KeyCode::Tab);
    assert_eq!(selection(&h), (SidebarItem::AgentPane(here), 1));
    h.tap(here, KeyCode::ArrowDown);
    assert_eq!(selection(&h), (SidebarItem::AgentPane(agent), 3));
    h.tap(here, KeyCode::ArrowDown);
    assert_eq!(selection(&h), (SidebarItem::AgentPane(here), 1));
    h.tap(here, KeyCode::ArrowUp);
    assert_eq!(selection(&h), (SidebarItem::AgentPane(agent), 3));

    // Next Agent skips them too.
    h.ws.end_sidebar_navigation();
    assert!(h.ws.perform(Action::NextAgent, here).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(agent));
}

/// Enter on an agent pane of another window, with the window that follows the selection:
/// the window of the mode shows its first pane again before the other window comes to the
/// front, so the focus history does not record the agent pane that the mode passed.
#[test]
fn enter_on_a_pane_of_another_window_gives_the_first_pane_its_focus_again() {
    let mut h = Harness::new(true);
    let (window, first, agent) = window_with_an_agent_pane(&mut h);
    let other = h.ws.open_window(None).unwrap();
    let shell = h.ws.focused_pane(other).unwrap();
    let there = h.agent_tab(shell, "blocked");
    h.ws.set_window_focused(other, false);
    h.ws.set_window_focused(window, true);
    h.wait_until("two agent panes", |ws| ws.agent_panes(window).len() == 2);
    assert_eq!(h.rows(window), [agent, there]);
    assert!(h.ws.perform(Action::NavigateSidebar, first).unwrap());

    h.key(first, KeyCode::Tab, "");
    assert_eq!(h.ws.focused_pane(window), Some(agent), "the window follows");
    assert_eq!(h.active_space(window), 1);
    h.key(agent, KeyCode::KeyJ, "j");
    assert_eq!(h.selected(window), Some(SidebarItem::AgentPane(there)));
    let events = h.ws.poll_events();
    assert!(
        !events.contains(&WorkspaceEvent::ActivateWindow(other)),
        "a row of another window does not bring it to the front: {events:?}"
    );
    assert_eq!(h.ws.focused_pane(window), Some(agent));

    h.key(agent, KeyCode::Enter, "");
    assert_eq!(h.selected(window), None);
    assert_eq!(h.ws.focused_pane(window), Some(first));
    assert_eq!(h.active_space(window), 0);
    assert!(
        h.ws.poll_events()
            .contains(&WorkspaceEvent::ActivateWindow(other))
    );
    // The frontend brings the other window to the front.
    h.ws.set_window_focused(window, false);
    h.ws.set_window_focused(other, true);
    assert_eq!(h.ws.focused_pane(other), Some(there));
    assert_eq!(h.ws.last_pane(there), Some(first), "not {agent:?}");
}

/// sh that sets the title `READY`, reads one byte with no echo and then sets the title
/// `GOT-KEY`: the title tells whether a key reached the program.
const READ_ONE_KEY: &str = "stty -icanon -echo; printf '\\033]2;READY\\033\\\\'; \
                            dd bs=1 count=1 >/dev/null 2>&1; printf '\\033]2;GOT-KEY\\033\\\\'; \
                            sleep 30";

fn with_action(event: &KeyEvent, action: KeyAction) -> KeyEvent {
    KeyEvent {
        action,
        ..event.clone()
    }
}

/// The user holds the key that ends the mode. Its repeats come when the mode is off, and on
/// Linux the first one is a press for the terminal view that has the focus now. None of
/// them may go to the program, which did not ask for the key.
#[test]
fn a_held_key_that_ends_the_mode_does_not_go_to_a_program() {
    let enter = KeyEvent::press(KeyCode::Enter, Mods::empty());
    let escape = KeyEvent::press(KeyCode::Escape, Mods::empty());
    let digit = KeyEvent::text(KeyCode::Digit2, Mods::empty(), "2");
    for (end, held) in [
        (&enter, KeyAction::Repeat),
        (&enter, KeyAction::Press),
        (&escape, KeyAction::Repeat),
        (&digit, KeyAction::Press),
    ] {
        let mut h = Harness::with(false, &[], READ_ONE_KEY);
        let window = h.ws.open_window(None).unwrap();
        let first = h.ws.focused_pane(window).unwrap();
        assert!(h.ws.perform(Action::NewSpace, first).unwrap());
        let second = h.ws.focused_pane(window).unwrap();
        assert!(h.ws.focus_pane(first));
        for pane in [first, second] {
            assert!(h.titled_within(pane, "READY", TIMEOUT));
        }
        assert!(h.ws.perform(Action::NavigateSidebar, first).unwrap());
        if end.code == KeyCode::Enter {
            h.key(first, KeyCode::ArrowDown, "");
        }

        assert!(h.ws.key(first, end).unwrap());
        assert_eq!(h.selected(window), None, "{:?} ends the mode", end.code);
        let now = h.ws.focused_pane(window).unwrap();
        let mut held = held;
        for _ in 0..3 {
            assert!(h.ws.key(now, &with_action(end, held)).unwrap());
            held = KeyAction::Repeat;
        }
        assert!(
            !h.titled_within(now, "GOT-KEY", Duration::from_secs(1)),
            "a held {:?} ({held:?}) went to the program",
            end.code
        );
        assert!(
            h.ws.key(now, &with_action(end, KeyAction::Release))
                .unwrap()
        );
        // After the release, the next press goes to the program again.
        let _ = h.ws.key(now, end).unwrap();
        assert!(h.titled_within(now, "GOT-KEY", TIMEOUT));
    }
}

/// When the selected agent pane leaves the agents list, the selection goes to the row at
/// the same position, or to the last row. The frontend gets `SidebarNavigation`, and with
/// `navigation_follows` the window shows the new selection.
#[test]
fn when_the_selected_row_leaves_the_list_the_row_at_its_place_is_selected() {
    let mut h = Harness::new(true);
    let window = h.ws.open_window(None).unwrap();
    let first = h.ws.focused_pane(window).unwrap();
    assert!(h.ws.perform(Action::NewSpace, first).unwrap());
    let mut after = h.ws.focused_pane(window).unwrap();
    // Each agent pane reports `working` and clears its state when its file is there.
    let dir = std::env::temp_dir().join(format!("pytty-navigation-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut files = Vec::new();
    for n in 0..3 {
        let file = dir.join(format!("leave-{n}"));
        let script = format!(
            "printf '\\033]7501;state=working\\033\\\\'; while [ ! -e '{}' ]; do sleep 0.05; \
             done; printf '\\033]7501;state=clear\\033\\\\'; read x",
            file.display()
        );
        let spawn = SpawnOptions {
            command: Some(vec!["/bin/sh".into(), "-c".into(), script]),
            ..SpawnOptions::default()
        };
        assert!(h.ws.perform_with(Action::NewTab, after, &spawn).unwrap());
        after = h.ws.focused_pane(window).unwrap();
        files.push((after, file));
    }
    let space = h.ws.spaces(window).unwrap().spaces[0].id;
    assert!(h.ws.select_space(space));
    h.wait_until("three agent panes", |ws| ws.agent_panes(window).len() == 3);
    let rows = h.rows(window);
    let leave = |h: &mut Harness, pane: PaneId| {
        let (_, file) = files.iter().find(|(p, _)| *p == pane).unwrap();
        std::fs::write(file, "").unwrap();
        // The window follows in the `poll_events` after the change of the list: wait for it.
        h.wait_until("the row leaves and the window follows", |ws| {
            let left = ws.agent_panes(window).iter().all(|row| row.pane != pane);
            let shown = ws.sidebar_navigation(window).is_some_and(|s| {
                matches!(s.item, SidebarItem::AgentPane(p) if ws.focused_pane(window) == Some(p))
            });
            left && shown
        })
    };
    assert!(h.ws.perform(Action::NavigateSidebar, first).unwrap());
    h.key(first, KeyCode::Tab, "");
    h.key(rows[0], KeyCode::KeyJ, "j");
    assert_eq!(h.selected(window), Some(SidebarItem::AgentPane(rows[1])));
    h.ws.poll_events();

    let events = leave(&mut h, rows[1]);
    assert_eq!(h.selected(window), Some(SidebarItem::AgentPane(rows[2])));
    // Row 0 is the heading row of the space.
    assert_eq!(h.ws.sidebar_navigation(window).unwrap().row, 2);
    assert!(events.contains(&WorkspaceEvent::SidebarNavigation(window)));
    assert_eq!(
        h.ws.focused_pane(window),
        Some(rows[2]),
        "the window follows"
    );

    leave(&mut h, rows[2]);
    assert_eq!(
        h.selected(window),
        Some(SidebarItem::AgentPane(rows[0])),
        "the last row"
    );
    assert_eq!(h.ws.focused_pane(window), Some(rows[0]));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A shortcut that ends the mode can give the keyboard to a text field (Find), so the
/// release of its key never comes to `key`. Only a key of the mode and the shortcut of
/// `navigate_sidebar` are held after the mode: the next press of the letter goes to the
/// program, and the next press of the shortcut runs it again.
#[test]
fn a_shortcut_that_ends_the_mode_does_not_hold_its_key() {
    let mut h = Harness::with(false, &[("ctrl+shift+y", "new_tab")], READ_ONE_KEY);
    let window = h.ws.open_window(None).unwrap();
    let pane = h.ws.focused_pane(window).unwrap();
    assert!(h.titled_within(pane, "READY", TIMEOUT));
    let find =
        h.ws.keybindings()
            .chord_for(Action::Find)
            .unwrap()
            .key_event();
    assert!(h.ws.perform(Action::NavigateSidebar, pane).unwrap());
    assert!(h.ws.key(pane, &find).unwrap());
    assert_eq!(h.selected(window), None, "the shortcut ends the mode");

    // No release: the find bar got it. The user types the letter in the terminal.
    let letter = KeyEvent::text(find.code, Mods::empty(), "f");
    assert!(!h.ws.key_is_bound(&letter));
    let _ = h.ws.key(pane, &letter).unwrap();
    assert!(
        h.titled_within(pane, "GOT-KEY", TIMEOUT),
        "the program got it"
    );

    // The same shortcut again, with no release between.
    let new_tab =
        h.ws.keybindings()
            .chord_for(Action::NewTab)
            .unwrap()
            .key_event();
    let tabs = |ws: &Workspace| ws.snapshot(window).unwrap().tabs.len();
    assert!(h.ws.perform(Action::NavigateSidebar, pane).unwrap());
    assert!(h.ws.key(pane, &new_tab).unwrap());
    assert_eq!(tabs(&h.ws), 2);
    let now = h.ws.focused_pane(window).unwrap();
    assert!(h.ws.key(now, &new_tab).unwrap());
    assert_eq!(tabs(&h.ws), 3, "the second press of the shortcut runs");
}

/// A stand-in for `tmux -CC` with the window `@1` (pane `%1`) and, after `new-window`, the
/// window `@2` (pane `%2`). Each pane reports the OSC 7501 state `working`. As tmux 3.8
/// does, it sends `%session-window-changed` after the answer to each `select-window`, also
/// to the client that sent the command.
const TMUX_WITH_ECHO: &str = r#"
stty raw -echo
printf '\033P1000p%%begin 1 1 0\n%%end 1 1 0\n'
n=1
reply() { printf '%%begin 1 %d 1\n' "$n"; if [ -n "$1" ]; then printf '%s\n' "$1"; fi; printf '%%end 1 %d 1\n' "$n"; }
while IFS= read -r line; do
  n=$((n+1))
  case "$line" in
    "display-message -p '#{version}'") reply 3.4 ;;
    list-windows*) reply '@1 1 b25d,40x10,0,0,1 b25d,40x10,0,0,1 0 first' ;;
    "display-message -p -t @"*) w=${line#*-t @}; w=${w%% *}; reply "@$w 0 b25d,40x10,0,0,$w b25d,40x10,0,0,$w 0 win$w" ;;
    "display-message -p -t %"*) reply '%0 6 1 0 0 9 0 0 1 0 0 0 0 0' ;;
    capture-pane*) p=${line#*-t %}; p=${p%% *}; printf '%%begin 1 %d 1\nhello pane %s\n%%end 1 %d 1\n' "$n" "$p" "$n"; printf '%%output %%%s \\033]7501;state=working\\033\\134\n' "$p" ;;
    new-window) reply ''; printf '%%window-add @2\n' ;;
    "select-window -t %"*) w=${line#*-t %}; reply ''; printf '%%session-window-changed $1 @%s\n' "$w" ;;
    detach-client) reply ''; printf '%%exit\n\033\\'; stty sane; echo detached; read x ;;
    *) reply '' ;;
  esac
done
"#;

/// With `navigation_follows` the mode tells tmux each pane that it shows, and tmux reports
/// each change back. Two moves before the frontend reads the output of tmux (a held key,
/// a tmux on another machine): the report of the first move comes after the second move.
/// It is the echo of a move of the mode, so it does not move the focus or end the mode.
#[test]
fn the_tmux_report_of_a_move_of_the_mode_does_not_end_the_mode() {
    let mut h = Harness::with(true, &[], TMUX_WITH_ECHO);
    let gateway = h.ws.open_window(None).unwrap();
    let tmux_window = |ws: &Workspace| ws.windows().into_iter().find(|&w| w != gateway);
    h.wait_until("the tmux window", |ws| tmux_window(ws).is_some());
    let window = tmux_window(&h.ws).unwrap();
    let first = h.ws.focused_pane(window).unwrap();
    assert!(h.ws.perform(Action::NewTab, first).unwrap());
    h.wait_until("two tmux agent panes", |ws| {
        ws.agent_panes(window).len() == 2
    });
    let rows = h.rows(window);
    assert_eq!(rows[0], first);
    let second = rows[1];
    h.ws.set_window_focused(gateway, false);
    h.ws.set_window_focused(window, true);
    assert!(h.ws.focus_pane(first) || h.ws.focused_pane(window) == Some(first));
    h.titled_within(first, "never", Duration::from_millis(500));
    assert_eq!(h.ws.focused_pane(window), Some(first));

    assert!(h.ws.perform(Action::NavigateSidebar, first).unwrap());
    h.key(first, KeyCode::Tab, "");
    h.key(first, KeyCode::KeyJ, "j");
    assert_eq!(
        h.ws.focused_pane(window),
        Some(second),
        "the window follows"
    );
    h.key(second, KeyCode::KeyK, "k");
    assert_eq!(h.ws.focused_pane(window), Some(first));

    // The frontend reads the reports of tmux: for `second`, then for `first`.
    h.titled_within(first, "never", Duration::from_secs(1));
    assert_eq!(
        h.selected(window),
        Some(SidebarItem::AgentPane(first)),
        "the mode is on"
    );
    assert_eq!(h.ws.focused_pane(window), Some(first));
}

/// The default `prefix+w` (ADR 0033) starts the mode, and in the mode it ends it.
#[test]
fn the_default_prefix_w_starts_and_ends_the_mode() {
    let mut h = Harness::new(false);
    let window = h.ws.open_window(None).unwrap();
    let pane = h.ws.focused_pane(window).unwrap();
    let prefix = KeyEvent::text(KeyCode::KeyF, Mods::CTRL, "f");
    assert!(h.ws.key(pane, &prefix).unwrap());
    h.key(pane, KeyCode::KeyW, "w");
    assert!(h.selected(window).is_some(), "the mode is on");
    assert!(h.ws.key(pane, &prefix).unwrap());
    h.key(pane, KeyCode::KeyW, "w");
    assert_eq!(h.selected(window), None, "the mode is off");
}

/// While the window follows the selection, the user only passes the panes: a result in a
/// pane that the mode shows stays. The pane where the mode ends is seen.
#[test]
fn only_the_pane_where_the_mode_ends_is_seen() {
    let mut h = Harness::new(true);
    let window = h.ws.open_window(None).unwrap();
    let first = h.ws.focused_pane(window).unwrap();
    // The result comes while the agent pane is not in view.
    h.ws.set_window_focused(window, false);
    assert!(h.ws.perform(Action::NewSpace, first).unwrap());
    let second = h.ws.focused_pane(window).unwrap();
    let agent = h.agent_tab(second, "done");
    let space = h.ws.spaces(window).unwrap().spaces[0].id;
    assert!(h.ws.select_space(space));
    h.ws.set_window_focused(window, true);
    h.wait_until("the result", |ws| {
        ws.pane_state(agent) == Some(AgentPaneState::Done)
    });

    // Esc: the mode ends in the pane where it started.
    assert!(h.ws.perform(Action::NavigateSidebar, first).unwrap());
    h.tap(first, KeyCode::Tab);
    assert_eq!(h.ws.focused_pane(window), Some(agent), "the window follows");
    h.ws.poll_events();
    assert_eq!(h.ws.pane_state(agent), Some(AgentPaneState::Done));
    h.tap(agent, KeyCode::Escape);
    assert_eq!(h.ws.focused_pane(window), Some(first));
    h.ws.poll_events();
    assert_eq!(h.ws.pane_state(agent), Some(AgentPaneState::Done));

    // Enter: the mode ends in the agent pane.
    assert!(h.ws.perform(Action::NavigateSidebar, first).unwrap());
    h.tap(first, KeyCode::Tab);
    h.key(agent, KeyCode::Enter, "");
    assert_eq!(h.ws.focused_pane(window), Some(agent));
    // The result ended. sh is no agent program, so the pane does not show Idle.
    assert_eq!(h.ws.pane_state(agent), Some(AgentPaneState::Unknown));
}

/// The window loses the keyboard focus while the mode shows a pane: the mode ends there,
/// but the user did not see that pane, so its result stays.
#[test]
fn a_mode_that_ends_with_the_focus_of_the_window_sees_no_pane() {
    let mut h = Harness::new(true);
    let window = h.ws.open_window(None).unwrap();
    let first = h.ws.focused_pane(window).unwrap();
    h.ws.set_window_focused(window, false);
    assert!(h.ws.perform(Action::NewSpace, first).unwrap());
    let second = h.ws.focused_pane(window).unwrap();
    let agent = h.agent_tab(second, "done");
    let space = h.ws.spaces(window).unwrap().spaces[0].id;
    assert!(h.ws.select_space(space));
    h.ws.set_window_focused(window, true);
    h.wait_until("the result", |ws| {
        ws.pane_state(agent) == Some(AgentPaneState::Done)
    });

    assert!(h.ws.perform(Action::NavigateSidebar, first).unwrap());
    h.tap(first, KeyCode::Tab);
    assert_eq!(h.ws.focused_pane(window), Some(agent), "the window follows");
    h.ws.set_window_focused(window, false);
    assert_eq!(h.selected(window), None, "the mode ended");
    assert_eq!(h.ws.focused_pane(window), Some(agent));
    h.ws.poll_events();
    assert_eq!(h.ws.pane_state(agent), Some(AgentPaneState::Done));
}
