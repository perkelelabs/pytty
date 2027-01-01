//! Command palette data: every action, open tab, profile and colour scheme as a flat list,
//! fuzzy-ranked (frizbee: Smith-Waterman with affine gaps, typo-tolerant for longer
//! queries) so frontends only draw a native list and run the chosen item.

use std::collections::HashMap;
use std::fmt;

use frizbee::{Config as MatchConfig, Matcher, Matching, Pattern};

use crate::action::Action;
use crate::config::{Appearance, ConfigError, color_schemes};
use crate::layout::{LayoutNodeKind, PaneId, TabId, TabSnapshot, WindowId};
use crate::workspace::Workspace;

/// What a palette item is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PaletteKind {
    Action,
    /// Opens a new tab or a new window with the profile.
    Profile,
    /// Switches to an open tab.
    Tab,
    /// Makes it the scheme for its appearance (`theme.dark` or `theme.light`).
    ColorScheme,
    /// Goes to a pane of the activity list ([`Workspace::activity_items`]).
    Pane,
}

/// One row of the palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteItem {
    /// Pass to [`Workspace::run_palette_item`]: `action:<id>`, `tab:<id>`,
    /// `pane:<id>`, `profile:<name>` (a tab), `profile-window:<name>` (a window) or
    /// `scheme:<name>`.
    pub id: String,
    pub title: String,
    pub subtitle: String,
    /// The action's shortcut as the platform writes it (`⇧⌘T`, `Ctrl+Shift+T`), or its key
    /// sequence when it has no shortcut of one chord (`Ctrl+B, F`).
    pub shortcut_label: Option<String>,
    pub kind: PaletteKind,
    /// Character indices into `title` that matched the query, ascending (to embolden).
    pub matched: Vec<u32>,
    /// False for an action that cannot run now: `subtitle` tells why, the item comes after
    /// every enabled item, and [`Workspace::run_palette_item`] does nothing for it. Draw it
    /// dimmed and keep the palette open when it is chosen. Tabs, profiles and colour
    /// schemes are always enabled.
    pub enabled: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum PaletteError {
    #[error("unknown palette item `{0}`")]
    Unknown(String),
    #[error(transparent)]
    Session(#[from] crate::session::Error),
    #[error(transparent)]
    Config(#[from] ConfigError),
}

impl fmt::Display for PaletteKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Action => "Action",
            Self::Profile => "Profile",
            Self::Tab => "Tab",
            Self::ColorScheme => "Color Scheme",
            Self::Pane => "Pane",
        })
    }
}

impl Workspace {
    /// Palette rows for `query`, best match first; an empty query lists everything (enabled
    /// actions, then tabs, profiles and colour schemes, then disabled actions). Space-separated
    /// words must all match (fzf syntax: `'exact`, `^prefix`, `suffix$`, `!not`). Titles are
    /// searched, and below their matches the tabs whose machine, space or directory have the
    /// words. Typo-tolerant matches are added below the others only when fewer than three
    /// enabled items match. Disabled actions always come after the enabled items. `matched`
    /// marks the title's characters (for a non-empty query it is empty only for a tab that
    /// was not found by its title alone).
    pub fn palette_items(&self, query: &str) -> Vec<PaletteItem> {
        filter_items(self.all_palette_items(), query, &self.tab_places())
    }

    /// Run a palette item by its id. Returns whether it did anything; a disabled action
    /// does nothing.
    pub fn run_palette_item(&mut self, id: &str) -> Result<bool, PaletteError> {
        let unknown = || PaletteError::Unknown(id.to_owned());
        let (kind, rest) = id.split_once(':').ok_or_else(unknown)?;
        let target = self.palette_target();
        match kind {
            "action" => {
                let action: Action = rest.parse().map_err(|_| unknown())?;
                match target {
                    Some(pane) if !self.action_info(action, pane).enabled => Ok(false),
                    Some(pane) => Ok(self.perform(action, pane)?),
                    None if action == Action::NewWindow => {
                        self.open_window(None)?;
                        Ok(true)
                    }
                    None => Ok(false),
                }
            }
            "tab" => {
                let tab = TabId::from_raw(rest.parse().map_err(|_| unknown())?);
                let Some((window, pane)) = self.palette_tab(tab) else {
                    return Ok(false);
                };
                self.select_tab(window, tab);
                Ok(self.activate_pane(pane))
            }
            "profile" | "profile-window" => {
                if !self.config().has_profile(rest) {
                    return Err(unknown());
                }
                let action = match kind {
                    "profile" => Action::NewTab,
                    _ => Action::NewWindow,
                };
                Ok(self.open_with_profile(action, target, rest)?)
            }
            "scheme" => {
                let themes = self.config_path().map(crate::config::Config::themes_dir);
                let scheme = color_schemes(themes.as_deref())
                    .into_iter()
                    .find(|s| s.name == rest)
                    .ok_or_else(unknown)?;
                let key = match scheme.appearance {
                    Appearance::Dark => "theme.dark",
                    Appearance::Light => "theme.light",
                };
                self.set_config(key, scheme.name)?;
                Ok(true)
            }
            "pane" => {
                let pane = PaneId::from_raw(rest.parse().map_err(|_| unknown())?);
                Ok(self.activate_pane(pane))
            }
            _ => Err(unknown()),
        }
    }

