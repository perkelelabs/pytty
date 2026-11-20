//! Command palette data: every action, open tab, profile and colour scheme as a flat list,
//! fuzzy-ranked (frizbee: Smith-Waterman with affine gaps, typo-tolerant for longer
//! queries) so frontends only draw a native list and run the chosen item.

use std::fmt;

use frizbee::{Config as MatchConfig, Matcher, Pattern};

use crate::action::Action;
use crate::config::{Appearance, ConfigError, color_schemes};
use crate::layout::{PaneId, TabId, WindowId};
use crate::workspace::{SpawnOptions, Workspace};

/// What a palette item is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PaletteKind {
    Action,
    /// Opens a new tab with the profile.
    Profile,
    /// Switches to an open tab.
    Tab,
    /// Makes it the scheme for its appearance (`theme.dark` or `theme.light`).
    ColorScheme,
}

/// One row of the palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteItem {
    /// Pass to [`Workspace::run_palette_item`]: `action:<id>`, `tab:<id>`,
    /// `profile:<name>` or `scheme:<name>`.
    pub id: String,
    pub title: String,
    pub subtitle: String,
    /// The action's shortcut as the platform writes it (`⇧⌘T`, `Ctrl+Shift+T`).
    pub shortcut_label: Option<String>,
    pub kind: PaletteKind,
    /// Character indices into `title` that matched the query, ascending (to embolden).
    pub matched: Vec<u32>,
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
        })
    }
}

impl Workspace {
    /// Palette rows for `query`, best match first; an empty query lists everything (actions,
    /// then tabs, profiles and colour schemes). Space-separated words must all match
    /// (fzf syntax: `'exact`, `^prefix`, `suffix$`, `!not`). Titles are searched; typo-tolerant
    /// matches are added below the others only when there are fewer than three. `matched`
    /// marks the title's characters (never empty for a non-empty query).
    pub fn palette_items(&self, query: &str) -> Vec<PaletteItem> {
        let items = self.all_palette_items();
        let query = query.trim();
        if query.is_empty() {
            return items;
        }
        let titles: Vec<&str> = items.iter().map(|i| i.title.as_str()).collect();
        let patterns = Pattern::parse_query(query);
        let mut found = match_titles(&titles, patterns.iter().cloned());
        // Typo-tolerant matches only when exact ones are scarce, and always below them.
        if found.len() < MIN_EXACT_MATCHES {
            let typo_tolerant = patterns.into_iter().map(|pattern| {
                // One typo per four characters, so short queries stay exact.
                let typos = u16::try_from(pattern.needle.chars().count() / 4).unwrap_or(u16::MAX);
                pattern.max_typos(Some(typos))
            });
            for (index, matched) in match_titles(&titles, typo_tolerant) {
                if !found.iter().any(|(i, _)| *i == index) {
                    found.push((index, matched));
                }
            }
        }
        let mut slots: Vec<Option<PaletteItem>> = items.into_iter().map(Some).collect();
        found
            .into_iter()
            .filter_map(|(index, matched)| {
                let mut item = slots.get_mut(index)?.take()?;
                item.matched = matched;
                Some(item)
            })
            .collect()
    }

