//! The spaces and tabs of all machines, as the members of a cluster keep them, and the merge
//! of the changes of two members (docs/cluster.md).
//!
//! Each field has the stamp of its last change, and the higher stamp wins. So the merge of two
//! states is the same in each order, and a change that comes twice changes nothing. Nothing is
//! taken out of a record to remove it: a session that ended has a record that says so, and a tab
//! that has no other session shows nowhere.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// How long the record of something that is gone stays: a member that was away for longer can
/// bring it back.
pub(crate) const KEPT: Duration = Duration::from_secs(30 * 24 * 3600);

/// When a field changed: milliseconds since 1970, but always later than all changes that the
/// member knew, and the member. The clock 0 is for what each member finds by itself
/// ([`State::adopt`]): any change of a user wins over it.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct Stamp(pub u64, pub String);

/// A field with its stamp. Two members never give one stamp to two values, but the order makes
/// the merge right for that too.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct Field<T> {
    pub at: Stamp,
    pub is: T,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct State {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub spaces: BTreeMap<String, SpaceRecord>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tabs: BTreeMap<String, TabRecord>,
    /// By [`session_ref`]: only those that are not simply running in a tab.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sessions: BTreeMap<String, SessionRecord>,
}

/// A change has only the fields that changed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SpaceRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Field<SpacePlace>>,
    /// The name that the user gave.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<Field<Option<String>>>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct SpacePlace {
    pub machine: String,
    /// The place among the spaces of the machine ([`between`]).
    pub order: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TabRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Field<TabPlace>>,
    /// The title that the user gave.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<Field<Option<String>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nodes: Option<Field<Vec<SharedNode>>>,
    /// The user marked the tab as a favorite.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favorite: Option<Field<bool>>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct TabPlace {
    pub space: String,
    /// The place among the tabs of the space ([`between`]).
    pub order: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SessionRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fate: Option<Field<Fate>>,
    /// Dynamic pane title reported out-of-band (e.g. `set-pane-title` IPC).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<Field<Option<String>>>,
}

/// Why a session is in no tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Fate {
    /// It is in a tab again (Undo Close).
    Open,
    /// Its program ended by itself.
    Ended,
    /// A user closed it. The member with the stamp ends the program.
    Closed,
    /// It runs where no other member shows it, such as in the hotkey window.
    Aside,
    /// Of a later version.
    #[serde(other)]
    Unknown,
}

/// The splits of a tab in pre-order: a split, its first part, then its second.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum SharedNode {
    Session {
        /// [`session_ref`].
        session: String,
    },
    Split {
        /// Side by side, else stacked.
        horizontal: bool,
        /// The share of the first part in parts of 1000: the same number for each member.
        share: u16,
    },
}

/// The name of a session for all members.
pub(crate) fn session_ref(machine: &str, id: &str) -> String {
    format!("{machine}/{id}")
}

/// The machine and the id of a [`session_ref`].
pub(crate) fn split_ref(session: &str) -> (&str, &str) {
    session.split_once('/').unwrap_or(("", session))
}

