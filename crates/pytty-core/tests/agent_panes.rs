//! The agents list with real programs: which panes are agent panes (a program name of
//! `[sidebar] agent_programs`, an OSC 7501 or OSC 21337 report), their state, the order and
//! scope of the list, and where `next_agent` and `previous_agent` go. sh only: cmd.exe
//! cannot print these sequences, and `sleep` is the program of the name tests.
#![cfg(unix)]

use std::path::Path;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use pytty_core::frame_types::OverlayKind;
use pytty_core::{
    Action, AgentPaneState, AgentsListRow, AgentsScope, AgentsSort, Config, Direction, Event,
    Frame, KeyBindings, KeyCode, KeyEvent, Mods, Notify, PaneId, Platform, ProgramState,
    SpawnOptions, Unavailable, WindowId, Workspace, WorkspaceEvent,
};

const TIMEOUT: Duration = Duration::from_secs(10);

struct Harness {
    ws: Workspace,
    woken: mpsc::Receiver<()>,
}

impl Harness {
    /// Panes run sh with a program that waits for a line, so they stay open. `sleep` is an
    /// agent program in addition to the default ones.
    fn new(change: impl FnOnce(&mut Config)) -> Self {
        let mut config = Config::default();
        config.terminal.command = vec!["/bin/sh".into(), "-c".into(), "read x".into()];
        config.sidebar.agent_programs.push("sleep".into());
        config.sidebar.agents_scope = AgentsScope::All;
        change(&mut config);
        let (wake, woken) = mpsc::channel();
        let (ws, problems) = Workspace::new(
            config,
            Arc::new(move |_: Notify| {
                let _ = wake.send(());
            }),
        );
        assert!(problems.is_empty(), "{problems:?}");
        Self { ws, woken }
    }

    /// A harness whose workspace reads the config file `dir/config.toml` with `text`.
    fn with_config_file(dir: &Path, text: &str) -> Self {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, text).unwrap();
        let (wake, woken) = mpsc::channel();
        let notify = Arc::new(move |_: Notify| {
            let _ = wake.send(());
        });
        let (ws, problems) = Workspace::load(Some(path), notify);
        assert!(problems.is_empty(), "{problems:?}");
        Self { ws, woken }
    }

    /// Poll as a frontend does until `done` is true.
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

    /// A new tab after `after` whose program is `command`.
    fn tab_with(&mut self, after: PaneId, command: &[&str]) -> PaneId {
        let window = self.ws.window_of(after).unwrap();
        let spawn = SpawnOptions {
            command: Some(command.iter().map(|&arg| arg.to_owned()).collect()),
            ..SpawnOptions::default()
        };
        let before = self.tab_panes(window);
        assert!(self.ws.perform_with(Action::NewTab, after, &spawn).unwrap());
        // The new tab, also in a space that does not show.
        let made = self
            .tab_panes(window)
            .into_iter()
            .find(|p| !before.contains(p));
        made.expect("a new tab")
    }

    /// The focused pane of each tab of all spaces of `window`.
    fn tab_panes(&self, window: WindowId) -> Vec<PaneId> {
        let spaces = self.ws.spaces(window).unwrap().spaces;
        let tabs = spaces.into_iter().flat_map(|space| space.tabs);
        tabs.map(|tab| tab.focused).collect()
    }

    /// A new tab after `after` whose sh prints the OSC `sequence`, then waits.
    fn tab_printing(&mut self, after: PaneId, sequence: &str) -> PaneId {
        let script = format!("printf '\\033]{sequence}\\033\\\\'; read x");
        self.tab_with(after, &["/bin/sh", "-c", &script])
    }

    /// As [`Harness::tab_printing`], and a line typed in the pane prints a prompt mark
    /// (OSC 133 A), as a shell does when its program ends. The pane stays open.
    fn tab_printing_then_prompt(&mut self, after: PaneId, sequence: &str) -> PaneId {
        let script = format!(
            "printf '\\033]{sequence}\\033\\\\'; read x; printf '\\033]133;A\\033\\\\'; read x"
        );
        self.tab_with(after, &["/bin/sh", "-c", &script])
    }

    /// Type a line in `pane`, and poll until the workspace handled its report of `state`. The
    /// state of the pane alone is not enough: it can be there before the event.
    fn next_report(&mut self, pane: PaneId, state: ProgramState) {
        self.ws.session(pane).unwrap().write(b"\n");
        self.wait_for_report(pane, state);
    }

    /// As [`Harness::next_report`], for a report that comes by itself.
    fn wait_for_report(&mut self, pane: PaneId, state: ProgramState) {
        let deadline = Instant::now() + TIMEOUT;
        let reports = |event: &WorkspaceEvent| {
            matches!(event, WorkspaceEvent::Pane { pane: of, event: Event::StatusChanged(status) }
                if *of == pane && status.records.iter().any(|r| r.state == state))
        };
        while !self.ws.poll_events().iter().any(reports) {
            assert!(Instant::now() < deadline, "timed out waiting for {state:?}");
            let _ = self.woken.recv_timeout(Duration::from_millis(20));
        }
    }

    /// The panes of the agents list of `window`, in its order.
    fn rows(&self, window: WindowId) -> Vec<PaneId> {
        self.ws
            .agent_panes(window)
            .iter()
            .map(|row| row.pane)
            .collect()
    }
}

#[test]
fn a_pane_of_an_agent_program_is_an_agent_pane() {
    let mut h = Harness::new(|_| {});
    let window = h.ws.open_window(None).unwrap();
    let shell = h.ws.focused_pane(window).unwrap();
    h.ws.poll_events();
    let revision = h.ws.agent_panes_revision();
    let agent = h.tab_with(shell, &["sleep", "30"]);
    h.wait_until("the name of the program", |ws| {
        ws.agent_pane(agent).is_some()
    });

    let rows = h.ws.agent_panes(window);
    assert_eq!(rows.len(), 1, "{rows:?}");
    let row = &rows[0];
    assert_eq!((row.pane, row.window), (agent, window));
    assert_eq!(row.agent.name, "sleep");
    assert_eq!(row.agent.state, AgentPaneState::Unknown);
    assert_eq!(row.agent.label, None);
    let tab = h.ws.snapshot(window).unwrap().tabs[1].clone();
    assert_eq!(row.tab, Some(tab.id));
    assert_eq!(row.place, format!("2 {}", tab.title));
    let (dir, cmd) = tab.title.split_once(": ").expect("dir: command");
    assert_eq!(row.heading, format!("2 {dir}"));
    assert_eq!(cmd, "sleep");
    assert_eq!(
        row.title, None,
        "program title matching agent.name is suppressed"
    );
    assert_eq!(h.ws.agent_pane(shell), None, "sh is no agent program");
    assert_ne!(h.ws.agent_panes_revision(), revision);
}

/// A program that becomes an agent program with no event (no shell integration, no
/// output): the worker thread finds it at its next read.
#[test]
fn the_worker_finds_a_program_that_starts_later() {
    let mut h = Harness::new(|_| {});
    let window = h.ws.open_window(None).unwrap();
    let shell = h.ws.focused_pane(window).unwrap();
    let later = h.tab_with(shell, &["/bin/sh", "-c", "sleep 0.3; exec sleep 30"]);
    h.wait_until("the program after exec", |ws| {
        ws.agent_pane(later)
            .is_some_and(|agent| agent.name == "sleep")
    });
}

/// OSC 7501 and OSC 21337 make agent panes while the report exists; OSC 9;4 progress alone
/// does not. The activity list does not take the pane with only an OSC 21337 status.
#[test]
fn reports_make_agent_panes_and_progress_alone_does_not() {
    let mut h = Harness::new(|_| {});
    let window = h.ws.open_window(None).unwrap();
    let quiet = h.ws.focused_pane(window).unwrap();
    let blocked =
        h.tab_printing_then_prompt(quiet, "7501;state=blocked:kind=permission:app=deploy");
    let label = h.tab_printing(blocked, "21337;status=Waiting;indicator=#ffa500");
    let progress = h.tab_printing(label, "9;4;1;40");
    let idle = h.tab_printing_then_prompt(progress, "7501;state=idle:app=helper");
    h.wait_until("four reports", |ws| {
        ws.agent_panes(window).len() == 3
            && ws.activity().iter().any(|entry| entry.pane == progress)
    });

    assert_eq!(h.rows(window), [blocked, label, idle]);
    let agent = |pane| h.ws.agent_pane(pane).unwrap();
    assert_eq!(agent(blocked).name, "deploy");
    assert_eq!(agent(blocked).state, AgentPaneState::Blocked);
    assert_eq!(agent(label).label.as_deref(), Some("Waiting"));
    assert_eq!(agent(label).state, AgentPaneState::Unknown);
    assert_eq!(agent(idle).state, AgentPaneState::Idle);
    assert_eq!(h.ws.agent_pane(progress), None);
    let activity: Vec<PaneId> = h.ws.activity().iter().map(|e| e.pane).collect();
    assert!(!activity.contains(&label), "{activity:?}");

    // A `working`, `blocked` or `idle` report ends at the next prompt; the pane stays.
    for pane in [blocked, idle] {
        h.ws.session(pane).unwrap().write(b"\n");
        h.wait_until("the end of the report", |ws| ws.agent_pane(pane).is_none());
        assert!(h.ws.session(pane).is_some(), "the pane is open");
    }
}

#[test]
fn the_priority_order_puts_the_pane_that_needs_you_first() {
    for (sort, expected) in [
        (AgentsSort::Spaces, [0, 1, 2]),
        (AgentsSort::Priority, [2, 1, 0]),
    ] {
        let mut h = Harness::new(|config| config.sidebar.agents_sort = sort);
        let window = h.ws.open_window(None).unwrap();
        // No pane is in view: a new tab ends the result of the pane that the user leaves.
        h.ws.set_window_focused(window, false);
        let quiet = h.ws.focused_pane(window).unwrap();
        let working = h.tab_printing(quiet, "7501;state=working");
        let done = h.tab_printing(working, "7501;state=done");
        let blocked = h.tab_printing(done, "7501;state=blocked:kind=question");
        h.wait_until("three reports", |ws| ws.agent_panes(window).len() == 3);
        let panes = [working, done, blocked];
        assert_eq!(h.rows(window), expected.map(|i| panes[i]), "{sort:?}");
    }
}

/// In a state that needs attention, the pane that came to it last is first, also when its
/// tab is not the last one. A report of the same state again does not move a pane.
#[test]
fn the_priority_order_puts_the_newest_result_first() {
    let mut h = Harness::new(|config| config.sidebar.agents_sort = AgentsSort::Priority);
    let window = h.ws.open_window(None).unwrap();
    h.ws.set_window_focused(window, false);
    let quiet = h.ws.focused_pane(window).unwrap();
    // Each line typed in the pane sends the next report.
    let osc = |state: &str| format!("printf '\\033]7501;state={state}\\033\\\\'; read x; ");
    let script = [osc("working"), osc("done"), osc("done"), osc("working")].concat() + &osc("done");
    let mut panes = Vec::new();
    let mut after = quiet;
    for _ in 0..3 {
        after = h.tab_with(after, &["/bin/sh", "-c", &script]);
        panes.push(after);
    }
    let [a, b, c] = panes[..] else { unreachable!() };
    h.wait_until("three reports", |ws| ws.agent_panes(window).len() == 3);

    for pane in [b, c, a] {
        h.next_report(pane, ProgramState::Done);
    }
    assert_eq!(h.rows(window), [a, c, b]);

    h.next_report(b, ProgramState::Done);
    assert_eq!(h.rows(window), [a, c, b], "the same state again");

    h.next_report(b, ProgramState::Working);
    h.next_report(b, ProgramState::Done);
    assert_eq!(h.rows(window), [b, a, c], "a new result");
}

/// The order that the user chose in a window (`toggle_agents_sort`) wins over the setting
/// there: the list and Next Agent follow it. Another window keeps the setting.
#[test]
fn the_sort_of_a_window_orders_its_list_and_next_agent() {
    let mut h = Harness::new(|_| {});
    h.ws.set_shows_spaces(true);
    let window = h.ws.open_window(None).unwrap();
    let quiet = h.ws.focused_pane(window).unwrap();
    let working = h.tab_printing(quiet, "7501;state=working");
    let blocked = h.tab_printing(working, "7501;state=blocked:kind=question");
    let other = h.ws.open_window(None).unwrap();
    h.wait_until("two reports", |ws| ws.agent_panes(window).len() == 2);
    assert_eq!(h.rows(window), [working, blocked]);

    assert!(h.ws.perform(Action::ToggleAgentsSort, quiet).unwrap());
    assert_eq!(h.rows(window), [blocked, working]);
    assert_eq!(h.rows(other), [working, blocked]);
    assert!(h.ws.focus_pane(quiet));
    assert!(h.ws.perform(Action::NextAgent, quiet).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(blocked));
}