    /// The pane palette actions apply to: the focused pane of the focused (else first) window.
    fn palette_target(&self) -> Option<PaneId> {
        let window = self
            .focused_window()
            .or_else(|| self.windows().first().copied())?;
        self.focused_pane(window)
    }

    /// The window and the focused pane of `tab`, which can be in a space that does not
    /// show.
    fn palette_tab(&self, tab: TabId) -> Option<(WindowId, PaneId)> {
        self.windows().into_iter().find_map(|window| {
            let spaces = self.spaces(window)?.spaces;
            let mut tabs = spaces.iter().flat_map(|space| &space.tabs);
            let found = tabs.find(|t| t.id == tab)?;
            Some((window, found.focused))
        })
    }

    /// What a tab can be found by besides its title, for each tab row of the palette by its
    /// id: the names of its machine and its space, and its directory.
    fn tab_places(&self) -> HashMap<String, String> {
        let mut places = HashMap::new();
        for all in self.windows().into_iter().filter_map(|w| self.spaces(w)) {
            for space in &all.spaces {
                let machine = self.machine_name(space.machine.as_deref());
                for tab in &space.tabs {
                    let cwd = self.session(tab.focused).and_then(|s| s.cwd());
                    let cwd = cwd.map_or(String::new(), |cwd| cwd.path.display().to_string());
                    let place = format!("{machine}\n{}\n{cwd}", space.name);
                    places.insert(format!("tab:{}", tab.id.get()), place);
                    for pane in other_panes(tab) {
                        let cwd = self.session(pane).and_then(|s| s.cwd());
                        let cwd = cwd.map_or(String::new(), |cwd| cwd.path.display().to_string());
                        let place = format!("{machine}\n{}\n{cwd}", space.name);
                        places.insert(format!("pane:{}", pane.get()), place);
                    }
                }
            }
        }
        places
    }

    fn all_palette_items(&self) -> Vec<PaletteItem> {
        let mut items = Vec::new();
        let item = |id: String, title: String, subtitle: String, kind| PaletteItem {
            id,
            title,
            subtitle,
            shortcut_label: None,
            kind,
            matched: Vec::new(),
            enabled: true,
        };
        if let Some(target) = self.palette_target() {
            let platform = self.platform();
            for info in self.actions(target) {
                if info.action == Action::QuitAndEndPrograms && !self.keeps_programs()
                    || info.action == Action::RelaunchToUpdate && !self.update_waits()
                    || !self.shows_action(info.action)
                {
                    continue;
                }
                let category = action_category(&info.id);
                let subtitle = match info.unavailable {
                    Some(why) => format!("{category} \u{b7} {why}"),
                    None => category.to_owned(),
                };
                let mut row = item(
                    format!("action:{}", info.id),
                    info.title,
                    subtitle,
                    PaletteKind::Action,
                );
                row.shortcut_label = self.keybindings().shortcut_label(info.action, platform);
                row.enabled = info.enabled;
                items.push(row);
            }
        }
        let windows = self.windows();
        let count = windows.len();
        let first_tab = items.len();
        let mut favorites = 0;
        for (w, window) in windows.into_iter().enumerate() {
            let Some(all) = self.spaces(window) else {
                continue;
            };
            for space in &all.spaces {
                let full_name = match &space.machine {
                    Some(machine) => format!("{machine}: {}", space.name),
                    None => space.name.clone(),
                };
                let name =
                    (all.spaces.len() > 1 || space.machine.is_some()).then_some(full_name.as_str());
                for (t, tab) in space.tabs.iter().enumerate() {
                    let row = |id: String, title: String, pane: PaneId| {
                        let mut subtitle = place(Some(t), name, w, count);
                        if let Some(cwd) = self.session(pane).and_then(|s| s.cwd()) {
                            subtitle.push_str(&format!(" - {}", cwd.path.display()));
                        }
                        if tab.favorite {
                            subtitle = format!("Favorite \u{b7} {subtitle}");
                        }
                        item(id, title, subtitle, PaletteKind::Tab)
                    };
                    let mut rows = vec![row(
                        format!("tab:{}", tab.id.get()),
                        tab.title.clone(),
                        tab.focused,
                    )];
                    // The title of a tab is that of its focused pane: the others have rows too.
                    for pane in other_panes(tab) {
                        let title = self.pane_tab_title(pane).unwrap_or_default();
                        rows.push(row(format!("pane:{}", pane.get()), title, pane));
                    }
                    if tab.favorite {
                        let at = first_tab + favorites;
                        favorites += rows.len();
                        items.splice(at..at, rows);
                    } else {
                        items.extend(rows);
                    }
                }
            }
        }
        // With the words of the menus, so that a search for them finds the rows too.
        for name in self.config().profile_names() {
            for (kind, title) in [
                ("profile", "New Tab with Profile"),
                ("profile-window", "New Window with Profile"),
            ] {
                items.push(item(
                    format!("{kind}:{name}"),
                    format!("{title}: {name}"),
                    "Profile".into(),
                    PaletteKind::Profile,
                ));
            }
        }
        let themes = self.config_path().map(crate::config::Config::themes_dir);
        let theme = &self.config().theme;
        for scheme in color_schemes(themes.as_deref()) {
            let (mode, current) = match scheme.appearance {
                Appearance::Dark => ("dark", &theme.dark),
                Appearance::Light => ("light", &theme.light),
            };
            let mut subtitle = format!("Colour scheme, {mode}");
            if *current == scheme.name {
                subtitle.push_str(" (current)");
            }
            items.push(item(
                format!("scheme:{}", scheme.name),
                scheme.title,
                subtitle,
                PaletteKind::ColorScheme,
            ));
        }
        disabled_last(&mut items);
        items
    }
}

