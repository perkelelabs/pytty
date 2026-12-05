//! Menus built from core actions. Items activate `win.do('<core action id>')` (or `win.tab-do`
//! for the tab context menu) and show the core's shortcut as a display-only `accel` attribute,
//! so titles and shortcuts always match the core's tables and the user's config. The main
//! menu also lists the profiles of the config ("New Window with Profile", "New Tab with
//! Profile"); the window builds it again on each config reload.

use gtk::gio;
use gtk::prelude::*;
use kukka_core::{Action, KeyChord, PaneId};

use super::app::with_ws;
use super::keys;

/// Presentation grouping for the Keyboard Shortcuts page of the preferences. A trailing `:` matches every variant
/// (`split:` covers `split:right`, `split:down`, ...).
pub const SHORTCUT_SECTIONS: &[(&str, &[&str])] = &[
    (
        "General",
        &[
            "new_window",
            "close_window",
            "toggle_fullscreen",
            "preferences",
            "show_shortcuts",
            "command_palette",
            "show_activity",
            "toggle_hotkey_window",
            "open_config",
            "reload_config",
            "quit",
        ],
    ),
    (
        "Tabs",
        &[
            "new_tab",
            "new_tab_at_start",
            "close_tab",
            "next_tab",
            "previous_tab",
            "move_tab:",
            "select_tab:",
        ],
    ),
    (
        "Split Panes",
        &[
            "split:",
            "close_pane",
            "focus_pane:",
            "focus_next_pane",
            "focus_previous_pane",
            "resize_pane:",
            "equalize_panes",
            "toggle_zoom",
            "pin_pane",
        ],
    ),
    (
        "Edit",
        &[
            "copy",
            "copy_last_command",
            "paste",
            "paste_selection",
            "paste_escaped",
            "insert_path",
            "select_all",
            "select_last_output",
            "open_link",
            "find",
            "find_next",
            "find_previous",
            "find_globally",
        ],
    ),
    (
        "Scrolling",
        &[
            "scroll_line_up",
            "scroll_line_down",
            "scroll_page_up",
            "scroll_page_down",
            "scroll_to_top",
            "scroll_to_bottom",
            "scroll_to_prompt:",
        ],
    ),
    (
        "Terminal",
        &[
            "clear_scrollback",
            "reset_terminal",
            "increase_font_size",
            "decrease_font_size",
            "reset_font_size",
        ],
    ),
];

pub fn id_matches(id: &str, pattern: &str) -> bool {
    match pattern.strip_suffix(':') {
        Some(prefix) => id
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with(':')),
        None => id == pattern,
    }
}

/// Core toggles whose menu items show a check mark: the window keeps a stateful action per
/// id (`toggle_action`) in line with the core's state for the focused pane.
pub const TOGGLES: &[&str] = &["toggle_zoom", "pin_pane"];

/// The window action behind a toggle (GAction names have no `_`).
pub fn toggle_action(id: &str) -> String {
    id.replace('_', "-")
}

