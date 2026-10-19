//! `KukkaApplication`: single-instance `AdwApplication` owning the `kukka_core::Workspace`.
//!
//! The workspace is the only model: windows, tabs, splits, focus, actions and shortcuts live
//! there. The app turns its notifications into UI-thread work, drains `poll_events` and mirrors
//! the result into native windows (`KukkaWindow`) and panes (`TerminalWidget`).

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::ops::ControlFlow;
use std::sync::Arc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, gio, glib};
use kukka_core::session::Event;
use kukka_core::{
    Appearance, ClipboardTarget, Notify, PaneId, PasteOutcome, WindowId, Workspace, WorkspaceEvent,
};

use super::terminal::TerminalWidget;
use super::window::KukkaWindow;
use super::{debug, hotkey, preferences};
use crate::APP_ID;

const TOGGLE_QUICK: &str = "toggle-quick-terminal";

mod imp {
    use super::*;

    #[derive(glib::Properties)]
    #[properties(wrapper_type = super::KukkaApplication)]
    pub struct KukkaApplication {
        /// Listen for the global hotkey through the GlobalShortcuts portal.
        #[property(get, set = Self::set_hotkey_enabled)]
        pub hotkey_enabled: Cell<bool>,
        /// Human-readable hotkey state for the preferences page.
        #[property(get, set)]
        pub hotkey_status: RefCell<String>,
        pub hotkey_task: RefCell<Option<glib::JoinHandle<()>>>,
        pub workspace: OnceCell<RefCell<Workspace>>,
        pub windows: RefCell<HashMap<WindowId, glib::WeakRef<KukkaWindow>>>,
        pub panes: RefCell<HashMap<PaneId, glib::WeakRef<TerminalWidget>>>,
        pub pump_scheduled: Cell<bool>,
        pub quick: Cell<Option<WindowId>>,
        /// The next window the core opens becomes the quick terminal.
        pub quick_pending: Cell<bool>,
        /// Launched with `--toggle-quick-terminal` while no instance was running.
        pub start_quick: Cell<bool>,
    }

