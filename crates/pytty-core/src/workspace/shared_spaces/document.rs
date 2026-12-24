//! The spaces and the tabs of one machine, as the clients of the machine share them, and the
//! merge of the changes of two clients.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

/// The document `spaces` of a machine. A client keeps the keys that it does not know out of
/// its changes, so a new key must be one that the clients can lose.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Spaces {
    #[serde(default)]
    pub spaces: Vec<SharedSpace>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct SharedSpace {
    pub id: String,
    /// The name that the user gave.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub tabs: Vec<SharedTab>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct SharedTab {
    pub id: String,
    /// The title that the user gave.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The splits in pre-order: a split, its first part, then its second.
    pub nodes: Vec<SharedNode>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum SharedNode {
    Session {
        session: String,
    },
    Split {
        /// Side by side, else stacked.
        horizontal: bool,
        /// The share of the first part in parts of 1000: the same number for each client.
        share: u16,
    },
}

impl SharedTab {
    pub fn sessions(&self) -> impl Iterator<Item = &str> {
        self.nodes.iter().filter_map(|node| match node {
            SharedNode::Session { session } => Some(session.as_str()),
            SharedNode::Split { .. } => None,
        })
    }
}

/// The place and the contents of a tab in a document.
#[derive(Clone, Copy, PartialEq)]
struct Placed<'a> {
    space: &'a str,
    tab: &'a SharedTab,
}

impl Spaces {
    pub fn tabs(&self) -> impl Iterator<Item = &SharedTab> {
        self.spaces.iter().flat_map(|space| &space.tabs)
    }

    /// Without the sessions that `keep` does not want, and what is empty then. A tab whose
    /// sessions are all in `asleep` stays as it is.
    pub fn with_sessions(&self, asleep: &HashSet<String>, keep: impl Fn(&str) -> bool) -> Self {
        let mut kept = self.clone();
        for space in &mut kept.spaces {
            for tab in &mut space.tabs {
                if tab.sessions().all(|session| asleep.contains(session)) {
                    continue;
                }
                let mut nodes = std::mem::take(&mut tab.nodes).into_iter();
                keep_nodes(&mut nodes, &keep, &mut tab.nodes);
            }
            space.tabs.retain(|tab| !tab.nodes.is_empty());
        }
        kept.spaces.retain(|space| !space.tabs.is_empty());
        kept
    }

    fn placed(&self) -> HashMap<&str, Placed<'_>> {
        let tabs = self.spaces.iter().flat_map(|space| {
            let placed = |tab| Placed {
                space: &space.id,
                tab,
            };
            space.tabs.iter().map(move |tab| (&*tab.id, placed(tab)))
        });
        tabs.collect()
    }

    fn space(&self, id: &str) -> Option<&SharedSpace> {
        self.spaces.iter().find(|space| space.id == id)
    }

    fn space_ids(&self) -> Vec<&str> {
        self.spaces.iter().map(|space| &*space.id).collect()
    }

    fn tab_ids(&self) -> Vec<&str> {
        self.tabs().map(|tab| &*tab.id).collect()
    }
}

/// The next part of `nodes` with the sessions that `keep` wants, into `out`. `false`: none.
fn keep_nodes(
    nodes: &mut impl Iterator<Item = SharedNode>,
    keep: &impl Fn(&str) -> bool,
    out: &mut Vec<SharedNode>,
) -> bool {
    match nodes.next() {
        None => false,
        Some(SharedNode::Session { session }) => {
            let wanted = keep(&session);
            if wanted {
                out.push(SharedNode::Session { session });
            }
            wanted
        }
        Some(split) => {
            let at = out.len();
            out.push(split);
            let first = keep_nodes(nodes, keep, out);
            let second = keep_nodes(nodes, keep, out);
            if !(first && second) {
                out.remove(at);
            }
            first || second
        }
    }
}

