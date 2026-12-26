//! The spaces and tabs of this pytty and those of the other members of its cluster are the same
//! (docs/cluster.md). The network and the merge are in [`crate::cluster`]; here the layout
//! becomes changes of the shared state, and the state becomes the layout.
//!
//! The layout has no log of what the user did: the changes are the difference between the
//! layout now and the layout after the last look at the state. A session leaves a tab for all
//! only when the user closed it here or its program ended. News from another member take a tab
//! away, but never end a program: that is the work of the member where the user closed it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use pytty_pty::tyttyy::{SessionLifecycle, SessionSummary, TyttyyConnection};
use pytty_vt::GridSize;

use super::views::ViewKind;
use super::{PaneStart, SpawnOptions, Window, Workspace, WorkspaceEvent};
use crate::cluster::net::{Node, Settings, host_of, is_numeric};
use crate::cluster::servers::{self, Server};
use crate::cluster::state::{
    Edit, Fate, SharedNode, SharedSpace, SharedTab, Spaces, State, session_ref, sessions, split_ref,
};
use crate::cluster::{ClusterMember, ClusterSetup, own_name};
use crate::config::TabOrder;
use crate::layout::{
    Axis, Node as Tree, PaneId, Space, SpaceId, SplitId, Tab, TabId, WindowId, WindowLayout,
};

/// The port of `tyttyy listen` on each member.
const SESSIONS_PORT: u16 = 9092;
/// How long a session that runs in no tab waits for one: the member that started it says
/// where it belongs.
const GRACE: Duration = Duration::from_secs(1);
/// A session that could not be shown is tried again after this.
const RETRY: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(super) struct Shared {
    setup: ClusterSetup,
    found: Found,
    /// The state directory. None: the launch is not done yet ([`Workspace::start_cluster`]).
    dir: Option<PathBuf>,
    node: Option<Arc<Node>>,
    /// The name of this computer for the others.
    name: String,
    tabs: HashMap<TabId, String>,
    spaces: HashMap<SpaceId, String>,
    /// The layout after the last look at the state. None: the first look is still to come.
    base: Option<Spaces>,
    /// Dynamic reported pane titles after the last look at the state.
    base_titles: BTreeMap<String, Option<String>>,
    /// The layout changed since then.
    dirty: bool,
    /// The panes that close now close because of news.
    applies: bool,
    /// Why sessions left the layout.
    fates: BTreeMap<String, Fate>,
    lists: Arc<Mutex<Vec<List>>>,
    /// The connection of each host whose list was asked for, by its count.
    listed: HashMap<String, u64>,
    /// The size of each running session that was found.
    sizes: HashMap<String, GridSize>,
    /// Running sessions that may be in no tab, and when they get one.
    waiting: HashMap<String, Instant>,
    failed: HashMap<String, Instant>,
    /// The machines that the other members told about ([`Workspace::learnt_servers`]).
    servers: BTreeSet<String>,
    /// Panes that a restore gave a new program, because the session that they had is gone.
    replaced: Vec<(PaneId, String, String)>,
    /// No window was open since the launch, or news closed the last one: the first tab of
    /// another member opens one.
    awaits_window: bool,
    count: u64,
}

/// What the app knows and the config does not ([`Workspace::set_cluster_found`]).
#[derive(Default)]
struct Found {
    name: Option<String>,
    address: Option<String>,
    peers: Vec<String>,
}

/// The sessions of a host at a moment.
struct List {
    host: String,
    /// Those that the state had in a tab before the question.
    known: Vec<String>,
    running: Vec<SessionSummary>,
}

fn host_of_machine(machine: Option<&str>) -> &str {
    machine.unwrap_or("local")
}

impl Workspace {
    /// How this pytty reaches the other members, when it is not a program with a Tailscale next
    /// to it. Call it one time, before the restore at launch.
    pub fn set_cluster_setup(&mut self, setup: ClusterSetup) {
        self.shared.setup = setup;
    }

    /// What the app finds out about this device and the others while it runs. The settings of
    /// `[cluster]` win over the name; `address` is the tailnet name or IP of this device, and
    /// `peers` come to those of the config.
    pub fn set_cluster_found(
        &mut self,
        name: Option<String>,
        address: Option<String>,
        peers: Vec<String>,
    ) {
        self.shared.found = Found {
            name,
            address,
            peers,
        };
        self.cluster_changed();
    }

    /// Take a connection of another member that the app accepted, after it checked that the
    /// device is one of the user. `address`: the tailnet name or IP of the device. It does not
    /// wait. Without `[cluster]` the connection closes.
    pub fn cluster_accept(&self, stream: TcpStream, address: String) {
        if let Some(node) = &self.shared.node {
            node.accept(stream, address);
        }
    }

    pub(super) fn redial_members(&self) {
        if let Some(node) = &self.shared.node {
            node.dial_now();
        }
    }

    /// The other members that this one knows, by name.
    pub fn cluster_members(&self) -> Vec<ClusterMember> {
        let members = self.shared.node.iter().flat_map(|node| node.members());
        let mut members: Vec<_> = members
            .map(|(member, connected)| ClusterMember {
                name: member.name,
                address: member.address,
                connected,
            })
            .collect();
        members.sort_by(|a, b| a.name.cmp(&b.name));
        members
    }

    /// Why this pytty does not take part, for people.
    pub fn cluster_problem(&self) -> Option<String> {
        let problem = self.shared.node.as_ref()?.problem();
        // A phone has no sessions of its own, and does not listen.
        let is_computer = self.shared.setup.listen.is_some();
        problem.or_else(|| {
            let missing = is_computer && !self.processes.local_tyttyy;
            missing.then(|| "tyttyy is not installed: the tabs of this computer stay here".into())
        })
    }

