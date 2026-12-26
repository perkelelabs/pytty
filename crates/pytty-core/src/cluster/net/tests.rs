use std::sync::atomic::{AtomicUsize, Ordering};

use super::super::state::{Edit, SharedNode, SharedSpace, SharedTab};
use super::*;

/// Lets the members of this computer in. An empty owner is a device of another user.
struct Here;

impl Gate for Here {
    fn admit(&self, stream: &TcpStream, owner: &str) -> io::Result<SocketAddr> {
        match owner {
            "me" => stream.peer_addr(),
            _ => Err(io::Error::other("not me")),
        }
    }

    fn trusts(&self, _: SocketAddr, _: &str) -> io::Result<()> {
        Ok(())
    }

    fn has_servers_at(&self, address: IpAddr) -> bool {
        address.is_loopback()
    }

    fn login(&self) -> io::Result<String> {
        Ok("me".to_owned())
    }

    fn address(&self) -> Option<String> {
        None
    }
}

static DIRS: AtomicUsize = AtomicUsize::new(0);

struct Dir(std::path::PathBuf);

impl Dir {
    fn new() -> Self {
        let number = DIRS.fetch_add(1, Ordering::Relaxed);
        let name = format!("pytty-cluster-{}-{number}", std::process::id());
        Self(std::env::temp_dir().join(name))
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn free_port() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.local_addr().unwrap().port()
}

fn node(name: &str, port: u16, dir: &Dir, peers: &[u16]) -> Node {
    node_of("me", name, port, dir, peers)
}

fn node_of(owner: &str, name: &str, port: u16, dir: &Dir, peers: &[u16]) -> Node {
    let setup = ClusterSetup {
        listen: Some(([127, 0, 0, 1], port).into()),
        gate: Arc::new(Here),
        dial: None,
        dir: Some(dir.0.clone()),
    };
    let settings = Settings {
        name: name.to_owned(),
        owner: owner.to_owned(),
        peers: peers
            .iter()
            .map(|port| format!("127.0.0.1:{port}"))
            .collect(),
        address: Some(format!("127.0.0.1:{port}")),
        servers: Vec::new(),
    };
    Node::start(setup, settings, || ())
}

fn add_tab(node: &Node, session: &str) {
    node.with(|state, clock| {
        let base = state.spaces();
        let mut mine = base.clone();
        if mine.0.is_empty() {
            mine.0.push(SharedSpace {
                id: format!("space {session}"),
                machine: "x".to_owned(),
                name: None,
                tabs: Vec::new(),
            });
        }
        let session = session.to_owned();
        mine.0[0].tabs.push(SharedTab {
            id: session.clone(),
            title: None,
            nodes: vec![SharedNode::Session { session }],
        });
        let edit = Edit {
            base: &base,
            mine: &mine,
            fates: &BTreeMap::new(),
            pinned: &HashSet::new(),
            base_titles: &BTreeMap::new(),
            mine_titles: &BTreeMap::new(),
        };
        ((), state.edit(&edit, clock))
    });
}

fn sessions(node: &Node) -> Vec<String> {
    node.with(|state, _| {
        let mut all: Vec<String> = state.spaces().sessions().map(str::to_owned).collect();
        all.sort();
        (all, State::default())
    })
}

fn wait(what: &str, limit: Duration, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < limit, "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

const LONG: Duration = Duration::from_secs(20);

fn connected(node: &Node) -> usize {
    node.members()
        .iter()
        .filter(|(_, connected)| *connected)
        .count()
}

#[test]
fn a_third_member_is_learnt_through_the_second() {
    let ports = [free_port(), free_port(), free_port()];
    let dirs = [Dir::new(), Dir::new(), Dir::new()];
    let main = node("main", ports[0], &dirs[0], &[]);
    let x = node("x", ports[1], &dirs[1], &[ports[0]]);
    let phone = node("phone", ports[2], &dirs[2], &[ports[0]]);
    let all = [&main, &x, &phone];
    wait("all three are connected", LONG, || {
        all.iter().all(|node| connected(node) == 2)
    });

    add_tab(&x, "x/1");
    wait(
        "a change is there within a second",
        Duration::from_secs(1),
        || sessions(&phone) == ["x/1"] && phone.take_news(),
    );

    // Without the member that they learnt it from.
    drop(main);
    add_tab(&phone, "x/2");
    wait("a change without main", Duration::from_secs(1), || {
        sessions(&x) == ["x/1", "x/2"]
    });
    let names: Vec<String> = phone.members().into_iter().map(|(m, _)| m.name).collect();
    assert!(names.contains(&"x".to_owned()) && names.contains(&"main".to_owned()));

    // It was away and gets what it missed; the others still know it.
    let main = node("main", ports[0], &dirs[0], &[]);
    wait("main has all", LONG, || sessions(&main) == ["x/1", "x/2"]);
    wait("main is connected", LONG, || connected(&main) == 2);
}

/// Both know each other and dial at the same time: one connection stays, and it stays.
/// A device with a Funnel has a public address under the same name.
#[test]
fn a_member_is_known_by_the_address_that_answered() {
    let dirs = [Dir::new(), Dir::new()];
    let port = free_port();
    let settings = |name: &str, peers| Settings {
        name: name.to_owned(),
        owner: "me".to_owned(),
        peers,
        address: None,
        servers: Vec::new(),
    };
    let start = |port, dir: &Dir, settings| {
        let setup = ClusterSetup {
            listen: Some(([127, 0, 0, 1], port).into()),
            gate: Arc::new(Here),
            dial: None,
            dir: Some(dir.0.clone()),
        };
        Node::start(setup, settings, || ())
    };
    let _x = start(port, &dirs[0], settings("x", Vec::new()));
    let peers = vec![format!("localhost:{port}")];
    let main = start(free_port(), &dirs[1], settings("main", peers));
    wait("connection", Duration::from_secs(20), || {
        connected(&main) == 1
    });
    let address = || main.members()[0].0.address.clone();
    assert_eq!(address(), Some(format!("127.0.0.1:{port}")));

    // Another member can know only the name.
    let mut other = main.members()[0].0.clone();
    other.address = Some("x".to_owned());
    other.seen += 1000;
    main.shared.inner.lock().learn(vec![other], None);
    assert_eq!(address(), Some(format!("127.0.0.1:{port}")));
}

#[test]
fn a_pair_has_one_connection() {
    for _ in 0..5 {
        let ports = [free_port(), free_port()];
        let dirs = [Dir::new(), Dir::new()];
        let a = node("a", ports[0], &dirs[0], &[ports[1]]);
        let b = node("b", ports[1], &dirs[1], &[ports[0]]);
        wait("a pair", LONG, || connected(&a) == 1 && connected(&b) == 1);
        std::thread::sleep(Duration::from_millis(300));
        wait("a pair", LONG, || connected(&a) == 1 && connected(&b) == 1);
        let link = |node: &Node| {
            let inner = node.shared.inner.lock();
            let link = inner.links.values().next().unwrap();
            (link.number, link.dialed)
        };
        let before = (link(&a), link(&b));
        assert_ne!(before.0.1, before.1.1, "one of them dialed it");
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!((link(&a), link(&b)), before, "no new connection");
        add_tab(&a, "x/1");
        add_tab(&b, "x/2");
        wait("both ways", LONG, || {
            sessions(&a) == ["x/1", "x/2"] && sessions(&b) == sessions(&a)
        });
    }
}

#[test]
fn changes_without_a_connection_come_later() {
    let ports = [free_port(), free_port()];
    let dirs = [Dir::new(), Dir::new()];
    let a = node("a", ports[0], &dirs[0], &[ports[1]]);
    add_tab(&a, "x/1");
    let id = a.id();
    drop(a);
    let b = node("b", ports[1], &dirs[1], &[]);
    add_tab(&b, "x/2");
    drop(b);
    let a = node("a", ports[0], &dirs[0], &[ports[1]]);
    // The port can be free a little later, and the saved state is read after that.
    wait("the id stays", LONG, || a.id() == id);
    assert_eq!(sessions(&a), ["x/1"]);
    let b = node("b", ports[1], &dirs[1], &[]);
    wait("both have all", LONG, || {
        sessions(&a) == ["x/1", "x/2"] && sessions(&b) == ["x/1", "x/2"]
    });
}

#[test]
fn another_user_does_not_get_in() {
    let ports = [free_port(), free_port()];
    let dirs = [Dir::new(), Dir::new()];
    let a = node_of("you", "a", ports[0], &dirs[0], &[]);
    let b = node("b", ports[1], &dirs[1], &[ports[0]]);
    add_tab(&a, "x/1");
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!((connected(&a), connected(&b)), (0, 0));
    assert!(sessions(&b).is_empty() && b.members().is_empty());
}

/// Two pyttys with one state directory: the second waits, and does not write.
/// The gate of a computer whose list of devices changes.
struct List(std::sync::atomic::AtomicBool);

impl Gate for List {
    fn admit(&self, stream: &TcpStream, owner: &str) -> io::Result<SocketAddr> {
        self.stays(IpAddr::from([127, 0, 0, 1]))?;
        Here.admit(stream, owner)
    }

    fn stays(&self, _: IpAddr) -> io::Result<()> {
        match self.0.load(Ordering::Relaxed) {
            true => Ok(()),
            false => Err(io::ErrorKind::PermissionDenied.into()),
        }
    }

    fn trusts(&self, address: SocketAddr, owner: &str) -> io::Result<()> {
        Here.trusts(address, owner)
    }

    fn login(&self) -> io::Result<String> {
        Here.login()
    }

    fn address(&self) -> Option<String> {
        None
    }
}

#[test]
fn a_device_that_leaves_the_list_loses_its_connection() {
    let (port, dirs) = (free_port(), [Dir::new(), Dir::new()]);
    let gate = Arc::new(List(true.into()));
    // x does not listen, so all connections of main come in.
    let start = |name: &str, listen: Option<u16>, gate: Arc<dyn Gate>, dir: &Dir, peers| {
        let setup = ClusterSetup {
            listen: listen.map(|port| ([127, 0, 0, 1], port).into()),
            gate,
            dial: None,
            dir: Some(dir.0.clone()),
        };
        let settings = Settings {
            name: name.to_owned(),
            owner: "me".to_owned(),
            peers,
            address: None,
            servers: Vec::new(),
        };
        Node::start(setup, settings, || ())
    };
    let main = start("main", Some(port), gate.clone(), &dirs[0], Vec::new());
    let peers = vec![format!("127.0.0.1:{port}")];
    let x = start("x", None, Arc::new(Here), &dirs[1], peers);
    wait("a pair", LONG, || {
        connected(&main) == 1 && connected(&x) == 1
    });
    // The checks do not end it, also when it is busy.
    let start = Instant::now();
    while start.elapsed() < CHECK * 2 {
        add_tab(&x, &format!("x/{}", start.elapsed().as_millis()));
        assert_eq!(connected(&main), 1);
        std::thread::sleep(Duration::from_millis(50));
    }
    gate.0.store(false, Ordering::Relaxed);
    wait("the end", LONG, || {
        add_tab(&x, &format!("x/{}", start.elapsed().as_millis()));
        connected(&main) == 0
    });
}

#[test]
fn a_second_pytty_waits_for_the_port() {
    let port = free_port();
    let dir = Dir::new();
    let a = node("a", port, &dir, &[]);
    add_tab(&a, "x/1");
    wait("a has the port", LONG, || a.shared.inner.lock().active);
    let b = node("a", port, &dir, &[]);
    wait("b says why", LONG, || b.problem().is_some());
    drop(b);
    drop(a);
    let c = node("a", port, &dir, &[]);
    assert_eq!(sessions(&c), ["x/1"]);
}

/// What the app accepts itself, without a port.
#[test]
fn a_connection_of_the_app() {
    let port = free_port();
    let dirs = [Dir::new(), Dir::new()];
    let main = node("main", port, &dirs[0], &[]);
    add_tab(&main, "x/1");
    let setup = ClusterSetup {
        listen: None,
        gate: Arc::new(Here),
        dial: Some(Arc::new(|_, _| Err(io::ErrorKind::Unsupported.into()))),
        dir: None,
    };
    let phone = Node::start(setup, Settings::default(), || ());
    wait("the port", LONG, || {
        TcpStream::connect(("127.0.0.1", port)).is_ok()
    });
    let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    phone.accept(stream, "main".to_owned());
    wait("the state", LONG, || sessions(&phone) == ["x/1"]);
    assert_eq!(phone.members()[0].0.name, "main");
}

#[test]
fn addresses() {
    assert_eq!(split_port("main"), ("main", None));
    assert_eq!(split_port("127.0.0.1:81"), ("127.0.0.1", Some(81)));
    assert_eq!(split_port("fd7a:115c:a1e0::1"), ("fd7a:115c:a1e0::1", None));
    assert_eq!(split_port("[fd7a::1]:81"), ("[fd7a::1]", Some(81)));
}

fn server(name: &str, address: &str) -> Server {
    Server {
        name: name.to_owned(),
        address: address.to_owned(),
    }
}

fn has_servers(node: &Node, servers: &[Server]) {
    let mut settings = node.shared.inner.lock().settings.clone();
    settings.servers = servers.to_vec();
    node.set(settings);
}

fn knows(what: &str, node: &Node, servers: &[Server]) {
    wait(what, LONG, || {
        let mut known = node.servers();
        known.sort_by(|a, b| a.name.cmp(&b.name));
        known == servers
    });
}

/// The phone has only main in its config. x is never connected with it at the start.
#[test]
fn a_server_comes_through_another_member_and_goes() {
    let ports = [free_port(), free_port(), free_port()];
    let dirs = [Dir::new(), Dir::new(), Dir::new()];
    let main = node("main", ports[0], &dirs[0], &[]);
    let x = node("x", ports[1], &dirs[1], &[ports[0]]);
    let far = server("far", "8.8.8.8:9092");
    has_servers(&x, &[server("web", "127.0.0.1:7001"), far]);
    let web = server("web", "127.0.0.1:7001");
    knows("main has it", &main, std::slice::from_ref(&web));
    assert_eq!(x.servers(), [], "its own are in its config");
    x.cut();
    drop(x);

    // From the file of main: x is away.
    drop(main);
    let main = node("main", ports[0], &dirs[0], &[]);
    let phone = node("phone", ports[2], &dirs[2], &[ports[0]]);
    knows("the phone has it", &phone, std::slice::from_ref(&web));

    // x starts again with another address, then without the server.
    let x = node("x", ports[1], &dirs[1], &[ports[0]]);
    let moved = server("web", "127.0.0.1:7002");
    has_servers(&x, std::slice::from_ref(&moved));
    knows("the new address", &phone, std::slice::from_ref(&moved));
    has_servers(&x, &[]);
    knows("gone from the phone", &phone, &[]);
    knows("gone from main", &main, &[]);

    // What the others have of before does not bring it back.
    drop(phone);
    let phone = node("phone", ports[2], &dirs[2], &[ports[0]]);
    wait("all are connected", LONG, || connected(&phone) == 2);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!((phone.servers(), main.servers()), (vec![], vec![]));
}

#[test]
fn a_member_that_lost_its_state_still_removes_its_servers() {
    let ports = [free_port(), free_port()];
    let dirs = [Dir::new(), Dir::new()];
    let main = node("main", ports[0], &dirs[0], &[]);
    let x = node("x", ports[1], &dirs[1], &[ports[0]]);
    has_servers(&x, &[server("web", "127.0.0.1:7001")]);
    wait("main has it", LONG, || main.servers().len() == 1);
    drop(x);
    // The file of an older pytty does not have the list.
    let file = dirs[1].0.join(FILE);
    let mut saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    saved.as_object_mut().unwrap().remove("servers");
    std::fs::write(&file, saved.to_string()).unwrap();
    let _x = node("x", ports[1], &dirs[1], &[ports[0]]);
    knows("main lost it", &main, &[]);
}

/// A version before the servers passes members on without them.
#[test]
fn an_older_member_in_the_middle_removes_nothing() {
    let dir = Dir::new();
    let main = node("main", free_port(), &dir, &[]);
    let member = |seen: u64, servers: &str| -> Member {
        let text =
            format!(r#"{{"id":"a","name":"x","address":"127.0.0.1:1","seen":{seen}{servers}}}"#);
        serde_json::from_str(&text).unwrap()
    };
    let learn = |member| main.shared.inner.lock().learn(vec![member], None);
    let list = r#","servers":{"at":5,"list":[{"name":"web","address":"127.0.0.1:7001"},{"name":"-oProxyCommand=id","address":"127.0.0.1:7001","transport":["sh"]}]}"#;
    learn(member(now(), list));
    let web = [server("web", "127.0.0.1:7001")];
    assert_eq!(main.servers(), web);
    learn(member(now() + 10, ""));
    assert_eq!(main.servers(), web);
    // Older news in a newer record.
    learn(member(now() + 20, r#","servers":{"at":4}"#));
    assert_eq!(main.servers(), web);
    // Newer news in an older record.
    learn(member(now() - 1000, r#","servers":{"at":6}"#));
    assert_eq!(main.servers(), []);
}
