use super::*;

/// The same numbers in each run (splitmix64): a failure can be repeated with its seed.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, end: usize) -> usize {
        (self.next() % end as u64) as usize
    }

    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
}

fn session(name: &str) -> SharedNode {
    let session = name.to_owned();
    SharedNode::Session { session }
}

fn split(horizontal: bool) -> SharedNode {
    let share = 500;
    SharedNode::Split { horizontal, share }
}

fn tab(id: &str, names: &[&str]) -> SharedTab {
    let mut nodes = Vec::new();
    for (at, name) in names.iter().enumerate() {
        if at + 1 < names.len() {
            nodes.push(split(true));
        }
        nodes.push(session(name));
    }
    SharedTab {
        id: id.to_owned(),
        title: None,
        favorite: false,
        nodes,
    }
}

fn space(id: &str, tabs: Vec<SharedTab>) -> SharedSpace {
    SharedSpace {
        id: id.to_owned(),
        machine: "x".to_owned(),
        name: None,
        tabs,
    }
}

/// A member with a layout that follows its state at once.
struct Member {
    state: State,
    clock: Clock,
    layout: Spaces,
    count: usize,
}

impl Member {
    fn new(name: &str) -> Self {
        Self {
            state: State::default(),
            clock: Clock::new(name.to_owned()),
            layout: Spaces::default(),
            count: 0,
        }
    }

    fn change(&mut self, to: Spaces, fates: &[(&str, Fate)]) -> State {
        let fates = fates.iter().map(|(id, fate)| ((*id).to_owned(), *fate));
        let empty = BTreeMap::new();
        let new = self.state.edit(
            &Edit {
                base: &self.layout,
                mine: &to,
                fates: &fates.collect(),
                pinned: &HashSet::new(),
                base_titles: &empty,
                mine_titles: &empty,
            },
            &mut self.clock,
        );
        self.layout = self.state.spaces();
        new
    }

    /// The layout follows later ([`Member::look`]).
    fn receive_only(&mut self, state: State) -> State {
        self.clock.saw(&state);
        self.state.merge(state)
    }

    fn receive(&mut self, state: State) -> State {
        let new = self.receive_only(state);
        self.layout = self.state.spaces();
        new
    }

    /// The layout did not change here, but the state did.
    fn look(&mut self) -> State {
        self.change(self.layout.clone(), &[])
    }

    fn new_id(&mut self) -> String {
        self.count += 1;
        format!("{}/{}", self.clock.member, self.count)
    }

    /// One thing that a user does.
    fn act(&mut self, random: &mut Random) -> State {
        let mut to = self.layout.clone();
        let mut fates = Vec::new();
        let full: Vec<(usize, usize)> = (to.0.iter().enumerate())
            .flat_map(|(s, space)| (0..space.tabs.len()).map(move |t| (s, t)))
            .collect();
        if full.is_empty() || random.chance(25) {
            let id = self.new_id();
            let new = tab(&id, &[&id]);
            if to.0.is_empty() || random.chance(30) {
                let mut space = space(&format!("space {id}"), vec![new]);
                space.machine.clone_from(&self.clock.member);
                to.0.push(space);
            } else {
                let at = random.below(to.0.len());
                let tabs = &mut to.0[at].tabs;
                tabs.insert(random.below(tabs.len() + 1), new);
            }
            return self.change(to, &[]);
        }
        let (s, t) = full[random.below(full.len())];
        match random.below(7) {
            0 => to.0[s].name = Some(format!("name {}", random.below(100))),
            1 => to.0[s].tabs[t].title = Some(format!("title {}", random.below(100))),
            2 => {
                let id = self.new_id();
                let nodes = &mut to.0[s].tabs[t].nodes;
                nodes.insert(0, split(random.chance(50)));
                nodes.push(session(&id));
            }
            3 => {
                let gone: Vec<String> = to.0[s].tabs[t].sessions().map(str::to_owned).collect();
                let gone = gone[random.below(gone.len())].clone();
                to = to.with_sessions(|session| session != gone);
                fates.push((gone, [Fate::Closed, Fate::Ended][random.below(2)]));
            }
            4 => {
                let tab = to.0[s].tabs.remove(t);
                let other = random.below(to.0.len());
                let tabs = &mut to.0[other].tabs;
                tabs.insert(random.below(tabs.len() + 1), tab);
                to.0.retain(|space| !space.tabs.is_empty());
            }
            5 => {
                let space = to.0.remove(s);
                to.0.insert(random.below(to.0.len() + 1), space);
            }
            _ => {
                // The tab joins another one.
                let tab = to.0[s].tabs.remove(t);
                to.0.retain(|space| !space.tabs.is_empty());
                match to.0.first_mut().and_then(|space| space.tabs.first_mut()) {
                    Some(first) => {
                        first.nodes.insert(0, split(false));
                        first.nodes.extend(tab.nodes);
                    }
                    None => return State::default(),
                }
            }
        }
        // The state keeps the spaces of a machine together.
        to.0.sort_by(|a, b| a.machine.cmp(&b.machine));
        let fates: Vec<(&str, Fate)> = fates.iter().map(|(id, fate)| (&**id, *fate)).collect();
        let wanted = to.clone();
        let new = self.change(to, &fates);
        assert_eq!(self.layout, wanted, "the state is what the user did");
        new
    }
}

