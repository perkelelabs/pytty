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
    /// (fzf syntax: `'exact`, `^prefix`, `suffix$`, `!not`). Titles and subtitles are
    /// searched; `matched` marks the title's characters.
    pub fn palette_items(&self, query: &str) -> Vec<PaletteItem> {
        let items = self.all_palette_items();
        let query = query.trim();
        if query.is_empty() {
            return items;
        }
        let haystacks: Vec<String> = items
            .iter()
            .map(|i| format!("{} {}", i.title, i.subtitle))
            .collect();
        let patterns: Vec<Pattern> = Pattern::parse_query(query)
            .into_iter()
            .map(|pattern| {
                // One typo per four characters, so short queries stay exact.
                let typos = u16::try_from(pattern.needle.chars().count() / 4).unwrap_or(u16::MAX);
                pattern.max_typos(Some(typos))
            })
            .collect();
        let mut matcher = Matcher::from_patterns(&patterns, &MatchConfig::default());
        let mut slots: Vec<Option<PaletteItem>> = items.into_iter().map(Some).collect();
        matcher
            .match_list_indices(&haystacks)
            .into_iter()
            .filter_map(|m| {
                let index = usize::try_from(m.index).ok()?;
                let mut item = slots.get_mut(index)?.take()?;
                let haystack = &haystacks[index];
                let title_chars = u32::try_from(item.title.chars().count()).unwrap_or(u32::MAX);
                let mut matched: Vec<u32> = m
                    .indices
                    .iter()
                    .filter_map(|&byte| char_index(haystack, byte))
                    .filter(|&c| c < title_chars)
                    .collect();
                matched.sort_unstable();
                matched.dedup();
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
                let mut row = item(
                    format!("action:{}", info.id),
                    info.title,
                    info.id,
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
                "New tab with this profile".into(),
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
            let mut subtitle = format!("Colour scheme for {mode} mode");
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

    #[test]
    fn maps_byte_offsets_to_characters() {
        assert_eq!(char_index("Größe x", 4), Some(3));
        assert_eq!(char_index("Größe x", 3), None, "inside ö");
    }
}