/// A menu entry: a core action id, a core toggle (`TOGGLES`), or a frontend action (title,
/// detailed `app.*` name).
enum Entry {
    Core(&'static str),
    Toggle(&'static str),
    Ui(&'static str, &'static str),
}

fn section(entries: &[Entry], gaction: &str) -> gio::Menu {
    // Read titles and shortcuts in one borrow, convert to GTK strings afterwards.
    let core: Vec<(String, Option<KeyChord>)> = with_ws(|ws| {
        entries
            .iter()
            .map(|e| match e {
                Entry::Core(id) | Entry::Toggle(id) => {
                    let action: Action = id.parse().expect("menu uses valid core action ids");
                    (action.title(), ws.keybindings().chord_for(action))
                }
                Entry::Ui(title, _) => ((*title).to_owned(), None),
            })
            .collect()
    });
    let menu = gio::Menu::new();
    for (entry, (title, chord)) in entries.iter().zip(core) {
        let item = match entry {
            Entry::Core(id) => {
                let item = gio::MenuItem::new(Some(&title), None);
                item.set_action_and_target_value(Some(gaction), Some(&id.to_variant()));
                item
            }
            Entry::Toggle(id) => {
                gio::MenuItem::new(Some(&title), Some(&format!("win.{}", toggle_action(id))))
            }
            Entry::Ui(_, action) => gio::MenuItem::new(Some(&title), Some(action)),
        };
        if let Some(accel) = chord.as_ref().and_then(keys::accel) {
            item.set_attribute_value("accel", Some(&accel.to_variant()));
        }
        menu.append_item(&item);
    }
    menu
}

/// The action group prefix of the broadcast chooser's rows.
pub const CHOOSER_GROUP: &str = "chooser";

/// The broadcast chooser of `pane` as the core lists it (`Workspace::broadcast_choices`):
/// the menu and the actions behind its rows. A row is a stateful action, so it shows the
/// core's check mark; activating it performs the core action on the pane.
pub fn broadcast_chooser(pane: PaneId) -> (gio::Menu, gio::SimpleActionGroup) {
    let choices = with_ws(|ws| ws.broadcast_choices(pane));
    let actions = gio::SimpleActionGroup::new();
    let mut sections = vec![gio::Menu::new()];
    for (row, choice) in choices.into_iter().enumerate() {
        let Some(info) = choice else {
            sections.push(gio::Menu::new());
            continue;
        };
        let name = format!("row{row}");
        let action = gio::SimpleAction::new_stateful(&name, None, &info.checked.to_variant());
        action.set_enabled(info.enabled);
        action.connect_activate(move |_, _| {
            if let Some(app) = super::app::KukkaApplication::get() {
                app.perform(&info.id, Some(pane));
            }
        });
        actions.add_action(&action);
        if let Some(section) = sections.last() {
            section.append(Some(&info.title), Some(&format!("{CHOOSER_GROUP}.{name}")));
        }
    }
    (menu(&sections), actions)
}

fn menu(sections: &[gio::Menu]) -> gio::Menu {
    let menu = gio::Menu::new();
    for s in sections {
        menu.append_section(None, s);
    }
    menu
}

/// The longest profile name that a menu shows in full.
const LABEL_CHARS: usize = 40;

/// The submenu of "New Tab with Profile" or "New Window with Profile": an item for each
/// profile of the config, which activates `gaction` with the profile's name, then "Manage
/// Profiles…" (the Profiles page of the preferences), alone when there is no profile.
fn profiles_menu(gaction: &str) -> gio::Menu {
    let names: Vec<String> = with_ws(|ws| ws.config().profiles.keys().cloned().collect());
    let menu = gio::Menu::new();
    let profiles = gio::Menu::new();
    for name in &names {
        let item = gio::MenuItem::new(Some(&menu_label(name)), None);
        item.set_action_and_target_value(Some(gaction), Some(&name.to_variant()));
        profiles.append_item(&item);
    }
    if !names.is_empty() {
        menu.append_section(None, &profiles);
    }
    let manage = gio::Menu::new();
    manage.append(Some("Manage Profiles…"), Some("win.manage-profiles"));
    menu.append_section(None, &manage);
    menu
}

/// A profile name as the label of a menu item: `_` doubled, because GTK reads one as the
/// mark of a mnemonic, and a long name cut short.
fn menu_label(name: &str) -> String {
    let short: String = if name.chars().count() > LABEL_CHARS {
        let start: String = name.chars().take(LABEL_CHARS - 1).collect();
        format!("{}…", start.trim_end())
    } else {
        name.to_owned()
    };
    short.replace('_', "__")
}

pub fn primary() -> gio::Menu {
    use Entry::*;
    // The submenus in the order of the two items above them.
    let new = section(&[Core("new_window"), Core("new_tab")], "win.do");
    new.append_submenu(
        Some("New Window with Profile"),
        &profiles_menu("win.new-window-profile"),
    );
    new.append_submenu(
        Some("New Tab with Profile"),
        &profiles_menu("win.new-tab-profile"),
    );
    menu(&[
        new,
        section(
            &[
                Core("split:right"),
                Core("split:down"),
                Toggle("toggle_zoom"),
                Toggle("pin_pane"),
            ],
            "win.do",
        ),
        section(
            &[
                Core("find"),
                Core("find_globally"),
                Core("show_activity"),
                Core("command_palette"),
                Core("toggle_fullscreen"),
            ],
            "win.do",
        ),
        section(
            &[
                Core("preferences"),
                Core("show_shortcuts"),
                Ui("_About kukka", "app.about"),
            ],
            "win.do",
        ),
    ])
}

pub fn terminal_context() -> gio::Menu {
    use Entry::*;
    menu(&[
        section(
            &[
                Core("copy"),
                Core("copy_last_command"),
                Core("paste"),
                Core("paste_escaped"),
                Core("insert_path"),
                Core("select_all"),
            ],
            "win.do",
        ),
        section(
            &[
                Core("split:right"),
                Core("split:down"),
                Toggle("toggle_zoom"),
                Toggle("pin_pane"),
            ],
            "win.do",
        ),
        section(&[Core("toggle_fullscreen")], "win.do"),
        section(
            &[Core("clear_scrollback"), Core("reset_terminal")],
            "win.do",
        ),
        section(&[Core("close_pane")], "win.do"),
    ])
}

/// The menu of a pane's title bar (the pane is focused before it opens).
pub fn pane_bar_context() -> gio::Menu {
    use Entry::*;
    menu(&[
        section(&[Toggle("toggle_zoom"), Toggle("pin_pane")], "win.do"),
        section(&[Core("close_pane")], "win.do"),
    ])
}

pub fn tab_context() -> gio::Menu {
    use Entry::*;
    menu(&[
        section(&[Ui("_Rename Tab…", "win.tab-rename")], "win.tab-do"),
        section(
            &[
                Core("move_tab:-1"),
                Core("move_tab:1"),
                Ui("Move to New _Window", "win.tab-move-new"),
            ],
            "win.tab-do",
        ),
        section(&[Core("close_tab")], "win.tab-do"),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns() {
        assert!(id_matches("split:right", "split:"));
        assert!(!id_matches("split", "split:"));
        assert!(id_matches("copy", "copy"));
        assert!(!id_matches("copy_all", "copy"));
    }

    #[test]
    fn profile_labels_show_the_name() {
        assert_eq!(menu_label("work"), "work");
        assert_eq!(menu_label("my_work"), "my__work", "not a mnemonic");
        assert_eq!(menu_label("R&D <prod>"), "R&D <prod>", "no markup in menus");
        let long = "a".repeat(LABEL_CHARS + 5);
        let label = menu_label(&long);
        assert_eq!(label.chars().count(), LABEL_CHARS);
        assert!(label.ends_with('…'), "{label}");
        assert_eq!(
            menu_label(&"b".repeat(LABEL_CHARS)),
            "b".repeat(LABEL_CHARS)
        );
    }

    #[test]
    fn menu_ids_parse() {
        let ids = [
            "move_tab:-1",
            "move_tab:1",
            "split:right",
            "clear_scrollback",
            "preferences",
            "show_shortcuts",
            "command_palette",
            "find_globally",
            "show_activity",
            "paste_escaped",
            "insert_path",
        ];
        for id in ids.iter().chain(TOGGLES) {
            assert!(id.parse::<Action>().is_ok(), "{id}");
        }
    }
}
