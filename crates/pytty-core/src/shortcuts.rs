//! Shortcut editing for settings windows: each action's default and effective shortcuts,
//! and the `[keybindings]` changes that give an action one shortcut, remove its shortcuts
//! or bring back its defaults. [`crate::Workspace::set_shortcut`] and
//! [`crate::Workspace::revert_shortcut`] write these changes to the config file. Key
//! sequences (ADR 0029) have their own list and their own changes, next to the chords:
//! [`crate::Workspace::add_sequence`], [`crate::Workspace::remove_sequence`].

use crate::action::{
    Action, Binding, DEFAULT_SEND_BINDINGS, KeyBindings, KeyChord, KeySequence, Platform,
    SendBinding, SendKind, SendScope, SequenceKey, Shortcut,
};
use crate::config::{Config, DEFAULT_PREFIX};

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
    /// The key sequences of the action, as `chords` (the defaults with the config applied).
    /// A sequence that uses the `prefix` symbol is off while the prefix is off; show it with
    /// [`KeySequence::label`] and the prefix of [`crate::Workspace::keybindings`].
    pub sequences: Vec<KeySequence>,
    /// The default key sequences of the action.
    pub default_sequences: Vec<KeySequence>,
}

impl ShortcutInfo {
    /// True when the config changes the action's shortcuts: a settings window offers to
    /// revert them ([`crate::Workspace::revert_shortcut`]).
    pub fn is_overridden(&self) -> bool {
        fn differ<T: PartialEq>(now: &[T], defaults: &[T]) -> bool {
            now.len() != defaults.len() || now.iter().any(|item| !defaults.contains(item))
        }
        differ(&self.chords, &self.defaults) || differ(&self.sequences, &self.default_sequences)
    }
}

/// One send-to-terminal binding as a settings window shows it (global or per-profile).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendBindingInfo {
    pub shortcut: Shortcut,
    pub kind: SendKind,
    pub value: String,
    pub primary_only: bool,
    pub is_default: bool,
    pub overridden: bool,
    pub unbound: bool,
}

impl SendBindingInfo {
    /// Human-readable summary of what this binding sends, or "Unbound" when `unbound`.
    pub fn summary(&self) -> String {
        if self.unbound {
            return "Unbound".to_owned();
        }
        format!("{} \"{}\"", self.kind.title(), self.value)
    }

    /// Uppercase space-separated hex preview of the decoded bytes, or empty if `unbound`.
    pub fn hex_preview(&self) -> String {
        if self.unbound {
            return String::new();
        }
        let scope = if self.primary_only {
            SendScope::PrimaryScreen
        } else {
            SendScope::Always
        };
        SendBinding::new(self.kind, self.value.as_str(), scope)
            .map(|b| b.hex_preview())
            .unwrap_or_default()
    }
}

/// One change of the `[keybindings]` table: the key (a shortcut as written in the file)
/// gets `action` as its value, or with `None` the entry is removed. A set entry goes to the
/// end of the table, because a later entry is shown before an earlier one.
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
                sequences: bindings.sequences_for(action),
                default_sequences: defaults.sequences_for(action),
            })
            .collect()
    }

    /// The actions of [`Config::shortcuts`] that the search of a Keyboard Shortcuts page
    /// finds for `query`, best first: the actions that have each word of the query in the
    /// title, then in the title or the id (`toggle_zoom` is "Zoom Pane"), then the actions
    /// whose title matches as in the command palette (fuzzy: "Focus Pane Left" for "font").
    /// Typo-tolerant title matches come only when no action matches otherwise. Equal matches
    /// keep the order of [`Action::all`]. An empty query gives every action. The order does
    /// not depend on `platform`. The settings windows of all platforms must call it, so that
    /// they show the same actions in the same order.
    pub fn search_shortcuts(&self, platform: Platform, query: &str) -> Vec<ShortcutInfo> {
        let all = self.shortcuts(platform);
        let ranked = {
            let titles: Vec<&str> = all.iter().map(|info| info.title.as_str()).collect();
            let ids: Vec<Vec<&str>> = all.iter().map(|info| vec![info.id.as_str()]).collect();
            crate::palette::rank_with_texts(&titles, &ids, query)
        };
        let mut slots: Vec<Option<ShortcutInfo>> = all.into_iter().map(Some).collect();
        ranked
            .into_iter()
            .filter_map(|(index, _)| slots.get_mut(index)?.take())
            .collect()
    }

    /// Active global send-to-terminal bindings and any unbound built-in defaults, for
    /// Settings -> Keyboard Shortcuts -> Send to Terminal.
    pub fn send_bindings(&self, platform: Platform) -> Vec<SendBindingInfo> {
        let bindings = self.keybindings(platform).0;
        let mut out = Vec::new();
        let mut default_chords = Vec::new();
        for (chord_text, default_value) in DEFAULT_SEND_BINDINGS {
            let chord: KeyChord = chord_text.parse().expect("default send chord parses");
            let default_send: SendBinding =
                default_value.parse().expect("default send binding parses");
            default_chords.push(chord);
            match bindings.binding_for(&chord) {
                Some(Binding::Send(active)) => out.push(SendBindingInfo {
                    shortcut: Shortcut::Chord(chord),
                    kind: active.kind,
                    value: active.value.clone(),
                    primary_only: active.scope == SendScope::PrimaryScreen,
                    is_default: true,
                    overridden: *active != default_send,
                    unbound: false,
                }),
                _ => out.push(SendBindingInfo {
                    shortcut: Shortcut::Chord(chord),
                    kind: default_send.kind,
                    value: default_send.value,
                    primary_only: default_send.scope == SendScope::PrimaryScreen,
                    is_default: true,
                    overridden: true,
                    unbound: true,
                }),
            }
        }
        for (shortcut, active) in bindings.send_bindings() {
            if let Shortcut::Chord(chord) = shortcut
                && default_chords.contains(&chord)
            {
                continue;
            }
            out.push(SendBindingInfo {
                shortcut,
                kind: active.kind,
                value: active.value,
                primary_only: active.scope == SendScope::PrimaryScreen,
                is_default: false,
                overridden: true,
                unbound: false,
            });
        }
        out
    }

    /// Per-profile send-to-terminal bindings and explicit `unbind` overrides for `profile`.
    pub fn profile_send_bindings_info(&self, profile: &str) -> Vec<SendBindingInfo> {
        let tables = self.profile_send_bindings().0;
        let Some(table) = tables.get(profile) else {
            return Vec::new();
        };
        table
            .iter()
            .map(|(chord, entry)| match entry {
                Some(send) => SendBindingInfo {
                    shortcut: Shortcut::Chord(chord),
                    kind: send.kind,
                    value: send.value.clone(),
                    primary_only: send.scope == SendScope::PrimaryScreen,
                    is_default: false,
                    overridden: true,
                    unbound: false,
                },
                None => SendBindingInfo {
                    shortcut: Shortcut::Chord(chord),
                    kind: SendKind::Escape,
                    value: String::new(),
                    primary_only: false,
                    is_default: false,
                    overridden: true,
                    unbound: true,
                },
            })
            .collect()
    }

    /// True when `[keybindings]` has any entries or `[keys] prefix` differs from the default.
    pub fn has_custom_shortcuts(&self, platform: Platform) -> bool {
        if !self.keybindings.is_empty() {
            return true;
        }
        if self.keys.prefix.trim() != DEFAULT_PREFIX {
            return true;
        }
        self.shortcuts(platform)
            .iter()
            .any(ShortcutInfo::is_overridden)
            || self.send_bindings(platform).iter().any(|s| s.overridden)
    }

    /// True when any profile defines entries in `[profiles.<name>.keybindings]`.
    pub fn has_profile_keybindings(&self) -> bool {
        self.profiles.values().any(|p| !p.keybindings.is_empty())
    }

    /// Number of profiles that define entries in `[profiles.<name>.keybindings]`.
    pub fn profiles_with_keybindings_count(&self) -> usize {
        self.profiles
            .values()
            .filter(|p| !p.keybindings.is_empty())
            .count()
    }
}

