//! Menus built from core actions. Items activate `win.do('<core action id>')` (or `win.tab-do`
//! for the tab context menu) and show the core's shortcut as a display-only `accel` attribute,
//! so titles and shortcuts always match the core's tables and the user's config. The main
//! menu also lists the profiles of the config ("New Window with Profile", "New Tab with
//! Profile"), and the menu bar (`menu_bar`) the profiles and the colour schemes; the window
//! builds them again on each config reload.

use gtk::gio;
use gtk::prelude::*;
use pytty_core::config::{Config, color_schemes};
use pytty_core::menu_bar::{Item, MENU_BAR, Menu, Slot};
use pytty_core::{
    Action, Appearance, FileLink, KeyBindings, KeyChord, PaneId, Platform, Workspace,
};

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
            "show_shortcuts_overlay",
            "command_palette",
            "show_activity",
            "toggle_hotkey_window",
            "open_config",
            "reload_config",
            "quit",
            "quit_and_end_programs",
        ],
    ),
    (
        "Tabs",
        &[
            "new_tab",
            "new_tab_at_start",
            "close_tab",
            "undo_close",
            "next_tab",
            "previous_tab",
            "move_tab:",
            "move_tab_to_first",
            "move_tab_to_last",
            "select_tab:",
        ],
    ),
    (
        "Spaces",
        &[
            "new_space",
            "close_space",
            "rename_space",
            "next_space",
            "previous_space",
            "next_machine",
            "previous_machine",
            "move_space:",
            "select_space:",
            "move_tab_to_space:",
            "toggle_sidebar",
            "toggle_agents_sort",
            "navigate_sidebar",
        ],
    ),
    (
        "Split Panes",
        &[
            "split:",
            "close_pane",
            "close_pane_now",
            "focus_pane:",
            "focus_next_pane",
            "focus_previous_pane",
            "focus_last_pane",
            "first_agent",
            "next_agent",
            "previous_agent",
            "resize_pane:",
            "equalize_panes",
            "toggle_zoom",
            "zoom_pane_group",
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
            "toggle_composer",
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
/// id (`toggle_action`) in line with the core's state for the focused pane. The window sets
/// the states at each sync and when a menu opens.
pub const TOGGLES: &[&str] = &[
    "toggle_sidebar",
    "toggle_agents_sort",
    "toggle_zoom",
    "pin_pane",
    "copy_mode",
    "toggle_timestamps",
    "toggle_composer",
    "broadcast_toggle",
    "broadcast_tab",
    "broadcast_other_tabs",
    "broadcast_pinned",
    "broadcast_window",
    "broadcast_all",
    "broadcast_pane",
    "broadcast_source",
];

/// Core actions that the menu bar, the command palette and the Keyboard Shortcuts page leave
/// out: Linux has no settings of another terminal to import.
pub const NOT_ON_LINUX: &[&str] = &["import_settings"];

/// The stateful window action of the Menu Bar item: checked with `window.menu_bar =
/// "always"`.
pub const MENU_BAR_ACTION: &str = "menu-bar";

/// The window actions of the colour schemes of View > Color Scheme: their state is
/// `theme.dark` or `theme.light`, and an item's target is the name of its scheme.
pub const SCHEME_ACTIONS: [(Appearance, &str, &str); 2] = [
    (Appearance::Dark, "dark-scheme", "theme.dark"),
    (Appearance::Light, "light-scheme", "theme.light"),
];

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

/// Shows `chord` as the shortcut of `item`, display only.
fn set_accel(item: &gio::MenuItem, chord: Option<&KeyChord>) {
    if let Some(accel) = chord.and_then(keys::accel) {
        item.set_attribute_value("accel", Some(&accel.to_variant()));
    }
}

/// The title of a menu item: a key sequence is no accelerator, so an action with only a
/// sequence shows it after its title ("Send Prefix Key (Ctrl+B, F)").
fn menu_title(bindings: &KeyBindings, action: Action, title: String) -> String {
    match bindings.chord_for(action) {
        None => match bindings.shortcut_label(action, Platform::Linux) {
            Some(sequence) => format!("{title} ({sequence})"),
            None => title,
        },
        Some(_) => title,
    }
}

fn section(entries: &[Entry], gaction: &str) -> gio::Menu {
    // Read titles and shortcuts in one borrow, convert to GTK strings afterwards.
    let core: Vec<(String, Option<KeyChord>)> = with_ws(|ws| {
        entries
            .iter()
            .map(|e| match e {
                Entry::Core(id) | Entry::Toggle(id) => {
                    let action: Action = id.parse().expect("menu uses valid core action ids");
                    let title = menu_title(ws.keybindings(), action, ws.action_title(action));
                    (title, ws.keybindings().chord_for(action))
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
        set_accel(&item, chord.as_ref());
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
            if let Some(app) = super::app::PyTTYApplication::get() {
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
    let space = section(&[Core("new_space")], "win.do");
    new.append_item(&gio::MenuItem::from_model(&space, 0));
    let view = section(
        &[
            Toggle("toggle_composer"),
            Core("find"),
            Core("find_globally"),
            Core("show_activity"),
            Core("command_palette"),
            Core("toggle_fullscreen"),
            Toggle("toggle_sidebar"),
            Toggle("toggle_agents_sort"),
        ],
        "win.do",
    );
    // The way to the menu bar for those who do not know the Alt key.
    view.append_item(&menu_bar_item());
    // Relaunch to Update while a newer installed build waits, also after a dismiss of its
    // notice.
    let (relaunch, keeps) = with_ws(|ws| (ws.update_waits(), ws.keeps_programs()));
    let mut quit_items = Vec::new();
    if relaunch {
        quit_items.push(Core("relaunch_to_update"));
    }
    quit_items.push(Core("quit"));
    if keeps {
        quit_items.push(Core("quit_and_end_programs"));
    }
    menu(&[
        new,
        section(
            &[
                Core("split:right"),
                Core("split:down"),
                Toggle("toggle_zoom"),
                Core("zoom_pane_group"),
                Toggle("pin_pane"),
            ],
            "win.do",
        ),
        view,
        section(
            &[
                Core("preferences"),
                Core("show_shortcuts"),
                Ui("_About PyTTY", "app.about"),
            ],
            "win.do",
        ),
        section(&quit_items, "win.do"),
    ])
}

/// The check item of `window.menu_bar`, with "Alt" as its shortcut: the key that shows the
/// bar. GTK writes `<Alt>`, an accelerator with no key, as "Alt"; no key event matches it.
fn menu_bar_item() -> gio::MenuItem {
    let title = Slot::MenuBar.title().unwrap_or_default();
    let item = gio::MenuItem::new(Some(title), Some(&format!("win.{MENU_BAR_ACTION}")));
    item.set_attribute_value("accel", Some(&"<Alt>".to_variant()));
    item
}

/// The menu bar from the core's layout (`pytty_core::menu_bar::MENU_BAR`). The profiles
/// and the colour schemes are those of the config when it is built.
pub fn menu_bar() -> gio::Menu {
    let bar = gio::Menu::new();
    for menu in MENU_BAR {
        bar.append_submenu(Some(menu.title), &bar_menu(menu));
    }
    bar
}

fn bar_menu(menu: &Menu) -> gio::Menu {
    let out = gio::Menu::new();
    for items in menu.sections {
        let section = gio::Menu::new();
        for item in *items {
            append_bar_item(&section, item);
        }
        if section.n_items() > 0 {
            out.append_section(None, &section);
        }
    }
    out
}

fn append_bar_item(section: &gio::Menu, item: &Item) {
    match item {
        Item::Action { id, .. }
            if NOT_ON_LINUX.contains(id)
                || (*id == "quit_and_end_programs" && !with_ws(|ws| ws.keeps_programs()))
                || (*id == "relaunch_to_update" && !with_ws(|ws| ws.update_waits())) => {}
        Item::Action { id, title } => {
            let action: Action = id.parse().expect("the core tests the ids of the menu bar");
            let (title, chord) = with_ws(|ws| {
                let title = title.map_or_else(|| ws.action_title(action), str::to_owned);
                (
                    menu_title(ws.keybindings(), action, title),
                    ws.keybindings().chord_for(action),
                )
            });
            let item = if TOGGLES.contains(id) {
                gio::MenuItem::new(Some(&title), Some(&format!("win.{}", toggle_action(id))))
            } else {
                let item = gio::MenuItem::new(Some(&title), None);
                item.set_action_and_target_value(Some("win.do"), Some(&id.to_variant()));
                item
            };
            set_accel(&item, chord.as_ref());
            section.append_item(&item);
        }
        Item::Submenu(menu) => {
            let submenu = bar_menu(menu);
            // New Window with Profile without a profile.
            if submenu.n_items() > 0 {
                section.append_submenu(Some(menu.title), &submenu);
            }
        }
        Item::Slot(Slot::NewTabProfiles) => append_profiles(section, "win.new-tab-profile"),
        Item::Slot(Slot::NewWindowProfiles) => {
            append_profiles(section, "win.new-window-profile");
        }
        Item::Slot(Slot::ColorSchemes) => append_schemes(section),
        Item::Slot(Slot::MenuBar) => section.append_item(&menu_bar_item()),
        Item::Slot(slot @ Slot::ManageProfiles) => {
            section.append(slot.title(), Some("win.manage-profiles"));
        }
        Item::Slot(slot @ Slot::About) => section.append(slot.title(), Some("app.about")),
    }
}

fn append_profiles(section: &gio::Menu, gaction: &str) {
    let names: Vec<String> = with_ws(|ws| ws.config().profiles.keys().cloned().collect());
    for name in &names {
        let item = gio::MenuItem::new(Some(&menu_label(name)), None);
        item.set_action_and_target_value(Some(gaction), Some(&name.to_variant()));
        section.append_item(&item);
    }
}

/// The colour schemes, as the command palette lists them, in a "Dark" and a "Light"
/// section. An item is a radio item of its appearance's action (`SCHEME_ACTIONS`), so the
/// scheme in use has the mark.
fn append_schemes(section: &gio::Menu) {
    let themes = with_ws(|ws| ws.config_path().map(Config::themes_dir));
    let schemes = color_schemes(themes.as_deref());
    for (appearance, gaction, _) in SCHEME_ACTIONS {
        let list = gio::Menu::new();
        for scheme in schemes.iter().filter(|s| s.appearance == appearance) {
            let item = gio::MenuItem::new(Some(&menu_label(&scheme.title)), None);
            item.set_action_and_target_value(
                Some(&format!("win.{gaction}")),
                Some(&scheme.name.to_variant()),
            );
            list.append_item(&item);
        }
        let title = match appearance {
            Appearance::Dark => "Dark",
            Appearance::Light => "Light",
        };
        section.append_section(Some(title), &list);
    }
}

/// The action group prefix of the items for the file under the pointer in the context menu of a
/// terminal.
pub const FILE_GROUP: &str = "file";

/// The context menu of a terminal for a right click on the file `link`: first what to do with
/// the file, then the items of [`terminal_context`].
pub fn file_context(pane: PaneId, link: &FileLink) -> (gio::Menu, gio::SimpleActionGroup) {
    let actions = gio::SimpleActionGroup::new();
    let section = gio::Menu::new();
    let add = |name: &str, title: &str, act: fn(&mut Workspace, PaneId, &FileLink)| {
        let action = gio::SimpleAction::new(name, None);
        let link = link.clone();
        action.connect_activate(move |_, _| {
            with_ws(|ws| act(ws, pane, &link));
            if let Some(app) = super::app::PyTTYApplication::get() {
                app.pump();
            }
        });
        actions.add_action(&action);
        section.append(Some(title), Some(&format!("{FILE_GROUP}.{name}")));
    };
    if link.run.is_some() {
        add("run", "_Run in Split Pane", Workspace::run_file_link);
    }
    add("edit", "Open in Text _Editor", Workspace::edit_file_link);
    let menu = gio::Menu::new();
    let name = link.path.file_name().unwrap_or(link.path.as_os_str());
    menu.append_section(Some(&menu_label(&name.to_string_lossy())), &section);
    menu.append_section(None, &terminal_context());
    (menu, actions)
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
                Core("zoom_pane_group"),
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

/// The action group prefix of a pane title bar's context menu.
pub const PANE_BAR_GROUP: &str = "pane";

/// The menu of `pane`'s title bar (or collapsed strip), targeting `pane` directly so
/// right-clicking a collapsed pane does not move the layout before the menu opens.
pub fn pane_bar_context(pane: PaneId) -> (gio::Menu, gio::SimpleActionGroup) {
    let actions = gio::SimpleActionGroup::new();
    let add = |section: &gio::Menu, id: &str, toggle: bool| {
        let Ok(core) = id.parse::<Action>() else {
            return;
        };
        let (info, chord, title) = with_ws(|ws| {
            let info = ws.action_info(core, pane);
            let title = menu_title(ws.keybindings(), core, info.title.clone());
            (info, ws.keybindings().chord_for(core), title)
        });
        let name = toggle_action(id);
        let action = if toggle {
            gio::SimpleAction::new_stateful(&name, None, &info.checked.to_variant())
        } else {
            gio::SimpleAction::new(&name, None)
        };
        action.set_enabled(info.enabled);
        let action_id = id.to_owned();
        action.connect_activate(move |_, _| {
            if let Some(app) = super::app::PyTTYApplication::get() {
                app.perform(&action_id, Some(pane));
            }
        });
        actions.add_action(&action);
        let item = gio::MenuItem::new(Some(&title), Some(&format!("{PANE_BAR_GROUP}.{name}")));
        set_accel(&item, chord.as_ref());
        section.append_item(&item);
    };
    let s1 = gio::Menu::new();
    add(&s1, "toggle_zoom", true);
    add(&s1, "zoom_pane_group", false);
    add(&s1, "pin_pane", true);
    let s2 = gio::Menu::new();
    add(&s2, "close_pane", false);
    (menu(&[s1, s2]), actions)
}

/// The context menu of a tab. `move_to_space` is the submenu "Move to Space", which the
/// window fills when the menu opens ([`fill_move_to_space`]), and `move_to_split` is "Move to
/// Split" ([`fill_move_to_split`]).
pub fn tab_context(move_to_space: &gio::Menu, move_to_split: &gio::Menu) -> gio::Menu {
    use Entry::*;
    let moves = section(
        &[
            Core("move_tab:-1"),
            Core("move_tab:1"),
            Core("move_tab_to_first"),
            Core("move_tab_to_last"),
            Ui("Move to New _Window", "win.tab-move-new"),
        ],
        "win.tab-do",
    );
    moves.insert_submenu(4, Some("Move to _Space"), move_to_space);
    moves.insert_submenu(5, Some("Move to S_plit"), move_to_split);
    menu(&[
        section(
            &[
                Ui("_Rename Tab…", "win.tab-rename"),
                Ui("_Favorite", "win.tab-favorite"),
            ],
            "win.tab-do",
        ),
        moves,
        section(&[Core("close_tab"), Core("undo_close")], "win.tab-do"),
    ])
}

/// The window action of an item of "Move to Space": its target is the id of the space.
pub const TAB_TO_SPACE: &str = "tab-to-space";
/// A window action that is never enabled: the item that gives the reason why the tab
/// cannot move.
pub const NOT_AVAILABLE: &str = "not-available";

/// The window action of an item of "Move to Space" for another machine: its target is the name
/// of the machine (empty: this computer) and the id of the space (0: the space with the name
/// of the space of the tab).
pub const TAB_TO_MACHINE: &str = "tab-to-machine";

/// The same actions for the context menu of a row of the agents list, which can be a tab of
/// another window: the first part of the target is the id of the tab.
pub const AGENT_TO_SPACE: &str = "agent-to-space";
pub const AGENT_TO_MACHINE: &str = "agent-to-machine";

/// Another machine in "Move to Space" or "Move to Machine".
pub struct MachineMoves {
    /// The heading.
    pub name: String,
    /// The name in the target of [`TAB_TO_MACHINE`] and [`AGENT_TO_MACHINE`].
    pub machine: String,
    /// The labels and the ids of the spaces, or the reason why the tab cannot move there.
    pub spaces: Result<Vec<(String, u64)>, String>,
}

/// Adds a section to `menu` for each machine in `machines`. The items move the tab of the tab
/// context menu, or `agent_tab`, the tab of a row of the agents list.
pub fn append_machine_moves(menu: &gio::Menu, machines: &[MachineMoves], agent_tab: Option<u64>) {
    for machine in machines {
        let section = gio::Menu::new();
        match &machine.spaces {
            Ok(spaces) => {
                for (label, space) in spaces {
                    let item = gio::MenuItem::new(Some(&menu_label(label)), None);
                    let name = machine.machine.as_str();
                    let (action, target) = match agent_tab {
                        Some(tab) => (AGENT_TO_MACHINE, (tab, name, *space).to_variant()),
                        None => (TAB_TO_MACHINE, (name, *space).to_variant()),
                    };
                    item.set_action_and_target_value(Some(&format!("win.{action}")), Some(&target));
                    section.append_item(&item);
                }
            }
            Err(reason) => section.append(
                Some(&menu_label(reason)),
                Some(&format!("win.{NOT_AVAILABLE}")),
            ),
        }
        menu.append_section(Some(&menu_label(&machine.name)), &section);
    }
}

/// Fills the submenu "Move to Space": an item for each space in `spaces` (the label and the
/// id), or, when `reason` says why the tab cannot move, one dimmed item with the reason. The
/// items move the tab of the tab context menu, or `agent_tab`, the tab of a row of the agents
/// list.
pub fn fill_move_to_space(
    menu: &gio::Menu,
    spaces: &[(String, u64)],
    reason: Option<&str>,
    agent_tab: Option<u64>,
) {
    menu.remove_all();
    if let Some(reason) = reason {
        menu.append(
            Some(&menu_label(reason)),
            Some(&format!("win.{NOT_AVAILABLE}")),
        );
        return;
    }
    for (label, space) in spaces {
        let item = gio::MenuItem::new(Some(&menu_label(label)), None);
        let (action, target) = match agent_tab {
            Some(tab) => (AGENT_TO_SPACE, (tab, *space).to_variant()),
            None => (TAB_TO_SPACE, space.to_variant()),
        };
        item.set_action_and_target_value(Some(&format!("win.{action}")), Some(&target));
        menu.append_item(&item);
    }
}

/// The window action of an item of "Move to Split": its target is the id of the tab, the pane
/// that it goes next to, and whether it goes below it (else to the right).
pub const TAB_TO_SPLIT: &str = "tab-to-split";

/// Fills the submenu "Move to Split" for `tab`: the tabs in `targets` (the label and the pane)
/// for a split to the right, and again for a split below. Without targets, one dimmed item.
pub fn fill_move_to_split(menu: &gio::Menu, tab: u64, targets: &[(String, u64)]) {
    menu.remove_all();
    if targets.is_empty() {
        menu.append(
            Some("Needs another tab on this machine"),
            Some(&format!("win.{NOT_AVAILABLE}")),
        );
        return;
    }
    for (title, below) in [("To the _Right of", false), ("_Below", true)] {
        let tabs = gio::Menu::new();
        for (label, pane) in targets {
            let item = gio::MenuItem::new(Some(&menu_label(label)), None);
            let target = (tab, *pane, below).to_variant();
            item.set_action_and_target_value(Some(&format!("win.{TAB_TO_SPLIT}")), Some(&target));
            tabs.append_item(&item);
        }
        menu.append_submenu(Some(title), &tabs);
    }
}

/// The window action of the item "Favorite" of a row of the agents list: its target is the id of
/// the tab.
pub const AGENT_FAVORITE: &str = "agent-favorite";

/// The context menu of a row of the agents list for its tab `tab`: "Move to Space", "Move to
/// Machine" when there are other machines, and the mark of a favorite.
pub fn agent_context(
    tab: u64,
    favorite: bool,
    spaces: &[(String, u64)],
    reason: Option<&str>,
    machines: &[MachineMoves],
    splits: &[(String, u64)],
) -> gio::Menu {
    let menu = gio::Menu::new();
    let to_space = gio::Menu::new();
    fill_move_to_space(&to_space, spaces, reason, Some(tab));
    menu.append_submenu(Some("Move to _Space"), &to_space);
    let to_split = gio::Menu::new();
    fill_move_to_split(&to_split, tab, splits);
    menu.append_submenu(Some("Move to S_plit"), &to_split);
    if !machines.is_empty() {
        let to_machine = gio::Menu::new();
        append_machine_moves(&to_machine, machines, Some(tab));
        menu.append_submenu(Some("Move to _Machine"), &to_machine);
    }
    let label = match favorite {
        true => "Remove from _Favorites",
        false => "Add to _Favorites",
    };
    let item = gio::MenuItem::new(Some(label), None);
    let action = format!("win.{AGENT_FAVORITE}");
    item.set_action_and_target_value(Some(&action), Some(&tab.to_variant()));
    menu.append_item(&item);
    menu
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
            "move_tab_to_first",
            "move_tab_to_last",
            "split:right",
            "clear_scrollback",
            "preferences",
            "show_shortcuts",
            "show_shortcuts_overlay",
            "command_palette",
            "find_globally",
            "show_activity",
            "paste_escaped",
            "insert_path",
            "undo_close",
            "quit",
            "quit_and_end_programs",
            "relaunch_to_update",
        ];
        for id in ids.iter().chain(TOGGLES).chain(NOT_ON_LINUX) {
            assert!(id.parse::<Action>().is_ok(), "{id}");
        }
    }

    #[test]
    fn shortcut_sections_place_close_pane_now_in_split_panes() {
        for (_, patterns) in SHORTCUT_SECTIONS {
            for pattern in *patterns {
                if !pattern.ends_with(':') {
                    assert!(pattern.parse::<Action>().is_ok(), "{pattern}");
                }
            }
        }
        let split_panes = SHORTCUT_SECTIONS
            .iter()
            .find_map(|(title, patterns)| (*title == "Split Panes").then_some(*patterns))
            .expect("Split Panes section exists");
        let close = split_panes
            .iter()
            .position(|&p| p == "close_pane")
            .expect("close_pane in Split Panes");
        assert_eq!(split_panes.get(close + 1), Some(&"close_pane_now"));
    }
}