/// Where the tab `tab` (an index in its space) of the window `window` (an index of
/// `windows`) is, for people: `Tab 3`, or `Pinned` for the pinned panes (`tab` is `None`),
/// then ` of pytty` with the name of its space (`space`: give it only when the window has
/// two or more spaces), then ` in window 2` when two or more windows are open. The tab rows
/// of the palette and the activity list use it, so the two texts stay equal.
pub(crate) fn place(
    tab: Option<usize>,
    space: Option<&str>,
    window: usize,
    windows: usize,
) -> String {
    let mut place = match tab {
        Some(tab) => format!("Tab {}", tab + 1),
        None => "Pinned".to_owned(),
    };
    if let Some(space) = space {
        place.push_str(&format!(" of {space}"));
    }
    if windows > 1 {
        place.push_str(&format!(" in window {}", window + 1));
    }
    place
}

/// Below this many exact matches of enabled items, typo-tolerant ones are added after them.
const MIN_EXACT_MATCHES: usize = 3;

/// The characters of a query that the searches of a settings window use ([`rank_with_texts`]).
pub(crate) const MAX_QUERY_CHARS: usize = 200;

/// The `items` whose titles match `query`, ranked as the palette ranks them, with their
/// `matched` characters; an empty query keeps all of them in their order. `places` has more
/// text of some items by their id: an item with each word in its title or there comes after
/// the matches of the titles. Disabled items come after the enabled ones.
pub(crate) fn filter_items(
    items: Vec<PaletteItem>,
    query: &str,
    places: &HashMap<String, String>,
) -> Vec<PaletteItem> {
    let query = query.trim();
    if query.is_empty() {
        return items;
    }
    let titles: Vec<&str> = items.iter().map(|i| i.title.as_str()).collect();
    let by_place = match_places(&items, query, places);
    // Disabled matches do not count towards the typo-tolerant fallback, so the enabled
    // results are the same as when the palette did not list disabled actions.
    let enabled = |i: usize| items.get(i).is_some_and(|i| i.enabled);
    let found = rank_titles_and(&titles, query, by_place, enabled);
    let mut slots: Vec<Option<PaletteItem>> = items.into_iter().map(Some).collect();
    let mut ranked: Vec<PaletteItem> = found
        .into_iter()
        .filter_map(|(index, matched)| {
            let mut item = slots.get_mut(index)?.take()?;
            item.matched = matched;
            Some(item)
        })
        .collect();
    disabled_last(&mut ranked);
    ranked
}

/// The `items` with a text in `places` that have each word of `query` in the title or in that
/// text, in their order. The syntax for titles (`!not`, `^prefix`, ...) finds nothing here.
fn match_places(
    items: &[PaletteItem],
    query: &str,
    places: &HashMap<String, String>,
) -> Vec<(usize, Vec<u32>)> {
    let query = query.to_lowercase();
    let has_words = |item: &PaletteItem| {
        places.get(&item.id).is_some_and(|place| {
            let text = format!("{}\n{place}", item.title).to_lowercase();
            query.split_whitespace().all(|word| text.contains(word))
        })
    };
    let found = items.iter().enumerate().filter(|(_, item)| has_words(item));
    found.map(|(index, _)| (index, Vec::new())).collect()
}

/// Move the disabled items after the enabled ones; each part keeps its order.
fn disabled_last(items: &mut [PaletteItem]) {
    // A stable sort, and `false` (enabled) sorts first.
    items.sort_by_key(|item| !item.enabled);
}

/// Rank `titles` against `patterns`, best first: `(index, matched character indices)`.
/// Matches that highlight nothing (only negated words) are left out.
fn match_titles(
    titles: &[&str],
    patterns: impl Iterator<Item = Pattern>,
) -> Vec<(usize, Vec<u32>)> {
    let patterns: Vec<Pattern> = patterns.collect();
    let mut matcher = Matcher::from_patterns(&patterns, &MatchConfig::default());
    matcher
        .match_list_indices(titles)
        .into_iter()
        .filter_map(|m| {
            let index = usize::try_from(m.index).ok()?;
            let title = titles.get(index)?;
            let mut matched = if title.is_ascii() {
                let mut indices = m.indices;
                indices.retain(|&byte| usize::try_from(byte).is_ok_and(|b| b < title.len()));
                indices
            } else {
                m.indices
                    .into_iter()
                    .filter_map(|byte| char_index(title, byte))
                    .collect()
            };
            matched.sort_unstable();
            matched.dedup();
            (!matched.is_empty()).then_some((index, matched))
        })
        .collect()
}

/// Titles matching `query` with the matched character indices, best first. Space-separated
/// words must all match (fzf syntax: `'exact`, `^prefix`, `suffix$`, `!not`). Typo-tolerant
/// matches follow the others, only when fewer than three titles with `counts(index)` match.
pub(crate) fn rank_titles(
    titles: &[&str],
    query: &str,
    counts: impl Fn(usize) -> bool,
) -> Vec<(usize, Vec<u32>)> {
    rank_titles_and(titles, query, Vec::new(), counts)
}