/// The changes of the config's `[keybindings]` that replace the shortcut that `action`
/// shows (the first of [`ShortcutInfo::chords`], [`KeyBindings::chord_for`]) with `chord`.
/// With `None` the shown shortcut goes and nothing replaces it. The other shortcuts of
/// the action stay. A default chord that goes gets an `"unbind"` entry. The new chord gets
/// an entry at the end of the table, also when it is a default, so it is the one that the
/// action shows. Another action that has `chord` loses only that chord.
pub fn set_shortcut_edits(
    config: &Config,
    platform: Platform,
    action: Action,
    chord: Option<KeyChord>,
) -> Vec<KeybindingEdit> {
    let shown = config.keybindings(platform).0.chord_for(action);
    if shown == chord {
        return Vec::new();
    }
    let defaults = KeyBindings::defaults(platform);
    // Entries for `wanted` in any spelling (`Control+T` is `ctrl+t`).
    let remove_entries = |wanted: KeyChord| {
        config
            .keybindings
            .keys()
            .filter(move |key| key.parse::<KeyChord>().ok() == Some(wanted))
            .map(|key| KeybindingEdit {
                chord: key.clone(),
                action: None,
            })
    };
    let mut edits = Vec::new();
    if let Some(old) = shown {
        edits.extend(remove_entries(old));
        // A default chord would come back to its action: keep it free.
        if defaults.action_for(&old).is_some() {
            edits.push(KeybindingEdit {
                chord: old.to_string(),
                action: Some(Action::Unbind.id()),
            });
        }
    }
    if let Some(new) = chord {
        edits.extend(remove_entries(new));
        edits.push(KeybindingEdit {
            chord: new.to_string(),
            action: Some(action.id()),
        });
    }
    edits
}

/// The entries of `[keybindings]` that bind `chord` in any spelling (`Control+T` is `ctrl+t`).
fn entries_of(config: &Config, chord: KeyChord) -> impl Iterator<Item = KeybindingEdit> + '_ {
    config
        .keybindings
        .keys()
        .filter(move |key| key.parse::<KeyChord>().ok() == Some(chord))
        .map(|key| KeybindingEdit {
            chord: key.clone(),
            action: None,
        })
}

/// The changes of `[keybindings]` that give `action` one more shortcut, `chord`. Nothing
/// when the action has it. Another action that has `chord` loses only that chord. The new
/// entry goes to the end of the table, also when `chord` is a default (a default that an
/// `"unbind"` entry removed is bound again): menus show the shortcut of the last entry of
/// an action, so the added shortcut is the one that the action shows. The other shortcuts
/// of the action stay.
pub fn add_shortcut_edits(
    config: &Config,
    platform: Platform,
    action: Action,
    chord: KeyChord,
) -> Vec<KeybindingEdit> {
    if config
        .keybindings(platform)
        .0
        .chords_for(action)
        .contains(&chord)
    {
        return Vec::new();
    }
    let mut edits: Vec<KeybindingEdit> = entries_of(config, chord).collect();
    edits.push(KeybindingEdit {
        chord: chord.to_string(),
        action: Some(action.id()),
    });
    edits
}

/// The changes of `[keybindings]` that take shortcut `chord` away from `action` and leave
/// its other shortcuts: the entries for `chord` go, and a default `chord` gets an
/// `"unbind"` entry at the end. Nothing when the action does not have `chord`.
pub fn remove_shortcut_edits(
    config: &Config,
    platform: Platform,
    action: Action,
    chord: KeyChord,
) -> Vec<KeybindingEdit> {
    if !config
        .keybindings(platform)
        .0
        .chords_for(action)
        .contains(&chord)
    {
        return Vec::new();
    }
    let mut edits: Vec<KeybindingEdit> = entries_of(config, chord).collect();
    if KeyBindings::defaults(platform).action_for(&chord).is_some() {
        edits.push(KeybindingEdit {
            chord: chord.to_string(),
            action: Some(Action::Unbind.id()),
        });
    }
    edits
}

/// `sequence` with the `prefix` symbol for each key that is the chord of `[keys] prefix`
/// now: the sequence that the user records with the prefix key is a sequence of the prefix,
/// and moves with it.
pub fn with_prefix_symbol(config: &Config, sequence: KeySequence) -> KeySequence {
    let prefix = config.keys.prefix.trim().parse::<KeyChord>().ok();
    let symbol = |key: SequenceKey| match key {
        SequenceKey::Chord(chord) if Some(chord) == prefix => SequenceKey::Prefix,
        key => key,
    };
    KeySequence {
        first: symbol(sequence.first),
        second: symbol(sequence.second),
    }
}

/// The entries of `[keybindings]` that bind `sequence` in any spelling (`Prefix+A` is
/// `prefix+a`).
fn sequence_entries(
    config: &Config,
    sequence: KeySequence,
) -> impl Iterator<Item = KeybindingEdit> + '_ {
    config
        .keybindings
        .keys()
        .filter(move |key| key.parse::<KeySequence>().ok() == Some(sequence))
        .map(|key| KeybindingEdit {
            chord: key.clone(),
            action: None,
        })
}

/// The changes of `[keybindings]` that give `action` one more key sequence, `sequence`
/// ([`with_prefix_symbol`] first). Nothing when the action has it. Another action that has
/// the sequence loses it. The new entry goes to the end of the table, so menus and lists
/// show it first.
pub fn add_sequence_edits(
    config: &Config,
    platform: Platform,
    action: Action,
    sequence: KeySequence,
) -> Vec<KeybindingEdit> {
    let sequence = with_prefix_symbol(config, sequence);
    let bindings = config.keybindings(platform).0;
    if bindings.sequence_action(&sequence) == Some(action) {
        return Vec::new();
    }
    let mut edits: Vec<KeybindingEdit> = sequence_entries(config, sequence).collect();
    edits.push(KeybindingEdit {
        chord: sequence.to_string(),
        action: Some(action.id()),
    });
    edits
}

