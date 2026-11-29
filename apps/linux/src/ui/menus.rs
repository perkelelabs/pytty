//! Menus built from core actions. Items activate `win.do('<core action id>')` (or `win.tab-do`
//! for the tab context menu) and show the core's shortcut as a display-only `accel` attribute,
//! so titles and shortcuts always match the core's tables and the user's config.

use gtk::gio;
use gtk::prelude::*;
use kukka_core::{Action, KeyChord};

use super::app::with_ws;
use super::keys;

/// Presentation grouping for the shortcuts dialog. A trailing `:` matches every variant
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
            "paste",
            "paste_selection",
            "select_all",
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

fn menu(sections: &[gio::Menu]) -> gio::Menu {
    let menu = gio::Menu::new();
    for s in sections {
        menu.append_section(None, s);
    }
    menu
}

pub fn primary() -> gio::Menu {
    use Entry::*;
    menu(&[
        section(&[Core("new_window"), Core("new_tab")], "win.do"),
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
        section(&[Core("copy"), Core("paste"), Core("select_all")], "win.do"),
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
        ];
        for id in ids.iter().chain(TOGGLES) {
            assert!(id.parse::<Action>().is_ok(), "{id}");
        }
    }
}