/// States of three members that knew a part of what the others did.
fn some_states(random: &mut Random) -> Vec<State> {
    let mut members = ["x", "main", "third"].map(Member::new);
    for _ in 0..30 {
        let at = random.below(3);
        members[at].act(random);
        if random.chance(30) {
            let state = members[at].state.clone();
            members[random.below(3)].receive(state);
        }
    }
    members.map(|member| member.state).into()
}

fn merged(states: &[&State]) -> State {
    let mut all = State::default();
    for state in states {
        all.merge((*state).clone());
    }
    all
}

#[test]
fn a_merge_is_the_same_in_each_order() {
    for seed in 0..200 {
        let states = some_states(&mut Random(seed));
        let [a, b, c] = &states[..] else { panic!() };
        assert_eq!(merged(&[a, b]), merged(&[b, a]), "commutative, seed {seed}");
        let (ab, bc) = (merged(&[a, b]), merged(&[b, c]));
        assert_eq!(
            merged(&[&ab, c]),
            merged(&[a, &bc]),
            "associative, seed {seed}"
        );
        assert_eq!(merged(&[a, a]), *a, "idempotent, seed {seed}");
        assert!(ab.clone().merge(a.clone()).is_empty(), "nothing is new");
    }
}

/// What a merge gives back is enough for a member that had the state before it.
#[test]
fn the_news_of_a_merge_are_enough() {
    for seed in 0..200 {
        let states = some_states(&mut Random(seed));
        let mut now = states[0].clone();
        let new = now.merge(states[1].clone());
        assert_eq!(merged(&[&states[0], &new]), now, "seed {seed}");
        let json = serde_json::to_string(&new).unwrap();
        assert_eq!(serde_json::from_str::<State>(&json).unwrap(), new);
    }
}

