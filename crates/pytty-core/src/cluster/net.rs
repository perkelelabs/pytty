//! The connections of a member to the others, on threads of their own: the state is merged here,
//! and the workspace only looks at the result.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use parking_lot::{Condvar, Mutex, MutexGuard};
use serde::{Deserialize, Serialize};

use super::state::{Clock, KEPT, State};
use super::{ClusterSetup, Gate};

/// The port of the members.
const PORT: u16 = 9091;
const MAX_FRAME: u32 = 16 << 20;
const PING: Duration = Duration::from_secs(20);
/// How often a device that is connected is checked again.
const CHECK: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 20 });
const SILENCE: Duration = Duration::from_secs(60);
const HELLO: Duration = Duration::from_secs(10);
const DIAL: Duration = Duration::from_secs(10);
const RETRY_FIRST: Duration = Duration::from_secs(1);
const RETRY_LAST: Duration = Duration::from_secs(60);
/// The same for a device that never answered as a member: most of them have no pytty.
const RETRY_LAST_STRANGER: Duration = Duration::from_secs(15 * 60);
/// Changes that come together go out together.
const GATHER: Duration = Duration::from_millis(30);
const SAVE_AFTER: Duration = Duration::from_secs(1);
const MAX_STRANGERS: usize = 16;
const FILE: &str = "cluster.json";

/// A member, as `hello` tells about it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Member {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub address: Option<String>,
    /// When a member talked with it last, in milliseconds since 1970.
    #[serde(default)]
    pub seen: u64,
}

/// A member asks another one to move the programs of a tab to `machine`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MoveAsk {
    /// The number of the question, for the answer.
    pub number: u64,
    /// The shared id of the tab.
    pub tab: String,
    /// The shared name of the machine.
    pub machine: String,
    /// The shared id of the space there.
    #[serde(default)]
    pub space: Option<String>,
}

/// The move that a member asked for ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MoveAnswer {
    pub number: u64,
    /// The shared id of the space that has the tab now.
    #[serde(default)]
    pub space: Option<String>,
    /// Why the tab did not move, for people.
    #[serde(default)]
    pub failed: Option<String>,
}

/// What members say to one other member about moves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MoveNote {
    Ask(MoveAsk),
    Answer(MoveAnswer),
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Message {
    Hello {
        proto: u32,
        id: String,
        name: String,
        #[serde(default)]
        members: Vec<Member>,
    },
    State {
        state: State,
    },
    Change {
        state: State,
    },
    /// Members that became known after the hello.
    Members {
        members: Vec<Member>,
    },
    /// The machines that this member can move programs to and from.
    Movers {
        machines: Vec<String>,
    },
    Move(MoveAsk),
    Moved(MoveAnswer),
    Ping,
    #[serde(other)]
    Unknown,
}

/// What this member keeps in its state directory.
#[derive(Default, Serialize, Deserialize)]
struct Saved {
    id: String,
    #[serde(default)]
    members: Vec<Member>,
    #[serde(default)]
    state: State,
}

/// What the config and the app say.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Settings {
    pub name: String,
    /// Empty: the login of this device.
    pub owner: String,
    pub peers: Vec<String>,
    /// The addresses of other devices of the user, which can have no pytty.
    pub found: Vec<String>,
    /// The address of this device, when the app knows it.
    pub address: Option<String>,
    /// The machines with a move command.
    pub movers: Vec<String>,
}

pub(crate) struct Inner {
    pub state: State,
    pub clock: Clock,
    members: BTreeMap<String, Member>,
    links: HashMap<String, Link>,
    /// The member that answered at an address.
    at: HashMap<String, String>,
    settings: Settings,
    /// The login that the members must have, when it is known.
    owner: Option<String>,
    own_address: Option<String>,
    /// Changes of others that the workspace did not see yet.
    news: bool,
    unsaved: Option<Instant>,
    /// Another pytty has the port, and so the state directory.
    problem: Option<String>,
    active: bool,
    strangers: usize,
    /// Why devices did not get in, as in the log.
    refused: HashSet<String>,
    next_link: u64,
    stopped: bool,
    /// Do not wait for the next attempts.
    dial_now: bool,
    /// Questions and answers for the workspace, with the member that sent them.
    notes: Vec<(String, MoveNote)>,
}

