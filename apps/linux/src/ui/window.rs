//! `PyTTYWindow`: the native window of one core window. `AdwTabView` pages mirror the core's
//! tabs (order, titles, selection); user gestures on the tab bar (select, close, reorder,
//! drag between windows or out, overview "new tab") go to the core, and the next
//! `LayoutChanged` brings the view in line. The window's pinned pane sits next to the tab
//! view (`PinnedSplit`), outside every page.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, gio, glib, graphene};
use pytty_core::config::{ProblemBanner, ProblemFix};
use pytty_core::window_placement::{PlaceReport, WindowPlace};
use pytty_core::workspace::WindowState;
use pytty_core::{
    Action, Appearance, Direction, KeyAction, LayoutNode, LayoutNodeKind, MenuBarMode, PaneId,
    SearchCase, SearchQuery, SearchStatus, SpaceId, SpaceSnapshot, TabId, TabMoveState,
    TabSnapshot, Unavailable, WindowId, WindowSpaces, Workspace,
};

use super::app::{PyTTYApplication, with_ws};
use super::config_banner::{BannerActions, ConfigBanner};
use super::find_panel::FindPanel;
use super::menu_bar::{self, MenuBar};
use super::notice_rows::{NoticeRows, RowActions};
use super::pane::PaneView;
use super::pane_status::{self, StatusMark};
use super::pinned::PinnedSplit;
use super::sidebar::{
    Sidebar, SpaceDrop, SpaceDropTarget, dragged_tab, drop_tab_on_pane, move_tab_to_space_async,
};
use super::split::{GAP, allocation};
use super::swipe_overlay::{PaneVisual, SwipeOverlay, TabVisual};
use super::tab::TabContent;
use super::tab_swipe;
use super::terminal::TerminalWidget;
use super::top_row::TopRow;
use super::{gnome_extension, insert_path, keys, menus, preferences, problems_page, quick};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct PyTTYWindow {
        pub id: Cell<Option<WindowId>>,
        /// A tab view for each space, in `view_stack`.
        pub views: RefCell<Vec<SpaceView>>,
        pub view_stack: OnceCell<gtk::Stack>,
        /// The view of the space on screen.
        pub active_view: RefCell<Option<adw::TabView>>,
        /// The tab view and, next to it, the pinned pane.
        pub pinned: OnceCell<PinnedSplit>,
        pub overview: OnceCell<adw::TabOverview>,
        pub toasts: OnceCell<adw::ToastOverlay>,
        /// Over the panes, under the toasts: the Insert Path list (`insert_path.rs`) and the
        /// indicator of a key sequence that waits for its second key.
        pub popup_layer: OnceCell<gtk::Overlay>,
        pub prefix_indicator: OnceCell<gtk::Label>,
        pub top_row: OnceCell<TopRow>,
        /// At the left edge, for all tabs: the list of the spaces.
        pub sidebar: OnceCell<Sidebar>,
        pub menu_bar: OnceCell<MenuBar>,
        pub banner: OnceCell<Rc<ConfigBanner>>,
        /// Below the banner: the notice of a newer build and the reminder to log out.
        pub notice_rows: OnceCell<Rc<NoticeRows>>,
        pub find_panel: OnceCell<FindPanel>,
        pub find_entry: OnceCell<gtk::SearchEntry>,
        pub find_status: OnceCell<gtk::Label>,
        pub find_regex: OnceCell<gtk::ToggleButton>,
        pub find_case: OnceCell<gtk::ToggleButton>,
        pub find_pane: Cell<Option<PaneId>>,
        /// Set while applying a snapshot, so view signals are not sent back to the core.
        pub syncing: Cell<bool>,
        /// A core layout sync arrived while `AdwTabView` had a tab detached mid-drag; run it
        /// once the transfer ends so we never create ghost views for the in-flight tab.
        pub sync_deferred: Cell<bool>,
        /// The tab overview waits for the end of its close to get the view of the space on
        /// screen (`PyTTYWindow::show_overview_view`).
        pub overview_waits: Cell<bool>,
        /// The views of closed spaces that the waiting overview still has.
        pub retired_views: RefCell<Vec<adw::TabView>>,
        /// The tab strip or overview is tracking a press or transferring a page.
        pub tab_dragging: Cell<bool>,
        /// The core already closed this window (or was told to).
        pub core_closed: Cell<bool>,
        /// Page whose tab context menu is open; `None` means the selected page.
        pub menu_page: RefCell<Option<adw::TabPage>>,
        /// The submenu "Move to Space" of the tab context menu of all tab views. It gets
        /// its items when the menu opens (`fill_move_to_space`).
        pub move_to_space: OnceCell<gio::Menu>,
        /// The submenu "Move to Split" of the tab context menu, filled with it.
        pub move_to_split: OnceCell<gio::Menu>,
        /// The toasts of the tabs that move to another machine.
        pub moving: RefCell<HashMap<TabId, adw::Toast>>,
        /// The size of the session when the window was made, for the log at the map.
        pub saved_size: Cell<Option<(f64, f64)>>,
        /// GPU-composited overlay sliding current and neighbor tabs 1:1 with finger swipes.
        pub swipe_overlay: OnceCell<SwipeOverlay>,
        /// Interactive tab-swipe physics and settle state machine.
        pub tab_swipe: Cell<tab_swipe::TabSwipe>,
        /// Active settle animation tick callback, if any.
        pub swipe_tick: RefCell<Option<gtk::TickCallbackId>>,
        /// Per-session conversation mode choice (defaults to false on desktop).
        pub reading_choices: RefCell<HashMap<String, bool>>,
        pub reading_choices_version: Cell<u64>,
        pub last_reading_sync: Cell<Option<(Option<PaneId>, u64, u64)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PyTTYWindow {
        const NAME: &'static str = "PyTTYWindow";
        type Type = super::PyTTYWindow;
        type ParentType = adw::ApplicationWindow;
    }

    impl ObjectImpl for PyTTYWindow {}
    impl WidgetImpl for PyTTYWindow {}
    impl WindowImpl for PyTTYWindow {}
    impl ApplicationWindowImpl for PyTTYWindow {}
    impl AdwApplicationWindowImpl for PyTTYWindow {}
}

/// The tab view of a space. `space` is `None` until the first sync of a window that the core
/// does not know yet.
pub struct SpaceView {
    pub space: Option<SpaceId>,
    pub view: adw::TabView,
}

/// What a dragged sole tab of a space carries: the tab's core id.
/// Libadwaita's `AdwTabBox` skips `begin_drag` when `n_pages <= 1` (`adw-tab-box.c`), so
/// `PyTTYWindow` handles dragging a single-tab space's tab with its own `GtkDragSource`.
#[derive(Clone, Copy, glib::Boxed)]
#[boxed_type(name = "PyTTYSingleTabDrag")]
pub struct SingleTabDrag(pub u64);

glib::wrapper! {
    pub struct PyTTYWindow(ObjectSubclass<imp::PyTTYWindow>)
        @extends adw::ApplicationWindow, gtk::ApplicationWindow, gtk::Window, gtk::Widget,
        @implements gio::ActionGroup, gio::ActionMap, gtk::Accessible, gtk::Buildable,
            gtk::ConstraintTarget, gtk::Native, gtk::Root, gtk::ShortcutManager;
}

/// The two children of the outer split occupy contiguous pre-order ranges.
fn subtrees<'a>(tab: &'a TabSnapshot, pinned: &[PaneId]) -> (&'a [LayoutNode], &'a [LayoutNode]) {
    if !pinned.is_empty()
        && let LayoutNodeKind::Split { second, .. } = tab.nodes[0].kind
    {
        let (first, second) = tab.nodes[1..].split_at(second as usize - 1);
        let first_pane = first.iter().find_map(|n| match n.kind {
            LayoutNodeKind::Pane(pane) => Some(pane),
            _ => None,
        });
        if first_pane == pinned.first().copied() {
            return (second, first);
        }
        return (first, second);
    }
    (&tab.nodes, &[])
}

/// The tab that moved when a view with its tabs at `positions` (by the new order) gets the new
/// order: the one that is farthest from its new place, and `active` when it is as far.
fn moved_tab(positions: &[usize], active: usize) -> Option<usize> {
    let distance = |&i: &usize| positions[i].abs_diff(i);
    (0..positions.len())
        .filter(|i| distance(i) > 0)
        .max_by_key(|i| (distance(i), *i == active))
}

impl PyTTYWindow {
    pub fn new(app: &PyTTYApplication, id: WindowId) -> Self {
        let win = Self::new_pending(app);
        win.imp().id.set(Some(id));
        win
    }

    /// Gives a terminal window the size and the state of the place where it opens
    /// (`Workspace::window_opening`), before it maps: X11 maps it at once. Full screen is on
    /// the monitor of the place when GDK has its connector. Else the desktop chooses the
    /// screen, and the position: Wayland gives a client neither (the GNOME Shell extension
    /// moves the window). Again with a new place while `gnome_extension` holds the window.
    pub fn apply_opening(&self, opening: &WindowPlace) {
        let (size, state) = opening_size_state(opening);
        // For the log at the map, before GTK changes it (`track`).
        let saved = opening.frame.map(|f| (f.width, f.height));
        self.imp().saved_size.set(saved);
        if let Some((width, height)) = size {
            self.set_default_size(width, height);
        }
        let connector = opening.screen.as_ref().map(|s| s.connector.as_str());
        match state {
            WindowState::Maximized => self.maximize(),
            WindowState::Fullscreen => match connector.and_then(quick::monitor_of) {
                Some(monitor) => self.fullscreen_on_monitor(&monitor),
                None => self.fullscreen(),
            },
            WindowState::Normal => {
                if self.is_fullscreen() {
                    self.unfullscreen();
                }
                if self.is_maximized() {
                    self.unmaximize();
                }
            }
        }
    }

    /// A window the core does not know yet: the target of a tab drag-out. It adopts the core
    /// window that `move_tab_to` creates when the page lands (see `on_page_attached`).
    pub fn new_pending(app: &PyTTYApplication) -> Self {
        let win: Self = glib::Object::builder()
            .property("application", app)
            .property("title", "PyTTY")
            .build();
        win.build_ui();
        win.setup_actions();
        win.apply_menu_bar();
        // The close button goes to the core (`PyTTYApplication::request_close`): it closes the
        // window (asking first, `AppUi::ConfirmClose`, when programs still run) and
        // `WindowClosed` destroys it. The last window with `[restore] processes` is a quit
        // instead (`Quit`): its programs run on in the pty daemon.
        win.connect_close_request(|win| {
            let imp = win.imp();
            if win.hides_on_close() || imp.core_closed.get() {
                return glib::Propagation::Proceed;
            }
            let Some(id) = imp.id.get() else {
                return glib::Propagation::Proceed;
            };
            match (win.focused_pane(), PyTTYApplication::get()) {
                (Some(_), Some(app)) => {
                    app.request_close(id);
                    glib::Propagation::Stop
                }
                _ => {
                    win.close_and_forget();
                    glib::Propagation::Proceed
                }
            }
        });
        // GTK knows the size and the state, not the screen or the position (Wayland gives a
        // client neither). The core files them only into a place with no screen, so GTK
        // never changes a place that has one.
        let track = |win: &Self| {
            if let Some(id) = win.id() {
                let report = size_report(win.default_size());
                with_ws(|ws| ws.report_window_place(id, report));
            }
        };
        win.connect_default_width_notify(track);
        win.connect_default_height_notify(track);
        // Maximized and full screen are states: GTK keeps the normal size in the default
        // size meanwhile.
        let track_state = |win: &Self| {
            if let Some(id) = win.id() {
                let report = PlaceReport::State(win.window_state());
                with_ws(|ws| ws.report_window_place(id, report));
            }
        };
        win.connect_maximized_notify(track_state);
        win.connect_fullscreened_notify(track_state);
        // Only X11 tells a window that it is minimized (Wayland has no such event): the
        // place then has it, and a restore minimizes the window again.
        if quick::Desktop::current() == quick::Desktop::X11 {
            win.connect_realize(|win| {
                let Some(toplevel) = win.surface().and_downcast::<gdk::Toplevel>() else {
                    return;
                };
                let minimized = Cell::new(false);
                toplevel.connect_state_notify(glib::clone!(
                    #[weak]
                    win,
                    move |toplevel| {
                        let now = toplevel.state().contains(gdk::ToplevelState::MINIMIZED);
                        if minimized.replace(now) != now
                            && let Some(id) = win.id()
                        {
                            with_ws(|ws| ws.report_window_place(id, PlaceReport::Minimized(now)));
                        }
                    }
                ));
            });
        }
        win.connect_fullscreened_notify(|win| {
            // The hotkey window keeps its tabs: there full screen is a place (`position`).
            if !win.hides_on_close() {
                win.top_row().root.set_visible(!win.is_fullscreen());
                win.apply_menu_bar();
            }
        });
        // A dialog that an item of the bar opened (Command Palette) gives the focus back to
        // the bar when it closes.
        win.connect_focus_widget_notify(|win| {
            if win.focus_in_closed_menu_bar() {
                glib::idle_add_local_once(glib::clone!(
                    #[weak]
                    win,
                    move || {
                        if win.focus_in_closed_menu_bar() {
                            win.focus_after_menu_bar();
                        }
                    }
                ));
            }
        });
        win.connect_is_active_notify(|win| {
            let active = win.is_active();
            if let Some(id) = win.imp().id.get() {
                with_ws(|ws| ws.set_window_focused(id, active));
            }
            if !active {
                if win.imp().tab_swipe.get().is_active() {
                    win.cancel_interactive_swipe();
                }
                win.alt_input(menu_bar::Input::FocusLost);
                if win
                    .menu_bar()
                    .is_some_and(|bar| bar.engaged() && !bar.menu_open())
                {
                    win.dismiss_menu_bar();
                }
            }
            if active {
                for term in win.terminals() {
                    term.flush_throttled_frame();
                }
            }
        });
        win.connect_map(Self::log_placement);
        // GTK gave the window its id when it joined the application, above.
        let key = gtk::prelude::ApplicationWindowExt::id(&win);
        win.connect_destroy(move |_| gnome_extension::closed(key));
        win
    }

    /// Shows a window that a tab leaves for (O7 of issue #35): centred with its own size on
    /// the screen with the pointer, when the GNOME Shell extension has the target.
    fn present_for_tab(&self) {
        if !gnome_extension::hold(self, gnome_extension::Target::normal()) {
            self.present();
        }
    }

    pub fn id(&self) -> Option<WindowId> {
        self.imp().id.get()
    }

    fn window_state(&self) -> WindowState {
        if self.is_fullscreen() {
            WindowState::Fullscreen
        } else if self.is_maximized() {
            WindowState::Maximized
        } else {
            WindowState::Normal
        }
    }

    /// Logs the size, the state and the screen of a terminal window at its map and one
    /// second later (`docs/linux.md`, "Debug log"): evidence for a window that the desktop
    /// opens with another size or state than the saved ones.
    fn log_placement(&self) {
        // The hotkey window places itself (`quick.rs`).
        if self.hides_on_close() || !log::log_enabled!(log::Level::Info) {
            return;
        }
        self.log_frame("at map");
        glib::timeout_add_local_once(
            std::time::Duration::from_secs(1),
            glib::clone!(
                #[weak(rename_to = win)]
                self,
                move || win.log_frame("1 s after map")
            ),
        );
    }

    fn log_frame(&self, when: &str) {
        let screen = self
            .surface()
            .and_then(|surface| WidgetExt::display(self).monitor_at_surface(&surface))
            .and_then(|monitor| monitor.connector());
        log::info!(
            "{}",
            placement_line(
                self.id(),
                when,
                self.imp().saved_size.get(),
                self.default_size(),
                self.window_state(),
                screen.as_deref(),
            )
        );
    }

    /// A window without panes closes: tell the core and forget the mapping.
    fn close_and_forget(&self) {
        let imp = self.imp();
        if !imp.core_closed.replace(true)
            && let (Some(id), Some(app)) = (imp.id.get(), PyTTYApplication::get())
        {
            app.forget_window(id);
            with_ws(|ws| ws.close_window(id));
        }
    }

    /// The core closed this window (last tab gone, `close_window`).
    pub fn close_from_core(&self) {
        self.imp().core_closed.set(true);
        self.destroy();
    }

    pub fn focused_pane(&self) -> Option<PaneId> {
        let id = self.id()?;
        with_ws(|ws| ws.focused_pane(id))
    }

    /// Shows `message` as plain text (it can come from a program in the terminal).
    pub fn toast(&self, message: &str) {
        self.imp().toasts.get().expect("built").add_toast(
            adw::Toast::builder()
                .title(message)
                .use_markup(false)
                .build(),
        );
    }

    /// Every pane view of the window: the tabs' and the pinned pane's.
    pub fn terminals(&self) -> Vec<TerminalWidget> {
        self.tab_contents()
            .iter()
            .flat_map(TabContent::terminals)
            .chain(
                self.pinned_split()
                    .group()
                    .into_iter()
                    .flat_map(TabContent::terminals),
            )
            .collect()
    }

    /// The terminal view of `pane` inside this window (pinned group or any tab), if present.
    pub fn terminal(&self, pane: PaneId) -> Option<TerminalWidget> {
        self.pinned_split()
            .group()
            .and_then(|group| group.terminal(pane))
            .or_else(|| self.tab_contents().iter().find_map(|t| t.terminal(pane)))
    }

    /// The terminal of the core's focused pane.
    pub fn focused_terminal(&self) -> Option<TerminalWidget> {
        self.terminal(self.focused_pane()?)
    }

    /// Moves keyboard focus to the core's focused pane (or its conversation input).
    pub(crate) fn focus_terminal(&self) {
        if let Some(pane) = self.focused_pane()
            && self.is_reading(pane)
        {
            if let Some(content) = self.content_of(pane) {
                content.focus_read(pane);
            }
            return;
        }
        if let Some(term) = self.focused_terminal()
            && !term.has_focus()
        {
            term.grab_focus();
        }
    }

    /// The container that shows `pane`: the pinned group or a tab.
    fn content_of(&self, pane: PaneId) -> Option<TabContent> {
        self.pinned_split()
            .group()
            .filter(|group| group.terminal(pane).is_some())
            .cloned()
            .or_else(|| {
                self.tab_contents()
                    .into_iter()
                    .find(|t| t.terminal(pane).is_some())
            })
    }

    /// The layer over the panes that shows the Insert Path list.
    pub fn popup_layer(&self) -> &gtk::Overlay {
        self.imp().popup_layer.get().expect("built")
    }

    /// The text of the indicator of a waiting key sequence, when it shows (debug steps).
    pub fn debug_key_sequence(&self) -> Option<String> {
        let indicator = self.imp().prefix_indicator.get()?;
        indicator
            .is_visible()
            .then(|| indicator.label().to_string())
    }

    /// Shows that a key sequence waits for its second key (`Ctrl+F`, the first key), or
    /// hides that (`None`). Screen readers get it as an announcement.
    pub fn show_key_sequence(&self, first: Option<&str>) {
        let Some(indicator) = self.imp().prefix_indicator.get() else {
            return;
        };
        match first {
            Some(first) => {
                indicator.set_label(&format!("{first} \u{2026}"));
                indicator.set_visible(true);
                indicator.announce(
                    &format!("{first}: press the second key, or Escape to cancel"),
                    gtk::AccessibleAnnouncementPriority::Medium,
                );
            }
            None => indicator.set_visible(false),
        }
    }

