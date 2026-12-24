//! The spaces and tabs of a machine belong to the machine (ADR 0040): each pytty that shows
//! the machine shows the same ones. `tyttyy` on the machine keeps them as the document
//! `spaces` and tells every client when it changes.
//!
//! The layout of this pytty stays what the frontends read. After each change of the layout,
//! [`Workspace::sync_shared_spaces`] writes the document. When another client wrote it, the
//! changes of both are merged ([`document::merge`]) and the layout follows. Only tabs whose
//! programs run in `tyttyy` on the machine of their space are shared. What a window shows now
//! (its space, tab, focus and zoom) is its own.

mod document;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use pytty_pty::tyttyy::{SessionLifecycle, SessionSummary, TyttyyConnection};
use pytty_vt::GridSize;

use self::document::{SharedNode, SharedSpace, SharedTab, Spaces, merge};
use super::{PaneStart, SpawnOptions, Window, Workspace, WorkspaceEvent};
use crate::layout::{
    ArrangedSpace, Axis, Node, PaneId, SpaceId, SplitId, Tab, TabId, WindowId, WindowLayout,
};
use crate::session::Result;

const DOCUMENT: &str = "spaces";
/// The least time between two writes: a drag of a divider changes the layout all the time.
const WRITE_PAUSE: Duration = Duration::from_millis(100);
/// After an error of a host that is connected.
const RETRY: Duration = Duration::from_secs(5);
/// How long the start of a frontend waits for the spaces of this computer.
const FIRST_READ: Duration = Duration::from_secs(5);

type Machine = Option<String>;

/// What this pytty knows of the documents of the machines.
#[derive(Default)]
pub(super) struct SharedSpaces {
    links: BTreeMap<Machine, Link>,
    /// The last document of each machine that this pytty and the machine both had, also while
    /// there is no connection. `session.toml` keeps it with the layout.
    bases: BTreeMap<Machine, Spaces>,
    space_ids: HashMap<SpaceId, String>,
    tab_ids: HashMap<TabId, String>,
    /// The panes of a restore, with the session that each one had. Its program can have ended
    /// since, or the restore started another one: until the document is read, the tab is the
    /// one with the old session.
    restored: HashMap<PaneId, (Machine, String)>,
    /// The layout changed since the last look.
    pub(super) dirty: bool,
    /// The app quits: its panes go, and the tabs of the machines stay.
    ended: AtomicBool,
}

impl SharedSpaces {
    pub(super) fn end(&self) {
        self.ended.store(true, Ordering::Release);
    }

    /// For `session.toml`: the machine and its document.
    pub(super) fn saved(&self) -> Vec<(Machine, String)> {
        let text = |spaces| serde_json::to_string(spaces).unwrap_or_default();
        let bases = self.bases.iter();
        bases
            .map(|(machine, spaces)| (machine.clone(), text(spaces)))
            .collect()
    }

    pub(super) fn restore(&mut self, saved: impl IntoIterator<Item = (Machine, String)>) {
        for (machine, text) in saved {
            if let Ok(spaces) = serde_json::from_str(&text) {
                self.bases.insert(machine, spaces);
            }
        }
    }
}

/// The document of one machine, through its connection. A thread asks the machine: the UI
/// thread does not wait for a network.
struct Link {
    conn: Arc<TyttyyConnection>,
    /// [`TyttyyConnection::generation`] at the last read. Another one: changes can be missed.
    generation: Option<u64>,
    /// The version of the base; `None` until the document was read.
    version: Option<u64>,
    /// The sessions that the document names and the machine does not know: it was started
    /// again, and the pytty that restores there has not opened the tabs yet. They stay in the
    /// document. (The machine knows a session that ended for some time.)
    asleep: HashSet<String>,
    /// What the thread writes now.
    writes: Option<Spaces>,
    retry: Option<Instant>,
    asks: Sender<Ask>,
    news: Arc<Mutex<VecDeque<News>>>,
}

enum Ask {
    Read,
    Write { base: u64, spaces: Spaces },
}

enum News {
    Document {
        version: u64,
        spaces: Spaces,
        running: HashMap<String, SessionSummary>,
        ended: HashSet<String>,
    },
    Written(u64),
    /// Another client was first. Its document comes next.
    Refused,
    Failed,
}

