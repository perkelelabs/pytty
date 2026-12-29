//! The row at the top of a window: the window controls and the buttons (Show Spaces, New Space
//! and New Tab at the left, the tab overview and the main menu at the right), and between them
//! the `AdwTabBar`. Normal windows always show the tab bar, even with a single tab, so the
//! last tab of a window or space can be dragged and right-clicked. The hotkey window
//! (`show_only_tabs`) keeps `autohide(true)` and hides its row with one tab. The CSS of the
//! height is in `PyTTYApplication::load_css`. `AdwToolbarView`, which holds the row, is the
//! window handle.

use std::cell::Cell;

use adw::prelude::*;

use super::menus;
use super::pane::PaneDrag;

/// Always empty, so that there is a place to move the window by, also with many tabs.
const DRAG_GAP: i32 = 46;

pub struct TopRow {
    pub root: gtk::Box,
    pub tab_bar: adw::TabBar,
    pub new_space: gtk::Button,
    pub new_tab: gtk::Button,
    /// Opens the tab overview; it shows the tabs of the space on screen.
    pub overview_button: adw::TabButton,
    /// Toggles conversation mode for the focused coding agent pane.
    pub read_button: gtk::ToggleButton,
    /// Shows and hides the sidebar (`toggle_sidebar`); it is pressed while the sidebar shows.
    pub sidebar_button: gtk::ToggleButton,
    pub menu_button: gtk::MenuButton,
    /// Hotkey window: keeps the leading buttons hidden regardless of `window.tab_bar_buttons`.
    only_tabs: Cell<bool>,
}

impl TopRow {
    pub fn new(tab_view: &adw::TabView) -> Self {
        let new_tab = gtk::Button::builder()
            .icon_name("tab-new-symbolic")
            .action_name("win.do")
            .action_target(&"new_tab".to_variant())
            .tooltip_text("New Tab")
            .css_classes(["flat"])
            .valign(gtk::Align::Center)
            .build();
        // A window with one space has no sidebar: this button makes the second space.
        let new_space = gtk::Button::builder()
            .icon_name("folder-new-symbolic")
            .action_name("win.do")
            .action_target(&"new_space".to_variant())
            .tooltip_text("New Space")
            .css_classes(["flat"])
            .valign(gtk::Align::Center)
            .build();
        let overview = adw::TabButton::builder()
            .view(tab_view)
            .action_name("win.tab-overview")
            .valign(gtk::Align::Center)
            .build();
        let read_button = gtk::ToggleButton::builder()
            .icon_name("pytty-chat-symbolic")
            .tooltip_text("Show the Conversation")
            .css_classes(["flat"])
            .valign(gtk::Align::Center)
            .focus_on_click(false)
            .visible(false)
            .build();
        read_button.update_property(&[gtk::accessible::Property::Label("Show the Conversation")]);
        read_button.connect_active_notify(|button| {
            let label = if button.is_active() {
                "Show the Terminal"
            } else {
                "Show the Conversation"
            };
            button.set_tooltip_text(Some(label));
            button.update_property(&[gtk::accessible::Property::Label(label)]);
        });
        // The button in an AdwTabButton is flat only in a header bar or a toolbar.
        if let Some(button) = overview.first_child() {
            button.add_css_class("flat");
        }
        // The stateful action of `toggle_sidebar` (`menus::TOGGLES`) presses the button.
        let sidebar_button = gtk::ToggleButton::builder()
            .icon_name("sidebar-show-symbolic")
            .action_name(format!("win.{}", menus::toggle_action("toggle_sidebar")))
            .tooltip_text(sidebar_tooltip(false))
            .css_classes(["flat"])
            .valign(gtk::Align::Center)
            .build();
        // A fixed name: the tooltip tells what a click does, the pressed state what shows.
        sidebar_button.update_property(&[gtk::accessible::Property::Label("Show Spaces")]);
        sidebar_button.connect_active_notify(|button| {
            button.set_tooltip_text(Some(sidebar_tooltip(button.is_active())));
        });
        let menu_button = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .menu_model(&menus::primary())
            .primary(true)
            .tooltip_text("Main Menu")
            .css_classes(["flat"])
            .valign(gtk::Align::Center)
            .build();

        let tab_bar = adw::TabBar::builder()
            .view(tab_view)
            .autohide(false)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        // A pane dragged by its title bar over a tab selects that tab, to be dropped on a pane there.
        tab_bar.setup_extra_drop_target(gtk::gdk::DragAction::MOVE, &[PaneDrag::static_type()]);

        let root = gtk::Box::builder().css_classes(["pytty-top-row"]).build();
        root.append(&gtk::WindowControls::new(gtk::PackType::Start));
        root.append(&sidebar_button);
        root.append(&new_space);
        root.append(&new_tab);
        root.append(&tab_bar);
        root.append(&gtk::Box::builder().width_request(DRAG_GAP).build());
        root.append(&read_button);
        root.append(&overview);
        root.append(&menu_button);
        root.append(&gtk::WindowControls::new(gtk::PackType::End));
        Self {
            root,
            tab_bar,
            new_space,
            new_tab,
            overview_button: overview.clone(),
            read_button,
            sidebar_button,
            menu_button,
            only_tabs: Cell::new(false),
        }
    }

    /// Shows or hides the leading buttons (Show Spaces, New Space, New Tab) per
    /// `window.tab_bar_buttons`. The hotkey window (`show_only_tabs`) keeps them hidden.
    pub fn set_buttons_visible(&self, visible: bool) {
        let shown = visible && !self.only_tabs.get();
        self.sidebar_button.set_visible(shown);
        self.new_space.set_visible(shown);
        self.new_tab.set_visible(shown);
    }

    /// For the hotkey window: the row has only the tabs, and shows only while they show.
    pub fn show_only_tabs(&self) {
        self.only_tabs.set(true);
        self.tab_bar.set_autohide(true);
        let mut child = self.root.first_child();
        while let Some(widget) = child {
            widget.set_visible(widget == self.tab_bar);
            child = widget.next_sibling();
        }
        self.tab_bar
            .bind_property("tabs-revealed", &self.root, "visible")
            .sync_create()
            .build();
    }

    pub fn is_only_tabs(&self) -> bool {
        self.only_tabs.get()
    }
}

/// The tooltip of the Show Spaces button: what a click does.
fn sidebar_tooltip(shown: bool) -> &'static str {
    if shown { "Hide Spaces" } else { "Show Spaces" }
}