/// Like [`rank_titles`], with the matches `others` (unique indices) after those of the titles
/// and before the typo-tolerant ones. They count too.
fn rank_titles_and(
    titles: &[&str],
    query: &str,
    others: Vec<(usize, Vec<u32>)>,
    counts: impl Fn(usize) -> bool,
) -> Vec<(usize, Vec<u32>)> {
    let patterns = Pattern::parse_query(query);
    let mut found = match_titles(titles, patterns.iter().cloned());
    add_new(&mut found, others);
    if found.iter().filter(|(i, _)| counts(*i)).count() < MIN_EXACT_MATCHES {
        add_new(&mut found, match_titles(titles, typo_tolerant(patterns)));
    }
    found
}

/// `patterns` with one typo per four characters, so short queries stay exact.
fn typo_tolerant(patterns: Vec<Pattern>) -> impl Iterator<Item = Pattern> {
    patterns.into_iter().map(|pattern| {
        let typos = u16::try_from(pattern.needle.chars().count() / 4).unwrap_or(u16::MAX);
        pattern.max_typos(Some(typos))
    })
}

/// Adds the matches of `more` (unique indices from one matcher pass) whose items are not
/// already in `found`, after them.
fn add_new(found: &mut Vec<(usize, Vec<u32>)>, more: Vec<(usize, Vec<u32>)>) {
    if more.is_empty() {
        return;
    }
    if found.is_empty() {
        *found = more;
        return;
    }
    if found.len() <= 8 {
        let existing: Vec<usize> = found.iter().map(|(i, _)| *i).collect();
        found.extend(
            more.into_iter()
                .filter(|(index, _)| !existing.contains(index)),
        );
        return;
    }
    let seen: std::collections::HashSet<usize> = found.iter().map(|(i, _)| *i).collect();
    found.extend(more.into_iter().filter(|(index, _)| !seen.contains(index)));
}

/// Items that match `query`, best first, for the search of a settings window: `(index,
/// matched character indices of the title)`. `texts[i]` has the other texts of item `i`,
/// the most important first. First the items that have each word of the query in the
/// title; then in the title or the first text; then in the title or the first two texts;
/// and so on. In these steps a word must be there as it is (`'word`): a long text has the
/// letters of most short words in their order. Then the items whose title matches as
/// [`filter_titles`] matches it (fuzzy: the letters of each word in their order), after the
/// exact matches, because such a match is often noise ("Light scheme" for "theme").
/// Typo-tolerant title matches come only when nothing matches otherwise
/// ([`crate::Config::search_options`] tells why). `^` anchors on the start of the title, `$`
/// on the end of the last text of each step. A negated word (`!word`) only removes items:
/// it works only together with a positive word. Case never matters, also not for the score:
/// the query and the texts are matched in lower case, so "Scroll" finds what "scroll"
/// finds, and "link" ranks "Open Links" (a word start) above "Blinking". Equal matches keep
/// the order of `titles`; `matched` is empty when the title has none of the words; an empty
/// query gives every item in order. Only the first [`MAX_QUERY_CHARS`] characters of `query`
/// count.
pub(crate) fn rank_with_texts(
    titles: &[&str],
    texts: &[Vec<&str>],
    query: &str,
) -> Vec<(usize, Vec<u32>)> {
    // A long pasted text would make each key press slow.
    let query = query.trim();
    let query = match query.char_indices().nth(MAX_QUERY_CHARS) {
        Some((end, _)) => &query[..end],
        None => query,
    };
    let query = lower(query.trim());
    if query.is_empty() {
        return (0..titles.len()).map(|i| (i, Vec::new())).collect();
    }
    let patterns = Pattern::parse_query(&query);
    let words: Vec<Pattern> = patterns
        .iter()
        .map(|pattern| match pattern.config.matching {
            None => pattern.clone().matching(Some(Matching::Substring)),
            Some(_) => pattern.clone(),
        })
        .collect();
    let titles: Vec<String> = titles.iter().map(|title| lower(title)).collect();
    let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
    let mut found = Vec::new();
    let count = texts.iter().map(Vec::len).max().unwrap_or(0);
    for used in 0..=count {
        // The title comes first, so the indices of its characters stay the same.
        let haystacks: Vec<String> = titles
            .iter()
            .zip(texts)
            .map(|(title, texts)| {
                let parts: Vec<&str> = std::iter::once(*title)
                    .chain(texts.iter().take(used).copied())
                    .collect();
                lower(&parts.join("\n"))
            })
            .collect();
        let haystacks: Vec<&str> = haystacks.iter().map(String::as_str).collect();
        let matches = match_titles(&haystacks, words.iter().cloned())
            .into_iter()
            .map(|(index, mut matched)| {
                let title = titles.get(index).map_or(0, |t| t.chars().count());
                matched.retain(|&c| (c as usize) < title);
                (index, matched)
            })
            .collect();
        add_new(&mut found, matches);
    }
    add_new(&mut found, match_titles(&titles, patterns.iter().cloned()));
    if found.is_empty() {
        found = match_titles(&titles, typo_tolerant(patterns));
    }
    found
}

/// `text` in lower case, one character for each character, so that the indices of the
/// matched characters are those of `text`.
fn lower(text: &str) -> String {
    text.chars()
        .map(|c| c.to_lowercase().next().unwrap_or(c))
        .collect()
}

/// Indices of `titles` that match `query`, best first, by the palette's ranking; an empty
/// query gives every index in order. For lists that are not the palette, such as the
/// shortcut list.
pub fn filter_titles(titles: &[&str], query: &str) -> Vec<usize> {
    let query = query.trim();
    if query.is_empty() {
        return (0..titles.len()).collect();
    }
    rank_titles(titles, query, |_| true)
        .into_iter()
        .map(|(i, _)| i)
        .collect()
}