fn read(conn: &Arc<TyttyyConnection>) -> std::io::Result<News> {
    let document = conn.document(DOCUMENT)?;
    let spaces = if document.version == 0 {
        Spaces::default()
    } else {
        serde_json::from_slice(&document.data)?
    };
    // After the document: a session that it names and that is not here has ended.
    let sessions = conn.sessions()?.into_iter();
    let (running, ended): (Vec<_>, Vec<_>) =
        sessions.partition(|s| s.state == SessionLifecycle::Running);
    Ok(News::Document {
        version: document.version,
        spaces,
        running: running.into_iter().map(|s| (s.id.clone(), s)).collect(),
        ended: ended.into_iter().map(|s| s.id).collect(),
    })
}

fn work(
    conn: &Weak<TyttyyConnection>,
    asks: &Receiver<Ask>,
    news: &Mutex<VecDeque<News>>,
    wake: &impl Fn(),
) {
    while let Ok(ask) = asks.recv() {
        let Some(conn) = conn.upgrade() else { return };
        let tell = |item| {
            news.lock().push_back(item);
            wake();
        };
        let result = match ask {
            Ask::Read => read(&conn).map(Some),
            Ask::Write { base, spaces } => serde_json::to_vec(&spaces)
                .map_err(Into::into)
                .and_then(|data| conn.replace_document(DOCUMENT, base, &data))
                .and_then(|written| match written {
                    Ok(version) => {
                        tell(News::Written(version));
                        std::thread::sleep(WRITE_PAUSE);
                        Ok(None)
                    }
                    Err(_) => {
                        tell(News::Refused);
                        read(&conn).map(Some)
                    }
                }),
        };
        match result {
            Ok(Some(item)) => tell(item),
            Ok(None) => {}
            Err(err) => {
                log::warn!("the spaces of {}: {err}", conn.host());
                tell(News::Failed);
            }
        }
    }
}

fn host_name(machine: Option<&str>) -> &str {
    machine.unwrap_or("local")
}

/// A tab of this pytty as the document has it.
struct LocalTab {
    id: TabId,
    title: Option<String>,
    nodes: Vec<SharedNode>,
}

impl Workspace {
    fn is_sharing(&self) -> bool {
        self.shows_spaces && !self.shared.ended.load(Ordering::Acquire)
    }

    /// The windows whose spaces of `machine` are shared.
    fn sharing_windows(&self, machine: Option<&str>) -> Vec<WindowId> {
        let shares = |w: &&Window| {
            self.spaces_unavailable(w.id).is_none() && (machine.is_none() || self.shows_machines)
        };
        self.windows.iter().filter(shares).map(|w| w.id).collect()
    }

    /// In `poll_events`: bring the layout and the documents of the machines together.
    pub(super) fn sync_shared_spaces(&mut self) {
        if !self.is_sharing() {
            return;
        }
        self.link_shared_spaces();
        let mut dirty = std::mem::take(&mut self.shared.dirty);
        let machines: Vec<Machine> = self.shared.links.keys().cloned().collect();
        for machine in &machines {
            loop {
                let link = &self.shared.links[machine];
                let Some(item) = link.news.lock().pop_front() else {
                    break;
                };
                self.take_shared_news(machine, item);
                dirty = true;
            }
        }
        if dirty {
            for machine in &machines {
                self.write_shared_spaces(machine);
            }
        }
    }