    fn pinned_split(&self) -> &PinnedSplit {
        self.imp().pinned.get().expect("built")
    }

    /// The window's pinned pane, as shown.
    pub fn pinned_panes(&self) -> Vec<PaneId> {
        self.id()
            .map(|window| with_ws(|ws| ws.pinned_panes(window)))
            .unwrap_or_default()
    }

    /// The tab view of the space on screen.
    pub fn tab_view(&self) -> adw::TabView {
        self.imp().active_view.borrow().clone().expect("built")
    }

    /// The tab views of all spaces. The hidden ones keep their pages and pane views: a pane
    /// that is new draws one frame with no text, so a change of the space on screen with new
    /// pages flickers (`docs/linux.md`, "Spaces").
    fn views(&self) -> Vec<adw::TabView> {
        let views = self.imp().views.borrow();
        views.iter().map(|v| v.view.clone()).collect()
    }

    /// The pages of the space on screen.
    pub fn pages(&self) -> Vec<adw::TabPage> {
        pages_of(&self.tab_view())
    }

    /// The pages of all spaces.
    fn all_pages(&self) -> Vec<adw::TabPage> {
        self.views().iter().flat_map(pages_of).collect()
    }

    /// The tabs of all spaces.
    fn tab_contents(&self) -> Vec<TabContent> {
        self.all_pages()
            .iter()
            .filter_map(|p| p.child().downcast().ok())
            .collect()
    }

    /// A new tab view for a space, with the handlers of the tab views.
    fn new_view(&self) -> adw::TabView {
        let view = adw::TabView::new();
        // Tab shortcuts are the core's (next_tab, select_tab:N, move_tab...).
        view.set_shortcuts(adw::TabViewShortcuts::empty());
        view.set_menu_model(Some(&self.tab_menu()));
        self.connect_view(&view);
        if let Some(stack) = self.imp().view_stack.get() {
            stack.add_child(&view);
        }
        view
    }

    /// The context menu of a tab, with the shortcuts of the config.
    fn tab_menu(&self) -> gio::Menu {
        menus::tab_context(
            self.imp().move_to_space.get_or_init(gio::Menu::new),
            self.imp().move_to_split.get_or_init(gio::Menu::new),
        )
    }

    /// The tab view of `space`.
    pub fn view_of_space(&self, space: SpaceId) -> Option<adw::TabView> {
        let views = self.imp().views.borrow();
        let view = views.iter().find(|v| v.space == Some(space));
        view.map(|v| v.view.clone())
    }

    /// The tab view of each space of `all`, in its order: the view that the space has, the
    /// view of a window that had no space yet (the first sync, a tab dragged out), or a new
    /// one.
    fn views_for(&self, all: &WindowSpaces) -> Vec<adw::TabView> {
        all.spaces
            .iter()
            .map(|space| {
                let mut views = self.imp().views.borrow_mut();
                if let Some(v) = views.iter().find(|v| v.space == Some(space.id)) {
                    return v.view.clone();
                }
                if let Some(v) = views.iter_mut().find(|v| v.space.is_none()) {
                    v.space = Some(space.id);
                    return v.view.clone();
                }
                drop(views);
                let view = self.new_view();
                self.imp().views.borrow_mut().push(SpaceView {
                    space: Some(space.id),
                    view: view.clone(),
                });
                view
            })
            .collect()
    }