/// The document with the changes of both clients since `base`: what `mine` changed, and for the
/// rest `theirs`. A tab that one of the two closed is gone. With an empty `base` (a client that
/// comes for the first time) the tabs of both are there, and `mine` says where.
pub(super) fn merge(base: &Spaces, mine: &Spaces, theirs: &Spaces) -> Spaces {
    let (was, here, there) = (base.placed(), mine.placed(), theirs.placed());
    let first_time = base.spaces.is_empty();
    let mut tabs: HashMap<&str, Placed<'_>> = HashMap::new();
    for (&id, &their) in &there {
        match (was.get(id), here.get(id)) {
            (Some(_), None) => {}
            (None, None) => drop(tabs.insert(id, their)),
            (old, Some(my)) => {
                // Both opened it (a session with no tab): the first place stays.
                let moved = old.map_or(first_time, |old| old.space != my.space);
                let changed = old.map_or(first_time, |old| old.tab != my.tab);
                let merged = Placed {
                    space: if moved { my.space } else { their.space },
                    tab: if changed { my.tab } else { their.tab },
                };
                tabs.insert(id, merged);
            }
        }
    }
    for (&id, &my) in &here {
        if !was.contains_key(id) && !there.contains_key(id) {
            tabs.insert(id, my);
        }
    }

    let used: HashSet<&str> = tabs.values().map(|placed| placed.space).collect();
    let spaces = order(
        &base.space_ids(),
        &mine.space_ids(),
        &theirs.space_ids(),
        |id| used.contains(id),
    );
    // One order of all tabs: a tab that comes to another space goes to its place there too.
    let tab_order = order(&base.tab_ids(), &mine.tab_ids(), &theirs.tab_ids(), |id| {
        tabs.contains_key(id)
    });
    let spaces = spaces.into_iter().map(|id| {
        let name = |spaces: &Spaces| spaces.space(id).map(|space| space.name.clone());
        let (old, my, their) = (name(base), name(mine), name(theirs));
        let of_mine = my.is_some() && (my != old || their.is_none());
        let in_space = tab_order.iter().filter(|tab| tabs[**tab].space == id);
        SharedSpace {
            id: id.to_owned(),
            name: if of_mine { my } else { their }.flatten(),
            tabs: in_space.map(|tab| tabs[tab].tab.clone()).collect(),
        }
    });
    Spaces {
        spaces: spaces.collect(),
    }
}