    /// A link for each connection to a machine that keeps documents, and a read for each one
    /// that is new.
    fn link_shared_spaces(&mut self) {
        let hosts = &self.processes.tyttyy_hosts;
        self.shared.links.retain(|machine, link| {
            let conn = hosts.get(host_name(machine.as_deref()));
            conn.is_some_and(|conn| Arc::ptr_eq(conn, &link.conn))
        });
        for (host, conn) in hosts {
            let machine = (host != "local").then(|| host.clone());
            if machine.is_some() && !self.shows_machines
                || !conn.is_connected()
                || !conn.supports_documents()
            {
                continue;
            }
            let link = self.shared.links.entry(machine).or_insert_with(|| {
                let (asks, asked) = channel();
                let news = Arc::new(Mutex::new(VecDeque::new()));
                let changed = asks.clone();
                conn.on_document_change(move |name, _| {
                    // The thread reads it again: then no older version comes after a newer one.
                    if name == DOCUMENT {
                        let _ = changed.send(Ask::Read);
                    }
                });
                let (weak, told) = (Arc::downgrade(conn), news.clone());
                let (notifier, pending) = (self.notifier.clone(), self.notify_pending.clone());
                let thread = std::thread::Builder::new().name("pytty-spaces".into());
                let wake = move || super::space_name::wake(&notifier, &pending);
                if let Err(err) = thread.spawn(move || work(&weak, &asked, &told, &wake)) {
                    log::warn!("the spaces of {host} are not shared: {err}");
                }
                Link {
                    conn: conn.clone(),
                    generation: None,
                    version: None,
                    asleep: HashSet::new(),
                    writes: None,
                    retry: None,
                    asks,
                    news,
                }
            });
            let generation = conn.generation();
            if link.generation != Some(generation)
                && link.retry.is_none_or(|at| at <= Instant::now())
            {
                link.generation = Some(generation);
                link.version = None;
                let _ = link.asks.send(Ask::Read);
            }
        }
    }

    fn take_shared_news(&mut self, machine: &Machine, item: News) {
        let link = self.link_mut(machine);
        match item {
            News::Failed => {
                link.writes = None;
                link.version = None;
                link.generation = None;
                link.retry = Some(Instant::now() + RETRY);
            }
            News::Refused => link.writes = None,
            News::Written(version) => {
                if let Some(spaces) = link.writes.take() {
                    link.version = Some(version);
                    self.shared.bases.insert(machine.clone(), spaces);
                }
            }
            News::Document {
                version,
                spaces,
                running,
                ended,
            } => {
                // A read that was on its way before our own write.
                if link.version == Some(version) {
                    return;
                }
                if self.sharing_windows(machine.as_deref()).is_empty() {
                    return;
                }
                let base = self.shared.bases.get(machine).cloned().unwrap_or_default();
                // The pytty of the machine itself has restored its tabs: the others are gone.
                let restores = machine.is_none() && self.checkpoint.has_dir();
                let named = base
                    .tabs()
                    .chain(spaces.tabs())
                    .flat_map(SharedTab::sessions);
                let asleep: HashSet<String> = named
                    .filter(|id| !restores && !running.contains_key(*id) && !ended.contains(*id))
                    .map(str::to_owned)
                    .collect();
                self.link_mut(machine).asleep.clone_from(&asleep);
                let mine = self.local_spaces(machine.as_deref(), &[&base, &spaces]);
                let here: HashSet<&str> = (mine.tabs().flat_map(SharedTab::sessions))
                    .filter(|session| !asleep.contains(*session))
                    .collect();
                let here: HashSet<&str> = (self.shared.restored.values())
                    .filter(|(of, _)| of == machine)
                    .map(|(_, session)| &**session)
                    .chain(here)
                    .collect();
                let alive = |session: &str| here.contains(session) || running.contains_key(session);
                let merged = merge(&base, &mine, &spaces.with_sessions(&asleep, alive));
                if merged != mine {
                    let shown = merged.with_sessions(&HashSet::new(), alive);
                    let stay: HashSet<&str> = merged.tabs().map(|tab| &*tab.id).collect();
                    self.arrange_shared(machine.as_deref(), &shown, &stay, &running);
                }
                let ended = |ws: &Self, pane| {
                    let session = ws.session(pane);
                    session.is_some_and(|s| s.tyttyy_running_identity().is_none())
                };
                let mut restored = std::mem::take(&mut self.shared.restored);
                restored.retain(|pane, (of, _)| of != machine || ended(self, *pane));
                self.shared.restored = restored;
                let link = self.link_mut(machine);
                link.version = Some(version);
                self.shared.bases.insert(machine.clone(), spaces);
                self.mark_checkpoint_dirty();
            }
        }
    }

    fn link_mut(&mut self, machine: &Machine) -> &mut Link {
        self.shared
            .links
            .get_mut(machine)
            .expect("a linked machine")
    }