/// What the members show: the state without the stamps and without what is gone.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Spaces(pub Vec<SharedSpace>);

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SharedSpace {
    pub id: String,
    pub machine: String,
    pub name: Option<String>,
    pub tabs: Vec<SharedTab>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SharedTab {
    pub id: String,
    pub title: Option<String>,
    pub favorite: bool,
    pub nodes: Vec<SharedNode>,
}

impl SharedTab {
    pub fn sessions(&self) -> impl Iterator<Item = &str> {
        sessions(&self.nodes)
    }
}

pub(crate) fn sessions(nodes: &[SharedNode]) -> impl Iterator<Item = &str> {
    nodes.iter().filter_map(|node| match node {
        SharedNode::Session { session } => Some(session.as_str()),
        SharedNode::Split { .. } => None,
    })
}

impl Spaces {
    pub fn tabs(&self) -> impl Iterator<Item = &SharedTab> {
        self.0.iter().flat_map(|space| &space.tabs)
    }

    pub fn sessions(&self) -> impl Iterator<Item = &str> {
        self.tabs().flat_map(SharedTab::sessions)
    }

    pub fn space(&self, id: &str) -> Option<&SharedSpace> {
        self.0.iter().find(|space| space.id == id)
    }

    fn placed(&self) -> HashMap<&str, (&SharedSpace, &SharedTab)> {
        let mut placed = HashMap::new();
        for space in &self.0 {
            placed.extend(space.tabs.iter().map(|tab| (&*tab.id, (space, tab))));
        }
        placed
    }

    /// Without the sessions that `keep` does not want, and what is empty then.
    pub fn with_sessions(&self, keep: impl Fn(&str) -> bool) -> Self {
        let mut kept = self.clone();
        for space in &mut kept.0 {
            for tab in &mut space.tabs {
                tab.nodes = with_sessions(&tab.nodes, &keep);
            }
            space.tabs.retain(|tab| !tab.nodes.is_empty());
        }
        kept.0.retain(|space| !space.tabs.is_empty());
        kept
    }
}

/// `nodes` with the sessions that `keep` wants. Nodes that are no tree give nothing.
fn with_sessions(nodes: &[SharedNode], keep: impl Fn(&str) -> bool) -> Vec<SharedNode> {
    if !is_tree(nodes) {
        return Vec::new();
    }
    // From the end: the two parts of a split are ready when it comes.
    let mut parts: Vec<Vec<SharedNode>> = Vec::new();
    for node in nodes.iter().rev() {
        match node {
            SharedNode::Session { session } => {
                let kept = keep(session).then(|| node.clone());
                parts.push(kept.into_iter().collect());
            }
            SharedNode::Split { .. } => {
                let (first, second) = (parts.pop().unwrap(), parts.pop().unwrap());
                let mut both = Vec::with_capacity(first.len() + second.len() + 1);
                if !first.is_empty() && !second.is_empty() {
                    both.push(node.clone());
                }
                both.extend(first);
                both.extend(second);
                parts.push(both);
            }
        }
    }
    parts.pop().unwrap_or_default()
}

/// Whether `nodes` are one whole tree, not deeper than a layout can be.
fn is_tree(nodes: &[SharedNode]) -> bool {
    let mut wanted = 1usize;
    for node in nodes {
        if wanted == 0 {
            return false;
        }
        match node {
            SharedNode::Session { .. } => wanted -= 1,
            SharedNode::Split { .. } => wanted += 1,
        }
    }
    wanted == 0 && nodes.len() < 1000
}

/// The clock of a member.
#[derive(Clone, Debug)]
pub(crate) struct Clock {
    pub member: String,
    last: u64,
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_millis() as u64)
}

impl Clock {
    pub fn new(member: String) -> Self {
        Self { member, last: 0 }
    }

    pub fn stamp(&mut self) -> Stamp {
        self.last = self.last.saturating_add(1).max(now());
        Stamp(self.last, self.member.clone())
    }

    pub fn saw(&mut self, state: &State) {
        self.last = self.last.max(state.newest());
    }
}

/// Takes the later one into `mine`: what of `theirs` was new.
fn join<T: Ord + Clone>(mine: &mut Option<Field<T>>, theirs: Option<Field<T>>) -> Option<Field<T>> {
    if theirs <= *mine {
        return None;
    }
    mine.clone_from(&theirs);
    theirs
}

fn join_all<R: Default + PartialEq>(
    mine: &mut BTreeMap<String, R>,
    theirs: BTreeMap<String, R>,
    join: impl Fn(&mut R, R) -> R,
) -> BTreeMap<String, R> {
    let mut new = BTreeMap::new();
    for (id, record) in theirs {
        let record = join(mine.entry(id.clone()).or_default(), record);
        if record != R::default() {
            new.insert(id, record);
        }
    }
    new
}

fn stamp_of<T>(field: &Option<Field<T>>) -> u64 {
    field.as_ref().map_or(0, |field| field.at.0)
}

