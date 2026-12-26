//! Several pyttys in one process, each with its own state directory and port, on machines that
//! are real `tyttyy serve` processes with state directories of their own. Skipped without a
//! `tyttyy` (`PYTTY_TYTTYY`).

use std::io;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::*;
use crate::action::{Action, Direction};
use crate::cluster::Gate;
use crate::config::{Config, HostConfig};

const LONG: Duration = Duration::from_secs(20);
const SOON: Duration = Duration::from_secs(1);

/// The tailnet of a test, with a switch for each member.
struct Net {
    up: Arc<AtomicBool>,
}

impl Net {
    fn check(&self) -> io::Result<()> {
        match self.up.load(Ordering::Relaxed) {
            true => Ok(()),
            false => Err(io::ErrorKind::NetworkUnreachable.into()),
        }
    }
}

impl Gate for Net {
    fn admit(&self, stream: &TcpStream, _: &str) -> io::Result<SocketAddr> {
        self.check()?;
        stream.peer_addr()
    }
    fn trusts(&self, _: SocketAddr, _: &str) -> io::Result<()> {
        self.check()
    }
    fn has_servers_at(&self, address: std::net::IpAddr) -> bool {
        address.is_loopback()
    }
    fn login(&self) -> io::Result<String> {
        Ok("me".to_owned())
    }
    fn address(&self) -> Option<String> {
        None
    }
}

/// A computer: its `tyttyy`, the state directory of its pytty and its port.
struct Machine {
    name: &'static str,
    dir: PathBuf,
    port: u16,
    up: Arc<AtomicBool>,
}

struct World {
    dir: PathBuf,
    machines: Vec<Machine>,
    _turn: parking_lot::MutexGuard<'static, ()>,
}

/// Each world has tens of processes and threads: not too many at the same time.
static TURNS: [Mutex<()>; 4] = [const { Mutex::new(()) }; 4];

static COUNT: AtomicUsize = AtomicUsize::new(0);