    /// Shows the tab view of the space on screen: in the window, the tab bar, the tab
    /// button and the tab overview.
    fn show_view(&self, view: &adw::TabView) {
        let imp = self.imp();
        if imp.active_view.borrow().as_ref() == Some(view) {
            return;
        }
        imp.active_view.replace(Some(view.clone()));
        imp.view_stack.get().expect("built").set_visible_child(view);
        let top_row = self.top_row();
        // Libadwaita 1.9's `adw_tab_box_set_view` frees `TabInfo` entries without skipping
        // running close/appear animations, causing a double-free if a space switch happens
        // within 200 ms of closing a tab. Unmapping the bar first lets `AdwAnimation`'s
        // unmap handler skip and clean up every in-flight animation before `set_view`.
        let was_visible = top_row.tab_bar.get_visible();
        if was_visible {
            top_row.tab_bar.set_visible(false);
        }
        top_row.tab_bar.set_view(Some(view));
        if was_visible {
            top_row.tab_bar.set_visible(true);
        }
        top_row.overview_button.set_view(Some(view));
        self.show_overview_view();
        // The tab bar scrolls to the selected tab on this signal, after its new tabs have
        // their places.
        glib::idle_add_local_once(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move || {
                win.imp().syncing.set(true);
                win.tab_view().notify("selected-page");
                win.imp().syncing.set(false);
            }
        ));
    }

    /// Gives the tab overview the view of the space on screen. libadwaita counts the open
    /// overviews of each tab view: an open counts on the view of that moment, the end of a
    /// close animation on the view of that later moment, and a count below zero aborts the
    /// app. So an overview that is open or closes keeps its view: it closes, and gets the
    /// new view when the close is over.
    fn show_overview_view(&self) {
        let overview = self.imp().overview.get().expect("built");
        if !overview_busy(overview) {
            overview.set_view(Some(&self.tab_view()));
            return;
        }
        overview.set_open(false);
        if self.imp().overview_waits.replace(true) {
            return;
        }
        glib::timeout_add_local(
            std::time::Duration::from_millis(50),
            glib::clone!(
                #[weak(rename_to = win)]
                self,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move || {
                    let overview = win.imp().overview.get().expect("built");
                    if overview_busy(overview) {
                        return glib::ControlFlow::Continue;
                    }
                    win.imp().overview_waits.set(false);
                    overview.set_view(Some(&win.tab_view()));
                    let stack = win.imp().view_stack.get().expect("built");
                    for view in win.imp().retired_views.take() {
                        win.imp().syncing.set(true);
                        for page in pages_of(&view) {
                            view.close_page(&page);
                        }
                        win.imp().syncing.set(false);
                        stack.remove(&view);
                    }
                    // The close gave the focus back to a terminal of the old space.
                    win.focus_terminal();
                    glib::ControlFlow::Break
                }
            ),
        );
    }

    /// Mirrors the core: the spaces, their tabs, the order of the tabs, titles, panes and
    /// the selection.
    pub fn sync(&self) {
        if self.transferring_page() {
            // `AdwTabView` temporarily detaches a dragged tab from its source view before
            // `page-attached` updates the core. Syncing mid-transfer would create ghost
            // `TabContent`/`TerminalWidget` views for the in-flight tab, overwriting and then
            // unregistering the live terminals in `PyTTYApplication::panes`.
            self.imp().sync_deferred.set(true);
            return;
        }
        self.imp().sync_deferred.set(false);
        let Some((snapshot, all)) = self
            .id()
            .and_then(|id| with_ws(|ws| Some((ws.snapshot(id)?, ws.spaces(id)?))))
        else {
            return;
        };
        let Some(active) = snapshot.tabs.get(snapshot.active_tab) else {
            return;
        };
        let imp = self.imp();
        imp.syncing.set(true);
        let (_, nodes) = subtrees(active, &snapshot.pinned);
        let outer = match active.nodes[0].kind {
            LayoutNodeKind::Split { id, axis, .. } if !nodes.is_empty() => Some((id, axis)),
            _ => None,
        };
        let group = self.pinned_split().sync(snapshot.id, outer);
        let mut spare: Vec<_> = group
            .terminals()
            .iter()
            .filter_map(TerminalWidget::pane)
            .filter(|pane| !snapshot.pinned.contains(pane))
            .filter_map(|pane| group.take_pane(pane))
            .collect();
        for view in &spare {
            view.detach();
        }
        let mut lost_panes = Vec::new();
        if !snapshot.pinned.is_empty() {
            for tab in &self.tab_contents() {
                for pane in &snapshot.pinned {
                    if let Some(view) = tab.take_pane(*pane) {
                        lost_panes.push(tab.tab());
                        spare.push(view);
                    }
                }
            }
        }
        group.sync(active, nodes, true, &mut spare);
        let views = self.views_for(&all);
        // A tab that moved to another space: its page closes, and the page in the view of
        // its new space gets its pane views. The view of a space that closed has such a
        // page too, when the only tab of the space moved; that view goes below.
        // A tab that became a split of another tab is gone, but its panes are not.
        let moved = |page: &adw::TabPage| {
            let tab = tab_of(page);
            let content = page.child().downcast::<TabContent>().ok();
            let panes: Vec<PaneId> = content
                .iter()
                .flat_map(TabContent::terminals)
                .filter_map(|terminal| terminal.pane())
                .collect();
            all.spaces.iter().flat_map(|s| &s.tabs).any(|t| {
                Some(t.id) == tab
                    || t.nodes.iter().any(
                        |n| matches!(n.kind, LayoutNodeKind::Pane(pane) if panes.contains(&pane)),
                    )
            })
        };
        let closed: Vec<adw::TabView> = imp
            .views
            .borrow()
            .iter()
            .filter(|v| !views.contains(&v.view))
            .map(|v| v.view.clone())
            .collect();
        for page in closed.iter().flat_map(pages_of) {
            if moved(&page) {
                take_pane_views(&page, &mut spare);
            }
        }
        for (view, space) in views.iter().zip(&all.spaces) {
            for page in pages_of(view) {
                if space.tabs.iter().any(|t| Some(t.id) == tab_of(&page)) {
                    continue;
                }
                if moved(&page) {
                    take_pane_views(&page, &mut spare);
                }
                view.close_page(&page);
            }
        }
        for (view, space) in views.iter().zip(&all.spaces) {
            // The tab that moved goes first: the loop below would move each tab that it
            // passed instead, and the tab bar scrolls only to a selected tab that moves.
            let pages = pages_of(view);
            let mut by_tab: HashMap<TabId, adw::TabPage> = HashMap::with_capacity(pages.len());
            for page in &pages {
                if let Some(id) = tab_of(page) {
                    by_tab.insert(id, page.clone());
                }
            }
            let positions: Option<Vec<usize>> = space
                .tabs
                .iter()
                .map(|t| pages.iter().position(|p| tab_of(p) == Some(t.id)))
                .collect();
            if let Some(positions) = positions.filter(|p| p.len() == pages.len())
                && let Some(index) = moved_tab(&positions, space.active_tab)
            {
                view.reorder_page(&pages[positions[index]], index as i32);
                if index == space.active_tab {
                    self.sidebar().follow_selected_agent();
                }
            }
            for (index, tab) in space.tabs.iter().enumerate() {
                let page = match by_tab.get(&tab.id) {
                    Some(page) => page.clone(),
                    None => {
                        let page = view.insert(&TabContent::new(tab.id), index as i32);
                        by_tab.insert(tab.id, page.clone());
                        page
                    }
                };
                if view.page_position(&page) != index as i32 {
                    view.reorder_page(&page, index as i32);
                }
                let title = page_title(&tab.title, tab.favorite);
                if page.title().as_str() != title {
                    page.set_title(&title);
                }
                // A tab that gained or lost panes shows the status of the ones it has now.
                if let Ok(content) = page.child().downcast::<TabContent>() {
                    let (own, _) = subtrees(tab, &snapshot.pinned);
                    if content.sync(tab, own, !snapshot.pinned.is_empty(), &mut spare)
                        || lost_panes.contains(&Some(tab.id))
                    {
                        self.refresh_page_status(&page);
                    }
                }
            }
            if let Some(page) = space
                .tabs
                .get(space.active_tab)
                .and_then(|t| by_tab.get(&t.id))
                && view.selected_page().as_ref() != Some(page)
            {
                view.set_selected_page(page);
            }
        }
        if let Some(view) = views.get(all.active_space) {
            self.show_view(view);
        }
        // The views of the spaces that closed.
        let gone: Vec<adw::TabView> = {
            let mut list = imp.views.borrow_mut();
            let (keep, gone) = list.drain(..).partition(|v| views.contains(&v.view));
            *list = keep;
            gone.into_iter().map(|v: SpaceView| v.view).collect()
        };
        let overview_view = imp.overview.get().and_then(adw::TabOverview::view);
        for view in gone {
            if overview_view.as_ref() == Some(&view) {
                // The overview closes and still has this view: libadwaita aborts when the
                // view is not inside it, and its close animation shows a page. The pages
                // stay without their pane views until the overview lets the view go.
                for content in pages_of(&view)
                    .iter()
                    .filter_map(|p| p.child().downcast::<TabContent>().ok())
                {
                    for pane in content.terminals().iter().filter_map(TerminalWidget::pane) {
                        if let Some(pane_view) = content.take_pane(pane) {
                            pane_view.detach();
                        }
                    }
                }
                imp.retired_views.borrow_mut().push(view);
                continue;
            }
            for page in pages_of(&view) {
                view.close_page(&page);
            }
            imp.view_stack.get().expect("built").remove(&view);
        }
        imp.syncing.set(false);
        if self.title().as_deref() != Some(active.title.as_str()) {
            self.set_title(Some(&active.title));
        }
        self.sync_toggles();
        self.refresh_sidebar();
        // The searched pane closed: the find panel closes too. It moved between a tab and the
        // pinned place: the panel goes with it.
        if let Some(pane) = imp.find_pane.get() {
            match self.content_of(pane) {
                Some(content) if content.find_pane() != Some(pane) => {
                    let panel = imp.find_panel.get().expect("built");
                    content.set_find_panel(Some((pane, panel.upcast_ref())));
                }
                Some(_) => {}
                None => self.close_find(),
            }
        }
        // Focus once new pane views are mapped; keep it in the find panel, composer, or read view.
        glib::idle_add_local_once(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move || {
                if !win.find_has_focus() && !win.composer_has_focus() && !win.read_has_focus() {
                    win.focus_terminal();
                }
            }
        ));
    }

    /// Check marks and sensitivity of the toggle menu items (`menus::TOGGLES`), from the
    /// core's state for the focused pane.
    fn sync_toggles(&self) {
        let Some(pane) = self.focused_pane() else {
            return;
        };
        let states: Vec<(bool, bool)> = with_ws(|ws| {
            menus::TOGGLES
                .iter()
                .map(|id| {
                    let action: Action = id.parse().expect("toggles are core action ids");
                    let info = ws.action_info(action, pane);
                    (info.enabled, info.checked)
                })
                .collect()
        });
        for (id, (enabled, checked)) in menus::TOGGLES.iter().zip(states) {
            if let Some(action) = self
                .lookup_action(&menus::toggle_action(id))
                .and_downcast::<gio::SimpleAction>()
            {
                action.set_enabled(enabled);
                action.set_state(&checked.to_variant());
            }
        }
    }

    /// Resolves `pane`'s `TabContent` and enclosing `AdwTabPage` (if not pinned) in O(1)
    /// via GTK ancestor lookup instead of scanning every tab page.
    fn content_and_page_of(&self, pane: PaneId) -> Option<(TabContent, Option<adw::TabPage>)> {
        let term = PyTTYApplication::get()?.terminal(pane)?;
        if term.root().and_downcast::<Self>().as_ref() != Some(self) {
            return None;
        }
        let content = term
            .ancestor(TabContent::static_type())
            .and_downcast::<TabContent>()?;
        let page = content
            .tab()
            .and_then(|_| content.ancestor(adw::TabView::static_type()))
            .and_downcast::<adw::TabView>()
            .map(|view| view.page(&content));
        Some((content, page))
    }

    /// Updates `pane`'s title bar, its tab page title, and (if active) the window title
    /// without scanning all tabs or panes.
    pub fn sync_pane_title(&self, pane: PaneId) {
        let Some((content, page)) = self.content_and_page_of(pane) else {
            return;
        };
        content.refresh_title(pane);
        let Some(tab_id) = content.tab() else {
            return;
        };
        let tab_info = self.id().and_then(|id| {
            with_ws(|ws| {
                if let Some(snapshot) = ws.snapshot(id)
                    && let Some(tab) = snapshot.tabs.iter().find(|t| t.id == tab_id)
                {
                    let is_active =
                        snapshot.tabs.get(snapshot.active_tab).map(|t| t.id) == Some(tab_id);
                    return Some((tab.title.clone(), tab.favorite, is_active));
                }
                let spaces = ws.spaces(id)?;
                for space in &spaces.spaces {
                    if let Some(tab) = space.tabs.iter().find(|t| t.id == tab_id) {
                        return Some((tab.title.clone(), tab.favorite, false));
                    }
                }
                None
            })
        });
        if let Some((title, favorite, is_active)) = tab_info {
            let shown = page_title(&title, favorite);
            if let Some(page) = page
                && page.title().as_str() != shown
            {
                page.set_title(&shown);
            }
            if is_active && self.title().as_deref() != Some(title.as_str()) {
                self.set_title(Some(&title));
            }
        }
    }

    /// Tab titles follow the focused pane's terminal title (or a user-set title); pane title
    /// bars show their own pane's.
    pub fn sync_titles(&self) {
        let Some(snapshot) = self.id().and_then(|id| with_ws(|ws| ws.snapshot(id))) else {
            return;
        };
        self.tab_contents()
            .iter()
            .for_each(TabContent::refresh_titles);
        if let Some(group) = self.pinned_split().group() {
            group.refresh_titles();
        }
        let mut by_tab: HashMap<TabId, adw::TabPage> = HashMap::new();
        for page in self.all_pages() {
            if let Some(id) = tab_of(&page) {
                by_tab.insert(id, page);
            }
        }
        for tab in &snapshot.tabs {
            let title = page_title(&tab.title, tab.favorite);
            if let Some(page) = by_tab.get(&tab.id)
                && page.title().as_str() != title
            {
                page.set_title(&title);
            }
        }
        if let Some(active) = snapshot.tabs.get(snapshot.active_tab)
            && self.title().as_deref() != Some(active.title.as_str())
        {
            self.set_title(Some(&active.title));
        }
    }

    /// `pane`'s status changed: its tab shows it. The pinned pane is in no tab (and always
    /// in view), so it marks none. The sidebar shows it at the end of the pump: a status
    /// changes `agent_panes_revision`.
    pub fn refresh_pane_status(&self, pane: PaneId) {
        if let Some((_, Some(page))) = self.content_and_page_of(pane) {
            self.refresh_page_status(&page);
        }
    }

    /// A tab's indicator, from its panes' status (`pane_status`): the most urgent wins.
    /// Blocked and done tabs also ask for attention while not selected.
    fn refresh_page_status(&self, page: &adw::TabPage) {
        let Ok(content) = page.child().downcast::<TabContent>() else {
            return;
        };
        let panes: Vec<PaneId> = content.pane_ids();
        let mark = with_ws(|ws| pane_status::most_urgent(ws, &panes));
        let needs_attention =
            mark.as_ref().is_some_and(StatusMark::needs_attention) && !page.is_selected();
        if !content.update_status_mark(mark.clone(), needs_attention) {
            return;
        }
        page.set_loading(false);
        page.set_indicator_icon(mark.as_ref().map(|m| gio::ThemedIcon::new(m.icon)).as_ref());
        page.set_indicator_tooltip(mark.as_ref().map_or("", |m| m.tooltip.as_str()));
        page.set_needs_attention(needs_attention);
    }

    /// The row at the top: window controls, buttons, and the tabs.
    pub fn top_row(&self) -> &TopRow {
        self.imp().top_row.get().expect("built")
    }

    /// The icon name of the indicator of each tab of the space on screen, `-` for none
    /// (debug scripts).
    pub fn debug_tab_indicators(&self) -> Vec<String> {
        let icon = |page: &adw::TabPage| {
            let icon = page.indicator_icon().and_downcast::<gio::ThemedIcon>();
            icon.and_then(|i| i.names().first().map(ToString::to_string))
        };
        let pages = self.pages();
        pages
            .iter()
            .map(|p| icon(p).unwrap_or_else(|| "-".into()))
            .collect()
    }

    /// Whether the selected tab shows complete in the part of the tab bar that scrolls, and
    /// the left edge and the width of the tab and the width of that part (debug scripts).
    pub fn debug_selected_tab_in_view(&self) -> (bool, String) {
        let tabs = tab_widgets(&self.top_row().tab_bar, self);
        let Some(tab) = tabs
            .iter()
            .find(|t| t.state_flags().contains(gtk::StateFlags::SELECTED))
        else {
            return (false, "the selected tab is out of view".into());
        };
        let mut parent = tab.parent();
        while let Some(widget) = parent {
            if widget.type_().name() == "AdwTabBox" {
                let Some(bounds) = tab.compute_bounds(&widget) else {
                    break;
                };
                let (x, width, all) = (bounds.x(), bounds.width(), widget.width() as f32);
                let shows = x >= 0.0 && x + width <= all;
                return (shows, format!("x={x} width={width} of {all}"));
            }
            parent = widget.parent();
        }
        (false, "no tab box".into())
    }

    /// The point of `widget` at the fractions `fx`, `fy` of its size, in the coordinates of
    /// the surface of this window (debug scripts that move the pointer with xdotool).
    pub fn debug_surface_point(
        &self,
        widget: &gtk::Widget,
        fx: f32,
        fy: f32,
    ) -> Option<(f64, f64)> {
        let bounds = widget.compute_bounds(self)?;
        let (sx, sy) = self.native()?.surface_transform();
        let x = f64::from(bounds.x() + bounds.width() * fx) + sx;
        let y = f64::from(bounds.y() + bounds.height() * fy) + sy;
        Some((x, y))
    }

    /// The tab `number` (from 1) of the tab bar as it shows, from left to right (debug
    /// scripts).
    pub fn debug_tab_widget(&self, number: usize) -> Option<gtk::Widget> {
        tab_widgets(&self.top_row().tab_bar, self)
            .into_iter()
            .nth(number.checked_sub(1)?)
    }

    /// The X window id of this window and the number (from 1) of its selected tab (debug
    /// scripts that use xdotool).
    pub fn debug_x11(&self) -> Option<(u64, usize)> {
        let xid = self.surface().and_downcast::<gdk4_x11::X11Surface>()?.xid();
        let view = self.tab_view();
        let selected = view.selected_page().map(|page| view.page_position(&page))?;
        Some((xid, usize::try_from(selected).ok()? + 1))
    }

    /// Prepares the tab context menu for tab `number` (from 1) of the space on screen, as a
    /// right click on it does, and with `item` runs the item of "Move to Space" with this
    /// label, or with `split right|below <n>` item `n` of "Move to Split" (debug
    /// scripts). `false` when there is no such tab or enabled item.
    pub fn debug_tab_menu(&self, number: usize, item: Option<&str>) -> bool {
        let Some(page) = number
            .checked_sub(1)
            .and_then(|i| self.pages().into_iter().nth(i))
        else {
            return false;
        };
        self.fill_move_to_space(&page);
        self.imp().menu_page.replace(Some(page));
        let done = match item {
            Some(label) => {
                let imp = self.imp();
                let words: Vec<&str> = label.split(' ').collect();
                if let ["split", side @ ("right" | "below"), item] = words[..] {
                    let menu = imp.move_to_split.get_or_init(gio::Menu::new);
                    let tabs = menu.item_link(i32::from(side == "below"), gio::MENU_LINK_SUBMENU);
                    let target = tabs.zip(item.parse::<i32>().ok()).and_then(|(tabs, item)| {
                        tabs.item_attribute_value(item - 1, gio::MENU_ATTRIBUTE_TARGET, None)
                    });
                    target.is_some_and(|target| {
                        let action = format!("win.{}", menus::TAB_TO_SPLIT);
                        WidgetExt::activate_action(self, &action, Some(&target)).is_ok()
                    })
                } else {
                    let menu = imp.move_to_space.get_or_init(gio::Menu::new);
                    super::sidebar::activate_item(self, menu.upcast_ref(), label)
                }
            }
            None => true,
        };
        self.imp().menu_page.replace(None);
        done
    }

    /// The items of "Move to Space" of the tab context menu, as the last open filled them:
    /// a dimmed item in brackets (debug scripts).
    pub fn debug_move_to_space_items(&self) -> Vec<String> {
        let menu = self.imp().move_to_space.get_or_init(gio::Menu::new);
        super::sidebar::item_labels(self, menu.upcast_ref())
    }

    /// The tabs of each space as the tab views show them, `|` between the spaces, and
    /// `same as the core` when the core has the same tabs in the same order (debug scripts).
    pub fn debug_views(&self) -> String {
        let Some(all) = self.id().and_then(|id| with_ws(|ws| ws.spaces(id))) else {
            return "no window".to_owned();
        };
        let views = self.imp().views.borrow();
        let shown: Vec<Vec<Option<TabId>>> = all
            .spaces
            .iter()
            .map(|space| {
                let view = views.iter().find(|v| v.space == Some(space.id));
                view.map(|v| pages_of(&v.view).iter().map(tab_of).collect())
                    .unwrap_or_default()
            })
            .collect();
        let core: Vec<Vec<Option<TabId>>> = all
            .spaces
            .iter()
            .map(|space| space.tabs.iter().map(|t| Some(t.id)).collect())
            .collect();
        let counts: Vec<String> = shown.iter().map(|tabs| tabs.len().to_string()).collect();
        let order = if shown == core && views.len() == all.spaces.len() {
            "same as the core"
        } else {
            "not as the core"
        };
        format!("{} tabs, {order}", counts.join("|"))
    }

    /// The tab overview (debug scripts).
    pub fn debug_overview(&self) -> adw::TabOverview {
        self.imp().overview.get().expect("built").clone()
    }

    /// The sidebar with the list of the spaces and the agents list.
    pub fn sidebar(&self) -> &Sidebar {
        self.imp().sidebar.get().expect("built")
    }

    /// Shows or hides the sidebar, and reads its rows again when the spaces or the agent
    /// panes changed.
    pub fn refresh_sidebar(&self) {
        if let Some(id) = self.id() {
            self.sidebar().refresh(id);
        }
        self.sync_reading();
    }

    /// Shows the config problem banner (`ProblemBanner::of` the problems); `None` hides it.
    pub fn show_problems(&self, banner: Option<ProblemBanner>) {
        self.imp().banner.get().expect("built").show(banner);
    }

    /// The config problem banner (for scripted checks).
    pub fn banner(&self) -> Option<Rc<ConfigBanner>> {
        self.imp().banner.get().cloned()
    }

    /// The text of the config problem banner while it shows (for scripted checks).
    pub fn banner_text(&self) -> Option<String> {
        self.imp().banner.get()?.text()
    }

    /// Shows the notice of a newer installed build (`None` hides it), with its second line
    /// when `recommend`, and the reminder to log out when `reminder`.
    pub fn show_notice_rows(
        &self,
        notice: Option<&pytty_core::update::UpdateNotice>,
        recommend: bool,
        reminder: bool,
    ) {
        if let Some(rows) = self.imp().notice_rows.get() {
            rows.show(notice, recommend, reminder);
        }
    }

    /// The notice and the reminder (for scripted checks).
    pub fn notice_rows(&self) -> Option<Rc<NoticeRows>> {
        self.imp().notice_rows.get().cloned()
    }

    /// The top nodes of the banner rows that show: the config problem banner, the notice
    /// and the reminder. They take rows from the terminals while they show, so the size of
    /// the hotkey window does not count them.
    pub fn shown_banners(&self) -> Vec<gtk::Widget> {
        let imp = self.imp();
        let banner = imp.banner.get().filter(|banner| banner.is_revealed());
        let rows = imp.notice_rows.get().map(|rows| rows.shown_roots());
        banner
            .map(|banner| banner.root.clone())
            .into_iter()
            .chain(rows.into_iter().flatten().cloned())
            .collect()
    }

    /// The menus with the items of the moment: Relaunch to Update while a newer build
    /// waits, the shortcuts of the config.
    pub fn update_menus(&self) {
        self.top_row()
            .menu_button
            .set_menu_model(Some(&menus::primary()));
        if self.menu_bar().is_some() {
            self.set_menu_bar_model();
        }
    }

    /// `window.opacity` below 1 needs a transparent window background behind the panes.
    fn apply_opacity(&self) {
        if with_ws(|ws| ws.config().window.opacity) < 1.0 {
            self.add_css_class("pytty-translucent");
        } else {
            self.remove_css_class("pytty-translucent");
        }
    }

    /// `window.tab_bar_buttons`: show or hide Show Spaces, New Space and New Tab.
    fn apply_tab_bar_buttons(&self) {
        self.top_row()
            .set_buttons_visible(with_ws(|ws| ws.config().window.tab_bar_buttons));
    }

    /// Config reloaded: menus show the new shortcuts, terminals pick up fonts and padding.
    pub fn config_changed(&self) {
        self.apply_opacity();
        self.apply_tab_bar_buttons();
        self.update_menus();
        self.apply_menu_bar();
        for view in self.views() {
            view.set_menu_model(Some(&self.tab_menu()));
        }
        self.terminals()
            .iter()
            .for_each(TerminalWidget::config_changed);
    }

    /// The find action in `pane`: the find panel shows over the pane's top right corner,
    /// with the focus in its field and all of the last text selected, so that typing
    /// replaces it. A focus move leaves the panel where it is; the find action in another
    /// pane moves it there, with its text, and the highlights of the pane it leaves go
    /// (ADR 0003). A panel that opens or moves searches its pane again.
    pub fn show_find(&self, pane: PaneId) {
        let imp = self.imp();
        let previous = imp.find_pane.replace(Some(pane));
        let panel = imp.find_panel.get().expect("built");
        if let Some(content) = self.content_of(pane) {
            content.set_find_panel(Some((pane, panel.upcast_ref())));
        }
        let entry = imp.find_entry.get().expect("built");
        entry.grab_focus();
        entry.select_region(0, -1);
        if previous != Some(pane) {
            if let Some(old) = previous {
                let _ = with_ws(|ws| ws.search_query(old, &SearchQuery::default()));
            }
            panel.set_see_through(false);
            self.search();
        }
    }

    /// Escape or the close button: the find panel goes, the search of its pane ends and the
    /// focus goes back to the terminal. The field keeps its text for the next find.
    pub fn close_find(&self) {
        let imp = self.imp();
        let Some(pane) = imp.find_pane.take() else {
            return;
        };
        let panel = imp.find_panel.get().expect("built");
        if let Some(tab) = panel.parent().and_downcast::<TabContent>() {
            tab.set_find_panel(None);
        }
        panel.set_see_through(false);
        let _ = with_ws(|ws| ws.search_query(pane, &SearchQuery::default()));
        self.set_find_label("", false);
        self.focus_terminal();
    }

    fn composer_of(&self, pane: PaneId) -> Option<Rc<crate::ui::composer::ComposerBar>> {
        self.pinned_split()
            .group()
            .and_then(|group| group.composer(pane))
            .or_else(|| self.tab_contents().iter().find_map(|t| t.composer(pane)))
    }

    fn all_composers(&self) -> Vec<Rc<crate::ui::composer::ComposerBar>> {
        let mut out = self
            .pinned_split()
            .group()
            .map(|g| g.all_composers())
            .unwrap_or_default();
        for tab in self.tab_contents() {
            out.extend(tab.all_composers());
        }
        out
    }

    fn sync_composer_for(&self, pane: PaneId) {
        if let Some(group) = self.pinned_split().group() {
            group.sync_composer(pane);
        }
        for tab in self.tab_contents() {
            tab.sync_composer(pane);
        }
    }

    /// Toggle or focus the docked bottom composer inside `pane`.
    pub fn toggle_composer(&self, pane: PaneId) {
        let open = with_ws(|ws| ws.composer_open(pane));
        let pane_focused = self.composer_of(pane).is_some_and(|c| {
            c.is_visible()
                && gtk::prelude::GtkWindowExt::focus(self).is_some_and(|f| c.contains(&f))
        });
        if !open {
            with_ws(|ws| ws.set_composer_open(pane, true));
            self.sync_composer_for(pane);
            self.sync_toggles();
            if let Some(bar) = self.composer_of(pane) {
                bar.grab_focus();
            }
        } else if !pane_focused
            && gtk::prelude::GtkWindowExt::focus(self).is_some_and(|f| f.is::<TerminalWidget>())
        {
            self.sync_composer_for(pane);
            if let Some(bar) = self.composer_of(pane) {
                bar.grab_focus();
            }
        } else {
            self.close_composer_for(pane);
        }
    }

    /// Close `pane`'s docked composer while keeping its draft, and focus the terminal.
    pub fn close_composer_for(&self, pane: PaneId) {
        with_ws(|ws| ws.set_composer_open(pane, false));
        self.sync_composer_for(pane);
        self.sync_toggles();
        self.focus_terminal();
    }

    /// Send or paste `pane`'s composer text into `pane`, clear its draft, and close it.
    pub fn send_composer_for(&self, pane: PaneId, submit: bool) {
        let Some(bar) = self.composer_of(pane) else {
            return;
        };
        let text = bar.text();
        if text.is_empty() {
            return;
        }
        if let Err(err) = with_ws(|ws| ws.send_composer(pane, &text, submit)) {
            glib::g_warning!("pytty", "composer send: {err}");
        }
        self.sync_composer_for(pane);
        self.sync_toggles();
        self.focus_terminal();
    }

    pub fn send_composer(&self, submit: bool) {
        if let Some(pane) = self.focused_pane() {
            self.send_composer_for(pane, submit);
        }
    }

    /// Sync every pane's docked composer visibility and draft text with the core.
    pub fn sync_composer(&self) {
        if let Some(group) = self.pinned_split().group() {
            group.sync_composers();
        }
        for tab in self.tab_contents() {
            tab.sync_composers();
        }
    }

    /// True while keyboard focus is inside any pane's docked composer bar.
    pub fn composer_has_focus(&self) -> bool {
        gtk::prelude::GtkWindowExt::focus(self).is_some_and(|focus| {
            self.all_composers()
                .iter()
                .any(|bar| bar.is_visible() && bar.contains(&focus))
        })
    }

    fn all_read_views(&self) -> Vec<Rc<super::read_view::ReadView>> {
        let mut out = Vec::new();
        if let Some(group) = self.pinned_split().group() {
            out.extend(group.all_read_views());
        }
        for tab in self.tab_contents() {
            out.extend(tab.all_read_views());
        }
        out
    }

    pub fn read_has_focus(&self) -> bool {
        gtk::prelude::GtkWindowExt::focus(self).is_some_and(|focus| {
            self.all_read_views()
                .iter()
                .any(|view| view.root.is_visible() && view.contains(&focus))
        })
    }

    pub fn is_reading(&self, pane: PaneId) -> bool {
        self.content_of(pane).is_some_and(|c| c.is_reading(pane))
    }

    pub fn notify_read_screen(&self, pane: PaneId) {
        super::read_view::notify_screen(pane);
    }

    fn reading_key(pane: PaneId) -> String {
        with_ws(|ws| {
            ws.session(pane)
                .and_then(pytty_core::Session::tyttyy_identity)
                .map(|(host, id)| format!("{host}/{id}"))
                .unwrap_or_else(|| format!("pane-{}", pane.get()))
        })
    }

    fn readable_agent(pane: PaneId) -> Option<pytty_read::Agent> {
        with_ws(|ws| pytty_read::Agent::named(&ws.agent_pane(pane)?.name))
    }

    pub fn toggle_reading(&self) {
        let Some(pane) = self.focused_pane() else {
            return;
        };
        if Self::readable_agent(pane).is_none() {
            return;
        }
        let key = Self::reading_key(pane);
        let next = !self
            .imp()
            .reading_choices
            .borrow()
            .get(&key)
            .copied()
            .unwrap_or(false);
        self.set_reading_for(pane, next);
    }

    pub fn set_reading_for(&self, pane: PaneId, enabled: bool) {
        let key = Self::reading_key(pane);
        let imp = self.imp();
        imp.reading_choices.borrow_mut().insert(key, enabled);
        imp.reading_choices_version
            .set(imp.reading_choices_version.get().wrapping_add(1));
        self.sync_reading();
        self.focus_terminal();
    }

    pub fn sync_reading(&self) {
        let focused = self.focused_pane();
        let agent_rev = with_ws(|ws| ws.agent_panes_revision());
        let choices_ver = self.imp().reading_choices_version.get();
        let sync_key = (focused, agent_rev, choices_ver);
        if self.imp().last_reading_sync.get() == Some(sync_key) {
            return;
        }
        self.imp().last_reading_sync.set(Some(sync_key));

        let focused_agent = focused.and_then(Self::readable_agent);
        if focused_agent.is_some() {
            super::read_view::schedule_prewarm();
        }
        let top_row = self.top_row();
        if let Some(pane) = focused
            && focused_agent.is_some()
            && !top_row.is_only_tabs()
        {
            let key = Self::reading_key(pane);
            let active = self
                .imp()
                .reading_choices
                .borrow()
                .get(&key)
                .copied()
                .unwrap_or(false);
            top_row.read_button.set_visible(true);
            top_row.read_button.set_active(active);
        } else {
            top_row.read_button.set_visible(false);
            top_row.read_button.set_active(false);
        }

        if self.imp().reading_choices.borrow().is_empty() && !super::read_view::has_open_views() {
            return;
        }
        let choices = self.imp().reading_choices.borrow().clone();
        let mut contents = self.tab_contents();
        if let Some(group) = self.pinned_split().group() {
            contents.push(group.clone());
        }
        for content in contents {
            for pane in content.pane_ids() {
                let agent = Self::readable_agent(pane);
                let wanted = agent.filter(|_| {
                    let key = Self::reading_key(pane);
                    choices.get(&key).copied().unwrap_or(false)
                });
                content.set_reading(pane, wanted);
            }
        }
    }

    /// The docked composer widget of the focused pane (debug scripts).
    pub fn debug_composer(&self) -> Option<Rc<crate::ui::composer::ComposerBar>> {
        self.focused_pane().and_then(|pane| self.composer_of(pane))
    }

    /// The find panel while it is open, and the pane that it searches (debug scripts).
    pub fn find_panel(&self) -> Option<(PaneId, FindPanel)> {
        let imp = self.imp();
        Some((imp.find_pane.get()?, imp.find_panel.get()?.clone()))
    }

    /// The keyboard focus is in the find panel.
    fn find_has_focus(&self) -> bool {
        let panel = self.imp().find_panel.get().expect("built");
        gtk::prelude::GtkWindowExt::focus(self).is_some_and(|focus| focus.is_ancestor(panel))
    }

    pub fn update_find(&self, status: &SearchStatus) {
        let label = match (status.total_matches, status.selected) {
            (0, _) => "No matches".to_owned(),
            (total, Some(selected)) => format!(
                "{} of {total}{}",
                selected + 1,
                if status.truncated { "+" } else { "" }
            ),
            (total, None) => format!("{total} matches"),
        };
        self.set_find_label(&label, false);
    }

    /// A pane rendered a new frame: refresh the match count while it is being searched, and
    /// make the find panel translucent while the selected match is under it.
    pub fn pane_rendered(&self, pane: PaneId, session: &pytty_core::Session) {
        let imp = self.imp();
        if imp.find_pane.get() != Some(pane) {
            return;
        }
        if session.search_active()
            && let Ok(status) = session.search_status()
        {
            self.update_find(&status);
        }
        imp.find_panel
            .get()
            .expect("built")
            .set_see_through(session.search_match_covered());
    }

    /// Fills the find panel as a user would (debug scripts).
    pub fn find_text(&self, pattern: &str, regex: bool) {
        let imp = self.imp();
        if imp.find_pane.get().is_none()
            && let Some(pane) = self.focused_pane()
        {
            self.show_find(pane);
        }
        imp.find_regex.get().expect("built").set_active(regex);
        imp.find_entry.get().expect("built").set_text(pattern);
        self.search();
    }

    fn set_find_label(&self, text: &str, error: bool) {
        let label = self.imp().find_status.get().expect("built");
        label.set_label(text);
        // The panel is narrow: an error message shows in full as a tooltip.
        label.set_tooltip_text(error.then_some(text));
        if error {
            label.add_css_class("error");
        } else {
            label.remove_css_class("error");
        }
    }

    /// Runs the find panel's query (pattern, regex and case toggles) on the searched pane.
    fn search(&self) {
        let imp = self.imp();
        let Some(pane) = imp.find_pane.get() else {
            return;
        };
        let query = SearchQuery {
            pattern: imp.find_entry.get().expect("built").text().into(),
            regex: imp.find_regex.get().expect("built").is_active(),
            case: if imp.find_case.get().expect("built").is_active() {
                SearchCase::Sensitive
            } else {
                SearchCase::Smart
            },
        };
        match with_ws(|ws| ws.search_query(pane, &query)) {
            Ok(status) if !query.pattern.is_empty() => self.update_find(&status),
            Ok(_) => self.set_find_label("", false),
            // Invalid regex: say why; the previous search stays highlighted.
            Err(err) => self.set_find_label(&err.to_string(), true),
        }
    }

    fn build_ui(&self) {
        let imp = self.imp();
        // A tab view for each space; the first one gets its space at the first sync.
        let view_stack = gtk::Stack::new();
        imp.view_stack.set(view_stack.clone()).expect("once");
        let tab_view = self.new_view();
        imp.views.borrow_mut().push(SpaceView {
            space: None,
            view: tab_view.clone(),
        });
        imp.active_view.replace(Some(tab_view.clone()));

        let top_row = TopRow::new(&tab_view);
        let banner = self.build_banner();
        let notice_rows = self.build_notice_rows();
        // Not a bar: the tab of the searched pane shows it over that pane (ADR 0003).
        self.build_find_panel();
        let toasts = adw::ToastOverlay::new();
        let tab_overlay = gtk::Overlay::builder().child(&view_stack).build();
        let swipe_overlay = SwipeOverlay::new();
        tab_overlay.add_overlay(&swipe_overlay);
        let pinned = PinnedSplit::new(&tab_overlay);
        self.watch_tab_swipes(&pinned);
        let popup_layer = gtk::Overlay::builder().child(&pinned).build();
        popup_layer.connect_get_child_position(insert_path::position);
        // In the terminal area, so it shows also without the top row (one tab, hotkey window).
        let prefix_indicator = gtk::Label::builder()
            .halign(gtk::Align::End)
            .valign(gtk::Align::Start)
            .margin_top(8)
            .margin_end(8)
            .can_target(false)
            .visible(false)
            .css_classes(["osd", "pytty-prefix-indicator"])
            .build();
        popup_layer.add_overlay(&prefix_indicator);
        imp.prefix_indicator.set(prefix_indicator).expect("once");
        toasts.set_child(Some(&popup_layer));
        // The sidebar is next to the panes, under the top row: the prefix indicator and the
        // toasts stay in the terminal area.
        let sidebar = Sidebar::new(&toasts);

        let toolbar = adw::ToolbarView::builder()
            .css_classes(["pytty-bars"])
            .build();
        // The row of the menu bar with `window.menu_bar = "always"`.
        let menu_slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
        toolbar.add_top_bar(&menu_slot);
        toolbar.add_top_bar(&top_row.root);
        toolbar.add_top_bar(&banner.root);
        for row in notice_rows.roots() {
            toolbar.add_top_bar(row);
        }
        toolbar.set_content(Some(&sidebar.body));
        let content = gtk::Overlay::builder().child(&toolbar).build();
        let menu_bar = MenuBar::new(&content, &menu_slot, top_row.root.upcast_ref());
        top_row.menu_button.set_create_popup_func(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |_| win.sync_toggles()
        ));
        top_row.read_button.connect_clicked(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |_| win.toggle_reading()
        ));

        let overview = adw::TabOverview::builder()
            .view(&tab_view)
            .child(&content)
            .enable_new_tab(true)
            .build();
        overview.connect_create_tab(glib::clone!(
            #[weak(rename_to = win)]
            self,
            #[upgrade_or_panic]
            move |_| {
                win.perform("new_tab", win.focused_pane());
                win.tab_view()
                    .selected_page()
                    .expect("the core selected the new tab")
            }
        ));
        self.set_content(Some(&overview));
        self.track_tab_drags(&overview, &top_row.tab_bar);
        self.setup_single_tab_drag(&top_row.tab_bar, &view_stack);
        self.setup_tab_drop(&view_stack);
        Self::show_selected_tab(&top_row.tab_bar);

        // Shortcuts while focus is outside a terminal (buttons and tabs of the top row, text
        // fields). A text field keeps the keys that are no shortcut: a key there must not
        // start a key sequence, because the field takes the keys that would end its wait.
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = win)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |ctl, _, _, _| {
                let (Some(event), Some(pane)) = (
                    ctl.current_event()
                        .and_then(|e| e.downcast::<gtk::gdk::KeyEvent>().ok()),
                    win.focused_pane(),
                ) else {
                    return glib::Propagation::Proceed;
                };
                let key = keys::key_event(&event, KeyAction::Press);
                let focus = gtk::prelude::GtkWindowExt::focus(&win);
                let in_text_view = focus.as_ref().is_some_and(|f| f.is::<gtk::TextView>());
                let in_text = focus
                    .as_ref()
                    .is_some_and(|f| f.is::<gtk::Editable>() || f.is::<gtk::TextView>());
                let action = with_ws(|ws| ws.lookup_key(&key));
                if in_text_view && action.is_some_and(super::composer::is_editor_action) {
                    return glib::Propagation::Proceed;
                }
                let bound = match in_text {
                    true => action.is_some(),
                    false => with_ws(|ws| ws.key_is_bound_in(pane, &key)),
                };
                if bound && with_ws(|ws| ws.key(pane, &key)).unwrap_or(false) {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
        ));
        self.add_controller(keys);
        keep_held_key_from_fields(self);
        self.watch_alt_taps(self);
        self.handle_f10();

        imp.swipe_overlay.set(swipe_overlay).expect("once");
        imp.pinned.set(pinned).expect("once");
        imp.overview.set(overview).expect("once");
        imp.toasts.set(toasts).expect("once");
        imp.popup_layer.set(popup_layer).expect("once");
        if imp.top_row.set(top_row).is_err()
            || imp.sidebar.set(sidebar).is_err()
            || imp.banner.set(banner).is_err()
            || imp.notice_rows.set(notice_rows).is_err()
            || imp.menu_bar.set(menu_bar).is_err()
        {
            unreachable!("the window builds its bars once");
        }
        self.watch_menu_bar();
        self.set_menu_bar_model();
        self.apply_opacity();
        self.apply_tab_bar_buttons();
    }

    /// The handlers of a tab view: selection, close, reorder, a tab that arrives or leaves,
    /// a tab dragged out, the tab context menu and the end of a tab drag.
    fn connect_view(&self, view: &adw::TabView) {
        view.connect_selected_page_notify(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |view| {
                // The views of hidden spaces change only in a sync.
                if win.imp().active_view.borrow().as_ref() != Some(view) {
                    return;
                }
                if win.imp().tab_swipe.get().is_active() {
                    win.cancel_interactive_swipe();
                }
                if let Some(page) = view.selected_page() {
                    page.set_needs_attention(false);
                }
                let (Some(id), Some(tab)) = (
                    win.id(),
                    view.selected_page()
                        .and_then(|p| p.child().downcast::<TabContent>().ok()),
                ) else {
                    return;
                };
                if !win.imp().syncing.get()
                    && !view.is_transferring_page()
                    && let Some(tab_id) = tab.tab()
                {
                    with_ws(|ws| ws.select_tab(id, tab_id));
                    idle_pump();
                }
            }
        ));
        view.connect_close_page(glib::clone!(
            #[weak(rename_to = win)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |view, page| {
                if win.imp().syncing.get() {
                    view.close_page_finish(page, true);
                } else {
                    // `close_tab` in the core (which asks first when programs still run); the
                    // next sync removes the page.
                    view.close_page_finish(page, false);
                    let pane = page
                        .child()
                        .downcast::<TabContent>()
                        .ok()
                        .and_then(|c| c.focused_pane());
                    glib::idle_add_local_once(glib::clone!(
                        #[weak]
                        win,
                        move || win.perform("close_tab", pane)
                    ));
                }
                glib::Propagation::Stop
            }
        ));
        view.connect_page_reordered(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |_, page, position| win.on_page_reordered(page, position)
        ));
        view.connect_page_attached(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |_, page, position| win.on_page_attached(page, position)
        ));
        // The tab of the searched pane closes or goes to another window: the find panel in
        // it closes.
        view.connect_page_detached(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |_, page, _| {
                let content = page.child().downcast::<TabContent>().ok();
                if content.and_then(|c| c.find_pane()).is_some() {
                    win.close_find();
                }
            }
        ));
        view.connect_create_window(glib::clone!(
            #[weak(rename_to = win)]
            self,
            #[upgrade_or]
            None,
            move |view| {
                let app = win.application().and_downcast::<PyTTYApplication>()?;
                if let Some(drop) = app.space_drop() {
                    return Some(drop_view(&app, view, drop));
                }
                if view.n_pages() == 0 && win.views().len() <= 1 && win.pinned_panes().is_empty() {
                    return None;
                }
                let target = PyTTYWindow::new_pending(&app);
                target.present_for_tab();
                Some(target.tab_view())
            }
        ));
        view.connect_setup_menu(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |_, page| {
                if let Some(page) = page {
                    win.fill_move_to_space(page);
                }
                if let Some(action) = win
                    .lookup_action("tab-move-new")
                    .and_downcast::<gio::SimpleAction>()
                {
                    action.set_enabled(win.can_move_tab_to_new_window());
                }
                win.imp().menu_page.replace(page.cloned());
            }
        ));

        view.connect_is_transferring_page_notify(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |view| {
                if view.is_transferring_page() {
                    win.set_tab_dragging(true);
                    // A drop on a space row of an earlier drag that did not land.
                    if let Some(app) = PyTTYApplication::get()
                        && !app.space_drop().is_some_and(|drop| drop.transfer)
                    {
                        app.set_space_drop(None);
                    }
                    // Reconcile selection and any layout updates once the transfer ends,
                    // including a cancelled drag that leaves no core LayoutChanged event.
                    win.imp().sync_deferred.set(true);
                } else {
                    win.finish_tab_gesture();
                    if win.imp().sync_deferred.get() {
                        glib::idle_add_local_once(glib::clone!(
                            #[weak]
                            win,
                            move || {
                                if win.imp().sync_deferred.get() && !win.transferring_page() {
                                    win.sync();
                                }
                            }
                        ));
                    }
                }
            }
        ));
    }

    /// The menu bar; the hotkey window has none. It has no window controls, title or main
    /// menu either: only its tabs.
    fn menu_bar(&self) -> Option<&MenuBar> {
        if self.hides_on_close() {
            return None;
        }
        self.imp().menu_bar.get()
    }

    /// Builds the menus of the bar from the config. Each menu sets the check marks when it
    /// opens, and when the last one closes the bar is done (`menu_bar_closed`).
    fn set_menu_bar_model(&self) {
        if let Some(bar) = self.imp().menu_bar.get() {
            bar.set_model(menus::menu_bar().upcast_ref());
        }
    }

    /// The menu of the bar: Alt taps in it and in its submenus, the toggles, and the end of
    /// the bar when the menu closes.
    fn watch_menu_bar(&self) {
        let Some(bar) = self.imp().menu_bar.get() else {
            return;
        };
        let menu = bar.menu();
        self.watch_alt_taps(&menu);
        bar.connect_submenu(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |submenu| win.watch_alt_taps(submenu)
        ));
        menu.connect_show(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |_| {
                if let Some(bar) = win.menu_bar() {
                    bar.trace(format_args!("the menu shows"));
                    // A click on a title of the bar in its own row. Not when the window
                    // opens the menu again after a click on the bar: then the focus can be
                    // on a widget that GTK chose when the menu closed.
                    if !bar.keeps_return_focus() {
                        bar.remember_focus(gtk::prelude::GtkWindowExt::focus(&win));
                    }
                }
                win.sync_toggles();
            }
        ));
        menu.connect_closed(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |_| {
                let on_purpose = win.menu_bar().is_some_and(|bar| {
                    bar.trace(format_args!("the menu closes"));
                    bar.take_closing()
                });
                glib::idle_add_local_once(glib::clone!(
                    #[weak]
                    win,
                    move || win.menu_bar_closed(on_purpose)
                ));
            }
        ));
    }

    /// The config or full screen changed: the state of the Menu Bar and colour scheme items,
    /// and the place of the bar.
    pub fn apply_menu_bar(&self) {
        let (mode, dark, light) = with_ws(|ws| {
            let config = ws.config();
            (
                config.window.menu_bar,
                config.theme.dark.clone(),
                config.theme.light.clone(),
            )
        });
        let set_state = |name: &str, state: glib::Variant| {
            if let Some(action) = self.lookup_action(name).and_downcast::<gio::SimpleAction>() {
                action.set_state(&state);
            }
        };
        set_state(
            menus::MENU_BAR_ACTION,
            (mode == MenuBarMode::Always).to_variant(),
        );
        for (appearance, name, _) in menus::SCHEME_ACTIONS {
            let scheme = match appearance {
                Appearance::Dark => &dark,
                Appearance::Light => &light,
            };
            set_state(name, scheme.to_variant());
        }
        let placement = match self.menu_bar() {
            Some(_) => menu_bar::placement(mode, self.is_fullscreen()),
            None => menu_bar::Placement::Overlay,
        };
        if let Some(bar) = self.imp().menu_bar.get() {
            if mode == MenuBarMode::Never && bar.engaged() {
                self.dismiss_menu_bar();
            }
            bar.place(placement);
        }
    }

    /// Switches tabs with a 1:1 finger-following slide on a two-finger horizontal touchpad
    /// swipe over the terminal area. Attached to `PinnedSplit` in the capture phase so the
    /// controller stays mapped across tab switches.
    fn watch_tab_swipes(&self, target: &impl IsA<gtk::Widget>) {
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
        scroll.connect_scroll_begin(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |_| {
                win.begin_touchpad_swipe();
            }
        ));
        scroll.connect_scroll_end(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |_| {
                win.end_interactive_swipe();
            }
        ));
        scroll.connect_scroll(glib::clone!(
            #[weak(rename_to = win)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |ctl, dx, dy| {
                // Only continuous touchpad gestures (two-finger swipe), never mouse wheels.
                if ctl.unit() != gdk::ScrollUnit::Surface {
                    return glib::Propagation::Proceed;
                }
                if !win.tab_swipe_allowed() {
                    return glib::Propagation::Proceed;
                }
                let width = f64::from(win.tab_view().width()).max(1.0);
                let can_switch = win.tab_view().n_pages() > 1;
                let now_us = glib::monotonic_time();
                let mut swipe = win.imp().tab_swipe.get();
                let outcome = swipe.scroll_touchpad(dx, dy, now_us, width, can_switch);
                win.imp().tab_swipe.set(swipe);
                match outcome {
                    tab_swipe::DragOutcome::Pass => glib::Propagation::Proceed,
                    tab_swipe::DragOutcome::Drag { offset_px } => {
                        win.apply_swipe_offset(offset_px);
                        glib::Propagation::Stop
                    }
                }
            }
        ));
        target.add_controller(scroll);
    }

    fn tab_swipe_allowed(&self) -> bool {
        self.visible_dialog().is_none()
            && !insert_path::is_open(self)
            && !self.imp().overview.get().is_some_and(|o| o.is_open())
    }

    fn begin_touchpad_swipe(&self) {
        self.stop_swipe_tick();
        let mut swipe = self.imp().tab_swipe.get();
        let pending_commit = swipe.begin();
        self.imp().tab_swipe.set(swipe);
        if let Some(dir) = pending_commit {
            self.finish_swipe_overlay(Some(dir));
        } else if self
            .imp()
            .swipe_overlay
            .get()
            .is_some_and(SwipeOverlay::has_current)
        {
            self.finish_swipe_overlay(None);
        }
    }

    /// Starts a finger-following horizontal tab swipe from direct touchscreen input.
    pub(crate) fn touch_swipe_start(&self, initial_offset_px: f64) {
        if !self.tab_swipe_allowed() {
            return;
        }
        self.stop_swipe_tick();
        let width = f64::from(self.tab_view().width()).max(1.0);
        let can_switch = self.tab_view().n_pages() > 1;
        let now_us = glib::monotonic_time();
        let mut swipe = self.imp().tab_swipe.get();
        let (pending_commit, offset_px) =
            swipe.begin_direct_drag(initial_offset_px, now_us, width, can_switch);
        self.imp().tab_swipe.set(swipe);
        if let Some(dir) = pending_commit {
            self.finish_swipe_overlay(Some(dir));
        }
        self.apply_swipe_offset(offset_px);
    }

    /// Updates an active direct touchscreen horizontal tab swipe.
    pub(crate) fn touch_swipe_update(&self, delta_px: f64) {
        let width = f64::from(self.tab_view().width()).max(1.0);
        let can_switch = self.tab_view().n_pages() > 1;
        let now_us = glib::monotonic_time();
        let mut swipe = self.imp().tab_swipe.get();
        let offset = swipe.update_direct_drag(delta_px, now_us, width, can_switch);
        self.imp().tab_swipe.set(swipe);
        if let Some(offset_px) = offset {
            self.apply_swipe_offset(offset_px);
        }
    }

    /// Ends a touchscreen or touchpad horizontal swipe and settles to neighbor or snaps back.
    pub(crate) fn touch_swipe_end(&self) {
        self.end_interactive_swipe();
    }

    fn end_interactive_swipe(&self) {
        let width = f64::from(self.tab_view().width()).max(1.0);
        let can_switch = self.tab_view().n_pages() > 1;
        let now_us = glib::monotonic_time();
        let mut swipe = self.imp().tab_swipe.get();
        let should_settle = swipe.end(now_us, width, can_switch);
        self.imp().tab_swipe.set(swipe);
        if !should_settle {
            return;
        }
        self.start_swipe_settle();
    }

    fn apply_swipe_offset(&self, offset_px: f64) {
        let Some(overlay) = self.imp().swipe_overlay.get() else {
            return;
        };
        if !overlay.has_current()
            && let Some(page) = self.tab_view().selected_page()
            && let Some(visual) = self.capture_tab_visual(&page)
        {
            overlay.set_current(visual);
        }
        if self.tab_view().n_pages() > 1 {
            let dir = if offset_px < 0.0 {
                Some(tab_swipe::Direction::Next)
            } else if offset_px > 0.0 {
                Some(tab_swipe::Direction::Previous)
            } else {
                None
            };
            if let Some(dir) = dir
                && !overlay.has_neighbor(dir)
                && let Some(neighbor) = self.neighbor_page(dir)
                && let Some(visual) = self.capture_tab_visual(&neighbor)
            {
                overlay.set_neighbor(dir, visual);
            }
        }
        overlay.set_offset(offset_px);
    }

    fn start_swipe_settle(&self) {
        self.stop_swipe_tick();
        let Some(overlay) = self.imp().swipe_overlay.get() else {
            return;
        };
        let id = overlay.add_tick_callback(glib::clone!(
            #[weak(rename_to = win)]
            self,
            #[upgrade_or]
            glib::ControlFlow::Break,
            move |overlay, _clock| {
                let mut swipe = win.imp().tab_swipe.get();
                let outcome = swipe.tick(glib::monotonic_time());
                win.imp().tab_swipe.set(swipe);
                match outcome {
                    tab_swipe::TickOutcome::Running { offset_px } => {
                        overlay.set_offset(offset_px);
                        glib::ControlFlow::Continue
                    }
                    tab_swipe::TickOutcome::Finished { commit } => {
                        win.imp().swipe_tick.borrow_mut().take();
                        win.finish_swipe_overlay(commit);
                        glib::ControlFlow::Break
                    }
                }
            }
        ));
        self.imp().swipe_tick.replace(Some(id));
    }

    fn stop_swipe_tick(&self) {
        if let Some(id) = self.imp().swipe_tick.borrow_mut().take() {
            id.remove();
        }
    }

    fn cancel_interactive_swipe(&self) {
        self.stop_swipe_tick();
        let mut swipe = self.imp().tab_swipe.get();
        swipe.cancel();
        self.imp().tab_swipe.set(swipe);
        self.finish_swipe_overlay(None);
    }

    fn finish_swipe_overlay(&self, commit: Option<tab_swipe::Direction>) {
        let Some(overlay) = self.imp().swipe_overlay.get() else {
            return;
        };
        let (committed_visual, unused) = overlay.finish(commit);
        if let Some(dir) = commit {
            // Pre-warm the destination tab's panes with the exact rendered textures so the
            // switch lands on frame 0 with zero flicker.
            if let Some(visual) = committed_visual
                && visual.rendered_on_demand
                && let Some(page) = self.neighbor_page(dir)
                && let Ok(content) = page.child().downcast::<TabContent>()
            {
                for pane in visual.panes {
                    if let Some(term) = content.terminal(pane.pane) {
                        term.install_swipe_texture(pane.texture);
                    }
                }
            }
            let action = match dir {
                tab_swipe::Direction::Next => "next_tab",
                tab_swipe::Direction::Previous => "previous_tab",
            };
            self.perform(action, self.focused_pane());
        }
        // Drop unused preview textures first so GTK queues their dmabuf release callbacks,
        // then reclaim spare buffers on any unmapped neighbor panes we previewed.
        let reclaim_panes: Vec<pytty_core::PaneId> = unused
            .iter()
            .filter(|v| v.rendered_on_demand)
            .flat_map(|v| v.panes.iter().map(|p| p.pane))
            .collect();
        drop(unused);
        if !reclaim_panes.is_empty() {
            for term in self.terminals() {
                if let Some(id) = term.pane()
                    && reclaim_panes.contains(&id)
                {
                    term.release_swipe_preview();
                }
            }
        }
    }

    fn neighbor_page(&self, dir: tab_swipe::Direction) -> Option<adw::TabPage> {
        let view = self.tab_view();
        let n = view.n_pages();
        if n <= 1 {
            return None;
        }
        let selected = view.selected_page()?;
        let pos = view.page_position(&selected);
        let target = match dir {
            tab_swipe::Direction::Next => (pos + 1) % n,
            tab_swipe::Direction::Previous => (pos + n - 1) % n,
        };
        Some(view.nth_page(target))
    }

    fn capture_tab_visual(&self, page: &adw::TabPage) -> Option<TabVisual> {
        let content = page.child().downcast::<TabContent>().ok()?;
        let tab_id = content.tab()?;
        let view = self.tab_view();
        let width = view.width();
        let height = view.height();
        if width <= 1 || height <= 1 {
            return None;
        }
        let scale = self
            .native()
            .and_then(|n| n.surface())
            .map_or(1.0, |s| s.scale());
        let area = pytty_core::Rect::new(0.0, 0.0, width as f32, height as f32);
        let rects = with_ws(|ws| ws.tab_rects(tab_id, area, GAP, super::pane::DEFAULT_STRIP))?;
        let mut panes = Vec::with_capacity(rects.panes.len());
        let mut background = gdk::RGBA::new(0.0, 0.0, 0.0, 1.0);
        let mut rendered_on_demand = false;
        for pane_rect in rects.panes {
            if pane_rect.collapsed.is_some() {
                continue;
            }
            let Some(term) = content.terminal(pane_rect.pane) else {
                continue;
            };
            let alloc = allocation(pane_rect.rect, 0.0);
            let bar_h = content
                .pane_bar_height(pane_rect.pane)
                .min(alloc.height() - 1);
            let term_x = alloc.x() as f32;
            let term_y = (alloc.y() + bar_h) as f32;
            let term_w = (alloc.width()).max(1);
            let term_h = (alloc.height() - bar_h).max(1);
            let w_px = (f64::from(term_w) * scale).round().max(1.0) as u32;
            let h_px = (f64::from(term_h) * scale).round().max(1.0) as u32;
            if let Some((texture, bg, dim, on_demand)) = term.swipe_preview(w_px, h_px, scale) {
                background = bg;
                rendered_on_demand |= on_demand;
                panes.push(PaneVisual {
                    pane: pane_rect.pane,
                    rect: gtk::graphene::Rect::new(term_x, term_y, term_w as f32, term_h as f32),
                    texture,
                    dim,
                });
            }
        }
        if panes.is_empty() {
            return None;
        }
        Some(TabVisual {
            background,
            panes,
            rendered_on_demand,
        })
    }

    /// A tap of Alt shows the bar and opens its first menu, or closes it again. The
    /// controllers only watch: every key and click still goes where it went (Alt+f to
    /// readline, Alt+click to the terminal). `widget` is the window, or a menu of the bar: an
    /// open menu grabs the input (`gtk_grab_add`), so the window gets none of it.
    fn watch_alt_taps(&self, widget: &impl IsA<gtk::Widget>) {
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = win)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, state| {
                if let Some(bar) = win.menu_bar().filter(|bar| bar.engaged()) {
                    bar.trace(format_args!("key {key:?} down"));
                }
                win.alt_input(menu_bar::key_pressed(key, state));
                glib::Propagation::Proceed
            }
        ));
        keys.connect_key_released(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |_, key, _, _| {
                if let Some(bar) = win.menu_bar().filter(|bar| bar.engaged()) {
                    bar.trace(format_args!("key {key:?} up"));
                }
                if let Some(input) = menu_bar::key_released(key) {
                    win.alt_input(input);
                }
            }
        ));
        widget.add_controller(keys);
        let pointer = gtk::EventControllerLegacy::new();
        pointer.set_propagation_phase(gtk::PropagationPhase::Capture);
        pointer.connect_event(glib::clone!(
            #[weak(rename_to = win)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, event| {
                if let Some(bar) = win.menu_bar().filter(|bar| bar.engaged())
                    && matches!(
                        event.event_type(),
                        gdk::EventType::ButtonPress | gdk::EventType::ButtonRelease
                    )
                {
                    bar.trace(format_args!(
                        "{:?} at {:?}",
                        event.event_type(),
                        event.position()
                    ));
                }
                if matches!(
                    event.event_type(),
                    gdk::EventType::ButtonPress
                        | gdk::EventType::TouchBegin
                        | gdk::EventType::Scroll
                ) {
                    win.alt_input(menu_bar::Input::Pointer);
                }
                glib::Propagation::Proceed
            }
        ));
        widget.add_controller(pointer);
        // A window manager that moves windows on Alt+drag takes the click: the window only
        // sees the pointer leave.
        let motion = gtk::EventControllerMotion::new();
        motion.connect_leave(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |_| win.alt_input(menu_bar::Input::Pointer)
        ));
        widget.add_controller(motion);
    }

    /// F10 opens the menu bar when it has its own row, else the main menu; with neither on
    /// screen (full screen, the hotkey window) the key goes to the terminal. GTK's own F10
    /// (`handle-menubar-accel`) is off: it opens the one of the two that its focus sort puts
    /// first, and that sort compares the two in the coordinates of their parents.
    fn handle_f10(&self) {
        self.set_handle_menubar_accel(false);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = win)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, state| {
                if !menu_bar::is_f10(key, state) {
                    return glib::Propagation::Proceed;
                }
                let button = win.menu_button();
                let focus = gtk::prelude::GtkWindowExt::focus(&win);
                if win.menu_bar().is_some_and(|bar| {
                    bar.remember_focus(focus);
                    let opened = bar.open_in_row();
                    if !opened {
                        bar.take_return_focus();
                    }
                    opened
                }) {
                    glib::Propagation::Stop
                } else if button.is_mapped() {
                    button.popup();
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
        ));
        self.add_controller(keys);
    }

    fn alt_input(&self, input: menu_bar::Input) {
        let Some(bar) = self.menu_bar() else {
            return;
        };
        if bar.feed(input) {
            if bar.engaged() {
                self.dismiss_menu_bar();
            } else if self.menu_bar_can_open() {
                bar.remember_focus(gtk::prelude::GtkWindowExt::focus(self));
                bar.engage();
            }
        }
    }

    /// A tap does not open the bar when `window.menu_bar = "never"`, or over a dialog, the
    /// Insert Path list or the tab overview: the keys and the focus stay theirs.
    fn menu_bar_can_open(&self) -> bool {
        with_ws(|ws| ws.config().window.menu_bar) != MenuBarMode::Never
            && self.visible_dialog().is_none()
            && !insert_path::is_open(self)
            && !self.imp().overview.get().is_some_and(|o| o.is_open())
    }

    /// Closes the menu bar: its open menu closes, a bar over the top row hides, and the focus
    /// goes back unless the chosen item gave it to something else (the find panel, a dialog).
    fn dismiss_menu_bar(&self) {
        let Some(bar) = self.menu_bar() else {
            return;
        };
        let focus = gtk::prelude::GtkWindowExt::focus(self);
        let in_bar = focus.as_ref().is_none_or(|f| bar.contains(f));
        bar.trace(format_args!(
            "the bar closes, the focus is on {:?}",
            focus.map(|f| f.type_().name())
        ));
        bar.disengage();
        if in_bar {
            self.focus_after_menu_bar();
        } else {
            bar.take_return_focus();
        }
    }

    /// The focus goes back to where it was before the bar opened (the find field), else to
    /// the pane. A terminal gets it through the core, which an item can move (Next Pane).
    fn focus_after_menu_bar(&self) {
        let back = self.menu_bar().and_then(MenuBar::take_return_focus);
        match back.filter(|w| !w.is::<TerminalWidget>()) {
            Some(widget) => {
                widget.grab_focus();
            }
            None => self.focus_terminal(),
        }
    }

    /// The focus is on the bar with no menu open: no key goes to the pane.
    fn focus_in_closed_menu_bar(&self) -> bool {
        self.menu_bar().is_some_and(|bar| {
            !bar.menu_open()
                && gtk::prelude::GtkWindowExt::focus(self).is_some_and(|f| bar.contains(&f))
        })
    }

    /// The menu of the bar closed. GTK closes it at a press outside the menu, also on the
    /// bar: a click on the bar opens a menu again (`MenuBar::reopen_at`). Else the bar is
    /// done, as after a key (`on_purpose`: Escape, an item) or a click elsewhere.
    fn menu_bar_closed(&self, on_purpose: bool) {
        let Some(bar) = self.menu_bar().filter(|bar| !bar.menu_open()) else {
            return;
        };
        if !on_purpose && self.is_active() && self.reopen_menu_bar_at_pointer(bar) {
            return;
        }
        self.dismiss_menu_bar();
    }

    /// Opens a menu of `bar` again when the pointer is on the bar; false when it is not.
    fn reopen_menu_bar_at_pointer(&self, bar: &MenuBar) -> bool {
        let Some(pointer) = WidgetExt::display(self)
            .default_seat()
            .and_then(|seat| seat.pointer())
        else {
            return false;
        };
        let (surface, x, y) = pointer.surface_at_position();
        if surface.is_none() || surface != self.surface() {
            return false;
        }
        let (dx, dy) = self.surface_transform();
        bar.reopen_at(self.upcast_ref(), x - dx, y - dy)
    }

    /// The menu bar (debug scripts).
    pub fn debug_menu_bar(&self) -> Option<&MenuBar> {
        self.imp().menu_bar.get()
    }

    /// Writes one option through the core (ADR 0008); a problem shows as a toast.
    fn set_option(&self, key: &str, value: &str) {
        let result = with_ws(|ws| ws.set_config(key, value.to_owned()));
        if let Some(app) = PyTTYApplication::get() {
            app.pump();
        }
        if let Err(err) = result {
            self.toast(&err.to_string());
        }
    }

    /// The config problem banner; its buttons act for this window.
    fn build_banner(&self) -> Rc<ConfigBanner> {
        let win = self.downgrade();
        let fix = glib::clone!(
            #[strong]
            win,
            move |fix: &ProblemFix| {
                if let Some(win) = win.upgrade() {
                    let parent = win.clone();
                    problems_page::apply_fix(fix, &parent, move |fix| win.fix_config_problem(fix));
                }
            }
        );
        let show_problems = glib::clone!(
            #[strong]
            win,
            move || {
                if let (Some(win), Some(app)) = (win.upgrade(), PyTTYApplication::get()) {
                    preferences::present_problems(&app, Some(&win));
                }
            }
        );
        let open_configuration = move || {
            if let Some(win) = win.upgrade() {
                win.perform("open_config", None);
            }
        };
        ConfigBanner::new(BannerActions {
            fix: Box::new(fix),
            show_problems: Box::new(show_problems),
            open_configuration: Box::new(open_configuration),
        })
    }

    /// The notice of a newer build and the reminder; their buttons act for this window.
    fn build_notice_rows(&self) -> Rc<NoticeRows> {
        let win = self.downgrade();
        let relaunch = glib::clone!(
            #[strong]
            win,
            move || {
                if let Some(win) = win.upgrade() {
                    win.perform("relaunch_to_update", None);
                }
            }
        );
        let show_extension = move || {
            if let (Some(win), Some(app)) = (win.upgrade(), PyTTYApplication::get()) {
                preferences::present_extension(&app, Some(&win));
            }
        };
        NoticeRows::new(RowActions {
            relaunch: Box::new(relaunch),
            dismiss: Box::new(|never_again| {
                if let Some(app) = PyTTYApplication::get() {
                    app.dismiss_update_notice(never_again);
                }
            }),
            show_extension: Box::new(show_extension),
            dismiss_reminder: Box::new(gnome_extension::dismiss_reminder),
        })
    }

    /// Applies `fix` to the config file; a problem shows as a toast. `ConfigReloaded` updates
    /// the banner of every window.
    fn fix_config_problem(&self, fix: &ProblemFix) {
        let result = with_ws(|ws| ws.fix_config_problem(fix));
        if let Some(app) = PyTTYApplication::get() {
            app.pump();
        }
        if let Err(err) = result {
            self.toast(&err.to_string());
        }
    }

    fn build_find_panel(&self) {
        let imp = self.imp();
        let entry = gtk::SearchEntry::builder()
            .placeholder_text("Find in terminal")
            .build();
        // A narrow pane can have a narrow field.
        entry.set_width_chars(4);
        let status = gtk::Label::builder()
            .css_classes(["dim-label", "numeric"])
            .ellipsize(gtk::pango::EllipsizeMode::End)
            // Room for "No matches" before the label goes in a narrow pane.
            .width_chars(10)
            .build();
        let toggle = |label: &str, tooltip: &str| {
            let button = gtk::ToggleButton::builder()
                .label(label)
                .tooltip_text(tooltip)
                .css_classes(["flat", "monospace"])
                .build();
            button.connect_toggled(glib::clone!(
                #[weak(rename_to = win)]
                self,
                move |_| win.search()
            ));
            button
        };
        let regex = toggle(".*", "Regular Expression");
        let case = toggle("Aa", "Match Case");
        // On the searched pane, which need not have the focus.
        let button = |icon: &str, tooltip: &str, id: &'static str| {
            let button = gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tooltip)
                .build();
            button.connect_clicked(glib::clone!(
                #[weak(rename_to = win)]
                self,
                move |_| win.perform(id, win.imp().find_pane.get())
            ));
            button
        };
        let nav = gtk::Box::builder().css_classes(["linked"]).build();
        nav.append(&button("go-up-symbolic", "Find Previous", "find_previous"));
        nav.append(&button("go-down-symbolic", "Find Next", "find_next"));
        let close = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text("Close")
            .css_classes(["flat", "circular"])
            .build();
        close.connect_clicked(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |_| win.close_find()
        ));
        let panel = FindPanel::new(
            &[
                entry.upcast_ref(),
                status.upcast_ref(),
                regex.upcast_ref(),
                case.upcast_ref(),
                nav.upcast_ref(),
                close.upcast_ref(),
            ],
            &[
                case.upcast_ref(),
                regex.upcast_ref(),
                status.upcast_ref(),
                nav.upcast_ref(),
                close.upcast_ref(),
            ],
        );

        entry.connect_search_changed(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |_| win.search()
        ));
        entry.connect_activate(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |_| win.perform("find_next", win.imp().find_pane.get())
        ));
        // Escape in the field stops the search; on a button of the panel it closes it too.
        entry.connect_stop_search(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |_| win.close_find()
        ));
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = win)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, _| {
                if key == gtk::gdk::Key::Escape {
                    win.close_find();
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
        ));
        panel.add_controller(keys);
        imp.find_panel.set(panel).expect("once");
        imp.find_entry.set(entry).expect("once");
        imp.find_status.set(status).expect("once");
        imp.find_regex.set(regex).expect("once");
        imp.find_case.set(case).expect("once");
    }

    /// libadwaita reorders locally before starting a transfer between windows. Observe
    /// the press without claiming it, and let its drop handler report the final index.
    fn track_tab_drags(&self, overview: &adw::TabOverview, bar: &adw::TabBar) {
        let pointer = gtk::EventControllerLegacy::new();
        pointer.set_propagation_phase(gtk::PropagationPhase::Capture);
        pointer.connect_event(glib::clone!(
            #[weak(rename_to = win)]
            self,
            #[weak]
            overview,
            #[weak]
            bar,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, event| {
                let primary = event
                    .downcast_ref::<gdk::ButtonEvent>()
                    .is_some_and(|b| b.button() == 1);
                match event.event_type() {
                    gdk::EventType::ButtonPress | gdk::EventType::ButtonRelease if !primary => {}
                    gdk::EventType::ButtonPress | gdk::EventType::TouchBegin => {
                        let on_tab = event
                            .position()
                            .and_then(|(x, y)| win.pick(x, y, gtk::PickFlags::DEFAULT))
                            .is_some_and(|widget| {
                                widget.is_ancestor(&bar)
                                    || widget == *bar.upcast_ref::<gtk::Widget>()
                            });
                        if overview.is_open() || on_tab {
                            win.set_tab_dragging(true);
                        }
                    }
                    gdk::EventType::ButtonRelease
                    | gdk::EventType::TouchEnd
                    | gdk::EventType::TouchCancel
                    | gdk::EventType::GrabBroken => win.finish_tab_gesture(),
                    _ => {}
                }
                glib::Propagation::Proceed
            }
        ));
        self.add_controller(pointer);
    }

    /// Libadwaita's `AdwTabBox` skips `begin_drag` when `n_pages <= 1`, so handle dragging a
    /// single-tab space's tab between windows, onto spaces, or out to a new window here.
    /// Uses `GestureDrag` rather than `GtkDragSource`, because `GtkDragSource` waits 100 ms
    /// before preparing while `AdwTabBox`'s bubble-phase drag gesture claims fast drags first.
    fn setup_single_tab_drag(&self, bar: &adw::TabBar, view_stack: &gtk::Stack) {
        struct PendingSingleTabDrag {
            tab: TabId,
            tab_widget: gtk::Widget,
            start_x: f64,
            start_y: f64,
        }

        let drag = gtk::GestureDrag::new();
        drag.set_button(gdk::BUTTON_PRIMARY);
        drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        let pending: Rc<RefCell<Option<PendingSingleTabDrag>>> = Rc::new(RefCell::new(None));
        let active_drag: Rc<RefCell<Option<gdk::Drag>>> = Rc::new(RefCell::new(None));

        drag.connect_drag_begin(glib::clone!(
            #[weak(rename_to = win)]
            self,
            #[weak]
            bar,
            #[strong]
            pending,
            move |gesture, start_x, start_y| {
                pending.borrow_mut().take();
                if gesture
                    .device()
                    .is_some_and(|d| d.source() == gdk::InputSource::Touchscreen)
                {
                    return;
                }
                let view = win.tab_view();
                if view.n_pages() != 1 {
                    return;
                }
                let Some(tab_widget) = tab_widget_at(&bar, start_x, start_y) else {
                    return;
                };
                let page = view.nth_page(0);
                let Some(tab) = tab_of(&page) else {
                    return;
                };
                pending.borrow_mut().replace(PendingSingleTabDrag {
                    tab,
                    tab_widget,
                    start_x,
                    start_y,
                });
            }
        ));
        drag.connect_drag_update(glib::clone!(
            #[weak(rename_to = win)]
            self,
            #[weak]
            bar,
            #[strong]
            pending,
            #[strong]
            active_drag,
            move |gesture, offset_x, offset_y| {
                if pending.borrow().is_none() {
                    return;
                }
                let threshold = f64::from(bar.settings().gtk_dnd_drag_threshold());
                if offset_x.abs() <= threshold && offset_y.abs() <= threshold {
                    return;
                }
                let Some(info) = pending.borrow_mut().take() else {
                    return;
                };
                gesture.set_state(gtk::EventSequenceState::Claimed);
                let (Some(native), Some(device)) = (bar.native(), gesture.current_event_device())
                else {
                    return;
                };
                let Some(surface) = native.surface() else {
                    return;
                };
                let Some(pt) = bar.compute_point(
                    &win,
                    &graphene::Point::new(info.start_x as f32, info.start_y as f32),
                ) else {
                    return;
                };
                let (sx, sy) = native.surface_transform();
                let dx = f64::from(pt.x()) + sx;
                let dy = f64::from(pt.y()) + sy;
                let content =
                    gdk::ContentProvider::for_value(&SingleTabDrag(info.tab.get()).to_value());
                let Some(gdk_drag) =
                    gdk::Drag::begin(&surface, &device, &content, gdk::DragAction::MOVE, dx, dy)
                else {
                    return;
                };
                let paintable: gdk::Paintable = snapshot_widget(&info.tab_widget)
                    .map(|t| t.upcast())
                    .unwrap_or_else(|| gtk::WidgetPaintable::new(Some(&info.tab_widget)).upcast());
                gtk::DragIcon::set_from_paintable(
                    &gdk_drag,
                    &paintable,
                    info.tab_widget.width() / 2,
                    info.tab_widget.height() / 2,
                );
                active_drag.borrow_mut().replace(gdk_drag.clone());
                win.set_tab_dragging(true);
                let win_weak = win.downgrade();
                let active_for_finish = active_drag.clone();
                gdk_drag.connect_dnd_finished(move |gdk_drag| {
                    gdk_drag.drop_done(true);
                    active_for_finish.borrow_mut().take();
                    if let Some(win) = win_weak.upgrade() {
                        win.finish_tab_gesture();
                    }
                });
                let win_weak = win.downgrade();
                let active_for_cancel = active_drag.clone();
                gdk_drag.connect_cancel(move |gdk_drag, reason| {
                    let moved = if let Some(win) = win_weak.upgrade() {
                        let view = win.tab_view();
                        let moved = reason == gdk::DragCancelReason::NoTarget
                            && win.can_move_tab_to_new_window()
                            && view.n_pages() == 1;
                        if moved {
                            let page = view.nth_page(0);
                            let win_idle = win.downgrade();
                            glib::idle_add_local_once(move || {
                                if let Some(win) = win_idle.upgrade() {
                                    win.move_to_new_window(&page);
                                }
                            });
                        }
                        moved
                    } else {
                        false
                    };
                    gdk_drag.drop_done(moved);
                    active_for_cancel.borrow_mut().take();
                    if let Some(win) = win_weak.upgrade() {
                        win.finish_tab_gesture();
                    }
                });
            }
        ));
        drag.connect_drag_end(glib::clone!(
            #[strong]
            pending,
            move |_, _, _| {
                pending.borrow_mut().take();
            }
        ));
        bar.add_controller(drag);

        let bar_drop = gtk::DropTarget::new(SingleTabDrag::static_type(), gdk::DragAction::MOVE);
        bar_drop.set_preload(true);
        bar_drop.connect_motion(|target, _, _| match target.value() {
            Some(value) if value.get::<SingleTabDrag>().is_ok() => gdk::DragAction::MOVE,
            _ => gdk::DragAction::empty(),
        });
        bar_drop.connect_drop(glib::clone!(
            #[weak(rename_to = win)]
            self,
            #[weak]
            bar,
            #[upgrade_or]
            false,
            move |_, value, x, _| {
                let Ok(SingleTabDrag(raw)) = value.get::<SingleTabDrag>() else {
                    return false;
                };
                let Some(dest_id) = win.id() else {
                    return false;
                };
                let tab = TabId::from_raw(raw);
                if find_tab_page(&win, tab).is_some() {
                    return true;
                }
                let centers: Vec<f64> = tab_widgets(&bar, &bar)
                    .into_iter()
                    .filter_map(|w| {
                        let bounds = w.compute_bounds(&bar)?;
                        Some(f64::from(bounds.x() + bounds.width() * 0.5))
                    })
                    .collect();
                let index = drop_tab_index(x, &centers);
                glib::idle_add_local_once(move || {
                    transfer_single_tab_to_window(tab, dest_id, index);
                });
                true
            }
        ));
        bar.add_controller(bar_drop);

        let view_drop = gtk::DropTarget::new(SingleTabDrag::static_type(), gdk::DragAction::MOVE);
        view_drop.set_preload(true);
        view_drop.connect_motion(glib::clone!(
            #[weak(rename_to = win)]
            self,
            #[upgrade_or]
            gdk::DragAction::empty(),
            move |target, _, _| {
                let accepts = target
                    .value()
                    .as_ref()
                    .and_then(|v| single_tab_from_other_window(&win, v))
                    .is_some();
                if accepts {
                    gdk::DragAction::MOVE
                } else {
                    gdk::DragAction::empty()
                }
            }
        ));
        view_drop.connect_drop(glib::clone!(
            #[weak(rename_to = win)]
            self,
            #[upgrade_or]
            false,
            move |_, value, _, _| {
                let (Some(tab), Some(dest_id)) =
                    (single_tab_from_other_window(&win, value), win.id())
                else {
                    return false;
                };
                glib::idle_add_local_once(move || {
                    transfer_single_tab_to_window(tab, dest_id, usize::MAX);
                });
                true
            }
        ));
        view_stack.add_controller(view_drop);
    }

    /// A tab dragged from a tab bar becomes a split of the pane that it drops on. The target is
    /// on the stack of the tab views: during a transfer libadwaita gives the pointer to no child
    /// of a tab view, so a pane cannot take the page itself.
    fn setup_tab_drop(&self, view_stack: &gtk::Stack) {
        let drop = gtk::DropTarget::new(adw::TabPage::static_type(), gdk::DragAction::MOVE);
        // Before the drop target of libadwaita on the tab view, which opens a new window.
        drop.set_propagation_phase(gtk::PropagationPhase::Capture);
        // The value of a local drag is there during the motion, so the window can ask the core.
        drop.set_preload(true);
        let side_at = glib::clone!(
            #[weak(rename_to = win)]
            self,
            #[weak]
            view_stack,
            #[upgrade_or]
            None,
            move |at: Option<(TabId, f64, f64)>| {
                let page = win.tab_view().selected_page()?;
                let content = page.child().downcast::<TabContent>().ok()?;
                content.drop_at(at, view_stack.upcast_ref())
            }
        );
        let hover = side_at.clone();
        drop.connect_motion(move |target, x, y| {
            let tab = target.value().as_ref().and_then(dragged_tab);
            match hover(tab.map(|tab| (tab, x, y))) {
                Some(_) => gdk::DragAction::MOVE,
                None => gdk::DragAction::empty(),
            }
        });
        let leave = side_at.clone();
        drop.connect_leave(move |_| {
            leave(None);
        });
        drop.connect_drop(move |_, value, x, y| {
            let Some(tab) = dragged_tab(value) else {
                return false;
            };
            let to = side_at(Some((tab, x, y)));
            side_at(None);
            if let Some((pane, side)) = to {
                drop_tab_on_pane(value, tab, pane, side);
            }
            // Also a drop that no pane takes: libadwaita then opens a new window.
            true
        });
        view_stack.add_controller(drop);
    }

    /// Scrolls the tab bar to the selected tab each time the bar comes on screen. libadwaita
    /// scrolls to each tab that opens, but not to a tab that is selected before it has a place
    /// in the bar: a restored window would show its last tab.
    fn show_selected_tab(bar: &adw::TabBar) {
        bar.connect_map(|bar| {
            let laid_out = Cell::new(false);
            bar.add_tick_callback(move |bar, _| {
                // Ticks come before the layout of their frame.
                if !laid_out.replace(true) {
                    return glib::ControlFlow::Continue;
                }
                // The tab bar scrolls on this signal.
                if let Some(win) = bar.root().and_downcast::<Self>() {
                    win.imp().syncing.set(true);
                    win.tab_view().notify("selected-page");
                    win.imp().syncing.set(false);
                }
                glib::ControlFlow::Break
            });
        });
    }

    /// A tab view of the window moves a tab to another window now.
    fn transferring_page(&self) -> bool {
        self.views().iter().any(adw::TabView::is_transferring_page)
    }

    fn set_tab_dragging(&self, dragging: bool) {
        if let Some(id) = self.id()
            && self.imp().tab_dragging.replace(dragging) != dragging
        {
            with_ws(|ws| ws.set_tab_dragging(id, dragging));
        }
    }

    fn finish_tab_gesture(&self) {
        if !self.imp().tab_dragging.get() {
            return;
        }
        glib::idle_add_local_once(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move || {
                if !win.transferring_page() {
                    win.set_tab_dragging(false);
                }
            }
        ));
    }

    /// A tab was dragged to `position` within this window.
    fn on_page_reordered(&self, page: &adw::TabPage, position: i32) {
        if self.imp().syncing.get() {
            return;
        }
        if let (Some(id), Some(tab)) = (self.id(), tab_of(page)) {
            with_ws(|ws| ws.move_tab_to(tab, Some(id), position.max(0) as usize));
            idle_pump();
        }
    }

    /// A tab landed here from another window (drag and drop, drag-out, "Move to New Window").
    /// The page and its pane views moved already; tell the core, adopting the core window it
    /// creates if this window is still pending.
    fn on_page_attached(&self, page: &adw::TabPage, position: i32) {
        if self.imp().syncing.get() {
            return;
        }
        let Some(tab) = tab_of(page) else { return };
        let Some(app) = PyTTYApplication::get() else {
            return;
        };
        let drop = app.take_space_drop(page);
        match self.id() {
            // A drop on a space row: the page is at position 0 of this view, and the sync
            // at the end of the drag puts it at its place.
            Some(_) if drop.is_some() => match drop.and_then(|d| d.to) {
                Some(SpaceDropTarget::Space(space)) => {
                    with_ws(|ws| ws.move_tab_to_space(tab, space));
                }
                Some(SpaceDropTarget::Tab(target_tab)) => {
                    with_ws(|ws| ws.reorder_tab_to_tab(tab, target_tab));
                }
                Some(SpaceDropTarget::Pane(target, side)) => {
                    with_ws(|ws| ws.merge_tab(tab, target, side));
                }
                None => {}
            },
            Some(id) => {
                with_ws(|ws| ws.move_tab_to(tab, Some(id), position.max(0) as usize));
            }
            None => {
                if let Some(id) = with_ws(|ws| ws.move_tab_to(tab, None, 0)) {
                    self.imp().id.set(Some(id));
                    app.adopt_window(id, self);
                    let active = self.is_active();
                    with_ws(|ws| ws.set_window_focused(id, active));
                }
            }
        }
        if let Ok(content) = page.child().downcast::<TabContent>() {
            for term in content.terminals() {
                if let Some(pane) = term.pane() {
                    app.register_terminal(pane, &term);
                }
            }
        }
        idle_pump();
    }

    /// Whether moving a tab to a new window would leave anything in this window (another tab,
    /// another space, or a pinned pane).
    fn can_move_tab_to_new_window(&self) -> bool {
        self.views().len() > 1 || self.tab_view().n_pages() > 1 || !self.pinned_panes().is_empty()
    }

    /// Moves a tab into a new window, keeping its page and pane views.
    fn move_to_new_window(&self, page: &adw::TabPage) {
        if !self.can_move_tab_to_new_window() {
            return;
        }
        let Some(app) = PyTTYApplication::get() else {
            return;
        };
        let target = PyTTYWindow::new_pending(&app);
        target.present_for_tab();
        self.tab_view().transfer_page(page, &target.tab_view(), 0);
    }

    /// Asks for a title for the tab of `page` (tab context menu -> Rename Tab). Leaving the
    /// field empty resets the tab to follow the focused pane's title again.
    fn rename_tab(&self, page: &adw::TabPage) {
        let Some(tab) = tab_of(page) else { return };
        let custom = with_ws(|ws| ws.tab_custom_title(tab));
        let current = page.title();
        let dialog = adw::AlertDialog::builder()
            .heading("Rename Tab")
            .body("Leave empty to follow the terminal title again.")
            .default_response("rename")
            .close_response("cancel")
            .build();
        dialog.add_responses(&[("cancel", "_Cancel"), ("rename", "_Rename")]);
        dialog.set_response_appearance("rename", adw::ResponseAppearance::Suggested);
        let entry = gtk::Entry::builder()
            .activates_default(true)
            .placeholder_text(current.as_str())
            .build();
        if let Some(title) = custom.as_deref() {
            entry.set_text(title);
        }
        dialog.set_extra_child(Some(&entry));
        keep_held_key_from_fields(&dialog);
        dialog.connect_response(
            None,
            glib::clone!(
                #[weak(rename_to = win)]
                self,
                #[weak]
                entry,
                move |_, response| {
                    if response == "rename" {
                        let text = entry.text();
                        let trimmed = text.trim();
                        let title = (!trimmed.is_empty()).then(|| trimmed.to_owned());
                        with_ws(|ws| ws.set_tab_title(tab, title));
                        if let Some(app) = PyTTYApplication::get() {
                            app.pump();
                        }
                    }
                    win.focus_terminal();
                }
            ),
        );
        dialog.present(Some(self));
        entry.grab_focus();
        if custom.is_some() {
            entry.select_region(0, -1);
        }
    }

    /// Asks for a name of `space` (Rename Space, `AppUi::RenameSpace`). An empty name
    /// follows the directory again.
    pub fn rename_space(&self, space: SpaceId) {
        let Some(window) = self.id() else { return };
        let names = with_ws(|ws| {
            let all = ws.spaces(window)?;
            let space = all.spaces.into_iter().find(|s| s.id == space)?;
            Some((space.name, space.custom_name))
        });
        let Some((name, custom)) = names else { return };
        let dialog = adw::AlertDialog::builder()
            .heading("Rename Space")
            .body("Leave empty to follow the directory again.")
            .default_response("rename")
            .close_response("cancel")
            .build();
        dialog.add_responses(&[("cancel", "_Cancel"), ("rename", "_Rename")]);
        dialog.set_response_appearance("rename", adw::ResponseAppearance::Suggested);
        let entry = gtk::Entry::builder()
            .activates_default(true)
            .placeholder_text(name.as_str())
            .build();
        if let Some(custom) = custom.as_deref() {
            entry.set_text(custom);
        }
        dialog.set_extra_child(Some(&entry));
        keep_held_key_from_fields(&dialog);
        dialog.connect_response(
            None,
            glib::clone!(
                #[weak(rename_to = win)]
                self,
                #[weak]
                entry,
                move |_, response| {
                    if response == "rename" {
                        let name = Some(entry.text().trim().to_owned());
                        with_ws(|ws| ws.rename_space(space, name));
                        if let Some(app) = PyTTYApplication::get() {
                            app.pump();
                        }
                    }
                    win.focus_terminal();
                }
            ),
        );
        dialog.present(Some(self));
        entry.grab_focus();
        if custom.is_some() {
            entry.select_region(0, -1);
        }
    }

    /// Fills the submenu "Move to Space" of the tab context menu for the tab of `page`: an
    /// item for each other space of the window, or the reason why the tab cannot move.
    pub fn fill_move_to_space(&self, page: &adw::TabPage) {
        let content = page.child().downcast::<TabContent>().ok();
        let (Some(id), Some(tab), Some(pane)) = (
            self.id(),
            content.as_ref().and_then(TabContent::tab),
            content.as_ref().and_then(TabContent::focused_pane),
        ) else {
            return;
        };
        let ((spaces, reason), machines) =
            with_ws(|ws| (space_moves(ws, id, tab, pane), machine_moves(ws, id, tab)));
        let menu = self.imp().move_to_space.get_or_init(gio::Menu::new);
        menus::fill_move_to_space(menu, &spaces, reason.as_deref(), None);
        menus::append_machine_moves(menu, &machines, None);
        let menu = self.imp().move_to_split.get_or_init(gio::Menu::new);
        menus::fill_move_to_split(menu, tab.get(), &with_ws(|ws| split_moves(ws, id, tab)));
    }

    /// The context menu of the row of `pane`, in `tab`, of the agents list of this window. The
    /// tab can be in another window: it moves to a space or a machine of this one, as a drag
    /// of the row does.
    pub fn agent_menu(&self, tab: TabId, pane: PaneId) -> Option<gio::Menu> {
        let id = self.id()?;
        let ((spaces, reason), machines, favorite, splits) = with_ws(|ws| {
            let spaces = space_moves(ws, id, tab, pane);
            let splits = split_moves(ws, id, tab);
            (
                spaces,
                machine_moves(ws, id, tab),
                ws.is_tab_favorite(tab),
                splits,
            )
        });
        Some(menus::agent_context(
            tab.get(),
            favorite,
            &spaces,
            reason.as_deref(),
            &machines,
            &splits,
        ))
    }

    /// The tab of the open tab context menu (else of the selected page) goes to `machine`.
    fn move_menu_tab_to_machine(&self, machine: Option<String>, space: Option<SpaceId>) {
        let page = self.imp().menu_page.borrow().clone();
        let page = page.or_else(|| self.tab_view().selected_page());
        if let Some(tab) = page.as_ref().and_then(tab_of) {
            self.move_tab_to_machine(tab, machine, space);
        }
    }

    /// Moves `tab` to `machine` in this window (`Workspace::move_tab_to_machine`): asks first
    /// when a program works, and says why when the tab cannot move. The core tells how it goes
    /// ([`Self::tab_move`]).
    pub fn move_tab_to_machine(&self, tab: TabId, machine: Option<String>, space: Option<SpaceId>) {
        let Some(id) = self.id() else { return };
        let to = machine.as_deref();
        match with_ws(|ws| ws.move_tab_to_machine_unavailable(tab, id, to)) {
            None => {}
            Some(Unavailable::SameMachine) => return,
            Some(Unavailable::NoMoveCommand) => {
                self.toast("A tab with a program needs the move command of the machine");
                return;
            }
            Some(reason) => {
                self.toast(&reason.to_string());
                return;
            }
        }
        let (question, name) = with_ws(|ws| {
            (
                ws.move_tab_to_machine_question(tab, to),
                ws.machine_name(to),
            )
        });
        let Some(question) = question else {
            start_tab_move(tab, id, to, space);
            return;
        };
        let dialog = adw::AlertDialog::builder()
            .heading(format!("Move to {name}?"))
            .body(question)
            .close_response("cancel")
            .default_response("cancel")
            .build();
        dialog.add_responses(&[("cancel", "_Cancel"), ("move", "_Move")]);
        dialog.set_response_appearance("move", adw::ResponseAppearance::Suggested);
        dialog.connect_response(None, move |_, response| {
            if response == "move" {
                start_tab_move(tab, id, machine.as_deref(), space);
            }
        });
        dialog.present(Some(self));
    }

    /// `WorkspaceEvent::TabMove`: a toast shows until the move ends. Then a toast with a button
    /// that shows the tab there, or a dialog with the reason of a failure, which can be longer
    /// than the line of a toast.
    pub fn tab_move(&self, tab: TabId, title: &str, machine: &str, state: TabMoveState) {
        let toasts = self.imp().toasts.get().expect("built");
        let toast = |text: &str| adw::Toast::builder().title(text).use_markup(false).build();
        if let Some(moving) = self.imp().moving.borrow_mut().remove(&tab) {
            moving.dismiss();
        }
        match state {
            TabMoveState::Started => {
                let moving = toast(&format!(
                    "Moving \u{201c}{title}\u{201d} to {machine}\u{2026}"
                ));
                moving.set_timeout(0);
                self.imp().moving.borrow_mut().insert(tab, moving.clone());
                toasts.add_toast(moving);
            }
            TabMoveState::Done { space } => {
                let done = toast(&format!("\u{201c}{title}\u{201d} is on {machine}"));
                done.set_button_label(Some("_Show"));
                done.connect_button_clicked(move |_| {
                    if let Some(app) = PyTTYApplication::get()
                        && with_ws(|ws| ws.select_space(space))
                    {
                        app.pump();
                        let window = with_ws(|ws| ws.window_of_space(space));
                        if let Some(win) = window.and_then(|id| app.window(id)) {
                            win.focus_terminal();
                        }
                    }
                });
                toasts.add_toast(done);
            }
            TabMoveState::Failed(reason) => {
                let dialog = adw::AlertDialog::builder()
                    .heading(format!("The Tab Did Not Move to {machine}"))
                    .body(format!("{title}\n\n{reason}"))
                    .build();
                dialog.add_responses(&[("close", "_Close")]);
                dialog.present(Some(self));
            }
        }
    }

    /// The tab of the open tab context menu (else of the selected page) goes to the end of
    /// `space`.
    fn move_menu_tab_to_space(&self, space: SpaceId) {
        let page = self.imp().menu_page.borrow().clone();
        let page = page.or_else(|| self.tab_view().selected_page());
        if let Some(tab) = page.as_ref().and_then(tab_of)
            && with_ws(|ws| ws.move_tab_to_space(tab, space))
            && let Some(app) = PyTTYApplication::get()
        {
            app.pump();
        }
    }

    /// Moves `space` one place up (`delta` -1) or down (1) in the list of the spaces
    /// (Move Up and Move Down of the context menu of its row).
    fn move_space(&self, space: SpaceId, delta: isize) {
        if with_ws(|ws| ws.move_space_by(space, delta))
            && let Some(app) = PyTTYApplication::get()
        {
            app.pump();
        }
    }

    pub(crate) fn perform(&self, id: &str, pane: Option<PaneId>) {
        if let Some(app) = PyTTYApplication::get() {
            app.perform(id, pane.or_else(|| self.focused_pane()));
        }
    }

    /// A new tab of this window, or a new window, with profile `profile`.
    fn open_with_profile(&self, action: Action, profile: &str) {
        let pane = self.focused_pane();
        if let Err(err) = with_ws(|ws| ws.open_with_profile(action, pane, profile)) {
            glib::g_warning!("pytty", "{action:?} with profile {profile}: {err}");
        }
        if let Some(app) = PyTTYApplication::get() {
            app.pump();
        }
    }

    /// The button of the main menu, for scripted checks.
    pub fn menu_button(&self) -> gtk::MenuButton {
        self.top_row().menu_button.clone()
    }

    fn setup_actions(&self) {
        type Entry = gio::ActionEntry<PyTTYWindow>;
        let string = Some(glib::VariantTy::STRING);
        // The items of View > Color Scheme.
        self.add_action_entries(menus::SCHEME_ACTIONS.iter().map(|&(_, name, key)| {
            Entry::builder(name)
                .parameter_type(string)
                .state("".to_variant())
                .activate(move |win: &Self, _, param| {
                    if let Some(scheme) = param.and_then(|p| p.str()) {
                        win.set_option(key, scheme);
                    }
                })
                .build()
        }));
        // Stateful twins of `win.do` for toggles, so their menu items show a check mark.
        self.add_action_entries(menus::TOGGLES.iter().map(|id| {
            Entry::builder(&menus::toggle_action(id))
                .state(false.to_variant())
                .activate(move |win: &Self, _, _| win.perform(id, None))
                .build()
        }));
        self.add_action_entries([
            Entry::builder("do")
                .parameter_type(string)
                .activate(|win: &Self, _, param| {
                    if let Some(id) = param.and_then(|p| p.str()) {
                        win.perform(id, None);
                    }
                })
                .build(),
            Entry::builder("tab-do")
                .parameter_type(string)
                .activate(|win: &Self, _, param| {
                    let page = win
                        .imp()
                        .menu_page
                        .borrow()
                        .clone()
                        .or_else(|| win.tab_view().selected_page());
                    let pane = page
                        .and_then(|p| p.child().downcast::<TabContent>().ok())
                        .and_then(|c| c.focused_pane());
                    if let Some(id) = param.and_then(|p| p.str()) {
                        win.perform(id, pane);
                    }
                })
                .build(),
            Entry::builder("tab-favorite")
                .activate(|win: &Self, _, _| {
                    let page = win.imp().menu_page.borrow().clone();
                    let page = page.or_else(|| win.tab_view().selected_page());
                    if let Some(tab) = page.as_ref().and_then(tab_of) {
                        with_ws(|ws| ws.set_tab_favorite(tab, !ws.is_tab_favorite(tab)));
                    }
                })
                .build(),
            Entry::builder(menus::AGENT_FAVORITE)
                .parameter_type(Some(glib::VariantTy::UINT64))
                .activate(|_: &Self, _, param| {
                    if let Some(tab) = param.and_then(|p| p.get::<u64>()).map(TabId::from_raw) {
                        with_ws(|ws| ws.set_tab_favorite(tab, !ws.is_tab_favorite(tab)));
                    }
                })
                .build(),
            Entry::builder("tab-rename")
                .activate(|win: &Self, _, _| {
                    let page = win
                        .imp()
                        .menu_page
                        .borrow()
                        .clone()
                        .or_else(|| win.tab_view().selected_page());
                    if let Some(page) = page {
                        win.rename_tab(&page);
                    }
                })
                .build(),
            // The context menu of a row of the sidebar: the target is the id of the space.
            Entry::builder("space-rename")
                .parameter_type(Some(glib::VariantTy::UINT64))
                .activate(|win: &Self, _, param| {
                    let space = param.and_then(|p| p.get::<u64>()).map(SpaceId::from_raw);
                    // The action, as from the menu bar: it ends navigation mode.
                    if let Some(pane) = space.and_then(|s| with_ws(|ws| ws.space_pane(s))) {
                        win.perform("rename_space", Some(pane));
                    }
                })
                .build(),
            Entry::builder("space-move-up")
                .parameter_type(Some(glib::VariantTy::UINT64))
                .activate(|win: &Self, _, param| {
                    if let Some(space) = param.and_then(|p| p.get::<u64>()) {
                        win.move_space(SpaceId::from_raw(space), -1);
                    }
                })
                .build(),
            Entry::builder("space-move-down")
                .parameter_type(Some(glib::VariantTy::UINT64))
                .activate(|win: &Self, _, param| {
                    if let Some(space) = param.and_then(|p| p.get::<u64>()) {
                        win.move_space(SpaceId::from_raw(space), 1);
                    }
                })
                .build(),
            // The items of "Move to Space" of the tab context menu.
            Entry::builder(menus::TAB_TO_SPACE)
                .parameter_type(Some(glib::VariantTy::UINT64))
                .activate(|win: &Self, _, param| {
                    if let Some(space) = param.and_then(|p| p.get::<u64>()) {
                        win.move_menu_tab_to_space(SpaceId::from_raw(space));
                    }
                })
                .build(),
            Entry::builder(menus::TAB_TO_MACHINE)
                .parameter_type(Some(&<(String, u64)>::static_variant_type()))
                .activate(|win: &Self, _, param| {
                    if let Some((machine, space)) = param.and_then(|p| p.get::<(String, u64)>()) {
                        let machine = Some(machine).filter(|m| !m.is_empty());
                        let space = (space != 0).then(|| SpaceId::from_raw(space));
                        win.move_menu_tab_to_machine(machine, space);
                    }
                })
                .build(),
            // The items of "Move to Split" of a tab and of a row of the agents list.
            Entry::builder(menus::TAB_TO_SPLIT)
                .parameter_type(Some(&<(u64, u64, bool)>::static_variant_type()))
                .activate(|_: &Self, _, param| {
                    let target = param.and_then(|p| p.get::<(u64, u64, bool)>());
                    if let Some((tab, pane, below)) = target {
                        let side = if below {
                            Direction::Down
                        } else {
                            Direction::Right
                        };
                        let (tab, pane) = (TabId::from_raw(tab), PaneId::from_raw(pane));
                        if with_ws(|ws| ws.merge_tab(tab, pane, side))
                            && let Some(app) = PyTTYApplication::get()
                        {
                            app.pump();
                        }
                    }
                })
                .build(),
            // The items of the context menu of a row of the agents list.
            Entry::builder(menus::AGENT_TO_SPACE)
                .parameter_type(Some(&<(u64, u64)>::static_variant_type()))
                .activate(|_: &Self, _, param| {
                    if let Some((tab, space)) = param.and_then(|p| p.get::<(u64, u64)>()) {
                        move_tab_to_space_async(TabId::from_raw(tab), SpaceId::from_raw(space));
                    }
                })
                .build(),
            Entry::builder(menus::AGENT_TO_MACHINE)
                .parameter_type(Some(&<(u64, String, u64)>::static_variant_type()))
                .activate(|win: &Self, _, param| {
                    let target = param.and_then(|p| p.get::<(u64, String, u64)>());
                    if let Some((tab, machine, space)) = target {
                        let machine = Some(machine).filter(|m| !m.is_empty());
                        let space = (space != 0).then(|| SpaceId::from_raw(space));
                        win.move_tab_to_machine(TabId::from_raw(tab), machine, space);
                    }
                })
                .build(),
            Entry::builder("space-close")
                .parameter_type(Some(glib::VariantTy::UINT64))
                .activate(|win: &Self, _, param| {
                    let space = param.and_then(|p| p.get::<u64>()).map(SpaceId::from_raw);
                    // Close Space closes the space of the pane: the focused pane there.
                    if let Some(pane) = space.and_then(|s| with_ws(|ws| ws.space_pane(s))) {
                        win.perform("close_space", Some(pane));
                    }
                })
                .build(),
            Entry::builder("tab-move-new")
                .activate(|win: &Self, _, _| {
                    let page = win
                        .imp()
                        .menu_page
                        .borrow()
                        .clone()
                        .or_else(|| win.tab_view().selected_page());
                    if let Some(page) = page {
                        win.move_to_new_window(&page);
                    }
                })
                .build(),
            // The items of "New Tab with Profile" and "New Window with Profile".
            Entry::builder("new-tab-profile")
                .parameter_type(string)
                .activate(|win: &Self, _, param| {
                    if let Some(profile) = param.and_then(|p| p.str()) {
                        win.open_with_profile(Action::NewTab, profile);
                    }
                })
                .build(),
            Entry::builder("new-window-profile")
                .parameter_type(string)
                .activate(|win: &Self, _, param| {
                    if let Some(profile) = param.and_then(|p| p.str()) {
                        win.open_with_profile(Action::NewWindow, profile);
                    }
                })
                .build(),
            Entry::builder("manage-profiles")
                .activate(|win: &Self, _, _| {
                    if let Some(app) = PyTTYApplication::get() {
                        preferences::present(&app, Some(win));
                        preferences::show_profiles();
                    }
                })
                .build(),
            // View > Menu Bar and the item of the main menu.
            Entry::builder(menus::MENU_BAR_ACTION)
                .state(false.to_variant())
                .activate(|win: &Self, action, _| {
                    let always = action.state().and_then(|s| s.get::<bool>()) == Some(true);
                    let mode = if always {
                        MenuBarMode::Alt
                    } else {
                        MenuBarMode::Always
                    };
                    win.set_option("window.menu_bar", mode.as_str());
                })
                .build(),
            Entry::builder("tab-overview")
                .activate(|win: &Self, _, _| {
                    let overview = win.imp().overview.get().expect("built");
                    // While it waits for its view, it would open with the old space.
                    if !win.imp().overview_waits.get() {
                        overview.set_open(!overview.is_open());
                    }
                })
                .build(),
        ]);
        // The dimmed item of a menu that gives the reason why its action cannot run.
        let not_available = gio::SimpleAction::new(menus::NOT_AVAILABLE, None);
        not_available.set_enabled(false);
        self.add_action(&not_available);
    }

    /// Enables Move Up and Move Down of the context menu of the row of `space` as the core
    /// says (`move_space_unavailable`: not past an end of the list).
    pub fn enable_space_moves(&self, space: SpaceId) {
        let can = |delta| with_ws(|ws| ws.move_space_unavailable(space, delta)).is_none();
        for (name, enabled) in [("space-move-up", can(-1)), ("space-move-down", can(1))] {
            if let Some(action) = self.lookup_action(name).and_downcast::<gio::SimpleAction>() {
                action.set_enabled(enabled);
            }
        }
    }
}