impl SpaceRecord {
    fn newest(&self) -> u64 {
        stamp_of(&self.place).max(stamp_of(&self.name))
    }
}

impl TabRecord {
    fn newest(&self) -> u64 {
        stamp_of(&self.place)
            .max(stamp_of(&self.title))
            .max(stamp_of(&self.nodes))
            .max(stamp_of(&self.favorite))
    }

    fn nodes(&self) -> &[SharedNode] {
        self.nodes.as_ref().map_or(&[], |nodes| &nodes.is)
    }
}

impl SessionRecord {
    fn newest(&self) -> u64 {
        stamp_of(&self.fate).max(stamp_of(&self.title))
    }
}

/// What the layout of a member changed since its last look at the state.
pub(crate) struct Edit<'a> {
    /// The layout after the last look.
    pub base: &'a Spaces,
    /// The layout now.
    pub mine: &'a Spaces,
    /// The sessions that no tab shows now, and why.
    pub fates: &'a BTreeMap<String, Fate>,
    /// Sessions that this member shows outside its tabs (the pinned pane): their tabs stay as
    /// they are for the others.
    pub pinned: &'a HashSet<String>,
    /// Dynamic reported pane titles after the last look (`session_ref -> Option<title>`).
    pub base_titles: &'a BTreeMap<String, Option<String>>,
    /// Dynamic reported pane titles now for panes open in this member's shared layout.
    pub mine_titles: &'a BTreeMap<String, Option<String>>,
}

impl State {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn newest(&self) -> u64 {
        let spaces = self.spaces.values().map(SpaceRecord::newest);
        let tabs = self.tabs.values().map(TabRecord::newest);
        let sessions = self.sessions.values().map(SessionRecord::newest);
        spaces.chain(tabs).chain(sessions).max().unwrap_or(0)
    }

    /// Merge the changes of another member. The result has what was new here.
    pub fn merge(&mut self, theirs: Self) -> Self {
        Self {
            spaces: join_all(&mut self.spaces, theirs.spaces, |mine, theirs| {
                SpaceRecord {
                    place: join(&mut mine.place, theirs.place),
                    name: join(&mut mine.name, theirs.name),
                }
            }),
            tabs: join_all(&mut self.tabs, theirs.tabs, |mine, theirs| TabRecord {
                place: join(&mut mine.place, theirs.place),
                title: join(&mut mine.title, theirs.title),
                nodes: join(&mut mine.nodes, theirs.nodes),
                favorite: join(&mut mine.favorite, theirs.favorite),
            }),
            sessions: join_all(&mut self.sessions, theirs.sessions, |mine, theirs| {
                SessionRecord {
                    fate: join(&mut mine.fate, theirs.fate),
                    title: join(&mut mine.title, theirs.title),
                }
            }),
        }
    }

    pub fn session_titles(&self) -> BTreeMap<String, Option<String>> {
        self.sessions
            .iter()
            .filter_map(|(id, record)| {
                let field = record.title.as_ref()?;
                Some((id.clone(), field.is.clone()))
            })
            .collect()
    }

    pub fn fate(&self, session: &str) -> Option<&Field<Fate>> {
        self.sessions.get(session)?.fate.as_ref()
    }

    /// Whether no tab shows `session`, whatever its nodes say.
    pub fn is_gone(&self, session: &str) -> bool {
        let fate = self.fate(session).map(|fate| fate.is);
        matches!(fate, Some(Fate::Ended | Fate::Closed | Fate::Aside))
    }

    /// The tab of each session. After two members put one session into two tabs, it is in the
    /// tab that changed last.
    pub fn owners(&self) -> HashMap<&str, &str> {
        let mut owners: HashMap<&str, (&Stamp, &str)> = HashMap::new();
        for (id, tab) in &self.tabs {
            let Some(nodes) = tab.nodes.as_ref().filter(|nodes| is_tree(&nodes.is)) else {
                continue;
            };
            for session in sessions(&nodes.is).filter(|session| !self.is_gone(session)) {
                let this = (&nodes.at, &**id);
                let owner = owners.entry(session).or_insert(this);
                if *owner < this {
                    *owner = this;
                }
            }
        }
        let owners = owners.into_iter();
        owners.map(|(session, (_, tab))| (session, tab)).collect()
    }