/// The changes of `[keybindings]` that take key sequence `sequence` away from `action`: its
/// entries go, and a default sequence gets an `"unbind"` entry. Nothing when the action
/// does not have the sequence.
pub fn remove_sequence_edits(
    config: &Config,
    platform: Platform,
    action: Action,
    sequence: KeySequence,
) -> Vec<KeybindingEdit> {
    if !config
        .keybindings(platform)
        .0
        .sequences_for(action)
        .contains(&sequence)
    {
        return Vec::new();
    }
    let mut edits: Vec<KeybindingEdit> = sequence_entries(config, sequence).collect();
    if KeyBindings::defaults(platform)
        .sequence_action(&sequence)
        .is_some()
    {
        edits.push(KeybindingEdit {
            chord: sequence.to_string(),
            action: Some(Action::Unbind.id()),
        });
    }
    edits
}

/// The changes of the config's `[keybindings]` that give `action` its default shortcuts
/// and key sequences again: the entries that bind a chord or a sequence to it, and the
/// entries for its default chords and sequences (an `"unbind"`, or a default moved to
/// another action), go.
pub fn revert_shortcut_edits(
    config: &Config,
    platform: Platform,
    action: Action,
) -> Vec<KeybindingEdit> {
    let defaults = KeyBindings::defaults(platform);
    let chords = defaults.chords_for(action);
    let sequences = defaults.sequences_for(action);
    config
        .keybindings
        .iter()
        .filter(|(key, value)| {
            value.parse::<Action>().ok() == Some(action)
                || match key.parse::<Shortcut>() {
                    Ok(Shortcut::Chord(chord)) => chords.contains(&chord),
                    Ok(Shortcut::Sequence(sequence)) => sequences.contains(&sequence),
                    Err(_) => false,
                }
        })
        .map(|(key, _)| KeybindingEdit {
            chord: key.clone(),
            action: None,
        })
        .collect()
}

/// One bound action row in the shortcuts overlay ([`crate::Workspace::shortcuts_overlay`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortcutOverlayItem {
    pub action: Action,
    pub id: String,
    pub title: String,
    /// Active direct shortcuts formatted for the platform (e.g. `"Ctrl+Shift+T"`, `"⌘T"`).
    pub chords: Vec<String>,
    /// Active key sequences formatted for the platform (e.g. `"Ctrl+F, C"`, `"⌃F, C"`).
    pub sequences: Vec<String>,
}

/// One menu-based group of bound actions in the shortcuts overlay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortcutOverlayGroup {
    pub title: String,
    pub items: Vec<ShortcutOverlayItem>,
}

/// Build the grouped active keybindings for the shortcuts overlay from
/// [`crate::menu_bar::MENU_BAR`]. Unbound actions, actions that `shows` leaves out (spaces
/// and machines), and actions unavailable on `platform` are omitted. Submenus with two or more bound actions
/// become their own groups (`"Edit › Find"`); a submenu with one bound action folds into its
/// parent menu so there are no single-row groups.
pub fn build_shortcuts_overlay(
    bindings: &KeyBindings,
    platform: Platform,
    shows: impl Fn(Action) -> bool,
) -> Vec<ShortcutOverlayGroup> {
    use crate::menu_bar::{Item, MENU_BAR};

    let prefix = bindings.prefix();
    let make_item = |id: &str| -> Option<ShortcutOverlayItem> {
        let action: Action = id.parse().ok()?;
        if !shows(action) {
            return None;
        }
        if platform == Platform::Linux && action == Action::ImportSettings {
            return None;
        }
        let chords: Vec<String> = bindings
            .chords_for(action)
            .into_iter()
            .map(|c| c.label(platform))
            .collect();
        let sequences: Vec<String> = bindings
            .sequences_for(action)
            .into_iter()
            .filter(|s| s.chords(prefix).is_some())
            .map(|s| s.label(platform, prefix))
            .collect();
        if chords.is_empty() && sequences.is_empty() {
            return None;
        }
        Some(ShortcutOverlayItem {
            action,
            id: action.id(),
            title: action.title(),
            chords,
            sequences,
        })
    };

    let mut groups = Vec::new();
    for menu in MENU_BAR {
        let mut direct = Vec::new();
        let mut sub_groups = Vec::new();
        for section in menu.sections {
            for item in *section {
                match item {
                    Item::Action { id, .. } => {
                        if let Some(row) = make_item(id) {
                            direct.push(row);
                        }
                    }
                    Item::Submenu(sub) => {
                        let items: Vec<ShortcutOverlayItem> = sub
                            .items()
                            .into_iter()
                            .filter_map(|entry| match entry {
                                Item::Action { id, .. } => make_item(id),
                                Item::Submenu(_) | Item::Slot(_) => None,
                            })
                            .collect();
                        if items.len() >= 2 {
                            sub_groups.push(ShortcutOverlayGroup {
                                title: format!("{} \u{203a} {}", menu.title, sub.title),
                                items,
                            });
                        } else {
                            direct.extend(items);
                        }
                    }
                    Item::Slot(_) => {}
                }
            }
        }
        if !direct.is_empty() {
            groups.push(ShortcutOverlayGroup {
                title: menu.title.to_owned(),
                items: direct,
            });
        }
        groups.extend(sub_groups);
    }
    groups
}

/// Filter `groups` for `query` and optionally restrict to prefix bindings (`prefix_only`:
/// `Some(prefix_label)` keeps only key sequences that start with `prefix_label` and omits
/// direct chords; `None` keeps all bindings). Every whitespace-separated word of `query` must
/// match case-insensitively in the group title, action title, action id, or any remaining
/// chord or key sequence label. Groups with no matching items are omitted.
pub fn filter_shortcuts_overlay(
    groups: &[ShortcutOverlayGroup],
    query: &str,
    prefix_only: Option<&str>,
) -> Vec<ShortcutOverlayGroup> {
    let words: Vec<String> = query.split_whitespace().map(|w| w.to_lowercase()).collect();
    if words.is_empty() && prefix_only.is_none() {
        return groups.to_vec();
    }
    let prefix_head = prefix_only.map(|p| format!("{p}, "));
    let mut out = Vec::new();
    for group in groups {
        let group_lower = group.title.to_lowercase();
        let items: Vec<ShortcutOverlayItem> = group
            .items
            .iter()
            .filter_map(|item| {
                let (chords, sequences) = match prefix_head.as_deref() {
                    Some(head) => {
                        if head == ", " {
                            return None;
                        }
                        let seqs: Vec<String> = item
                            .sequences
                            .iter()
                            .filter(|s| s.starts_with(head))
                            .cloned()
                            .collect();
                        if seqs.is_empty() {
                            return None;
                        }
                        (Vec::new(), seqs)
                    }
                    None => (item.chords.clone(), item.sequences.clone()),
                };
                if !words.is_empty() {
                    let title_lower = item.title.to_lowercase();
                    let id_lower = item.id.to_lowercase();
                    let chords_lower: Vec<String> =
                        chords.iter().map(|c| c.to_lowercase()).collect();
                    let seqs_lower: Vec<String> =
                        sequences.iter().map(|s| s.to_lowercase()).collect();
                    let matches = words.iter().all(|word| {
                        group_lower.contains(word)
                            || title_lower.contains(word)
                            || id_lower.contains(word)
                            || chords_lower.iter().any(|c| c.contains(word))
                            || seqs_lower.iter().any(|s| s.contains(word))
                    });
                    if !matches {
                        return None;
                    }
                }
                Some(ShortcutOverlayItem {
                    action: item.action,
                    id: item.id.clone(),
                    title: item.title.clone(),
                    chords,
                    sequences,
                })
            })
            .collect();
        if !items.is_empty() {
            out.push(ShortcutOverlayGroup {
                title: group.title.clone(),
                items,
            });
        }
    }
    out
}

