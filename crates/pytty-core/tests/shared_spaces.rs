//! Two pyttys that show the same machine have the same spaces and tabs. Against a real
//! `tyttyy serve` with documents, given by `PYTTY_TEST_TYTTYY_SERVE` (as for `servers.rs`).
//! Skipped without it.
#![cfg(unix)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use pytty_core::{
    Action, Config, Direction, HostConfig, LayoutNodeKind, Notify, PaneId, SpawnOptions, WindowId,
    Workspace,
};
use pytty_pty::tyttyy::TyttyyConnection;

const HOST: &str = "machine";
const LIMIT: Duration = Duration::from_secs(10);

fn transport(state: &std::path::Path) -> Option<Vec<String>> {
    let Ok(command) = std::env::var("PYTTY_TEST_TYTTYY_SERVE") else {
        eprintln!("skipping: no PYTTY_TEST_TYTTYY_SERVE");
        return None;
    };
    // A machine of its own for each test.
    let state = format!("TYTTYY_STATE_DIR={}", state.display());
    let command = command.split_whitespace().map(str::to_owned);
    Some(
        ["env".to_owned(), state]
            .into_iter()
            .chain(command)
            .collect(),
    )
}

struct Machine {
    dir: std::path::PathBuf,
    transport: Vec<String>,
}

