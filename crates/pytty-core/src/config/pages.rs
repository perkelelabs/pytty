//! The pages of a settings window, in the order every platform shows them.
//!
//! All three frontends (Linux, macOS and Windows) build their sidebar from [`SETTINGS_PAGES`],
//! so the grouping and order of pages is identical everywhere and decoupled from the schema
//! order of [`super::Config::options`]. Reordering or regrouping pages happens here in one
//! place.

use super::entries::EntryKind;
use super::profiles::split_profile_key;

/// The option key of the prefix key, which lives on the Keyboard Shortcuts page on every
/// platform instead of a standalone Keys page.
pub const PREFIX_OPTION_KEY: &str = "keys.prefix";

/// What kind of content a settings page shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsPageKind {
    /// One or more config sections (and optionally inline entry lists, such as Links).
    Sections,
    /// The Profiles editor page.
    Profiles,
    /// The Keyboard Shortcuts page (also hosts [`PREFIX_OPTION_KEY`]).
    Shortcuts,
    /// A standalone entry list editor (Triggers).
    Entries(EntryKind),
}

/// One page in the settings sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingsPageDef {
    /// Stable page identifier (stack name / deep-link target), e.g. `"appearance"`.
    pub id: &'static str,
    /// Title shown in the sidebar and page header.
    pub title: &'static str,
    pub kind: SettingsPageKind,
    /// Config sections (`ConfigOption::section`) shown on this page, in order.
    pub sections: &'static [&'static str],
    /// Entry lists (`EntryKind`) shown on this page, in order.
    pub entries: &'static [EntryKind],
}

/// The canonical grouping and order of settings pages across Linux, macOS and Windows.
pub const SETTINGS_PAGES: &[SettingsPageDef] = &[
    SettingsPageDef {
        id: "general",
        title: "General",
        kind: SettingsPageKind::Sections,
        sections: &["", "startup", "restore"],
        entries: &[],
    },
    SettingsPageDef {
        id: "appearance",
        title: "Appearance",
        kind: SettingsPageKind::Sections,
        sections: &["theme", "font", "background"],
        entries: &[],
    },
    SettingsPageDef {
        id: "window",
        title: "Window",
        kind: SettingsPageKind::Sections,
        sections: &["window"],
        entries: &[],
    },
    SettingsPageDef {
        id: "sidebar",
        title: "Sidebar",
        kind: SettingsPageKind::Sections,
        sections: &["sidebar"],
        entries: &[],
    },
    SettingsPageDef {
        id: "terminal",
        title: "Terminal",
        kind: SettingsPageKind::Sections,
        sections: &["terminal", "clipboard", "shell_integration", "images"],
        entries: &[],
    },
    SettingsPageDef {
        id: "profiles",
        title: "Profiles",
        kind: SettingsPageKind::Profiles,
        sections: &[],
        entries: &[],
    },
    SettingsPageDef {
        id: "shortcuts",
        title: "Keyboard Shortcuts",
        kind: SettingsPageKind::Shortcuts,
        sections: &[],
        entries: &[],
    },
    SettingsPageDef {
        id: "hotkey",
        title: "Hotkey Window",
        kind: SettingsPageKind::Sections,
        sections: &["visor", "hotkey"],
        entries: &[],
    },
    SettingsPageDef {
        id: "notifications",
        title: "Notifications",
        kind: SettingsPageKind::Sections,
        sections: &["notifications", "badge"],
        entries: &[],
    },
    SettingsPageDef {
        id: "links",
        title: "Links",
        kind: SettingsPageKind::Sections,
        sections: &["links"],
        entries: &[EntryKind::LinkOpen, EntryKind::LinkRule],
    },
    SettingsPageDef {
        id: "triggers",
        title: "Triggers",
        kind: SettingsPageKind::Entries(EntryKind::Trigger),
        sections: &[],
        entries: &[EntryKind::Trigger],
    },
    SettingsPageDef {
        id: "cluster",
        title: "Shared Tabs",
        kind: SettingsPageKind::Sections,
        sections: &["cluster"],
        entries: &[],
    },
    SettingsPageDef {
        id: "web",
        title: "Web Page",
        kind: SettingsPageKind::Sections,
        sections: &["web", "agent_commands"],
        entries: &[],
    },
];