/// `window <id> <when>: saved <w>x<h>|none, size <w>x<h>, <state>, screen <connector>|none`.
/// The id is `-` for a window the core does not know yet (a tab dragged out).
fn placement_line(
    id: Option<WindowId>,
    when: &str,
    saved: Option<(f64, f64)>,
    (width, height): (i32, i32),
    state: WindowState,
    screen: Option<&str>,
) -> String {
    let id = id.map_or_else(|| "-".into(), |id| id.get().to_string());
    let saved = saved.map_or_else(|| "none".into(), |(w, h)| format!("{w}x{h}"));
    let state = state_name(state);
    let screen = screen.unwrap_or("none");
    format!("window {id} {when}: saved {saved}, size {width}x{height}, {state}, screen {screen}")
}

/// The name of `state` in the log and in the D-Bus contract of the GNOME Shell extension.
pub fn state_name(state: WindowState) -> &'static str {
    match state {
        WindowState::Normal => "normal",
        WindowState::Maximized => "maximized",
        WindowState::Fullscreen => "fullscreen",
    }
}

/// The size (`None`: GTK's natural size, the grid of `window.columns` x `window.rows` in each
/// pane) and the state that a window opens with, from the place where it opens.
fn opening_size_state(opening: &WindowPlace) -> (Option<(i32, i32)>, WindowState) {
    let size = opening.frame.map(|f| (f.width as i32, f.height as i32));
    (size, opening.state)
}