    pub(super) fn is_clustered(&self) -> bool {
        self.shared.node.is_some()
    }

    /// Whether the sessions of `tyttyy` belong to all members: quitting ends none of them.
    pub(super) fn shares_sessions(&self) -> bool {
        self.config.cluster.enabled
    }

    pub(super) fn shared_layout_changed(&mut self) {
        self.shared.dirty = true;
    }

    /// At the end of the restore: from now on the config decides.
    pub(super) fn start_cluster(&mut self, dir: Option<PathBuf>, opened: &mut Vec<WindowId>) {
        self.shared.dir = self.shared.setup.dir.clone().or(dir);
        self.shared.awaits_window = true;
        self.cluster_changed();
        if self.is_clustered() {
            self.sync_shared();
            *opened = self.windows();
        }
    }

    /// The config or what the app found changed.
    pub(super) fn cluster_changed(&mut self) {
        let config = &self.config.cluster;
        if !config.enabled {
            if self.shared.node.take().is_some() {
                self.shared.base = None;
                self.shared.base_titles.clear();
                self.shared.listed.clear();
                self.forget_servers();
                self.spaces_revision += 1;
            }
            return;
        }
        let Some(dir) = self.shared.dir.clone() else {
            return;
        };
        let found = &self.shared.found;
        let mut peers = config.peers.clone();
        peers.extend(found.peers.iter().cloned());
        peers.retain(|peer| !peer.trim().is_empty());
        let settings = Settings {
            name: own_name(&self.config, found.name.as_deref()),
            owner: config.owner.trim().to_owned(),
            peers,
            address: found.address.clone(),
            servers: servers::of_config(&self.config.hosts),
        };
        if self.shared.name != settings.name {
            self.shared.name.clone_from(&settings.name);
            self.shared.base = None;
            self.shared.base_titles.clear();
            self.shared.tabs.clear();
            self.shared.spaces.clear();
        }
        if let Some(node) = &self.shared.node {
            node.set(settings);
            return;
        }
        let setup = ClusterSetup {
            dir: Some(dir),
            ..self.shared.setup.clone()
        };
        let (notifier, pending) = (self.notifier.clone(), self.notify_pending.clone());
        let wake = move || super::space_name::wake(&notifier, &pending);
        self.shared.node = Some(Arc::new(Node::start(setup, settings, wake)));
        self.share_windows();
        self.forget_servers();
        self.reach_members();
        self.connect_machines();
        self.shared.dirty = true;
    }

    /// The members that are machines of this pytty.
    pub(super) fn member_machines(&self) -> Vec<String> {
        let members = self.shared.node.iter().flat_map(|node| node.members());
        let mut names: Vec<String> = members.map(|(member, _)| member.name).collect();
        names.retain(|name| *name != self.shared.name && !name.is_empty());
        names.sort_unstable();
        names.dedup();
        names
    }

    /// The machines with only `tyttyy` that other members have in their config. An own entry and
    /// a member with the same name win.
    fn learnt_servers(&self) -> Vec<Server> {
        let Some(node) = &self.shared.node else {
            return Vec::new();
        };
        let members = self.member_machines();
        let own = self.own_machine.as_ref().map(|own| &own.host);
        let mut servers = node.servers();
        servers.retain(|Server { name, .. }| {
            *name != self.shared.name
                && Some(name) != own
                && !members.contains(name)
                && !self.config.hosts.iter().any(|host| host.name == *name)
        });
        servers
    }

    /// The machines that this pytty knows from the cluster: the members, then their servers.
    pub(super) fn shared_machines(&self) -> Vec<String> {
        let mut names = self.member_machines();
        let mut servers: Vec<_> = self.learnt_servers().into_iter().map(|s| s.name).collect();
        servers.sort_unstable();
        names.extend(servers);
        names
    }

    /// The connections to the servers that are in the config of no member any more go with their
    /// last session.
    fn forget_servers(&mut self) {
        let now: BTreeSet<String> = self.learnt_servers().into_iter().map(|s| s.name).collect();
        let before = std::mem::replace(&mut self.shared.servers, now);
        let members = self.member_machines();
        for name in before.difference(&self.shared.servers) {
            let stays =
                members.contains(name) || self.config.hosts.iter().any(|host| host.name == *name);
            if !stays && let Some(conn) = self.processes.tyttyy_hosts.remove(name) {
                conn.keep_for_sessions();
                self.shared.listed.remove(name);
            }
        }
    }

    /// The transport to a machine that this pytty knows from the cluster. `None`: it is not one.
    /// An error, when it has no address that is safe to use: the name alone would start `ssh`.
    pub(super) fn shared_transport(&self, name: &str) -> crate::Result<Option<Vec<String>>> {
        let transport = self.member_transport(name).or_else(|| {
            let mut servers = self.learnt_servers().into_iter();
            let server = servers.find(|server| server.name == name)?;
            Some(vec!["tcp".to_owned(), server.address])
        });
        if transport.is_none() && name.starts_with('-') {
            // From a tab of another member: `ssh` would take it as an option.
            let why = format!("{name} is not the name of a machine");
            return Err(crate::Error::Spawn(std::io::Error::other(why)));
        }
        if transport.is_none() && self.member_machines().iter().any(|member| member == name) {
            let why = format!("{name} has no address in the tailnet yet");
            return Err(crate::Error::Spawn(std::io::Error::other(why)));
        }
        Ok(transport)
    }

