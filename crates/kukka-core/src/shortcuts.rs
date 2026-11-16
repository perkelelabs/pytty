//! Shortcut editing for settings windows: each action's default and effective shortcuts,
//! and the `[keybindings]` changes that give an action one shortcut, remove its shortcuts
//! or bring back its defaults. [`crate::Workspace::set_shortcut`] and
//! [`crate::Workspace::revert_shortcut`] write these changes to the config file.

use std::collections::BTreeMap;

use crate::action::{Action, KeyBindings, KeyChord, Platform};
use crate::config::Config;

/// One action as a shortcut editor shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortcutInfo {
    pub action: Action,
    /// The config-file spelling, e.g. `split:right`.
    pub id: String,
    pub title: String,
    /// The shortcuts in effect: the defaults with the config's `[keybindings]` applied.
    pub chords: Vec<KeyChord>,
    /// The platform's default shortcuts.
    pub defaults: Vec<KeyChord>,
}

impl ShortcutInfo {
    /// True when the config changes the action's shortcuts: a settings window offers to
    /// revert them ([`crate::Workspace::revert_shortcut`]).
    pub fn is_overridden(&self) -> bool {
        self.chords.len() != self.defaults.len()
            || self
                .chords
                .iter()
                .any(|chord| !self.defaults.contains(chord))
    }
}

/// One change of the `[keybindings]` table: the key (a shortcut as written in the file)
/// gets `action` as its value, or with `None` the entry is removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeybindingEdit {
    pub chord: String,
    pub action: Option<String>,
}

impl Config {
    /// Every action of [`Action::all`] with its shortcuts in effect and its defaults.
    pub fn shortcuts(&self, platform: Platform) -> Vec<ShortcutInfo> {
        let defaults = KeyBindings::defaults(platform);
        let bindings = self.keybindings(platform).0;
        Action::all()
            .into_iter()
            .map(|action| ShortcutInfo {
                action,
                id: action.id(),
                title: action.title(),
                chords: bindings.chords_for(action),
                defaults: defaults.chords_for(action),
            })
            .collect()
    }
}

/// The changes of `table` (the `[keybindings]` of the config) that give `action` exactly
/// `chord` as its shortcut, or with `None` no shortcut. Another action that has `chord`
/// loses it. Defaults of `action` that it must not keep get `"unbind"` entries.
pub fn set_shortcut_edits(
    table: &BTreeMap<String, String>,
    platform: Platform,
    action: Action,
    chord: Option<KeyChord>,
) -> Vec<KeybindingEdit> {
    let defaults = KeyBindings::defaults(platform).chords_for(action);
    let mut edits = BTreeMap::new();
    // Chords that keep an entry of their own: their defaults do not apply.
    let mut kept = Vec::new();
    for (key, value) in table {
        let parsed = key.parse::<KeyChord>().ok();
        let value = value.parse::<Action>().ok();
        if value == Some(action) || (parsed.is_some() && parsed == chord) {
            edits.insert(key.clone(), None);
        } else if let (Some(parsed), Some(_)) = (parsed, value) {
            kept.push(parsed);
        }
    }
    for default in &defaults {
        if Some(*default) != chord && !kept.contains(default) {
            edits.insert(default.to_string(), Some(Action::Unbind.id()));
        }
    }
    if let Some(chord) = chord
        && !defaults.contains(&chord)
    {
        edits.insert(chord.to_string(), Some(action.id()));
    }
    into_edits(edits)
}

/// The changes of `table` that give `action` its default shortcuts again: the entries
/// that bind a chord to it, and the entries for its default chords (an `"unbind"`, or a
/// default chord moved to another action), go.
pub fn revert_shortcut_edits(
    table: &BTreeMap<String, String>,
    platform: Platform,
    action: Action,
) -> Vec<KeybindingEdit> {
    let defaults = KeyBindings::defaults(platform).chords_for(action);
    let edits = table
        .iter()
        .filter(|(key, value)| {
            value.parse::<Action>().ok() == Some(action)
                || key
                    .parse::<KeyChord>()
                    .is_ok_and(|chord| defaults.contains(&chord))
        })
        .map(|(key, _)| (key.clone(), None))
        .collect();
    into_edits(edits)
}

