//! The search of a settings window: the options that match a query, ranked with the
//! matcher of the command palette. The settings windows of all platforms must call
//! [`Config::search_options`], so that they show the same options in the same order.

use super::Config;
use super::entries::EntryKind;
use super::schema::{ConfigOption, OptionKind, is_color_override_section};
use crate::palette;

/// An option that a settings search found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OptionMatch {
    /// The dotted key of the option, as [`ConfigOption::key`]: the row to show.
    pub key: String,
    pub section: &'static str,
    pub section_title: &'static str,
    pub title: &'static str,
    /// Character indices of `title` that matched the query, ascending (to embolden). Empty
    /// when the words are only in the section title, the key, a keyword or the help text.
    pub matched: Vec<u32>,
}

impl Config {
    /// The options that the search of a settings window finds for `query`, best first:
    ///
    /// 1. The options that have each word of the query in the title (space-separated words
    ///    must all match; `'exact`, `^prefix`, `suffix$`, `!not`).
    /// 2. The options that have each word in the title, the section title, the key or a
    ///    search keyword ([`KEYWORDS`]: "transparency" for Opacity).
    /// 3. The options that have each word in one of these or in the help text.
    /// 4. The options whose title matches as in the command palette (fuzzy: the letters of
    ///    each word in their order). They come after the others, because such a match is
    ///    often noise ("Light scheme" for "theme").
    /// 5. Typo-tolerant title matches, only when no option matches otherwise. The palette
    ///    adds them below three matches, but here that adds noise to a short list of good
    ///    results ("Skip foreground programs" for "font size").
    ///
    /// In 1 to 3 a word must be in the text as it is: a long help text has the letters of
    /// most short words in their order. `^` anchors on the start of the title; `$` on the
    /// end of the title, the key or the help text (the last text of the step). `!not` only
    /// removes options: it works only together with a positive word. Case never matters
    /// (the palette uses smart case). Equal matches keep the schema order. An empty query
    /// gives every option that the search can find, in schema order.
    ///
    /// The search leaves out the options that no settings window has a row for: the colour
    /// overrides ([`is_color_override_section`]) and the tables that only the file edits,
    /// such as `links.handlers`. It finds `links.rules` and `links.open`, which have a page
    /// of their own ([`EntryKind`]).
    pub fn search_options(&self, query: &str) -> Vec<OptionMatch> {
        let options: Vec<ConfigOption> = self.options().into_iter().filter(is_searched).collect();
        let titles: Vec<&str> = options.iter().map(|o| o.title).collect();
        // The key comes last, so that `$` anchors on its end.
        let names: Vec<String> = options
            .iter()
            .map(|o| {
                let mut names = vec![o.section_title];
                names.extend(
                    KEYWORDS
                        .iter()
                        .filter(|(name, _)| *name == o.key || *name == o.section)
                        .map(|(_, words)| *words),
                );
                names.push(&o.key);
                names.join("\n")
            })
            .collect();
        let texts: Vec<Vec<&str>> = options
            .iter()
            .zip(&names)
            .map(|(option, names)| vec![names.as_str(), option.help.as_str()])
            .collect();
        palette::rank_with_texts(&titles, &texts, query)
            .into_iter()
            .filter_map(|(index, matched)| {
                let option = options.get(index)?;
                Some(OptionMatch {
                    key: option.key.clone(),
                    section: option.section,
                    section_title: option.section_title,
                    title: option.title,
                    matched,
                })
            })
            .collect()
    }
}

/// Search keywords: words that users type for an option, or for each option of a section,
/// that its title, section title, key and help text do not have. The first field is the
/// key or the section. They rank as the key. A word of a query finds a keyword that
/// contains it: "color" finds "colors".
const KEYWORDS: &[(&str, &str)] = &[
    ("window.opacity", "transparency transparent"),
    ("window.padding", "margins"),
    ("font.line_height", "spacing"),
    ("visor", "quake visor dropdown section"),
    ("hotkey", "quake dropdown"),
    // Appearance and the colour schemes: the colours of the terminal. The colour overrides
    // have no row (`is_searched`).
    ("theme", "colors colours"),
    // The sidebar holds both the spaces list and the agents list.
    ("sidebar", "spaces agents"),
    ("cluster", "sync tailscale computers phone members"),
    ("web", "browser phone iphone remote server"),
    ("agent_commands", "slash quick buttons menu conversation"),
];