    /// The transport to the sessions of the member `name`.
    pub(super) fn member_transport(&self, name: &str) -> Option<Vec<String>> {
        let members = self.shared.node.as_ref()?.members().into_iter();
        let mut members = members.filter(|(member, _)| member.name == name);
        let address = members.find_map(|(member, _)| member.address)?;
        // Nothing checks where a name leads: a device with a Funnel has a public address too.
        if self.shared.setup.dial.is_none() && !is_numeric(&address) {
            return None;
        }
        let address = format!("{}:{SESSIONS_PORT}", host_of(&address));
        Some(vec!["tcp".to_owned(), address])
    }

    /// Use the addresses of the members that are known now. The panes of the last run can ask for
    /// a connection before the cluster starts, and a member can get another address.
    fn reach_members(&self) {
        for (name, conn) in &self.processes.tyttyy_hosts {
            if name != "local"
                && !self.config.hosts.iter().any(|host| host.name == *name)
                && let Ok(Some(transport)) = self.shared_transport(name)
            {
                conn.set_transport(transport);
            }
        }
    }

    /// The name that the other members have for `machine`.
    pub(super) fn shared_machine(&self, machine: Option<&str>) -> String {
        let own = self.own_machine.as_ref().map(|own| &*own.host);
        let machine = machine.filter(|name| Some(*name) != own);
        machine.unwrap_or(&self.shared.name).to_owned()
    }

    /// The machine with a shared name. The outer `None`: this pytty does not know it, and does
    /// not show it.
    pub(super) fn machine_of_shared(&self, name: &str) -> Option<Option<String>> {
        if name == self.shared.name {
            return Some(self.own_machine.as_ref().map(|own| own.host.clone()));
        }
        let known = self.config.hosts.iter().any(|host| host.name == name)
            || self.processes.tyttyy_hosts.contains_key(name)
            || self.shared_machines().iter().any(|machine| machine == name);
        known.then(|| Some(name.to_owned()))
    }

    /// The shared name of a session of `host`.
    fn ref_of(&self, (host, id): (String, String)) -> String {
        let machine = super::machines::machine_of_host(&host);
        session_ref(&self.shared_machine(machine.as_deref()), &id)
    }

    fn running_ref(&self, pane: PaneId) -> Option<String> {
        let identity = self.session(pane)?.tyttyy_running_identity()?;
        Some(self.ref_of(identity))
    }

    /// `pane` goes: the user closed it, or its program ended.
    pub(super) fn note_closed(&mut self, pane: PaneId) {
        if !self.is_clustered() || self.shared.applies {
            return;
        }
        let Some(session) = self.session(pane) else {
            return;
        };
        let ended = session.exit_status().is_some();
        if let Some(identity) = session.tyttyy_identity() {
            let fate = if ended { Fate::Ended } else { Fate::Closed };
            let session = self.ref_of(identity);
            self.shared.fates.insert(session, fate);
            self.shared.dirty = true;
        }
    }

    /// While restoring: `pane` had the session `was`, and starts a new program when that one is
    /// gone.
    pub(super) fn note_restored(&mut self, pane: PaneId, was: (String, String)) {
        if self.shares_sessions() {
            let same = self.session(pane).and_then(|s| s.tyttyy_running_identity());
            if same.as_ref() != Some(&was) {
                self.shared.replaced.push((pane, was.0, was.1));
            }
        }
    }

    /// On quit: the programs belong to the other members too. Only the sessions of windows of
    /// this pytty alone (the hotkey window) and of the panes that the user closed end.
    pub(super) fn leave_shared_sessions(&self) {
        if !self.is_clustered() {
            return;
        }
        for state in self.panes.values().filter(|p| self.shares(p.window)) {
            state.session.detach_tyttyy();
        }
    }

    pub(super) fn shared_reported_title_changed(&self, pane: PaneId) -> bool {
        if !self.is_clustered() {
            return false;
        }
        let Some(state) = self.panes.get(&pane) else {
            return false;
        };
        if !self.shares(state.window) {
            return false;
        }
        let Some(sref) = self.running_ref(pane) else {
            return false;
        };
        let current = state.session.reported_title();
        match self.shared.base_titles.get(&sref) {
            Some(old) => old != &current,
            None => current.is_some(),
        }
    }

    fn shared_reported_titles(&self, layout: &WindowLayout) -> BTreeMap<String, Option<String>> {
        let mut titles = BTreeMap::new();
        for pane in layout.panes() {
            let Some(sref) = self.running_ref(pane) else {
                continue;
            };
            let title = self.session(pane).and_then(|s| s.reported_title());
            titles.entry(sref).or_insert(title);
        }
        titles
    }