    /// The spaces that have tabs, by machine and in their order.
    pub fn spaces(&self) -> Spaces {
        let owners = self.owners();
        let mut spaces: BTreeMap<(String, String, String), SharedSpace> = BTreeMap::new();
        let mut tabs: Vec<(&TabPlace, SharedTab)> = Vec::new();
        for (id, tab) in &self.tabs {
            let seen = std::cell::RefCell::new(HashSet::new());
            let nodes = with_sessions(tab.nodes(), |session| {
                owners.get(session) == Some(&&**id) && seen.borrow_mut().insert(session.to_owned())
            });
            let Some(place) = tab.place.as_ref().filter(|_| !nodes.is_empty()) else {
                continue;
            };
            let title = tab.title.as_ref().and_then(|title| title.is.clone());
            let shared = SharedTab {
                id: id.clone(),
                title,
                favorite: tab.favorite.as_ref().is_some_and(|favorite| favorite.is),
                nodes,
            };
            tabs.push((&place.is, shared));
        }
        tabs.sort_by(|(a, x), (b, y)| (&a.order, &x.id).cmp(&(&b.order, &y.id)));
        for (place, tab) in tabs {
            let record = self.spaces.get(&place.space);
            let at = record.and_then(|space| space.place.as_ref());
            // A space whose record did not come is on the machine of its first session.
            let first = || split_ref(tab.sessions().next().unwrap_or("")).0.to_owned();
            let machine = at.map_or_else(first, |at| at.is.machine.clone());
            let order = at.map_or_else(String::new, |at| at.is.order.clone());
            let name = record.and_then(|space| space.name.as_ref()?.is.clone());
            let key = (machine.clone(), order, place.space.clone());
            let space = spaces.entry(key).or_insert_with(|| SharedSpace {
                id: place.space.clone(),
                machine,
                name,
                tabs: Vec::new(),
            });
            space.tabs.push(tab);
        }
        Spaces(spaces.into_values().collect())
    }