    /// Write the spaces of `machine` when the layout is not what the machine has.
    fn write_shared_spaces(&mut self, machine: &Machine) {
        let link = &self.shared.links[machine];
        // The answer to a write comes back here.
        let (Some(version), None) = (link.version, &link.writes) else {
            return;
        };
        // An app with no window (macOS) closed nothing on the machine.
        if self.sharing_windows(machine.as_deref()).is_empty() {
            return;
        }
        let base = self.shared.bases.get(machine).cloned().unwrap_or_default();
        let mine = self.local_spaces(machine.as_deref(), &[&base]);
        if mine == base {
            return;
        }
        let link = self.link_mut(machine);
        link.writes = Some(mine.clone());
        let _ = link.asks.send(Ask::Write {
            base: version,
            spaces: mine,
        });
    }

    /// The `tyttyy` session of `pane` on `machine`.
    fn session_on(&self, machine: Option<&str>, pane: PaneId) -> Option<String> {
        if let Some((of, session)) = self.shared.restored.get(&pane)
            && of.as_deref() == machine
        {
            return Some(session.clone());
        }
        let (host, session) = self.session(pane)?.tyttyy_running_identity()?;
        (host == host_name(machine)).then_some(session)
    }

    /// A restore opened `pane` for a tab that had the session `was` (its host and id).
    pub(super) fn restored_shared_pane(&mut self, pane: PaneId, was: Option<(String, String)>) {
        let now = self.session(pane).and_then(|s| s.tyttyy_running_identity());
        if let Some((host, was)) = was
            && now.is_none_or(|(now, _)| now == host)
        {
            let machine = (host != "local").then_some(host);
            self.shared.restored.insert(pane, (machine, was));
        }
    }

    pub(super) fn forget_shared_pane(&mut self, pane: PaneId) {
        self.shared.restored.remove(&pane);
    }

    /// The splits of `tab` with its panes on `machine`; empty when it has none.
    fn shared_nodes(&self, machine: Option<&str>, tab: &Tab) -> Vec<SharedNode> {
        fn add(node: &Node, sessions: &HashMap<PaneId, String>, nodes: &mut Vec<SharedNode>) {
            match node {
                Node::Pane(pane) => nodes.push(SharedNode::Session {
                    session: sessions[pane].clone(),
                }),
                Node::Split {
                    axis,
                    ratio,
                    first,
                    second,
                    ..
                } => {
                    nodes.push(SharedNode::Split {
                        horizontal: *axis == Axis::Horizontal,
                        share: (ratio * 1000.0).round().clamp(0.0, 1000.0) as u16,
                    });
                    add(first, sessions, nodes);
                    add(second, sessions, nodes);
                }
            }
        }
        let mut nodes = Vec::new();
        if self.is_tmux_tab(tab.id()) {
            return nodes;
        }
        let sessions: HashMap<PaneId, String> = (tab.panes().into_iter())
            .filter_map(|pane| Some((pane, self.session_on(machine, pane)?)))
            .collect();
        let root = tab.root().clone();
        if let Some(root) = root.retain_panes(&|pane| sessions.contains_key(&pane)) {
            add(&root, &sessions, &mut nodes);
        }
        nodes
    }