    /// In `poll_events`: bring the changes of the layout into the state, and the state into the
    /// layout.
    pub(super) fn sync_shared(&mut self) {
        let Some(node) = self.shared.node.clone() else {
            return;
        };
        let news = node.take_news();
        if news {
            self.forget_servers();
            self.reach_members();
            self.connect_machines();
            self.spaces_revision += 1;
        }
        let found = self.look_for_sessions(&node);
        if !news && !found && !std::mem::take(&mut self.shared.dirty) {
            return;
        }
        self.shared.dirty = false;
        self.end_replaced(&node);
        let layout = self.shared_layout();
        let is_first = self.shared.base.is_none();
        let mine = match (is_first, &layout) {
            (true, Some(layout)) => self.first_look(&node, layout),
            (_, Some(layout)) => self.shared_spaces(layout, &node),
            (_, None) => Spaces::default(),
        };
        let (base, base_titles) = match self.shared.base.take() {
            Some(base) => (base, std::mem::take(&mut self.shared.base_titles)),
            None => {
                node.with(|state, _| ((state.spaces(), state.session_titles()), State::default()))
            }
        };
        let mut mine_titles = layout
            .as_ref()
            .map(|layout| self.shared_reported_titles(layout))
            .unwrap_or_default();
        if is_first {
            // Do not overwrite an existing cluster reported title with `None` when joining or
            // restarting before the peer's title has been applied locally.
            for (sref, title) in &mut mine_titles {
                if title.is_none()
                    && let Some(Some(existing)) = base_titles.get(sref)
                {
                    *title = Some(existing.clone());
                }
            }
        }
        self.note_ended_and_aside(layout.as_ref());
        let fates = std::mem::take(&mut self.shared.fates);
        let pinned = self.pinned_refs(layout.as_ref());
        // A session of a pane always has a tab: it does not matter what went wrong.
        let own: Vec<String> = mine.sessions().map(str::to_owned).collect();
        let (all, gone, titles) = node.with(|state, clock| {
            let mut new = state.edit(
                &Edit {
                    base: &base,
                    mine: &mine,
                    fates: &fates,
                    pinned: &pinned,
                    base_titles: &base_titles,
                    mine_titles: &mine_titles,
                },
                clock,
            );
            for session in own {
                if !state.is_gone(&session) && !state.owners().contains_key(&*session) {
                    new.merge(state.adopt(&session));
                }
            }
            let gone = state.sessions.keys().filter(|id| state.is_gone(id));
            let gone: HashSet<String> = gone.cloned().collect();
            ((state.spaces(), gone, state.session_titles()), new)
        });
        self.show_shared(&all, &gone, &titles, &pinned, layout);
        let after = self.shared_layout();
        self.shared.base_titles = after
            .as_ref()
            .map(|layout| self.shared_reported_titles(layout))
            .unwrap_or_default();
        let after = after.map(|layout| self.shared_spaces(&layout, &node));
        self.shared.base = Some(after.unwrap_or_default());
        self.shared.dirty = false;
    }

    /// The layout of the shared set.
    fn shared_layout(&self) -> Option<WindowLayout> {
        let window = self.current_view()?;
        let layout = &self.window(window)?.layout;
        (!layout.is_empty()).then(|| layout.clone())
    }

    fn pinned_refs(&self, layout: Option<&WindowLayout>) -> HashSet<String> {
        let pinned = layout.and_then(WindowLayout::pinned);
        let panes = pinned.into_iter().flat_map(|pinned| pinned.panes());
        panes.filter_map(|pane| self.running_ref(pane)).collect()
    }

    /// A pane whose program ended can stay open to tell so. The hotkey window is of this pytty
    /// alone.
    fn note_ended_and_aside(&mut self, layout: Option<&WindowLayout>) {
        let mut notes = Vec::new();
        for pane in layout.into_iter().flat_map(WindowLayout::panes) {
            let ended = |s: &&crate::Session| s.exit_status().is_some();
            let session = self.session(pane).filter(ended);
            if let Some(identity) = session.and_then(|s| s.tyttyy_identity()) {
                notes.push((self.ref_of(identity), Fate::Ended));
            }
        }
        for (&pane, state) in &self.panes {
            if !self.shares(state.window)
                && let Some(session) = self.running_ref(pane)
            {
                notes.push((session, Fate::Aside));
            }
        }
        self.shared.fates.extend(notes);
    }

    // ---- the layout as shared spaces ------------------------------------------------

    /// The nodes of a tree, without the panes that have no session of `tyttyy` or one that is
    /// in `seen` already.
    fn shared_nodes(&self, root: &Tree, seen: &mut HashSet<String>) -> Vec<SharedNode> {
        let mut nodes = Vec::new();
        let mut parts = vec![root];
        while let Some(part) = parts.pop() {
            match part {
                Tree::Pane(pane) => {
                    let session = self.running_ref(*pane);
                    let session = session.filter(|session| seen.insert(session.clone()));
                    nodes.push(SharedNode::Session {
                        session: session.unwrap_or_default(),
                    });
                }
                Tree::Split {
                    axis,
                    ratio,
                    first,
                    second,
                    ..
                } => {
                    nodes.push(SharedNode::Split {
                        horizontal: *axis == Axis::Horizontal,
                        share: (ratio * 1000.0).round().clamp(1.0, 999.0) as u16,
                    });
                    parts.extend([&**second, &**first]);
                }
            }
        }
        let tab = SharedTab {
            nodes,
            ..SharedTab::default()
        };
        let space = SharedSpace {
            tabs: vec![tab],
            ..SharedSpace::default()
        };
        let kept = Spaces(vec![space]).with_sessions(|session| !session.is_empty());
        let mut tabs = kept.0.into_iter().flat_map(|space| space.tabs);
        tabs.next().map(|tab| tab.nodes).unwrap_or_default()
    }

    /// The layout as the other members know it, without the pinned panes and what has no
    /// session of `tyttyy`. New tabs and spaces get their ids.
    fn shared_spaces(&mut self, layout: &WindowLayout, node: &Node) -> Spaces {
        let mut seen = HashSet::new();
        let mut spaces = Vec::new();
        for space in layout.spaces() {
            let mut tabs = Vec::new();
            for tab in space.manual_tabs() {
                let nodes = self.shared_nodes(tab.root(), &mut seen);
                if nodes.is_empty() {
                    continue;
                }
                let id = self.id_of_tab(tab.id(), &nodes, node);
                let title = tab.title.clone();
                tabs.push(SharedTab { id, title, nodes });
            }
            if tabs.is_empty() {
                continue;
            }
            spaces.push(SharedSpace {
                id: self.id_of_space(space.id(), node),
                machine: self.shared_machine(space.machine()),
                name: space.name.clone(),
                tabs,
            });
        }
        Spaces(spaces)
    }

