//! The menu bar as plain data: menus, their sections and items. An item is a core action, a
//! submenu, or a slot that the frontend fills with what only it knows (the profiles of the
//! config, the colour schemes, the About window). The Linux frontend builds its menu bar from
//! [`MENU_BAR`]. The order follows the macOS menu bar (`MainMenu.swift`); the items of the
//! macOS app menu are where GNOME apps put them (Settings in Edit, Quit in File, About in
//! Help). Each action of [`Action::all`], which the command palette lists, is in the bar
//! once.
//!
//! [`Action::all`]: crate::Action::all

/// A menu of the bar or a submenu. A separator shows between two sections.
#[derive(Clone, Copy, Debug)]
pub struct Menu {
    pub title: &'static str,
    pub sections: &'static [&'static [Item]],
}

#[derive(Clone, Copy, Debug)]
pub enum Item {
    /// A core action by its id (`split:right`). `title` replaces the title of the action in
    /// a submenu that already names the subject ("On" in Broadcast Input).
    Action {
        id: &'static str,
        title: Option<&'static str>,
    },
    Submenu(Menu),
    Slot(Slot),
}

/// A place that the frontend fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// An item for each profile of the config: a new tab with the profile.
    NewTabProfiles,
    /// An item for each profile of the config: a new window with the profile.
    NewWindowProfiles,
    /// Opens the Profiles page of the settings window.
    ManageProfiles,
    /// An item for each colour scheme: it becomes the scheme of its appearance
    /// (`theme.dark` or `theme.light`), as in the command palette.
    ColorSchemes,
    /// A check item for `window.menu_bar`: checked when the bar has its own row.
    MenuBar,
    /// The About window.
    About,
}

impl Slot {
    /// The title of a slot that is one item; `None` for a slot that is a list.
    pub fn title(self) -> Option<&'static str> {
        match self {
            Slot::ManageProfiles => Some("Manage Profiles…"),
            Slot::MenuBar => Some("Menu Bar"),
            Slot::About => Some("About PyTTY"),
            Slot::NewTabProfiles | Slot::NewWindowProfiles | Slot::ColorSchemes => None,
        }
    }
}

const fn action(id: &'static str) -> Item {
    Item::Action { id, title: None }
}

const fn titled(id: &'static str, title: &'static str) -> Item {
    Item::Action {
        id,
        title: Some(title),
    }
}

const fn submenu(title: &'static str, sections: &'static [&'static [Item]]) -> Item {
    Item::Submenu(Menu { title, sections })
}

const fn slot(slot: Slot) -> Item {
    Item::Slot(slot)
}

pub const MENU_BAR: &[Menu] = &[
    Menu {
        title: "File",
        sections: &[
            &[
                action("new_window"),
                action("new_tab"),
                action("new_tab_at_start"),
            ],
            &[
                action("split:right"),
                action("split:down"),
                action("split:left"),
                action("split:up"),
            ],
            &[
                action("close_pane"),
                action("close_pane_now"),
                action("close_tab"),
                action("close_window"),
                action("undo_close"),
            ],
            &[action("reset_terminal")],
            &[action("import_settings")],
            &[
                action("relaunch_to_update"),
                action("quit"),
                action("quit_and_end_programs"),
            ],
        ],
    },
    Menu {
        title: "Edit",
        sections: &[
            &[
                action("copy"),
                action("copy_last_command"),
                action("paste"),
                action("paste_escaped"),
                action("insert_path"),
                action("toggle_composer"),
                action("paste_selection"),
                action("select_all"),
                action("select_last_output"),
                action("open_link"),
            ],
            &[submenu(
                "Find",
                &[&[
                    action("find"),
                    action("find_next"),
                    action("find_previous"),
                    action("find_globally"),
                ]],
            )],
            &[submenu(
                "Broadcast Input",
                &[
                    // Its shortcut held down opens the chooser of the core at the pane.
                    &[titled("broadcast_toggle", "On")],
                    &[
                        titled("broadcast_tab", "All Panes in Tab"),
                        titled("broadcast_other_tabs", "Also Other Tabs of Window"),
                        titled("broadcast_pinned", "Also Pinned Panes"),
                        titled("broadcast_window", "All Panes in Window"),
                        titled("broadcast_all", "All Panes in All Windows"),
                    ],
                    &[
                        titled("broadcast_pane", "This Pane"),
                        titled("broadcast_source", "Only From This Pane"),
                    ],
                    &[titled("broadcast_off", "Off")],
                ],
            )],
            &[action("send_prefix"), action("clear_scrollback")],
            &[
                action("preferences"),
                action("open_config"),
                action("reload_config"),
            ],
        ],
    },
    Menu {
        title: "View",
        sections: &[
            &[
                slot(Slot::MenuBar),
                action("toggle_sidebar"),
                action("toggle_agents_sort"),
                action("navigate_sidebar"),
            ],
            &[action("copy_mode"), action("toggle_timestamps")],
            &[
                action("toggle_zoom"),
                action("zoom_pane_group"),
                action("pin_pane"),
                action("equalize_panes"),
                submenu(
                    "Resize Pane",
                    &[&[
                        action("resize_pane:left"),
                        action("resize_pane:right"),
                        action("resize_pane:up"),
                        action("resize_pane:down"),
                    ]],
                ),
            ],
            &[
                action("increase_font_size"),
                action("decrease_font_size"),
                action("reset_font_size"),
                submenu("Color Scheme", &[&[slot(Slot::ColorSchemes)]]),
            ],
            &[submenu(
                "Scroll",
                &[
                    &[
                        action("scroll_line_up"),
                        action("scroll_line_down"),
                        action("scroll_page_up"),
                        action("scroll_page_down"),
                        action("scroll_to_top"),
                        action("scroll_to_bottom"),
                    ],
                    &[action("scroll_to_prompt:-1"), action("scroll_to_prompt:1")],
                ],
            )],
            &[action("toggle_fullscreen")],
        ],
    },
    Menu {
        title: "Profiles",
        sections: &[
            &[slot(Slot::NewTabProfiles)],
            &[submenu(
                "New Window with Profile",
                &[&[slot(Slot::NewWindowProfiles)]],
            )],
            &[slot(Slot::ManageProfiles)],
        ],
    },
    Menu {
        title: "Window",
        sections: &[
            &[
                action("previous_tab"),
                action("next_tab"),
                action("move_tab:-1"),
                action("move_tab:1"),
                action("move_tab_to_first"),
                action("move_tab_to_last"),
                submenu(
                    "Select Tab",
                    &[&[
                        action("select_tab:1"),
                        action("select_tab:2"),
                        action("select_tab:3"),
                        action("select_tab:4"),
                        action("select_tab:5"),
                        action("select_tab:6"),
                        action("select_tab:7"),
                        action("select_tab:8"),
                        action("select_tab:9"),
                        action("select_tab:0"),
                    ]],
                ),
                action("show_activity"),
                action("previous_agent"),
                action("next_agent"),
                action("first_agent"),
            ],
            &[
                action("new_space"),
                action("rename_space"),
                action("close_space"),
                action("previous_space"),
                action("next_space"),
                action("previous_machine"),
                action("next_machine"),
                action("move_space:-1"),
                action("move_space:1"),
                submenu(
                    "Select Space",
                    &[&[
                        action("select_space:1"),
                        action("select_space:2"),
                        action("select_space:3"),
                        action("select_space:4"),
                        action("select_space:5"),
                        action("select_space:6"),
                        action("select_space:7"),
                        action("select_space:8"),
                        action("select_space:9"),
                    ]],
                ),
                submenu(
                    "Move Tab to Space",
                    &[&[
                        action("move_tab_to_space:1"),
                        action("move_tab_to_space:2"),
                        action("move_tab_to_space:3"),
                        action("move_tab_to_space:4"),
                        action("move_tab_to_space:5"),
                        action("move_tab_to_space:6"),
                        action("move_tab_to_space:7"),
                        action("move_tab_to_space:8"),
                        action("move_tab_to_space:9"),
                    ]],
                ),
            ],
            &[
                action("focus_previous_pane"),
                action("focus_next_pane"),
                action("focus_last_pane"),
                action("focus_pane:up"),
                action("focus_pane:down"),
                action("focus_pane:left"),
                action("focus_pane:right"),
            ],
            &[action("toggle_hotkey_window")],
        ],
    },
    Menu {
        title: "Help",
        sections: &[
            &[
                action("show_shortcuts"),
                action("show_shortcuts_overlay"),
                action("command_palette"),
            ],
            &[slot(Slot::About)],
        ],
    },
];

impl Menu {
    /// Every item of the menu and of its submenus, depth first.
    pub fn items(&self) -> Vec<&'static Item> {
        let mut out = Vec::new();
        for item in self.sections.iter().flat_map(|section| section.iter()) {
            out.push(item);
            if let Item::Submenu(menu) = item {
                out.extend(menu.items());
            }
        }
        out
    }
}