    /// The layout of this pytty as a document. A space or tab that is new here gets the id
    /// that it has in one of `known`, when it is there.
    fn local_spaces(&mut self, machine: Option<&str>, known: &[&Spaces]) -> Spaces {
        let mut found = Vec::new();
        let mut pinned = HashSet::new();
        let link = self.shared.links.get(&machine.map(str::to_owned));
        let asleep = link.map(|link| link.asleep.clone()).unwrap_or_default();
        for window in self.sharing_windows(machine) {
            let layout = &self.window(window).expect("a window").layout;
            let pin = layout.pinned().map(|pin| pin.panes()).unwrap_or_default();
            pinned.extend(pin.iter().filter_map(|p| self.session_on(machine, *p)));
            for at in layout.spaces_of_machine(machine) {
                let space = &layout.spaces()[at];
                let tabs = space.manual_tabs().into_iter().map(|tab| LocalTab {
                    id: tab.id(),
                    title: tab.title.clone(),
                    nodes: self.shared_nodes(machine, tab),
                });
                let tabs: Vec<LocalTab> = tabs.filter(|tab| !tab.nodes.is_empty()).collect();
                if !tabs.is_empty() {
                    found.push((space.id(), space.name.clone(), tabs));
                }
            }
        }
        let ids = &mut self.shared;
        name_tabs(&mut ids.tab_ids, &found, known);
        name_spaces(&mut ids.space_ids, &ids.tab_ids, &found, known);
        // A session in two tabs of this pytty (the same one opened twice) is one tab.
        let mut used = HashSet::new();
        let spaces = found.into_iter().map(|(id, name, tabs)| SharedSpace {
            id: ids.space_ids[&id].clone(),
            name,
            tabs: tabs
                .into_iter()
                .map(|tab| SharedTab {
                    id: ids.tab_ids[&tab.id].clone(),
                    title: tab.title,
                    nodes: tab.nodes,
                })
                .filter(|tab| used.insert(tab.id.clone()))
                .collect(),
        });
        let mut spaces: Vec<SharedSpace> = spaces.collect();
        spaces.retain(|space| !space.tabs.is_empty());
        // A pinned pane is in no tab here. For the others it stays the tab that it was, as a
        // tab does that no client can show now.
        let no_tab = |session: &str| pinned.contains(session) || asleep.contains(session);
        for (index, old) in (known.first().into_iter())
            .flat_map(|known| &known.spaces)
            .enumerate()
        {
            for (at, tab) in old.tabs.iter().enumerate() {
                if used.contains(&tab.id) || !tab.sessions().all(no_tab) {
                    continue;
                }
                let found = spaces.iter().position(|space| space.id == old.id);
                let space = found.unwrap_or_else(|| {
                    let index = index.min(spaces.len());
                    let tabs = Vec::new();
                    spaces.insert(
                        index,
                        SharedSpace {
                            tabs,
                            ..old.clone()
                        },
                    );
                    index
                });
                let tabs = &mut spaces[space].tabs;
                tabs.insert(at.min(tabs.len()), tab.clone());
            }
        }
        Spaces { spaces }
    }