    fn id_of_tab(&mut self, tab: TabId, nodes: &[SharedNode], node: &Node) -> String {
        if let Some(id) = self.shared.tabs.get(&tab) {
            return id.clone();
        }
        // The id that another member gives a tab when it finds the session first.
        let first = sessions(nodes).next();
        let first = first.unwrap_or_default().to_owned();
        let used: HashSet<&String> = self.shared.tabs.values().collect();
        let id = node.with(|state, _| {
            let numbers = (1u32..).map(|n| match n {
                1 => first.clone(),
                n => format!("{first}+{n}"),
            });
            let mut free = numbers
                .into_iter()
                .filter(|id| !state.tabs.contains_key(id) && !used.contains(id));
            (free.next().expect("a free id"), State::default())
        });
        self.shared.tabs.insert(tab, id.clone());
        id
    }

    fn id_of_space(&mut self, space: SpaceId, node: &Node) -> String {
        if let Some(id) = self.shared.spaces.get(&space) {
            return id.clone();
        }
        self.shared.count += 1;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let now = now.map_or(0, |now| now.as_millis());
        let id = format!("{}/{now:x}+{}", node.id(), self.shared.count);
        self.shared.spaces.insert(space, id.clone());
        id
    }

    /// The first look at the state, after the launch or after `[cluster]` was turned on. The
    /// tabs that the state has are as the state says, and the rest of the layout is new.
    fn first_look(&mut self, node: &Node, layout: &WindowLayout) -> Spaces {
        let (mut all, owners, gone) = node.with(|state, _| {
            let owners = state.owners().into_iter();
            let owners: HashMap<String, String> = owners
                .map(|(session, tab)| (session.to_owned(), tab.to_owned()))
                .collect();
            let gone = state.sessions.keys().filter(|id| state.is_gone(id));
            let gone: HashSet<String> = gone.cloned().collect();
            ((state.spaces(), owners, gone), State::default())
        });
        self.shared.tabs.clear();
        self.shared.spaces.clear();
        let (mut used_tabs, mut used_spaces) = (HashSet::new(), HashSet::new());
        let mut seen = HashSet::new();
        for space in layout.spaces() {
            let machine = self.shared_machine(space.machine());
            let mut home = None;
            let mut new = Vec::new();
            for tab in space.manual_tabs() {
                let nodes = self.shared_nodes(tab.root(), &mut seen);
                let owner = sessions(&nodes).find_map(|session| owners.get(session));
                if let Some(owner) = owner {
                    if used_tabs.insert(owner.clone()) {
                        self.shared.tabs.insert(tab.id(), owner.clone());
                    }
                    let has = |space: &&SharedSpace| space.tabs.iter().any(|t| t.id == *owner);
                    let at = all.0.iter().find(has).filter(|at| at.machine == machine);
                    home = home.or(at.map(|at| at.id.clone()));
                } else if !sessions(&nodes).all(|s| gone.contains(s)) {
                    new.push((tab, nodes));
                }
            }
            let named = |other: &&SharedSpace| {
                other.machine == machine && other.name.is_some() && other.name == space.name
            };
            let home = home.or_else(|| all.0.iter().find(named).map(|space| space.id.clone()));
            let home = home.filter(|home| used_spaces.insert(home.clone()));
            if let Some(home) = &home {
                self.shared.spaces.insert(space.id(), home.clone());
            }
            if new.is_empty() {
                continue;
            }
            let id = self.id_of_space(space.id(), node);
            let tabs: Vec<SharedTab> = new
                .into_iter()
                .map(|(tab, nodes)| SharedTab {
                    id: self.id_of_tab(tab.id(), &nodes, node),
                    title: tab.title.clone(),
                    nodes,
                })
                .collect();
            match all.0.iter_mut().find(|space| space.id == id) {
                Some(space) => space.tabs.extend(tabs),
                None => all.0.push(SharedSpace {
                    id,
                    machine,
                    name: space.name.clone(),
                    tabs,
                }),
            }
        }
        all
    }

    // ---- shared spaces as the layout ------------------------------------------------