/// Choose the column count (1 to 4) for a shortcuts overlay of `width_px` logical pixels:
/// 4 columns on wide overlays, 3 on typical desktop/laptop windows, fewer when narrow.
pub fn overlay_column_count(width_px: u32) -> usize {
    if width_px >= 1080 {
        4
    } else if width_px >= 720 {
        3
    } else if width_px >= 480 {
        2
    } else {
        1
    }
}

/// Partition `groups` in order into `columns` (clamped to `1..=groups.len()`) balanced
/// columns, minimizing the tallest column. Each group's weight is its row count plus 2 rows
/// of heading and vertical spacing overhead. Returns indices into `groups`.
pub fn layout_overlay_columns(groups: &[ShortcutOverlayGroup], columns: usize) -> Vec<Vec<usize>> {
    let n = groups.len();
    if n == 0 {
        return Vec::new();
    }
    let cols = columns.clamp(1, n);
    let mut prefix = vec![0usize; n + 1];
    for (i, group) in groups.iter().enumerate() {
        prefix[i + 1] = prefix[i] + group.items.len() + 2;
    }
    let mut dp = vec![vec![usize::MAX; n + 1]; cols + 1];
    let mut split = vec![vec![0usize; n + 1]; cols + 1];
    dp[1][1..=n].copy_from_slice(&prefix[1..=n]);
    for c in 2..=cols {
        for i in c..=n {
            for j in (c - 1)..i {
                let height = dp[c - 1][j].max(prefix[i] - prefix[j]);
                if height < dp[c][i] {
                    dp[c][i] = height;
                    split[c][i] = j;
                }
            }
        }
    }
    let mut result = Vec::with_capacity(cols);
    let mut end = n;
    for c in (1..=cols).rev() {
        let start = split[c][end];
        result.push((start..end).collect());
        end = start;
    }
    result.reverse();
    result
}

/// Entries of `[keybindings]` matching `shortcut` in any spelling.
fn shortcut_entries(config: &Config, shortcut: Shortcut) -> Vec<KeybindingEdit> {
    config
        .keybindings
        .keys()
        .filter(|key| key.parse::<Shortcut>().ok() == Some(shortcut))
        .map(|key| KeybindingEdit {
            chord: key.clone(),
            action: None,
        })
        .collect()
}

/// Changes to `[keybindings]` that bind `shortcut` to `binding`. A sequence using the current
/// prefix chord is normalized with [`with_prefix_symbol`]. If `binding` matches the platform
/// default for `shortcut`, any overriding entries are simply removed.
pub fn set_send_binding_edits(
    config: &Config,
    platform: Platform,
    shortcut: Shortcut,
    binding: &SendBinding,
) -> Vec<KeybindingEdit> {
    let shortcut = match shortcut {
        Shortcut::Chord(chord) => Shortcut::Chord(chord),
        Shortcut::Sequence(sequence) => Shortcut::Sequence(with_prefix_symbol(config, sequence)),
    };
    let mut edits = shortcut_entries(config, shortcut);
    let matches_default = match shortcut {
        Shortcut::Chord(chord) => {
            KeyBindings::defaults(platform)
                .binding_for(&chord)
                .and_then(Binding::as_send)
                == Some(binding)
        }
        Shortcut::Sequence(_) => false,
    };
    if !matches_default {
        edits.push(KeybindingEdit {
            chord: shortcut.to_string(),
            action: Some(binding.to_string()),
        });
    }
    edits
}

/// Changes to `[keybindings]` that remove a send binding on `shortcut` (writing `"unbind"` if
/// `shortcut` has a platform default).
pub fn remove_send_binding_edits(
    config: &Config,
    platform: Platform,
    shortcut: Shortcut,
) -> Vec<KeybindingEdit> {
    let mut edits = shortcut_entries(config, shortcut);
    let defaults = KeyBindings::defaults(platform);
    let has_default = match shortcut {
        Shortcut::Chord(chord) => defaults.binding_for(&chord).is_some(),
        Shortcut::Sequence(sequence) => defaults.sequence_binding(&sequence).is_some(),
    };
    if has_default {
        edits.push(KeybindingEdit {
            chord: shortcut.to_string(),
            action: Some(Action::Unbind.id()),
        });
    }
    edits
}

/// Changes to `[keybindings]` that remove any override on `shortcut` (restoring its platform
/// default, if any).
pub fn revert_send_binding_edits(config: &Config, shortcut: Shortcut) -> Vec<KeybindingEdit> {
    shortcut_entries(config, shortcut)
}