/// Whether a settings window has a row or a page for `option`.
fn is_searched(option: &ConfigOption) -> bool {
    if is_color_override_section(option.section) {
        return false;
    }
    option.kind != OptionKind::Table || EntryKind::ALL.iter().any(|kind| kind.key() == option.key)
}

#[cfg(test)]
mod tests {
    use crate::config::Config;

    fn keys(config: &Config, query: &str) -> Vec<String> {
        config
            .search_options(query)
            .into_iter()
            .map(|found| found.key)
            .collect()
    }

    /// The settings windows of macOS, Windows and Linux show these results in this order: they
    /// call `search_options`, which has no input of the platform. The values of the config do
    /// not change the order either.
    #[test]
    fn a_query_gives_the_same_options_in_the_same_order() {
        let default = Config::default();
        let changed = Config::from_toml(
            "[terminal]\nscrollback_mb = 512\n[font]\nsize = 18.0\n[restore]\ncontents = true\n",
        )
        .unwrap();
        let quake_and_dropdown: &[&str] = &[
            "visor.enabled",
            "visor.shortcut",
            "visor.show_ms",
            "visor.hide_ms",
            "hotkey.shortcut",
            "hotkey.position",
            "hotkey.screen",
            "hotkey.height",
            "hotkey.width",
            "hotkey.animation_ms",
            "hotkey.hide_on_focus_loss",
            "hotkey.all_workspaces",
            "hotkey.profile",
        ];
        let expected: [(&str, &[&str]); 14] = [
            (
                "scroll",
                &[
                    "terminal.scrollback_mb",
                    "restore.contents",
                    "restore.processes",
                    "restore.skip",
                ],
            ),
            // The titles, then the section and the keys, then the help texts.
            (
                "restore",
                &[
                    "restore.enabled",
                    "restore.window_frame",
                    "restore.contents",
                    "restore.commands",
                    "restore.skip_commands",
                    "restore.processes",
                    "restore.show_new_sessions",
                    "restore.skip",
                    "window.columns",
                    "window.rows",
                    "startup.run",
                ],
            ),
            // No typo-tolerant matches after the two good ones.
            ("font size", &["font.size", "font.bold_family"]),
            ("scrollback_mb", &["terminal.scrollback_mb"]),
            ("zzzzqqq", &[]),
            // A word in the section comes before a fuzzy title match ("Light scheme").
            ("theme", &["theme.appearance", "theme.dark", "theme.light"]),
            // A word start scores more than the middle of a word ("Blinking").
            (
                "link",
                &[
                    "links.open",
                    "web.link_ports",
                    "terminal.cursor_blink",
                    "links.editor",
                    "links.editor_in_terminal",
                    "links.rules",
                    "terminal.close_on_exit",
                ],
            ),
            // Search keywords rank as the key: before the help texts.
            ("transparency", &["window.opacity"]),
            ("transparent", &["window.opacity"]),
            ("line spacing", &["font.line_height"]),
            ("margin", &["window.padding"]),
            // No typo-tolerant match ("Bell requests attention" before the keyword).
            ("quake", quake_and_dropdown),
            ("dropdown", quake_and_dropdown),
            (
                "color",
                &[
                    "theme.appearance",
                    "theme.dark",
                    "theme.light",
                    "terminal.cursor_guide",
                    "badge.opacity",
                ],
            ),
        ];
        for (query, order) in expected {
            assert_eq!(keys(&default, query), order, "{query}");
            assert_eq!(keys(&changed, query), order, "{query} with values");
        }
    }

    #[test]
    fn scroll_finds_the_scrollback_options() {
        let found = Config::default().search_options("scroll");
        let first = &found[0];
        assert_eq!(first.key, "terminal.scrollback_mb");
        assert_eq!(first.title, "Scrollback (MiB)");
        assert_eq!(first.section, "terminal");
        assert_eq!(first.section_title, "Terminal");
        assert_eq!(first.matched, [0, 1, 2, 3, 4, 5], "bolds \"Scroll\"");
        // Its help text tells that it restores the scrollback.
        let contents = found.iter().find(|o| o.key == "restore.contents").unwrap();
        assert!(contents.matched.is_empty(), "the title has no \"scroll\"");
        // A capital letter does not make the search case-sensitive.
        assert_eq!(Config::default().search_options("Scroll"), found);
    }