    /// Write the changes of a layout with one stamp. The result has them.
    pub fn edit(&mut self, edit: &Edit<'_>, clock: &mut Clock) -> Self {
        let stamp = std::cell::OnceCell::new();
        let clock = std::cell::RefCell::new(clock);
        let at = || stamp.get_or_init(|| clock.borrow_mut().stamp()).clone();
        let mut new = Self::default();

        let base = &edit
            .base
            .with_sessions(|session| !edit.pinned.contains(session));
        let mine = edit.mine;
        let before: HashSet<&str> = edit.base.sessions().collect();
        let here: HashSet<&str> = mine.sessions().collect();
        let mut fates = edit.fates.clone();
        for session in &here {
            fates.remove(*session);
            if self.is_gone(session) && !before.contains(session) {
                fates.insert((*session).to_owned(), Fate::Open);
            }
        }
        for (session, fate) in fates {
            let known = self.fate(&session).map(|fate| fate.is);
            // The first one who saw the end is right.
            if known == Some(fate) || fate == Fate::Ended && self.is_gone(&session) {
                continue;
            }
            let fate = Some(Field { at: at(), is: fate });
            new.sessions
                .insert(session, SessionRecord { fate, title: None });
        }
        for (session, mine_title) in edit.mine_titles {
            let changed = match edit.base_titles.get(session) {
                Some(old) => old != mine_title,
                None => mine_title.is_some(),
            };
            if changed {
                let record = new.sessions.entry(session.clone()).or_default();
                record.title = Some(Field {
                    at: at(),
                    is: mine_title.clone(),
                });
            }
        }

        let shown = self.spaces();
        let shown = shown.placed();
        let (was, is) = (base.placed(), mine.placed());
        for (&id, &(_, tab)) in &is {
            let old = was.get(id).map(|(_, tab)| tab);
            let mut record = TabRecord::default();
            if old.is_none_or(|old| old.title != tab.title) {
                let is = tab.title.clone();
                record.title = Some(Field { at: at(), is });
            }
            if old.map_or(tab.favorite, |old| old.favorite != tab.favorite) {
                let is = tab.favorite;
                record.favorite = Some(Field { at: at(), is });
            }
            if old.is_none_or(|old| old.nodes != tab.nodes) {
                let own: HashSet<&str> = old.into_iter().flat_map(|old| old.sessions()).collect();
                let all = shown
                    .get(id)
                    .into_iter()
                    .flat_map(|(_, tab)| tab.sessions());
                // What this member does not show now stays in the tab.
                let hidden =
                    all.filter(|session| !own.contains(session) && !here.contains(session));
                let nodes = hidden.fold(tab.nodes.clone(), |nodes, session| {
                    let split = SharedNode::Split {
                        horizontal: true,
                        share: 500,
                    };
                    let session = SharedNode::Session {
                        session: session.to_owned(),
                    };
                    let all = std::iter::once(split).chain(nodes);
                    all.chain([session]).collect()
                });
                record.nodes = Some(Field {
                    at: at(),
                    is: nodes,
                });
            }
            if record != TabRecord::default() {
                new.tabs.insert(id.to_owned(), record);
            }
        }

        for space in &mine.0 {
            let old = base.space(&space.id);
            if old.map_or(
                space.name.is_some() || !self.spaces.contains_key(&space.id),
                |old| old.name != space.name,
            ) {
                let is = space.name.clone();
                let record = new.spaces.entry(space.id.clone()).or_default();
                record.name = Some(Field { at: at(), is });
            }
            let ids = |space: &SharedSpace| space.tabs.iter().map(|tab| tab.id.clone()).collect();
            let old: Vec<String> = old.map(ids).unwrap_or_default();
            let keys = self.tabs.iter().filter_map(|(id, tab)| {
                let place = &tab.place.as_ref()?.is;
                (place.space == space.id).then(|| (id.clone(), place.order.clone()))
            });
            for (id, order) in arrange(&old, &ids(space), keys.collect()) {
                let space = space.id.clone();
                let is = TabPlace { space, order };
                new.tabs.entry(id).or_default().place = Some(Field { at: at(), is });
            }
        }
        let machines: BTreeSet<&str> = mine.0.iter().map(|space| &*space.machine).collect();
        for machine in machines {
            let ids = |spaces: &Spaces| -> Vec<String> {
                let spaces = spaces.0.iter().filter(|space| space.machine == machine);
                spaces.map(|space| space.id.clone()).collect()
            };
            let keys = self.spaces.iter().filter_map(|(id, space)| {
                let place = &space.place.as_ref()?.is;
                (place.machine == machine).then(|| (id.clone(), place.order.clone()))
            });
            for (id, order) in arrange(&ids(base), &ids(mine), keys.collect()) {
                let machine = machine.to_owned();
                let is = SpacePlace { machine, order };
                new.spaces.entry(id).or_default().place = Some(Field { at: at(), is });
            }
        }
        drop(shown);
        self.merge(new)
    }

    /// Give `session`, which runs and is in no tab, a tab: at the end of the first space of its
    /// machine. Members that find it at the same time make the same tab.
    pub fn adopt(&mut self, session: &str) -> Self {
        let machine = split_ref(session).0;
        let is = |id: &String| {
            let nodes = self.tabs.get(id).map(TabRecord::nodes);
            nodes.is_none_or(|nodes| sessions(nodes).eq([session]))
        };
        let numbers = (1..).map(|n| match n {
            1 => session.to_owned(),
            n => format!("{session}+{n}"),
        });
        let id = numbers.into_iter().find(is).expect("a free id");
        let mut new = Self::default();
        let found = |is| {
            Some(Field {
                at: Stamp::default(),
                is,
            })
        };
        let spaces = self.spaces();
        let space = spaces.0.iter().find(|space| space.machine == machine);
        let space = space.map_or_else(
            || {
                let id = format!("{machine}/found");
                let (machine, order) = (machine.to_owned(), between("", None));
                let place = Some(Field {
                    at: Stamp::default(),
                    is: SpacePlace { machine, order },
                });
                let record = SpaceRecord { place, name: None };
                new.spaces.insert(id.clone(), record);
                id
            },
            |space| space.id.clone(),
        );
        let last = self.tabs.values().filter_map(|tab| tab.place.as_ref());
        let last = last.filter(|place| place.is.space == space);
        let last = last.map(|place| &*place.is.order).max().unwrap_or("");
        let order = between(last, None);
        let nodes = vec![SharedNode::Session {
            session: session.to_owned(),
        }];
        let record = TabRecord {
            place: Some(Field {
                at: Stamp::default(),
                is: TabPlace { space, order },
            }),
            title: None,
            nodes: found(nodes),
            favorite: None,
        };
        new.tabs.insert(id, record);
        self.merge(new)
    }