    /// Make the layout of the shared set `all`. The sessions of machines that this pytty does
    /// not know stay away; panes without a session of `tyttyy` stay where they are.
    fn show_shared(
        &mut self,
        all: &Spaces,
        gone: &HashSet<String>,
        titles: &BTreeMap<String, Option<String>>,
        pinned: &HashSet<String>,
        layout: Option<WindowLayout>,
    ) {
        let mut panes: HashMap<String, PaneId> = HashMap::new();
        for pane in layout.iter().flat_map(WindowLayout::panes) {
            if let Some(session) = self.running_ref(pane) {
                panes.entry(session).or_insert(pane);
            }
        }
        let mut known: HashMap<&str, bool> = HashMap::new();
        for session in all.sessions() {
            let machine = split_ref(session).0;
            let is_known = || self.machine_of_shared(machine).is_some();
            known.entry(machine).or_insert_with(is_known);
        }
        let shown = all.with_sessions(|session| {
            !pinned.contains(session)
                && (panes.contains_key(session) || known[split_ref(session).0])
        });
        if shown.0.is_empty() && layout.is_none() {
            return;
        }
        let window = self.current_view().unwrap_or_default();
        let old_tabs: HashMap<TabId, Tab> = (layout.iter())
            .flat_map(WindowLayout::all_tabs)
            .map(|tab| (tab.id(), tab.clone()))
            .collect();
        let old_spaces = layout.as_ref().map_or(&[][..], WindowLayout::spaces);

        let mut spaces: Vec<Space> = Vec::new();
        for space in &shown.0 {
            let machine = self.machine_of_shared(&space.machine);
            // Its tabs can be on a machine that is known although the space is not.
            let machine = machine.unwrap_or_else(|| Some(space.machine.clone()));
            let id = key_of(&self.shared.spaces, &space.id).unwrap_or_else(|| {
                let id = SpaceId::new();
                self.shared.spaces.insert(id, space.id.clone());
                id
            });
            let mut tabs = Vec::new();
            for tab in &space.tabs {
                let known_as = key_of(&self.shared.tabs, &tab.id);
                let old = known_as.and_then(|id| old_tabs.get(&id));
                let mut made = match old {
                    Some(old)
                        if self.shared_nodes(old.root(), &mut HashSet::new()) == tab.nodes =>
                    {
                        old.clone()
                    }
                    _ => {
                        let nodes = &mut tab.nodes.iter();
                        let Some(root) = self.tree_of(nodes, window, old, &mut panes, titles)
                        else {
                            continue;
                        };
                        match old {
                            // What only this pytty has stays in its tab.
                            Some(old) => old.with_root(self.with_own_panes(root, old)),
                            None => Tab::from_root(root, None, None),
                        }
                    }
                };
                made.title.clone_from(&tab.title);
                self.shared.tabs.insert(made.id(), tab.id.clone());
                tabs.push(made);
            }
            if let Some(mut made) = Space::with_id(id, tabs, 0) {
                made.name.clone_from(&space.name);
                spaces.push(made.on_machine(machine));
            }
        }

        // The tabs of this pytty alone (tmux, the fallback daemon, a program that ended).
        for (at, space) in old_spaces.iter().enumerate() {
            let own: Vec<(usize, Tab)> = (space.manual_tabs().into_iter().enumerate())
                .filter(|(_, tab)| {
                    tab.panes()
                        .iter()
                        .all(|&pane| self.running_ref(pane).is_none())
                })
                .map(|(index, tab)| (index, tab.clone()))
                .collect();
            if own.is_empty() {
                continue;
            }
            match spaces.iter_mut().find(|made| made.id() == space.id()) {
                Some(made) => {
                    let mut tabs: Vec<Tab> = made.manual_tabs().into_iter().cloned().collect();
                    for (index, tab) in own {
                        tabs.insert(index.min(tabs.len()), tab);
                    }
                    let machine = made.machine().map(str::to_owned);
                    let name = made.name.take();
                    let with = Space::with_id(space.id(), tabs, 0).expect("tabs");
                    *made = with.on_machine(machine);
                    made.name = name;
                }
                None => {
                    let tabs = own.into_iter().map(|(_, tab)| tab).collect();
                    let mut made = Space::with_id(space.id(), tabs, 0).expect("tabs");
                    made.name.clone_from(&space.name);
                    let made = made.on_machine(space.machine().map(str::to_owned));
                    spaces.insert(at.min(spaces.len()), made);
                }
            }
        }
        // The machines keep their order.
        let order = |machine: Option<&str>| {
            let place = old_spaces
                .iter()
                .position(|space| space.machine() == machine);
            (place.unwrap_or(usize::MAX), machine.is_some())
        };
        spaces.sort_by_key(|space| order(space.machine()));

        let made = WindowLayout::from_spaces(spaces, 0);
        let made = made.map(|mut made| {
            if let Some(pinned) = layout.as_ref().and_then(WindowLayout::pinned) {
                made.set_pinned(pinned.clone());
            }
            if self.config.window.tab_order == TabOrder::Attention {
                let group = |id| self.panes.get(&id).map(|p| p.attention).unwrap_or_default();
                made.order_tabs(group);
            }
            made
        });
        let stay: HashSet<PaneId> = made.iter().flat_map(WindowLayout::panes).collect();
        match made {
            Some(made) if layout.is_some() => {
                self.show_in_all(&made, None);
            }
            Some(made) => self.open_window_of_news(window, made),
            None => {}
        }
        // The programs of the panes that left go on, if they still run.
        for &pane in &stay {
            let Some(sref) = self.running_ref(pane) else {
                continue;
            };
            if let Some(shared_title) = titles.get(&sref)
                && let Some(session) = self.session(pane)
            {
                session.set_reported_title(shared_title.clone());
            }
        }
        self.shared.applies = true;
        for pane in layout.iter().flat_map(WindowLayout::panes) {
            if stay.contains(&pane) {
                continue;
            }
            let was = self.running_ref(pane).unwrap_or_default();
            log::debug!(
                "{was}: another member took it away ({})",
                gone.contains(&was)
            );
            if let Some(session) = self.session(pane) {
                session.detach_tyttyy();
            }
            self.drop_pane(pane);
        }
        self.shared.applies = false;
        if stay.is_empty() {
            self.close_empty_window(window);
            self.shared.awaits_window = true;
        }
    }

    /// The tabs of the others came while no window was open.
    fn open_window_of_news(&mut self, id: WindowId, layout: WindowLayout) {
        let shows = std::mem::take(&mut self.shared.awaits_window);
        let mut window = Window::new(id, layout, self.config.font.size);
        if !shows {
            window.kind = ViewKind::Hidden;
        }
        self.windows.push(window);
        self.remember_machine_space(id);
        self.sync_broadcast(id);
        if shows {
            self.push(WorkspaceEvent::WindowOpened(id));
        }
        self.push(WorkspaceEvent::LayoutChanged(id));
    }