impl Machine {
    fn new(name: &str) -> Option<Self> {
        let dir = std::env::temp_dir().join(format!("pytty-shared-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let transport = transport(&dir)?;
        Some(Self { dir, transport })
    }

    fn sessions(&self) -> usize {
        let conn = TyttyyConnection::connect("look", self.transport.clone()).unwrap();
        let sessions = conn.sessions().unwrap().into_iter();
        let running = sessions.filter(|s| s.state == pytty_core::SessionLifecycle::Running);
        running.count()
    }

    /// All programs end, and nothing knows them any more.
    fn end_all(&self) {
        let conn = TyttyyConnection::connect("cleanup", self.transport.clone()).unwrap();
        let deadline = Instant::now() + LIMIT;
        while let Ok(sessions) = conn.sessions()
            && !sessions.is_empty()
            && Instant::now() < deadline
        {
            for session in sessions {
                let _ = conn.kill(&session.id, 9);
                let _ = conn.forget(&session.id);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        self.end_all();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct App {
    ws: Workspace,
    window: WindowId,
    /// The machine, as this pytty calls it.
    host: Option<&'static str>,
}

impl App {
    fn config(machine: &Machine) -> Workspace {
        let mut config = Config::default();
        config.hosts.push(HostConfig {
            name: HOST.to_owned(),
            transport: Some(machine.transport.clone()),
            ..HostConfig::default()
        });
        let (mut ws, _) = Workspace::new(config, Arc::new(|_: Notify| {}));
        ws.set_shows_spaces(true);
        ws.set_shows_machines(true);
        ws
    }

    /// A pytty whose first tab is a new terminal of the machine.
    fn new(machine: &Machine) -> Self {
        let mut ws = Self::config(machine);
        let spawn = SpawnOptions {
            host: Some(HOST.to_owned()),
            ..SpawnOptions::default()
        };
        let window = ws.open_window_with(None, &spawn).unwrap();
        let host = Some(HOST);
        Self { ws, window, host }
    }

    fn pane(&self) -> PaneId {
        self.ws.focused_pane(self.window).unwrap()
    }

    fn act(&mut self, action: Action) {
        let pane = self.pane();
        self.ws.perform(action, pane).unwrap();
    }

    /// The spaces of the machine: the name of each one, and the sessions of its tabs. Panes in
    /// one tab have `+` between them.
    fn spaces(&self) -> Vec<(Option<String>, Vec<String>)> {
        let session = |pane: PaneId| {
            let session = self.ws.session(pane)?;
            Some(session.tyttyy_running_identity()?.1)
        };
        let spaces = self.ws.spaces(self.window).unwrap().spaces.into_iter();
        spaces
            .filter(|space| space.machine.as_deref() == self.host)
            .map(|space| {
                let tabs = space.tabs.iter().map(|tab| {
                    let panes = tab.nodes.iter().filter_map(|node| match node.kind {
                        LayoutNodeKind::Pane(id) => Some(id),
                        LayoutNodeKind::Split { .. } => None,
                    });
                    let sessions: Vec<_> = panes
                        .map(|p| session(p).unwrap_or_else(|| "?".into()))
                        .collect();
                    sessions.join("+")
                });
                (space.custom_name.clone(), tabs.collect())
            })
            .collect()
    }

    /// Close the tab with the focus of the space `name`, or of the space on screen.
    fn close_tab(&mut self, name: Option<&str>) {
        let pane = match name {
            None => self.pane(),
            Some(name) => {
                let spaces = self.ws.spaces(self.window).unwrap().spaces;
                let space = spaces
                    .iter()
                    .find(|s| s.custom_name.as_deref() == Some(name));
                space.unwrap().tabs[0].focused
            }
        };
        self.ws.perform(Action::CloseTab, pane).unwrap();
    }
}

#[track_caller]
fn wait(apps: &mut [&mut App], what: &str, done: impl Fn(&[&mut App]) -> bool) {
    let deadline = Instant::now() + LIMIT;
    loop {
        for app in apps.iter_mut() {
            app.ws.poll_events();
        }
        if done(apps) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{what}: {:#?}",
            apps.iter().map(|app| app.spaces()).collect::<Vec<_>>()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Time for the writes and reads that are on their way.
fn settle(apps: &mut [&mut App]) {
    for _ in 0..50 {
        for app in apps.iter_mut() {
            app.ws.poll_events();
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn same(apps: &[&mut App]) -> bool {
    let first = apps[0].spaces();
    apps[1..].iter().all(|app| app.spaces() == first)
}

fn tabs(app: &App) -> usize {
    app.spaces().iter().map(|(_, tabs)| tabs.len()).sum()
}

#[test]
fn what_one_pytty_does_shows_in_the_other() {
    let Some(machine) = Machine::new("both") else {
        return;
    };
    let (mut one, mut two) = (App::new(&machine), App::new(&machine));
    wait(
        &mut [&mut one, &mut two],
        "each gets the tab of the other",
        |apps| same(apps) && tabs(apps[0]) == 2,
    );

    one.act(Action::NewTab);
    one.act(Action::Split(Direction::Right));
    wait(&mut [&mut one, &mut two], "a split tab", |apps| {
        same(apps)
            && tabs(apps[0]) == 3
            && apps[1]
                .spaces()
                .iter()
                .any(|(_, t)| t.iter().any(|t| t.contains('+')))
    });

    // A space with a name, and a tab that moves there.
    let pane = two.pane();
    let spawn = SpawnOptions::default();
    let opened = two
        .ws
        .new_space(pane, &spawn, Some("later".into()))
        .unwrap()
        .unwrap();
    let tab = two.ws.tab_showing(pane).unwrap();
    assert!(two.ws.move_tab_to_space(tab, opened.space));
    wait(&mut [&mut one, &mut two], "a space", |apps| {
        let spaces = apps[0].spaces();
        let later = spaces
            .iter()
            .find(|(name, _)| name.as_deref() == Some("later"));
        same(apps) && later.is_some_and(|(_, tabs)| tabs.len() == 2)
    });

    // Changes of both at the same time.
    let space = two.ws.space_showing(two.pane()).unwrap();
    assert!(two.ws.rename_space(space, Some("soon".into())));
    one.act(Action::NewTab);
    wait(&mut [&mut one, &mut two], "a name and a tab", |apps| {
        let spaces = apps[0].spaces();
        same(apps) && tabs(apps[0]) == 5 && spaces.iter().any(|(n, _)| n.as_deref() == Some("soon"))
    });
    assert_eq!(machine.sessions(), 6);

    // The program of a closed tab ends one time, by the pytty that closed it.
    two.close_tab(None);
    wait(&mut [&mut one, &mut two], "a tab closes", |apps| {
        same(apps) && tabs(apps[0]) == 4
    });
    assert!(machine.sessions() >= 5);
}

#[test]
fn a_pytty_that_was_away_gets_the_changes_and_brings_its_own() {
    let Some(machine) = Machine::new("away") else {
        return;
    };
    let state = machine.dir.with_extension("state");
    let mut one = App::new(&machine);
    let space = one.ws.space_showing(one.pane()).unwrap();
    one.ws.rename_space(space, Some("work".into()));
    one.act(Action::NewTab);
    one.act(Action::NewTab);
    let mut two = App::new(&machine);
    wait(&mut [&mut one, &mut two], "both have all", |apps| {
        same(apps) && tabs(apps[0]) == 4
    });
    settle(&mut [&mut one, &mut two]);
    // The first one quits. The other one closes a tab and opens one.
    one.ws.save_session(&state, false).unwrap();
    drop(one);
    let old = two.spaces();
    two.close_tab(Some("work"));
    two.act(Action::NewTab);
    wait(&mut [&mut two], "the change is there", |apps| {
        tabs(apps[0]) == 4
    });
    settle(&mut [&mut two]);

    let away = two.spaces();
    let mut ws = App::config(&machine);
    let window = ws.restore_session(&state).unwrap()[0];
    let mut one = App {
        ws,
        window,
        host: Some(HOST),
    };
    let back = one.spaces();
    assert_ne!(back, two.spaces());
    wait(&mut [&mut one, &mut two], "the first one is back", same);
    assert_eq!(
        tabs(&one),
        4,
        "{old:?}\n{away:?}\n{back:?}\n{:?}",
        one.spaces()
    );
    assert_ne!(one.spaces(), old);
    let _ = std::fs::remove_dir_all(state);
}

/// The pytty of the machine itself opens its tabs again. The others wait for them.
#[test]
fn tabs_stay_after_a_restart_of_the_machine() {
    let Some(machine) = Machine::new("restart") else {
        return;
    };
    // The only test with a local `tyttyy`: the transports of the others have their own state.
    unsafe {
        std::env::set_var("PYTTY_TYTTYY", &machine.transport[2]);
        std::env::set_var("TYTTYY_STATE_DIR", &machine.dir);
    }
    let own = || {
        let (mut ws, _) = Workspace::new(Config::default(), Arc::new(|_: Notify| {}));
        ws.set_shows_spaces(true);
        ws.enable_local_tyttyy();
        ws
    };
    let (first, second) = (
        machine.dir.with_extension("1"),
        machine.dir.with_extension("2"),
    );
    let mut ws = own();
    let window = ws.open_window(None).unwrap();
    let mut one = App {
        ws,
        window,
        host: None,
    };
    let space = one.ws.space_showing(one.pane()).unwrap();
    one.ws.rename_space(space, Some("work".into()));
    one.act(Action::NewTab);
    one.act(Action::Split(Direction::Right));
    let mut two = App::new(&machine);
    wait(&mut [&mut one, &mut two], "both have all", |apps| {
        same(apps) && tabs(apps[0]) == 3
    });
    let old = one.spaces();
    one.ws.save_session(&first, false).unwrap();
    two.ws.save_session(&second, false).unwrap();
    drop((one, two));
    machine.end_all();

    // Clients that come before it, one with the old tabs and one that never saw them.
    let mut ws = App::config(&machine);
    let window = ws.restore_session(&second).unwrap()[0];
    let mut two = App {
        ws,
        window,
        host: Some(HOST),
    };
    let mut other = App::new(&machine);
    settle(&mut [&mut two, &mut other]);
    let mut ws = own();
    let window = ws.restore_session(&first).unwrap()[0];
    let mut one = App {
        ws,
        window,
        host: None,
    };
    wait(
        &mut [&mut one, &mut two, &mut other],
        "all are back",
        |apps| same(apps) && tabs(apps[0]) >= 4,
    );
    let shape = |spaces: &[(Option<String>, Vec<String>)]| -> Vec<(Option<String>, Vec<usize>)> {
        let panes = |tabs: &Vec<String>| tabs.iter().map(|tab| tab.split('+').count()).collect();
        spaces
            .iter()
            .map(|(name, tabs)| (name.clone(), panes(tabs)))
            .collect()
    };
    let now = one.spaces();
    assert!(
        shape(&old).iter().all(|space| shape(&now).contains(space)),
        "{old:?} {now:?}"
    );
    // No program that no tab shows.
    let shown: usize = shape(&now).iter().flat_map(|(_, tabs)| tabs).sum();
    let deadline = Instant::now() + LIMIT;
    while machine.sessions() != shown {
        assert!(Instant::now() < deadline, "{} programs", machine.sessions());
        std::thread::sleep(Duration::from_millis(100));
    }
    for dir in [first, second] {
        let _ = std::fs::remove_dir_all(dir);
    }
}