/// First Agent goes to the top of the priority order, also when the list shows the `spaces`
/// order and the pane is in another window. When only one pane needs attention and it already
/// has focus, First Agent stays on it instead of jumping to a `Working` pane.
#[test]
fn first_agent_goes_to_the_top_of_the_priority_order() {
    for sort in [AgentsSort::Spaces, AgentsSort::Priority] {
        let mut h = Harness::new(|config| config.sidebar.agents_sort = sort);
        let first = h.ws.open_window(None).unwrap();
        let quiet = h.ws.focused_pane(first).unwrap();
        let info = h.ws.action_info(Action::FirstAgent, quiet);
        assert_eq!(info.unavailable, Some(Unavailable::NoAgentPane));
        let working = h.tab_printing(quiet, "7501;state=working");
        let second = h.ws.open_window(None).unwrap();
        let blocked = h.tab_printing(h.ws.focused_pane(second).unwrap(), "7501;state=blocked");
        h.wait_until("two reports", |ws| ws.agent_panes(first).len() == 2);
        h.ws.poll_events();

        for from in [quiet, working] {
            assert!(h.ws.focus_pane(from));
            assert!(h.ws.perform(Action::FirstAgent, from).unwrap(), "{sort:?}");
            assert_eq!(h.ws.focused_pane(second), Some(blocked));
            let events = h.ws.poll_events();
            assert!(events.contains(&WorkspaceEvent::ActivateWindow(second)));
        }
        let info = h.ws.action_info(Action::FirstAgent, blocked);
        assert_eq!(info.unavailable, Some(Unavailable::NoAgentPane));
        assert!(!h.ws.perform(Action::FirstAgent, blocked).unwrap());
    }
}

/// The pane where First Agent went stays the first row after the user saw its result: until
/// its program works again, or until the focus leaves it. First Agent goes on from there.
#[test]
fn first_agent_keeps_its_row_at_the_top_until_new_work_or_another_pane() {
    // `sh` is an agent program here, so a pane with a seen result stays in the list.
    let mut h = Harness::new(|config| {
        config.sidebar.agents_sort = AgentsSort::Priority;
        config.sidebar.agent_programs.push("sh".into());
    });
    let window = h.ws.open_window(None).unwrap();
    let quiet = h.ws.focused_pane(window).unwrap();
    h.ws.set_window_focused(window, false);
    let working = h.tab_printing(quiet, "7501;state=working");
    // A line typed in the pane sends the next report.
    let osc = |state: &str| format!("printf '\\033]7501;state={state}\\033\\\\'; read x; ");
    let script = [osc("working"), osc("done"), osc("working")].concat();
    let mut panes = Vec::new();
    for _ in 0..3 {
        panes.push(h.tab_with(working, &["/bin/sh", "-c", &script]));
    }
    let [a, b, c] = panes[..] else { unreachable!() };
    h.wait_until("the programs and their reports", |ws| {
        [working, a, b, c].iter().all(|&pane| {
            ws.agent_pane(pane)
                .is_some_and(|agent| agent.name == "sh" && agent.state == AgentPaneState::Working)
        })
    });
    for pane in [c, b, a] {
        h.next_report(pane, ProgramState::Done);
    }
    assert!(h.ws.focus_pane(quiet));
    h.ws.set_window_focused(window, true);
    h.ws.poll_events();
    assert_eq!(h.rows(window)[..4], [a, b, c, working]);

    assert!(h.ws.perform(Action::FirstAgent, quiet).unwrap());
    h.wait_until("the seen result", |ws| {
        ws.pane_state(a) == Some(AgentPaneState::Idle)
    });
    assert_eq!(h.rows(window)[..4], [a, b, c, working], "seen");

    // Another application in front changes nothing.
    h.ws.set_window_focused(window, false);
    h.ws.poll_events();
    h.ws.set_window_focused(window, true);
    h.ws.poll_events();
    assert_eq!(h.rows(window)[0], a, "the window has the focus again");

    // First Agent goes on to the next result, and the first pane takes its own place.
    assert!(h.ws.perform(Action::FirstAgent, a).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(b));
    h.ws.poll_events();
    assert_eq!(h.rows(window)[..3], [b, c, working], "the next result");

    // The focus leaves the pane where First Agent went.
    assert!(h.ws.focus_pane(quiet));
    h.ws.poll_events();
    assert_eq!(h.rows(window)[..2], [c, working], "another pane");

    // New work: the pane goes to its place among the panes that work, as the newest one.
    assert!(h.ws.perform(Action::FirstAgent, quiet).unwrap());
    h.ws.poll_events();
    assert_eq!(h.rows(window)[..2], [c, working], "the last result");
    h.next_report(c, ProgramState::Working);
    assert_eq!(h.rows(window)[..2], [c, working], "new work");
}