/// The ids of the actions in [`MENU_BAR`], in menu order.
pub fn action_ids() -> Vec<&'static str> {
    MENU_BAR
        .iter()
        .flat_map(Menu::items)
        .filter_map(|item| match item {
            Item::Action { id, .. } => Some(*id),
            Item::Submenu(_) | Item::Slot(_) => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Action;

    #[test]
    fn the_bar_has_the_menus_of_a_gnome_app_and_profiles() {
        let titles: Vec<&str> = MENU_BAR.iter().map(|m| m.title).collect();
        assert_eq!(
            titles,
            ["File", "Edit", "View", "Profiles", "Window", "Help"]
        );
    }

    /// Each action that the command palette lists has a place in the menu bar. A new action
    /// of `Action::all` fails here until it gets one.
    #[test]
    fn every_action_of_the_palette_is_in_the_menu_bar() {
        let ids = action_ids();
        let missing: Vec<String> = Action::all()
            .into_iter()
            .map(Action::id)
            .filter(|id| !ids.contains(&id.as_str()))
            .collect();
        assert!(missing.is_empty(), "not in MENU_BAR: {missing:?}");
    }

    #[test]
    fn each_id_of_the_menu_bar_is_a_core_action_once() {
        let ids = action_ids();
        for (i, id) in ids.iter().enumerate() {
            assert!(id.parse::<Action>().is_ok(), "{id} is no core action");
            assert!(!ids[..i].contains(id), "{id} is in MENU_BAR twice");
        }
    }

    /// GTK reads `_` in a title as the mark of a mnemonic, which Alt and a letter would
    /// open; those keys go to the terminal.
    #[test]
    fn no_title_has_a_mnemonic() {
        let mut titles: Vec<String> = Vec::new();
        for menu in MENU_BAR {
            titles.push(menu.title.to_owned());
            for item in menu.items() {
                match item {
                    Item::Action { title: Some(t), .. } => titles.push((*t).to_owned()),
                    Item::Action { id, title: None } => {
                        titles.push(id.parse::<Action>().map(Action::title).unwrap_or_default())
                    }
                    Item::Submenu(sub) => titles.push(sub.title.to_owned()),
                    Item::Slot(slot) => titles.extend(slot.title().map(str::to_owned)),
                }
            }
        }
        let marked: Vec<&String> = titles.iter().filter(|t| t.contains('_')).collect();
        assert!(marked.is_empty(), "{marked:?}");
    }
}