    /// Put `now` in the place of `was` in the tab that has it: a program that started again.
    /// `was` is gone.
    pub fn replace_session(&mut self, was: &str, now: &str, clock: &mut Clock) -> Self {
        let has = |tab: &&(&String, &TabRecord)| sessions(tab.1.nodes()).any(|s| s == was);
        let tabs = self.tabs.iter().collect::<Vec<_>>();
        let last =
            (tabs.iter().filter(has)).max_by_key(|(_, tab)| tab.nodes.as_ref().map(|n| &n.at));
        let Some(tab) = last.map(|(id, _)| (*id).clone()) else {
            return Self::default();
        };
        let mut nodes = self.tabs[&tab].nodes().to_vec();
        for node in &mut nodes {
            if let SharedNode::Session { session } = node
                && session == was
            {
                now.clone_into(session);
            }
        }
        let at = clock.stamp();
        let mut new = Self::default();
        let record = TabRecord {
            nodes: Some(Field {
                at: at.clone(),
                is: nodes,
            }),
            ..TabRecord::default()
        };
        new.tabs.insert(tab, record);
        if !self.is_gone(was) {
            // That another member closed it before is stronger, and the news of it can come later.
            let at = match self.fate(was) {
                Some(_) => at,
                None => Stamp(at.0.saturating_sub(KEPT.as_millis() as u64 / 2), at.1),
            };
            let is = Fate::Ended;
            let fate = Some(Field { at, is });
            new.sessions
                .insert(was.to_owned(), SessionRecord { fate, title: None });
        }
        self.merge(new)
    }

    /// Record why `session` is in no tab.
    pub fn set_fate(&mut self, session: &str, fate: Fate, clock: &mut Clock) -> Self {
        let mut new = Self::default();
        let fate = Some(Field {
            at: clock.stamp(),
            is: fate,
        });
        let record = SessionRecord { fate, title: None };
        new.sessions.insert(session.to_owned(), record);
        self.merge(new)
    }

    /// Drop the records of what is gone for longer than [`KEPT`].
    pub fn forget_old(&mut self) {
        self.forget_before(now().saturating_sub(KEPT.as_millis() as u64));
    }

    /// Keep only the records that are still in `kept` (after [`State::forget_old`]).
    pub fn retain_in(&mut self, kept: &Self) {
        self.spaces.retain(|id, _| kept.spaces.contains_key(id));
        self.tabs.retain(|id, _| kept.tabs.contains_key(id));
        self.sessions.retain(|id, _| kept.sessions.contains_key(id));
    }

    fn forget_before(&mut self, limit: u64) {
        let live: HashSet<String> = self.spaces().tabs().map(|tab| tab.id.clone()).collect();
        let sessions = &self.sessions;
        self.tabs.retain(|id, tab| {
            let fates = self::sessions(tab.nodes()).filter_map(|session| sessions.get(session));
            let ends = fates.map(|session| stamp_of(&session.fate));
            live.contains(id) || ends.max().unwrap_or(0).max(tab.newest()) >= limit
        });
        let used: HashSet<&str> = self
            .tabs
            .values()
            .filter_map(|tab| Some(&*tab.place.as_ref()?.is.space))
            .collect();
        self.spaces
            .retain(|id, space| used.contains(&**id) || space.newest() >= limit);
        let named: HashSet<&str> = self
            .tabs
            .values()
            .flat_map(|tab| self::sessions(tab.nodes()))
            .collect();
        self.sessions
            .retain(|id, session| named.contains(&**id) || session.newest() >= limit);
    }
}