    /// The tree of the next nodes, with new panes for sessions that no pane shows. Splits that
    /// `old` has at the same place keep their ids. `None`: no session of it can be shown.
    fn tree_of<'a>(
        &mut self,
        nodes: &mut impl Iterator<Item = &'a SharedNode>,
        window: WindowId,
        old: Option<&Tab>,
        panes: &mut HashMap<String, PaneId>,
        titles: &BTreeMap<String, Option<String>>,
    ) -> Option<Tree> {
        self.part_of(nodes, window, old.map(Tab::root), panes, titles)
    }

    fn part_of<'a>(
        &mut self,
        nodes: &mut impl Iterator<Item = &'a SharedNode>,
        window: WindowId,
        old: Option<&Tree>,
        panes: &mut HashMap<String, PaneId>,
        titles: &BTreeMap<String, Option<String>>,
    ) -> Option<Tree> {
        match nodes.next()? {
            SharedNode::Session { session } => {
                let pane = match panes.get(session) {
                    Some(&pane) => pane,
                    None => {
                        let reported_title = titles.get(session).and_then(|t| t.as_deref());
                        self.open_shared_session(window, session, reported_title)?
                    }
                };
                panes.insert(session.clone(), pane);
                Some(Tree::Pane(pane))
            }
            SharedNode::Split { horizontal, share } => {
                let axis = match horizontal {
                    true => Axis::Horizontal,
                    false => Axis::Vertical,
                };
                let (id, parts) = match old {
                    Some(Tree::Split {
                        id,
                        axis: was,
                        first,
                        second,
                        ..
                    }) if *was == axis => (*id, Some((&**first, &**second))),
                    _ => (SplitId::new(), None),
                };
                let first = self.part_of(nodes, window, parts.map(|p| p.0), panes, titles);
                let second = self.part_of(nodes, window, parts.map(|p| p.1), panes, titles);
                match (first, second) {
                    (Some(first), Some(second)) => Some(Tree::Split {
                        id,
                        axis,
                        ratio: f32::from(*share) / 1000.0,
                        first: Box::new(first),
                        second: Box::new(second),
                    }),
                    (first, second) => first.or(second),
                }
            }
        }
    }

    /// `root`, the new tree of `tab`, with the panes of `tab` that no other member knows.
    fn with_own_panes(&self, root: Tree, tab: &Tab) -> Tree {
        let own = tab.panes().into_iter();
        let own = own.filter(|&pane| self.panes.contains_key(&pane));
        let own = own.filter(|&pane| self.running_ref(pane).is_none());
        own.fold(root, |root, pane| Tree::Split {
            id: SplitId::new(),
            axis: Axis::Vertical,
            ratio: 0.5,
            first: Box::new(root),
            second: Box::new(Tree::Pane(pane)),
        })
    }

    /// A pane for a session that another member shows. It does not wait for another machine.
    fn open_shared_session(
        &mut self,
        window: WindowId,
        session: &str,
        reported_title: Option<&str>,
    ) -> Option<PaneId> {
        let now = Instant::now();
        if self.shared.failed.get(session).is_some_and(|&at| now < at) {
            return None;
        }
        let (machine, id) = split_ref(session);
        let machine = self.machine_of_shared(machine)?;
        let spawn = SpawnOptions {
            host: Some(host_of_machine(machine.as_deref()).to_owned()),
            session: Some(id.to_owned()),
            ..SpawnOptions::default()
        };
        let usual = GridSize::new(self.config.window.columns, self.config.window.rows);
        // Its own size: another member can show it now.
        let size = self.shared.sizes.get(session).copied().unwrap_or(usual);
        let start = match machine {
            Some(_) => PaneStart::AttachLater,
            None => PaneStart::AttachTyttyy(PaneId::from_raw(0), None),
        };
        match self.spawn_pane_inner(window, size, None, &spawn, start, reported_title) {
            Ok(pane) => {
                if let Some(state) = self.panes.get_mut(&pane) {
                    state.adopted = true;
                }
                self.shared.failed.remove(session);
                Some(pane)
            }
            Err(err) => {
                log::warn!("the session {session} cannot be shown: {err}");
                self.shared.failed.insert(session.to_owned(), now + RETRY);
                None
            }
        }
    }

    // ---- the sessions that run --------------------------------------------------------

    /// Ask the hosts what runs, and look at the answers: a running session in no tab gets one,
    /// one that the user closed here ends, and one that is gone leaves its tab. `true`: the
    /// state changed.
    fn look_for_sessions(&mut self, node: &Arc<Node>) -> bool {
        self.ask_for_lists(node);
        let now = Instant::now();
        let mut changed = false;
        let members = self.member_machines();
        let lists = std::mem::take(&mut *self.shared.lists.lock());
        for list in lists {
            let machine = super::machines::machine_of_host(&list.host);
            let name = self.shared_machine(machine.as_deref());
            let refs = list.running.iter().map(|s| session_ref(&name, &s.id));
            let running: HashSet<String> = refs.collect();
            // The pytty of a member knows best what it can start again.
            if machine.is_none() || !members.contains(&name) {
                let ended = list.known.iter().filter(|id| !running.contains(*id));
                for session in ended {
                    changed |= node.with(|state, clock| {
                        if state.is_gone(session) {
                            return (false, State::default());
                        }
                        log::info!("the session {session} is gone");
                        (true, state.set_fate(session, Fate::Ended, clock))
                    });
                }
            }
            for session in list.running {
                self.found_session(node, &list.host, &session, now);
            }
        }
        if self.moves_tabs() {
            return changed;
        }
        let due = |at: &Instant| *at <= now;
        let ready: Vec<String> = (self.shared.waiting.iter())
            .filter(|(_, at)| due(at))
            .map(|(session, _)| session.clone())
            .collect();
        for session in ready {
            self.shared.waiting.remove(&session);
            // It waits for Undo Close, or this pytty is about to say where it is.
            if self.has_shared_session(&session) {
                continue;
            }
            changed |= node.with(|state, _| {
                if state.is_gone(&session) || state.owners().contains_key(&*session) {
                    return (false, State::default());
                }
                (true, state.adopt(&session))
            });
        }
        changed
    }

    /// Sessions that `tyttyy` told about. `false`: there is no cluster.
    pub(super) fn found_shared_sessions(&mut self, found: &[(String, SessionSummary)]) -> bool {
        let Some(node) = self.shared.node.clone() else {
            return false;
        };
        let now = Instant::now();
        for (host, session) in found {
            self.found_session(&node, host, session, now);
        }
        true
    }

    /// `session` runs on `host`.
    fn found_session(
        &mut self,
        node: &Arc<Node>,
        host: &str,
        session: &SessionSummary,
        now: Instant,
    ) {
        let name = self.ref_of((host.to_owned(), session.id.clone()));
        let size = GridSize::new(session.size.cols, session.size.rows);
        self.shared.sizes.insert(name.clone(), size);
        let own = node.id();
        let (fate, owned) = node.with(|state, _| {
            let fate = state.fate(&name).cloned();
            let owned = state.owners().contains_key(&*name);
            ((fate, owned), State::default())
        });
        if let Some(fate) = fate
            && fate.is != Fate::Open
        {
            // The user closed it here while its machine was away.
            if fate.is == Fate::Closed
                && fate.at.1 == own
                && !self.has_shared_session(&name)
                && let Some(conn) = self.processes.tyttyy_hosts.get(host)
            {
                let (conn, id) = (conn.clone(), session.id.clone());
                in_background("tyttyy-end", move || {
                    if let Err(err) = conn.kill(&id, 1) {
                        log::warn!("a closed session did not end: {err}");
                    }
                });
            }
            return;
        }
        if !owned && !self.shared.waiting.contains_key(&name) {
            self.shared.waiting.insert(name, now + GRACE);
            let (notifier, pending) = (self.notifier.clone(), self.notify_pending.clone());
            in_background("cluster-grace", move || {
                std::thread::sleep(GRACE + Duration::from_millis(10));
                super::space_name::wake(&notifier, &pending);
            });
        }
    }

    /// A pane of this pytty shows it, or did and Undo Close can bring it back.
    fn has_shared_session(&self, session: &str) -> bool {
        let (machine, id) = split_ref(session);
        let machine = self.machine_of_shared(machine).flatten();
        self.has_session(host_of_machine(machine.as_deref()), id)
    }

    /// One time for each connection.
    fn ask_for_lists(&mut self, node: &Arc<Node>) {
        let hosts = self.processes.tyttyy_hosts.iter();
        let hosts: Vec<(String, Arc<TyttyyConnection>, u64)> = hosts
            .filter(|(_, conn)| conn.is_connected())
            .map(|(host, conn)| (host.clone(), conn.clone(), conn.generation()))
            .filter(|(host, _, count)| self.shared.listed.get(host) != Some(count))
            .collect();
        for (host, conn, count) in hosts {
            self.shared.listed.insert(host.clone(), count);
            let machine = super::machines::machine_of_host(&host);
            let name = self.shared_machine(machine.as_deref());
            let known = node.with(|state, _| {
                let owned = state.owners().into_keys();
                let known = owned.filter(|session| split_ref(session).0 == name);
                (known.map(str::to_owned).collect(), State::default())
            });
            let lists = self.shared.lists.clone();
            let (notifier, pending) = (self.notifier.clone(), self.notify_pending.clone());
            in_background("cluster-sessions", move || {
                match conn.sessions() {
                    Ok(mut running) => {
                        running.retain(|session| {
                            session.state == SessionLifecycle::Running && !session.receives_file()
                        });
                        lists.lock().push(List {
                            host,
                            known,
                            running,
                        });
                    }
                    Err(err) => log::warn!("the sessions of {host}: {err}"),
                }
                super::space_name::wake(&notifier, &pending);
            });
        }
    }

    /// The new programs of a restore take the places of the old ones in the shared tabs. When
    /// the user closed the old one on another computer, the new one ends too, if nobody used it.
    fn end_replaced(&mut self, node: &Node) {
        for (pane, host, id) in std::mem::take(&mut self.shared.replaced) {
            let was = self.ref_of((host.clone(), id.clone()));
            let closed = node.with(|state, _| {
                let closed = state.fate(&was).is_some_and(|fate| fate.is == Fate::Closed);
                (closed, State::default())
            });
            let Some(session) = self.session(pane) else {
                continue;
            };
            if session.had_input() || session.is_busy() {
                if !closed {
                    self.take_place(node, pane, &was);
                }
                continue;
            }
            if closed {
                self.close_pane(pane);
                continue;
            }
            self.take_place(node, pane, &was);
            // The news that it was closed can still come.
            self.shared.replaced.push((pane, host, id));
        }
    }

    fn take_place(&self, node: &Node, pane: PaneId, was: &str) {
        if let Some(now) = self.running_ref(pane) {
            node.with(|state, clock| ((), state.replace_session(was, &now, clock)));
        }
    }
}

fn key_of<K: Copy>(map: &HashMap<K, String>, value: &str) -> Option<K> {
    map.iter().find(|(_, id)| *id == value).map(|(&key, _)| key)
}

fn in_background(name: &str, run: impl FnOnce() + Send + 'static) {
    let thread = std::thread::Builder::new().name(name.to_owned());
    if let Err(err) = thread.spawn(run) {
        log::warn!("no thread: {err}");
    }
}

#[cfg(all(test, unix))]
mod tests;