struct Link {
    number: u64,
    dialed: bool,
    out: Arc<Outbox>,
    stream: TcpStream,
    /// The machines that the member can move programs to and from.
    movers: Vec<String>,
}

#[derive(Default)]
struct Outbox {
    waiting: Mutex<Waiting>,
    changed: Condvar,
}

#[derive(Default)]
struct Waiting {
    /// The full state goes first.
    full: bool,
    state: State,
    members: Vec<Member>,
    movers: Option<Vec<String>>,
    notes: Vec<MoveNote>,
    closed: bool,
}

impl Outbox {
    fn put(&self, state: State) {
        self.waiting.lock().state.merge(state);
        self.changed.notify_all();
    }

    fn put_movers(&self, movers: Vec<String>) {
        self.waiting.lock().movers = Some(movers);
        self.changed.notify_all();
    }

    fn close(&self) {
        self.waiting.lock().closed = true;
        self.changed.notify_all();
    }
}

struct Shared {
    inner: Mutex<Inner>,
    /// Something for the thread that dials and saves.
    changed: Condvar,
    setup: ClusterSetup,
    wake: Box<dyn Fn() + Send + Sync>,
}

/// This member. Dropping it ends its connections and saves its state.
pub(crate) struct Node {
    shared: Arc<Shared>,
    keeper: Option<std::thread::JoinHandle<()>>,
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_millis() as u64)
}

fn random_id() -> String {
    let number = || std::hash::RandomState::new().build_hasher().finish();
    format!("{:016x}{:016x}", number(), number())
}

fn read_saved(dir: &Path) -> Option<Saved> {
    let text = std::fs::read(dir.join(FILE)).ok()?;
    match serde_json::from_slice::<Saved>(&text) {
        Ok(saved) if !saved.id.is_empty() => Some(saved),
        broken => {
            let why = broken.err().map(|err| err.to_string());
            log::warn!("cluster: {FILE} is broken: {}", why.unwrap_or_default());
            let _ = std::fs::rename(dir.join(FILE), dir.join(format!("{FILE}.broken")));
            None
        }
    }
}

impl Node {
    /// Read the state of the last time and connect. `wake` is called on a thread when
    /// [`Node::take_news`] has something.
    pub fn start(
        setup: ClusterSetup,
        settings: Settings,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let saved = setup.dir.as_deref().and_then(read_saved);
        let saved = saved.unwrap_or_else(|| Saved {
            id: random_id(),
            ..Saved::default()
        });
        let mut clock = Clock::new(saved.id);
        clock.saw(&saved.state);
        let members = saved.members.into_iter();
        let shared = Arc::new(Shared {
            inner: Mutex::new(Inner {
                state: saved.state,
                clock,
                members: members.map(|m| (m.id.clone(), m)).collect(),
                links: HashMap::new(),
                at: HashMap::new(),
                owner: None,
                own_address: None,
                news: true,
                unsaved: None,
                problem: None,
                active: false,
                strangers: 0,
                refused: HashSet::new(),
                next_link: 0,
                stopped: false,
                dial_now: false,
                notes: Vec::new(),
                settings,
            }),
            changed: Condvar::new(),
            setup,
            wake: Box::new(wake),
        });
        shared.inner.lock().state.forget_old();
        let keeper = spawn("cluster", {
            let shared = shared.clone();
            move || keep(&shared)
        });
        Self { shared, keeper }
    }

    pub fn set(&self, settings: Settings) {
        let mut inner = self.shared.inner.lock();
        if inner.settings == settings {
            return;
        }
        if inner.settings.owner != settings.owner {
            inner.owner = None;
            inner.close_links();
        }
        if inner.settings.name != settings.name {
            // The others learn the name from a new `hello`.
            inner.close_links();
        }
        if inner.settings.movers != settings.movers {
            for link in inner.links.values() {
                link.out.put_movers(settings.movers.clone());
            }
        }
        inner.settings = settings;
        drop(inner);
        self.shared.changed.notify_all();
    }

    /// Look at the state, and maybe change it: `change` returns what it changed, for the others.
    pub fn with<T>(&self, change: impl FnOnce(&mut State, &mut Clock) -> (T, State)) -> T {
        let mut inner = self.shared.inner.lock();
        let Inner { state, clock, .. } = &mut *inner;
        let (value, new) = change(state, clock);
        if !new.is_empty() {
            inner.send(&new, None);
            inner.dirty();
            drop(inner);
            self.shared.changed.notify_all();
        }
        value
    }