const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";

/// A key between `after` and `before` (`None`: no limit) in the order of strings, where
/// `after` < `before`. The start is "". No key ends with `0`, so there is always one more.
fn between(after: &str, before: Option<&str>) -> String {
    let digit = |key: &str, at: usize| {
        let digit = key.as_bytes().get(at)?;
        DIGITS.iter().position(|d| d == digit)
    };
    let mut key = String::new();
    let mut limit = before;
    for at in 0.. {
        // Only a key of a broken member ends here: there is no room before it.
        limit = limit.filter(|limit| at < limit.len());
        let low = digit(after, at).unwrap_or(0);
        let high = limit.map_or(DIGITS.len(), |limit| digit(limit, at).unwrap_or(0));
        if high > low + 1 {
            // A new last one is the usual case: the keys stay short.
            let step = if limit.is_none() && !after.is_empty() {
                1
            } else {
                (high - low) / 2
            };
            key.push(char::from(DIGITS[low + step]));
            break;
        }
        key.push(char::from(DIGITS[low]));
        if low < high {
            limit = None;
        }
    }
    key
}

/// The new keys that put the ids of a list in the order `now`. `before` is the order that the
/// member had, `keys` all keys of the list, also of ids that the member does not see.
fn arrange(
    before: &[String],
    now: &[String],
    keys: Vec<(String, String)>,
) -> Vec<(String, String)> {
    let old: HashMap<&str, &str> = keys.iter().map(|(id, key)| (&**id, &**key)).collect();
    let common = |of: &[String], with: &[String]| -> Vec<String> {
        of.iter().filter(|id| with.contains(id)).cloned().collect()
    };
    let has_key = |id: &String| old.contains_key(&**id);
    // Another member took it out of the list since.
    let left = |id: &&String| before.contains(id) && !has_key(id);
    let now: &Vec<String> = &now.iter().filter(|id| !left(id)).cloned().collect();
    let mut stays: HashSet<&str> = HashSet::new();
    if common(before, now) == common(now, before) {
        let (mut last, mut full) = ("", true);
        for id in now {
            if !before.contains(id) || !has_key(id) {
                full = false;
                continue;
            }
            // Two members gave the same key: a new one needs room between them.
            if full || old[&**id] != last {
                stays.insert(id);
                last = old[&**id];
            }
            full = true;
        }
    } else {
        // The longest part of the list that is in order keeps its keys.
        let known: Vec<(&str, &str)> = (now.iter())
            .filter_map(|id| Some((&**id, *old.get(&**id)?)))
            .collect();
        let mut best: Vec<(usize, Option<usize>)> = Vec::new();
        for (at, (_, key)) in known.iter().enumerate() {
            let last = (0..at).filter(|&i| known[i].1 < *key);
            let last = last.max_by_key(|&i| best[i].0);
            best.push((last.map_or(1, |i| best[i].0 + 1), last));
        }
        let mut next = (0..known.len()).max_by_key(|&i| best[i].0);
        while let Some(at) = next {
            stays.insert(known[at].0);
            next = best[at].1;
        }
    }
    let mut used: BTreeSet<String> = (keys.iter())
        .filter(|(id, _)| stays.contains(&**id) || !now.contains(id))
        .map(|(_, key)| key.clone())
        .collect();
    let mut new = Vec::new();
    let mut last = String::new();
    for id in now {
        if stays.contains(&**id) {
            old[&**id].clone_into(&mut last);
            continue;
        }
        let next = used.iter().find(|key| **key > last);
        last = between(&last, next.map(String::as_str));
        used.insert(last.clone());
        new.push((id.clone(), last.clone()));
    }
    new
}

#[cfg(test)]
mod tests;