/// The page of the machines. Only a frontend that shows them
/// ([`crate::Workspace::set_shows_machines`]) has it, after [`SETTINGS_PAGES`].
pub const MACHINES_PAGE: SettingsPageDef = SettingsPageDef {
    id: "machines",
    title: "Machines",
    kind: SettingsPageKind::Entries(EntryKind::Machine),
    sections: &[],
    entries: &[EntryKind::Machine],
};

/// The page definition with identifier `id`.
pub fn settings_page(id: &str) -> Option<&'static SettingsPageDef> {
    SETTINGS_PAGES.iter().find(|page| page.id == id)
}

/// The page that edits `kind` (`links` for Open Links and Link Rules, `triggers` for Triggers).
pub fn settings_page_for_entry(kind: EntryKind) -> &'static SettingsPageDef {
    SETTINGS_PAGES
        .iter()
        .chain([&MACHINES_PAGE])
        .find(|page| page.entries.contains(&kind))
        .expect("every EntryKind belongs to a page in SETTINGS_PAGES")
}

/// The page that shows the option at dotted `key` (and schema `section`).
pub fn settings_page_for_option(key: &str, section: &str) -> Option<&'static SettingsPageDef> {
    if key == PREFIX_OPTION_KEY {
        return settings_page("shortcuts");
    }
    if split_profile_key(key).is_some() {
        return settings_page("profiles");
    }
    if let Some(kind) = EntryKind::ALL
        .into_iter()
        .find(|kind| key == kind.key() || key.starts_with(&format!("{}.", kind.key())))
    {
        return Some(settings_page_for_entry(kind));
    }
    SETTINGS_PAGES
        .iter()
        .find(|page| page.sections.contains(&section))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::config::{Config, is_color_override_section};

    #[test]
    fn page_ids_are_unique() {
        let mut seen = BTreeSet::new();
        for page in SETTINGS_PAGES {
            assert!(seen.insert(page.id), "duplicate page id {}", page.id);
        }
    }

    #[test]
    fn every_schema_section_has_exactly_one_page() {
        let schema = Config::schema();
        let schema_sections: BTreeSet<&str> = schema
            .iter()
            .filter(|o| !is_color_override_section(o.section) && o.key != PREFIX_OPTION_KEY)
            .map(|o| o.section)
            .collect();
        let mut assigned = BTreeSet::new();
        for page in SETTINGS_PAGES {
            for &section in page.sections {
                assert!(
                    schema_sections.contains(section),
                    "SETTINGS_PAGES references unknown section {section:?} on page {}",
                    page.id
                );
                assert!(
                    assigned.insert(section),
                    "section {section:?} appears on more than one page"
                );
            }
        }
        assert_eq!(assigned, schema_sections);
    }

    #[test]
    fn every_entry_kind_has_a_page() {
        for kind in EntryKind::ALL {
            let matches: Vec<&str> = SETTINGS_PAGES
                .iter()
                .filter(|page| page.entries.contains(&kind))
                .map(|page| page.id)
                .collect();
            assert_eq!(matches.len(), 1, "{kind:?} pages: {matches:?}");
        }
    }

    #[test]
    fn every_searchable_option_maps_to_a_page() {
        let config = Config::default();
        for found in config.search_options("") {
            let page = settings_page_for_option(&found.key, found.section);
            assert!(page.is_some(), "no page for {}", found.key);
        }
        assert_eq!(
            settings_page_for_option(PREFIX_OPTION_KEY, "keys").map(|p| p.id),
            Some("shortcuts")
        );
        assert_eq!(
            settings_page_for_option("links.open", "links").map(|p| p.id),
            Some("links")
        );
        assert_eq!(
            settings_page_for_option("links.rules", "links").map(|p| p.id),
            Some("links")
        );
        assert_eq!(
            settings_page_for_option("triggers.0.regex", "triggers").map(|p| p.id),
            Some("triggers")
        );
        assert_eq!(
            settings_page_for_option("profiles.work.font_size", "profiles").map(|p| p.id),
            Some("profiles")
        );
    }
}