    /// Make the layout that of `shared`: open the tabs that are new, let the ones go that
    /// another client closed (those not in `stay`), and put all in their order.
    fn arrange_shared(
        &mut self,
        machine: Option<&str>,
        shared: &Spaces,
        stay: &HashSet<&str>,
        running: &HashMap<String, SessionSummary>,
    ) {
        let windows = self.sharing_windows(machine);
        let last =
            (windows.iter().copied()).max_by_key(|id| self.window(*id).map_or(0, |w| w.focused_at));
        let Some(last) = last else { return };
        let shown = |ws: &Self| -> HashSet<PaneId> {
            let layouts = windows.iter().filter_map(|id| ws.window(*id));
            layouts.flat_map(|w| w.layout.panes()).collect()
        };
        let before = shown(self);
        let mut panes: HashMap<String, PaneId> = (before.iter())
            .filter_map(|pane| Some((self.session_on(machine, *pane)?, *pane)))
            .collect();
        let pinned: HashSet<PaneId> = (windows.iter())
            .filter_map(|id| self.window(*id)?.layout.pinned().map(|pin| pin.panes()))
            .flatten()
            .collect();

        // Where each tab and space of the document is here.
        let mut tabs_here: HashMap<&str, (WindowId, TabId)> = HashMap::new();
        let mut spaces_here: HashMap<&str, (WindowId, SpaceId)> = HashMap::new();
        let mut gone: HashMap<WindowId, Vec<TabId>> = HashMap::new();
        let wanted: HashSet<&str> = shared.tabs().map(|tab| &*tab.id).collect();
        for &window in &windows {
            let layout = &self.window(window).expect("a window").layout;
            for at in layout.spaces_of_machine(machine) {
                let space = &layout.spaces()[at];
                if let Some(id) = self.shared.space_ids.get(&space.id()) {
                    spaces_here.insert(id, (window, space.id()));
                }
                for tab in space.tabs() {
                    let Some(id) = self.shared.tab_ids.get(&tab.id()) else {
                        continue;
                    };
                    let whole = (tab.panes().into_iter())
                        .all(|pane| self.session_on(machine, pane).is_some());
                    if wanted.contains(&**id) {
                        tabs_here.insert(id, (window, tab.id()));
                    } else if whole && !stay.contains(&**id) && !self.is_tmux_tab(tab.id()) {
                        gone.entry(window).or_default().push(tab.id());
                    }
                }
            }
        }

        let mut changes: HashMap<WindowId, Change> = HashMap::new();
        let mut moves: Vec<(TabId, SpaceId)> = Vec::new();
        let (mut new_spaces, mut new_tabs) = (Vec::new(), Vec::new());
        let (tabs_here, spaces_here) = (own(&tabs_here), own(&spaces_here));
        for space in &shared.spaces {
            let here = spaces_here.get(&space.id).copied().unwrap_or_else(|| {
                let mut with_tab = space.tabs.iter().filter_map(|tab| tabs_here.get(&tab.id));
                let window = with_tab.next().map_or(last, |(window, _)| *window);
                let id = SpaceId::new();
                new_spaces.push((id, space.id.clone()));
                (window, id)
            });
            let (window, space_id) = here;
            let mut tabs = Vec::new();
            for tab in &space.tabs {
                let old = tabs_here.get(&tab.id).copied();
                let same = old.is_some_and(|(window, id)| {
                    let layout = &self.window(window).expect("a window").layout;
                    let tab_here = layout.tab_index(id).and_then(|at| layout.tab(at));
                    tab_here.is_some_and(|here| {
                        let whole = (here.panes().into_iter())
                            .all(|pane| self.session_on(machine, pane).is_some());
                        let nodes = self.shared_nodes(machine, here);
                        // A tab with only ended programs shows those that came after them.
                        nodes == tab.nodes || !whole && !nodes.is_empty()
                    })
                });
                let pinned_here =
                    |session| panes.get(session).is_some_and(|pane| pinned.contains(pane));
                if old.is_none() && tab.sessions().all(pinned_here) {
                    continue;
                }
                let root = (!same)
                    .then(|| {
                        let mut nodes = tab.nodes.iter();
                        self.shared_tree(machine, window, &mut nodes, &mut panes, running)
                    })
                    .flatten();
                match (old, root) {
                    (Some((from, id)), root) => {
                        let change = changes.entry(from).or_default();
                        change.tabs.push((id, tab.title.clone(), root));
                        if from == window {
                            tabs.push(id);
                        } else {
                            moves.push((id, space_id));
                        }
                    }
                    (None, Some(root)) => {
                        let mut new = Tab::from_root(root, None, None);
                        new.title.clone_from(&tab.title);
                        new_tabs.push((new.id(), tab.id.clone()));
                        tabs.push(new.id());
                        changes.entry(window).or_default().new.push(new);
                    }
                    (None, None) => {}
                }
            }
            let arranged = ArrangedSpace {
                id: space_id,
                name: space.name.clone(),
                tabs,
            };
            changes.entry(window).or_default().spaces.push(arranged);
        }
        self.shared.space_ids.extend(new_spaces);
        self.shared.tab_ids.extend(new_tabs);

        for &window in &windows {
            let change = changes.remove(&window).unwrap_or_default();
            let gone = gone.remove(&window).unwrap_or_default();
            let emptied = change.spaces.iter().all(|space| space.tabs.is_empty());
            self.change_layout(window, |layout| change.make(layout, machine, &gone));
            // Each of its tabs was closed on another client.
            let layout = &self.window(window).expect("a window").layout;
            if emptied && !gone.is_empty() && self.windows.len() > 1 {
                let left = |id: &TabId| layout.tab_index(*id).is_some();
                if layout.tab_count() == gone.iter().filter(|id| left(id)).count() {
                    self.windows.retain(|w| w.id != window);
                    self.push(WorkspaceEvent::WindowClosed(window));
                }
            }
        }
        for (tab, space) in moves {
            self.move_tab_to_space(tab, space);
        }
        for window in &windows {
            let Some(layout) = self.window(*window).map(|w| w.layout.panes()) else {
                continue;
            };
            for pane in layout {
                if let Some(state) = self.panes.get_mut(&pane) {
                    state.window = *window;
                }
            }
        }
        for pane in before.difference(&shown(self)) {
            // The program runs on: another client closed the tab, and ends it or not.
            // The program that a restore started in place of one that ended goes with it.
            let was = self.shared.restored.get(pane).map(|(_, was)| was);
            let new = |now: (String, String)| was.is_some_and(|was| *was != now.1);
            if let Some(session) = self.session(*pane)
                && !session.tyttyy_running_identity().is_some_and(new)
            {
                session.detach_tyttyy();
            }
            self.drop_pane(*pane);
        }
    }