/// What GTK's size of a window tells the core: the size of the normal state, never a
/// position or a screen.
fn size_report((width, height): (i32, i32)) -> PlaceReport {
    PlaceReport::Size {
        width: width.into(),
        height: height.into(),
    }
}

/// Whether the tab overview is open or its close animation runs. Until the end of the close,
/// libadwaita keeps its own part (the child that does not hold the window content)
/// child-visible, and right after it calls `adw_tab_view_close_overview` for its view
/// (`open_animation_done_cb` in `adw-tab-overview.c`).
fn overview_busy(overview: &adw::TabOverview) -> bool {
    let content = overview.child();
    let mut child = overview.first_child();
    while let Some(widget) = child {
        let holds_content = content
            .as_ref()
            .is_some_and(|c| c == &widget || c.is_ancestor(&widget));
        if !holds_content && widget.is_child_visible() {
            return true;
        }
        child = widget.next_sibling();
    }
    overview.is_open()
}

fn pages_of(view: &adw::TabView) -> Vec<adw::TabPage> {
    let pages = view.pages();
    (0..pages.n_items())
        .filter_map(|i| pages.item(i).and_downcast::<adw::TabPage>())
        .collect()
}

/// The title of a tab with the star of a favorite.
pub fn page_title(title: &str, favorite: bool) -> String {
    let star = if favorite { "\u{2605} " } else { "" };
    format!("{star}{title}")
}