impl World {
    fn new(names: &[&'static str]) -> Option<Self> {
        let Some(program) = Workspace::find_tyttyy() else {
            eprintln!("skipping: no tyttyy");
            return None;
        };
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from(format!("/tmp/pytty-c{}-{count}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let machines = names.iter().map(|&name| {
            let dir = dir.join(name);
            std::fs::create_dir_all(dir.join("t")).unwrap();
            // The transport to this machine. It does not work while the file `asleep` is there.
            let script = format!(
                "#!/bin/sh\ncd '{}' || exit 1\n[ -e asleep ] && [ -z \"$AWAKE\" ] && exit 1\necho $$ >> pids\n\
                 TYTTYY_STATE_DIR=$PWD/t exec '{}' serve\n",
                dir.display(),
                program.display()
            );
            let file = dir.join("serve");
            std::fs::write(&file, script).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            Machine {
                name,
                dir,
                port: listener.local_addr().unwrap().port(),
                up: Arc::new(AtomicBool::new(true)),
            }
        });
        let machines = machines.collect();
        Some(Self {
            dir,
            machines,
            _turn: TURNS[count % TURNS.len()].lock(),
        })
    }

    fn machine(&self, name: &str) -> &Machine {
        self.machines.iter().find(|m| m.name == name).unwrap()
    }

    fn config(&self, name: &str, peers: &[&str]) -> Config {
        let mut config = Config::default();
        for machine in self.machines.iter().filter(|machine| machine.name != name) {
            config.hosts.push(HostConfig {
                name: machine.name.to_owned(),
                transport: Some(machine.transport()),
                ..HostConfig::default()
            });
        }
        config.terminal.command = ["/bin/sh", "-c", "cat"].map(str::to_owned).into();
        config.window.confirm_close = false;
        config.window.undo_close_seconds = 0;
        config.cluster.enabled = true;
        name.clone_into(&mut config.cluster.name);
        config.cluster.owner = "me".to_owned();
        let address = |name: &&str| format!("127.0.0.1:{}", self.machine(name).port);
        config.cluster.peers = peers.iter().map(address).collect();
        config
    }

    /// Start the pytty of a machine as a frontend does.
    fn start(&self, name: &'static str, peers: &[&str]) -> App {
        let mut app = self.start_waiting(name, peers);
        if app.ws.windows().is_empty() {
            app.ws.open_window(None).unwrap();
        }
        app
    }

    /// Without a window of its own.
    fn start_waiting(&self, name: &'static str, peers: &[&str]) -> App {
        self.start_with(name, self.config(name, peers))
    }

    fn start_with(&self, name: &'static str, config: Config) -> App {
        let machine = self.machine(name);
        let (mut ws, _) = Workspace::new(config, Arc::new(|_| ()));
        ws.enable_local_tyttyy();
        ws.processes.local_tyttyy_program = Some(machine.dir.join("serve"));
        ws.set_shows_spaces(true);
        ws.set_shows_machines(true);
        let address = SocketAddr::from(([127, 0, 0, 1], machine.port));
        ws.set_cluster_setup(ClusterSetup {
            listen: Some(address),
            gate: Arc::new(Net {
                up: machine.up.clone(),
            }),
            ..ClusterSetup::default()
        });
        ws.set_cluster_found(None, Some(address.to_string()), Vec::new());
        ws.restore_from(Some(&machine.dir)).unwrap();
        App {
            name,
            dir: machine.dir.clone(),
            ws,
        }
    }
}

impl Drop for World {
    fn drop(&mut self) {
        for machine in &self.machines {
            machine.wake();
            machine.end_programs();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Machine {
    fn transport(&self) -> Vec<String> {
        let script = self.dir.join("serve").display().to_string();
        vec!["/bin/sh".to_owned(), script]
    }

    fn connect(&self) -> Arc<TyttyyConnection> {
        TyttyyConnection::connect("look", self.transport()).unwrap()
    }

    fn running(&self) -> Vec<String> {
        let sessions = self.connect().sessions().unwrap().into_iter();
        let running = sessions.filter(|s| s.state == SessionLifecycle::Running);
        let mut ids: Vec<String> = running.map(|s| format!("{}/{}", self.name, s.id)).collect();
        ids.sort();
        ids
    }

    /// The lid closes: the connections to its sessions end, and none come.
    fn sleep(&self) {
        std::fs::write(self.dir.join("asleep"), "").unwrap();
        let pids = std::fs::read_to_string(self.dir.join("pids")).unwrap_or_default();
        for pid in pids.lines() {
            let command = std::fs::read(Path::new("/proc").join(pid).join("cmdline"));
            if command.is_ok_and(|c| String::from_utf8_lossy(&c).contains("serve")) {
                unsafe { libc::kill(pid.parse().unwrap(), libc::SIGKILL) };
            }
        }
        let _ = std::fs::remove_file(self.dir.join("pids"));
    }

    fn wake(&self) {
        let _ = std::fs::remove_file(self.dir.join("asleep"));
    }

    /// The computer starts again: no program is left.
    fn end_programs(&self) {
        let script = self.dir.join("serve").display().to_string();
        let transport = ["/usr/bin/env", "AWAKE=1", &script].map(str::to_owned);
        let conn = TyttyyConnection::connect("end", transport.into()).unwrap();
        let start = Instant::now();
        while start.elapsed() < LONG {
            let sessions = conn.sessions().unwrap_or_default().into_iter();
            let running: Vec<_> = sessions
                .filter(|session| session.state == SessionLifecycle::Running)
                .collect();
            if running.is_empty() {
                break;
            }
            for session in running {
                let _ = conn.kill(&session.id, libc::SIGKILL);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

struct App {
    name: &'static str,
    dir: PathBuf,
    ws: Workspace,
}

impl App {
    fn window(&self) -> WindowId {
        self.ws.current_view().expect("a window")
    }

    fn pane(&self) -> PaneId {
        self.ws.focused_pane(self.window()).unwrap()
    }

    fn act(&mut self, action: Action) {
        let pane = self.pane();
        self.ws.perform(action, pane).unwrap();
        self.ws.poll_events();
    }

    /// The spaces as all members must see them: only the order of the machines is their own.
    fn all(&self) -> Spaces {
        let mut all = self.ws.shared.base.clone().unwrap_or_default();
        all.0.sort_by(|a, b| a.machine.cmp(&b.machine));
        all
    }

    /// The sessions of each tab, space by space.
    fn tabs(&self) -> Vec<Vec<String>> {
        let all = self.all();
        let of = |tab: &SharedTab| tab.sessions().map(str::to_owned).collect();
        all.tabs().map(of).collect()
    }

    fn sessions(&self) -> Vec<String> {
        let mut all = self.tabs().concat();
        all.sort();
        all
    }

    fn pane_of(&self, session: &str) -> PaneId {
        let mut panes = self.ws.panes.keys().copied();
        panes
            .find(|&pane| self.ws.running_ref(pane).as_deref() == Some(session))
            .unwrap_or_else(|| panic!("{} does not show {session}", self.name))
    }

    fn text(&self, session: &str) -> String {
        let session = self.ws.session(self.pane_of(session)).unwrap();
        session.text(true).unwrap_or_default()
    }

    fn quit(self) {
        self.ws.save_to(Some(&self.dir)).unwrap();
    }

    fn connected(&self) -> usize {
        let members = self.ws.cluster_members();
        members.iter().filter(|member| member.connected).count()
    }
}

fn wait(apps: &mut [&mut App], what: &str, limit: Duration, done: impl Fn(&[&mut App]) -> bool) {
    let start = Instant::now();
    loop {
        for app in apps.iter_mut() {
            app.ws.poll_events();
        }
        if done(apps) {
            return;
        }
        if start.elapsed() > limit {
            for app in apps.iter() {
                let (members, problem) = (app.ws.cluster_members(), app.ws.cluster_problem());
                eprintln!("{}: {members:?} {problem:?} {:?}", app.name, app.all());
                let node = app.ws.shared.node.as_ref().unwrap();
                let fates = node.with(|state, _| (state.sessions.clone(), State::default()));
                eprintln!("{} {fates:?}", node.id());
            }
            panic!("no {what} in {limit:?}");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// All show the same, and it stays so.
fn settle(apps: &mut [&mut App], what: &str, tabs: usize) {
    let same = |apps: &[&mut App]| {
        let first = apps[0].all();
        first.tabs().count() == tabs && apps.iter().all(|app| app.all() == first)
    };
    wait(apps, what, LONG, same);
    let until = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < until {
        for app in apps.iter_mut() {
            app.ws.poll_events();
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(same(apps), "{what} did not stay: {:#?}", apps[0].all());
}

#[test]
fn a_tab_opens_and_closes_for_both() {
    let Some(world) = World::new(&["x", "main"]) else {
        return;
    };
    let mut main = world.start("main", &[]);
    let mut x = world.start("x", &["main"]);
    settle(&mut [&mut x, &mut main], "first tabs of both", 2);
    let shown = main.pane();

    let old = x.sessions();
    x.act(Action::NewTab);
    x.ws.poll_events();
    let new = x.sessions().into_iter().find(|s| !old.contains(s)).unwrap();
    assert!(new.starts_with("x/"));
    wait(&mut [&mut x, &mut main], "tab in main", SOON, |apps| {
        apps[1].sessions().contains(&new)
    });
    assert_eq!(main.pane(), shown, "what is on the screen stays");

    // Both type in it.
    for (at, word) in ["from-x", "from-main"].into_iter().enumerate() {
        let app = if at == 0 { &x } else { &main };
        let session = app.ws.session(app.pane_of(&new)).unwrap();
        assert!(session.send_typed_bytes(format!("{word}\r").as_bytes()));
        wait(&mut [&mut x, &mut main], word, LONG, |apps| {
            apps.iter().all(|app| app.text(&new).contains(word))
        });
    }

    // x closes its tab, then main closes the last one of x.
    let pane = x.pane_of(&new);
    x.ws.close_pane(pane);
    wait(&mut [&mut x, &mut main], "close in main", SOON, |apps| {
        !apps[1].sessions().contains(&new)
    });
    settle(&mut [&mut x, &mut main], "the other tabs", 2);
    let left = x.sessions().into_iter().find(|s| s.starts_with("x/"));
    let left = left.unwrap();
    assert_eq!(world.machine("x").running(), std::slice::from_ref(&left));
    let pane = main.pane_of(&left);
    main.ws.close_pane(pane);
    settle(&mut [&mut x, &mut main], "one tab", 1);
    assert!(world.machine("x").running().is_empty());
}

#[test]
fn splits_names_and_the_order_are_the_same() {
    let Some(world) = World::new(&["x", "main"]) else {
        return;
    };
    let mut main = world.start("main", &[]);
    let mut x = world.start("x", &["main"]);
    settle(&mut [&mut x, &mut main], "first tabs", 2);
    x.act(Action::NewTab);
    x.act(Action::Split(Direction::Right));
    let (window, pane) = (x.window(), x.pane());
    let tab = x.ws.snapshot(window).unwrap().tabs[1].id;
    x.ws.set_tab_title(tab, Some("build".to_owned()));
    let space = x.ws.space_showing(pane).unwrap();
    x.ws.rename_space(space, Some("work".to_owned()));
    x.ws.move_tab_to(tab, Some(window), 0);
    settle(&mut [&mut x, &mut main], "the split tab", 3);
    let all = main.all();
    let work = all.0.iter().find(|s| s.name.as_deref() == Some("work"));
    let work = work.expect("the space");
    assert_eq!(work.machine, "x");
    assert_eq!(work.tabs[0].title.as_deref(), Some("build"));
    assert_eq!(work.tabs[0].sessions().count(), 2);

    // The divider, dragged on main.
    let split = main.ws.windows[0]
        .layout
        .all_tabs()
        .find_map(|tab| match tab.root() {
            Tree::Split { id, .. } => Some(*id),
            Tree::Pane(_) => None,
        });
    assert!(main.ws.set_split_ratio(split.unwrap(), 0.7));
    settle(&mut [&mut x, &mut main], "the divider", 3);
    let share = |app: &App| {
        app.all().tabs().find_map(|tab| match tab.nodes[0] {
            SharedNode::Split { share, .. } => Some(share),
            SharedNode::Session { .. } => None,
        })
    };
    assert_eq!((share(&x), share(&main)), (Some(700), Some(700)));

    // One pane of the split closes.
    let gone = main.ws.panes.keys().copied().find(|&pane| {
        let tab = &main
            .all()
            .0
            .iter()
            .flat_map(|s| s.tabs.clone())
            .find(|t| t.nodes.len() > 1);
        let session = main.ws.running_ref(pane);
        session.is_some_and(|s| tab.as_ref().unwrap().sessions().any(|t| t == s))
    });
    main.ws.close_pane(gone.unwrap());
    settle(&mut [&mut x, &mut main], "a tab with one pane", 3);
    assert_eq!(x.sessions().len(), 3);
    assert_eq!(world.machine("x").running().len(), 2);
}

/// Both change the tabs while they do not see each other, first with the network away, then
/// with one of them not running.
#[test]
fn both_change_without_each_other() {
    let Some(world) = World::new(&["x", "main"]) else {
        return;
    };
    let mut main = world.start("main", &[]);
    let mut x = world.start("x", &["main"]);
    x.act(Action::NewTab);
    settle(&mut [&mut x, &mut main], "three tabs", 3);
    for machine in &world.machines {
        machine.up.store(false, Ordering::Relaxed);
    }
    for app in [&x, &main] {
        app.ws.shared.node.as_ref().unwrap().cut();
    }
    x.act(Action::NewTab);
    let closed = main
        .sessions()
        .into_iter()
        .find(|s| s.starts_with("x/"))
        .unwrap();
    let pane = main.pane_of(&closed);
    main.ws.close_pane(pane);
    main.act(Action::NewTab);
    wait(&mut [&mut x, &mut main], "own changes", LONG, |apps| {
        let tabs = apps.iter().all(|app| app.tabs().len() == 3);
        tabs && apps.iter().all(|app| app.connected() == 0)
    });
    for machine in &world.machines {
        machine.up.store(true, Ordering::Relaxed);
    }
    settle(&mut [&mut x, &mut main], "the tabs of both", 4);
    assert!(!x.sessions().contains(&closed));

    // main is away.
    let before = main.sessions();
    main.quit();
    let pane = x.pane_of(before.iter().find(|s| s.starts_with("main/")).unwrap());
    x.ws.close_pane(pane);
    x.act(Action::NewTab);
    x.act(Action::NewTab);
    wait(&mut [&mut x], "five tabs", LONG, |apps| {
        apps[0].tabs().len() == 5
    });
    let mut main = world.start("main", &[]);
    settle(&mut [&mut x, &mut main], "the changes of x", 5);
    assert_eq!(world.machine("main").running().len(), 1);
}

#[test]
fn each_can_start_again() {
    let Some(world) = World::new(&["x", "main"]) else {
        return;
    };
    let mut main = world.start("main", &[]);
    let mut x = world.start("x", &["main"]);
    x.act(Action::NewTab);
    x.act(Action::Split(Direction::Down));
    settle(&mut [&mut x, &mut main], "three tabs", 3);
    let all = x.all();
    x.quit();
    let mut x = world.start("x", &["main"]);
    settle(&mut [&mut x, &mut main], "the same after x", 3);
    assert_eq!(x.all(), all);
    main.quit();
    let mut main = world.start("main", &[]);
    settle(&mut [&mut x, &mut main], "the same after main", 3);
    assert_eq!(x.all(), all);

    // Both, and not at the same time.
    x.quit();
    main.quit();
    let mut x = world.start("x", &["main"]);
    wait(&mut [&mut x], "all tabs from the disk", LONG, |apps| {
        apps[0].all() == all
    });
    let mut main = world.start("main", &[]);
    settle(&mut [&mut x, &mut main], "the same after both", 3);
    assert_eq!(x.all(), all);
    let running = |name| world.machine(name).running().len();
    assert_eq!((running("x"), running("main")), (3, 1));
}

/// The lid of x closes. Its tabs stay on main, also after a restart, and what main closes ends
/// when x is back.
#[test]
fn a_machine_that_sleeps_loses_nothing() {
    let Some(world) = World::new(&["x", "main"]) else {
        return;
    };
    let mut main = world.start("main", &[]);
    let mut x = world.start("x", &["main"]);
    x.act(Action::NewTab);
    settle(&mut [&mut x, &mut main], "three tabs", 3);
    let old = world.machine("x").running();
    let asleep = world.machine("x");
    asleep.up.store(false, Ordering::Relaxed);
    x.ws.shared.node.as_ref().unwrap().cut();
    asleep.sleep();
    settle(&mut [&mut main], "the tabs of x", 3);
    main.quit();
    let mut main = world.start("main", &[]);
    settle(&mut [&mut main], "the tabs of x after a restart", 3);

    let pane = main.pane_of(&old[0]);
    main.ws.close_pane(pane);
    settle(&mut [&mut main], "two tabs", 2);

    asleep.wake();
    asleep.up.store(true, Ordering::Relaxed);
    settle(&mut [&mut x, &mut main], "two tabs on both", 2);
    wait(&mut [&mut x, &mut main], "end of the program", LONG, |_| {
        world.machine("x").running() == [old[1].clone()]
    });
}

#[test]
fn a_third_member_comes_through_the_second() {
    let Some(world) = World::new(&["x", "main", "third"]) else {
        return;
    };
    let mut main = world.start("main", &[]);
    let mut x = world.start("x", &["main"]);
    let mut third = world.start("third", &["main"]);
    let apps = &mut [&mut x, &mut main, &mut third];
    wait(apps, "three members", LONG, |apps| {
        apps.iter().all(|app| app.connected() == 2)
    });
    settle(apps, "three tabs", 3);
    assert_eq!(
        x.ws.member_transport("third"),
        Some(vec!["tcp".to_owned(), "127.0.0.1:9092".to_owned()])
    );
    main.quit();
    x.act(Action::NewTab);
    wait(
        &mut [&mut x, &mut third],
        "tab without main",
        SOON,
        |apps| apps[1].tabs().len() == 4,
    );
    let mut main = world.start("main", &[]);
    settle(&mut [&mut x, &mut main, &mut third], "four tabs", 4);
}

/// The panes of the last run ask for a machine before the cluster knows its address.
#[test]
fn an_early_connection_gets_the_address_of_the_member() {
    let Some(world) = World::new(&["x", "main"]) else {
        return;
    };
    let mut config = world.config("x", &["main"]);
    config.hosts.clear();
    let mut x = world.start_with("x", config);
    let stuck = ["/bin/sh", "-c", "exec sleep 1000"].map(str::to_owned);
    let conn = TyttyyConnection::connect_later("main", stuck.into()).unwrap();
    let hosts = &mut x.ws.processes.tyttyy_hosts;
    hosts.insert("main".to_owned(), conn.clone());
    let mut main = world.start("main", &[]);
    wait(&mut [&mut x, &mut main], "address of main", LONG, |_| {
        conn.transport() == ["tcp", "127.0.0.1:9092"]
    });
}

/// x starts again: its programs are gone. Its tabs come back with new ones, at the same places,
/// and not those that main closed.
#[test]
fn a_computer_starts_again() {
    let Some(world) = World::new(&["x", "main"]) else {
        return;
    };
    let mut main = world.start("main", &[]);
    let mut x = world.start("x", &["main"]);
    x.act(Action::NewTab);
    x.act(Action::Split(Direction::Down));
    x.act(Action::NewTab);
    settle(&mut [&mut x, &mut main], "four tabs", 4);
    let all = x.all();
    let own = all.0.iter().find(|space| space.machine == "x").unwrap();
    let closed = own.tabs[2].sessions().next().unwrap().to_owned();
    x.quit();
    world.machine("x").sleep();
    world.machine("x").end_programs();
    std::fs::remove_dir_all(world.machine("x").dir.join("t")).unwrap();
    settle(&mut [&mut main], "the tabs of x stay", 4);
    let pane = main.pane_of(&closed);
    main.ws.close_pane(pane);
    settle(&mut [&mut main], "three tabs", 3);

    world.machine("x").wake();
    let mut x = world.start("x", &["main"]);
    settle(&mut [&mut x, &mut main], "three tabs with new programs", 3);
    let now = x.all();
    let ids = |all: &Spaces| -> Vec<String> { all.tabs().map(|tab| tab.id.clone()).collect() };
    let mut before = ids(&all);
    before.retain(|id| *id != own.tabs[2].id);
    assert_eq!(ids(&now), before);
    let sizes: Vec<usize> = x.tabs().iter().map(Vec::len).collect();
    assert_eq!(sizes, [1, 1, 2]);
    assert_eq!(world.machine("x").running().len(), 3);
    assert!(
        x.sessions()
            .iter()
            .all(|s| s.starts_with("main/") || !all.sessions().any(|o| o == s))
    );
}

/// `tyttyy spawn`, or anything else: what runs has a tab, and one only.
#[test]
fn a_session_without_a_tab_gets_one() {
    let Some(world) = World::new(&["x", "main"]) else {
        return;
    };
    let mut main = world.start("main", &[]);
    let mut x = world.start("x", &["main"]);
    settle(&mut [&mut x, &mut main], "first tabs", 2);
    let conn = world.machine("x").connect();
    let command = ["/bin/sh".into(), "-c".into(), "cat".into()];
    let size = pytty_pty::PtySize::new(80, 24);
    let started = conn.spawn_and_attach(None, &command, None, &[], size, &[]);
    let id = started.unwrap().0;
    settle(&mut [&mut x, &mut main], "a tab for it", 3);
    assert!(x.sessions().contains(&format!("x/{id}")));

    // It started while no pytty ran.
    x.quit();
    main.quit();
    let started = conn.spawn_and_attach(None, &command, None, &[], size, &[]);
    let id = started.unwrap().0;
    let mut main = world.start("main", &[]);
    let mut x = world.start("x", &["main"]);
    settle(&mut [&mut x, &mut main], "a tab for the second", 4);
    assert!(main.sessions().contains(&format!("x/{id}")));
}

/// A phone or a server has no terminal of its own at first.
#[test]
fn a_member_without_a_window_waits_for_the_tabs() {
    let Some(world) = World::new(&["x", "phone"]) else {
        return;
    };
    let mut phone = world.start_waiting("phone", &["x"]);
    assert!(phone.ws.windows().is_empty());
    let mut x = world.start("x", &[]);
    let start = Instant::now();
    let opened = loop {
        x.ws.poll_events();
        let events = phone.ws.poll_events().into_iter();
        let mut opened = events.filter(|e| matches!(e, WorkspaceEvent::WindowOpened(_)));
        if let Some(event) = opened.next() {
            break event;
        }
        assert!(start.elapsed() < LONG, "no window");
        std::thread::sleep(Duration::from_millis(5));
    };
    let window = phone.ws.windows()[0];
    assert_eq!(opened, WorkspaceEvent::WindowOpened(window));
    settle(&mut [&mut x, &mut phone], "the tab of x", 1);

    // The user closes the window: the tabs go on, and the next window shows them.
    phone.ws.close_window(window);
    x.act(Action::NewTab);
    settle(&mut [&mut x, &mut phone], "two tabs", 2);
    assert!(phone.ws.windows().is_empty());
    let window = phone.ws.open_window(None).unwrap();
    assert_eq!(phone.ws.window(window).unwrap().layout.panes().len(), 2);
    settle(&mut [&mut x, &mut phone], "two tabs", 2);
    assert!(world.machine("phone").running().is_empty());
}

#[test]
fn undo_close_brings_the_tab_back_for_all() {
    let Some(world) = World::new(&["x", "main"]) else {
        return;
    };
    let mut main = world.start("main", &[]);
    let mut config = world.config("x", &["main"]);
    config.window.undo_close_seconds = 60;
    let mut x = world.start_with("x", config);
    x.ws.open_window(None).unwrap();
    x.act(Action::NewTab);
    settle(&mut [&mut x, &mut main], "three tabs", 3);
    let all = x.all();
    x.act(Action::CloseTab);
    settle(&mut [&mut x, &mut main], "two tabs", 2);
    assert!(x.ws.undo_close());
    settle(&mut [&mut x, &mut main], "three tabs again", 3);
    assert_eq!(x.all(), all);
    assert_eq!(world.machine("x").running().len(), 2);
}

/// The hotkey window is of one computer: no other member shows its terminals.
#[test]
fn the_hotkey_window_is_not_shared() {
    let Some(world) = World::new(&["x", "main"]) else {
        return;
    };
    let mut main = world.start("main", &[]);
    let mut x = world.start("x", &["main"]);
    x.ws.open_hotkey_window().unwrap();
    settle(&mut [&mut x, &mut main], "two tabs", 2);
    assert_eq!(world.machine("x").running().len(), 2);
}

/// The two had tabs before they knew each other, in more than one window.
#[test]
fn the_cluster_starts_with_the_tabs_of_all() {
    let Some(world) = World::new(&["x", "main"]) else {
        return;
    };
    let mut config = world.config("x", &["main"]);
    config.cluster.enabled = false;
    let mut x = world.start_with("x", config.clone());
    let first = x.ws.open_window(None).unwrap();
    x.ws.open_window(None).unwrap();
    assert!(x.ws.current_view().is_none());
    x.ws.poll_events();
    let mut main = world.start("main", &[]);

    // Turned on while pytty runs.
    config.cluster.enabled = true;
    x.ws.apply_config(Ok(config));
    settle(&mut [&mut x, &mut main], "three tabs", 3);
    assert_eq!(x.ws.window(first).unwrap().layout.panes().len(), 3);
    assert_eq!(world.machine("x").running().len(), 2);
}

#[test]
fn reported_pane_titles_sync_between_members() {
    let Some(world) = World::new(&["x", "main"]) else {
        return;
    };
    let mut main = world.start("main", &[]);
    let mut x = world.start("x", &["main"]);
    settle(&mut [&mut x, &mut main], "first tabs", 2);

    let x_ref = x
        .sessions()
        .into_iter()
        .find(|s| s.starts_with("x/"))
        .expect("x session");
    let x_pane = x.pane_of(&x_ref);
    let main_pane = main.pane_of(&x_ref);

    x.ws.set_pane_reported_title(x_pane, Some("A title of the agent".to_owned()))
        .unwrap();
    wait(
        &mut [&mut x, &mut main],
        "initial reported title on main",
        SOON,
        |apps| {
            let sess = apps[1].ws.session(main_pane);
            let reported = sess.and_then(|s| s.reported_title());
            // The tab is in a space of the other machine, and so not in the snapshot of the window.
            let title = sess.map(|s| s.title()).unwrap_or_default();
            reported.as_deref() == Some("A title of the agent")
                && title.contains("A title of the agent")
        },
    );

    x.ws.set_pane_reported_title(x_pane, Some("Updated agent title".to_owned()))
        .unwrap();
    wait(
        &mut [&mut x, &mut main],
        "updated reported title on main",
        SOON,
        |apps| {
            apps[1]
                .ws
                .session(main_pane)
                .and_then(|s| s.reported_title())
                .as_deref()
                == Some("Updated agent title")
        },
    );

    x.ws.set_pane_reported_title(x_pane, None).unwrap();
    wait(
        &mut [&mut x, &mut main],
        "cleared reported title on main",
        SOON,
        |apps| {
            apps[1]
                .ws
                .session(main_pane)
                .and_then(|s| s.reported_title())
                .is_none()
        },
    );
}

/// `tyttyy listen` of a machine without a pytty: each connection gets its `serve`.
fn listen(machine: &Machine) -> u16 {
    use std::os::fd::OwnedFd;
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let script = machine.dir.join("serve");
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let stream = OwnedFd::from(stream.unwrap());
            let output = stream.try_clone().unwrap();
            let serve = std::process::Command::new("/bin/sh")
                .arg(&script)
                .stdin(stream)
                .stdout(output)
                .spawn();
            std::thread::spawn(move || serve.unwrap().wait());
        }
    });
    port
}

/// Only x has the server in its config. The phone knows only main.
#[test]
fn a_server_without_a_pytty_is_a_machine_for_all() {
    let Some(world) = World::new(&["x", "main", "phone", "web"]) else {
        return;
    };
    let port = listen(world.machine("web"));
    let address = ["tcp".to_owned(), format!("127.0.0.1:{port}")];
    let config = |name, peers: &[&str]| {
        let mut config = world.config(name, peers);
        config.hosts.retain(|host| host.name != "web");
        config
    };
    let mut of_x = config("x", &["main"]);
    of_x.hosts.push(HostConfig {
        name: "web".to_owned(),
        transport: Some(address.to_vec()),
        ..HostConfig::default()
    });
    let mut main = world.start_with("main", config("main", &[]));
    main.ws.open_window(None).unwrap();
    let mut x = world.start_with("x", of_x);
    let mut phone = world.start_with("phone", config("phone", &["main"]));
    let link = |app: &App| {
        let rows = app.ws.machines(app.ws.current_view()?);
        let row = rows.into_iter().find(|row| row.name == "web")?;
        Some(row.link)
    };
    let apps = &mut [&mut x, &mut main, &mut phone];
    wait(apps, "the server on all", LONG, |apps| {
        let connected = |app: &&mut App| link(app) == Some(super::super::MachineLink::Connected);
        apps.iter().all(connected)
    });
    let conn = &phone.ws.processes.tyttyy_hosts["web"];
    assert_eq!(conn.transport(), address);

    // A tab on it from the phone.
    let window = phone.window();
    assert!(phone.ws.select_machine(window, Some("web")).unwrap());
    phone.ws.poll_events();
    let apps = &mut [&mut x, &mut main, &mut phone];
    wait(apps, "the tab on all", LONG, |apps| {
        let has = |app: &&mut App| app.sessions().iter().any(|s| s.starts_with("web/"));
        apps.iter().all(has)
    });
    let session = world.machine("web").running().remove(0);
    let pane = main.ws.session(main.pane_of(&session)).unwrap();
    assert!(pane.send_typed_bytes(b"from-main\r"));
    let apps = &mut [&mut x, &mut main, &mut phone];
    wait(apps, "the text on all", LONG, |apps| {
        apps.iter()
            .all(|app| app.text(&session).contains("from-main"))
    });

    // An own entry wins, and without it the learnt one is back.
    let old = main.ws.config().clone();
    let mut own = old.clone();
    own.hosts.push(HostConfig {
        name: "web".to_owned(),
        transport: Some(world.machine("web").transport()),
        ..HostConfig::default()
    });
    main.ws.apply_config(Ok(own));
    let transport = |app: &App| app.ws.processes.tyttyy_hosts["web"].transport();
    assert_eq!(transport(&main), world.machine("web").transport());
    main.ws.apply_config(Ok(old));
    assert_eq!(transport(&main), address);

    // x takes it out of its config: no pytty has it any more, but the open tab stays.
    let mut without = x.ws.config().clone();
    without.hosts.retain(|host| host.name != "web");
    x.ws.apply_config(Ok(without));
    let apps = &mut [&mut x, &mut main, &mut phone];
    wait(apps, "no server", LONG, |apps| {
        let gone = |app: &&mut App| !app.ws.processes.tyttyy_hosts.contains_key("web");
        apps.iter().all(gone)
    });
    assert_eq!(world.machine("web").running(), [session]);
}

/// Neither a member without an address that can be used, nor a name like an option of `ssh`.
#[test]
fn a_name_from_a_member_never_starts_ssh() {
    let Some(world) = World::new(&["x"]) else {
        return;
    };
    let mut x = world.start("x", &[]);
    let node = x.ws.shared.node.clone().unwrap();
    node.learn_for_test("member", "evil.example");
    x.ws.poll_events();
    // The second one is of no member: a shared tab can have any name.
    for name in ["member", "-oProxyCommand=id"] {
        assert!(x.ws.remote_connection(name).is_err());
        assert!(x.ws.tyttyy_connection(name).is_err());
        assert!(!x.ws.processes.tyttyy_hosts.contains_key(name));
    }
}