    /// The splits of a tab of the document, with a new pane for each session that has none.
    /// A session that cannot be shown is left out.
    fn shared_tree(
        &mut self,
        machine: Option<&str>,
        window: WindowId,
        nodes: &mut std::slice::Iter<'_, SharedNode>,
        panes: &mut HashMap<String, PaneId>,
        running: &HashMap<String, SessionSummary>,
    ) -> Option<Node> {
        match nodes.next()? {
            SharedNode::Session { session } => {
                if let Some(pane) = panes.get(session) {
                    return Some(Node::Pane(*pane));
                }
                match self.open_session(machine, window, running.get(session)?) {
                    Ok(pane) => {
                        panes.insert(session.clone(), pane);
                        Some(Node::Pane(pane))
                    }
                    Err(err) => {
                        log::warn!("session {session}: {err}");
                        None
                    }
                }
            }
            SharedNode::Split { horizontal, share } => {
                let first = self.shared_tree(machine, window, nodes, panes, running);
                let second = self.shared_tree(machine, window, nodes, panes, running);
                match (first, second) {
                    (Some(first), Some(second)) => Some(Node::Split {
                        id: SplitId::new(),
                        axis: if *horizontal {
                            Axis::Horizontal
                        } else {
                            Axis::Vertical
                        },
                        ratio: f32::from(*share) / 1000.0,
                        first: Box::new(first),
                        second: Box::new(second),
                    }),
                    (first, second) => first.or(second),
                }
            }
        }
    }

    /// A pane, in no tab yet, that shows a session which runs on `machine`.
    pub(super) fn open_session(
        &mut self,
        machine: Option<&str>,
        window: WindowId,
        session: &SessionSummary,
    ) -> Result<PaneId> {
        let spawn = SpawnOptions {
            host: Some(host_name(machine).to_owned()),
            session: Some(session.id.clone()),
            cwd: session.cwd.as_ref().map(Into::into),
            ..SpawnOptions::default()
        };
        // Its own size: another client can show it now.
        let size = GridSize::new(session.size.cols, session.size.rows);
        let start = match machine {
            Some(_) => PaneStart::AttachLater,
            None => PaneStart::AttachTyttyy(PaneId::new(), None),
        };
        let pane = self.spawn_pane_with(window, size, None, &spawn, start)?;
        if let Some(state) = self.panes.get_mut(&pane) {
            state.adopted = true;
        }
        Ok(pane)
    }

    /// Open a window with the spaces of this computer that its other clients have, for a
    /// frontend that has no saved windows of its own. When there are none, the window has a new
    /// terminal, as [`Workspace::open_window`]. It waits for `tyttyy` for a short time.
    pub fn open_shared_window(&mut self) -> Result<WindowId> {
        let shared = self
            .local_sessions()
            .filter(|conn| conn.supports_documents());
        let News::Document {
            spaces, running, ..
        } = shared
            .and_then(|conn| {
                let (tell, told) = channel();
                std::thread::spawn(move || drop(tell.send(read(&conn))));
                told.recv_timeout(FIRST_READ).ok()?.ok()
            })
            .unwrap_or(News::Failed)
        else {
            return self.open_window(None);
        };
        let spaces = spaces.with_sessions(&HashSet::new(), |session| running.contains_key(session));
        let window = WindowId::new();
        for tab in spaces.tabs() {
            let mut nodes = tab.nodes.iter();
            let mut panes = HashMap::new();
            let root = self.shared_tree(None, window, &mut nodes, &mut panes, &running);
            let Some(root) = root else { continue };
            let layout = WindowLayout::from_tab(Tab::from_root(root, None, None));
            let font_size = self.config.font.size;
            self.windows.push(Window::new(window, layout, font_size));
            self.push(WorkspaceEvent::WindowOpened(window));
            self.push(WorkspaceEvent::LayoutChanged(window));
            // The other tabs come as those of another client.
            return Ok(window);
        }
        self.open_window(None)
    }

    /// Leave the programs of all panes running in `tyttyy`, without a saved session: the end of
    /// a frontend that started with [`Workspace::open_shared_window`].
    pub fn leave_shared_sessions(&self) {
        self.shared.end();
        for pane in self.panes.values() {
            pane.session.detach_tyttyy();
        }
    }