/// Members in a row (0 - 1 - 2), connections that end and lose what is on its way, changes at the
/// same time: after the full states went through once, all have the same.
#[test]
fn members_converge() {
    for seed in 0..150 {
        let random = &mut Random(seed);
        let mut members = ["x", "main", "third"].map(Member::new);
        let links = [(0, 1), (1, 2)];
        let mut up = [true, true];
        let mut wires: HashMap<(usize, usize), std::collections::VecDeque<State>> = HashMap::new();
        let send =
            |from: usize,
             not: Option<usize>,
             new: &State,
             up: &[bool; 2],
             wires: &mut HashMap<(usize, usize), std::collections::VecDeque<State>>| {
                for (link, &(a, b)) in links.iter().enumerate() {
                    for (this, other) in [(a, b), (b, a)] {
                        if this == from && Some(other) != not && up[link] && !new.is_empty() {
                            wires
                                .entry((from, other))
                                .or_default()
                                .push_back(new.clone());
                        }
                    }
                }
            };
        for step in 0..200 {
            let last = step >= 120;
            match random.below(4) {
                0 | 1 if !last => {
                    let at = random.below(3);
                    let new = members[at].act(random);
                    send(at, None, &new, &up, &mut wires);
                }
                2 if !last => {
                    let link = random.below(2);
                    let (a, b) = links[link];
                    up[link] = !up[link];
                    wires.remove(&(a, b));
                    wires.remove(&(b, a));
                    if up[link] {
                        for (from, to) in [(a, b), (b, a)] {
                            let state = members[from].state.clone();
                            wires.entry((from, to)).or_default().push_back(state);
                        }
                    }
                }
                _ => {
                    let mut ways: Vec<(usize, usize)> = wires.keys().copied().collect();
                    ways.sort_unstable();
                    if ways.is_empty() {
                        continue;
                    }
                    let (from, to) = ways[random.below(ways.len())];
                    if let Some(state) = wires.get_mut(&(from, to)).unwrap().pop_front() {
                        let new = members[to].receive(state);
                        send(to, Some(from), &new, &up, &mut wires);
                    }
                }
            }
        }
        // All reconnect, and all arrives.
        up = [true, true];
        wires.clear();
        for (a, b) in links {
            for (from, to) in [(a, b), (b, a)] {
                let state = members[from].state.clone();
                wires.entry((from, to)).or_default().push_back(state);
            }
        }
        while let Some((from, to)) = (wires.iter())
            .find(|(_, wire)| !wire.is_empty())
            .map(|(way, _)| *way)
        {
            let state = wires.get_mut(&(from, to)).unwrap().pop_front().unwrap();
            let new = members[to].receive(state);
            send(to, Some(from), &new, &up, &mut wires);
        }
        assert_eq!(members[0].state, members[1].state, "seed {seed}");
        assert_eq!(members[1].state, members[2].state, "seed {seed}");
        assert_eq!(members[0].layout, members[2].layout, "seed {seed}");
        let layout = &members[0].layout;
        let all: Vec<&str> = layout.sessions().collect();
        let once: HashSet<&str> = all.iter().copied().collect();
        assert_eq!(all.len(), once.len(), "each session once, seed {seed}");
        // No session gets lost: each one that no member ended is in a tab.
        for member in &members {
            for n in 1..=member.count {
                let id = format!("{}/{n}", member.clock.member);
                let state = &members[0].state;
                let named = state
                    .tabs
                    .values()
                    .any(|tab| sessions(tab.nodes()).any(|s| s == id));
                if named && !state.is_gone(&id) && !once.contains(&*id) {
                    // Its tab was changed at two places at once: the safety rule brings it back.
                    let mut state = state.clone();
                    state.adopt(&id);
                    assert!(
                        state.spaces().sessions().any(|s| s == id),
                        "seed {seed}, {id}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_closed_session_stays_closed_and_its_tab_goes() {
    let [mut a, mut b] = ["x", "main"].map(Member::new);
    a.change(
        Spaces(vec![space(
            "s",
            vec![tab("1", &["x/1", "x/2"]), tab("2", &["x/3"])],
        )]),
        &[],
    );
    b.receive(a.state.clone());
    // b renames the tab while a closes it.
    let mut to = b.layout.clone();
    to.0[0].tabs[0].title = Some("work".to_owned());
    b.change(to, &[]);
    a.change(
        Spaces(vec![space("s", vec![tab("2", &["x/3"])])]),
        &[("x/1", Fate::Closed), ("x/2", Fate::Closed)],
    );
    a.receive(b.state.clone());
    b.receive(a.state.clone());
    assert_eq!(a.layout, b.layout);
    assert_eq!(a.layout.0[0].tabs, [tab("2", &["x/3"])]);
    assert_eq!(a.state.fate("x/1").unwrap().is, Fate::Closed);
    assert_eq!(a.state.fate("x/1").unwrap().at.1, "x", "a ends the program");
}

/// Undo Close: the tab is there again for all, at its place.
#[test]
fn a_closed_tab_comes_back() {
    let mut a = Member::new("x");
    let all = Spaces(vec![space(
        "s",
        vec![tab("1", &["x/1"]), tab("2", &["x/2"])],
    )]);
    a.change(all.clone(), &[]);
    a.change(
        Spaces(vec![space("s", vec![tab("2", &["x/2"])])]),
        &[("x/1", Fate::Closed)],
    );
    a.change(all.clone(), &[]);
    assert_eq!(a.layout, all);
    assert_eq!(a.state.fate("x/1").unwrap().is, Fate::Open);
}

#[test]
fn both_add_to_one_list_offline() {
    let [mut a, mut b] = ["x", "main"].map(Member::new);
    a.change(
        Spaces(vec![space(
            "s",
            vec![tab("1", &["x/1"]), tab("2", &["x/2"])],
        )]),
        &[],
    );
    b.receive(a.state.clone());
    for (member, id) in [(&mut a, "x/3"), (&mut b, "main/1")] {
        let mut to = member.layout.clone();
        to.0[0].tabs.insert(1, tab(id, &[id]));
        let new = member.change(to, &[]);
        assert_eq!(new.tabs.len(), 1, "the other tabs keep their places");
    }
    a.receive(b.state.clone());
    b.receive(a.state.clone());
    assert_eq!(a.layout, b.layout);
    let ids: Vec<&str> = a.layout.tabs().map(|tab| &*tab.id).collect();
    assert_eq!((ids[0], ids[3], ids.len()), ("1", "2", 4));
}

/// Two members find a session without a tab: they make one tab, and any change of a user wins
/// over it.
#[test]
fn a_found_session_gets_one_tab() {
    let [mut a, mut b] = ["x", "main"].map(Member::new);
    a.state.adopt("x/7");
    b.state.adopt("x/7");
    assert_eq!(a.state, b.state);
    assert_eq!(a.state.spaces().sessions().collect::<Vec<_>>(), ["x/7"]);

    // Another member has it in a split.
    let mut c = Member::new("third");
    c.change(
        Spaces(vec![space("s", vec![tab("x/1", &["x/1", "x/7"])])]),
        &[],
    );
    a.receive(c.state.clone());
    assert_eq!(a.layout, c.layout);

    // The tab with the id of the session has another session now.
    let mut to = a.layout.clone();
    to.0[0].tabs[0].nodes = vec![session("x/7")];
    a.change(to, &[]);
    a.state.adopt("x/1");
    let spaces = a.state.spaces();
    let tabs: Vec<&str> = spaces.tabs().map(|tab| &*tab.id).collect();
    assert_eq!(tabs, ["x/1", "x/1+2"]);
}

/// A member that changes a tab does not see one of its sessions (the machine is not known to
/// it, or the change came at the same time).
#[test]
fn a_hidden_session_stays_in_its_tab() {
    let mut a = Member::new("x");
    a.change(
        Spaces(vec![space("s", vec![tab("1", &["x/1", "far/1"])])]),
        &[],
    );
    let base = a.layout.with_sessions(|session| session != "far/1");
    let mine = Spaces(vec![space("s", vec![tab("1", &["x/1", "x/2"])])]);
    a.state.edit(
        &Edit {
            base: &base,
            mine: &mine,
            fates: &BTreeMap::new(),
            pinned: &HashSet::new(),
            base_titles: &BTreeMap::new(),
            mine_titles: &BTreeMap::new(),
        },
        &mut a.clock,
    );
    let sessions: Vec<String> = a.state.spaces().sessions().map(str::to_owned).collect();
    assert_eq!(sessions, ["x/1", "x/2", "far/1"]);
}

#[test]
fn the_records_of_what_is_gone_are_dropped_after_their_time() {
    let mut a = Member::new("x");
    a.change(
        Spaces(vec![
            space("s", vec![tab("1", &["x/1"])]),
            space("t", vec![tab("2", &["x/2"])]),
        ]),
        &[],
    );
    a.change(
        Spaces(vec![space("s", vec![tab("1", &["x/1"])])]),
        &[("x/2", Fate::Closed)],
    );
    let all = a.state.clone();
    a.state.forget_old();
    assert_eq!(a.state, all, "all is new");
    a.state.forget_before(u64::MAX);
    assert_eq!(a.state.spaces(), all.spaces());
    assert_eq!(a.state.tabs.keys().collect::<Vec<_>>(), ["1"]);
    assert_eq!(a.state.spaces.keys().collect::<Vec<_>>(), ["s"]);
    assert!(a.state.sessions.is_empty());
}

#[test]
fn a_session_in_two_tabs_is_in_the_later_one() {
    let [mut a, mut b] = ["x", "main"].map(Member::new);
    a.change(
        Spaces(vec![space(
            "s",
            vec![tab("1", &["x/1"]), tab("2", &["x/2"]), tab("3", &["x/3"])],
        )]),
        &[],
    );
    b.receive(a.state.clone());
    a.change(
        Spaces(vec![space(
            "s",
            vec![tab("1", &["x/1", "x/3"]), tab("2", &["x/2"])],
        )]),
        &[],
    );
    b.change(
        Spaces(vec![space(
            "s",
            vec![tab("1", &["x/1"]), tab("2", &["x/2", "x/3"])],
        )]),
        &[],
    );
    a.receive(b.state.clone());
    b.receive(a.state.clone());
    assert_eq!(a.layout, b.layout);
    let mut sessions: Vec<&str> = a.layout.sessions().collect();
    sessions.sort_unstable();
    assert_eq!(sessions, ["x/1", "x/2", "x/3"]);
}

/// What another version or a broken member sends does no harm.
#[test]
fn unknown_and_wrong_records_are_ignored() {
    let json = r#"{"tabs":{
        "1":{"place":{"at":[5,"a"],"is":{"space":"none","order":"i"}},
             "nodes":{"at":[5,"a"],"is":[{"session":"x/1"}]},"later":true},
        "2":{"place":{"at":[5,"a"],"is":{"space":"none","order":"j"}},
             "nodes":{"at":[5,"a"],"is":[{"horizontal":true,"share":500},{"session":"x/2"}]}},
        "3":{"nodes":{"at":[5,"a"],"is":[{"session":"x/3"}]}}},
        "sessions":{"x/1":{"fate":{"at":[5,"a"],"is":"new_one"}}},"more":[]}"#;
    let state: State = serde_json::from_str(json).unwrap();
    let spaces = state.spaces();
    assert_eq!(spaces.sessions().collect::<Vec<_>>(), ["x/1"]);
    assert_eq!(spaces.0[0].machine, "x");
}

#[test]
fn there_is_always_a_key_between() {
    let random = &mut Random(1);
    let mut keys: Vec<String> = Vec::new();
    for _ in 0..2000 {
        let at = random.below(keys.len() + 1);
        let after = at.checked_sub(1).map_or("", |at| &*keys[at]);
        let before = keys.get(at).map(String::as_str);
        let key = between(after, before);
        assert!(*after < *key && before.is_none_or(|before| *key < *before));
        keys.insert(at, key);
    }
    let mut last = String::new();
    for _ in 0..200 {
        last = between(&last, None);
    }
    assert!(last.len() < 12, "{last}");
    // Another member can send any key.
    assert!(*between("Z!", Some("Z!0")) > *"Z!" || !between("Z!", None).is_empty());
}

/// A pytty looks at the news later than they come, and before that its layout is an old one.
#[test]
fn a_look_at_news_changes_nothing() {
    for seed in 0..300 {
        let mut random = Random(seed);
        let (mut a, mut b) = (Member::new("a"), Member::new("b"));
        for _ in 0..30 {
            for _ in 0..random.below(4) {
                let new = a.act(&mut random);
                b.receive_only(new);
            }
            let new = b.look();
            assert!(new.is_empty(), "seed {seed}: {new:#?}");
            assert_eq!(a.layout, b.layout, "seed {seed}");
            std::mem::swap(&mut a, &mut b);
        }
    }
}

#[test]
fn session_reported_titles_sync_with_lww_and_prune() {
    let [mut a, mut b] = ["x", "main"].map(Member::new);
    let spaces = Spaces(vec![space("s", vec![tab("1", &["x/1"])])]);
    a.change(spaces.clone(), &[]);
    b.receive(a.state.clone());

    let empty = BTreeMap::new();
    let none_title = BTreeMap::from([("x/1".to_owned(), None)]);
    let no_edit = a.state.edit(
        &Edit {
            base: &a.layout,
            mine: &a.layout,
            fates: &BTreeMap::new(),
            pinned: &HashSet::new(),
            base_titles: &empty,
            mine_titles: &none_title,
        },
        &mut a.clock,
    );
    assert!(no_edit.is_empty(), "absent None emits no edit");

    let first_title = BTreeMap::from([("x/1".to_owned(), Some("First".to_owned()))]);
    let delta1 = a.state.edit(
        &Edit {
            base: &a.layout,
            mine: &a.layout,
            fates: &BTreeMap::new(),
            pinned: &HashSet::new(),
            base_titles: &none_title,
            mine_titles: &first_title,
        },
        &mut a.clock,
    );
    assert_eq!(b.receive(delta1.clone()).sessions.len(), 1);
    assert_eq!(b.state.session_titles(), first_title);

    let same_edit = a.state.edit(
        &Edit {
            base: &a.layout,
            mine: &a.layout,
            fates: &BTreeMap::new(),
            pinned: &HashSet::new(),
            base_titles: &first_title,
            mine_titles: &first_title,
        },
        &mut a.clock,
    );
    assert!(same_edit.is_empty(), "matching title emits no edit");

    let second_title = BTreeMap::from([("x/1".to_owned(), Some("pkilo".to_owned()))]);
    let delta2 = b.state.edit(
        &Edit {
            base: &b.layout,
            mine: &b.layout,
            fates: &BTreeMap::new(),
            pinned: &HashSet::new(),
            base_titles: &first_title,
            mine_titles: &second_title,
        },
        &mut b.clock,
    );
    a.receive(delta2);
    assert_eq!(a.state.session_titles(), second_title);
    assert_eq!(b.state.session_titles(), second_title);

    let cleared = BTreeMap::from([("x/1".to_owned(), None)]);
    let delta3 = a.state.edit(
        &Edit {
            base: &a.layout,
            mine: &a.layout,
            fates: &BTreeMap::new(),
            pinned: &HashSet::new(),
            base_titles: &second_title,
            mine_titles: &cleared,
        },
        &mut a.clock,
    );
    b.receive(delta3);
    assert_eq!(a.state.session_titles(), cleared);
    assert_eq!(b.state.session_titles(), cleared);

    // Commutative & idempotent merge check.
    let mut ab = a.state.clone();
    ab.merge(b.state.clone());
    let mut ba = b.state.clone();
    ba.merge(a.state.clone());
    assert_eq!(ab, ba);
    assert_eq!(ab.clone().merge(a.state.clone()), State::default());

    // Referenced session titles survive pruning; unreferenced expired records drop.
    let active_newest = a.state.sessions["x/1"].newest();
    a.state.forget_before(active_newest + 1);
    assert!(a.state.sessions.contains_key("x/1"));
    a.state.sessions.insert(
        "old/9".to_owned(),
        SessionRecord {
            fate: None,
            title: Some(Field {
                at: Stamp(10, "x".to_owned()),
                is: Some("stale".to_owned()),
            }),
        },
    );
    a.state.forget_before(20);
    assert!(!a.state.sessions.contains_key("old/9"));
}