/// The palette category of an action, as its subtitle.
fn action_category(id: &str) -> &'static str {
    let name = id.split(':').next().unwrap_or(id);
    match name {
        "split"
        | "close_pane"
        | "close_pane_now"
        | "focus_pane"
        | "focus_next_pane"
        | "focus_previous_pane"
        | "focus_last_pane"
        | "first_agent"
        | "next_agent"
        | "previous_agent"
        | "resize_pane"
        | "equalize_panes"
        | "toggle_zoom"
        | "zoom_pane_group"
        | "pin_pane" => "Pane",
        "new_tab" | "new_tab_at_start" | "close_tab" | "next_tab" | "previous_tab"
        | "select_tab" | "move_tab" => "Tab",
        "new_window" | "close_window" | "undo_close" | "toggle_fullscreen" => "Window",
        "increase_font_size" | "decrease_font_size" | "reset_font_size" | "toggle_timestamps" => {
            "View"
        }
        "copy" | "copy_last_command" | "paste" | "paste_selection" | "paste_escaped"
        | "insert_path" | "select_all" | "select_last_output" | "copy_mode" | "open_link" => "Edit",
        "find" | "find_next" | "find_previous" | "find_globally" => "Find",
        "open_config" | "reload_config" | "preferences" | "import_settings" => "Configuration",
        "broadcast_toggle"
        | "broadcast_window"
        | "broadcast_tab"
        | "broadcast_other_tabs"
        | "broadcast_pinned"
        | "broadcast_pane"
        | "broadcast_all"
        | "broadcast_source"
        | "broadcast_off" => "Input",
        "command_palette" | "show_shortcuts" | "show_shortcuts_overlay" | "show_activity" => "View",
        "quit" | "quit_and_end_programs" | "relaunch_to_update" => "Application",
        _ => "Terminal",
    }
}

/// The character index of byte offset `byte` in `text`, if it starts a character.
fn char_index(text: &str, byte: u32) -> Option<u32> {
    let byte_usize = usize::try_from(byte).ok()?;
    if byte_usize >= text.len() {
        return None;
    }
    if text.is_ascii() {
        return Some(byte);
    }
    if !text.is_char_boundary(byte_usize) {
        return None;
    }
    u32::try_from(text[..byte_usize].chars().count()).ok()
}

