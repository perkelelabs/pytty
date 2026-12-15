//! The row at the top of a window: the window controls and the buttons (Show Spaces, New Space
//! and New Tab at the left, the tab overview and the main menu at the right), and between them
//! the title of the window (one tab) or the tabs (two or more). The row has the same height
//! with both, so the terminal keeps its size when a second tab opens or closes. The CSS of the
//! height is in `KukkaApplication::load_css`. `AdwToolbarView`, which holds the row, is the
//! window handle.

use std::cell::Cell;

use adw::prelude::*;
use gtk::glib;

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
    /// Shows and hides the sidebar (`toggle_sidebar`); it is pressed while the sidebar shows.
    pub sidebar_button: gtk::ToggleButton,
    pub title: adw::WindowTitle,
    pub menu_button: gtk::MenuButton,
    /// `title` or `tab_bar`.
    stack: gtk::Stack,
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

        let title = adw::WindowTitle::new("kukka", "");
        let tab_bar = adw::TabBar::builder()
            .view(tab_view)
            .autohide(true)
            .valign(gtk::Align::Center)
            .build();
        // A pane dragged by its title bar over a tab selects that tab, to be dropped on a pane there.
        tab_bar.setup_extra_drop_target(gtk::gdk::DragAction::MOVE, &[PaneDrag::static_type()]);
        let stack = gtk::Stack::builder()
            .hexpand(true)
            .hhomogeneous(false)
            .build();
        stack.add_child(&title);
        stack.add_child(&tab_bar);
        tab_bar.connect_tabs_revealed_notify(glib::clone!(
            #[weak]
            stack,
            #[weak]
            title,
            move |bar| {
                if bar.is_tabs_revealed() {
                    stack.set_visible_child(bar);
                } else {
                    stack.set_visible_child(&title);
                }
            }
        ));

        let root = gtk::Box::builder().css_classes(["kukka-top-row"]).build();
        root.append(&gtk::WindowControls::new(gtk::PackType::Start));
        root.append(&sidebar_button);
        root.append(&new_space);
        root.append(&new_tab);
        root.append(&stack);
        root.append(&gtk::Box::builder().width_request(DRAG_GAP).build());
        root.append(&overview);
        root.append(&menu_button);
        root.append(&gtk::WindowControls::new(gtk::PackType::End));
        Self {
            root,
            tab_bar,
            new_space,
            new_tab,
            overview_button: overview.clone(),
            sidebar_button,
            title,
            menu_button,
            stack,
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
        let mut child = self.root.first_child();
        while let Some(widget) = child {
            widget.set_visible(widget == self.stack);
            child = widget.next_sibling();
        }
        self.tab_bar
            .bind_property("tabs-revealed", &self.root, "visible")
            .sync_create()
            .build();
    }
}

/// The tooltip of the Show Spaces button: what a click does.
fn sidebar_tooltip(shown: bool) -> &'static str {
    if shown { "Hide Spaces" } else { "Show Spaces" }
}
