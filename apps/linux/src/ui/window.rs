//! `KukkaWindow`: the native window of one core window. `AdwTabView` pages mirror the core's
//! tabs (order, titles, selection); user gestures on the tab bar (select, close, reorder,
//! drag between windows or out, overview "new tab") go to the core, and the next
//! `LayoutChanged` brings the view in line.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gio, glib};
use kukka_core::config::{ProblemBanner, ProblemFix};
use kukka_core::workspace::WindowState;
use kukka_core::{
    Action, KeyAction, PaneId, SearchCase, SearchQuery, SearchStatus, TabId, WindowId,
};

use super::app::{KukkaApplication, with_ws};
use super::config_banner::{BannerActions, ConfigBanner};
use super::find_panel::FindPanel;
use super::tab::TabContent;
use super::terminal::TerminalWidget;
use super::{keys, menus, preferences, problems_page};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct KukkaWindow {
        pub id: Cell<Option<WindowId>>,
        pub tab_view: OnceCell<adw::TabView>,
        pub overview: OnceCell<adw::TabOverview>,
        pub toasts: OnceCell<adw::ToastOverlay>,
        pub title: OnceCell<adw::WindowTitle>,
        pub menu_button: OnceCell<gtk::MenuButton>,
        pub banner: OnceCell<Rc<ConfigBanner>>,
        pub find_panel: OnceCell<FindPanel>,
        pub find_entry: OnceCell<gtk::SearchEntry>,
        pub find_status: OnceCell<gtk::Label>,
        pub find_regex: OnceCell<gtk::ToggleButton>,
        pub find_case: OnceCell<gtk::ToggleButton>,
        pub find_pane: Cell<Option<PaneId>>,
        /// Set while applying a snapshot, so view signals are not sent back to the core.
        pub syncing: Cell<bool>,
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
        // The close button goes to the core (`KukkaApplication::request_close`): it closes the
        // window (asking first, `AppUi::ConfirmClose`, when programs still run) and
        // `WindowClosed` destroys it.
        win.connect_close_request(|win| {
            let imp = win.imp();
            if win.hides_on_close() || imp.core_closed.get() {
                return glib::Propagation::Proceed;
            }
            let Some(id) = imp.id.get() else {
                return glib::Propagation::Proceed;
            };
            match (win.focused_pane(), KukkaApplication::get()) {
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
        // Maximized and full screen are states: GTK keeps the normal size in the default
        // size meanwhile.
        let track_state = |win: &Self| {
            if let Some(id) = win.id() {
                let state = if win.is_fullscreen() {
                    WindowState::Fullscreen
                } else if win.is_maximized() {
                    WindowState::Maximized
                } else {
                    WindowState::Normal
                };
                with_ws(|ws| ws.set_window_state(id, state));
            }
        };
        win.connect_maximized_notify(track_state);
        win.connect_fullscreened_notify(track_state);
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

    /// Shows `message` as plain text (it can come from a program in the terminal).
    pub fn toast(&self, message: &str) {
        self.imp().toasts.get().expect("built").add_toast(
            adw::Toast::builder()
                .title(message)
                .use_markup(false)
                .build(),
        );
    }

    pub fn terminals(&self) -> Vec<TerminalWidget> {
        self.tab_contents()
            .iter()
            .flat_map(TabContent::terminals)
            .collect()
    }

    /// The terminal of the core's focused pane.
    pub fn focused_terminal(&self) -> Option<TerminalWidget> {
        let pane = self.focused_pane()?;
        self.tab_contents().iter().find_map(|t| t.terminal(pane))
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

    fn current_tab(&self) -> Option<TabContent> {
        self.tab_view().selected_page()?.child().downcast().ok()
    }

    /// Mirrors the core snapshot: tabs, their order, titles, panes and the selection.
    pub fn sync(&self) {
        let Some(snapshot) = self.id().and_then(|id| with_ws(|ws| ws.snapshot(id))) else {
            return;
        };
        let imp = self.imp();
        let view = self.tab_view();
        imp.syncing.set(true);
        for (index, tab) in snapshot.tabs.iter().enumerate() {
            let page = self
                .page_of(tab.id)
                .unwrap_or_else(|| view.insert(&TabContent::new(tab.id), index as i32));
            if view.page_position(&page) != index as i32 {
                view.reorder_page(&page, index as i32);
            }
            page.set_title(&tab.title);
            if let Ok(content) = page.child().downcast::<TabContent>() {
                content.sync(tab);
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
        // The searched pane closed: the find panel closes too.
        if let Some(pane) = imp.find_pane.get()
            && !self.terminals().iter().any(|t| t.pane() == Some(pane))
        {
            self.close_find();
        }
        // Focus once new pane views are mapped; keep it in the find panel while it has it.
        glib::idle_add_local_once(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move || {
                if !win.find_has_focus()
                    && let Some(tab) = win.current_tab()
                {
                    tab.focus_terminal();
                }
            }
        ));
    }

    /// Tab titles follow the focused pane's terminal title (or a user-set title).
    pub fn sync_titles(&self) {
        let Some(snapshot) = self.id().and_then(|id| with_ws(|ws| ws.snapshot(id))) else {
            return;
        };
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

    /// The tab indicator for the tab holding `pane`, from its panes' status (OSC 7501 /
    /// 21337 records and OSC 9;4 progress): the most urgent wins. Blocked and done tabs also
    /// ask for attention while not selected.
    pub fn refresh_pane_status(&self, pane: PaneId) {
        use kukka_core::{ProgramState, Progress};
        let Some(page) = self.pages().into_iter().find(|p| {
            p.child()
                .downcast::<TabContent>()
                .ok()
                .is_some_and(|c| c.terminal(pane).is_some())
        }) else {
            return;
        };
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

    /// The find action in `pane`: the find panel shows over the pane's top right corner. A
    /// focus move leaves the panel where it is; the find action in another pane moves it
    /// there, with its text, and the highlights of the pane it leaves go (ADR 0003).
    pub fn show_find(&self, pane: PaneId) {
        let imp = self.imp();
        let previous = imp.find_pane.replace(Some(pane));
        let panel = imp.find_panel.get().expect("built");
        if let Some(tab) = self
            .tab_contents()
            .into_iter()
            .find(|t| t.terminal(pane).is_some())
        {
            tab.set_find_panel(Some((pane, panel.upcast_ref())));
        }
        imp.find_entry.get().expect("built").grab_focus();
        if let Some(old) = previous.filter(|old| *old != pane) {
            let _ = with_ws(|ws| ws.search_query(old, &SearchQuery::default()));
            panel.set_see_through(false);
            self.search();
        }
    }

    /// Escape or the close button: the find panel goes, the search of its pane ends and the
    /// focus goes back to the terminal.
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
        // The next search starts with an empty field.
        imp.find_entry.get().expect("built").set_text("");
        let _ = with_ws(|ws| ws.search_query(pane, &SearchQuery::default()));
        self.set_find_label("", false);
        if let Some(tab) = self.current_tab() {
            tab.focus_terminal();
        }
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
    pub fn pane_rendered(&self, pane: PaneId, session: &kukka_core::Session) {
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
        let banner = self.build_banner();
        // Not a bar: the tab of the searched pane shows it over that pane (ADR 0003).
        self.build_find_panel();
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&tab_view));

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.add_top_bar(&tab_bar);
        toolbar.add_top_bar(&banner.root);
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
        // The tab of the searched pane closes or goes to another window: the find panel in
        // it closes.
        tab_view.connect_page_detached(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |_, page, _| {
                let content = page.child().downcast::<TabContent>().ok();
                if content.and_then(|c| c.find_pane()).is_some() {
                    win.close_find();
                }
            }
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
        imp.overview.set(overview).expect("once");
        imp.toasts.set(toasts).expect("once");
        imp.title.set(title).expect("once");
        imp.menu_button.set(menu_button).expect("once");
        if imp.banner.set(banner).is_err() {
            unreachable!("the window builds its banner once");
        }
        self.apply_opacity();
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
                if let (Some(win), Some(app)) = (win.upgrade(), KukkaApplication::get()) {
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

    /// Applies `fix` to the config file; a problem shows as a toast. `ConfigReloaded` updates
    /// the banner of every window.
    fn fix_config_problem(&self, fix: &ProblemFix) {
        let result = with_ws(|ws| ws.fix_config_problem(fix));
        if let Some(app) = KukkaApplication::get() {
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

    /// A new tab of this window, or a new window, with profile `profile`.
    fn open_with_profile(&self, action: Action, profile: &str) {
        let pane = self.focused_pane();
        if let Err(err) = with_ws(|ws| ws.open_with_profile(action, pane, profile)) {
            glib::g_warning!("kukka", "{action:?} with profile {profile}: {err}");
        }
        if let Some(app) = KukkaApplication::get() {
            app.pump();
        }
    }

    /// The button of the main menu, for scripted checks.
    pub fn menu_button(&self) -> gtk::MenuButton {
        self.imp().menu_button.get().expect("built").clone()
    }

    fn setup_actions(&self) {
        type Entry = gio::ActionEntry<KukkaWindow>;
        let string = Some(glib::VariantTy::STRING);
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
                    if let Some(app) = KukkaApplication::get() {
                        preferences::present(&app, Some(win));
                        preferences::show_profiles();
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