    /// Whether others changed something since the last call.
    pub fn take_news(&self) -> bool {
        std::mem::take(&mut self.shared.inner.lock().news)
    }

    pub fn id(&self) -> String {
        self.shared.inner.lock().clock.member.clone()
    }

    /// The other members, with whether they are connected.
    pub fn members(&self) -> Vec<(Member, bool)> {
        let inner = self.shared.inner.lock();
        let members = inner.members.values();
        members
            .map(|member| (member.clone(), inner.links.contains_key(&member.id)))
            .collect()
    }

    /// The connected member that can move programs from `from` to `to` (shared names), and the
    /// number of the connection with it.
    pub fn mover(&self, from: &str, to: &str) -> Option<(String, u64)> {
        let inner = self.shared.inner.lock();
        let mut can: Vec<_> = (inner.links.iter())
            .filter(|(id, link)| {
                let name = inner.members.get(*id).map(|member| &*member.name);
                let has = |machine: &str| link.movers.iter().any(|m| m == machine);
                has(to) || (has(from) && name == Some(to))
            })
            .map(|(id, link)| {
                // The machine of the programs itself knows them best.
                let name = inner.members.get(id).map(|member| &*member.name);
                (name != Some(from), id.clone(), link.number)
            })
            .collect();
        can.sort();
        can.into_iter().next().map(|(_, id, number)| (id, number))
    }

    /// The number of the connection with `member`.
    pub fn link(&self, member: &str) -> Option<u64> {
        let inner = self.shared.inner.lock();
        inner.links.get(member).map(|link| link.number)
    }

    /// Send `note` to `member`; `false` when it is not connected.
    pub fn tell(&self, member: &str, note: MoveNote) -> bool {
        let inner = self.shared.inner.lock();
        let Some(link) = inner.links.get(member) else {
            return false;
        };
        link.out.waiting.lock().notes.push(note);
        link.out.changed.notify_all();
        true
    }

    /// The questions and answers that came since the last call.
    pub fn take_notes(&self) -> Vec<(String, MoveNote)> {
        std::mem::take(&mut self.shared.inner.lock().notes)
    }

    /// Why this member is not connected with others, for people.
    pub fn problem(&self) -> Option<String> {
        self.shared.inner.lock().problem.clone()
    }

    /// The network is there (again): dial now, not at the next attempt.
    pub fn dial_now(&self) {
        self.shared.inner.lock().dial_now = true;
        self.shared.changed.notify_all();
    }

    /// The network goes away for a moment.
    #[cfg(test)]
    pub fn cut(&self) {
        self.shared.inner.lock().close_links();
    }

    /// Take a connection that is accepted and checked.
    pub fn accept(&self, stream: TcpStream, address: String) {
        let shared = self.shared.clone();
        spawn("cluster-in", move || {
            shared.talk(&stream, address, false, None);
        });
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        let mut inner = self.shared.inner.lock();
        inner.stopped = true;
        inner.close_links();
        drop(inner);
        self.shared.changed.notify_all();
        if let Some(keeper) = self.keeper.take() {
            let _ = keeper.join();
        }
    }
}

fn spawn(name: &str, run: impl FnOnce() + Send + 'static) -> Option<std::thread::JoinHandle<()>> {
    let thread = std::thread::Builder::new().name(name.to_owned());
    let started = thread.spawn(run);
    started
        .inspect_err(|err| log::warn!("cluster: no thread: {err}"))
        .ok()
}

impl Inner {
    fn send(&self, new: &State, not: Option<&str>) {
        for (member, link) in &self.links {
            if Some(&**member) != not {
                link.out.put(new.clone());
            }
        }
    }

    fn dirty(&mut self) {
        self.unsaved.get_or_insert_with(Instant::now);
    }

    fn close_links(&mut self) {
        for (_, link) in self.links.drain() {
            link.close();
        }
    }