/// The ids of `mine` and `theirs` that `keep` wants, in the order of `mine` when it moved
/// something since `base`, else in that of `theirs`. The ids that only the other one has come
/// after the same id as there.
fn order<'a>(
    base: &[&'a str],
    mine: &[&'a str],
    theirs: &[&'a str],
    keep: impl Fn(&str) -> bool,
) -> Vec<&'a str> {
    let common = |of: &[&'a str], with: &[&'a str]| -> Vec<&'a str> {
        of.iter().filter(|id| with.contains(id)).copied().collect()
    };
    let moved = base.is_empty() || common(base, mine) != common(mine, base);
    let (first, second) = if moved {
        (mine, theirs)
    } else {
        (theirs, mine)
    };
    let mut ids: Vec<&str> = first.iter().filter(|id| keep(id)).copied().collect();
    for (at, &id) in second.iter().enumerate() {
        if !keep(id) || ids.contains(&id) {
            continue;
        }
        let before = second[..at].iter().rev();
        let place = before
            .filter_map(|before| ids.iter().position(|id| id == before))
            .next();
        ids.insert(place.map_or(0, |place| place + 1), id);
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `"work: a b | later: c"`
    fn spaces(text: &str) -> Spaces {
        let space = |text: &str| {
            let (id, tabs) = text.split_once(':').unwrap();
            SharedSpace {
                id: id.trim().to_owned(),
                name: Some(id.trim().to_owned()),
                tabs: tabs.split_whitespace().map(tab).collect(),
            }
        };
        let parts = text.split('|').filter(|part| !part.trim().is_empty());
        Spaces {
            spaces: parts.map(space).collect(),
        }
    }

    fn tab(id: &str) -> SharedTab {
        SharedTab {
            id: id.to_owned(),
            title: None,
            nodes: vec![SharedNode::Session {
                session: id.to_owned(),
            }],
        }
    }

    #[track_caller]
    fn merges(base: &str, mine: &str, theirs: &str, merged: &str) {
        let (base, mine, theirs) = (spaces(base), spaces(mine), spaces(theirs));
        assert_eq!(merge(&base, &mine, &theirs), spaces(merged));
    }

    #[test]
    fn the_changes_of_both_stay() {
        // New tabs.
        merges("w: a", "w: a b", "w: a c", "w: a b c");
        // One closes, one opens.
        merges("w: a b", "w: b", "w: a b c", "w: b c");
        // One moves a tab to another space, one closes another tab.
        merges("w: a b | l: c", "w: a | l: b c", "w: b | l: c", "l: b c");
        // Both move.
        merges("w: a b c", "w: c a b", "w: a b c d", "w: c d a b");
        // Both show the same new session.
        merges("w: a", "w: a | m: b", "w: a | t: b", "w: a | t: b");
        // The order of the spaces.
        merges(
            "w: a | l: b",
            "l: b | w: a",
            "w: a | l: b c",
            "l: b c | w: a",
        );
        merges("w: a | l: b", "w: a | l: b", "l: b | w: a", "l: b | w: a");
    }

    #[test]
    fn a_new_space_comes_with_its_tab() {
        merges("w: a b", "w: a | n: b", "w: a b c", "w: a c | n: b");
        merges("w: a b", "w: a b", "w: a | n: b", "w: a | n: b");
        // Its last tab closed on the other side.
        merges("w: a | l: b", "w: a | l: b", "w: a", "w: a");
    }

    #[test]
    fn a_new_client_brings_its_order_and_gets_the_rest() {
        merges("", "w: a b", "x: b c", "w: a b | x: c");
        merges("", "", "x: b c", "x: b c");
        merges("", "w: a", "", "w: a");
    }

    #[test]
    fn a_name_of_mine_wins_only_when_it_is_new() {
        let base = spaces("w: a");
        let mut renamed = base.clone();
        renamed.spaces[0].name = Some("new".into());
        assert_eq!(merge(&base, &renamed, &base), renamed);
        assert_eq!(merge(&base, &base, &renamed), renamed);
        let mut cleared = base.clone();
        cleared.spaces[0].name = None;
        assert_eq!(merge(&base, &cleared, &base), cleared);
        assert_eq!(merge(&base, &base, &cleared), cleared);
    }

    #[test]
    fn a_split_of_mine_and_a_move_of_theirs_both_stay() {
        let base = spaces("w: a b | l: c");
        let mut split = base.clone();
        split.spaces[0].tabs[0].nodes = vec![
            SharedNode::Split {
                horizontal: true,
                share: 500,
            },
            SharedNode::Session {
                session: "a".into(),
            },
            SharedNode::Session {
                session: "a2".into(),
            },
        ];
        let moved = spaces("w: b | l: c a");
        let merged = merge(&base, &split, &moved);
        assert_eq!(merged.spaces[1].tabs[1].nodes.len(), 3);
        assert_eq!(merged.space_ids(), ["w", "l"]);
    }

    #[test]
    fn a_split_goes_with_one_of_its_parts() {
        let text = r#"{"spaces":[{"id":"w","tabs":[{"id":"a","nodes":[{"horizontal":true,"share":300},{"session":"a"},{"horizontal":false,"share":500},{"session":"b"},{"session":"c"}]},{"id":"d","nodes":[{"session":"d"}]}]}]}"#;
        let all: Spaces = serde_json::from_str(text).unwrap();
        let left = all.with_sessions(&HashSet::new(), |session| session == "a" || session == "c");
        let text = r#"{"spaces":[{"id":"w","tabs":[{"id":"a","nodes":[{"horizontal":true,"share":300},{"session":"a"},{"session":"c"}]}]}]}"#;
        assert_eq!(serde_json::to_string(&left).unwrap(), text);
        assert_eq!(
            all.with_sessions(&HashSet::new(), |_| false),
            Spaces::default()
        );
        let asleep = HashSet::from(["d".to_owned(), "c".to_owned()]);
        let left = all.with_sessions(&asleep, |_| false);
        assert_eq!(left.tabs().map(|tab| &*tab.id).collect::<Vec<_>>(), ["d"]);
    }

    #[test]
    fn the_file_is_readable() {
        let text = r#"{"spaces":[{"id":"w","name":"Work","tabs":[{"id":"a","nodes":[{"horizontal":true,"share":300},{"session":"a"},{"session":"b"}]}]}]}"#;
        let read: Spaces = serde_json::from_str(text).unwrap();
        assert_eq!(serde_json::to_string(&read).unwrap(), text);
        assert_eq!(
            read.spaces[0].tabs[0].sessions().collect::<Vec<_>>(),
            ["a", "b"]
        );
    }
}