fn tab_of(page: &adw::TabPage) -> Option<TabId> {
    page.child().downcast::<TabContent>().ok()?.tab()
}

/// Takes the pane views out of the tab of `page` into `spare`, for the page of the tab in
/// another view.
fn take_pane_views(page: &adw::TabPage, spare: &mut Vec<PaneView>) {
    let Ok(content) = page.child().downcast::<TabContent>() else {
        return;
    };
    for pane in content.terminals().iter().filter_map(TerminalWidget::pane) {
        if let Some(pane_view) = content.take_pane(pane) {
            pane_view.detach();
            spare.push(pane_view);
        }
    }
}

fn start_tab_move(tab: TabId, window: WindowId, machine: Option<&str>, space: Option<SpaceId>) {
    if with_ws(|ws| ws.move_tab_to_machine(tab, window, machine, space))
        && let Some(app) = PyTTYApplication::get()
    {
        app.pump();
    }
}

/// The space of `tab`, in the window of the tab.
fn space_with_tab(ws: &Workspace, tab: TabId) -> Option<SpaceSnapshot> {
    let (window, id) = ws.space_of_tab(tab)?;
    let spaces = ws.spaces(window)?.spaces;
    spaces.into_iter().find(|space| space.id == id)
}

/// The other spaces of `window` on the machine of `tab` (the labels and the ids), and the
/// reason why the tab, with `pane` in it, cannot move there.
fn space_moves(
    ws: &Workspace,
    window: WindowId,
    tab: TabId,
    pane: PaneId,
) -> (Vec<(String, u64)>, Option<String>) {
    let (Some(all), Some(here)) = (ws.spaces(window), space_with_tab(ws, tab)) else {
        return Default::default();
    };
    let others: Vec<(String, u64)> = all
        .spaces
        .iter()
        .filter(|space| space.id != here.id && space.machine == here.machine)
        .map(|space| (format!("{} {}", space.number, space.name), space.id.get()))
        .collect();
    let reason = match others.first() {
        Some(&(_, space)) => ws.move_tab_to_space_unavailable(tab, SpaceId::from_raw(space)),
        // With one space, the reason of Move Tab to Space 2: the window needs a second space,
        // or cannot have one (the hotkey window). A tab of another window can have no reason
        // there: then this window shows only spaces of other machines.
        None => ws
            .action_info(Action::MoveTabToSpace(2), pane)
            .unavailable
            .or(Some(Unavailable::OtherMachine)),
    };
    (others, reason.map(|r| r.to_string()))
}