    #[test]
    fn title_matches_come_before_section_matches() {
        let config = Config::default();
        let found = keys(&config, "font");
        // Equal scores keep the schema order: a change of the tie rule fails here.
        assert_eq!(
            found[..3],
            ["font.features", "font.files", "font.variations"],
            "{found:?}"
        );
        let font = config
            .options()
            .iter()
            .filter(|o| o.section == "font")
            .count();
        assert!(found[..font].iter().all(|k| k.starts_with("font.")));

        // Words of a query can be in different texts: the section title and the title.
        assert_eq!(keys(&config, "hotkey window height")[0], "hotkey.height");
        let found = config.search_options("font size");
        assert_eq!(found[0].matched, [0, 1, 2, 3], "bolds \"Size\"");
    }

    #[test]
    fn sidebar_keywords_find_sidebar_options() {
        let config = Config::default();
        let sidebar = [
            "sidebar.show",
            "sidebar.width",
            "sidebar.agents_scope",
            "sidebar.agents_sort",
            "sidebar.agent_programs",
            "sidebar.navigation_follows",
        ];
        assert_eq!(keys(&config, "sidebar"), sidebar);
        // "On all workspaces" matches "spaces" in its title first; then the sidebar keywords.
        let spaces = keys(&config, "spaces");
        assert_eq!(spaces[0], "hotkey.all_workspaces");
        assert_eq!(&spaces[1..1 + sidebar.len()], sidebar);
        let agents = keys(&config, "agents");
        assert_eq!(
            &agents[..sidebar.len()],
            [
                "sidebar.agents_scope",
                "sidebar.agents_sort",
                "sidebar.show",
                "sidebar.width",
                "sidebar.agent_programs",
                "sidebar.navigation_follows",
            ]
        );
    }

    #[test]
    fn each_keyword_is_for_an_option_that_the_search_finds() {
        let all = Config::default().search_options("");
        for (name, _) in super::KEYWORDS {
            let found = all.iter().any(|o| o.key == *name || o.section == *name);
            assert!(found, "{name} is no searched option or section");
        }
    }

    #[test]
    fn leaves_out_the_options_that_have_no_row() {
        let config = Config::default();
        // The colour overrides: a settings window has no page of them.
        let cursor = keys(&config, "cursor");
        assert!(cursor.contains(&"terminal.cursor_style".to_owned()));
        assert!(cursor.iter().all(|k| !k.contains("colors.")), "{cursor:?}");
        // A table that only the file edits.
        assert!(keys(&config, "hyperlink handlers").is_empty());
        // The lists with a page of their own.
        assert_eq!(keys(&config, "rules")[0], "links.rules");
        assert_eq!(keys(&config, "open links")[0], "links.open");
    }

    #[test]
    fn an_empty_query_lists_every_option_in_schema_order() {
        let config = Config::default();
        let all = keys(&config, "  ");
        assert_eq!(all.first().map(String::as_str), Some("default_profile"));
        assert!(all.contains(&"links.rules".to_owned()));
        assert!(!all.iter().any(|k| k.starts_with("colors.")));
        let schema: Vec<String> = config
            .options()
            .into_iter()
            .map(|o| o.key)
            .filter(|k| all.contains(k))
            .collect();
        assert_eq!(all, schema);
    }

    #[test]
    fn a_typo_finds_the_title_when_nothing_else_matches() {
        let config = Config::default();
        let found = keys(&config, "opacitty");
        assert!(found.contains(&"window.opacity".to_owned()), "{found:?}");
        // Exact matches: no typo-tolerant ones. The help text of the last one has the word.
        assert_eq!(
            keys(&config, "opacity"),
            [
                "window.opacity",
                "badge.opacity",
                "background.opacity",
                "window.dim_inactive_panes"
            ]
        );
    }

    #[test]
    fn a_long_query_counts_only_its_first_200_characters() {
        let config = Config::default();
        // "zzzz" is after character 200; the cut is in a "€" run, not at a byte offset.
        let long = format!("scroll  !{} zzzz", "€".repeat(500));
        assert_eq!(keys(&config, &long), keys(&config, "scroll"));
        // Leading spaces do not count: the cut must not leave an empty query.
        let spaces = format!("{}scroll", " ".repeat(300));
        assert_eq!(keys(&config, &spaces), keys(&config, "scroll"));
    }
}