    /// Run a palette item by its id. Returns whether it did anything.
    pub fn run_palette_item(&mut self, id: &str) -> Result<bool, PaletteError> {
        let unknown = || PaletteError::Unknown(id.to_owned());
        let (kind, rest) = id.split_once(':').ok_or_else(unknown)?;
        let target = self.palette_target();
        match kind {
            "action" => {
                let action: Action = rest.parse().map_err(|_| unknown())?;
                match target {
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
            "profile" => {
                if !self.config().profiles.contains_key(rest) {
                    return Err(unknown());
                }
                let spawn = SpawnOptions {
                    profile: Some(rest.to_owned()),
                    ..SpawnOptions::default()
                };
                match target {
                    Some(pane) => Ok(self.perform_with(Action::NewTab, pane, &spawn)?),
                    None => {
                        self.open_window_with(None, &spawn)?;
                        Ok(true)
                    }
                }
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

    fn palette_tab(&self, tab: TabId) -> Option<(WindowId, PaneId)> {
        self.windows().into_iter().find_map(|window| {
            let snapshot = self.snapshot(window)?;
            let found = snapshot.tabs.iter().find(|t| t.id == tab)?;
            Some((window, found.focused))
        })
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
        };
        if let Some(target) = self.palette_target() {
            let platform = self.platform();
            for info in self.actions(target).into_iter().filter(|a| a.enabled) {
                let category = action_category(&info.id).to_owned();
                let mut row = item(
                    format!("action:{}", info.id),
                    info.title,
                    category,
                    PaletteKind::Action,
                );
                row.shortcut_label = info.shortcuts.first().map(|c| c.label(platform));
                items.push(row);
            }
        }
        let windows = self.windows();
        let several = windows.len() > 1;
        for (w, window) in windows.into_iter().enumerate() {
            let Some(snapshot) = self.snapshot(window) else {
                continue;
            };
            for (t, tab) in snapshot.tabs.iter().enumerate() {
                let mut subtitle = format!("Tab {}", t + 1);
                if several {
                    subtitle.push_str(&format!(" in window {}", w + 1));
                }
                if let Some(cwd) = self.session(tab.focused).and_then(|s| s.cwd()) {
                    subtitle.push_str(&format!(" - {}", cwd.path.display()));
                }
                items.push(item(
                    format!("tab:{}", tab.id.get()),
                    tab.title.clone(),
                    subtitle,
                    PaletteKind::Tab,
                ));
            }
        }
        for name in self.config().profiles.keys() {
            items.push(item(
                format!("profile:{name}"),
                name.clone(),
                "Profile".into(),
                PaletteKind::Profile,
            ));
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
        items
    }
}

/// Below this many exact matches, typo-tolerant ones are added after them.
const MIN_EXACT_MATCHES: usize = 3;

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
            let mut matched: Vec<u32> = m
                .indices
                .iter()
                .filter_map(|&byte| char_index(title, byte))
                .collect();
            matched.sort_unstable();
            matched.dedup();
            (!matched.is_empty()).then_some((index, matched))
        })
        .collect()
}

/// The palette category of an action, as its subtitle.
fn action_category(id: &str) -> &'static str {
    let name = id.split(':').next().unwrap_or(id);
    match name {
        "split"
        | "close_pane"
        | "focus_pane"
        | "focus_next_pane"
        | "focus_previous_pane"
        | "resize_pane"
        | "equalize_panes"
        | "toggle_zoom" => "Pane",
        "new_tab" | "new_tab_at_start" | "close_tab" | "next_tab" | "previous_tab"
        | "select_tab" | "move_tab" => "Tab",
        "new_window" | "close_window" | "toggle_fullscreen" => "Window",
        "increase_font_size" | "decrease_font_size" | "reset_font_size" | "toggle_timestamps" => {
            "View"
        }
        "copy" | "paste" | "paste_selection" | "select_all" | "copy_mode" | "open_link" => "Edit",
        "find" | "find_next" | "find_previous" | "find_globally" => "Find",
        "open_config" | "reload_config" | "preferences" | "import_settings" => "Configuration",
        "broadcast_window" | "broadcast_tab" | "broadcast_pane" | "broadcast_all"
        | "broadcast_source" | "broadcast_off" => "Input",
        "command_palette" | "shortcuts" => "View",
        "quit" => "Application",
        _ => "Terminal",
    }
}

/// The character index of byte offset `byte` in `text`, if it starts a character.
fn char_index(text: &str, byte: u32) -> Option<u32> {
    let byte = usize::try_from(byte).ok()?;
    if !text.is_char_boundary(byte) || byte >= text.len() {
        return None;
    }
    u32::try_from(text[..byte].chars().count()).ok()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::config::Config;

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

    #[cfg(unix)]
    #[test]
    fn exact_matches_come_without_typo_noise() {
        let mut ws = workspace("");
        ws.open_window(None).unwrap();
        let split = ws.palette_items("split");
        let titles: Vec<&str> = split.iter().map(|i| i.title.as_str()).collect();
        assert!(split.len() >= 3, "{titles:?}");
        for noise in ["Focus Pane Left", "Kukka Light", "Catppuccin Latte"] {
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
                assert!(
                    !item.matched.is_empty(),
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
        // The palette lists enabled actions only, and resizing needs a split.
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

    #[test]
    fn maps_byte_offsets_to_characters() {
        assert_eq!(char_index("Größe x", 4), Some(3));
        assert_eq!(char_index("Größe x", 3), None, "inside ö");
    }
}