/// The tabs on screen in `window` that `tab` can become a split of: the label and the pane
/// that it goes next to, the focused one of the tab.
fn split_moves(ws: &Workspace, window: WindowId, tab: TabId) -> Vec<(String, u64)> {
    let tabs = ws.snapshot(window).map(|w| w.tabs).unwrap_or_default();
    tabs.iter()
        .enumerate()
        .filter_map(|(index, other)| {
            // The focused pane can be the pinned one, which takes no pane next to it.
            let mut panes = other.nodes.iter().filter_map(|node| match node.kind {
                LayoutNodeKind::Pane(pane) => Some(pane),
                LayoutNodeKind::Split { .. } => None,
            });
            let pane = Some(other.focused)
                .filter(|&pane| ws.can_merge_tab(tab, pane))
                .or_else(|| panes.find(|&pane| ws.can_merge_tab(tab, pane)))?;
            Some((format!("{} {}", index + 1, other.title), pane.get()))
        })
        .collect()
}

/// The other machines in "Move to Space" for `tab`, with their spaces in `window`. A machine
/// with no space that has the name of the space of the tab also has an item that makes one.
fn machine_moves(ws: &Workspace, window: WindowId, tab: TabId) -> Vec<menus::MachineMoves> {
    let (Some(all), Some(here)) = (ws.spaces(window), space_with_tab(ws, tab)) else {
        return Vec::new();
    };
    let others = ws.machines(window).into_iter();
    others
        .filter(|row| row.machine != here.machine)
        .map(|row| {
            let there = all.spaces.iter().filter(|s| s.machine == row.machine);
            let mut spaces: Vec<(String, u64)> = there
                .clone()
                .map(|s| (format!("{} {}", s.number, s.name), s.id.get()))
                .collect();
            let same = |name: &String| there.clone().any(|s| s.custom_name.as_ref() == Some(name));
            match &here.custom_name {
                Some(name) if !same(name) => {
                    spaces.push((format!("New Space \u{201c}{name}\u{201d}"), 0))
                }
                None if spaces.is_empty() => spaces.push(("New Space".to_owned(), 0)),
                _ => {}
            }
            let reason = ws.move_tab_to_machine_unavailable(tab, window, row.machine.as_deref());
            menus::MachineMoves {
                name: row.name,
                machine: row.machine.unwrap_or_default(),
                spaces: reason.map_or(Ok(spaces), |reason| Err(reason.to_string())),
            }
        })
        .collect()
}