    /// Learn about members. What was new goes to the others, but not to `from`.
    fn learn(&mut self, members: Vec<Member>, from: Option<&str>) {
        let mut learnt = Vec::new();
        let limit = now().saturating_sub(KEPT.as_millis() as u64);
        for new in members {
            if new.id == self.clock.member || new.id.is_empty() || new.seen < limit {
                continue;
            }
            let old = self.members.entry(new.id.clone()).or_default();
            if new.seen > old.seen {
                // A name can mean something else here: an address that worked is better.
                let is_worse = |new: &String| {
                    !is_numeric(new) && old.address.as_deref().is_some_and(is_numeric)
                };
                let address = new.address.clone().filter(|new| !is_worse(new));
                let address = address.or_else(|| old.address.clone());
                let new = Member { address, ..new };
                if (&new.id, &new.name, &new.address) != (&old.id, &old.name, &old.address) {
                    learnt.push(new.clone());
                }
                *old = new;
            }
        }
        if learnt.is_empty() {
            return;
        }
        // A new address too: the connections to the sessions of the member need it.
        self.news = true;
        for (member, link) in &self.links {
            if Some(&**member) != from {
                link.out.waiting.lock().members.extend(learnt.clone());
                link.out.changed.notify_all();
            }
        }
    }

    fn hello(&self) -> Message {
        let own = Member {
            id: self.clock.member.clone(),
            name: self.settings.name.clone(),
            address: self
                .settings
                .address
                .clone()
                .or_else(|| self.own_address.clone()),
            seen: now(),
        };
        let mut members = vec![own];
        members.extend(self.members.values().cloned());
        Message::Hello {
            proto: 1,
            id: self.clock.member.clone(),
            name: self.settings.name.clone(),
            members,
        }
    }

    /// Whether nothing says that a member is at `address`: the app only found a device there.
    fn is_stranger(&self, address: &str) -> bool {
        let is_member = |member: &Member| member.address.as_deref() == Some(address);
        !self.at.contains_key(address)
            && !self.settings.peers.iter().any(|peer| peer == address)
            && !self.members.values().any(is_member)
    }

    /// The addresses without a connection: those of the config and of the app, then those of the
    /// members.
    fn to_dial(&self) -> Vec<String> {
        let is_open = |address: &str| {
            let has_it = |member: &&Member| member.address.as_deref() == Some(address);
            let member = self.at.get(address).or_else(|| {
                let member = self.members.values().find(has_it)?;
                Some(&member.id)
            });
            member.is_some_and(|id| *id == self.clock.member || self.links.contains_key(id))
        };
        let members = self.members.values();
        let members = members.filter(|member| !self.links.contains_key(&member.id));
        let learnt = members.filter_map(|member| member.address.as_ref());
        let named = self.settings.peers.iter().chain(&self.settings.found);
        let all = named.chain(learnt);
        let all: HashSet<&String> = all.filter(|address| !is_open(address)).collect();
        all.into_iter().cloned().collect()
    }
}

