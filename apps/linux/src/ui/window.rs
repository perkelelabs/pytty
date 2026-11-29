//! `KukkaWindow`: the native window of one core window. `AdwTabView` pages mirror the core's
//! tabs (order, titles, selection); user gestures on the tab bar (select, close, reorder,
//! drag between windows or out, overview "new tab") go to the core, and the next
//! `LayoutChanged` brings the view in line. The window's pinned pane sits next to the tab
//! view (`PinnedSplit`), outside every page.

use std::cell::{Cell, OnceCell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, gio, glib};
use kukka_core::{
    Action, KeyAction, LayoutNode, LayoutNodeKind, PaneId, SearchCase, SearchQuery, SearchStatus,
    TabId, TabSnapshot, WindowId,
};

use super::app::{KukkaApplication, with_ws};
use super::pinned::PinnedSplit;
use super::tab::TabContent;
use super::terminal::TerminalWidget;
use super::{keys, menus};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct KukkaWindow {
        pub id: Cell<Option<WindowId>>,
        pub tab_view: OnceCell<adw::TabView>,
        /// The tab view and, next to it, the pinned pane.
        pub pinned: OnceCell<PinnedSplit>,
        pub overview: OnceCell<adw::TabOverview>,
        pub toasts: OnceCell<adw::ToastOverlay>,
        pub title: OnceCell<adw::WindowTitle>,
        pub menu_button: OnceCell<gtk::MenuButton>,
        pub banner: OnceCell<adw::Banner>,
        pub find_bar: OnceCell<gtk::SearchBar>,
        pub find_entry: OnceCell<gtk::SearchEntry>,
        pub find_status: OnceCell<gtk::Label>,
        pub find_regex: OnceCell<gtk::ToggleButton>,
        pub find_case: OnceCell<gtk::ToggleButton>,
        pub find_pane: Cell<Option<PaneId>>,
        /// Set while applying a snapshot, so view signals are not sent back to the core.
        pub syncing: Cell<bool>,
        /// The tab strip or overview is tracking a press or transferring a page.
        pub tab_dragging: Cell<bool>,
        /// The core already closed this window (or was told to).
        pub core_closed: Cell<bool>,
        /// Page whose tab context menu is open; `None` means the selected page.
        pub menu_page: RefCell<Option<adw::TabPage>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for KukkaWindow {
        const NAME: &'static str = "KukkaWindow";
        type Type = super::KukkaWindow;
        type ParentType = adw::ApplicationWindow;
    }

    impl ObjectImpl for KukkaWindow {}
    impl WidgetImpl for KukkaWindow {}
    impl WindowImpl for KukkaWindow {}
    impl ApplicationWindowImpl for KukkaWindow {}
    impl AdwApplicationWindowImpl for KukkaWindow {}
}