/// Changes to `[keybindings]` that revert all `send_*` bindings and any `"unbind"` overrides
/// of default send bindings (`ctrl+left`, `ctrl+right`), leaving custom app shortcuts intact.
pub fn reset_send_bindings_edits(config: &Config) -> Vec<KeybindingEdit> {
    let default_chords: Vec<KeyChord> = DEFAULT_SEND_BINDINGS
        .iter()
        .map(|(c, _)| c.parse().expect("default send chord parses"))
        .collect();
    config
        .keybindings
        .iter()
        .filter(|(key, value)| match value.parse::<Binding>() {
            Ok(Binding::Send(_)) => true,
            Ok(Binding::Action(Action::Unbind)) => key
                .parse::<KeyChord>()
                .ok()
                .is_some_and(|c| default_chords.contains(&c)),
            _ => false,
        })
        .map(|(key, _)| KeybindingEdit {
            chord: key.clone(),
            action: None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::Direction;

    const LINUX: Platform = Platform::Linux;

    /// `[keybindings]` entries in file order.
    type Entries = Vec<(String, String)>;

    fn entries(pairs: &[(&str, &str)]) -> Entries {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    fn config(entries: &Entries) -> Config {
        let mut text = String::from("[keybindings]\n");
        for (key, value) in entries {
            text.push_str(&format!("{key:?} = {value:?}\n"));
        }
        Config::parse(&text, None).unwrap()
    }

    /// As `ConfigFile::set_keybindings` writes them: a set entry goes to the end.
    fn apply(entries: &mut Entries, edits: &[KeybindingEdit]) {
        for edit in edits {
            entries.retain(|(key, _)| *key != edit.chord);
            if let Some(action) = &edit.action {
                entries.push((edit.chord.clone(), action.clone()));
            }
        }
    }

    fn set(entries: &mut Entries, action: Action, chord: Option<&str>) {
        let chord = chord.map(|c| c.parse().unwrap());
        let edits = set_shortcut_edits(&config(entries), LINUX, action, chord);
        apply(entries, &edits);
    }

    fn info(entries: &Entries, action: Action) -> ShortcutInfo {
        config(entries)
            .shortcuts(LINUX)
            .into_iter()
            .find(|info| info.action == action)
            .unwrap()
    }

    fn chords(texts: &[&str]) -> Vec<KeyChord> {
        texts.iter().map(|t| t.parse().unwrap()).collect()
    }

    #[test]
    fn lists_defaults_and_effective_shortcuts() {
        let all = Config::default().shortcuts(LINUX);
        assert_eq!(all.len(), Action::all().len());
        let split = all
            .iter()
            .find(|i| i.action == Action::Split(Direction::Right))
            .unwrap();
        assert_eq!(split.id, "split:right");
        assert_eq!(split.title, "Split Right");
        assert_eq!(split.defaults, chords(&["super+d"]));
        assert_eq!(split.chords, split.defaults);
        assert!(!split.is_overridden());
        assert!(all.iter().all(|i| !i.is_overridden()));
    }

    #[test]
    fn a_config_entry_overrides_the_defaults() {
        let unbound = entries(&[("super+d", "unbind")]);
        let split = info(&unbound, Action::Split(Direction::Right));
        assert!(split.chords.is_empty());
        assert!(split.is_overridden());
        let same = entries(&[("ctrl+shift+t", "new_tab")]);
        assert!(
            !info(&same, Action::NewTab).is_overridden(),
            "an entry that repeats a default changes nothing"
        );
    }

    #[test]
    fn set_replaces_only_the_shown_chord() {
        let mut e = Entries::new();
        set(&mut e, Action::NextTab, Some("ctrl+alt+n"));
        assert_eq!(
            e,
            entries(&[("alt+super+right", "unbind"), ("ctrl+alt+n", "next_tab")])
        );
        let next = info(&e, Action::NextTab);
        assert_eq!(
            next.chords,
            chords(&["ctrl+alt+n", "ctrl+page_down", "ctrl+tab"])
        );
        assert!(next.is_overridden());

        set(&mut e, Action::NextTab, Some("ctrl+alt+m"));
        assert_eq!(
            e,
            entries(&[("alt+super+right", "unbind"), ("ctrl+alt+m", "next_tab")])
        );
        assert_eq!(
            info(&e, Action::NextTab).chords,
            chords(&["ctrl+alt+m", "ctrl+page_down", "ctrl+tab"])
        );
    }

    #[test]
    fn the_new_chord_is_shown_also_when_it_sorts_first_or_is_a_default() {
        let mut e = entries(&[("ctrl+z", "next_tab"), ("ctrl+y", "next_tab")]);
        assert_eq!(info(&e, Action::NextTab).chords[0], chords(&["ctrl+y"])[0]);
        set(&mut e, Action::NextTab, Some("alt+a"));
        assert_eq!(e, entries(&[("ctrl+z", "next_tab"), ("alt+a", "next_tab")]));
        assert_eq!(
            info(&e, Action::NextTab).chords,
            chords(&[
                "alt+a",
                "ctrl+z",
                "super+alt+right",
                "ctrl+page_down",
                "ctrl+tab"
            ]),
            "the last entry in the file is shown first, whatever the key order"
        );
        let mut e = Entries::new();
        set(&mut e, Action::NextTab, Some("ctrl+tab"));
        assert_eq!(
            e,
            entries(&[("alt+super+right", "unbind"), ("ctrl+tab", "next_tab")])
        );
        assert_eq!(
            info(&e, Action::NextTab).chords,
            chords(&["ctrl+tab", "ctrl+page_down"])
        );
    }

    #[test]
    fn set_moves_only_the_conflicting_chord() {
        let mut e = Entries::new();
        set(&mut e, Action::Quit, Some("ctrl+tab"));
        assert_eq!(e, entries(&[("ctrl+tab", "quit")]));
        assert_eq!(info(&e, Action::Quit).chords, chords(&["ctrl+tab"]));
        assert_eq!(
            info(&e, Action::NextTab).chords,
            chords(&["super+alt+right", "ctrl+page_down"])
        );
    }

    #[test]
    fn set_none_removes_only_the_shown_chord() {
        let mut e = entries(&[("f5", "copy")]);
        set(&mut e, Action::ResizePane(Direction::Left), None);
        assert_eq!(e, entries(&[("f5", "copy"), ("ctrl+super+left", "unbind")]));
        assert_eq!(
            info(&e, Action::ResizePane(Direction::Left)).chords,
            chords(&["ctrl+shift+alt+left"])
        );
        set(&mut e, Action::ResizePane(Direction::Left), None);
        assert!(
            info(&e, Action::ResizePane(Direction::Left))
                .chords
                .is_empty()
        );
        set(&mut e, Action::Copy, None);
        assert_eq!(info(&e, Action::Copy).chords, chords(&["ctrl+shift+c"]));
        assert!(!e.iter().any(|(k, _)| k == "f5"), "f5 was not a default");
    }

    #[test]
    fn a_replaced_default_of_another_action_stays_free() {
        let mut e = entries(&[("ctrl+tab", "copy")]);
        set(&mut e, Action::Copy, Some("ctrl+alt+c"));
        assert_eq!(
            e,
            entries(&[("ctrl+tab", "unbind"), ("ctrl+alt+c", "copy")])
        );
        assert_eq!(
            info(&e, Action::NextTab).chords,
            chords(&["super+alt+right", "ctrl+page_down"])
        );
    }

    #[test]
    fn set_finds_entries_in_any_spelling() {
        let mut e = entries(&[("Control+Alt+N", "copy")]);
        set(&mut e, Action::Paste, Some("ctrl+alt+n"));
        assert_eq!(
            e,
            entries(&[("ctrl+shift+v", "unbind"), ("ctrl+alt+n", "paste")])
        );
    }

    fn add(entries: &mut Entries, action: Action, chord: &str) {
        let edits = add_shortcut_edits(&config(entries), LINUX, action, chord.parse().unwrap());
        apply(entries, &edits);
    }

    fn remove(entries: &mut Entries, action: Action, chord: &str) {
        let edits = remove_shortcut_edits(&config(entries), LINUX, action, chord.parse().unwrap());
        apply(entries, &edits);
    }

    #[test]
    fn add_gives_a_second_and_third_shortcut_and_remove_takes_one_away() {
        let mut e = Entries::new();
        let before = info(&e, Action::NewTab).chords;
        add(&mut e, Action::NewTab, "ctrl+alt+q");
        add(&mut e, Action::NewTab, "ctrl+alt+w");
        let now = info(&e, Action::NewTab).chords;
        // The last entry is shown first; the defaults stay.
        assert_eq!(now[..2], chords(&["ctrl+alt+w", "ctrl+alt+q"]));
        assert_eq!(now[2..], before);
        // The same chord again changes nothing.
        let n = e.len();
        add(&mut e, Action::NewTab, "ctrl+alt+q");
        assert_eq!(e.len(), n);
        remove(&mut e, Action::NewTab, "ctrl+alt+w");
        assert_eq!(
            info(&e, Action::NewTab).chords[0],
            "ctrl+alt+q".parse().unwrap()
        );
        // A default is removed with an "unbind" entry; the rest stays.
        let default = before[0];
        remove(&mut e, Action::NewTab, &default.to_string());
        let now = info(&e, Action::NewTab).chords;
        assert!(!now.contains(&default) && now.contains(&"ctrl+alt+q".parse().unwrap()));
        assert_eq!(now.len(), before.len());
        // A chord that the action does not have: nothing.
        let n = e.len();
        remove(&mut e, Action::NewTab, "ctrl+alt+z");
        assert_eq!(e.len(), n);
    }

    #[test]
    fn add_moves_a_chord_from_another_action_and_binds_an_unbound_default_again() {
        let mut e = entries(&[("ctrl+alt+n", "copy")]);
        add(&mut e, Action::Paste, "Ctrl+Alt+N");
        assert_eq!(e, entries(&[("ctrl+alt+n", "paste")]));
        assert!(
            !info(&e, Action::Copy)
                .chords
                .contains(&"ctrl+alt+n".parse().unwrap())
        );
        let default = info(&Entries::new(), Action::Paste).defaults[0];
        let mut e = Entries::new();
        remove(&mut e, Action::Paste, &default.to_string());
        assert!(!info(&e, Action::Paste).chords.contains(&default));
        add(&mut e, Action::Paste, &default.to_string());
        assert!(info(&e, Action::Paste).chords.contains(&default));
        assert!(!info(&e, Action::Paste).is_overridden());
    }

    #[test]
    fn set_to_the_shown_chord_changes_nothing() {
        let e = Entries::new();
        let edits = set_shortcut_edits(
            &config(&e),
            LINUX,
            Action::Split(Direction::Right),
            "super+d".parse().ok(),
        );
        assert!(edits.is_empty());
        assert!(set_shortcut_edits(&config(&e), LINUX, Action::Quit, None).is_empty());
    }

    #[test]
    fn revert_brings_back_every_default() {
        let mut e = entries(&[
            ("ctrl+n", "next_tab"),
            ("Ctrl+Page_Down", "unbind"),
            ("ctrl+tab", "copy"),
            ("f5", "paste"),
            ("bogus+x", "nope"),
        ]);
        let edits = revert_shortcut_edits(&config(&e), LINUX, Action::NextTab);
        apply(&mut e, &edits);
        assert_eq!(e, entries(&[("f5", "paste"), ("bogus+x", "nope")]));
        let next = info(&e, Action::NextTab);
        assert_eq!(next.chords, next.defaults);
        assert!(!next.is_overridden());
    }

    #[test]
    fn revert_of_a_default_action_changes_nothing() {
        let e = entries(&[("f5", "paste")]);
        assert!(revert_shortcut_edits(&config(&e), LINUX, Action::NewTab).is_empty());
    }

    fn search_ids(config: &Config, platform: Platform, query: &str) -> Vec<String> {
        config
            .search_shortcuts(platform, query)
            .into_iter()
            .map(|info| info.id)
            .collect()
    }

    /// The Keyboard Shortcuts pages of macOS, Windows and Linux show these actions in this
    /// order: the shortcuts of the platforms are different, the order is not.
    #[test]
    fn a_shortcut_search_gives_the_same_order_on_each_platform() {
        let changed = config(&entries(&[("ctrl+alt+9", "toggle_zoom")]));
        for query in ["split", "tab", "copy", "zoom", "font size", ""] {
            let linux = search_ids(&Config::default(), LINUX, query);
            assert!(!linux.is_empty(), "{query}");
            for platform in [Platform::MacOs, Platform::Windows] {
                assert_eq!(
                    search_ids(&Config::default(), platform, query),
                    linux,
                    "{query}"
                );
            }
            assert_eq!(search_ids(&changed, LINUX, query), linux, "{query}");
        }
        let all: Vec<String> = Action::all().into_iter().map(Action::id).collect();
        assert_eq!(search_ids(&Config::default(), LINUX, " "), all);
    }

    #[test]
    fn a_shortcut_search_ranks_titles_then_ids() {
        let found = Config::default().search_shortcuts(LINUX, "zoom");
        assert_eq!(found[0].id, "toggle_zoom");
        assert!(!found[0].chords.is_empty(), "the shortcuts in effect");
        // "Make Text Bigger" has the old words in its id.
        let ids = search_ids(&Config::default(), LINUX, "font size");
        assert_eq!(
            ids,
            [
                "increase_font_size",
                "decrease_font_size",
                "reset_font_size"
            ]
        );
        // The words in the id come before a fuzzy title match ("Focus Pane Left").
        let ids = search_ids(&Config::default(), LINUX, "font");
        assert_eq!(
            ids,
            [
                "increase_font_size",
                "decrease_font_size",
                "reset_font_size",
                "focus_pane:left",
                "focus_pane:right",
                "import_settings"
            ]
        );
        // A title match comes before an id match: "Zoom Pane" is `toggle_zoom`.
        let ids = search_ids(&Config::default(), LINUX, "toggle");
        let at = |id: &str| ids.iter().position(|i| i == id).unwrap();
        assert!(at("toggle_fullscreen") < at("toggle_zoom"), "{ids:?}");
        assert!(search_ids(&Config::default(), LINUX, "zzzzqqq").is_empty());
    }

    #[test]
    fn a_long_shortcut_query_counts_only_its_first_200_characters() {
        let config = Config::default();
        // "zzzz" is after character 200; the cut is in a "€" run, not at a byte offset.
        let long = format!("font size  !{} zzzz", "€".repeat(500));
        let short = search_ids(&config, LINUX, "font size");
        assert_eq!(search_ids(&config, LINUX, &long), short);
    }

    fn sequence(text: &str) -> KeySequence {
        text.parse().unwrap()
    }

    /// `entries` with `[keys] prefix = ""`.
    fn without_prefix(entries: &Entries) -> Config {
        let mut without = config(entries);
        without.keys.prefix = String::new();
        without
    }

    /// The default prefix is `ctrl+f`.
    #[test]
    fn a_sequence_with_the_prefix_chord_is_written_as_a_sequence_of_the_prefix() {
        let mut e = Entries::new();
        let edits = add_sequence_edits(&config(&e), LINUX, Action::Copy, sequence("ctrl+f y"));
        apply(&mut e, &edits);
        assert_eq!(e, entries(&[("prefix+y", "copy")]));
        let copy = info(&e, Action::Copy);
        assert_eq!(copy.sequences, [sequence("prefix+y")]);
        assert!(copy.is_overridden());
        // The same sequence again changes nothing; another action takes it.
        assert!(
            add_sequence_edits(&config(&e), LINUX, Action::Copy, sequence("prefix+y")).is_empty()
        );
        let edits = add_sequence_edits(&config(&e), LINUX, Action::Paste, sequence("Prefix+Y"));
        apply(&mut e, &edits);
        assert_eq!(e, entries(&[("prefix+y", "paste")]));
        // Without a prefix, a recorded chord stays a chord.
        let edits = add_sequence_edits(
            &without_prefix(&e),
            LINUX,
            Action::SelectAll,
            sequence("ctrl+f v"),
        );
        apply(&mut e, &edits);
        assert_eq!(
            e,
            entries(&[("prefix+y", "paste"), ("ctrl+f v", "select_all")])
        );
    }

    #[test]
    fn remove_and_revert_take_sequences_away() {
        let mut e = entries(&[("ctrl+g a", "copy"), ("ctrl+g b", "copy")]);
        let edits = remove_sequence_edits(&config(&e), LINUX, Action::Copy, sequence("ctrl+g a"));
        apply(&mut e, &edits);
        assert_eq!(e, entries(&[("ctrl+g b", "copy")]));
        assert!(
            remove_sequence_edits(&config(&e), LINUX, Action::Paste, sequence("ctrl+g b"))
                .is_empty(),
            "not a sequence of the action"
        );
        let edits = revert_shortcut_edits(&config(&e), LINUX, Action::Copy);
        apply(&mut e, &edits);
        assert!(e.is_empty(), "{e:?}");
        assert!(!info(&e, Action::Copy).is_overridden());
    }

    /// A default key sequence (`prefix+c` of New Tab): its removal writes `unbind`, another
    /// action can take it, and a revert of New Tab gives it back.
    #[test]
    fn a_default_sequence_is_removed_moved_and_reverted() {
        let tab = sequence("prefix+c");
        let mut e = Entries::new();
        assert_eq!(info(&e, Action::NewTab).sequences, [tab]);

        let edits = remove_sequence_edits(&config(&e), LINUX, Action::NewTab, tab);
        apply(&mut e, &edits);
        assert_eq!(e, entries(&[("prefix+c", "unbind")]));
        assert!(info(&e, Action::NewTab).sequences.is_empty());
        assert!(info(&e, Action::NewTab).is_overridden());

        let edits = add_sequence_edits(&config(&e), LINUX, Action::Copy, sequence("ctrl+f c"));
        apply(&mut e, &edits);
        assert_eq!(e, entries(&[("prefix+c", "copy")]));
        assert_eq!(info(&e, Action::Copy).sequences, [tab]);

        let edits = remove_sequence_edits(&config(&e), LINUX, Action::Copy, tab);
        apply(&mut e, &edits);
        assert_eq!(e, entries(&[("prefix+c", "unbind")]));

        let edits = revert_shortcut_edits(&config(&e), LINUX, Action::NewTab);
        apply(&mut e, &edits);
        assert!(e.is_empty(), "{e:?}");
        assert_eq!(info(&e, Action::NewTab).sequences, [tab]);
        assert!(!info(&e, Action::NewTab).is_overridden());
    }

    #[test]
    fn shortcuts_overlay_groups_by_menu_and_filters_inactive_bindings() {
        let cfg = Config::default();
        let bindings = cfg.keybindings(LINUX).0;
        let groups = build_shortcuts_overlay(&bindings, LINUX, |_| true);
        let titles: Vec<&str> = groups.iter().map(|g| g.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "File",
                "Edit",
                "Edit \u{203a} Find",
                "View",
                "View \u{203a} Resize Pane",
                "View \u{203a} Scroll",
                "Window",
                "Window \u{203a} Select Tab",
                "Window \u{203a} Select Space",
                "Window \u{203a} Move Tab to Space",
                "Help",
            ]
        );
        // Window › Move Tab to Space lists Move Tab to Space 1..9 with prefix+ctrl+1..9.
        let move_to_space = groups
            .iter()
            .find(|g| g.title == "Window \u{203a} Move Tab to Space")
            .unwrap();
        assert_eq!(move_to_space.items.len(), 9);
        assert_eq!(move_to_space.items[0].action, Action::MoveTabToSpace(1));
        assert!(move_to_space.items[0].chords.is_empty());
        assert_eq!(move_to_space.items[0].sequences, ["Ctrl+F, Ctrl+1"]);
        // Unbound actions are excluded; New Tab has both a chord and a prefix sequence.
        let file = &groups[0];
        let new_tab = file
            .items
            .iter()
            .find(|i| i.action == Action::NewTab)
            .unwrap();
        assert_eq!(new_tab.chords, ["Ctrl+Shift+T"]);
        assert_eq!(new_tab.sequences, ["Ctrl+F, C"]);
        assert!(
            !file.items.iter().any(|i| i.action == Action::NewTabAtStart),
            "unbound actions are omitted"
        );
        // Help contains ShowShortcutsOverlay with its prefix sequence.
        let help = groups.last().unwrap();
        let overlay = help
            .items
            .iter()
            .find(|i| i.action == Action::ShowShortcutsOverlay)
            .unwrap();
        assert!(overlay.chords.is_empty());
        assert_eq!(overlay.sequences, ["Ctrl+F, ?"]);
        // Without spaces (Windows), space groups and actions are omitted.
        let win_bindings = cfg.keybindings(Platform::Windows).0;
        let win_groups = build_shortcuts_overlay(&win_bindings, Platform::Windows, |_| false);
        assert!(
            !win_groups
                .iter()
                .any(|g| g.title.contains("Space")
                    || g.items.iter().any(|i| i.action.needs_spaces()))
        );
    }

    #[test]
    fn shortcuts_overlay_omits_prefix_sequences_when_prefix_is_off() {
        let cfg = Config::parse("[keys]\nprefix = \"\"\n", None).unwrap();
        let bindings = cfg.keybindings(LINUX).0;
        let groups = build_shortcuts_overlay(&bindings, LINUX, |_| true);
        // ClosePaneNow only has prefix+x, so with prefix off it is omitted.
        assert!(
            !groups
                .iter()
                .flat_map(|g| &g.items)
                .any(|i| i.action == Action::ClosePaneNow)
        );
    }

    #[test]
    fn overlay_columns_preserve_order_and_balance_heights() {
        let cfg = Config::default();
        let bindings = cfg.keybindings(LINUX).0;
        let groups = build_shortcuts_overlay(&bindings, LINUX, |_| true);
        for requested in [1, 2, 3, 4] {
            let cols = layout_overlay_columns(&groups, requested);
            assert_eq!(cols.len(), requested);
            let flat: Vec<usize> = cols.iter().flatten().copied().collect();
            let expected: Vec<usize> = (0..groups.len()).collect();
            assert_eq!(flat, expected, "all groups kept in exact menu order");
            assert!(cols.iter().all(|c| !c.is_empty()));
        }
        // 4 columns on the default Linux groups stay tightly balanced.
        let cols4 = layout_overlay_columns(&groups, 4);
        let heights: Vec<usize> = cols4
            .iter()
            .map(|c| c.iter().map(|&i| groups[i].items.len() + 2).sum())
            .collect();
        let max_h = *heights.iter().max().unwrap();
        let min_h = *heights.iter().min().unwrap();
        assert!(max_h - min_h <= 8, "heights too unbalanced: {heights:?}");
        assert_eq!(overlay_column_count(1536), 4);
        assert_eq!(overlay_column_count(1080), 4);
        assert_eq!(overlay_column_count(960), 3);
        assert_eq!(overlay_column_count(720), 3);
        assert_eq!(overlay_column_count(600), 2);
        assert_eq!(overlay_column_count(400), 1);
    }

    #[test]
    fn shortcuts_overlay_filter_matches_titles_groups_and_bindings() {
        let cfg = Config::default();
        let bindings = cfg.keybindings(LINUX).0;
        let groups = build_shortcuts_overlay(&bindings, LINUX, |_| true);

        // Empty or whitespace query keeps all groups.
        assert_eq!(filter_shortcuts_overlay(&groups, "   ", None), groups);

        // Title match.
        let zoom = filter_shortcuts_overlay(&groups, "zoom", None);
        assert_eq!(zoom.len(), 1);
        assert_eq!(zoom[0].title, "View");
        assert!(zoom[0].items.iter().any(|i| i.action == Action::ToggleZoom));
        assert!(
            zoom[0]
                .items
                .iter()
                .any(|i| i.action == Action::ZoomPaneGroup)
        );

        // Keybinding match (direct chord and prefix sequence).
        let f11 = filter_shortcuts_overlay(&groups, "f11", None);
        assert_eq!(f11.len(), 1);
        assert_eq!(f11[0].items.len(), 1);
        assert_eq!(f11[0].items[0].action, Action::ToggleFullscreen);

        let prefix_items = filter_shortcuts_overlay(&groups, "ctrl+f", None);
        assert!(
            prefix_items
                .iter()
                .flat_map(|g| &g.items)
                .any(|i| i.action == Action::ClosePaneNow)
        );

        // Prefix-only mode keeps only commands bound behind the prefix and drops direct chords.
        let prefix_only = filter_shortcuts_overlay(&groups, "", Some("Ctrl+F"));
        assert!(!prefix_only.is_empty());
        assert!(
            prefix_only
                .iter()
                .flat_map(|g| &g.items)
                .all(|i| i.chords.is_empty() && !i.sequences.is_empty())
        );
        assert!(
            !prefix_only
                .iter()
                .flat_map(|g| &g.items)
                .any(|i| i.action == Action::NewWindow),
            "commands without a prefix sequence are omitted"
        );
        // Combined prefix-only + query filters within prefix bindings only.
        let prefix_zoom = filter_shortcuts_overlay(&groups, "zoom", Some("Ctrl+F"));
        assert_eq!(prefix_zoom.len(), 1);
        assert_eq!(prefix_zoom[0].items.len(), 1);
        assert_eq!(prefix_zoom[0].items[0].action, Action::ToggleZoom);
        assert!(filter_shortcuts_overlay(&groups, "", Some("")).is_empty());

        // Group + multi-word match.
        let scroll_top = filter_shortcuts_overlay(&groups, "scroll top", None);
        assert_eq!(scroll_top.len(), 1);
        assert_eq!(scroll_top[0].items[0].action, Action::ScrollToTop);

        // Unmatched query returns empty.
        assert!(filter_shortcuts_overlay(&groups, "zzzznotfound", None).is_empty());
    }

    #[test]
    fn send_binding_edits_add_override_remove_revert_and_reset() {
        let mut e = Entries::new();
        let defaults = config(&e).send_bindings(LINUX);
        assert_eq!(defaults.len(), 2);
        assert_eq!(defaults[0].shortcut, "ctrl+left".parse().unwrap());
        assert!(defaults[0].is_default && defaults[0].primary_only && !defaults[0].overridden);
        assert!(!config(&e).has_custom_shortcuts(LINUX));

        // Override ctrl+left to Always scope.
        let always_b = SendBinding::new(SendKind::Escape, "b", SendScope::Always).unwrap();
        let edits =
            set_send_binding_edits(&config(&e), LINUX, "ctrl+left".parse().unwrap(), &always_b);
        apply(&mut e, &edits);
        assert_eq!(e, entries(&[("ctrl+left", "send_escape:b")]));
        let now = config(&e).send_bindings(LINUX);
        assert!(now[0].overridden && !now[0].primary_only && !now[0].unbound);
        assert!(config(&e).has_custom_shortcuts(LINUX));

        // Remove default ctrl+left writes unbind; remove custom deletes it.
        let edits = remove_send_binding_edits(&config(&e), LINUX, "ctrl+left".parse().unwrap());
        apply(&mut e, &edits);
        assert_eq!(e, entries(&[("ctrl+left", "unbind")]));
        assert!(config(&e).send_bindings(LINUX)[0].unbound);

        // Add a custom send_text binding and a custom app action.
        let text_b = SendBinding::new(SendKind::Text, r"git status\r", SendScope::Always).unwrap();
        let edits =
            set_send_binding_edits(&config(&e), LINUX, "ctrl+shift+g".parse().unwrap(), &text_b);
        apply(&mut e, &edits);
        e.push(("f5".into(), "new_tab".into()));

        // Reset send bindings removes send_* and ctrl+left unbind, keeping f5 = new_tab.
        let edits = reset_send_bindings_edits(&config(&e));
        apply(&mut e, &edits);
        assert_eq!(e, entries(&[("f5", "new_tab")]));

        // Setting ctrl+left back to its default writes no entry.
        let def_b = SendBinding::new(SendKind::Escape, "b", SendScope::PrimaryScreen).unwrap();
        let edits =
            set_send_binding_edits(&config(&e), LINUX, "ctrl+left".parse().unwrap(), &def_b);
        assert!(edits.is_empty());
    }
}