/// The panes of a split tab without its focused one, which gives the tab its title.
fn other_panes(tab: &TabSnapshot) -> impl Iterator<Item = PaneId> {
    tab.nodes.iter().filter_map(|node| match node.kind {
        LayoutNodeKind::Pane(pane) if pane != tab.focused => Some(pane),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::config::Config;

    #[test]
    fn filter_titles_ranks_like_the_palette() {
        let titles = ["Copy Last Output", "Copy", "Clear Scrollback"];
        let mut copy = filter_titles(&titles, "copy");
        copy.sort();
        assert_eq!(copy, vec![0, 1]);
        assert_eq!(filter_titles(&titles, "cs")[0], 2);
        assert_eq!(filter_titles(&titles, ""), vec![0, 1, 2]);
        assert!(filter_titles(&titles, "zzzzqqq").is_empty());
    }

    fn workspace(config: &str) -> Workspace {
        let mut config = Config::from_toml(config).unwrap();
        config.terminal.command = vec!["/bin/sh".into()];
        let (ws, _) = Workspace::new(config, Arc::new(|_| {}));
        ws
    }

    #[test]
    fn ranks_actions_profiles_and_schemes() {
        let ws = workspace("[profiles.work]\n");
        // No window: no actions or tabs, but profiles and schemes.
        let all = ws.palette_items("");
        assert!(all.iter().all(|i| i.enabled));
        assert!(all.iter().any(|i| i.id == "profile:work"));
        assert!(
            all.iter()
                .any(|i| i.id == "scheme:dracula" && i.kind == PaletteKind::ColorScheme)
        );
        assert!(all.iter().any(|i| i.subtitle.ends_with("(current)")));

        let found = ws.palette_items("draclua");
        assert_eq!(
            found.first().map(|i| i.id.as_str()),
            Some("scheme:dracula"),
            "typo tolerant"
        );
        let found = ws.palette_items("solar light");
        assert_eq!(found[0].id, "scheme:solarized-light");
        assert!(ws.palette_items("zzzzqqq").is_empty());
    }

    /// Two rows for each profile, the built-in one first. They do not hide the actions.
    #[cfg(unix)]
    #[test]
    fn opens_a_tab_or_a_window_with_each_profile() {
        let mut ws = workspace("default_profile = \"work\"\n[profiles.work]\n");
        let window = ws.open_window(None).unwrap();
        let rows: Vec<(String, String)> = ws
            .palette_items("")
            .into_iter()
            .filter(|i| i.kind == PaletteKind::Profile)
            .map(|i| (i.id, i.title))
            .collect();
        let row = |id: &str, title: &str| (id.to_owned(), title.to_owned());
        assert_eq!(
            rows,
            [
                row("profile:Default", "New Tab with Profile: Default"),
                row("profile-window:Default", "New Window with Profile: Default"),
                row("profile:work", "New Tab with Profile: work"),
                row("profile-window:work", "New Window with Profile: work"),
            ]
        );

        let first = |query: &str| ws.palette_items(query)[0].id.clone();
        assert_eq!(first("new tab"), "action:new_tab");
        assert_eq!(first("new window"), "action:new_window");
        assert_eq!(first("new tab with profile"), "profile:Default");
        assert_eq!(first("new window with profile"), "profile-window:Default");
        assert_eq!(first("work"), "profile:work");
        assert_eq!(first("window work"), "profile-window:work");

        assert!(ws.run_palette_item("profile:Default").unwrap());
        assert_eq!(ws.snapshot(window).unwrap().tabs.len(), 2);
        let pane = ws.focused_pane(window).unwrap();
        assert_eq!(ws.pane_profile(pane), Some("Default"));
        assert!(ws.run_palette_item("profile-window:work").unwrap());
        let windows = ws.windows();
        assert_eq!(windows.len(), 2);
        let pane = ws.focused_pane(windows[1]).unwrap();
        assert_eq!(ws.pane_profile(pane), Some("work"));
        assert!(matches!(
            ws.run_palette_item("profile-window:nope"),
            Err(PaletteError::Unknown(_))
        ));
    }

    /// An action with only a key sequence shows the sequence; with no prefix it shows none.
    #[cfg(unix)]
    #[test]
    fn an_action_with_only_a_key_sequence_shows_it() {
        let config = "[keybindings]\n\"prefix+b\" = \"send_prefix\"\n";
        let label = |config: &str| {
            let mut ws = workspace(config);
            ws.open_window(None).unwrap();
            let items = ws.palette_items("send prefix key");
            items[0].shortcut_label.clone()
        };
        let off = format!("[keys]\nprefix = \"\"\n{config}");
        assert_eq!(label(&off), None, "the prefix is off");
        let with_prefix = format!("[keys]\nprefix = \"ctrl+b\"\n{config}");
        let expected = match crate::action::Platform::current() {
            crate::action::Platform::MacOs => "\u{2303}B, B",
            _ => "Ctrl+B, B",
        };
        assert_eq!(label(&with_prefix).as_deref(), Some(expected));
    }

    #[cfg(unix)]
    #[test]
    fn lists_and_runs_actions_and_tabs() {
        let mut ws = workspace("");
        let window = ws.open_window(None).unwrap();
        let items = ws.palette_items("split right");
        let split = &items[0];
        assert_eq!(split.id, "action:split:right");
        assert_eq!(split.kind, PaletteKind::Action);
        assert!(split.shortcut_label.is_some());
        let title: Vec<char> = split.title.chars().collect();
        assert!(!split.matched.is_empty());
        assert!(split.matched.iter().all(|&i| (i as usize) < title.len()));
        assert_eq!(title[split.matched[0] as usize].to_ascii_lowercase(), 's');

        assert!(ws.run_palette_item("action:new_tab").unwrap());
        let tabs: Vec<PaletteItem> = ws
            .palette_items("")
            .into_iter()
            .filter(|i| i.kind == PaletteKind::Tab)
            .collect();
        assert_eq!(tabs.len(), 2);
        assert!(ws.run_palette_item(&tabs[0].id).unwrap());
        assert_eq!(ws.snapshot(window).unwrap().active_tab, 0);
        assert!(matches!(
            ws.run_palette_item("nonsense"),
            Err(PaletteError::Unknown(_))
        ));
        assert!(matches!(
            ws.run_palette_item("profile:nope"),
            Err(PaletteError::Unknown(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn finds_each_pane_of_a_split_tab() {
        let mut ws = workspace("");
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        assert!(
            ws.perform(Action::Split(crate::Direction::Right), first)
                .unwrap()
        );
        let second = ws.focused_pane(window).unwrap();
        let tab = ws.snapshot(window).unwrap().tabs[0].id;
        let rows = |ws: &Workspace| -> Vec<String> {
            let items = ws.palette_items("").into_iter();
            items
                .filter(|i| i.kind == PaletteKind::Tab)
                .map(|i| i.id)
                .collect()
        };
        let row = |pane: PaneId| format!("pane:{}", pane.get());
        assert_eq!(rows(&ws), [format!("tab:{}", tab.get()), row(first)]);
        assert!(ws.run_palette_item(&row(first)).unwrap());
        assert_eq!(ws.focused_pane(window), Some(first));
        assert_eq!(rows(&ws), [format!("tab:{}", tab.get()), row(second)]);
        // The panes of a tab with a name have it too, and the program title after it.
        ws.set_tab_title(tab, Some("Zebra".into()));
        let title = ws.pane_tab_title(second).unwrap();
        assert!(title.starts_with("Zebra"), "{title}");
    }

    #[cfg(unix)]
    #[test]
    fn finds_tabs_by_machine_space_and_directory() {
        let mut ws = workspace("");
        ws.set_shows_spaces(true);
        let window = ws.open_window(None).unwrap();
        let space = ws.spaces(window).unwrap().spaces[0].id;
        assert!(ws.rename_space(space, Some("Billing Zebra".into())));
        let tab = |ws: &Workspace| ws.spaces(window).unwrap().spaces[0].tabs[0].clone();
        let id = format!("tab:{}", tab(&ws).id.get());
        let machine = ws.machine_name(None);
        for query in ["zebra", "ZEBRA bill", &machine, &format!("{machine} zebra")] {
            let found = ws.palette_items(query);
            assert!(found.iter().any(|i| i.id == id), "{query}: {found:?}");
        }
        // The only match: no typo-tolerant noise above it.
        assert_eq!(ws.palette_items("billing zebra")[0].id, id);
        assert!(!ws.palette_items("zebra horse").iter().any(|i| i.id == id));
        assert!(!ws.palette_items("!zebra").iter().any(|i| i.id == id));
    }

    #[test]
    fn matches_of_the_place_come_after_those_of_the_title() {
        let row = |id: &str, title: &str| PaletteItem {
            id: id.into(),
            title: title.into(),
            subtitle: String::new(),
            shortcut_label: None,
            kind: PaletteKind::Tab,
            matched: Vec::new(),
            enabled: true,
        };
        let items = vec![
            row("tab:1", "zsh"),
            row("tab:2", "pytty"),
            row("tab:3", "vim"),
        ];
        let places = [
            ("tab:1", "main\npytty\n/home/me/dev/pytty"),
            ("tab:2", "x\nweb\n/tmp"),
        ];
        let places = places
            .map(|(id, place)| (id.to_owned(), place.to_owned()))
            .into();
        let ids = |query: &str| -> Vec<String> {
            let found = filter_items(items.clone(), query, &places);
            found.into_iter().map(|i| i.id).collect()
        };
        assert_eq!(ids("pytty"), ["tab:2", "tab:1"]);
        assert_eq!(ids("zsh main"), ["tab:1"], "one word in each");
        assert_eq!(ids("dev/pytty"), ["tab:1"]);
        assert_eq!(ids(""), ["tab:1", "tab:2", "tab:3"]);
    }

    #[test]
    fn highlights_non_ascii_titles() {
        let haystacks = ["Größe x"];
        let mut matcher = Matcher::new("ße", &MatchConfig::default());
        let found = matcher.match_list_indices(&haystacks);
        let mut chars: Vec<u32> = found[0]
            .indices
            .iter()
            .filter_map(|&b| char_index(haystacks[0], b))
            .collect();
        chars.sort_unstable();
        assert_eq!(chars, [3, 4]);
    }

    /// Typo matches are added in linear time: 100 000 file names (an Insert Path folder)
    /// with fewer than `MIN_EXACT_MATCHES` exact matches took minutes when each typo match
    /// searched the list linearly (`O(n^2)`).
    #[test]
    fn many_typo_matches_rank_quickly() {
        let mut names: Vec<String> = (0..100_000).map(|i| format!("IMG_{i:06}.jpg")).collect();
        // One exact match keeps `found` non-empty while still triggering the typo fallback,
        // exercising deduplication in `add_new`.
        names[0] = "imgx_exact.jpg".into();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let start = std::time::Instant::now();
        let found = rank_titles(&names, "imgx", |_| true);
        let took = start.elapsed();
        assert!(found.len() > 1000, "{}", found.len());
        assert_eq!(found[0].0, 0);
        assert!(took < std::time::Duration::from_secs(5), "{took:?}");
    }

    #[cfg(unix)]
    #[test]
    fn exact_matches_come_without_typo_noise() {
        let mut ws = workspace("");
        ws.open_window(None).unwrap();
        let split = ws.palette_items("split");
        let titles: Vec<&str> = split.iter().map(|i| i.title.as_str()).collect();
        assert!(split.len() >= 3, "{titles:?}");
        for noise in ["Focus Pane Left", "PyTTY Light", "Catppuccin Latte"] {
            assert!(!titles.contains(&noise), "{noise} in {titles:?}");
        }
        // The splits rank first; looser subsequence matches may follow.
        assert!(
            split[..4]
                .iter()
                .all(|i| i.id.starts_with("action:split:") && i.subtitle == "Pane"),
            "{titles:?}"
        );
        assert!(
            split.iter().all(|i| !i.subtitle.contains(':')),
            "no raw ids"
        );

        let tab = ws.palette_items("tab");
        let new_tab = tab.iter().find(|i| i.id == "action:new_tab").unwrap();
        assert_eq!(new_tab.matched, [4, 5, 6], "bolds \"Tab\" in \"New Tab\"");
        for query in [
            "split", "tab", "new", "sol", "drac", "zoom", "copy", "N T", "fnd",
        ] {
            for item in ws.palette_items(query) {
                // The name of the machine and the directory can match too: a tab that they
                // find has nothing to bold.
                assert!(
                    item.kind == PaletteKind::Tab || !item.matched.is_empty(),
                    "{query}: {} has nothing to bold",
                    item.title
                );
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn finds_pane_resizing_with_resize() {
        let mut ws = workspace("");
        ws.open_window(None).unwrap();
        // Resizing needs a split: without one, the actions are disabled and come last.
        assert!(ws.run_palette_item("action:split:right").unwrap());
        let found = ws.palette_items("resize");
        let ids: Vec<&str> = found.iter().map(|i| i.id.as_str()).collect();
        for dir in ["left", "right", "up", "down"] {
            let id = format!("action:resize_pane:{dir}");
            assert!(ids[..4].contains(&id.as_str()), "{ids:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn finds_the_font_size_actions_by_their_old_words_and_by_text() {
        let mut ws = workspace("");
        ws.open_window(None).unwrap();
        let first = |query: &str| ws.palette_items(query)[0].id.clone();
        assert_eq!(first("bigger"), "action:increase_font_size");
        assert_eq!(first("smaller"), "action:decrease_font_size");
        assert_eq!(first("normal size"), "action:reset_font_size");
        let found = ws.palette_items("make text");
        let ids: Vec<&str> = found.iter().take(3).map(|i| i.id.as_str()).collect();
        for id in [
            "action:increase_font_size",
            "action:decrease_font_size",
            "action:reset_font_size",
        ] {
            assert!(ids.contains(&id), "{id} in {ids:?}");
        }
    }

    /// Every enabled item comes before every disabled one.
    #[cfg(unix)]
    fn assert_disabled_last(items: &[PaletteItem]) {
        let titles: Vec<(&str, bool)> = items
            .iter()
            .map(|i| (i.title.as_str(), i.enabled))
            .collect();
        let first_disabled = items.iter().position(|i| !i.enabled).unwrap_or(items.len());
        assert!(
            items[first_disabled..].iter().all(|i| !i.enabled),
            "{titles:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn lists_disabled_actions_last_with_the_reason() {
        let mut ws = workspace("[profiles.work]\n");
        ws.open_window(None).unwrap();
        let all = ws.palette_items("");
        assert_disabled_last(&all);
        let first_disabled = all.iter().position(|i| !i.enabled).expect("disabled");
        for kind in [
            PaletteKind::Action,
            PaletteKind::Tab,
            PaletteKind::Profile,
            PaletteKind::ColorScheme,
        ] {
            assert!(
                all[..first_disabled].iter().any(|i| i.kind == kind),
                "{kind}"
            );
        }
        assert!(
            all.iter()
                .filter(|i| i.kind != PaletteKind::Action)
                .all(|i| i.enabled),
            "tabs, profiles and schemes are enabled"
        );
        let subtitle = |id: &str| {
            let item = all.iter().find(|i| i.id == id).unwrap();
            assert!(!item.enabled, "{id}");
            item.subtitle.clone()
        };
        assert_eq!(
            subtitle("action:toggle_zoom"),
            "Pane \u{b7} Needs two or more panes"
        );
        assert_eq!(
            subtitle("action:next_tab"),
            "Tab \u{b7} Needs two or more tabs"
        );
        assert_eq!(
            subtitle("action:select_tab:3"),
            "Tab \u{b7} Needs 3 or more tabs"
        );
        assert_eq!(subtitle("action:copy"), "Edit \u{b7} Needs a selection");
        assert_eq!(
            subtitle("action:find_next"),
            "Find \u{b7} Needs an active search"
        );
        assert_eq!(
            subtitle("action:open_link"),
            "Edit \u{b7} Needs a hovered or selected link"
        );
        assert_eq!(
            subtitle("action:broadcast_off"),
            "Input \u{b7} Needs an active broadcast"
        );
        assert_eq!(
            subtitle("action:reload_config"),
            "Configuration \u{b7} Needs a configuration file"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_search_puts_disabled_matches_after_enabled_ones() {
        let mut ws = workspace("");
        ws.open_window(None).unwrap();
        // Split and Close Pane are enabled, Zoom Pane and Next Pane are not.
        let pane = ws.palette_items("pane");
        assert!(pane.iter().any(|i| i.enabled) && pane.iter().any(|i| !i.enabled));
        assert_disabled_last(&pane);

        // One pane: Zoom Pane is there, disabled, with the reason.
        let zoom = ws.palette_items("zoom");
        assert_disabled_last(&zoom);
        let item = zoom.iter().find(|i| i.id == "action:toggle_zoom").unwrap();
        assert!(!item.enabled);
        assert_eq!(item.subtitle, "Pane \u{b7} Needs two or more panes");

        assert!(ws.run_palette_item("action:split:right").unwrap());
        let zoom = ws.palette_items("zoom");
        assert_eq!(zoom[0].id, "action:toggle_zoom");
        assert!(zoom[0].enabled);
        assert_eq!(zoom[0].subtitle, "Pane");
        // Side by side: no pane above.
        let up = ws.palette_items("focus pane up");
        let up = up.iter().find(|i| i.id == "action:focus_pane:up").unwrap();
        assert!(!up.enabled);
        assert_eq!(up.subtitle, "Pane \u{b7} Needs a pane above");
    }

    #[cfg(unix)]
    #[test]
    fn does_not_run_a_disabled_action() {
        let mut ws = workspace("");
        let window = ws.open_window(None).unwrap();
        for id in ["action:toggle_zoom", "action:next_tab", "action:copy"] {
            assert!(!ws.run_palette_item(id).unwrap(), "{id}");
        }
        let snapshot = ws.snapshot(window).unwrap();
        assert_eq!(snapshot.tabs.len(), 1);
        assert!(!snapshot.tabs[0].zoomed);
    }

    #[test]
    fn maps_byte_offsets_to_characters() {
        assert_eq!(char_index("Größe x", 4), Some(3));
        assert_eq!(char_index("Größe x", 3), None, "inside ö");
    }

    /// "İ" is two characters in lower case ("i̇"); the matched indices are those of the title.
    #[test]
    fn a_settings_search_bolds_the_characters_of_a_non_ascii_title() {
        let found = rank_with_texts(&["İnce Ayar"], &[vec![]], "ayar");
        assert_eq!(found, [(0, vec![5, 6, 7, 8])]);
        let found = rank_with_texts(&["İnce Ayar"], &[vec![]], "İNCE");
        assert_eq!(found, [(0, vec![0, 1, 2, 3])]);
    }

    #[test]
    fn show_shortcuts_is_in_view_category() {
        assert_eq!(action_category("show_shortcuts"), "View");
    }
}