/// The view where the page of `drop` lands, for `create-window` of the tab view `source`
/// where the drag started: the view of the space of the drop, or `source` again for a drop
/// that does not move the tab. A view that is not a new window is not in the documentation
/// of `create-window`: libadwaita only checks that it is a tab view, and attaches the page
/// at position 0 (`detach_into_new_window` in `adw-tab-box.c`, the same from 1.5 to 1.9).
/// Check this hook when the libadwaita of the Flatpak runtime changes.
fn drop_view(app: &PyTTYApplication, source: &adw::TabView, drop: SpaceDrop) -> adw::TabView {
    if let Some(SpaceDropTarget::Pane(..)) = drop.to {
        return source.clone();
    }
    let target = drop.to.and_then(|to| {
        let (window, space) = match to {
            SpaceDropTarget::Space(space) => (with_ws(|ws| ws.window_of_space(space))?, space),
            SpaceDropTarget::Tab(target_tab) => with_ws(|ws| ws.space_of_tab(target_tab))?,
            SpaceDropTarget::Pane(..) => return None,
        };
        app.window(window)?.view_of_space(space)
    });
    match target {
        Some(view) => view,
        None => {
            app.set_space_drop(Some(SpaceDrop { to: None, ..drop }));
            source.clone()
        }
    }
}

/// Renders `widget` to a detached texture so a drag icon outlives a closing source window.
fn snapshot_widget(widget: &gtk::Widget) -> Option<gdk::Texture> {
    let paintable = gtk::WidgetPaintable::new(Some(widget));
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(
        &snapshot,
        f64::from(widget.width()),
        f64::from(widget.height()),
    );
    let node = snapshot.to_node()?;
    let renderer = widget.native()?.renderer()?;
    Some(renderer.render_texture(&node, None))
}

/// Mapped `AdwTab` widgets inside `bar`, sorted from left to right in `relative_to`'s space.
fn tab_widgets(bar: &adw::TabBar, relative_to: &impl IsA<gtk::Widget>) -> Vec<gtk::Widget> {
    fn collect(widget: &gtk::Widget, out: &mut Vec<gtk::Widget>) {
        let mut child = widget.first_child();
        while let Some(widget) = child {
            if widget.type_().name() == "AdwTab" && widget.is_mapped() {
                out.push(widget.clone());
            }
            collect(&widget, out);
            child = widget.next_sibling();
        }
    }
    let mut all = Vec::new();
    collect(bar.upcast_ref(), &mut all);
    let x = |w: &gtk::Widget| w.compute_bounds(relative_to).map_or(0.0, |b| b.x());
    all.sort_by(|a, b| x(a).total_cmp(&x(b)));
    all
}

/// The `AdwTab` widget at `(x, y)` inside `bar`, excluding clicks on buttons inside the tab.
fn tab_widget_at(bar: &adw::TabBar, x: f64, y: f64) -> Option<gtk::Widget> {
    let mut current = bar.pick(x, y, gtk::PickFlags::DEFAULT)?;
    loop {
        if current.is::<gtk::Button>() {
            return None;
        }
        if current.type_().name() == "AdwTab" {
            return Some(current);
        }
        if current == *bar.upcast_ref::<gtk::Widget>() {
            return None;
        }
        current = current.parent()?;
    }
}

/// Insertion index for a tab dropped at horizontal coordinate `x` across tabs whose
/// horizontal centers are `centers` (in left-to-right order).
fn drop_tab_index(x: f64, centers: &[f64]) -> usize {
    centers
        .iter()
        .position(|&center| x < center)
        .unwrap_or(centers.len())
}

fn single_tab_from_other_window(win: &PyTTYWindow, value: &glib::Value) -> Option<TabId> {
    let SingleTabDrag(raw) = value.get::<SingleTabDrag>().ok()?;
    win.id()?;
    let tab = TabId::from_raw(raw);
    find_tab_page(win, tab).is_none().then_some(tab)
}

fn find_tab_page(win: &PyTTYWindow, tab: TabId) -> Option<(adw::TabView, adw::TabPage)> {
    for view in win.views() {
        for page in pages_of(&view) {
            if tab_of(&page) == Some(tab) {
                return Some((view, page));
            }
        }
    }
    None
}

fn find_tab_in_app(
    app: &PyTTYApplication,
    tab: TabId,
) -> Option<(PyTTYWindow, adw::TabView, adw::TabPage)> {
    app.pytty_windows().into_iter().find_map(|win| {
        let (view, page) = find_tab_page(&win, tab)?;
        Some((win, view, page))
    })
}

/// Moves a sole tab dragged via [`SingleTabDrag`] into `dest_window` at `index`.
pub(super) fn transfer_single_tab_to_window(tab: TabId, dest_window: WindowId, index: usize) {
    let Some(app) = PyTTYApplication::get() else {
        return;
    };
    let Some((source_win, source_view, page)) = find_tab_in_app(&app, tab) else {
        return;
    };
    if source_win.id() == Some(dest_window) {
        return;
    }
    let Some(dest_win) = app.window(dest_window) else {
        return;
    };
    let dest_view = dest_win.tab_view();
    let pos = index.min(dest_view.n_pages().max(0) as usize) as i32;
    source_view.transfer_page(&page, &dest_view, pos);
}

/// Moves a sole tab dragged via [`SingleTabDrag`] into `space` of `dest_window`.
pub(super) fn transfer_single_tab_to_space(tab: TabId, dest_window: WindowId, space: SpaceId) {
    transfer_single_tab_to_target(tab, dest_window, space, SpaceDropTarget::Space(space));
}

pub(super) fn transfer_single_tab_to_target(
    tab: TabId,
    dest_window: WindowId,
    space: SpaceId,
    target: SpaceDropTarget,
) {
    let allowed = match target {
        SpaceDropTarget::Space(space) => {
            with_ws(|ws| ws.move_tab_to_space_unavailable(tab, space)).is_none()
        }
        SpaceDropTarget::Tab(target_tab) => {
            with_ws(|ws| ws.can_reorder_tab_to_tab(tab, target_tab))
        }
        // No page moves for a split: the core moves the panes.
        SpaceDropTarget::Pane(..) => false,
    };
    if !allowed {
        return;
    }
    let Some(app) = PyTTYApplication::get() else {
        return;
    };
    let Some((_, source_view, page)) = find_tab_in_app(&app, tab) else {
        return;
    };
    let Some(dest_win) = app.window(dest_window) else {
        return;
    };
    let Some(dest_view) = dest_win.view_of_space(space) else {
        return;
    };
    app.set_space_drop(Some(SpaceDrop {
        page: page.clone(),
        to: Some(target),
        transfer: true,
    }));
    source_view.transfer_page(&page, &dest_view, dest_view.n_pages());
    // The page landed (`on_page_attached`), which takes the drop.
    app.set_space_drop(None);
}

/// Drains workspace events on the next main-loop turn (from inside view signal handlers).
fn idle_pump() {
    glib::idle_add_local_once(|| {
        if let Some(app) = PyTTYApplication::get() {
            app.pump();
        }
    });
}

/// Keeps the key that the core holds (`Workspace::held_key`) from the widgets of `widget`
/// that are no terminal: GTK gives the repeats of a held key to the widget with the focus,
/// so a held second key of a sequence that opens a text field (Rename Space, the palette)
/// would type its letter there. The release of the key ends the hold in the core. On the
/// window, and on each dialog with a text field: a dialog can get its keys apart from the
/// window.
pub fn keep_held_key_from_fields(widget: &impl IsA<gtk::Widget>) {
    fn held(ctl: &gtk::EventControllerKey) -> Option<pytty_core::KeyCode> {
        let event = ctl.current_event()?.downcast::<gdk::KeyEvent>().ok()?;
        let focus = ctl.widget()?.root()?.focus();
        if focus.is_some_and(|f| f.ancestor(TerminalWidget::static_type()).is_some()) {
            return None;
        }
        let code = keys::key_event(&event, KeyAction::Press).code;
        (with_ws(|ws| ws.held_key()) == Some(code)).then_some(code)
    }
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(|ctl, _, _, _| match held(ctl) {
        Some(_) => glib::Propagation::Stop,
        None => glib::Propagation::Proceed,
    });
    keys.connect_key_released(|ctl, _, _, _| {
        if let Some(code) = held(ctl) {
            with_ws(|ws| ws.held_key_released(code));
        }
    });
    widget.add_controller(keys);
}

#[cfg(test)]
mod tests {
    use super::*;
    use pytty_core::window_placement::{WindowPlaces, WindowScreen};
    use pytty_core::workspace::WindowFrame;

    #[test]
    fn the_tab_that_moved_is_not_a_tab_that_it_passed() {
        assert_eq!(moved_tab(&[0, 1, 2], 1), None);
        assert_eq!(moved_tab(&[], 0), None);
        // To the end and to the start.
        assert_eq!(moved_tab(&[0, 2, 3, 1], 3), Some(3));
        assert_eq!(moved_tab(&[3, 0, 1, 2], 0), Some(0));
        // One place: the active tab, on each side.
        assert_eq!(moved_tab(&[1, 0], 0), Some(0));
        assert_eq!(moved_tab(&[1, 0], 1), Some(1));
        // A tab that is not active moves.
        assert_eq!(moved_tab(&[1, 2, 0], 0), Some(2));
    }

    /// A monitor of the GNOME harness as GDK gives it: no serial.
    fn gdk_screen(connector: &str, x: i32) -> WindowScreen {
        let geometry = gdk::Rectangle::new(x, 0, 1600, 1000);
        let (vendor, product) = (Some("MetaVendor"), Some("MetaVirtualMonitor"));
        super::super::quick::window_screen(Some(connector), vendor, product, geometry, 2.0)
    }

    fn frame(width: f64, height: f64) -> WindowFrame {
        WindowFrame {
            x: 200.0,
            y: 150.0,
            width,
            height,
        }
    }

    fn place(state: WindowState, width: f64, screen: Option<&WindowScreen>) -> WindowPlace {
        WindowPlace {
            state,
            frame: Some(frame(width, 670.0)),
            screen: screen.cloned(),
            ..WindowPlace::default()
        }
    }

    #[test]
    fn each_window_opens_with_the_size_and_state_of_its_place_on_the_gdk_monitors() {
        use WindowState::{Fullscreen, Maximized, Normal};
        let screens = [gdk_screen("Meta-0", 0), gdk_screen("Meta-1", 1600)];
        // As the extension saved it, with a serial that GDK does not have.
        let home = WindowScreen {
            serial: "0x01".into(),
            ..gdk_screen("Meta-1", 1600)
        };
        // Another monitor on the same connector: not connected.
        let gone = WindowScreen {
            vendor: "AUS".into(),
            product: "PA32QCV".into(),
            ..home.clone()
        };
        let opening = |home: WindowPlace, away: Option<WindowPlace>| {
            opening_size_state(&WindowPlaces::new(home, away).opening(&screens))
        };
        // O1: the home screen is connected.
        assert_eq!(
            opening(place(Maximized, 1072.0, Some(&home)), None),
            (Some((1072, 670)), Maximized)
        );
        // O2: it is not, the screen of the temporary place is.
        let away = place(Fullscreen, 800.0, Some(&home));
        assert_eq!(
            opening(place(Normal, 1072.0, Some(&gone)), Some(away)),
            (Some((800, 670)), Fullscreen)
        );
        // O3: neither is: GTK's natural size, normal.
        assert_eq!(
            opening(place(Maximized, 1072.0, Some(&gone)), None),
            (None, Normal)
        );
        // O4: a place with no screen: its size and state.
        assert_eq!(
            opening(place(Maximized, 1072.0, None), None),
            (Some((1072, 670)), Maximized)
        );
        // O6: a new window.
        assert_eq!(opening(WindowPlace::default(), None), (None, Normal));
    }

    #[test]
    fn track_reports_only_a_size_so_gtk_never_changes_a_place_with_a_screen() {
        let report = size_report((900, 600));
        assert_eq!(
            report,
            PlaceReport::Size {
                width: 900.0,
                height: 600.0
            }
        );
        let screens = [gdk_screen("Meta-0", 0)];
        let on_screen = place(WindowState::Normal, 1072.0, Some(&screens[0]));
        let mut places = WindowPlaces::new(on_screen.clone(), None);
        places.report(&report, &screens);
        assert_eq!(places.home, on_screen);
        // With no screen the size follows GTK and the position stays.
        let mut places = WindowPlaces::new(place(WindowState::Normal, 1072.0, None), None);
        places.report(&report, &screens);
        assert_eq!(places.home.frame, Some(frame(900.0, 600.0)));
    }

    #[test]
    fn placement_line_has_the_saved_size_the_size_the_state_and_the_screen() {
        let line = placement_line(
            Some(WindowId::from_raw(3)),
            "at map",
            Some((2005.0, 1660.0)),
            (1920, 1131),
            WindowState::Normal,
            Some("eDP-1"),
        );
        assert_eq!(
            line,
            "window 3 at map: saved 2005x1660, size 1920x1131, normal, screen eDP-1"
        );
    }

    #[test]
    fn placement_line_of_a_new_window_on_no_known_screen() {
        let line = |state| placement_line(None, "1 s after map", None, (800, 600), state, None);
        assert_eq!(
            line(WindowState::Maximized),
            "window - 1 s after map: saved none, size 800x600, maximized, screen none"
        );
        assert!(line(WindowState::Fullscreen).contains(", fullscreen, "));
    }

    #[test]
    fn drop_tab_index_places_before_first_tab_past_x() {
        assert_eq!(drop_tab_index(10.0, &[]), 0);
        assert_eq!(drop_tab_index(49.0, &[50.0]), 0);
        assert_eq!(drop_tab_index(50.0, &[50.0]), 1);
        assert_eq!(drop_tab_index(51.0, &[50.0]), 1);
        assert_eq!(drop_tab_index(10.0, &[50.0, 150.0, 250.0]), 0);
        assert_eq!(drop_tab_index(120.0, &[50.0, 150.0, 250.0]), 1);
        assert_eq!(drop_tab_index(200.0, &[50.0, 150.0, 250.0]), 2);
        assert_eq!(drop_tab_index(300.0, &[50.0, 150.0, 250.0]), 3);
    }
}