impl Link {
    fn close(&self) {
        self.out.close();
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

/// The thread that listens, dials and saves.
fn keep(shared: &Arc<Shared>) {
    let mut retry: HashMap<String, (Instant, Duration)> = HashMap::new();
    let mut listen_at = Instant::now();
    let busy: Arc<Mutex<HashSet<String>>> = Arc::default();
    let mut port = None;
    loop {
        if !shared.inner.lock().active && Instant::now() >= listen_at {
            listen_at = Instant::now() + Duration::from_secs(10);
            match shared.listen() {
                Ok(bound) => {
                    port = bound;
                    shared.activate();
                }
                Err(err) => {
                    let mut inner = shared.inner.lock();
                    if inner.problem.is_none() {
                        log::warn!("cluster: cannot listen: {err}");
                    }
                    inner.problem = Some(format!("another pytty uses the port of members: {err}"));
                }
            }
        }
        shared.save(false);
        let mut inner = shared.inner.lock();
        if inner.stopped {
            break;
        }
        let now = Instant::now();
        let mut next = now + Duration::from_secs(10);
        if inner.active {
            if std::mem::take(&mut inner.dial_now) {
                // A stranger gets one attempt, and not all the quick ones again.
                retry.retain(|address, _| inner.is_stranger(address));
                retry.values_mut().for_each(|(at, _)| *at = now);
            }
            let wanted = inner.to_dial();
            retry.retain(|address, _| wanted.contains(address));
            for address in wanted {
                let last = match inner.is_stranger(&address) {
                    true => RETRY_LAST_STRANGER,
                    false => RETRY_LAST,
                };
                let (at, wait) = retry.entry(address.clone()).or_insert((now, RETRY_FIRST));
                if *at <= now && busy.lock().insert(address.clone()) {
                    *wait = (*wait).min(last);
                    *at = now + *wait;
                    *wait = (*wait * 2).min(last);
                    let (shared, busy) = (shared.clone(), busy.clone());
                    spawn("cluster-out", move || {
                        shared.dial(&address);
                        busy.lock().remove(&address);
                        shared.changed.notify_all();
                    });
                }
                next = next.min((*at).max(now + Duration::from_millis(100)));
            }
        }
        if let Some(at) = save_at(inner.active, shared.setup.dir.is_some(), inner.unsaved) {
            next = next.min(at);
        }
        shared.changed.wait_until(&mut inner, next);
        if inner.stopped {
            break;
        }
    }
    shared.save(true);
    if let Some(port) = port {
        // The thread that accepts looks at `stopped` then.
        let _ = TcpStream::connect_timeout(&port, DIAL);
    }
}

impl Shared {
    /// Start to accept: the port, when there is one.
    fn listen(self: &Arc<Self>) -> io::Result<Option<SocketAddr>> {
        let Some(address) = self.setup.listen else {
            return Ok(None);
        };
        let listener = TcpListener::bind(address)?;
        let who = pytty_pty::devices::describe();
        match who.starts_with("only") {
            true => log::info!("cluster: who can connect: {who}"),
            false => log::warn!("cluster: who can connect: {who}"),
        }
        let address = listener.local_addr()?;
        let shared = self.clone();
        spawn("cluster-listen", move || {
            for stream in listener.incoming() {
                let mut inner = shared.inner.lock();
                if inner.stopped {
                    return;
                }
                let Ok(stream) = stream else {
                    drop(inner);
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                };
                if inner.strangers >= MAX_STRANGERS {
                    continue;
                }
                inner.strangers += 1;
                drop(inner);
                let shared = shared.clone();
                spawn("cluster-in", move || {
                    let checked = shared.owner().and_then(|owner| {
                        let address = shared.setup.gate.admit(&stream, &owner)?;
                        Ok(address.ip())
                    });
                    shared.inner.lock().strangers -= 1;
                    match checked {
                        Ok(ip) => shared.talk_with_guest(&stream, ip),
                        Err(err) => shared.refused(&err),
                    }
                });
            }
        });
        Ok(Some(address))
    }

    /// The port is ours, and with it the state directory: another pytty may have changed the
    /// file until now.
    fn activate(&self) {
        let saved = self.setup.dir.as_deref().and_then(read_saved);
        let address = self.setup.gate.address();
        let mut inner = self.inner.lock();
        if let Some(saved) = saved {
            inner.clock.member = saved.id;
            inner.clock.saw(&saved.state);
            if !inner.state.merge(saved.state).is_empty() {
                inner.news = true;
                (self.wake)();
            }
            inner.learn(saved.members, None);
        }
        inner.own_address = address;
        inner.active = true;
        inner.problem = None;
        inner.dirty();
    }

    fn save(&self, at_once: bool) {
        let Some(dir) = &self.setup.dir else {
            return;
        };
        let mut inner = self.inner.lock();
        let due = (inner.unsaved).is_some_and(|since| at_once || since.elapsed() >= SAVE_AFTER);
        if !due || !inner.active {
            return;
        }
        inner.unsaved = None;
        let saved = Saved {
            id: inner.clock.member.clone(),
            members: inner.members.values().cloned().collect(),
            state: inner.state.clone(),
        };
        drop(inner);
        let written = serde_json::to_vec(&saved).map_err(io::Error::other);
        let written = written.and_then(|text| {
            crate::config::create_private_dir(dir)?;
            crate::config::write_private(&dir.join(FILE), &text)
        });
        if let Err(err) = written {
            log::warn!("cluster: {FILE} is not saved: {err}");
        }
    }

    fn owner(&self) -> io::Result<String> {
        let inner = self.inner.lock();
        if !inner.settings.owner.is_empty() {
            return Ok(inner.settings.owner.clone());
        }
        if let Some(owner) = &inner.owner {
            return Ok(owner.clone());
        }
        drop(inner);
        let owner = self.setup.gate.login()?;
        self.inner.lock().owner = Some(owner.clone());
        Ok(owner)
    }

    /// The device tries again each minute: the log has each reason one time.
    fn refused(&self, err: &io::Error) {
        let why = err.to_string();
        let mut inner = self.inner.lock();
        if err.kind() != io::ErrorKind::PermissionDenied {
            log::info!("cluster: a connection was refused: {why}");
        } else if inner.refused.len() < MAX_STRANGERS && inner.refused.insert(why.clone()) {
            log::warn!("cluster: a device was refused: {why}");
        }
    }

    fn dial(self: &Arc<Self>, address: &str) {
        let target = match split_port(address) {
            (_, Some(_)) => address.to_owned(),
            (host, None) if host.contains(':') => format!("[{host}]:{PORT}"),
            (host, None) => format!("{host}:{PORT}"),
        };
        let connected = match &self.setup.dial {
            Some(dial) => dial(&target, DIAL),
            None => (self.owner()).and_then(|owner| connect(&target, &*self.setup.gate, &owner)),
        };
        match connected {
            Ok(stream) => {
                // The name can have a public address too, the next time or for others: Tailscale
                // knows the one of this connection. A dialer of the app has its own names.
                let reached = match &self.setup.dial {
                    Some(_) => None,
                    None => stream.peer_addr().ok(),
                };
                let reached = reached.map(|at| match split_port(address) {
                    (_, Some(_)) => at.to_string(),
                    (_, None) => at.ip().to_string(),
                });
                self.talk(&stream, address.to_owned(), true, reached);
            }
            Err(err) => {
                log::debug!("cluster: no connection to a member: {err}");
                // Tailscale can have another user the next time.
                self.inner.lock().owner = None;
            }
        }
    }

    /// A connection that came in. The device can lose its right while it is connected.
    fn talk_with_guest(self: &Arc<Self>, stream: &TcpStream, ip: IpAddr) {
        let ended = Arc::new((Mutex::new(false), Condvar::new()));
        let checks = stream.try_clone().ok().and_then(|stream| {
            let (shared, ended) = (self.clone(), ended.clone());
            spawn("cluster-check", move || {
                let (ended, changed) = &*ended;
                let mut is_over = ended.lock();
                while !*is_over {
                    let until = Instant::now() + CHECK;
                    if !changed.wait_until(&mut is_over, until).timed_out() {
                        continue;
                    }
                    let stays = MutexGuard::unlocked(&mut is_over, || shared.setup.gate.stays(ip));
                    if let Err(err) = stays {
                        shared.refused(&err);
                        let _ = stream.shutdown(Shutdown::Both);
                        return;
                    }
                }
            })
        });
        // Without the checks it could stay for ever.
        if checks.is_some() {
            self.talk(stream, ip.to_string(), false, None);
        }
        *ended.0.lock() = true;
        ended.1.notify_all();
    }

    /// One connection, until it ends.
    /// `reached` is where a dialed `address` was.
    fn talk(
        self: &Arc<Self>,
        stream: &TcpStream,
        address: String,
        dialed: bool,
        reached: Option<String>,
    ) {
        if let Err(err) = self.try_talk(stream, address, dialed, reached) {
            log::debug!("cluster: a connection ended: {err}");
        }
        let _ = stream.shutdown(Shutdown::Both);
    }

    fn try_talk(
        self: &Arc<Self>,
        stream: &TcpStream,
        address: String,
        dialed: bool,
        reached: Option<String>,
    ) -> io::Result<()> {
        // Not each kind of stream has it.
        let _ = stream.set_nodelay(true);
        stream.set_write_timeout(Some(Duration::from_secs(30)))?;
        stream.set_read_timeout(Some(HELLO))?;
        let hello = self.inner.lock().hello();
        send(stream, &hello)?;
        let Message::Hello {
            id, name, members, ..
        } = receive(stream)?
        else {
            return Err(io::Error::other("no hello"));
        };
        stream.set_read_timeout(Some(SILENCE))?;
        let out = Arc::new(Outbox::default());
        let Some(number) = self.join(&id, name, members, address, dialed, reached, &out, stream)?
        else {
            return Ok(());
        };
        let writer = {
            let (shared, stream, out) = (self.clone(), stream.try_clone()?, out.clone());
            spawn("cluster-write", move || {
                if let Err(err) = shared.write(&stream, &out) {
                    log::debug!("cluster: a connection ended: {err}");
                }
                let _ = stream.shutdown(Shutdown::Both);
            })
        };
        let ended = self.read(stream, &id, number);
        out.close();
        let mut inner = self.inner.lock();
        if inner
            .links
            .get(&id)
            .is_some_and(|link| link.number == number)
        {
            inner.links.remove(&id);
            if let Some(member) = inner.members.get_mut(&id) {
                member.seen = now();
            }
            inner.dirty();
        }
        drop(inner);
        self.changed.notify_all();
        // A machine went away: the workspace looks at the links.
        (self.wake)();
        let _ = stream.shutdown(Shutdown::Both);
        if let Some(writer) = writer {
            let _ = writer.join();
        }
        ended
    }

    /// The other one said who it is. `None`: there is a better connection with it.
    #[allow(clippy::too_many_arguments)]
    fn join(
        &self,
        id: &str,
        name: String,
        mut members: Vec<Member>,
        address: String,
        dialed: bool,
        reached: Option<String>,
        out: &Arc<Outbox>,
        stream: &TcpStream,
    ) -> io::Result<Option<u64>> {
        let mut inner = self.inner.lock();
        if inner.stopped {
            return Ok(None);
        }
        if dialed {
            inner.at.insert(address.clone(), id.to_owned());
        }
        if id == inner.clock.member || id.is_empty() {
            return Ok(None);
        }
        // Both can dial at the same time: both keep the one that the smaller id dialed, and of
        // two from the same side the newer one.
        let better = dialed == (*inner.clock.member < *id);
        if inner.links.get(id).is_some_and(|old| old.dialed != dialed) && !better {
            return Ok(None);
        }
        let own = members.iter().find(|member| member.id == id);
        let own = own.and_then(|member| member.address.clone());
        let seen = inner.members.get(id).map_or(0, |member| member.seen + 1);
        let member = Member {
            id: id.to_owned(),
            name,
            address: own.or(reached).or(Some(address)),
            seen: now().max(seen),
        };
        let twins = inner
            .members
            .values()
            .filter(|other| other.name == member.name);
        if member.name == inner.settings.name || twins.clone().any(|other| other.id != *id) {
            log::warn!("cluster: two members have the name {}", member.name);
        }
        members.retain(|member| member.id != id);
        inner.learn(members, Some(id));
        inner.learn(vec![member], Some(id));
        inner.next_link += 1;
        let number = inner.next_link;
        {
            let mut waiting = out.waiting.lock();
            waiting.full = true;
            let movers = &inner.settings.movers;
            waiting.movers = (!movers.is_empty()).then(|| movers.clone());
        }
        let link = Link {
            number,
            dialed,
            out: out.clone(),
            stream: stream.try_clone()?,
            movers: Vec::new(),
        };
        if let Some(old) = inner.links.insert(id.to_owned(), link) {
            old.close();
        }
        inner.dirty();
        drop(inner);
        self.changed.notify_all();
        (self.wake)();
        Ok(Some(number))
    }

    fn read(&self, stream: &TcpStream, id: &str, number: u64) -> io::Result<()> {
        loop {
            let state = match receive(stream)? {
                Message::State { state } | Message::Change { state } => state,
                Message::Members { members } => {
                    self.inner.lock().learn(members, Some(id));
                    self.changed.notify_all();
                    (self.wake)();
                    continue;
                }
                Message::Movers { machines } => {
                    let mut inner = self.inner.lock();
                    let link = inner.links.get_mut(id);
                    if let Some(link) = link.filter(|link| link.number == number) {
                        link.movers = machines;
                    }
                    continue;
                }
                Message::Move(ask) => {
                    self.note(id, MoveNote::Ask(ask));
                    continue;
                }
                Message::Moved(answer) => {
                    self.note(id, MoveNote::Answer(answer));
                    continue;
                }
                Message::Hello { .. } | Message::Ping | Message::Unknown => continue,
            };
            let mut inner = self.inner.lock();
            if inner.links.get(id).is_none_or(|link| link.number != number) {
                return Ok(());
            }
            inner.clock.saw(&state);
            let mut new = inner.state.merge(state);
            if new.is_empty() {
                continue;
            }
            inner.state.forget_old();
            new.retain_in(&inner.state);
            if new.is_empty() {
                continue;
            }
            inner.send(&new, Some(id));
            inner.news = true;
            inner.dirty();
            drop(inner);
            self.changed.notify_all();
            (self.wake)();
        }
    }

    fn note(&self, id: &str, note: MoveNote) {
        self.inner.lock().notes.push((id.to_owned(), note));
        (self.wake)();
    }

    fn write(&self, stream: &TcpStream, out: &Outbox) -> io::Result<()> {
        loop {
            let mut waiting = out.waiting.lock();
            let until = Instant::now() + PING;
            while !waiting.closed
                && !waiting.full
                && waiting.state.is_empty()
                && waiting.members.is_empty()
                && waiting.movers.is_none()
                && waiting.notes.is_empty()
            {
                if out.changed.wait_until(&mut waiting, until).timed_out() {
                    break;
                }
            }
            if waiting.closed {
                return Ok(());
            }
            let message = if std::mem::take(&mut waiting.full) {
                drop(waiting);
                let inner = self.inner.lock();
                // It has all changes that wait.
                out.waiting.lock().state = State::default();
                let state = inner.state.clone();
                Message::State { state }
            } else if !waiting.members.is_empty() {
                let members = std::mem::take(&mut waiting.members);
                drop(waiting);
                Message::Members { members }
            } else if let Some(machines) = waiting.movers.take() {
                drop(waiting);
                Message::Movers { machines }
            } else if waiting.state.is_empty() && !waiting.notes.is_empty() {
                // After the changes: the tab or the space of a note can be new.
                let note = waiting.notes.remove(0);
                drop(waiting);
                match note {
                    MoveNote::Ask(ask) => Message::Move(ask),
                    MoveNote::Answer(answer) => Message::Moved(answer),
                }
            } else if waiting.state.is_empty() {
                drop(waiting);
                Message::Ping
            } else {
                drop(waiting);
                std::thread::sleep(GATHER);
                let state = std::mem::take(&mut out.waiting.lock().state);
                Message::Change { state }
            };
            send(stream, &message)?;
        }
    }
}

/// When `keep` should wake up to save `cluster.json`. Only when `save` will actually write it:
/// otherwise an expired `unsaved` timestamp would make `wait_until` return at once in a tight loop.
fn save_at(active: bool, has_dir: bool, unsaved: Option<Instant>) -> Option<Instant> {
    (active && has_dir)
        .then_some(unsaved)
        .flatten()
        .map(|since| since + SAVE_AFTER)
}

/// The host and the port of an address. An IPv6 address without brackets has no port.
fn split_port(address: &str) -> (&str, Option<u16>) {
    let split = address.rsplit_once(':');
    let split = split.filter(|(host, _)| !host.contains(':') || host.ends_with(']'));
    match split.map(|(host, port)| (host, port.parse())) {
        Some((host, Ok(port))) => (host, Some(port)),
        _ => (address, None),
    }
}

/// An address without its port: where the other servers of the member are.
pub(crate) fn host_of(address: &str) -> &str {
    split_port(address).0
}

/// Whether `address` needs no resolver.
pub(crate) fn is_numeric(address: &str) -> bool {
    let host = host_of(address).trim_matches(['[', ']']);
    host.parse::<IpAddr>().is_ok()
}

fn connect(target: &str, gate: &dyn Gate, owner: &str) -> io::Result<TcpStream> {
    let mut last = io::Error::from(io::ErrorKind::NotFound);
    for address in target.to_socket_addrs()? {
        let connected = gate.trusts(address, owner);
        match connected.and_then(|()| TcpStream::connect_timeout(&address, DIAL)) {
            Ok(stream) => return Ok(stream),
            Err(err) => last = err,
        }
    }
    Err(last)
}

fn send(mut stream: &TcpStream, message: &Message) -> io::Result<()> {
    let text = serde_json::to_vec(message)?;
    let len = u32::try_from(text.len())
        .ok()
        .filter(|&len| len <= MAX_FRAME);
    let len = len.ok_or_else(|| io::Error::other("the state is too large"))?;
    let mut frame = Vec::with_capacity(text.len() + 4);
    frame.extend(len.to_le_bytes());
    frame.extend(text);
    stream.write_all(&frame)
}

fn receive(mut stream: &TcpStream) -> io::Result<Message> {
    let mut len = [0; 4];
    stream.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len);
    if len > MAX_FRAME {
        return Err(io::Error::other("a frame is too long"));
    }
    let mut text = Vec::new();
    stream.take(u64::from(len)).read_to_end(&mut text)?;
    if text.len() < len as usize {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    serde_json::from_slice(&text).map_err(io::Error::other)
}

pub(crate) fn listen_address() -> SocketAddr {
    ([127, 0, 0, 1], PORT).into()
}

#[cfg(test)]
mod tests;