/// Panes that work, and panes whose result was seen, are in the order of time, and the order
/// comes back with the session.
#[test]
fn the_priority_order_of_seen_results_is_by_time_and_comes_back() {
    let change = |config: &mut Config| {
        config.sidebar.agents_sort = AgentsSort::Priority;
        config.sidebar.agent_programs.push("sh".into());
        config.restore.commands = false;
    };
    let mut h = Harness::new(change);
    let window = h.ws.open_window(None).unwrap();
    h.ws.set_window_focused(window, false);
    let first = h.ws.focused_pane(window).unwrap();
    let osc = |state: &str| format!("printf '\\033]7501;state={state}\\033\\\\'; read x; ");
    let script = ["read x; ".into(), osc("working"), osc("done"), osc("idle")].concat();
    let command = ["/bin/sh", "-c", &script];
    let panes = [0; 3].map(|_| h.tab_with(first, &command));
    let [a, b, c] = panes;
    h.wait_until("the programs", |ws| {
        let named = |pane| ws.agent_pane(pane).is_some_and(|agent| agent.name == "sh");
        [a, b, c].into_iter().all(named)
    });
    for pane in [b, c, a] {
        h.next_report(pane, ProgramState::Working);
    }
    assert_eq!(h.rows(window)[..3], [a, c, b], "the newest work first");
    for pane in [c, a, b] {
        h.next_report(pane, ProgramState::Done);
    }
    // To see a result does not change its place: `a` is the last one that the user sees.
    for pane in [b, c, a] {
        h.next_report(pane, ProgramState::Idle);
    }
    assert_eq!(h.rows(window)[..3], [b, a, c], "the newest result first");

    let dir = std::env::temp_dir().join(format!("pytty-agents-time-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    h.ws.save_session(&dir, false).unwrap();
    let place = |h: &Harness, window, pane| {
        let tabs = h.tab_panes(window);
        tabs.iter().position(|&tab| tab == pane).unwrap()
    };
    let before = [b, a, c].map(|pane| place(&h, window, pane));
    let mut next = Harness::new(change);
    let window = next.ws.restore_session(&dir).unwrap()[0];
    next.wait_until("the programs", |ws| ws.agent_panes(window).len() == 4);
    let rows = next.rows(window);
    let after = [0, 1, 2].map(|row| place(&next, window, rows[row]));
    assert_eq!(after, before, "after a restart");
    let _ = std::fs::remove_dir_all(&dir);
}

/// An agent that finishes in the focused pane, and never reported that it worked, has the time
/// of its end: it is the first idle one after the user leaves it, also after a restart.
#[test]
fn focused_pane_done_without_working_orders_first_among_idle_after_leaving() {
    let change = |config: &mut Config| {
        config.sidebar.agents_sort = AgentsSort::Priority;
        config.sidebar.agent_programs.push("sh".into());
        config.restore.commands = false;
    };
    let mut h = Harness::new(change);
    let window = h.ws.open_window(None).unwrap();
    h.ws.set_window_focused(window, true);
    let quiet = h.ws.focused_pane(window).unwrap();
    let osc = |state: &str| format!("printf '\\033]7501;state={state}\\033\\\\'; read x; ");
    let worked = ["read x; ".into(), osc("working"), osc("done")].concat();
    let a = h.tab_with(quiet, &["/bin/sh", "-c", &worked]);
    let b = h.tab_with(a, &["/bin/sh", "-c", &format!("read x; {}", osc("done"))]);
    h.wait_until("the programs", |ws| {
        let named = |pane| ws.agent_pane(pane).is_some_and(|agent| agent.name == "sh");
        [a, b].into_iter().all(named)
    });
    let idle = |pane| move |ws: &Workspace| ws.pane_state(pane) == Some(AgentPaneState::Idle);
    assert!(h.ws.focus_pane(a));
    h.next_report(a, ProgramState::Working);
    h.next_report(a, ProgramState::Done);
    assert!(h.ws.focus_pane(b));
    h.wait_until("the seen result of a", idle(a));
    h.next_report(b, ProgramState::Done);

    assert!(h.ws.focus_pane(quiet));
    h.wait_until("the seen result of b", idle(b));
    h.ws.poll_events();
    assert_eq!(h.rows(window)[..2], [b, a], "the newest result first");

    let dir = std::env::temp_dir().join(format!("pytty-agents-focus-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    h.ws.save_session(&dir, false).unwrap();
    let place = |h: &Harness, window, pane| {
        let tabs = h.tab_panes(window);
        tabs.iter().position(|&tab| tab == pane).unwrap()
    };
    let before = [b, a].map(|pane| place(&h, window, pane));
    let mut next = Harness::new(change);
    let window = next.ws.restore_session(&dir).unwrap()[0];
    next.wait_until("the programs", |ws| ws.agent_panes(window).len() == 3);
    let rows = next.rows(window);
    let after = [0, 1].map(|row| place(&next, window, rows[row]));
    assert_eq!(after, before, "after a restart");
    let _ = std::fs::remove_dir_all(&dir);
}

impl Harness {
    /// The text of the `session.toml` that the workspace saves now.
    fn saved_session(&self, name: &str) -> String {
        let dir = std::env::temp_dir().join(format!("pytty-agents-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        self.ws.save_session(&dir, false).unwrap();
        let text = std::fs::read_to_string(dir.join("session.toml")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        text
    }
}

/// When an agent ends, its pane is a plain shell: `session.toml` keeps no time of its work.
/// Linux only: the agent is a child in the process group of sh, as in
/// [`a_wrapped_agent_stays_idle_after_done_is_viewed`].
#[cfg(target_os = "linux")]
#[test]
fn exited_agent_does_not_keep_work_time_for_next_agent_or_save() {
    let mut h = Harness::new(|_| {});
    let window = h.ws.open_window(None).unwrap();
    let quiet = h.ws.focused_pane(window).unwrap();
    h.ws.set_window_focused(window, true);
    let script = "sleep 30 & read x; printf '\\033]7501;state=done\\033\\\\'; read x; \
                  kill $!; wait $!; printf '\\033]133;A\\033\\\\'; read x";
    let pane = h.tab_with(quiet, &["/bin/sh", "-c", script]);
    assert!(h.ws.focus_pane(quiet));
    h.wait_until("the agent", |ws| ws.agent_pane(pane).is_some());
    h.next_report(pane, ProgramState::Done);
    assert!(h.ws.focus_pane(pane));
    h.wait_for_state(pane, AgentPaneState::Idle);
    assert!(h.saved_session("runs").contains("agent_since"));

    h.ws.session(pane).unwrap().write(b"\n");
    h.wait_until("the end of the agent", |ws| ws.agent_pane(pane).is_none());
    let saved = h.saved_session("ended");
    assert!(!saved.contains("agent_since"), "{saved}");
    assert!(!saved.contains("agent_state"), "{saved}");
}

/// A prompt ends the work of an agent also when no other event comes, and the worker still
/// has the name of the agent.
#[test]
fn a_prompt_alone_ends_the_work_of_an_agent() {
    let mut h = Harness::new(|config| config.sidebar.agent_programs.push("sh".into()));
    let window = h.ws.open_window(None).unwrap();
    let quiet = h.ws.focused_pane(window).unwrap();
    h.ws.set_window_focused(window, true);
    let script = "read x; printf '\\033]7501;state=done\\033\\\\'; read x; \
                  printf '\\033]133;A\\033\\\\'; read x";
    let pane = h.tab_with(quiet, &["/bin/sh", "-c", script]);
    h.wait_until("the program", |ws| ws.agent_pane(pane).is_some());
    h.next_report(pane, ProgramState::Done);
    h.ws.scroll(pane, 1.0).unwrap();
    assert_eq!(h.ws.pane_state(pane), Some(AgentPaneState::Idle));
    // The status without the `done` record comes at the next poll.
    h.ws.poll_events();
    assert!(h.saved_session("seen").contains("agent_since"));

    h.ws.session(pane).unwrap().write(b"\n");
    let events = h.wait_until("the prompt", |ws| ws.pane_reports_prompts(pane));
    let status = |event: &WorkspaceEvent| matches!(event, WorkspaceEvent::Pane { pane: of, event: Event::StatusChanged(_) } if *of == pane);
    assert!(!events.iter().any(status), "only a prompt: {events:?}");
    let saved = h.saved_session("prompt");
    assert!(!saved.contains("agent_since"), "{saved}");
}

/// An agent that finishes in the pane that the user is in goes to the first row, also when
/// another application was in front then. It stays there until new work or another pane.
#[test]
fn a_result_in_the_focused_pane_goes_to_the_top_until_the_user_leaves() {
    let mut h = Harness::new(|config| {
        config.sidebar.agents_sort = AgentsSort::Priority;
        config.sidebar.agent_programs.push("sh".into());
    });
    let window = h.ws.open_window(None).unwrap();
    let quiet = h.ws.focused_pane(window).unwrap();
    h.ws.set_window_focused(window, true);
    let working = h.tab_printing(quiet, "7501;state=working");
    h.wait_for_report(working, ProgramState::Working);
    let osc = |state: &str| format!("printf '\\033]7501;state={state}\\033\\\\'; read x; ");
    let script = [osc("working"), osc("done"), osc("working"), osc("done")].concat();
    let pane = h.tab_with(working, &["/bin/sh", "-c", &script]);
    h.wait_for_report(pane, ProgramState::Working);
    h.wait_until("the programs and their reports", |ws| {
        [working, pane].iter().all(|&pane| {
            ws.agent_pane(pane)
                .is_some_and(|agent| agent.name == "sh" && agent.state == AgentPaneState::Working)
        })
    });
    assert_eq!(h.ws.focused_pane(window), Some(pane));
    assert_eq!(h.rows(window)[..2], [pane, working]);

    // It finishes in view: the row is the first one, also after the user saw the result.
    h.next_report(pane, ProgramState::Done);
    assert_eq!(h.rows(window)[..2], [pane, working], "finished in view");
    h.ws.scroll(pane, 1.0).unwrap();
    h.wait_until("the seen result", |ws| {
        ws.pane_state(pane) == Some(AgentPaneState::Idle)
    });
    assert_eq!(h.rows(window)[..2], [pane, working], "seen in view");

    // New work: its own place again, as the newest one that works.
    h.next_report(pane, ProgramState::Working);
    assert_eq!(h.rows(window)[..2], [pane, working], "new work");

    // It finishes behind another application, and the user comes back to it.
    h.ws.set_window_focused(window, false);
    h.next_report(pane, ProgramState::Done);
    h.ws.set_window_focused(window, true);
    h.wait_until("the seen result", |ws| {
        ws.pane_state(pane) == Some(AgentPaneState::Idle)
    });
    assert_eq!(h.rows(window)[..2], [pane, working], "back in the window");

    assert!(h.ws.focus_pane(working));
    h.ws.poll_events();
    assert_eq!(h.rows(window)[..2], [working, pane], "another pane");
}

/// A place names the window only when two or more windows that are not the hotkey window
/// are open, and never with `agents_scope = "window"`: then all rows are of one window.
#[test]
fn a_place_names_the_window_only_when_it_tells_the_windows_apart() {
    let dir = std::env::temp_dir().join(format!("pytty-agents-heading-{}", std::process::id()));
    let config = "[terminal]\ncommand = [\"/bin/sh\", \"-c\", \"read x\"]\n";
    let mut h = Harness::with_config_file(&dir, config);
    let first = h.ws.open_window(None).unwrap();
    h.tab_printing(h.ws.focused_pane(first).unwrap(), "7501;state=working");
    let hotkey = h.ws.open_hotkey_window().unwrap();
    h.tab_printing(h.ws.focused_pane(hotkey).unwrap(), "7501;state=blocked");
    h.wait_until("two reports", |ws| ws.agent_panes(first).len() == 2);
    let windows = |h: &Harness, window| -> Vec<Option<String>> {
        let rows = h.ws.agent_panes(window);
        let part = |heading: &str| {
            let (part, _) = heading.split_once(" \u{b7} ")?;
            part.starts_with("Window ").then(|| part.to_owned())
        };
        rows.iter().map(|row| part(&row.place)).collect()
    };
    // One window and the hotkey window: no row names a window.
    assert_eq!(windows(&h, first), [None, None]);
    // The heading of the hotkey window names the window, not its space.
    let space = |h: &Harness, window| h.ws.spaces(window).unwrap().spaces[0].name.clone();
    assert_eq!(
        headings(&h, first),
        [space(&h, first), "Hotkey Window".to_owned()]
    );

    // A second window: the rows name their windows, the hotkey window with its number, as
    // the place texts of the palette do.
    let second = h.ws.open_window(None).unwrap();
    h.tab_printing(h.ws.focused_pane(second).unwrap(), "7501;state=blocked");
    h.wait_until("three reports", |ws| ws.agent_panes(first).len() == 3);
    let named = |n: u32| Some(format!("Window {n}"));
    assert_eq!(windows(&h, first), [named(1), named(2), named(3)]);
    assert_eq!(
        headings(&h, first),
        [
            format!("Window 1 \u{b7} {}", space(&h, first)),
            "Hotkey Window".to_owned(),
            format!("Window 3 \u{b7} {}", space(&h, second)),
        ]
    );

    // Agents of = This window: the rows of one window name no window.
    h.ws.set_config("sidebar.agents_scope", "window").unwrap();
    h.ws.poll_events();
    assert_eq!(windows(&h, first), [None]);
    assert_eq!(windows(&h, second), [None]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// By default the list has the agent panes of the space on screen: the machine selects the
/// spaces, and the space selects the agents (ADR 0037). First Agent by Priority still finds
/// the agent that needs the user in a space that does not show.
#[test]
fn the_list_has_the_agents_of_the_space_on_screen() {
    assert_eq!(Config::default().sidebar.agents_scope, AgentsScope::Space);
    let mut h = Harness::new(|config| config.sidebar.agents_scope = AgentsScope::Space);
    h.ws.set_shows_spaces(true);
    let window = h.ws.open_window(None).unwrap();
    let shell = h.ws.focused_pane(window).unwrap();
    let first = h.tab_printing(shell, "7501;state=working");
    let second = h.tab_printing(first, "7501;state=idle");
    assert!(h.ws.perform(Action::NewSpace, second).unwrap());
    let other_shell = h.ws.focused_pane(window).unwrap();
    let blocked = h.tab_printing(other_shell, "7501;state=blocked");
    h.wait_until("three reports", |ws| {
        [first, second, blocked]
            .iter()
            .all(|&pane| ws.agent_pane(pane).is_some())
    });
    let revision = h.ws.agent_panes_revision();
    assert_eq!(h.rows(window), [blocked]);
    assert_eq!(headings(&h, window), Vec::<String>::new());

    assert!(h.ws.focus_pane(first));
    h.ws.poll_events();
    assert_ne!(h.ws.agent_panes_revision(), revision, "the list changed");
    assert_eq!(h.rows(window), [first, second]);
    // The rows do not name the space, in no order.
    let places = |h: &Harness| -> Vec<bool> {
        let rows = h.ws.agent_panes(window).into_iter();
        rows.map(|row| row.place.contains('\u{b7}')).collect()
    };
    assert_eq!(places(&h), [false, false]);

    // Next Agent stays in the space, and First Agent by Priority goes where the user must go.
    assert!(h.ws.perform(Action::NextAgent, first).unwrap());
    assert!(h.ws.perform(Action::NextAgent, second).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(first));
    assert!(h.ws.perform(Action::FirstAgent, first).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(blocked));
    assert_eq!(h.rows(window), [blocked]);

    // A frontend that shows no spaces has the agents of all windows.
    let mut h = Harness::new(|config| config.sidebar.agents_scope = AgentsScope::Space);
    let window = h.ws.open_window(None).unwrap();
    let here = h.tab_printing(h.ws.focused_pane(window).unwrap(), "7501;state=working");
    let other = h.ws.open_window(None).unwrap();
    let there = h.tab_printing(h.ws.focused_pane(other).unwrap(), "7501;state=idle");
    h.wait_until("two reports", |ws| ws.agent_panes(window).len() == 2);
    assert_eq!(h.rows(window), [here, there]);
}

/// The titles of the heading rows of the agents list of `window`.
fn headings(h: &Harness, window: WindowId) -> Vec<String> {
    let list = h.ws.agents_list(window).into_iter();
    list.filter_map(|row| match row {
        AgentsListRow::Heading(heading) => Some(heading.title),
        AgentsListRow::Agent(_) => None,
    })
    .collect()
}

/// Next Agent goes through the list in its order, to the pane of another window too; with
/// `agents_scope = "window"` it stays in the window.
#[test]
fn next_agent_goes_round_the_list_and_to_other_windows() {
    let mut h = Harness::new(|_| {});
    let first = h.ws.open_window(None).unwrap();
    let shell = h.ws.focused_pane(first).unwrap();
    let here = h.tab_printing(shell, "7501;state=working");
    let second = h.ws.open_window(None).unwrap();
    let there = h.tab_printing(h.ws.focused_pane(second).unwrap(), "7501;state=blocked");
    h.wait_until("two reports", |ws| ws.agent_panes(first).len() == 2);
    let place = h.ws.agent_panes(first)[1].place.clone();
    assert!(place.starts_with("Window 2 \u{b7} 2 "), "{place}");

    // From a pane that is not in the list: the first row.
    assert!(h.ws.focus_pane(shell));
    assert!(h.ws.perform(Action::NextAgent, shell).unwrap());
    assert_eq!(h.ws.focused_pane(first), Some(here));
    h.ws.poll_events();
    assert!(h.ws.perform(Action::NextAgent, here).unwrap());
    assert_eq!(h.ws.focused_pane(second), Some(there));
    assert!(
        h.ws.poll_events()
            .contains(&WorkspaceEvent::ActivateWindow(second))
    );
    // Round the end, and back.
    assert!(h.ws.perform(Action::NextAgent, there).unwrap());
    assert_eq!(h.ws.focused_pane(first), Some(here));
    assert!(h.ws.perform(Action::PreviousAgent, here).unwrap());
    assert_eq!(h.ws.focused_pane(second), Some(there));

    // The scope of the window: the only agent pane of the window has no other to go to.
    let mut h = Harness::new(|config| config.sidebar.agents_scope = AgentsScope::Window);
    let first = h.ws.open_window(None).unwrap();
    let shell = h.ws.focused_pane(first).unwrap();
    let here = h.tab_printing(shell, "7501;state=working");
    let second = h.ws.open_window(None).unwrap();
    let there = h.tab_printing(h.ws.focused_pane(second).unwrap(), "7501;state=blocked");
    h.wait_until("two reports", |ws| {
        ws.agent_pane(here).is_some() && ws.agent_pane(there).is_some()
    });
    assert_eq!(h.rows(first), [here]);
    assert_eq!(h.rows(second), [there]);
    let info = h.ws.action_info(Action::NextAgent, here);
    assert_eq!(info.unavailable, Some(Unavailable::NoAgentPane));
    assert!(!h.ws.perform(Action::PreviousAgent, here).unwrap());
    assert!(h.ws.action_info(Action::NextAgent, shell).enabled);
}

#[test]
fn without_another_agent_pane_the_actions_tell_why() {
    let mut h = Harness::new(|_| {});
    let window = h.ws.open_window(None).unwrap();
    let pane = h.ws.focused_pane(window).unwrap();
    h.ws.poll_events();
    for action in [Action::NextAgent, Action::PreviousAgent] {
        let info = h.ws.action_info(action, pane);
        assert!(!info.enabled, "{action:?}");
        assert_eq!(info.unavailable, Some(Unavailable::NoAgentPane));
        assert!(!h.ws.perform(action, pane).unwrap());
    }
    assert_eq!(
        Unavailable::NoAgentPane.to_string(),
        "Needs another pane in the Agents list"
    );
    // The command palette has the actions in the category of the panes.
    let items = h.ws.palette_items("agent");
    let item = items.iter().find(|i| i.id == "action:next_agent").unwrap();
    assert_eq!(
        (item.title.as_str(), item.subtitle.as_str()),
        (
            "Next Agent",
            "Pane \u{b7} Needs another pane in the Agents list"
        )
    );
}

/// The direct chords need no UI, so every platform has them (ADR 0033).
#[test]
fn next_and_previous_agent_have_default_chords_on_every_platform() {
    for platform in [Platform::Windows, Platform::Linux, Platform::MacOs] {
        let bindings = KeyBindings::defaults(platform);
        let chord = |action| bindings.chord_for(action).map(|c| c.to_string());
        assert_eq!(chord(Action::NextAgent).as_deref(), Some("alt+shift+down"));
        assert_eq!(
            chord(Action::PreviousAgent).as_deref(),
            Some("alt+shift+up")
        );
    }
}

/// An empty `agent_programs` turns the names off; the reports still make agent panes.
#[test]
fn without_program_names_only_reports_make_agent_panes() {
    let mut h = Harness::new(|config| config.sidebar.agent_programs.clear());
    let window = h.ws.open_window(None).unwrap();
    let shell = h.ws.focused_pane(window).unwrap();
    let named = h.tab_with(shell, &["sleep", "30"]);
    let reporting = h.tab_printing(named, "7501;state=working");
    h.wait_until("the report", |ws| ws.agent_pane(reporting).is_some());
    std::thread::sleep(Duration::from_millis(300));
    h.ws.poll_events();
    assert_eq!(h.rows(window), [reporting]);
}

/// A window with the spaces `pytty` (tabs `one`, `two`) and `logs` (tab `three`, on
/// screen).
const WITH_SPACES: &str = r#"
version = 1

[[windows]]
active_tab = 2
font_size = 13.0
active_space = 1

[[windows.spaces]]
name = "pytty"
active_tab = 1

[[windows.spaces]]
name = "logs"

[[windows.tabs]]
title = "one"

[[windows.tabs.nodes]]
kind = "pane"
focused = true

[[windows.tabs]]
title = "two"

[[windows.tabs.nodes]]
kind = "pane"
focused = true

[[windows.tabs]]
title = "three"
space = 1

[[windows.tabs.nodes]]
kind = "pane"
focused = true
"#;

/// A harness whose panes run `sleep`, an agent program, with the window of [`WITH_SPACES`].
fn with_spaces(name: &str, sort: AgentsSort) -> (Harness, WindowId) {
    let mut h = Harness::new(|config| {
        config.terminal.command = vec!["sleep".into(), "30".into()];
        config.sidebar.agents_sort = sort;
    });
    let dir = std::env::temp_dir().join(format!("pytty-agents-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("session.toml"), WITH_SPACES).unwrap();
    h.ws.set_shows_spaces(true);
    let window = h.ws.restore_session(&dir).unwrap()[0];
    std::fs::remove_dir_all(&dir).unwrap();
    h.wait_until("three agent panes", |ws| ws.agent_panes(window).len() == 3);
    (h, window)
}

/// The `spaces` order (Grouped) has a heading row for each space with agent panes, and the
/// agent rows below it do not repeat the name of the space. The tab number is the number in
/// its space, and a space that does not show has its rows too. The accessible label keeps
/// the name of the space.
#[test]
fn the_grouped_list_has_a_heading_row_for_each_space() {
    let (h, window) = with_spaces("rows", AgentsSort::Spaces);
    let all = h.ws.spaces(window).unwrap();
    let [pytty, logs] = [all.spaces[0].id, all.spaces[1].id];
    let rows: Vec<String> = h.ws.agents_list(window).iter().map(text).collect();
    assert_eq!(
        rows,
        ["# pytty", "1 one", "2 two", "# logs", "1 three"],
        "{rows:?}"
    );
    let list = h.ws.agents_list(window);
    let AgentsListRow::Heading(heading) = &list[3] else {
        panic!("a heading row: {:?}", list[3]);
    };
    assert_eq!((heading.window, heading.space), (window, Some(logs)));
    let AgentsListRow::Agent(row) = &list[1] else {
        panic!("an agent row: {:?}", list[1]);
    };
    assert_eq!(row.space, Some(pytty));
    assert_eq!(row.accessible_label(), "sleep, pytty \u{b7} 1 one");

    // The agent rows of the list are those of `agent_panes`, in the same order.
    let agents: Vec<PaneId> = list
        .iter()
        .filter_map(|row| match row {
            AgentsListRow::Agent(row) => Some(row.pane),
            AgentsListRow::Heading(_) => None,
        })
        .collect();
    assert_eq!(agents, h.rows(window));
}

/// The `priority` order has no heading rows: `heading` holds a compact location (omitting the
/// current window prefix and using `Win <N> - ` for another window), and `title` holds the
/// task or tab title when it adds information. The place and the accessible label keep the
/// full place text.
#[test]
fn the_priority_list_has_the_place_and_the_title_on_two_lines() {
    let (mut h, window) = with_spaces("priority-rows", AgentsSort::Priority);
    let rows = |h: &Harness, win: WindowId| -> Vec<String> {
        let list = h.ws.agents_list(win);
        list.iter().take(3).map(text).collect()
    };
    assert_eq!(
        rows(&h, window),
        ["pytty 1 / one", "pytty 2 / two", "logs 1 / three"]
    );
    let first = &h.ws.agent_panes(window)[0];
    assert_eq!(first.place, "pytty \u{b7} 1 one");
    assert_eq!(first.accessible_label(), "sleep, pytty \u{b7} 1 one");

    // Two windows; the second one has one space. Each window omits its own prefix and labels
    // the other window with `Win <N> - `.
    let other = h.ws.open_window(None).unwrap();
    h.wait_until("four agent panes", |ws| ws.agent_panes(window).len() == 4);
    assert_eq!(
        rows(&h, window),
        ["pytty 1 / one", "pytty 2 / two", "logs 1 / three"]
    );
    let last = h.ws.agent_panes(window)[3].clone();
    let title = h.ws.snapshot(other).unwrap().tabs[0].title.clone();
    assert_eq!(last.heading, "Win 2 - Tab 1");
    assert_eq!(last.title, Some(title));

    // From the second window's perspective, window 1 gets `Win 1 - ` and window 2 omits it.
    assert_eq!(
        rows(&h, other),
        [
            "Win 1 - pytty 1 / one",
            "Win 1 - pytty 2 / two",
            "Win 1 - logs 1 / three"
        ]
    );
    let own = &h.ws.agent_panes(other)[3];
    assert!(!own.heading.starts_with("Win "), "{}", own.heading);
}

/// In the `priority` order a pinned pane has `Pinned` in its own window and `Win <N> - Pinned`
/// in another window, with its non-redundant title in `title`.
#[test]
fn the_priority_list_has_the_title_of_a_pinned_pane_on_the_second_line() {
    let (mut h, window) = with_spaces("priority-pinned", AgentsSort::Priority);
    let shown = h.ws.spaces(window).unwrap().spaces[1].tabs[0].focused;
    let pinned = h.tab_printing(
        shown,
        "0;Deploy monitor\\033\\\\\\033]7501;state=working:app=claude",
    );
    h.wait_until("pinned title", |ws| {
        ws.agent_pane(pinned).is_some()
            && ws
                .session(pinned)
                .is_some_and(|s| s.title() == "Deploy monitor")
    });
    assert!(h.ws.perform(Action::PinPane, pinned).unwrap());
    h.wait_until("four agent panes", |ws| ws.agent_panes(window).len() == 4);
    let row = |h: &Harness, win: WindowId| {
        let mut rows = h.ws.agent_panes(win).into_iter();
        rows.find(|row| row.pane == pinned).unwrap()
    };
    assert_eq!(row(&h, window).heading, "Pinned");
    assert_eq!(row(&h, window).title.as_deref(), Some("Deploy monitor"));
    let other = h.ws.open_window(None).unwrap();
    // Still in `window`, so `window` omits the prefix while `other` prefixes `Win 1 - `.
    assert_eq!(row(&h, window).heading, "Pinned");
    assert_eq!(row(&h, window).title.as_deref(), Some("Deploy monitor"));
    assert_eq!(row(&h, other).heading, "Win 1 - Pinned");
    assert_eq!(row(&h, other).title.as_deref(), Some("Deploy monitor"));
}

/// With one window and one space the first line would be only a number, so it keeps the
/// tab name (with no separate title when the pane has no separate program title).
#[test]
fn the_priority_list_of_one_space_has_no_separate_title() {
    let mut h = Harness::new(|config| config.sidebar.agents_sort = AgentsSort::Priority);
    let window = h.ws.open_window(None).unwrap();
    let agent = h.tab_printing(h.ws.focused_pane(window).unwrap(), "7501;state=working");
    h.wait_until("the report", |ws| ws.agent_pane(agent).is_some());
    let tab = h.ws.snapshot(window).unwrap().tabs[1].clone();
    assert!(h.ws.set_tab_title(tab.id, Some("work".into())));
    let row = &h.ws.agent_panes(window)[0];
    assert_eq!(row.heading, "2 work");
    assert_eq!(row.title, None);
}

/// When a pane has both a directory (or custom tab name) and a program title, the grouped
/// list puts them on two lines (`<number> <tab name>` and `<agent title>`), and the priority
/// list shows only `<agent title>` on its second line. In a split tab, each agent pane gets
/// its own program title.
#[test]
fn the_agent_title_has_its_own_line_in_grouped_and_priority_orders() {
    let mut h = Harness::new(|_| {});
    h.ws.set_shows_spaces(true);
    let window = h.ws.open_window(None).unwrap();
    let shell = h.ws.focused_pane(window).unwrap();
    let agent = h.tab_printing(
        shell,
        "7;file://localhost/tmp/cluster-beacon\\033\\\\\\033]0;Cluster-beacon PR review\\033\\\\\\033]7501;state=working:app=claude",
    );
    h.wait_until("the report and title", |ws| {
        ws.agent_pane(agent).is_some()
            && ws
                .session(agent)
                .is_some_and(|s| s.title() == "Cluster-beacon PR review" && s.cwd().is_some())
    });

    // Grouped order: tab number + dir on the first line, agent title on the second.
    let row = &h.ws.agent_panes(window)[0];
    assert_eq!(row.heading, "2 cluster-beacon");
    assert_eq!(row.title.as_deref(), Some("Cluster-beacon PR review"));
    assert_eq!(row.place, "2 cluster-beacon: Cluster-beacon PR review");

    // Priority order with one window and one space: same two lines.
    assert!(h.ws.perform(Action::ToggleAgentsSort, shell).unwrap());
    let row = &h.ws.agent_panes(window)[0];
    assert_eq!(row.heading, "2 cluster-beacon");
    assert_eq!(row.title.as_deref(), Some("Cluster-beacon PR review"));

    // Priority order with two spaces: compact location in `heading`, agent title in `title`.
    assert!(h.ws.perform(Action::NewSpace, shell).unwrap());
    let space_name = h.ws.spaces(window).unwrap().spaces[0].name.clone();
    let row = &h.ws.agent_panes(window)[0];
    assert_eq!(row.heading, format!("{space_name} 2"));
    assert_eq!(row.title.as_deref(), Some("Cluster-beacon PR review"));

    // A custom tab title stays on the first line in grouped order; the agent's OSC title
    // still shows on the second line in both orders.
    let tab = row.tab.unwrap();
    assert!(h.ws.set_tab_title(tab, Some("Hello".into())));
    let row = &h.ws.agent_panes(window)[0];
    assert_eq!(row.heading, format!("{space_name} 2"));
    assert_eq!(row.title.as_deref(), Some("Cluster-beacon PR review"));
    assert!(h.ws.perform(Action::ToggleAgentsSort, shell).unwrap());
    let row = &h.ws.agent_panes(window)[0];
    assert_eq!(row.heading, "2 Hello");
    assert_eq!(row.title.as_deref(), Some("Cluster-beacon PR review"));

    // A second agent pane in the same split tab gets its own program title.
    let script = concat!(
        "printf '\\033]7;file://localhost/tmp/cluster-beacon\\033\\\\",
        "\\033]0;Second agent task\\033\\\\",
        "\\033]7501;state=idle:app=codex\\033\\\\'; read x"
    );
    let spawn = SpawnOptions {
        command: Some(vec!["/bin/sh".into(), "-c".into(), script.into()]),
        ..SpawnOptions::default()
    };
    assert!(
        h.ws.perform_with(Action::Split(Direction::Right), agent, &spawn)
            .unwrap()
    );
    h.wait_until("second agent pane", |ws| {
        let rows = ws.agent_panes(window);
        rows.len() == 2
            && rows
                .iter()
                .any(|r| r.title.as_deref() == Some("Second agent task"))
    });
    let rows = h.ws.agent_panes(window);
    assert_eq!(rows[0].heading, "2 Hello");
    assert_eq!(rows[0].title.as_deref(), Some("Cluster-beacon PR review"));
    assert_eq!(rows[1].heading, "2 Hello");
    assert_eq!(rows[1].title.as_deref(), Some("Second agent task"));
}

/// Without a directory (no shell integration), the agent title still has its own line, and
/// the first line is `Tab <number>` or the user-set tab title.
#[test]
fn the_agent_title_has_its_own_line_without_a_directory() {
    // A configured program, not one of the tab: pytty knows no directory for its pane.
    let mut h = Harness::new(|config| {
        let script = concat!(
            "printf '\\033]0;Cluster-beacon PR review\\033\\\\",
            "\\033]7501;state=working:app=claude\\033\\\\'; read x"
        );
        config.terminal.command = vec!["/bin/sh".into(), "-c".into(), script.into()];
    });
    h.ws.set_shows_spaces(true);
    let window = h.ws.open_window(None).unwrap();
    let agent = h.ws.focused_pane(window).unwrap();
    h.wait_until("the report and title", |ws| {
        ws.agent_pane(agent).is_some()
            && ws
                .session(agent)
                .is_some_and(|s| s.title() == "Cluster-beacon PR review")
    });
    assert!(h.ws.session(agent).unwrap().cwd().is_none());

    for order in ["grouped", "priority"] {
        let row = &h.ws.agent_panes(window)[0];
        assert_eq!(row.heading, "Tab 1", "{order}");
        assert_eq!(
            row.title.as_deref(),
            Some("Cluster-beacon PR review"),
            "{order}"
        );
        assert_eq!(row.place, "1 Cluster-beacon PR review", "{order}");
        assert!(h.ws.perform(Action::ToggleAgentsSort, agent).unwrap());
    }

    let tab = h.ws.agent_panes(window)[0].tab.unwrap();
    assert!(h.ws.set_tab_title(tab, Some("Hello".into())));
    let row = &h.ws.agent_panes(window)[0];
    assert_eq!(row.heading, "1 Hello");
    assert_eq!(row.title.as_deref(), Some("Cluster-beacon PR review"));
}

/// Redundant self-titles (`agy` for `agy`, `Claude Code` for `claude`) are suppressed in both
/// `grouped` and `priority` orders. In `priority` order with a compact location, a fallback
/// tab name matching the space name also collapses `title` to `None`, while a distinct tab
/// name (such as a custom title or another directory) is kept.
#[test]
fn redundant_titles_collapse_in_grouped_and_priority_orders() {
    let mut h = Harness::new(|_| {});
    h.ws.set_shows_spaces(true);
    let window = h.ws.open_window(None).unwrap();
    // Without the focus the `done` report below also stays when a new tab opens.
    h.ws.set_window_focused(window, false);
    let shell = h.ws.focused_pane(window).unwrap();
    let claude = h.tab_printing(
        shell,
        "7;file://localhost/tmp/beacon\\033\\\\\\033]0;Claude Code\\033\\\\\\033]7501;state=working:app=claude",
    );
    let agy = h.tab_printing(
        claude,
        "7;file://localhost/tmp/beacon\\033\\\\\\033]0;agy\\033\\\\\\033]7501;state=idle:app=agy",
    );
    let other_dir = h.tab_printing(
        agy,
        "7;file://localhost/tmp/other-repo\\033\\\\\\033]0;Claude Code\\033\\\\\\033]7501;state=done:app=claude",
    );
    h.wait_until("three agents with titles", |ws| {
        ws.agent_panes(window).len() == 3
            && ws
                .session(claude)
                .is_some_and(|s| s.title() == "Claude Code")
            && ws.session(agy).is_some_and(|s| s.title() == "agy")
            && ws
                .session(other_dir)
                .is_some_and(|s| s.title() == "Claude Code" && s.cwd().is_some())
    });

    // Grouped order: `Claude Code` and `agy` are suppressed so none of the three rows have a
    // redundant second line.
    let by_pane = |h: &Harness, pane: PaneId| {
        h.ws.agent_panes(window)
            .into_iter()
            .find(|r| r.pane == pane)
            .unwrap()
    };
    assert_eq!(by_pane(&h, claude).title, None);
    assert_eq!(by_pane(&h, agy).title, None);
    assert_eq!(by_pane(&h, other_dir).title, None);

    // Name space 1 `Beacon` and add a second space so `priority` uses compact locations.
    let space1 = h.ws.spaces(window).unwrap().spaces[0].id;
    assert!(h.ws.rename_space(space1, Some("Beacon".into())));
    assert!(h.ws.perform(Action::NewSpace, shell).unwrap());
    assert!(h.ws.perform(Action::ToggleAgentsSort, shell).unwrap());

    // `beacon` matches space `Beacon` case-insensitively -> collapses to 1 line (`title = None`).
    let r_claude = by_pane(&h, claude);
    assert_eq!(r_claude.heading, "Beacon 2");
    assert_eq!(r_claude.title, None);

    let r_agy = by_pane(&h, agy);
    assert_eq!(r_agy.heading, "Beacon 3");
    assert_eq!(r_agy.title, None);

    // `Claude Code` is redundant, but fallback `tab_name` (`other-repo`) differs from `Beacon`.
    let r_other = by_pane(&h, other_dir);
    assert_eq!(r_other.heading, "Beacon 4");
    assert_eq!(r_other.title.as_deref(), Some("other-repo"));

    // Custom tab title `deploy` is kept when `agent_title` is redundant.
    assert!(h.ws.set_tab_title(r_claude.tab.unwrap(), Some("deploy".into())));
    let r_claude = by_pane(&h, claude);
    assert_eq!(r_claude.heading, "Beacon 2");
    assert_eq!(r_claude.title.as_deref(), Some("deploy"));

    // Pinned pane with redundant title collapses to `Pinned` + `title = None` in priority.
    assert!(h.ws.perform(Action::PinPane, agy).unwrap());
    let r_pinned = by_pane(&h, agy);
    assert_eq!(r_pinned.heading, "Pinned");
    assert_eq!(r_pinned.title, None);

    // Hotkey window pane uses `Hotkey Window - Tab <N>`.
    let hotkey = h.ws.open_hotkey_window().unwrap();
    let hk_pane = h.tab_printing(
        h.ws.focused_pane(hotkey).unwrap(),
        "0;Quick fix\\033\\\\\\033]7501;state=blocked:app=claude",
    );
    h.wait_until("hotkey agent", |ws| {
        ws.agent_panes(window).iter().any(|r| r.pane == hk_pane)
    });
    let r_hk = by_pane(&h, hk_pane);
    assert_eq!(r_hk.heading, "Hotkey Window - Tab 2");
    assert_eq!(r_hk.title.as_deref(), Some("Quick fix"));
}

/// The headings of two windows name the window, and the pinned panes of a window have the
/// heading `Pinned`.
#[test]
fn the_headings_name_the_window_and_the_pinned_panes() {
    let (mut h, window) = with_spaces("headings", AgentsSort::Spaces);
    let shown = h.ws.spaces(window).unwrap().spaces[1].tabs[0].focused;
    let pinned = h.tab_with(shown, &["sleep", "30"]);
    assert!(h.ws.perform(Action::PinPane, pinned).unwrap());
    let other = h.ws.open_window(None).unwrap();
    h.wait_until("five agent panes", |ws| ws.agent_panes(other).len() == 5);
    let headings: Vec<String> =
        h.ws.agents_list(other)
            .iter()
            .map(text)
            .filter(|row| row.starts_with('#'))
            .collect();
    let space = h.ws.spaces(other).unwrap().spaces[0].name.clone();
    assert_eq!(
        headings,
        [
            "# Window 1 \u{b7} pytty".to_owned(),
            "# Window 1 \u{b7} logs".to_owned(),
            "# Window 1 \u{b7} Pinned".to_owned(),
            format!("# Window 2 \u{b7} {space}"),
        ]
    );
    // Under the heading `Pinned`, the first line of a pinned pane is its title.
    let list = h.ws.agents_list(other);
    let row = list.iter().find_map(|row| match row {
        AgentsListRow::Agent(row) if row.pane == pinned => Some(row),
        _ => None,
    });
    let row = row.expect("the row of the pinned pane");
    assert_eq!(row.heading, h.ws.pane_title(pinned));
    assert_eq!(row.title, None);
    assert_eq!(row.place, "Window 1 \u{b7} Pinned");
}

/// A row of [`Workspace::agents_list`] as text: `# <title>` for a heading, else the first
/// line of the agent row, with ` / <title>` when the title has its own line.
fn text(row: &AgentsListRow) -> String {
    match row {
        AgentsListRow::Heading(heading) => format!("# {}", heading.title),
        AgentsListRow::Agent(row) => match &row.title {
            Some(title) => format!("{} / {title}", row.heading),
            None => row.heading.clone(),
        },
    }
}

/// The status of a space is the most urgent state of its panes; a space whose panes report
/// no state has none.
#[test]
fn a_space_has_the_most_urgent_state_of_its_panes() {
    let (mut h, window) = with_spaces("state", AgentsSort::Priority);
    let all = h.ws.spaces(window).unwrap();
    let [pytty, logs] = [all.spaces[0].id, all.spaces[1].id];
    let hidden = all.spaces[0].tabs[0].focused;
    let working = h.tab_printing(hidden, "7501;state=working");
    let blocked = h.tab_printing(working, "7501;state=blocked");
    h.wait_until("the reports", |ws| {
        ws.space_state(window, pytty) == Some(AgentPaneState::Blocked)
    });
    assert_eq!(h.ws.space_state(window, logs), None);
    // The new tabs are at the end of the space `pytty`, which does not show.
    let first = &h.ws.agent_panes(window)[0];
    assert_eq!((first.pane, first.space), (blocked, Some(pytty)));
    assert_eq!(first.heading, "pytty 4");
}

/// A pinned pane is in no tab, so its state is not the status of a space. The panes of a
/// space are those of `Workspace::panes_of_space`, as for the sidebar of Linux.
#[test]
fn a_pinned_pane_gives_no_state_to_a_space() {
    let (mut h, window) = with_spaces("pinned", AgentsSort::Priority);
    let all = h.ws.spaces(window).unwrap();
    let [pytty, logs] = [all.spaces[0].id, all.spaces[1].id];
    let shown = all.spaces[1].tabs[0].focused;
    let blocked = h.tab_printing(shown, "7501;state=blocked");
    h.wait_until("the report", |ws| {
        ws.space_state(window, logs) == Some(AgentPaneState::Blocked)
    });
    assert!(h.ws.perform(Action::PinPane, blocked).unwrap());
    let first = &h.ws.agent_panes(window)[0];
    assert_eq!((first.pane, first.space), (blocked, None));
    assert_eq!(h.ws.space_state(window, pytty), None);
    assert_eq!(h.ws.space_state(window, logs), None);
}

/// Undo Close brings a pane back with the same id, before the worker wakes for its next
/// poll: the pane is in the list again.
#[test]
fn an_agent_pane_is_in_the_list_again_after_undo_close() {
    let mut h = Harness::new(|_| {});
    let window = h.ws.open_window(None).unwrap();
    let shell = h.ws.focused_pane(window).unwrap();
    let agent = h.tab_with(shell, &["sleep", "30"]);
    h.wait_until("the name of the program", |ws| {
        ws.agent_pane(agent).is_some()
    });
    assert!(h.ws.perform(Action::CloseTab, agent).unwrap());
    h.ws.poll_events();
    assert_eq!(h.ws.agent_pane(agent), None, "the pane is closed");
    assert!(h.ws.perform(Action::UndoClose, shell).unwrap());
    h.wait_until("the pane after Undo Close", |ws| {
        ws.agent_pane(agent).is_some()
    });
}

/// A change of `agent_programs` while the app runs: a new name finds the panes of that
/// program, and an empty list removes them.
#[test]
fn a_change_of_the_program_names_changes_the_list() {
    let dir = std::env::temp_dir().join(format!("pytty-agents-config-{}", std::process::id()));
    let config = "[terminal]\ncommand = [\"/bin/sh\", \"-c\", \"read x\"]\n\n[sidebar]\nagent_programs = []\n";
    let mut h = Harness::with_config_file(&dir, config);
    let window = h.ws.open_window(None).unwrap();
    let shell = h.ws.focused_pane(window).unwrap();
    let sleeping = h.tab_with(shell, &["sleep", "30"]);
    h.wait_until("the panes", |ws| ws.session(sleeping).is_some());
    assert_eq!(h.ws.agent_pane(sleeping), None);

    for round in 0..2 {
        let revision = h.ws.agent_panes_revision();
        h.ws.set_config("sidebar.agent_programs", vec!["sleep".to_owned()])
            .unwrap();
        h.wait_until("the name of the program", |ws| {
            ws.agent_pane(sleeping).is_some()
        });
        assert_eq!(h.rows(window), [sleeping], "round {round}");
        assert_ne!(h.ws.agent_panes_revision(), revision);

        h.ws.set_config("sidebar.agent_programs", Vec::<String>::new())
            .unwrap();
        h.ws.poll_events();
        assert_eq!(h.ws.agent_pane(sleeping), None, "round {round}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A shell with shell integration tells when its command starts and ends. At the poll the
/// worker reads such a pane only while a command runs: then its program can change with no
/// event.
#[test]
fn the_poll_reads_a_pane_with_prompt_marks_only_while_a_command_runs() {
    let dir = std::env::temp_dir().join(format!("pytty-agents-poll-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let agent_bin = dir.join("myagent");
    std::os::unix::fs::symlink("/bin/sleep", &agent_bin).unwrap();

    let mut h = Harness::new(|config| {
        config.sidebar.agent_programs = vec!["myagent".into()];
    });
    let window = h.ws.open_window(None).unwrap();
    let shell = h.ws.focused_pane(window).unwrap();
    let mark = |code: &str| format!("printf '\\033]133;{code}\\033\\\\'");
    // The marks ask for a read at once, while sh and `sleep` (not an agent) run;
    // `myagent` comes later after the poll would fire.
    let script = |marks: &[&str]| {
        let marks: Vec<String> = marks.iter().map(|code| mark(code)).collect();
        format!(
            "{}; sleep 0.5; exec '{}' 30",
            marks.join("; "),
            agent_bin.display()
        )
    };
    let running = h.tab_with(shell, &["/bin/sh", "-c", &script(&["A", "C"])]);
    let finished = h.tab_with(running, &["/bin/sh", "-c", &script(&["A", "C", "D;0"])]);
    h.wait_until("the program of the running command", |ws| {
        ws.agent_pane(running).is_some()
    });
    // Two polls after `exec myagent`: the pane with no running command was not read again.
    std::thread::sleep(Duration::from_millis(4500));
    h.ws.poll_events();
    assert_eq!(h.ws.agent_pane(finished), None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// On Linux, a wrapped agent (where the wrapper is the foreground process group leader and
/// the agent is a child in the same group) stays in the list as `Idle` after its `done`
/// report is viewed, and leaves the list once the wrapped agent exits.
#[cfg(target_os = "linux")]
#[test]
fn a_wrapped_agent_stays_idle_after_done_is_viewed() {
    let dir = std::env::temp_dir().join(format!("pytty-agents-wrapped-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let agent_bin = dir.join("myagent");
    std::os::unix::fs::symlink("/bin/sleep", &agent_bin).unwrap();

    let mut h = Harness::new(|config| {
        config.sidebar.agent_programs = vec!["myagent".into()];
    });
    let window = h.ws.open_window(None).unwrap();
    let shell = h.ws.focused_pane(window).unwrap();
    h.ws.set_window_focused(window, true);
    // Run `myagent` without `exec` so `/bin/sh` stays the process group leader.
    let script = format!(
        "'{}' 30 & pid=$!; echo $pid > '{}/pid'; read go; printf '\\033]7501;state=done:app=antigravity\\033\\\\'; wait $pid; read x",
        agent_bin.display(),
        dir.display()
    );
    let wrapped = h.tab_with(shell, &["/bin/sh", "-c", &script]);
    assert!(h.ws.focus_pane(shell));
    h.wait_until("wrapped agent detected", |ws| {
        ws.agent_pane(wrapped)
            .is_some_and(|agent| agent.name == "myagent")
    });

    // Emit `done` while `wrapped` is in the background.
    h.ws.session(wrapped).unwrap().write(b"\n");
    h.wait_until("wrapped agent in Done state", |ws| {
        ws.agent_pane(wrapped)
            .is_some_and(|agent| agent.name == "myagent" && agent.state == AgentPaneState::Done)
    });

    // Viewing the pane clears `done`, and the wrapped agent stays listed as `Idle`.
    assert!(h.ws.focus_pane(wrapped));
    h.ws.poll_events();
    let agent =
        h.ws.agent_pane(wrapped)
            .expect("wrapped agent stays listed");
    assert_eq!(agent.name, "myagent");
    assert_eq!(agent.state, AgentPaneState::Idle);

    // Once the child agent process ends, the pane leaves the agents list.
    let pid: u32 = std::fs::read_to_string(dir.join("pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let _ = std::process::Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .status();
    h.wait_until("wrapped agent leaves list after exit", |ws| {
        ws.agent_pane(wrapped).is_none()
    });
    let _ = std::fs::remove_dir_all(&dir);
}

/// The sh of a tab that reports a result (OSC 7501 `done`) after `wait`, and then becomes
/// `sleep`, an agent program.
fn finishing(wait: &str) -> Vec<&'static str> {
    let script = format!("{wait}printf '\\033]7501;state=done\\033\\\\'; exec sleep 30");
    vec!["/bin/sh", "-c", Box::leak(script.into_boxed_str())]
}

impl Harness {
    /// A new tab after `after` whose agent program reports a result at once.
    fn tab_finishing(&mut self, after: PaneId) -> PaneId {
        self.tab_with(after, &finishing(""))
    }

    /// Wait until the worker read the agent program of `pane` and the pane has `state`.
    fn wait_for_state(&mut self, pane: PaneId, state: AgentPaneState) -> Vec<WorkspaceEvent> {
        self.wait_until(&format!("{state:?}"), |ws| {
            ws.agent_pane(pane)
                .is_some_and(|agent| agent.name == "sleep" && agent.state == state)
        })
    }
}

/// Whether `events` give the frontends a status of `pane` with a `done` record.
fn reports_done(events: &[WorkspaceEvent], pane: PaneId) -> bool {
    events.iter().any(|event| match event {
        WorkspaceEvent::Pane {
            pane: from,
            event: Event::StatusChanged(status),
        } => *from == pane && status.attention().is_some(),
        _ => false,
    })
}

/// A result (`done`) in a pane that is not in view stays until the pane comes into view.
/// Then the row of the agent program shows `idle`, and the activity list no longer has the
/// pane. A failure (`error`) stays until a key press.
#[test]
fn a_result_ends_when_its_pane_comes_into_view() {
    let mut h = Harness::new(|_| {});
    let window = h.ws.open_window(None).unwrap();
    let shell = h.ws.focused_pane(window).unwrap();
    h.ws.set_window_focused(window, false);
    let done = h.tab_finishing(shell);
    h.wait_for_state(done, AgentPaneState::Done);
    assert!(h.ws.activity().iter().any(|entry| entry.pane == done));

    h.ws.set_window_focused(window, true);
    assert_eq!(h.ws.pane_state(done), Some(AgentPaneState::Idle));
    h.ws.poll_events();
    assert_eq!(h.ws.agent_pane(done).unwrap().state, AgentPaneState::Idle);
    assert!(!h.ws.activity().iter().any(|entry| entry.pane == done));

    // A failure in another tab, then that tab comes into view.
    let failed = h.tab_printing(done, "7501;state=error");
    assert!(h.ws.focus_pane(done));
    h.wait_until("the failure", |ws| {
        ws.pane_state(failed) == Some(AgentPaneState::Error)
    });
    assert!(h.ws.focus_pane(failed));
    h.ws.poll_events();
    assert_eq!(h.ws.pane_state(failed), Some(AgentPaneState::Error));
    let typed = KeyEvent::text(KeyCode::KeyA, Mods::empty(), "a");
    assert!(h.ws.key(failed, &typed).unwrap());
    h.wait_until("the key press", |ws| ws.agent_pane(failed).is_none());
    assert!(h.ws.session(failed).is_some(), "the pane is open");
}

/// A result that comes while its pane is in view stays, and the frontends get the `done`
/// record: the user can look away from the screen. `finished_in_focus.rs` tests what ends it.
#[test]
fn a_result_in_a_pane_in_view_stays() {
    let mut h = Harness::new(|_| {});
    let window = h.ws.open_window(None).unwrap();
    let shell = h.ws.focused_pane(window).unwrap();
    let done = h.tab_with(shell, &finishing("read x; "));
    // A line is no key press: it does not end a `done` record.
    h.ws.session(done).unwrap().write(b"\n");
    h.wait_for_report(done, ProgramState::Done);
    h.wait_for_state(done, AgentPaneState::Done);
    h.ws.poll_events();
    assert_eq!(h.ws.pane_state(done), Some(AgentPaneState::Done));
}

/// A pane that only reports (no agent program) keeps only its reports, as before the seen
/// rule: after its program ended and the user saw the result, it is no agent pane. A key
/// press ends its result too.
#[test]
fn a_pane_that_only_reports_leaves_the_list_when_its_result_is_seen() {
    let mut h = Harness::new(|_| {});
    let window = h.ws.open_window(None).unwrap();
    let shell = h.ws.focused_pane(window).unwrap();
    h.ws.set_window_focused(window, false);
    let ended = h.tab_printing_then_prompt(shell, "7501;state=done");
    let typed = h.tab_printing(ended, "7501;state=done");
    h.wait_until("two results", |ws| {
        [ended, typed]
            .iter()
            .all(|&pane| ws.pane_state(pane) == Some(AgentPaneState::Done))
    });
    // The program of `ended` ends (a prompt), then the pane comes into view.
    h.ws.session(ended).unwrap().write(b"\n");
    h.wait_until("the prompt", |ws| ws.pane_reports_prompts(ended));
    assert!(h.ws.focus_pane(ended));
    h.ws.set_window_focused(window, true);
    h.ws.poll_events();
    assert_eq!(h.ws.agent_pane(ended), None);

    let key = KeyEvent::text(KeyCode::KeyA, Mods::empty(), "a");
    assert!(h.ws.key(typed, &key).unwrap());
    h.wait_until("the key press", |ws| ws.agent_pane(typed).is_none());
    assert_eq!(h.ws.pane_state(typed), Some(AgentPaneState::Unknown));
}

/// Only the window with the keyboard focus shows a pane in view: a result in the focused
/// pane of another window stays, and the frontends get its status.
#[test]
fn a_result_in_a_window_without_the_focus_stays() {
    let mut h = Harness::new(|_| {});
    let a = h.ws.open_window(None).unwrap();
    let b = h.ws.open_window(None).unwrap();
    h.ws.set_window_focused(b, false);
    h.ws.set_window_focused(a, true);
    let in_b = h.tab_finishing(h.ws.focused_pane(b).unwrap());
    let mut events = h.wait_for_state(in_b, AgentPaneState::Done);
    // agent_pane reads the status live; its StatusChanged event can come at a later poll.
    let deadline = Instant::now() + TIMEOUT;
    while !reports_done(&events, in_b) {
        assert!(Instant::now() < deadline, "{events:?}");
        let _ = h.woken.recv_timeout(Duration::from_millis(20));
        events.extend(h.ws.poll_events());
    }

    // B gets the focus: its pane comes into view. A result in A stays then.
    h.ws.set_window_focused(a, false);
    h.ws.set_window_focused(b, true);
    assert_eq!(h.ws.pane_state(in_b), Some(AgentPaneState::Idle));
    let in_a = h.tab_finishing(h.ws.focused_pane(a).unwrap());
    h.wait_for_state(in_a, AgentPaneState::Done);
    assert_eq!(h.ws.pane_state(in_b), Some(AgentPaneState::Idle));
}

/// In a split tab only the focused pane is in view: a result in the other pane stays until
/// that pane gets the focus.
#[test]
fn a_result_in_the_other_pane_of_a_split_stays() {
    let mut h = Harness::new(|_| {});
    let window = h.ws.open_window(None).unwrap();
    let shell = h.ws.focused_pane(window).unwrap();
    h.ws.set_window_focused(window, false);
    let done = h.tab_finishing(shell);
    assert!(h.ws.perform_id("split:right", done).unwrap());
    let other = h.ws.focused_pane(window).unwrap();
    assert_ne!(other, done);
    h.ws.set_window_focused(window, true);
    h.wait_for_state(done, AgentPaneState::Done);
    h.ws.poll_events();
    assert_eq!(h.ws.pane_state(done), Some(AgentPaneState::Done));

    assert!(h.ws.focus_pane(done));
    assert_eq!(h.ws.pane_state(done), Some(AgentPaneState::Idle));
}

fn prompt_mark_overlays(frame: &Frame) -> Vec<(u16, Option<bool>)> {
    frame
        .overlays
        .iter()
        .filter_map(|o| match o.kind {
            OverlayKind::PromptMark { success } => Some((o.rect.row, success)),
            _ => None,
        })
        .collect()
}

/// An agent program of `[sidebar] agent_programs` hides shell prompt marks in the left
/// gutter while it runs (even on the primary screen), and restores them when it exits.
#[test]
fn an_agent_program_hides_prompt_marks_until_it_ends() {
    let dir = std::env::temp_dir().join(format!("pytty-agent-prompt-marks-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let pid_file = dir.join("agent.pid");
    let script = format!(
        "set -m; printf '\\033]133;A\\033\\\\$ ok\\r\\n\\033]133;D;0\\033\\\\\\033]133;A\\033\\\\$ '; \
         read x; printf '\\033]133;C\\033\\\\'; /bin/sh -c 'echo $$ > {pid}; exec sleep 60'; \
         printf '\\033]133;D;0\\033\\\\\\033]133;A\\033\\\\$ '; read y",
        pid = pid_file.display()
    );
    let mut h = Harness::new(|config| {
        config.terminal.command = vec!["/bin/sh".into(), "-c".into(), script];
    });
    let window = h.ws.open_window(None).unwrap();
    let pane = h.ws.focused_pane(window).unwrap();

    let mut frame = Frame::default();
    h.wait_until("initial prompt marks", |ws| {
        let session = ws.session(pane).unwrap();
        let mut probe = Frame::default();
        session.fill_frame(&mut probe).unwrap();
        prompt_mark_overlays(&probe) == [(0, Some(true)), (1, None)]
    });
    h.ws.session(pane).unwrap().fill_frame(&mut frame).unwrap();
    assert!(h.ws.session(pane).unwrap().prompt_marks());
    assert_eq!(prompt_mark_overlays(&frame), [(0, Some(true)), (1, None)]);

    // Start the agent program on the primary screen.
    h.ws.session(pane).unwrap().write(b"\n");
    h.wait_until("sleep as an agent pane", |ws| ws.agent_pane(pane).is_some());
    assert!(!h.ws.session(pane).unwrap().prompt_marks());
    assert!(h.ws.pane_reports_prompts(pane));
    assert!(h.ws.session(pane).unwrap().fill_frame(&mut frame).unwrap());
    assert_eq!(prompt_mark_overlays(&frame), []);

    // End the agent program and return to the shell prompt.
    let pid = std::fs::read_to_string(&pid_file).unwrap();
    let status = std::process::Command::new("kill")
        .arg(pid.trim())
        .status()
        .unwrap();
    assert!(status.success());
    h.wait_until("the shell again", |ws| ws.agent_pane(pane).is_none());
    assert!(h.ws.session(pane).unwrap().prompt_marks());
    assert!(h.ws.session(pane).unwrap().fill_frame(&mut frame).unwrap());
    assert!(
        !prompt_mark_overlays(&frame).is_empty(),
        "prompt marks return after the agent exits"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// OSC 7501 and OSC 21337 reports hide prompt marks while they live; OSC 9;4 progress
/// alone does not make an agent pane and keeps its prompt marks.
#[test]
fn agent_status_reports_hide_prompt_marks_and_progress_alone_does_not() {
    let mut h = Harness::new(|_| {});
    let window = h.ws.open_window(None).unwrap();
    let base = h.ws.focused_pane(window).unwrap();

    let osc7501 = h.tab_with(
        base,
        &[
            "/bin/sh",
            "-c",
            "printf '\\033]133;A\\033\\\\$ ok\\r\\n\\033]133;D;0\\033\\\\\\033]7501;state=working:app=agy\\033\\\\'; \
             read x; printf '\\033]133;A\\033\\\\'; read y",
        ],
    );
    let osc21337 = h.tab_with(
        osc7501,
        &[
            "/bin/sh",
            "-c",
            "printf '\\033]133;A\\033\\\\$ ok\\r\\n\\033]133;D;0\\033\\\\\\033]21337;status=Working\\033\\\\'; read x",
        ],
    );
    let progress = h.tab_with(
        osc21337,
        &[
            "/bin/sh",
            "-c",
            "printf '\\033]133;A\\033\\\\$ ok\\r\\n\\033]133;D;0\\033\\\\\\033]9;4;1;40\\033\\\\'; read x",
        ],
    );

    // A pane reports at once, but its marks go in the next poll.
    let hidden = |ws: &Workspace, pane| !ws.session(pane).unwrap().prompt_marks();
    h.wait_until("all three reports", |ws| {
        ws.agent_pane(osc7501).is_some()
            && ws.agent_pane(osc21337).is_some()
            && hidden(ws, osc7501)
            && hidden(ws, osc21337)
            && ws.activity().iter().any(|entry| entry.pane == progress)
    });

    let marks_of = |ws: &Workspace, pane: PaneId| {
        let mut frame = Frame::default();
        ws.session(pane).unwrap().fill_frame(&mut frame).unwrap();
        prompt_mark_overlays(&frame)
    };
    assert_eq!(marks_of(&h.ws, osc7501), []);
    assert_eq!(marks_of(&h.ws, osc21337), []);
    assert_eq!(marks_of(&h.ws, progress), [(0, Some(true))]);

    // End the OSC 7501 report with a prompt mark: prompt marks return.
    h.ws.session(osc7501).unwrap().write(b"\n");
    h.wait_until("the end of the report", |ws| {
        ws.agent_pane(osc7501).is_none() && ws.session(osc7501).unwrap().prompt_marks()
    });
    assert!(!marks_of(&h.ws, osc7501).is_empty());
}

/// Removing a program from `[sidebar] agent_programs`, or viewing a background pane whose
/// only agent signal was an OSC 7501 `done` report, restores its prompt marks.
#[test]
fn config_edit_and_viewing_done_report_restore_prompt_marks() {
    let dir = std::env::temp_dir().join(format!(
        "pytty-agent-prompt-marks-cfg-{}",
        std::process::id()
    ));
    let text = "[terminal]\ncommand = [\"/bin/sh\", \"-c\", \"printf '\\\\033]133;A\\\\033\\\\\\\\$ ok\\\\r\\\\n\\\\033]133;D;0\\\\033\\\\\\\\\\\\033]133;C\\\\033\\\\\\\\'; exec sleep 60\"]\n[sidebar]\nagent_programs = [\"sleep\"]\n";
    let mut h = Harness::with_config_file(&dir, text);
    let window = h.ws.open_window(None).unwrap();
    h.ws.set_window_focused(window, true);
    let pane = h.ws.focused_pane(window).unwrap();

    h.wait_until("sleep as an agent pane", |ws| {
        ws.agent_pane(pane).is_some() && ws.pane_reports_prompts(pane)
    });
    let mut frame = Frame::default();
    h.ws.session(pane).unwrap().fill_frame(&mut frame).unwrap();
    assert_eq!(prompt_mark_overlays(&frame), []);

    h.ws.set_config("sidebar.agent_programs", Vec::<String>::new())
        .unwrap();
    assert!(h.ws.session(pane).unwrap().prompt_marks());
    assert!(h.ws.session(pane).unwrap().fill_frame(&mut frame).unwrap());
    assert_eq!(prompt_mark_overlays(&frame), [(0, Some(true))]);

    // A background tab that reports `done` hides prompt marks until the user views it.
    let second = h.tab_with(
        pane,
        &[
            "/bin/sh",
            "-c",
            "printf '\\033]133;A\\033\\\\$ ok\\r\\n\\033]133;D;0\\033\\\\'; \
             read x; printf '\\033]7501;state=done:app=agy\\033\\\\'; read y",
        ],
    );
    h.wait_until("second pane prompt mark", |ws| {
        ws.pane_reports_prompts(second)
    });
    assert!(h.ws.focus_pane(pane));
    h.ws.session(second).unwrap().write(b"\n");
    h.wait_until("the done report in the background tab", |ws| {
        ws.agent_pane(second).is_some() && !ws.session(second).unwrap().prompt_marks()
    });
    let mut second_frame = Frame::default();
    h.ws.session(second)
        .unwrap()
        .fill_frame(&mut second_frame)
        .unwrap();
    assert_eq!(prompt_mark_overlays(&second_frame), []);

    assert!(h.ws.focus_pane(second));
    assert!(h.ws.agent_pane(second).is_none());
    assert!(h.ws.session(second).unwrap().prompt_marks());
    assert!(
        h.ws.session(second)
            .unwrap()
            .fill_frame(&mut second_frame)
            .unwrap()
    );
    assert_eq!(prompt_mark_overlays(&second_frame), [(0, Some(true))]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Repeated `FirstAgent` presses cycle through attention panes (`Blocked`, `Error`, `Done`)
/// in priority order and wrap around remaining attention panes, even when the sidebar uses
/// Grouped order (`Spaces`) and `This space` scope (`Space`).
#[test]
fn first_agent_cycles_through_attention_panes_and_wraps_around() {
    let mut h = Harness::new(|config| {
        config.sidebar.agents_sort = AgentsSort::Spaces;
        config.sidebar.agents_scope = AgentsScope::Space;
    });
    h.ws.set_shows_spaces(true);
    let window = h.ws.open_window(None).unwrap();
    h.ws.set_window_focused(window, true);
    let shell = h.ws.focused_pane(window).unwrap();
    let working = h.tab_printing(shell, "7501;state=working");
    assert!(h.ws.perform(Action::NewSpace, working).unwrap());
    let space2_shell = h.ws.focused_pane(window).unwrap();
    let err = h.tab_printing(space2_shell, "7501;state=error");
    let blocked1 = h.tab_printing(err, "7501;state=blocked:kind=question");
    let second_win = h.ws.open_window(None).unwrap();
    let blocked2 = h.tab_printing(
        h.ws.focused_pane(second_win).unwrap(),
        "7501;state=blocked:kind=permission",
    );
    h.wait_until("four reports", |ws| {
        [working, err, blocked1, blocked2]
            .iter()
            .all(|&pane| ws.agent_pane(pane).is_some())
    });
    // Start in space 1 on a non-agent pane; `blocked2` is newer than `blocked1` or in win 2,
    // both `Blocked` come before `Error`, and `working` is excluded from triage.
    assert!(h.ws.focus_pane(shell));
    h.ws.set_window_focused(second_win, false);
    h.ws.set_window_focused(window, true);
    h.ws.poll_events();

    let mut visited = Vec::new();
    let mut cur = shell;
    for _ in 0..3 {
        assert!(h.ws.perform(Action::FirstAgent, cur).unwrap());
        let events = h.ws.poll_events();
        if let Some(target_win) = events.iter().rev().find_map(|e| match e {
            WorkspaceEvent::ActivateWindow(w) => Some(*w),
            _ => None,
        }) {
            let other_win = if target_win == window {
                second_win
            } else {
                window
            };
            h.ws.set_window_focused(other_win, false);
            h.ws.set_window_focused(target_win, true);
            cur = h.ws.focused_pane(target_win).unwrap();
        } else {
            cur = h.ws.focused_pane(window).unwrap();
        }
        visited.push(cur);
    }
    // First two visits are the two Blocked panes; third is Error; Working is never visited.
    assert!(visited[..2].contains(&blocked1), "{visited:?}");
    assert!(visited[..2].contains(&blocked2), "{visited:?}");
    assert_eq!(visited[2], err, "{visited:?}");
    assert!(!visited.contains(&working));

    // Fourth press wraps around back to the first Blocked pane.
    assert!(h.ws.perform(Action::FirstAgent, cur).unwrap());
    let events = h.ws.poll_events();
    let wrapped_to = if let Some(target_win) = events.iter().rev().find_map(|e| match e {
        WorkspaceEvent::ActivateWindow(w) => Some(*w),
        _ => None,
    }) {
        h.ws.focused_pane(target_win).unwrap()
    } else {
        h.ws.focused_pane(window).unwrap()
    };
    assert_eq!(wrapped_to, visited[0]);
}

/// Visiting `Done` panes during a cycle marks them seen (`Done` -> `Idle`). Once the last
/// `Done` pane clears, the triage cycle stops (no-op) instead of falling back to `Working`.
/// Only after the cycle resets does a fresh cycle include `Working`/`Idle`/`Unknown` panes.
#[test]
fn first_agent_triage_stops_when_last_done_clears_and_fallback_requires_reset() {
    let mut h = Harness::new(|config| {
        config.sidebar.agents_sort = AgentsSort::Priority;
        config.sidebar.agent_programs.push("sh".into());
    });
    let window = h.ws.open_window(None).unwrap();
    h.ws.set_window_focused(window, false);
    let shell = h.ws.focused_pane(window).unwrap();
    let working = h.tab_printing(shell, "7501;state=working");
    let osc = |state: &str| format!("printf '\\033]7501;state={state}\\033\\\\'; read x; ");
    let script = [osc("working"), osc("done")].concat();
    let d1 = h.tab_with(working, &["/bin/sh", "-c", &script]);
    let d2 = h.tab_with(d1, &["/bin/sh", "-c", &script]);
    h.wait_until("agent panes ready", |ws| {
        [working, d1, d2].iter().all(|&p| {
            ws.agent_pane(p)
                .is_some_and(|a| a.name == "sh" && a.state == AgentPaneState::Working)
        })
    });
    // `d2` becomes Done after `d1`, so priority order is [d2, d1, working].
    h.next_report(d1, ProgramState::Done);
    h.next_report(d2, ProgramState::Done);
    assert!(h.ws.focus_pane(shell));
    h.ws.set_window_focused(window, true);
    h.ws.poll_events();

    // First press -> d2 (marked seen -> Idle).
    assert!(h.ws.perform(Action::FirstAgent, shell).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(d2));
    h.wait_until("d2 seen", |ws| {
        ws.pane_state(d2) == Some(AgentPaneState::Idle)
    });

    // Second press -> d1 (marked seen -> Idle).
    assert!(h.ws.perform(Action::FirstAgent, d2).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(d1));
    h.wait_until("d1 seen", |ws| {
        ws.pane_state(d1) == Some(AgentPaneState::Idle)
    });

    // Third press -> all attention panes cleared; triage cycle stops (no-op, does not jump to working).
    assert_eq!(
        h.ws.action_info(Action::FirstAgent, d1).unavailable,
        Some(Unavailable::NoAgentPane)
    );
    assert!(!h.ws.perform(Action::FirstAgent, d1).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(d1));

    // Modifier key or key release does NOT reset the cycle.
    let shift = KeyEvent::press(KeyCode::ShiftLeft, Mods::SHIFT);
    let _ = h.ws.key(d1, &shift).unwrap();
    let _ = h.ws.key(
        d1,
        &KeyEvent {
            action: pytty_core::KeyAction::Release,
            ..shift
        },
    );
    assert!(!h.ws.perform(Action::FirstAgent, d1).unwrap());

    // Typing a regular key resets the cycle; now a fresh cycle falls back to all agent panes.
    let _ =
        h.ws.key(d1, &KeyEvent::text(KeyCode::KeyA, Mods::empty(), "a"));
    assert!(h.ws.action_info(Action::FirstAgent, d1).enabled);
    assert!(h.ws.perform(Action::FirstAgent, d1).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(working));
    // Continues through Idle panes and wraps back to working.
    assert!(h.ws.perform(Action::FirstAgent, working).unwrap());
    let next = h.ws.focused_pane(window).unwrap();
    assert!(next == d2 || next == shell, "got {next:?}");
    // Another action resets the cycle back to the top (`working`).
    assert!(h.ws.perform(Action::IncreaseFontSize, next).unwrap());
    assert!(h.ws.perform(Action::FirstAgent, next).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(working));
}

/// A pane that becomes `Blocked` mid-cycle (even after all previous `Done` panes cleared)
/// automatically becomes the next target, and closing a visited pane does not break the cycle.
#[test]
fn first_agent_picks_up_new_blocked_pane_mid_cycle_and_prunes_closed_panes() {
    let mut h = Harness::new(|config| config.sidebar.agents_sort = AgentsSort::Priority);
    let window = h.ws.open_window(None).unwrap();
    h.ws.set_window_focused(window, false);
    let shell = h.ws.focused_pane(window).unwrap();
    let done = h.tab_printing(shell, "7501;state=done");
    let osc = |state: &str| format!("printf '\\033]7501;state={state}\\033\\\\'; read x; ");
    let script = [osc("working"), osc("blocked:kind=question")].concat();
    let becomes_blocked = h.tab_with(done, &["/bin/sh", "-c", &script]);
    h.wait_until("two reports", |ws| {
        ws.pane_state(done) == Some(AgentPaneState::Done)
            && ws.pane_state(becomes_blocked) == Some(AgentPaneState::Working)
    });
    assert!(h.ws.focus_pane(shell));
    h.ws.set_window_focused(window, true);
    h.ws.poll_events();

    // Visit the sole Done pane; cycle stops once it clears.
    assert!(h.ws.perform(Action::FirstAgent, shell).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(done));
    h.ws.poll_events();
    assert!(!h.ws.perform(Action::FirstAgent, done).unwrap());

    // Now the other pane becomes Blocked mid-cycle: next FirstAgent immediately jumps to it.
    h.next_report(becomes_blocked, ProgramState::Blocked);
    assert!(h.ws.perform(Action::FirstAgent, done).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(becomes_blocked));

    // Closing the previously visited pane and polling does not break anything.
    h.ws.close_pane(done);
    h.ws.poll_events();
    assert!(!h.ws.perform(Action::FirstAgent, becomes_blocked).unwrap());
}

/// Reset hooks: mouse press, paste, window blur, and focus_pane reset the cycle to the top.
#[test]
fn first_agent_cycle_resets_on_external_interruptions() {
    let mut h = Harness::new(|config| config.sidebar.agents_sort = AgentsSort::Priority);
    let window = h.ws.open_window(None).unwrap();
    h.ws.set_window_focused(window, true);
    let shell = h.ws.focused_pane(window).unwrap();
    let b1 = h.tab_printing(shell, "7501;state=blocked");
    let b2 = h.tab_printing(b1, "7501;state=blocked");
    let b3 = h.tab_printing(b2, "7501;state=blocked");
    h.wait_until("three blocked panes", |ws| {
        [b1, b2, b3]
            .iter()
            .all(|&p| ws.pane_state(p) == Some(AgentPaneState::Blocked))
    });
    let order = h.rows(window);
    assert_eq!(order.len(), 3);
    let (first, second, third) = (order[0], order[1], order[2]);

    // Mouse press resets cycle (without reset, next after second would be third).
    assert!(h.ws.focus_pane(shell));
    assert!(h.ws.perform(Action::FirstAgent, shell).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(first));
    assert!(h.ws.perform(Action::FirstAgent, first).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(second));
    h.ws.mouse(
        second,
        &pytty_core::MouseEvent {
            action: pytty_core::MouseAction::Press,
            button: Some(pytty_core::MouseButton::Left),
            mods: Mods::empty(),
            x: 5.0,
            y: 5.0,
        },
    )
    .unwrap();
    assert!(h.ws.perform(Action::FirstAgent, second).unwrap());
    assert_eq!(
        h.ws.focused_pane(window),
        Some(first),
        "mouse press reset cycle"
    );

    // Without reset, continuing from first after starting on second visits third.
    assert!(h.ws.perform(Action::FirstAgent, first).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(third));

    // Paste resets cycle back to first.
    h.ws.paste(third, "hi").unwrap();
    assert!(h.ws.perform(Action::FirstAgent, third).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(first), "paste reset cycle");

    // Window blur resets cycle back to first.
    assert!(h.ws.focus_pane(shell));
    assert!(h.ws.perform(Action::FirstAgent, shell).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(first));
    assert!(h.ws.perform(Action::FirstAgent, first).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(second));
    h.ws.set_window_focused(window, false);
    h.ws.set_window_focused(window, true);
    assert!(h.ws.perform(Action::FirstAgent, second).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(first), "blur reset cycle");
}

/// Cycling with `FirstAgent` keeps the priority list order stable: `Blocked`, `Error`, and
/// `Working` rows do not jump to row 0, and a `Done` row whose result is seen stays in its
/// original `Done` slot (below `Blocked`/`Error`, above older `Done` and `Working`).
#[test]
fn first_agent_cycle_keeps_priority_order_stable() {
    let mut h = Harness::new(|config| {
        config.sidebar.agents_sort = AgentsSort::Priority;
        config.sidebar.agent_programs.push("sh".into());
    });
    let window = h.ws.open_window(None).unwrap();
    let quiet = h.ws.focused_pane(window).unwrap();
    h.ws.set_window_focused(window, false);

    let working = h.tab_printing(quiet, "7501;state=working");
    let osc = |state: &str| format!("printf '\\033]7501;state={state}\\033\\\\'; read x; ");
    let done_script = [osc("working"), osc("done"), osc("working")].concat();
    let d1 = h.tab_with(working, &["/bin/sh", "-c", &done_script]);
    let d2 = h.tab_with(d1, &["/bin/sh", "-c", &done_script]);
    let b1 = h.tab_printing(d2, "7501;state=blocked");
    let b2 = h.tab_printing(b1, "7501;state=blocked");
    h.wait_until("initial reports", |ws| {
        [working, d1, d2].iter().all(|&p| {
            ws.agent_pane(p)
                .is_some_and(|a| a.name == "sh" && a.state == AgentPaneState::Working)
        }) && [b1, b2]
            .iter()
            .all(|&p| ws.pane_state(p) == Some(AgentPaneState::Blocked))
    });
    h.next_report(d1, ProgramState::Done);
    h.next_report(d2, ProgramState::Done);
    assert!(h.ws.focus_pane(quiet));
    h.ws.set_window_focused(window, true);
    h.ws.poll_events();

    let initial: Vec<_> = h.rows(window)[..5].to_vec();
    let [first_b, second_b] = [initial[0], initial[1]];
    assert!(
        [b1, b2].contains(&first_b) && [b1, b2].contains(&second_b) && first_b != second_b,
        "two blocked panes come first: {initial:?}"
    );
    assert_eq!(initial[2..5], [d2, d1, working]);

    // Cycling between the two Blocked panes moves focus without swapping rows.
    assert!(h.ws.perform(Action::FirstAgent, quiet).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(first_b));
    assert_eq!(
        h.rows(window)[..5],
        initial,
        "focusing first blocked keeps order"
    );

    assert!(h.ws.perform(Action::FirstAgent, first_b).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(second_b));
    assert_eq!(
        h.rows(window)[..5],
        initial,
        "focusing second blocked keeps order"
    );

    // Next press visits d2 (Done -> Idle): it holds its Done slot below Blocked and above d1.
    assert!(h.ws.perform(Action::FirstAgent, second_b).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(d2));
    h.wait_until("d2 result seen", |ws| {
        ws.pane_state(d2) == Some(AgentPaneState::Idle)
    });
    assert_eq!(
        h.rows(window)[..5],
        initial,
        "seen Done pane holds its Done slot without jumping above Blocked"
    );

    // Next press visits d1 (Done -> Idle): d2 is released to Idle (below working), d1 holds.
    assert!(h.ws.perform(Action::FirstAgent, d2).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(d1));
    h.wait_until("d1 result seen", |ws| {
        ws.pane_state(d1) == Some(AgentPaneState::Idle)
    });
    assert_eq!(
        h.rows(window)[..4],
        [first_b, second_b, d1, working],
        "d2 dropped to Idle while d1 holds below Blocked"
    );

    // Wrapping back to first_b releases d1 too without reordering the Blocked rows.
    assert!(h.ws.perform(Action::FirstAgent, d1).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(first_b));
    assert_eq!(
        h.rows(window)[..3],
        [first_b, second_b, working],
        "wrapping back to Blocked releases d1 and keeps Blocked order"
    );
}

/// Fallback cycling when no pane needs attention keeps the priority list order stable, and a
/// pane that finishes in focus stays below any `Blocked` pane instead of jumping to row 0.
#[test]
fn fallback_cycle_keeps_order_and_in_focus_done_stays_below_blocked() {
    let mut h = Harness::new(|config| {
        config.sidebar.agents_sort = AgentsSort::Priority;
        config.sidebar.agent_programs.push("sh".into());
    });
    let window = h.ws.open_window(None).unwrap();
    let quiet = h.ws.focused_pane(window).unwrap();
    h.ws.set_window_focused(window, true);
    let w1 = h.tab_printing(quiet, "7501;state=working");
    h.wait_for_report(w1, ProgramState::Working);
    let osc = |state: &str| format!("printf '\\033]7501;state={state}\\033\\\\'; read x; ");
    let script = [osc("working"), osc("done")].concat();
    let w2 = h.tab_with(w1, &["/bin/sh", "-c", &script]);
    h.wait_for_report(w2, ProgramState::Working);
    assert_eq!(h.rows(window)[..2], [w2, w1], "the newest work first");

    // Fallback cycling between Working panes does not shuffle rows.
    assert!(h.ws.focus_pane(quiet));
    assert!(h.ws.perform(Action::FirstAgent, quiet).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(w2));
    assert_eq!(h.rows(window)[..2], [w2, w1], "first working keeps order");
    assert!(h.ws.perform(Action::FirstAgent, w2).unwrap());
    assert_eq!(h.ws.focused_pane(window), Some(w1));
    assert_eq!(h.rows(window)[..2], [w2, w1], "second working keeps order");

    // Add a Blocked pane, return focus to w2, and let w2 finish in view.
    let blocked = h.tab_printing(w2, "7501;state=blocked");
    h.wait_until("blocked pane", |ws| {
        ws.pane_state(blocked) == Some(AgentPaneState::Blocked)
    });
    assert!(h.ws.focus_pane(w2));
    h.next_report(w2, ProgramState::Done);
    let expected = [blocked, w2, w1];
    let why = "in-focus finished pane stays below Blocked and above Working";
    assert_eq!(h.rows(window)[..3], expected, "{why}");
    h.ws.scroll(w2, 1.0).unwrap();
    h.wait_until("w2 seen in view", |ws| {
        ws.pane_state(w2) == Some(AgentPaneState::Idle)
    });
    assert_eq!(
        h.rows(window)[..3],
        expected,
        "{why}, also after it is seen"
    );
}