    impl Default for KukkaApplication {
        fn default() -> Self {
            Self {
                hotkey_enabled: Cell::default(),
                hotkey_status: RefCell::new("Off".into()),
                hotkey_task: RefCell::default(),
                workspace: OnceCell::new(),
                windows: RefCell::default(),
                panes: RefCell::default(),
                pump_scheduled: Cell::default(),
                quick: Cell::default(),
                quick_pending: Cell::default(),
                start_quick: Cell::default(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for KukkaApplication {
        const NAME: &'static str = "KukkaApplication";
        type Type = super::KukkaApplication;
        type ParentType = adw::Application;
    }

    #[glib::derived_properties]
    impl ObjectImpl for KukkaApplication {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().add_main_option(
                TOGGLE_QUICK,
                glib::Char::from(b'q'),
                glib::OptionFlags::NONE,
                glib::OptionArg::None,
                "Show or hide the quick terminal (bind this to a desktop shortcut)",
                None,
            );
        }
    }

    impl ApplicationImpl for KukkaApplication {
        fn startup(&self) {
            self.parent_startup();
            let obj = self.obj();
            obj.setup_actions();
            if let Some(display) = gdk::Display::default() {
                let theme = gtk::IconTheme::for_display(&display);
                theme.add_search_path(concat!(env!("CARGO_MANIFEST_DIR"), "/data/icons"));
            }
            obj.start_workspace();
        }

        fn activate(&self) {
            self.parent_activate();
            let obj = self.obj();
            if self.start_quick.take() {
                obj.toggle_quick_terminal(None);
            } else {
                // Like other GNOME terminals, launching again opens another window.
                obj.open_window();
            }
        }

        fn shutdown(&self) {
            // Dropping the workspace hangs up every session.
            self.windows.borrow_mut().clear();
            self.panes.borrow_mut().clear();
            self.parent_shutdown();
        }

        fn handle_local_options(&self, options: &glib::VariantDict) -> ControlFlow<glib::ExitCode> {
            if !options.contains(TOGGLE_QUICK) {
                return ControlFlow::Continue(());
            }
            let obj = self.obj();
            if obj.register(gio::Cancellable::NONE).is_err() {
                return ControlFlow::Break(glib::ExitCode::FAILURE);
            }
            if obj.is_remote() {
                obj.activate_action(TOGGLE_QUICK, None);
                return ControlFlow::Break(glib::ExitCode::SUCCESS);
            }
            self.start_quick.set(true);
            ControlFlow::Continue(())
        }
    }

    impl GtkApplicationImpl for KukkaApplication {}
    impl AdwApplicationImpl for KukkaApplication {}

    impl KukkaApplication {
        fn set_hotkey_enabled(&self, enabled: bool) {
            if self.hotkey_enabled.replace(enabled) == enabled {
                return;
            }
            if let Some(task) = self.hotkey_task.take() {
                task.abort();
            }
            let obj = self.obj();
            if enabled {
                self.hotkey_task.replace(Some(hotkey::spawn(&obj)));
            } else {
                obj.set_hotkey_status("Off");
            }
        }
    }
}

glib::wrapper! {
    pub struct KukkaApplication(ObjectSubclass<imp::KukkaApplication>)
        @extends adw::Application, gtk::Application, gio::Application,
        @implements gio::ActionGroup, gio::ActionMap;
}

/// Runs `f` with the workspace of the running application.
///
/// Never call GTK from inside `f`: GTK may re-enter our handlers, which borrow the workspace
/// again. Collect what you need, return it, and act after the borrow ends.
pub fn with_ws<R>(f: impl FnOnce(&mut Workspace) -> R) -> R {
    let app = KukkaApplication::get().expect("application is running");
    let ws = app.imp().workspace.get().expect("workspace starts in startup");
    f(&mut ws.borrow_mut())
}

impl KukkaApplication {
    pub fn new() -> Self {
        glib::Object::builder().property("application-id", APP_ID).build()
    }

    /// The running application, from anywhere on the UI thread.
    pub fn get() -> Option<Self> {
        gio::Application::default().and_downcast()
    }

    fn start_workspace(&self) {
        // Called from any thread: only hop to the UI thread (never re-enter synchronously).
        let notifier: kukka_core::Notifier = Arc::new(|what: Notify| {
            glib::MainContext::default().spawn_with_priority(glib::Priority::DEFAULT, async move {
                if let Some(app) = KukkaApplication::get() {
                    app.notified(what);
                }
            });
        });
        let (ws, diagnostics) = Workspace::load(None, notifier);
        for message in diagnostics {
            glib::g_warning!("kukka", "config: {message}");
        }
        self.imp().workspace.set(RefCell::new(ws)).ok().expect("startup runs once");
        let style = adw::StyleManager::default();
        let appearance = |dark| if dark { Appearance::Dark } else { Appearance::Light };
        with_ws(|ws| ws.set_appearance(appearance(style.is_dark())));
        style.connect_dark_notify(move |style| {
            with_ws(|ws| ws.set_appearance(appearance(style.is_dark())));
        });
    }

    fn notified(&self, what: Notify) {
        if let Notify::Pane(pane) = what
            && let Some(term) = self.terminal(pane)
        {
            term.queue_frame();
        }
        // Pane notifications may carry session events too; drain them once per main-loop turn.
        if !self.imp().pump_scheduled.replace(true) {
            glib::idle_add_local_once(glib::clone!(
                #[weak(rename_to = app)]
                self,
                move || app.pump()
            ));
        }
    }

    /// Drains workspace events and applies them to the native UI.
    pub fn pump(&self) {
        self.imp().pump_scheduled.set(false);
        loop {
            let events = with_ws(|ws| ws.poll_events());
            if events.is_empty() {
                break;
            }
            for event in events {
                self.handle(event);
            }
        }
    }

    /// Performs a core action on `pane` (or the focused pane of the active window).
    pub fn perform(&self, id: &str, pane: Option<PaneId>) {
        let pane = pane.or_else(|| self.main_window().and_then(|w| w.focused_pane()));
        if let Some(pane) = pane
            && let Err(err) = with_ws(|ws| ws.perform_id(id, pane))
        {
            glib::g_warning!("kukka", "action {id}: {err}");
        }
        self.pump();
    }

    pub fn open_window(&self) {
        match with_ws(|ws| ws.open_window(None)) {
            Ok(_) => self.pump(),
            Err(err) => glib::g_critical!("kukka", "cannot open a terminal window: {err}"),
        }
    }

    pub fn register_terminal(&self, pane: PaneId, term: &TerminalWidget) {
        self.imp().panes.borrow_mut().insert(pane, term.downgrade());
    }

    /// Forgets `term` as the view of `pane` (unless another view replaced it meanwhile).
    pub fn unregister_terminal(&self, pane: PaneId, term: &TerminalWidget) {
        let mut panes = self.imp().panes.borrow_mut();
        if panes.get(&pane).and_then(glib::WeakRef::upgrade).is_none_or(|t| t == *term) {
            panes.remove(&pane);
        }
    }

    /// A pending window (tab drag-out) became core window `id`.
    pub fn adopt_window(&self, id: WindowId, win: &KukkaWindow) {
        self.imp().windows.borrow_mut().insert(id, win.downgrade());
    }

    pub fn terminal(&self, pane: PaneId) -> Option<TerminalWidget> {
        self.imp().panes.borrow().get(&pane)?.upgrade()
    }

    pub fn window(&self, id: WindowId) -> Option<KukkaWindow> {
        self.imp().windows.borrow().get(&id)?.upgrade()
    }

    /// The native window was closed by the user: forget it (the core closes its sessions).
    pub fn forget_window(&self, id: WindowId) {
        self.imp().windows.borrow_mut().remove(&id);
        if self.imp().quick.get() == Some(id) {
            self.imp().quick.set(None);
        }
    }

    fn window_of(&self, pane: PaneId) -> Option<KukkaWindow> {
        self.window(with_ws(|ws| ws.window_of(pane))?)
    }

    /// The active window, or any window (headless sessions never activate one).
    pub fn main_window(&self) -> Option<KukkaWindow> {
        self.active_window().and_downcast().or_else(|| self.kukka_windows().into_iter().next())
    }

    pub fn clipboard(target: ClipboardTarget) -> Option<gdk::Clipboard> {
        let display = gdk::Display::default()?;
        Some(match target {
            ClipboardTarget::Standard => display.clipboard(),
            ClipboardTarget::Primary => display.primary_clipboard(),
        })
    }

    fn handle(&self, event: WorkspaceEvent) {
        match event {
            WorkspaceEvent::WindowOpened(id) => self.create_native_window(id),
            WorkspaceEvent::WindowClosed(id) => {
                let win = self.window(id);
                self.forget_window(id);
                if let Some(win) = win {
                    win.close_from_core();
                }
            }
            WorkspaceEvent::LayoutChanged(id) => {
                if let Some(win) = self.window(id) {
                    win.sync();
                }
            }
            WorkspaceEvent::Pane { pane, event } => self.pane_event(pane, event),
            WorkspaceEvent::CopyToClipboard { text, target } => {
                if let Some(clipboard) = Self::clipboard(target) {
                    clipboard.set_text(&text);
                }
            }
            WorkspaceEvent::PasteRequested { pane, target } => self.paste_from(pane, target),
            WorkspaceEvent::ShowFind { pane } => {
                if let Some(win) = self.window_of(pane) {
                    win.show_find(pane);
                }
            }
            WorkspaceEvent::SearchUpdated { pane, status } => {
                if let Some(win) = self.window_of(pane) {
                    win.update_find(&status);
                }
            }
            WorkspaceEvent::FontSizeChanged { window, .. } => {
                if let Some(win) = self.window(window) {
                    win.terminals().iter().for_each(TerminalWidget::reload_font);
                }
            }
            WorkspaceEvent::ToggleFullscreen(id) => {
                if let Some(win) = self.window(id) {
                    win.set_fullscreened(!win.is_fullscreen());
                }
            }
            WorkspaceEvent::OpenConfig(path) => {
                let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(path)));
                launcher.launch(self.main_window().as_ref(), gio::Cancellable::NONE, |_| {});
            }
            WorkspaceEvent::ConfigReloaded { warnings } => {
                for win in self.kukka_windows() {
                    win.config_changed();
                }
                if !warnings.is_empty() {
                    self.toast(&format!("Configuration reloaded with problems: {}", warnings.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ")));
                }
            }
            WorkspaceEvent::ConfigFailed(message) => self.toast(&format!("Configuration not loaded: {message}")),
            WorkspaceEvent::Quit => self.quit(),
        }
    }

    fn kukka_windows(&self) -> Vec<KukkaWindow> {
        self.imp().windows.borrow().values().filter_map(glib::WeakRef::upgrade).collect()
    }

    fn toast(&self, message: &str) {
        if let Some(win) = self.main_window() {
            win.toast(message);
        }
    }

    fn create_native_window(&self, id: WindowId) {
        if self.window(id).is_some() {
            return;
        }
        let win = KukkaWindow::new(self, id);
        self.imp().windows.borrow_mut().insert(id, win.downgrade());
        win.sync();
        if self.imp().quick_pending.take() {
            win.add_css_class("quick-terminal");
            win.set_hide_on_close(true);
            self.imp().quick.set(Some(id));
        }
        debug::install(self, &win);
        win.present();
    }

    fn pane_event(&self, pane: PaneId, event: Event) {
        match event {
            Event::TitleChanged(_) => {
                if let Some(win) = self.window_of(pane) {
                    win.sync_titles();
                }
            }
            Event::Bell => {
                if let Some(term) = self.terminal(pane) {
                    term.error_bell();
                }
            }
            Event::Notification { title, body } => self.notify(pane, &title, &body),
            Event::ClipboardWrite { target, text } => {
                if let Some(clipboard) = Self::clipboard(target) {
                    clipboard.set_text(&text);
                }
            }
            _ => {}
        }
    }

    /// OSC 9/777: a toast when the window is in front, a desktop notification otherwise.
    fn notify(&self, pane: PaneId, title: &str, body: &str) {
        let win = self.window_of(pane);
        match win.filter(|w| w.is_active()) {
            Some(win) => win.toast(&[title, body].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(": ")),
            None => {
                let notification = gio::Notification::new(if title.is_empty() { "kukka" } else { title });
                notification.set_body(Some(body));
                self.send_notification(None, &notification);
            }
        }
    }

    /// Reads a clipboard and pastes it, asking first when the core says the text is risky.
    pub fn paste_from(&self, pane: PaneId, target: ClipboardTarget) {
        let Some(clipboard) = Self::clipboard(target) else { return };
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = app)]
            self,
            async move {
                if let Ok(Some(text)) = clipboard.read_text_future().await {
                    app.paste_text(pane, &text);
                }
            }
        ));
    }

    pub fn paste_text(&self, pane: PaneId, text: &str) {
        match with_ws(|ws| ws.paste(pane, text)) {
            Ok(PasteOutcome::Pasted) => {}
            Ok(PasteOutcome::NeedsConfirmation) => self.confirm_paste(pane, text.to_owned()),
            Err(err) => glib::g_warning!("kukka", "paste: {err}"),
        }
    }

    fn confirm_paste(&self, pane: PaneId, text: String) {
        let preview: String = text.lines().take(6).collect::<Vec<_>>().join("\n");
        let dialog = adw::AlertDialog::builder()
            .heading("Paste Text That Can Run Commands?")
            .body(format!("The pasted text contains line breaks or control characters:\n\n{preview}"))
            .close_response("cancel")
            .default_response("cancel")
            .build();
        dialog.add_responses(&[("cancel", "_Cancel"), ("paste", "_Paste")]);
        dialog.set_response_appearance("paste", adw::ResponseAppearance::Destructive);
        dialog.connect_response(None, move |_, response| {
            if response == "paste"
                && let Err(err) = with_ws(|ws| ws.paste_unchecked(pane, &text))
            {
                glib::g_warning!("kukka", "paste: {err}");
            }
        });
        dialog.present(self.window_of(pane).as_ref());
    }

    /// Shows the quick terminal, or hides it when it is already focused. `token` is an
    /// xdg-activation token (from the portal) that lets the compositor focus us.
    pub fn toggle_quick_terminal(&self, token: Option<&str>) {
        let imp = self.imp();
        let Some(win) = imp.quick.get().and_then(|id| self.window(id)) else {
            imp.quick_pending.set(true);
            self.open_window();
            return;
        };
        if win.is_visible() && win.is_active() {
            win.set_visible(false);
            return;
        }
        if let Some(token) = token {
            win.set_startup_id(token);
        }
        win.present();
    }

    fn setup_actions(&self) {
        type Entry = gio::ActionEntry<KukkaApplication>;
        self.add_action_entries([
            Entry::builder("preferences")
                .activate(|app: &Self, _, _| preferences::present(app, app.main_window().as_ref()))
                .build(),
            Entry::builder("shortcuts").activate(|app: &Self, _, _| app.show_shortcuts()).build(),
            Entry::builder("about").activate(|app: &Self, _, _| app.show_about()).build(),
            Entry::builder(TOGGLE_QUICK)
                .activate(|app: &Self, _, _| app.toggle_quick_terminal(None))
                .build(),
        ]);
    }

    fn show_shortcuts(&self) {
        let Some(win) = self.main_window() else { return };
        let Some(pane) = win.focused_pane() else { return };
        let actions = with_ws(|ws| ws.actions(pane));
        let dialog = adw::ShortcutsDialog::new();
        for (title, ids) in super::menus::SHORTCUT_SECTIONS {
            let section = adw::ShortcutsSection::new(Some(title));
            for info in actions.iter().filter(|a| ids.iter().any(|p| super::menus::id_matches(&a.id, p))) {
                let accels: Vec<String> = info.shortcuts.iter().filter_map(super::keys::accel).collect();
                if !accels.is_empty() {
                    section.add(adw::ShortcutsItem::new(&info.title, &accels.join(" ")));
                }
            }
            dialog.add(section);
        }
        dialog.present(Some(&win));
    }

    fn show_about(&self) {
        let about = adw::AboutDialog::builder()
            .application_name("kukka")
            .application_icon(APP_ID)
            .developer_name("The kukka contributors")
            .version(env!("CARGO_PKG_VERSION"))
            .license_type(gtk::License::MitX11)
            .comments("A fast terminal with tabs, splits and a hotkey window.")
            .build();
        about.present(self.main_window().as_ref());
    }
}