glib::wrapper! {
    pub struct KukkaWindow(ObjectSubclass<imp::KukkaWindow>)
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

impl KukkaWindow {
    pub fn new(app: &KukkaApplication, id: WindowId) -> Self {
        let win = Self::new_pending(app);
        win.imp().id.set(Some(id));
        win
    }

    /// A window the core does not know yet: the target of a tab drag-out. It adopts the core
    /// window that `move_tab_to` creates when the page lands (see `on_page_attached`).
    pub fn new_pending(app: &KukkaApplication) -> Self {
        let win: Self = glib::Object::builder()
            .property("application", app)
            .property("title", "kukka")
            .build();
        win.build_ui();
        win.setup_actions();
        // The close button is the `close_window` action: the core closes the window (asking
        // first, `AppUi::ConfirmClose`, when programs still run) and `WindowClosed` destroys it.
        win.connect_close_request(|win| {
            let imp = win.imp();
            if win.hides_on_close() || imp.core_closed.get() || imp.id.get().is_none() {
                return glib::Propagation::Proceed;
            }
            match win.focused_pane() {
                Some(pane) => {
                    glib::idle_add_local_once(glib::clone!(
                        #[weak]
                        win,
                        move || win.perform("close_window", Some(pane))
                    ));
                    glib::Propagation::Stop
                }
                None => {
                    win.close_and_forget();
                    glib::Propagation::Proceed
                }
            }
        });
        // Remember the size for session restore (Wayland gives clients no position).
        let track = |win: &Self| {
            if let Some(id) = win.id() {
                let (width, height) = win.default_size();
                let frame = kukka_core::workspace::WindowFrame {
                    x: 0.0,
                    y: 0.0,
                    width: width.into(),
                    height: height.into(),
                };
                with_ws(|ws| ws.set_window_frame(id, frame));
            }
        };
        win.connect_default_width_notify(track);
        win.connect_default_height_notify(track);
        win.connect_is_active_notify(|win| {
            if let Some(id) = win.imp().id.get() {
                let active = win.is_active();
                with_ws(|ws| ws.set_window_focused(id, active));
            }
        });
        win
    }

    pub fn id(&self) -> Option<WindowId> {
        self.imp().id.get()
    }

    /// A window without panes closes: tell the core and forget the mapping.
    fn close_and_forget(&self) {
        let imp = self.imp();
        if !imp.core_closed.replace(true)
            && let (Some(id), Some(app)) = (imp.id.get(), KukkaApplication::get())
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

    pub fn toast(&self, message: &str) {
        self.imp()
            .toasts
            .get()
            .expect("built")
            .add_toast(adw::Toast::new(message));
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

    /// The terminal of the core's focused pane.
    pub fn focused_terminal(&self) -> Option<TerminalWidget> {
        let pane = self.focused_pane()?;
        let pinned = self.pinned_split();
        pinned
            .group()
            .and_then(|group| group.terminal(pane))
            .or_else(|| self.tab_contents().iter().find_map(|t| t.terminal(pane)))
    }

    /// Moves keyboard focus to the core's focused pane.
    fn focus_terminal(&self) {
        if let Some(term) = self.focused_terminal()
            && !term.has_focus()
        {
            term.grab_focus();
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

    pub fn tab_view(&self) -> &adw::TabView {
        self.imp().tab_view.get().expect("built")
    }

    fn pages(&self) -> Vec<adw::TabPage> {
        let pages = self.tab_view().pages();
        (0..pages.n_items())
            .filter_map(|i| pages.item(i).and_downcast::<adw::TabPage>())
            .collect()
    }

    fn tab_contents(&self) -> Vec<TabContent> {
        self.pages()
            .iter()
            .filter_map(|p| p.child().downcast().ok())
            .collect()
    }

    fn page_of(&self, tab: TabId) -> Option<adw::TabPage> {
        self.pages().into_iter().find(|p| {
            p.child()
                .downcast::<TabContent>()
                .ok()
                .and_then(|c| c.tab())
                == Some(tab)
        })
    }

    /// Mirrors the core snapshot: tabs, their order, titles, panes and the selection.
    pub fn sync(&self) {
        let Some(snapshot) = self.id().and_then(|id| with_ws(|ws| ws.snapshot(id))) else {
            return;
        };
        let Some(active) = snapshot.tabs.get(snapshot.active_tab) else {
            return;
        };
        let imp = self.imp();
        let view = self.tab_view();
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
        let tabs = self.tab_contents();
        let mut lost_panes = Vec::new();
        for tab in &tabs {
            for pane in &snapshot.pinned {
                if let Some(view) = tab.take_pane(*pane) {
                    lost_panes.push(tab.tab());
                    spare.push(view);
                }
            }
        }
        group.sync(active, nodes, true, &mut spare);
        for (index, tab) in snapshot.tabs.iter().enumerate() {
            let page = self
                .page_of(tab.id)
                .unwrap_or_else(|| view.insert(&TabContent::new(tab.id), index as i32));
            if view.page_position(&page) != index as i32 {
                view.reorder_page(&page, index as i32);
            }
            page.set_title(&tab.title);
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
        for page in self.pages() {
            let tab = page
                .child()
                .downcast::<TabContent>()
                .ok()
                .and_then(|c| c.tab());
            if !snapshot.tabs.iter().any(|t| Some(t.id) == tab) {
                view.close_page(&page);
            }
        }
        if let Some(page) = snapshot
            .tabs
            .get(snapshot.active_tab)
            .and_then(|t| self.page_of(t.id))
        {
            view.set_selected_page(&page);
        }
        imp.syncing.set(false);
        self.sync_titles();
        self.sync_toggles();
        // Focus once new pane views are mapped; keep it in the find bar while searching.
        glib::idle_add_local_once(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move || {
                if !win
                    .imp()
                    .find_bar
                    .get()
                    .is_some_and(gtk::SearchBar::is_search_mode)
                {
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
        for tab in &snapshot.tabs {
            if let Some(page) = self.page_of(tab.id) {
                page.set_title(&tab.title);
            }
        }
        if let Some(active) = snapshot.tabs.get(snapshot.active_tab) {
            self.set_title(Some(&active.title));
            self.imp()
                .title
                .get()
                .expect("built")
                .set_title(&active.title);
        }
    }

    /// `pane`'s status changed: its tab shows it. The pinned pane is in no tab (and always
    /// in view), so it marks none.
    pub fn refresh_pane_status(&self, pane: PaneId) {
        let page = self.pages().into_iter().find(|p| {
            p.child()
                .downcast::<TabContent>()
                .ok()
                .is_some_and(|c| c.terminal(pane).is_some())
        });
        if let Some(page) = page {
            self.refresh_page_status(&page);
        }
    }

    /// A tab's indicator, from its panes' status (OSC 7501 / 21337 records and OSC 9;4
    /// progress): the most urgent wins. Blocked and done tabs also ask for attention while
    /// not selected.
    fn refresh_page_status(&self, page: &adw::TabPage) {
        use kukka_core::{ProgramState, Progress};
        let Ok(content) = page.child().downcast::<TabContent>() else {
            return;
        };
        let panes: Vec<PaneId> = content
            .terminals()
            .iter()
            .filter_map(TerminalWidget::pane)
            .collect();
        let statuses: Vec<kukka_core::PaneStatus> = with_ws(|ws| {
            panes
                .iter()
                .filter_map(|p| ws.session(*p).map(|s| s.status()))
                .collect()
        });
        // (rank, icon, spinner, tooltip): lower rank is more urgent.
        let mut best: Option<(u8, Option<&str>, bool, String)> = None;
        for status in &statuses {
            let describe = |r: &kukka_core::ProgramRecord, fallback: &str| {
                let parts: Vec<&str> = [r.app.as_deref(), r.title.as_deref(), r.msg.as_deref()]
                    .into_iter()
                    .flatten()
                    .collect();
                if parts.is_empty() {
                    fallback.to_owned()
                } else {
                    parts.join(": ")
                }
            };
            let candidate = match (status.attention(), status.progress) {
                (Some(r), _) if r.state == ProgramState::Blocked => Some((
                    0,
                    Some("dialog-question-symbolic"),
                    false,
                    describe(r, "Waiting for you"),
                )),
                (Some(r), _) if r.state == ProgramState::Error => Some((
                    1,
                    Some("dialog-error-symbolic"),
                    false,
                    describe(r, "Failed"),
                )),
                (_, Some(Progress::Error(_))) => {
                    Some((1, Some("dialog-error-symbolic"), false, "Failed".to_owned()))
                }
                (Some(r), _) if r.state == ProgramState::Done => {
                    Some((2, Some("emblem-ok-symbolic"), false, describe(r, "Done")))
                }
                (Some(r), _) if r.state == ProgramState::Working => {
                    Some((3, None, true, describe(r, "Working")))
                }
                (_, Some(Progress::Set(n))) => Some((3, None, true, format!("{n}%"))),
                (_, Some(Progress::Indeterminate)) => Some((3, None, true, String::new())),
                _ => None,
            };
            if let Some(c) = candidate
                && best.as_ref().is_none_or(|b| c.0 < b.0)
            {
                best = Some(c);
            }
        }
        let (rank, icon, spinner, tooltip) = best.unwrap_or((u8::MAX, None, false, String::new()));
        page.set_loading(spinner);
        page.set_indicator_icon(icon.map(gio::ThemedIcon::new).as_ref());
        page.set_indicator_tooltip(&tooltip);
        page.set_needs_attention(rank <= 2 && !page.is_selected());
    }

    /// Shows config problems (`path:line:column: message`) in a banner; empty hides it.
    pub fn show_diagnostics(&self, diagnostics: &[String]) {
        let banner = self.imp().banner.get().expect("built");
        match diagnostics {
            [] => banner.set_revealed(false),
            [one] => banner.set_title(one),
            [first, rest @ ..] => banner.set_title(&format!("{first} (and {} more)", rest.len())),
        }
        banner.set_revealed(!diagnostics.is_empty());
    }

    /// `window.opacity` below 1 needs a transparent window background behind the panes.
    fn apply_opacity(&self) {
        if with_ws(|ws| ws.config().window.opacity) < 1.0 {
            self.add_css_class("kukka-translucent");
        } else {
            self.remove_css_class("kukka-translucent");
        }
    }

    /// Config reloaded: menus show the new shortcuts, terminals pick up fonts and padding.
    pub fn config_changed(&self) {
        let imp = self.imp();
        self.apply_opacity();
        imp.menu_button
            .get()
            .expect("built")
            .set_menu_model(Some(&menus::primary()));
        self.tab_view().set_menu_model(Some(&menus::tab_context()));
        self.terminals()
            .iter()
            .for_each(TerminalWidget::config_changed);
    }

    pub fn show_find(&self, pane: PaneId) {
        let imp = self.imp();
        imp.find_pane.set(Some(pane));
        imp.find_bar.get().expect("built").set_search_mode(true);
        imp.find_entry.get().expect("built").grab_focus();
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

    /// A pane rendered a new frame: refresh the match count while it is being searched.
    pub fn pane_rendered(&self, pane: PaneId, session: &kukka_core::Session) {
        if self.imp().find_pane.get() == Some(pane)
            && session.search_active()
            && let Ok(status) = session.search_status()
        {
            self.update_find(&status);
        }
    }

    /// Fills the find bar as a user would (debug scripts).
    pub fn find_text(&self, pattern: &str, regex: bool) {
        let imp = self.imp();
        if !imp.find_bar.get().expect("built").is_search_mode()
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
        if error {
            label.add_css_class("error");
        } else {
            label.remove_css_class("error");
        }
    }

    /// Runs the find bar's query (pattern, regex and case toggles) on the searched pane.
    fn search(&self) {
        let imp = self.imp();
        let Some(pane) = imp.find_pane.get().or_else(|| self.focused_pane()) else {
            return;
        };
        let active = imp.find_bar.get().expect("built").is_search_mode();
        let query = SearchQuery {
            pattern: if active {
                imp.find_entry.get().expect("built").text().into()
            } else {
                String::new()
            },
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
        let tab_view = adw::TabView::new();
        // Tab shortcuts are the core's (next_tab, select_tab:N, move_tab...).
        tab_view.set_shortcuts(adw::TabViewShortcuts::empty());
        tab_view.set_menu_model(Some(&menus::tab_context()));

        let title = adw::WindowTitle::new("kukka", "");
        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&title));
        header.pack_start(
            &gtk::Button::builder()
                .icon_name("tab-new-symbolic")
                .action_name("win.do")
                .action_target(&"new_tab".to_variant())
                .tooltip_text("New Tab")
                .build(),
        );
        let menu_button = gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .menu_model(&menus::primary())
            .primary(true)
            .tooltip_text("Main Menu")
            .build();
        header.pack_end(&menu_button);
        header.pack_end(
            &adw::TabButton::builder()
                .view(&tab_view)
                .action_name("win.tab-overview")
                .build(),
        );

        let tab_bar = adw::TabBar::builder()
            .view(&tab_view)
            .autohide(true)
            .build();
        // A pane dragged by its title bar over a tab selects that tab, to be dropped on a pane there.
        tab_bar.setup_extra_drop_target(
            gtk::gdk::DragAction::MOVE,
            &[super::pane::PaneDrag::static_type()],
        );
        let banner = adw::Banner::builder()
            .button_label("Open Configuration")
            .use_markup(false)
            .build();
        banner.set_action_name(Some("win.do"));
        banner.set_action_target_value(Some(&"open_config".to_variant()));
        let find_bar = self.build_find_bar();
        let toasts = adw::ToastOverlay::new();
        let pinned = PinnedSplit::new(&tab_view);
        toasts.set_child(Some(&pinned));

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.add_top_bar(&tab_bar);
        toolbar.add_top_bar(&banner);
        toolbar.add_top_bar(&find_bar);
        toolbar.set_content(Some(&toasts));

        let overview = adw::TabOverview::builder()
            .view(&tab_view)
            .child(&toolbar)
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
        self.track_tab_drags(&overview, &tab_bar, &tab_view);

        tab_view.connect_selected_page_notify(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |view| {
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
                    && let Some(tab_id) = tab.tab()
                {
                    with_ws(|ws| ws.select_tab(id, tab_id));
                    idle_pump();
                }
            }
        ));
        tab_view.connect_close_page(glib::clone!(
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
        tab_view.connect_page_reordered(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |_, page, position| win.on_page_reordered(page, position)
        ));
        tab_view.connect_page_attached(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |_, page, position| win.on_page_attached(page, position)
        ));
        tab_view.connect_create_window(glib::clone!(
            #[weak(rename_to = win)]
            self,
            #[upgrade_or]
            None,
            move |_| {
                let app = win.application().and_downcast::<KukkaApplication>()?;
                let target = KukkaWindow::new_pending(&app);
                target.present();
                Some(target.tab_view().clone())
            }
        ));
        tab_view.connect_setup_menu(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |_, page| {
                win.imp().menu_page.replace(page.cloned());
            }
        ));

        // Shortcuts while focus is outside a terminal (header bar buttons, tab bar).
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
                if with_ws(|ws| ws.lookup_key(&key)).is_some()
                    && with_ws(|ws| ws.key(pane, &key)).unwrap_or(false)
                {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
        ));
        self.add_controller(keys);

        imp.tab_view.set(tab_view).expect("once");
        imp.pinned.set(pinned).expect("once");
        imp.overview.set(overview).expect("once");
        imp.toasts.set(toasts).expect("once");
        imp.title.set(title).expect("once");
        imp.menu_button.set(menu_button).expect("once");
        imp.banner.set(banner).expect("once");
        self.apply_opacity();
    }

    fn build_find_bar(&self) -> gtk::SearchBar {
        let imp = self.imp();
        let entry = gtk::SearchEntry::builder()
            .hexpand(true)
            .placeholder_text("Find in terminal")
            .build();
        let status = gtk::Label::builder()
            .css_classes(["dim-label", "numeric"])
            .ellipsize(gtk::pango::EllipsizeMode::End)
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
        let button = |icon: &str, tooltip: &str, id: &str| {
            gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tooltip)
                .action_name("win.do")
                .action_target(&id.to_variant())
                .build()
        };
        let nav = gtk::Box::builder().css_classes(["linked"]).build();
        nav.append(&button("go-up-symbolic", "Find Previous", "find_previous"));
        nav.append(&button("go-down-symbolic", "Find Next", "find_next"));
        let row = gtk::Box::builder().spacing(6).build();
        row.append(&entry);
        row.append(&status);
        row.append(&regex);
        row.append(&case);
        row.append(&nav);
        let bar = gtk::SearchBar::builder()
            .child(&adw::Clamp::builder().maximum_size(640).child(&row).build())
            .show_close_button(true)
            .build();
        bar.connect_entry(&entry);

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
        bar.connect_search_mode_enabled_notify(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |bar| {
                if !bar.is_search_mode() {
                    win.search();
                    win.imp().find_pane.set(None);
                    win.focus_terminal();
                }
            }
        ));
        imp.find_bar.set(bar.clone()).expect("once");
        imp.find_entry.set(entry).expect("once");
        imp.find_status.set(status).expect("once");
        imp.find_regex.set(regex).expect("once");
        imp.find_case.set(case).expect("once");
        bar
    }

    /// libadwaita reorders locally before starting a transfer between windows. Observe
    /// the press without claiming it, and let its drop handler report the final index.
    fn track_tab_drags(&self, overview: &adw::TabOverview, bar: &adw::TabBar, view: &adw::TabView) {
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
        view.connect_is_transferring_page_notify(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |view| {
                if view.is_transferring_page() {
                    win.set_tab_dragging(true);
                } else {
                    win.finish_tab_gesture();
                }
            }
        ));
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
                if !win.tab_view().is_transferring_page() {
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
        let Some(app) = KukkaApplication::get() else {
            return;
        };
        match self.id() {
            Some(id) => {
                with_ws(|ws| ws.move_tab_to(tab, Some(id), position.max(0) as usize));
            }
            None => {
                if let Some(id) = with_ws(|ws| ws.move_tab_to(tab, None, 0)) {
                    self.imp().id.set(Some(id));
                    app.adopt_window(id, self);
                }
            }
        }
        idle_pump();
    }

    /// Moves a tab into a new window, keeping its page and pane views.
    fn move_to_new_window(&self, page: &adw::TabPage) {
        let Some(app) = KukkaApplication::get() else {
            return;
        };
        let target = KukkaWindow::new_pending(&app);
        target.present();
        self.tab_view().transfer_page(page, target.tab_view(), 0);
    }

    fn perform(&self, id: &str, pane: Option<PaneId>) {
        if let Some(app) = KukkaApplication::get() {
            app.perform(id, pane.or_else(|| self.focused_pane()));
        }
    }

    fn setup_actions(&self) {
        type Entry = gio::ActionEntry<KukkaWindow>;
        let string = Some(glib::VariantTy::STRING);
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
            Entry::builder("tab-overview")
                .activate(|win: &Self, _, _| {
                    let overview = win.imp().overview.get().expect("built");
                    overview.set_open(!overview.is_open());
                })
                .build(),
        ]);
    }
}

fn tab_of(page: &adw::TabPage) -> Option<TabId> {
    page.child().downcast::<TabContent>().ok()?.tab()
}

/// Drains workspace events on the next main-loop turn (from inside view signal handlers).
fn idle_pump() {
    glib::idle_add_local_once(|| {
        if let Some(app) = KukkaApplication::get() {
            app.pump();
        }
    });
}