fn into_edits(edits: BTreeMap<String, Option<String>>) -> Vec<KeybindingEdit> {
    edits
        .into_iter()
        .map(|(chord, action)| KeybindingEdit { chord, action })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::Direction;

    const LINUX: Platform = Platform::Linux;

    fn table(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
        entries
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    fn apply(table: &mut BTreeMap<String, String>, edits: &[KeybindingEdit]) {
        for edit in edits {
            match &edit.action {
                Some(action) => table.insert(edit.chord.clone(), action.clone()),
                None => table.remove(&edit.chord),
            };
        }
    }

    fn info(table: &BTreeMap<String, String>, action: Action) -> ShortcutInfo {
        let mut config = Config::default();
        config.keybindings = table.clone();
        config
            .shortcuts(LINUX)
            .into_iter()
            .find(|info| info.action == action)
            .unwrap()
    }

    fn chord(text: &str) -> KeyChord {
        text.parse().unwrap()
    }

    fn chords(texts: &[&str]) -> Vec<KeyChord> {
        texts.iter().map(|t| chord(t)).collect()
    }

    #[test]
    fn lists_defaults_and_effective_shortcuts() {
        let config = Config::default();
        let all = config.shortcuts(LINUX);
        assert_eq!(all.len(), Action::all().len());
        let split = all
            .iter()
            .find(|i| i.action == Action::Split(Direction::Right))
            .unwrap();
        assert_eq!(split.id, "split:right");
        assert_eq!(split.title, "Split Right");
        assert_eq!(split.defaults, chords(&["super+d", "ctrl+shift+o"]));
        assert_eq!(split.chords, split.defaults);
        assert!(!split.is_overridden());
        assert!(all.iter().all(|i| !i.is_overridden()));
    }

    #[test]
    fn a_config_entry_overrides_the_defaults() {
        let unbound = table(&[("super+d", "unbind")]);
        let split = info(&unbound, Action::Split(Direction::Right));
        assert_eq!(split.chords, chords(&["ctrl+shift+o"]));
        assert!(split.is_overridden());
        let same = table(&[("ctrl+shift+t", "new_tab")]);
        assert!(
            !info(&same, Action::NewTab).is_overridden(),
            "an entry that repeats a default changes nothing"
        );
    }

    #[test]
    fn set_replaces_every_shortcut_of_the_action() {
        let mut t = table(&[("alt+x", "next_tab")]);
        let edits = set_shortcut_edits(&t, LINUX, Action::NextTab, Some(chord("ctrl+n")));
        apply(&mut t, &edits);
        assert_eq!(
            t,
            table(&[
                ("alt+super+right", "unbind"),
                ("ctrl+n", "next_tab"),
                ("ctrl+page_down", "unbind"),
                ("ctrl+tab", "unbind"),
            ])
        );
        let next = info(&t, Action::NextTab);
        assert_eq!(next.chords, chords(&["ctrl+n"]));
        assert!(next.is_overridden());
    }

    #[test]
    fn set_to_a_default_chord_writes_no_entry_for_it() {
        let mut t = table(&[("super+d", "unbind")]);
        let edits = set_shortcut_edits(
            &t,
            LINUX,
            Action::Split(Direction::Right),
            Some(chord("super+d")),
        );
        apply(&mut t, &edits);
        assert_eq!(t, table(&[("ctrl+shift+o", "unbind")]));
        assert_eq!(
            info(&t, Action::Split(Direction::Right)).chords,
            chords(&["super+d"])
        );
    }

    #[test]
    fn set_moves_a_chord_from_another_action() {
        let mut t = BTreeMap::new();
        let edits = set_shortcut_edits(&t, LINUX, Action::Quit, Some(chord("ctrl+shift+t")));
        apply(&mut t, &edits);
        assert_eq!(t, table(&[("ctrl+shift+t", "quit")]));
        assert_eq!(info(&t, Action::Quit).chords, chords(&["ctrl+shift+t"]));
        let new_tab = info(&t, Action::NewTab);
        assert!(new_tab.chords.is_empty());
        assert!(new_tab.is_overridden());
    }

    #[test]
    fn set_none_removes_every_shortcut() {
        let mut t = table(&[("alt+x", "split:right"), ("f5", "copy")]);
        let edits = set_shortcut_edits(&t, LINUX, Action::Split(Direction::Right), None);
        apply(&mut t, &edits);
        assert_eq!(
            t,
            table(&[
                ("ctrl+shift+o", "unbind"),
                ("f5", "copy"),
                ("super+d", "unbind"),
            ])
        );
        assert!(info(&t, Action::Split(Direction::Right)).chords.is_empty());
    }

    #[test]
    fn set_finds_entries_in_any_spelling() {
        let mut t = table(&[("Control+Shift+N", "copy")]);
        let edits = set_shortcut_edits(&t, LINUX, Action::Paste, Some(chord("ctrl+shift+n")));
        apply(&mut t, &edits);
        assert_eq!(
            t,
            table(&[("ctrl+shift+n", "paste"), ("ctrl+shift+v", "unbind")])
        );
    }

    #[test]
    fn set_keeps_a_default_that_another_entry_already_took() {
        let mut t = table(&[("ctrl+tab", "copy")]);
        let edits = set_shortcut_edits(&t, LINUX, Action::NextTab, Some(chord("ctrl+n")));
        apply(&mut t, &edits);
        assert_eq!(t.get("ctrl+tab").map(String::as_str), Some("copy"));
        assert_eq!(info(&t, Action::NextTab).chords, chords(&["ctrl+n"]));
    }

    #[test]
    fn set_ignores_invalid_entries() {
        let mut t = table(&[("super+d", "no_such_action"), ("bogus+x", "split:right")]);
        let edits = set_shortcut_edits(
            &t,
            LINUX,
            Action::Split(Direction::Right),
            Some(chord("alt+o")),
        );
        apply(&mut t, &edits);
        assert_eq!(
            info(&t, Action::Split(Direction::Right)).chords,
            chords(&["alt+o"])
        );
        assert!(!t.contains_key("bogus+x"), "its value names the action");
    }

    #[test]
    fn revert_brings_back_the_defaults() {
        let mut t = table(&[
            ("ctrl+n", "next_tab"),
            ("Ctrl+Page_Down", "unbind"),
            ("ctrl+tab", "copy"),
            ("f5", "paste"),
            ("bogus+x", "nope"),
        ]);
        let edits = revert_shortcut_edits(&t, LINUX, Action::NextTab);
        apply(&mut t, &edits);
        assert_eq!(t, table(&[("bogus+x", "nope"), ("f5", "paste")]));
        let next = info(&t, Action::NextTab);
        assert_eq!(next.chords, next.defaults);
        assert!(!next.is_overridden());
    }

    #[test]
    fn revert_of_a_default_action_changes_nothing() {
        let t = table(&[("f5", "paste")]);
        assert!(revert_shortcut_edits(&t, LINUX, Action::NewTab).is_empty());
    }
}