    /// Whether the spaces of this computer are those of its other clients now. A session that
    /// is in none of its tabs then has no place yet.
    pub fn knows_shared_spaces(&self) -> bool {
        let link = self.shared.links.get(&None);
        link.is_some_and(|link| link.version.is_some())
    }
}

fn own<T: Copy>(map: &HashMap<&str, T>) -> HashMap<String, T> {
    map.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect()
}

/// What changes in one window.
#[derive(Default)]
struct Change {
    spaces: Vec<ArrangedSpace>,
    /// Tabs that are there: the title, and the splits when they changed.
    tabs: Vec<(TabId, Option<String>, Option<Node>)>,
    new: Vec<Tab>,
}

impl Change {
    fn make(self, layout: &mut WindowLayout, machine: Option<&str>, gone: &[TabId]) -> bool {
        let mut changed = false;
        for (id, title, root) in self.tabs {
            let Some(tab) = layout.tab_index(id).and_then(|at| layout.tab_mut(at)) else {
                continue;
            };
            changed |= tab.title != title || root.is_some();
            tab.title = title;
            if let Some(root) = root {
                tab.set_root(root);
            }
        }
        layout.arrange(machine, self.spaces, self.new, gone) | changed
    }
}

type Found = [(SpaceId, Option<String>, Vec<LocalTab>)];

fn name_tabs(ids: &mut HashMap<TabId, String>, found: &Found, known: &[&Spaces]) {
    let sessions = |tab: &LocalTab| -> Vec<String> {
        let tab = SharedTab {
            nodes: tab.nodes.clone(),
            ..SharedTab::default()
        };
        tab.sessions().map(str::to_owned).collect()
    };
    let tabs = || found.iter().flat_map(|(_, _, tabs)| tabs);
    let mut used: HashSet<String> = tabs().filter_map(|t| ids.get(&t.id).cloned()).collect();
    for tab in tabs() {
        if ids.contains_key(&tab.id) {
            continue;
        }
        let own = sessions(tab);
        let mut same = known.iter().flat_map(|known| known.tabs());
        let same = same.find(|other| {
            !used.contains(&other.id) && other.sessions().any(|id| own.iter().any(|own| own == id))
        });
        // Each client gives a new tab the same id, so a session that two of them open at the
        // same time is one tab.
        let id = same.map_or_else(|| own[0].clone(), |same| same.id.clone());
        used.insert(id.clone());
        ids.insert(tab.id, id);
    }
}

fn name_spaces(
    ids: &mut HashMap<SpaceId, String>,
    tab_ids: &HashMap<TabId, String>,
    found: &Found,
    known: &[&Spaces],
) {
    let mut used: HashSet<String> = (found.iter())
        .filter_map(|(id, ..)| ids.get(id).cloned())
        .collect();
    for (space, name, tabs) in found {
        if ids.contains_key(space) {
            continue;
        }
        let tabs: Vec<&String> = tabs.iter().map(|tab| &tab_ids[&tab.id]).collect();
        let free = || {
            let spaces = known.iter().flat_map(|known| &known.spaces);
            spaces.filter(|other| !used.contains(&other.id))
        };
        let common = |other: &SharedSpace| {
            let tabs = other.tabs.iter().filter(|tab| tabs.contains(&&tab.id));
            tabs.count()
        };
        let same = free()
            .find(|other| name.is_some() && other.name == *name)
            .or_else(|| {
                let with_tabs = free().filter(|other| common(other) > 0);
                with_tabs.max_by_key(|other| common(other))
            });
        let id = same.map_or_else(
            || {
                let taken = |id: &String| {
                    let mut all = known.iter().flat_map(|known| &known.spaces);
                    used.contains(id) || all.any(|space| space.id == *id)
                };
                let numbers = (1..).map(|n| match n {
                    1 => format!("s{}", tabs[0]),
                    n => format!("s{}-{n}", tabs[0]),
                });
                numbers
                    .into_iter()
                    .find(|id| !taken(id))
                    .expect("a free id")
            },
            |same| same.id.clone(),
        );
        used.insert(id.clone());
        ids.insert(*space, id);
    }
}
