//! `PyTTYApplication`: single-instance `AdwApplication` owning the `pytty_core::Workspace`.
//!
//! The workspace is the only model: windows, tabs, splits, focus, actions and shortcuts live
//! there. The app turns its notifications into UI-thread work, drains `poll_events` and mirrors
//! the result into native windows (`PyTTYWindow`) and panes (`TerminalWidget`).

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, gio, glib};
use pytty_core::config::{AppearanceMode, BellStyle, ProblemBanner};
use pytty_core::session::Event;
use pytty_core::shell_quote::QuotedPaste;
use pytty_core::window_placement::PlaceReport;
use pytty_core::workspace::AppUi;
use pytty_core::{
    Appearance, ClipboardTarget, NotificationId, Notify, PaneId, PasteOutcome, Progress, WindowId,
    Workspace, WorkspaceEvent,
};

use super::sidebar::SpaceDrop;
use super::sidebar_look::SidebarStyle;
use super::terminal::TerminalWidget;
use super::window::PyTTYWindow;
use super::{debug, file_manager, gnome_extension, hotkey, preferences, quick, relaunch};
use crate::APP_ID;

/// Coalesced cross-thread notifications from the workspace core.
#[derive(Default)]
struct PendingNotifies {
    panes: std::collections::HashSet<PaneId>,
    workspace: bool,
}

/// The app's action (and option) that toggles the quick terminal.
pub const TOGGLE_QUICK: &str = "toggle-quick-terminal";
/// The app's action that a click on a pane's desktop notification activates.
const SHOW_PANE: &str = "show-pane";

mod imp {
    use super::*;

    #[derive(glib::Properties)]
    #[properties(wrapper_type = super::PyTTYApplication)]
    pub struct PyTTYApplication {
        /// Human-readable hotkey state for the preferences page.
        #[property(get, set)]
        pub hotkey_status: RefCell<String>,
        pub hotkey_task: RefCell<Option<glib::JoinHandle<()>>>,
        /// `hotkey.shortcut` the hotkey task was started with.
        pub hotkey_shortcut: RefCell<String>,
        /// Current config problems (`path:line:column: message`), shown as a banner.
        pub diagnostics: RefCell<Vec<String>>,
        /// OSC 9;4 progress per pane, for tab indicators and the launcher entry.
        pub progress: RefCell<HashMap<PaneId, Progress>>,
        pub workspace: OnceCell<RefCell<Workspace>>,
        /// Scripting socket (`pytty` CLI, docs/scripting.md); `None` if another instance has it.
        pub ipc: OnceCell<pytty_ipc::Server>,
        /// The web page of `[web]` (docs/web.md).
        pub web: RefCell<pytty_web::Web>,
        pub windows: RefCell<HashMap<WindowId, glib::WeakRef<PyTTYWindow>>>,
        pub panes: RefCell<HashMap<PaneId, glib::WeakRef<TerminalWidget>>>,
        pub pump_scheduled: Cell<bool>,
        pub quick: Cell<Option<WindowId>>,
        /// The next window the core opens becomes the quick terminal.
        pub quick_pending: Cell<bool>,
        /// That quick terminal stays hidden until the hotkey shows it.
        pub quick_hidden: Cell<bool>,
        /// Launched with `--toggle-quick-terminal` while no instance was running.
        pub start_quick: Cell<bool>,
        /// Windows asked to close in this main-loop turn (`request_close`).
        pub closing: RefCell<Vec<WindowId>>,
        /// The notice of a newer build has the line that recommends the GNOME Shell
        /// extension.
        pub recommend_extension: Cell<bool>,
        /// The reminder to log out after an update of the GNOME Shell extension shows.
        pub reminder: Cell<bool>,
        /// A tab that the user dropped on a space row, until its page lands
        /// (`PyTTYApplication::space_drop`).
        pub space_drop: RefCell<Option<SpaceDrop>>,
        /// The colours and the font of the sidebars.
        pub sidebar_style: OnceCell<SidebarStyle>,
    }

    impl Default for PyTTYApplication {
        fn default() -> Self {
            Self {
                hotkey_status: RefCell::new("Off".into()),
                hotkey_task: RefCell::default(),
                hotkey_shortcut: RefCell::default(),
                diagnostics: RefCell::default(),
                progress: RefCell::default(),
                workspace: OnceCell::new(),
                ipc: OnceCell::new(),
                web: RefCell::new(pytty_web::Web::new(pytty_web::Options::default())),
                windows: RefCell::default(),
                panes: RefCell::default(),
                pump_scheduled: Cell::default(),
                quick: Cell::default(),
                quick_pending: Cell::default(),
                quick_hidden: Cell::default(),
                start_quick: Cell::default(),
                closing: RefCell::default(),
                recommend_extension: Cell::default(),
                reminder: Cell::default(),
                space_drop: RefCell::default(),
                sidebar_style: OnceCell::new(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PyTTYApplication {
        const NAME: &'static str = "PyTTYApplication";
        type Type = super::PyTTYApplication;
        type ParentType = adw::Application;
    }

    #[glib::derived_properties]
    impl ObjectImpl for PyTTYApplication {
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

    impl ApplicationImpl for PyTTYApplication {
        fn startup(&self) {
            self.parent_startup();
            let obj = self.obj();
            obj.setup_actions();
            quit_on_signals();
            if let Some(display) = gdk::Display::default() {
                let theme = gtk::IconTheme::for_display(&display);
                theme.add_search_path(concat!(env!("CARGO_MANIFEST_DIR"), "/data/icons"));
            }
            obj.load_css();
            obj.start_workspace();
            crate::ui::watchdog::start();
            gnome_extension::start();
            // After Relaunch to Update an instance in service mode gets no `Activate`: it
            // opens its windows itself.
            if relaunch::restarted() && obj.flags().contains(gio::ApplicationFlags::IS_SERVICE) {
                glib::idle_add_local_once(glib::clone!(
                    #[weak]
                    obj,
                    move || obj.activate()
                ));
            }
        }

        // GApplication calls it before it asks for the bus name, and again in a second
        // instance, which then finds the first one and calls `dbus_unregister`.
        fn dbus_register(
            &self,
            connection: &gio::DBusConnection,
            object_path: &str,
        ) -> Result<(), glib::Error> {
            self.parent_dbus_register(connection, object_path)?;
            gnome_extension::register(connection);
            Ok(())
        }

        fn dbus_unregister(&self, connection: &gio::DBusConnection, object_path: &str) {
            gnome_extension::unregister();
            self.parent_dbus_unregister(connection, object_path);
        }

        fn activate(&self) {
            self.parent_activate();
            let obj = self.obj();
            if self.start_quick.take() {
                obj.toggle_quick_terminal(None);
            } else {
                // The first one restores the session (`first_windows`), maybe after a wait
                // for the GNOME Shell extension; like other GNOME terminals, launching again
                // opens another window.
                gnome_extension::activate();
            }
        }

        fn shutdown(&self) {
            crate::ui::watchdog::stop();
            crate::ui::read_view::shutdown();
            // A relaunch shows the hotkey window again when it is on the screen now.
            if let Some(quick) = self.obj().quick_window()
                && self.workspace.get().is_some()
            {
                with_ws(|ws| ws.set_hotkey_window_shown(quick.is_visible()));
            }
            // Hide windows and flush the display before saving/detaching sessions so
            // closing the app feels instantaneous even with many panes.
            for win in self.obj().pytty_windows() {
                win.set_visible(false);
            }
            if let Some(display) = gdk::Display::default() {
                display.flush();
            }
            if self.workspace.get().is_some() {
                with_ws(|ws| self.web.borrow_mut().stop(ws));
            }
            // A quit while the first windows wait for the extension keeps the saved session.
            if !gnome_extension::waiting() {
                self.obj().save_session();
            }
            if self
                .workspace
                .get()
                .is_some_and(|ws| ws.borrow().restarting())
            {
                relaunch::request();
            }
            self.obj().withdraw_all_notifications();
            // Dropping the workspace hangs up every session.
            self.windows.borrow_mut().clear();
            self.panes.borrow_mut().clear();
            self.parent_shutdown();
        }

        fn handle_local_options(&self, options: &glib::VariantDict) -> ControlFlow<glib::ExitCode> {
            // After Relaunch to Update the first arguments come again: the windows come back
            // first, and the hotkey window shows when it was on the screen.
            if !options.contains(TOGGLE_QUICK) || relaunch::restarted() {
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

    impl GtkApplicationImpl for PyTTYApplication {}
    impl AdwApplicationImpl for PyTTYApplication {}
}

glib::wrapper! {
    pub struct PyTTYApplication(ObjectSubclass<imp::PyTTYApplication>)
        @extends adw::Application, gtk::Application, gio::Application,
        @implements gio::ActionGroup, gio::ActionMap;
}

// GLib's signal source (the glib crate has no binding for it since 0.22).
unsafe extern "C" {
    fn g_unix_signal_add(
        signum: std::ffi::c_int,
        handler: unsafe extern "C" fn(glib::ffi::gpointer) -> glib::ffi::gboolean,
        user_data: glib::ffi::gpointer,
    ) -> std::ffi::c_uint;
}

/// The end of the desktop session (logout, shutdown) and `kill` send SIGTERM; SIGHUP and
/// SIGINT come from the terminal that started pytty. Each one quits without a question, so
/// the session is saved. A second signal ends the process at once.
fn quit_on_signals() {
    for signal in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
        // SAFETY: a plain C callback without data. GLib's own signal handler only wakes the
        // main loop; `quit_on_signal` runs in the main loop on this thread.
        unsafe { g_unix_signal_add(signal, quit_on_signal, std::ptr::null_mut()) };
    }
}

/// Runs in the main loop after a signal. Returns false: the source goes, and with it
/// GLib's handler for the signal.
unsafe extern "C" fn quit_on_signal(_: glib::ffi::gpointer) -> glib::ffi::gboolean {
    if let Some(app) = PyTTYApplication::get() {
        app.quit();
    }
    glib::ffi::GFALSE
}

fn notification(title: &str, body: &str) -> gio::Notification {
    let notification = gio::Notification::new(if title.is_empty() { "PyTTY" } else { title });
    notification.set_body(Some(body));
    notification
}

/// The id of a pane's notification on the desktop.
fn notification_id(id: NotificationId) -> String {
    format!("pane-notification-{}", id.get())
}

fn system_appearance(style: &adw::StyleManager) -> Appearance {
    if style.is_dark() {
        Appearance::Dark
    } else {
        Appearance::Light
    }
}

/// Runs `f` with the workspace of the running application.
///
/// Never call GTK from inside `f`: GTK may re-enter our handlers, which borrow the workspace
/// again. Collect what you need, return it, and act after the borrow ends.
/// The config problem banner of every terminal window, from the problems of the workspace.
fn problem_banner() -> Option<ProblemBanner> {
    with_ws(|ws| ProblemBanner::of(&ws.config_problems()))
}

pub fn with_ws<R>(f: impl FnOnce(&mut Workspace) -> R) -> R {
    let app = PyTTYApplication::get().expect("application is running");
    let ws = app
        .imp()
        .workspace
        .get()
        .expect("workspace starts in startup");
    f(&mut ws.borrow_mut())
}

impl PyTTYApplication {
    pub fn new() -> Self {
        glib::Object::builder()
            .property("application-id", APP_ID)
            // GTK before 4.20 quits at the end of the desktop session only with this.
            .property("register-session", true)
            .build()
    }

    /// The running application, from anywhere on the UI thread.
    pub fn get() -> Option<Self> {
        gio::Application::default().and_downcast()
    }

    /// Whether `startup` made the workspace: a second instance never does.
    pub fn has_workspace(&self) -> bool {
        self.imp().workspace.get().is_some()
    }

    fn start_workspace(&self) {
        // Called from any thread: coalesce notifications into a single UI-thread invoke.
        let pending = Arc::new(std::sync::Mutex::new(PendingNotifies::default()));
        let wake_queued = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let notifier: pytty_core::Notifier = Arc::new(move |what: Notify| {
            {
                let mut batch = pending.lock().unwrap_or_else(|e| e.into_inner());
                match what {
                    Notify::Pane(pane) => {
                        batch.panes.insert(pane);
                    }
                    Notify::Workspace => {
                        batch.workspace = true;
                    }
                }
            }
            if !wake_queued.swap(true, std::sync::atomic::Ordering::AcqRel) {
                let pending = Arc::clone(&pending);
                let wake_queued = Arc::clone(&wake_queued);
                glib::MainContext::default().invoke(move || {
                    wake_queued.store(false, std::sync::atomic::Ordering::Release);
                    let batch = {
                        let mut p = pending.lock().unwrap_or_else(|e| e.into_inner());
                        std::mem::take(&mut *p)
                    };
                    if let Some(app) = PyTTYApplication::get() {
                        app.notified_batch(batch);
                    }
                });
            }
        });
        let (mut ws, diagnostics) = Workspace::load(None, notifier);
        // The windows show their spaces in the sidebar (`sidebar.rs`). Before the restore,
        // so that it keeps the spaces of the session file.
        ws.set_shows_spaces(true);
        ws.set_shows_machines(true);
        ws.set_opens_machine_ports(true);
        // Programs outlive the app in `tyttyy` when installed, falling back to `pytty-ptyd`.
        if let Some(daemon) = Workspace::find_process_daemon() {
            ws.enable_process_daemon(daemon);
        }
        ws.enable_local_tyttyy();
        // A newer installed build gives `UpdateInstalled` (not in a Flatpak test of a build
        // tree: there is nothing installed to watch).
        ws.watch_installed_build(pytty_version::VERSION);
        match pytty_ipc::Server::start(&mut ws) {
            Ok(server) => {
                let _ = self.imp().ipc.set(server);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => {
                glib::g_info!("pytty", "scripting socket in use by another instance");
            }
            Err(err) => glib::g_warning!("pytty", "scripting socket: {err}"),
        }
        self.imp()
            .workspace
            .set(RefCell::new(ws))
            .ok()
            .expect("startup runs once");
        self.set_diagnostics(diagnostics.iter().map(ToString::to_string).collect());
        let style = adw::StyleManager::default();
        with_ws(|ws| ws.set_appearance(system_appearance(&style)));
        // The system appearance is only observable while `theme.appearance` follows it; when
        // the config forces one, the core ignores the system value anyway.
        style.connect_dark_notify(|style| {
            if style.color_scheme() == adw::ColorScheme::Default
                && let Some(app) = PyTTYApplication::get()
            {
                with_ws(|ws| ws.set_appearance(system_appearance(style)));
                app.load_sidebar_look();
            }
        });
        self.apply_config();
        self.load_sidebar_look();
    }

    /// Loads the colours and the font of the sidebars for the config and the appearance.
    fn load_sidebar_look(&self) {
        self.imp()
            .sidebar_style
            .get_or_init(SidebarStyle::new)
            .load();
    }

    fn load_css(&self) {
        let Some(display) = gdk::Display::default() else {
            return;
        };
        let provider = gtk::CssProvider::new();
        provider.load_from_string(concat!(
            // Translucent windows (`window.opacity`): the panes draw their own background.
            "window.pytty-translucent { background: transparent; }\n",
            // Palette keycaps in the core's key order, styled like AdwShortcutLabel's.
            ".pytty-keys > .keycap { background: color-mix(in srgb, currentColor 10%, transparent); ",
            "box-shadow: inset 0 -2px var(--card-shade-color); border-radius: 6px; padding: 2px 6px; ",
            "min-width: 12px; font-size: smaller; }\n",
            // Multi-column shortcuts overlay (`prefix+?`, ui/shortcuts_overlay.rs).
            ".pytty-shortcuts-overlay { font-size: 0.88em; }\n",
            ".pytty-shortcuts-search { min-height: 26px; padding-top: 0; padding-bottom: 0; font-size: 0.9em; }\n",
            ".pytty-shortcuts-search > text { min-height: 24px; }\n",
            ".pytty-shortcuts-check { font-size: 0.9em; }\n",
            ".pytty-shortcuts-close { min-height: 26px; min-width: 26px; padding: 0; }\n",
            ".pytty-shortcuts-heading { font-weight: 700; font-size: 0.88em; ",
            "text-transform: uppercase; letter-spacing: 0.08em; color: var(--accent-color); ",
            "padding-bottom: 4px; margin-bottom: 2px; ",
            "border-bottom: 1px solid color-mix(in srgb, var(--accent-color) 35%, transparent); }\n",
            ".pytty-shortcuts-row { padding: 1px 0; }\n",
            ".pytty-shortcut-key { background: color-mix(in srgb, currentColor 10%, transparent); ",
            "box-shadow: inset 0 -1px var(--card-shade-color); border-radius: 4px; ",
            "padding: 1px 5px; font-size: 0.84em; font-family: monospace; }\n",
            ".pytty-shortcut-seq { background: color-mix(in srgb, var(--accent-bg-color) 18%, transparent); ",
            "color: var(--accent-color); }\n",
            // The top row (ui/top_row.rs): 24 pixels of content, 3 above and below it. The
            // heights are minimums, in place of the larger ones of libadwaita. 14pt is a line
            // of text at the text scale of the desktop.
            ".pytty-bars > .top-bar .collapse-spacing { padding-top: 0; padding-bottom: 0; }\n",
            ".pytty-top-row { min-height: max(24px, 14pt); padding: 3px 6px; border-spacing: 2px; }\n",
            ".pytty-top-row > button, .pytty-top-row > menubutton > button, ",
            ".pytty-top-row > tabbutton > button { min-height: 24px; min-width: 22px; padding: 0 3px; }\n",
            ".pytty-top-row tabbox { min-height: 0; padding-top: 0; padding-bottom: 0; }\n",
            ".pytty-top-row tab { min-height: 24px; padding-top: 0; padding-bottom: 0; }\n",
            ".pytty-top-row tab button { min-height: 20px; min-width: 20px; }\n",
            ".pytty-top-row tab indicator { transform: none; }\n",
            ".pytty-top-row > windowcontrols > button { min-height: 24px; min-width: 24px; padding: 0; }\n",
            ".pytty-top-row > windowcontrols > button > image { padding: 2px; }\n",
            ".pytty-top-row > windowcontrols > .icon { margin: 4px; }\n",
            // The menu bar (ui/menu_bar.rs): over the top row it hides the row under it.
            ".pytty-menu-row { background: var(--headerbar-bg-color); color: var(--headerbar-fg-color); }\n",
            // Its titles, as Adwaita draws the items of a GtkPopoverMenuBar.
            ".pytty-menu-title { min-height: 16px; padding: 4px 8px; border-radius: 6px; }\n",
            ".pytty-menu-title:hover, .pytty-menu-title:selected { background: color-mix(in srgb, currentColor 10%, transparent); }\n",
            // Pane title bars: quiet, in the header bar's colours; the bar is the drag handle.
            ".pytty-pane-title { background: var(--headerbar-bg-color); color: var(--headerbar-fg-color); ",
            "min-height: 24px; padding: 0 3px; border-bottom: 1px solid color-mix(in srgb, currentColor 12%, transparent); }\n",
            ".pytty-pane-title.collapsed, .pytty-pane-strip { ",
            "background: color-mix(in srgb, var(--headerbar-bg-color) 65%, var(--window-bg-color) 35%); ",
            "color: var(--headerbar-fg-color); }\n",
            ".pytty-pane-title.collapsed { border-bottom: none; }\n",
            ".pytty-pane-title.collapsed:hover, .pytty-pane-strip:hover { ",
            "background: color-mix(in srgb, var(--headerbar-bg-color) 88%, currentColor 12%); }\n",
            ".pytty-pane-title button { min-width: 20px; min-height: 20px; padding: 0; margin: 2px 0; }\n",
            ".pytty-pane-title button image { -gtk-icon-size: 12px; }\n",
            ".pytty-pane-title button.pytty-pane-close { color: color-mix(in srgb, var(--headerbar-fg-color) 62%, transparent); }\n",
            ".pytty-pane-title button.pytty-pane-close:hover { color: var(--headerbar-fg-color); }\n",
            ".pytty-pane-title button.pytty-pane-pin:not(:checked) { color: color-mix(in srgb, var(--headerbar-fg-color) 38%, transparent); }\n",
            ".pytty-pane-title button.pytty-pane-pin:not(:checked):hover { color: color-mix(in srgb, var(--headerbar-fg-color) 85%, transparent); }\n",
            ".pytty-pane-title button.pytty-pane-pin:checked { color: var(--accent-color); background: color-mix(in srgb, var(--accent-bg-color) 20%, transparent); }\n",
            ".pytty-pane-title button.pytty-pane-pin:checked:hover { background: color-mix(in srgb, var(--accent-bg-color) 30%, transparent); }\n",
            ".pytty-pane-title.collapsed button:not(:checked) { opacity: 0.7; }\n",
            // The sidebar (ui/sidebar.rs) in the look of a terminal: rows with no room between
            // them, no round corners. The colours and the font are in ui/sidebar_look.rs.
            ".pytty-sidebar list { background: none; color: inherit; }\n",
            ".pytty-sidebar row { min-height: 0; padding: 0 6px; margin: 0; border-radius: 0; }\n",
            ".pytty-sidebar list:not(.pytty-agents-priority) row.pytty-agent-multiline { padding: 2px 6px; }\n",
            ".pytty-sidebar list.pytty-agents-priority row { padding: 4px 6px; margin-bottom: 2px; }\n",
            ".pytty-sidebar .pytty-agent-meta { font-size: 0.92em; margin-top: 2px; }\n",
            ".pytty-sidebar .pytty-agent-program { font-size: 0.92em; }\n",
            ".pytty-sidebar separator { background-color: color-mix(in srgb, currentColor 20%, transparent); }\n",
            ".pytty-sidebar separator.pytty-tier-separator { min-height: 1px; margin: 3px 6px 5px 6px; ",
            "background-color: color-mix(in srgb, currentColor 14%, transparent); }\n",
            ".pytty-sidebar .pytty-bold { font-weight: bold; }\n",
            // As high as the letters of a line, and one cell of space to the text.
            ".pytty-sidebar .pytty-row-icon { -gtk-icon-size: 1.1em; margin: 0.1em 0.6em 0 0; }\n",
            // The sort label of the agents list: text of one line, as the heading.
            ".pytty-sidebar button.pytty-sort { min-height: 0; min-width: 0; padding: 0 6px; ",
            "border: none; font-weight: normal; }\n",
            // The row that navigation mode selects in the sidebar.
            ".pytty-sidebar row.pytty-navigation { box-shadow: inset 0 0 0 2px var(--accent-bg-color); }\n",
            // A drag over the sidebar (`sidebar.rs`, `DropMarks`). GTK draws thin frames for
            // it, also around the whole sidebar: the rows have marks of their own.
            ".pytty-sidebar :drop(active) { box-shadow: none; }\n",
            ".pytty-sidebar row.pytty-drop-refuses { opacity: 0.4; }\n",
            ".pytty-sidebar row.pytty-drop-before { box-shadow: inset 0 3px var(--accent-bg-color); }\n",
            ".pytty-sidebar row.pytty-drop-after { box-shadow: inset 0 -3px var(--accent-bg-color); }\n",
            // The margin keeps the label off the pointer and the row under it.
            ".pytty-drag-label { margin: 16px 0 0 14px; padding: 4px 10px; border-radius: 8px; ",
            "background: var(--popover-bg-color); color: var(--popover-fg-color); ",
            "border: 1px solid color-mix(in srgb, currentColor 25%, transparent); }\n",
            // Where a dragged pane would land.
            ".pytty-pane-drop { background: color-mix(in srgb, var(--accent-bg-color) 25%, transparent); ",
            "border: 2px solid var(--accent-bg-color); }\n",
            // Colour scheme samples and cards in the preferences (ui/scheme_preview.rs); the
            // colours come from per-widget rules.
            ".pytty-scheme-preview { border-radius: 12px; padding: 12px 14px; ",
            "box-shadow: 0 0 0 1px alpha(currentColor, 0.15); }\n",
            ".pytty-scheme-list > row { padding: 0; }\n",
            ".pytty-scheme-card { border-radius: 12px; padding: 12px 14px; }\n",
            ".pytty-scheme-tag { border-radius: 99px; padding: 1px 8px; font-weight: bold; ",
            "font-size: smaller; background: alpha(currentColor, 0.15); }\n",
            // The find panel over a pane (ui/find_panel.rs) and the Insert Path list
            // (ui/insert_path.rs): an edge against any terminal colours; the find panel is
            // translucent while the selected match is under it.
            ".pytty-find-panel, .pytty-insert-path { background-color: var(--popover-bg-color); ",
            "color: var(--popover-fg-color); border-radius: 12px; padding: 6px; ",
            "box-shadow: 0 0 0 1px var(--border-color), 0 2px 8px 1px rgb(0 0 0 / 0.3); }\n",
            ".pytty-find-panel.see-through { opacity: 0.35; }\n",
            // The buttons of the config problem banner (ui/config_banner.rs) dim in the
            // backdrop as those of AdwBanner do.
            "banner > revealer > widget:backdrop > box.pytty-banner-buttons > button { ",
            "filter: opacity(0.5); transition: filter 200ms ease-out; }\n",
            // Docked bottom composer bar (ui/composer.rs): cleanly separated above with a
            // top border, Adwaita surfaces, subtle drag grip, and comfortable padding.
            ".pytty-composer { background-color: var(--headerbar-bg-color); ",
            "color: var(--window-fg-color); border-top: 1px solid var(--border-color); }\n",
            ".pytty-composer-grip { background: transparent; }\n",
            ".pytty-composer-grip:hover { background: color-mix(in srgb, var(--accent-bg-color) 45%, transparent); }\n",
            ".pytty-composer-scroll { background-color: var(--view-bg-color); ",
            "border-radius: 8px; margin: 2px 10px 4px 10px; ",
            "box-shadow: inset 0 0 0 1px var(--border-color); }\n",
            ".pytty-composer-view, .pytty-composer-view text { background: transparent; ",
            "color: var(--view-fg-color); caret-color: var(--accent-color); }\n",
            ".pytty-composer-placeholder { margin: 10px 22px; opacity: 0.55; }\n",
            ".pytty-composer-footer { padding: 2px 10px 8px 10px; }\n",
            ".pytty-composer-hint { font-size: 0.85em; }\n",
            // What an agent in a koppi asks for (ui/access.rs).
            ".pytty-access { background-color: var(--popover-bg-color); color: var(--popover-fg-color); ",
            "border-radius: 12px; margin: 12px; padding: 12px; ",
            "box-shadow: 0 0 0 1px var(--accent-color), 0 3px 12px rgb(0 0 0 / 0.3); }\n",
            ".pytty-access-command { background-color: color-mix(in srgb, currentColor 7%, transparent); ",
            "border-radius: 6px; }\n",
            ".pytty-access-command label { padding: 8px 10px; }\n",
            // Native conversation view (ui/read_view.rs). The root draws the only canvas: the page
            // is transparent. Sizes are in pt, because WebKitGTK scales the page with the text scale.
            ".pytty-read-root { background-color: var(--view-bg-color); color: var(--view-fg-color); }\n",
            ".pytty-read-card { background-color: var(--card-bg-color); border-radius: 11.25pt; ",
            "margin: 3pt 12pt 9pt 12pt; padding: 4.5pt; ",
            "box-shadow: 0 0 0 1px var(--border-color), 0 2px 8px rgb(0 0 0 / 0.08); ",
            "transition: box-shadow 120ms ease-out; }\n",
            ".pytty-read-card:focus-within { box-shadow: ",
            "0 0 0 1px color-mix(in srgb, var(--accent-bg-color) 65%, transparent), ",
            "0 2px 8px rgb(0 0 0 / 0.08); }\n",
            ".pytty-read-card > button { min-width: 27pt; min-height: 27pt; padding: 0; ",
            "border-radius: 6.75pt; }\n",
            ".pytty-read-attach { color: color-mix(in srgb, currentColor 70%, transparent); }\n",
            ".pytty-read-attach:hover { color: var(--view-fg-color); }\n",
            ".pytty-read-action:disabled { filter: none; opacity: 1; ",
            "background: color-mix(in srgb, var(--view-fg-color) 8%, transparent); ",
            "color: color-mix(in srgb, var(--view-fg-color) 40%, transparent); }\n",
            ".pytty-read-scroll { background: transparent; }\n",
            ".pytty-read-input, .pytty-read-input text { background: transparent; ",
            "color: var(--view-fg-color); caret-color: var(--accent-color); }\n",
            ".pytty-read-input, .pytty-read-placeholder { font-size: 11.25pt; }\n",
            ".pytty-read-placeholder { opacity: 0.68; }\n",
        ));
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }

    /// Applies the parts of the config the frontend owns: chrome colour scheme and hotkey.
    fn apply_config(&self) {
        let (mode, registered) = with_ws(|ws| {
            (
                ws.config().theme.appearance,
                ws.config().hotkey.shortcut.clone(),
            )
        });
        let style = adw::StyleManager::default();
        style.set_color_scheme(match mode {
            AppearanceMode::System => adw::ColorScheme::Default,
            AppearanceMode::Dark => adw::ColorScheme::ForceDark,
            AppearanceMode::Light => adw::ColorScheme::ForceLight,
        });
        if mode == AppearanceMode::System {
            with_ws(|ws| ws.set_appearance(system_appearance(&style)));
        }
        if let Some(win) = self.quick_window() {
            quick::config_changed(&win);
        }
        gnome_extension::placement_changed();
        let imp = self.imp();
        if *imp.hotkey_shortcut.borrow() == registered && imp.hotkey_task.borrow().is_some() {
            return;
        }
        if let Some(task) = imp.hotkey_task.take() {
            task.abort();
        }
        imp.hotkey_shortcut.replace(registered.clone());
        imp.hotkey_task
            .replace(Some(hotkey::spawn(self, &registered)));
    }

    /// The quick terminal's window, if it exists (for scripted checks, `ui/debug.rs`).
    pub fn quick_window(&self) -> Option<PyTTYWindow> {
        self.imp().quick.get().and_then(|id| self.window(id))
    }

    pub fn diagnostics(&self) -> Vec<String> {
        self.imp().diagnostics.borrow().clone()
    }

    fn set_diagnostics(&self, diagnostics: Vec<String>) {
        for message in &diagnostics {
            glib::g_warning!("pytty", "config: {message}");
        }
        self.imp().diagnostics.replace(diagnostics);
        let banner = problem_banner();
        for win in self.pytty_windows() {
            win.show_problems(banner.clone());
        }
    }

    fn notified_batch(&self, batch: PendingNotifies) {
        let any = batch.workspace || !batch.panes.is_empty();
        for pane in batch.panes {
            if let Some(term) = self.terminal(pane)
                && term.is_mapped()
            {
                term.queue_frame();
            }
            super::read_view::notify_screen(pane);
        }
        // Pane notifications may carry session events too; drain them once per main-loop turn.
        if any && !self.imp().pump_scheduled.replace(true) {
            glib::idle_add_local_once(glib::clone!(
                #[weak(rename_to = app)]
                self,
                move || app.pump()
            ));
        }
    }

    /// Drains workspace events and applies them to the native UI.
    pub fn pump(&self) {
        crate::ui::watchdog::record_activity();
        let _phase = pytty_core::diagnostics::enter_ui_phase(pytty_core::Op::UiPump, None);
        let start = std::time::Instant::now();
        self.imp().pump_scheduled.set(false);
        // Scripting requests first: they run against the workspace and queue its events.
        if let Some(ipc) = self.imp().ipc.get() {
            for request in with_ws(|ws| ipc.process(ws)) {
                match request {
                    pytty_ipc::AppRequest::ToggleHotkeyWindow => self.toggle_quick_terminal(None),
                    pytty_ipc::AppRequest::Notify { title, body } => {
                        self.desktop_notification(&title, &body)
                    }
                }
            }
        }
        let mut handled_events = 0usize;
        loop {
            let mut web = self.imp().web.borrow_mut();
            let events = with_ws(|ws| web.poll(ws));
            let problem = web.take_problem();
            drop(web);
            if let Some(problem) = problem {
                self.tell(&format!("The web page is off: {problem}"));
            }
            if events.is_empty() {
                break;
            }
            handled_events += events.len();
            for event in events {
                self.handle(event);
            }
        }
        super::palette::refresh_activity();
        super::access::sync();
        // A new directory or repository name changes the name of a space with no layout
        // event, and the worker of the agents list finds a program with no event.
        for win in self.pytty_windows() {
            win.refresh_sidebar();
        }
        // The windows of this turn and their targets go to the extension in one list.
        gnome_extension::flush();
        pytty_core::diagnostics::record_op(pytty_core::Op::UiPump, start.elapsed(), None, || {
            format!("events={handled_events}")
        });
    }

    /// Shows a short message on the settings window when it is open, else on the main window.
    fn tell(&self, message: &str) {
        if !preferences::toast(message)
            && let Some(win) = self.main_window()
        {
            win.toast(message);
        }
    }

    /// Performs a core action on `pane` (or the focused pane of the active window).
    pub fn perform(&self, id: &str, pane: Option<PaneId>) {
        let pane = pane.or_else(|| self.main_window().and_then(|w| w.focused_pane()));
        if let Some(pane) = pane
            && let Err(err) = with_ws(|ws| ws.perform_id(id, pane))
        {
            glib::g_warning!("pytty", "action {id}: {err}");
        }
        self.pump();
    }

    fn finish_startup(&self) {
        if let Err(err) = with_ws(Workspace::finish_startup) {
            glib::g_warning!("pytty", "startup command: {err}");
        }
    }

    pub fn open_window(&self) {
        match with_ws(|ws| ws.open_window(None)) {
            Ok(_) => {
                self.pump();
                self.finish_startup();
            }
            Err(err) => glib::g_critical!("pytty", "cannot open a terminal window: {err}"),
        }
    }

    pub fn register_terminal(&self, pane: PaneId, term: &TerminalWidget) {
        self.imp().panes.borrow_mut().insert(pane, term.downgrade());
    }

    /// Forgets `term` as the view of `pane` (unless another view replaced it meanwhile).
    pub fn unregister_terminal(&self, pane: PaneId, term: &TerminalWidget) {
        let mut panes = self.imp().panes.borrow_mut();
        if panes
            .get(&pane)
            .and_then(glib::WeakRef::upgrade)
            .is_none_or(|t| t == *term)
        {
            panes.remove(&pane);
        }
    }

    /// A pending window (tab drag-out) became core window `id`.
    pub fn adopt_window(&self, id: WindowId, win: &PyTTYWindow) {
        self.imp().windows.borrow_mut().insert(id, win.downgrade());
    }

    pub fn terminal(&self, pane: PaneId) -> Option<TerminalWidget> {
        if let Some(term) = self
            .imp()
            .panes
            .borrow()
            .get(&pane)
            .and_then(glib::WeakRef::upgrade)
        {
            return Some(term);
        }
        let found = self
            .pytty_windows()
            .into_iter()
            .find_map(|win| win.terminal(pane));
        if let Some(ref term) = found {
            self.register_terminal(pane, term);
        }
        found
    }

    pub fn window(&self, id: WindowId) -> Option<PyTTYWindow> {
        self.imp().windows.borrow().get(&id)?.upgrade()
    }

    /// The tab that the user dropped on a space row (`sidebar.rs`). It is on the app and not
    /// on a window: libadwaita then asks the tab view where the drag started for a view
    /// (`create-window`), and that view can be in another window than the row. The page
    /// lands in that view (`page-attached`), which takes the drop
    /// ([`PyTTYApplication::take_space_drop`]). A new drag forgets a drop that did not land.
    pub fn space_drop(&self) -> Option<SpaceDrop> {
        self.imp().space_drop.borrow().clone()
    }

    pub fn set_space_drop(&self, drop: Option<SpaceDrop>) {
        self.imp().space_drop.replace(drop);
    }

    /// The drop of `page`, when it is the page that landed.
    pub fn take_space_drop(&self, page: &adw::TabPage) -> Option<SpaceDrop> {
        let mut drop = self.imp().space_drop.borrow_mut();
        if drop.as_ref().is_some_and(|d| d.page == *page) {
            drop.take()
        } else {
            None
        }
    }

    /// The user or the desktop asks to close window `id` (close button, Alt+F4, "Quit" in
    /// the dock). The requests of one main-loop turn go to the core together: GNOME's dock
    /// asks every window at once, and the core takes that as a quit.
    pub fn request_close(&self, id: WindowId) {
        let mut closing = self.imp().closing.borrow_mut();
        if closing.contains(&id) {
            return;
        }
        closing.push(id);
        if closing.len() == 1 {
            glib::idle_add_local_once(glib::clone!(
                #[weak(rename_to = app)]
                self,
                move || {
                    let windows = app.imp().closing.take();
                    if let Err(err) = with_ws(|ws| ws.close_windows(&windows)) {
                        glib::g_warning!("pytty", "close windows: {err}");
                    }
                    app.pump();
                }
            ));
        }
    }

    /// The `quit` action (GNOME Shell's "Quit"): as the Quit menu item, it asks first when
    /// programs still run.
    fn request_quit(&self) {
        match self.main_window().and_then(|win| win.focused_pane()) {
            Some(pane) => self.perform("quit", Some(pane)),
            None => self.quit(),
        }
    }

    /// The native window was closed by the user: forget it (the core closes its sessions).
    pub fn forget_window(&self, id: WindowId) {
        self.imp().windows.borrow_mut().remove(&id);
        if self.imp().quick.get() == Some(id) {
            self.imp().quick.set(None);
        }
    }

    fn window_of(&self, pane: PaneId) -> Option<PyTTYWindow> {
        self.window(with_ws(|ws| ws.window_of(pane))?)
    }

    /// Opens the config file with the default app. A failure shows as a toast in the
    /// preferences window if it is open, else in a terminal window.
    fn open_config(&self, path: std::path::PathBuf) {
        let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(&path)));
        let app = self.downgrade();
        launcher.launch(
            self.main_window().as_ref(),
            gio::Cancellable::NONE,
            move |result| {
                let Err(err) = result else { return };
                if err.matches(gtk::DialogError::Dismissed) {
                    return;
                }
                let message = format!("Cannot open {}: {err}", path.display());
                if !preferences::toast(&message)
                    && let Some(win) = app.upgrade().and_then(|app| app.main_window())
                {
                    win.toast(&message);
                }
            },
        );
    }

    /// The active window, or any window (headless sessions never activate one).
    pub fn main_window(&self) -> Option<PyTTYWindow> {
        self.active_window()
            .and_downcast()
            .or_else(|| self.pytty_windows().into_iter().next())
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
            WorkspaceEvent::PasteEscapedRequested { pane } => {
                self.read_clipboard(ClipboardTarget::Standard, move |app, text| {
                    app.paste_quoted(pane, with_ws(|ws| ws.paste_escaped(pane, text)));
                });
            }
            // Nothing here calls `send_files` yet.
            WorkspaceEvent::FilesReady { .. } | WorkspaceEvent::FilesFailed { .. } => {}
            WorkspaceEvent::InsertPathReady { pane } => super::insert_path::ready(pane),
            WorkspaceEvent::UpdateInstalled => self.update_installed(),
            WorkspaceEvent::PrefixPending {
                window, pending, ..
            } => {
                if let Some(win) = self.window(window) {
                    let first = with_ws(|ws| ws.pending_sequence_label()).filter(|_| pending);
                    win.show_key_sequence(first.as_deref());
                }
            }
            // The end of the pump draws the selection (`refresh_sidebar`). While the mode is
            // on, the terminal has the keyboard (a button of the top row can have it before):
            // the window-level key controller sends no releases, and the mode needs them to
            // tell a new press from a held key.
            WorkspaceEvent::SidebarNavigation(window) => {
                if let Some(win) = self.window(window)
                    && with_ws(|ws| ws.sidebar_navigation(window).is_some())
                {
                    win.focus_terminal();
                }
            }
            WorkspaceEvent::MachineUnreachable { window, machine } => {
                let error = with_ws(|ws| {
                    ws.machines(window)
                        .into_iter()
                        .find(|row| {
                            row.machine.as_deref() == Some(machine.as_str()) || row.name == machine
                        })
                        .and_then(|row| row.error)
                });
                let win = self.window(window).or_else(|| self.main_window());
                if let Some(win) = win {
                    let message = match error {
                        Some(err) => format!("{machine}: {err}"),
                        None => format!("{machine} does not answer"),
                    };
                    win.toast(&message);
                }
            }
            WorkspaceEvent::TabMove {
                window,
                tab,
                title,
                machine,
                state,
            } => {
                let win = self.window(window).or_else(|| self.main_window());
                if let Some(win) = win {
                    win.tab_move(tab, &title, &machine, state);
                }
            }
            WorkspaceEvent::ShowFind { pane } => {
                if let Some(win) = self.window_of(pane) {
                    win.show_find(pane);
                }
            }
            WorkspaceEvent::ToggleComposer { pane } => {
                if let Some(win) = self.window_of(pane) {
                    win.toggle_composer(pane);
                }
            }
            WorkspaceEvent::SearchUpdated { pane, status } => {
                if let Some(win) = self.window_of(pane) {
                    win.update_find(&status);
                }
                super::global_find::refresh();
            }
            WorkspaceEvent::FontSizeChanged { window, .. } => {
                if let Some(win) = self.window(window) {
                    win.terminals().iter().for_each(TerminalWidget::reload_font);
                    // The rows and columns of the hotkey window have the new size.
                    if self.imp().quick.get() == Some(window) {
                        quick::config_changed(&win);
                    }
                }
            }
            WorkspaceEvent::ActivateWindow(id) => {
                if let Some(win) = self.window(id) {
                    // The hidden hotkey window shows as the hotkey shows it.
                    if self.imp().quick.get() == Some(id) {
                        quick::present(&win);
                    } else if !gnome_extension::is_held(&win) {
                        win.present();
                    }
                }
            }
            WorkspaceEvent::ToggleFullscreen(id) => {
                if let Some(win) = self.window(id) {
                    win.set_fullscreened(!win.is_fullscreen());
                }
            }
            WorkspaceEvent::OpenConfig(path) => self.open_config(path),
            WorkspaceEvent::ConfigReloaded { warnings } => {
                self.apply_config();
                self.load_sidebar_look();
                for win in self.pytty_windows() {
                    win.config_changed();
                }
                preferences::config_changed();
                self.set_diagnostics(warnings.iter().map(ToString::to_string).collect());
            }
            // The previous config stays in effect; say what is wrong with the file. The
            // preferences window refreshes too: a reload after a scheme file edit can fail.
            WorkspaceEvent::ConfigFailed(diagnostic) => {
                self.set_diagnostics(vec![diagnostic.to_string()]);
                preferences::config_changed();
            }
            // A quit with programs running was confirmed already (`AppUi::ConfirmClose`).
            WorkspaceEvent::Quit => {
                // Relaunch to Update: the extension keeps the workspaces of the windows,
                // which close now.
                if with_ws(|ws| ws.restarting()) {
                    gnome_extension::restarting();
                }
                self.quit();
            }
            WorkspaceEvent::Ui { window, ui } => self.show_ui(window, ui),
            // Profile switch or font zoom of one pane (badges come through `Frame::badge`).
            WorkspaceEvent::PaneAppearanceChanged { pane } => {
                if let Some(term) = self.terminal(pane) {
                    term.appearance_changed();
                }
                if let Some(quick_id) = self.imp().quick.get()
                    && with_ws(|ws| ws.window_of(pane) == Some(quick_id))
                    && let Some(win) = self.window(quick_id)
                {
                    quick::config_changed(&win);
                }
            }
            WorkspaceEvent::WithdrawNotifications(ids) => {
                for id in ids {
                    self.withdraw_notification(&notification_id(id));
                }
            }
        }
    }

    pub fn pytty_windows(&self) -> Vec<PyTTYWindow> {
        self.imp()
            .windows
            .borrow()
            .values()
            .filter_map(glib::WeakRef::upgrade)
            .collect()
    }

    fn create_native_window(&self, id: WindowId) {
        if self.window(id).is_some() {
            return;
        }
        let win = PyTTYWindow::new(self, id);
        // The hotkey window places itself (`quick::setup`).
        let quick = self.imp().quick_pending.take();
        let opening = (!quick)
            .then(|| with_ws(|ws| ws.window_opening(id)))
            .flatten();
        if let Some(opening) = &opening {
            win.apply_opening(opening);
        }
        self.imp().windows.borrow_mut().insert(id, win.downgrade());
        win.sync();
        win.show_problems(problem_banner());
        let imp = self.imp();
        win.show_notice_rows(
            with_ws(|ws| ws.update_notice()).as_ref(),
            imp.recommend_extension.get(),
            imp.reminder.get(),
        );
        if quick {
            self.imp().quick.set(Some(id));
            with_ws(|ws| ws.set_hotkey_window(id));
            quick::setup(&win);
        }
        debug::install(self, &win);
        if quick && imp.quick_hidden.take() {
            with_ws(|ws| ws.set_window_focused(id, false));
            return;
        }
        // With the GNOME Shell extension the window shows when the extension has its target,
        // and the core ignores its reports until the extension confirms it.
        let target = opening
            .is_some()
            .then(|| with_ws(|ws| ws.wait_for_target(id)))
            .flatten();
        let held = target.as_ref().is_some_and(|target| {
            gnome_extension::hold(&win, gnome_extension::target_of(target, true))
        });
        if !held {
            if target.is_some() {
                with_ws(|ws| ws.cancel_window_target(id));
            }
            win.present();
            // A held window gets its minimized state from the extension.
            if opening.as_ref().is_some_and(|opening| opening.minimized) {
                win.minimize();
                // Only X11 tells pytty when the user unminimizes the window
                // (`PyTTYWindow::new`). Elsewhere the place forgets the state, so that the
                // window is not minimized at each launch.
                if quick::Desktop::current() != quick::Desktop::X11 {
                    with_ws(|ws| ws.report_window_place(id, PlaceReport::Minimized(false)));
                }
            }
        }
    }

    fn pane_event(&self, pane: PaneId, event: Event) {
        match event {
            Event::TitleChanged(_) | Event::CwdChanged(_) => {
                if let Some(win) = self.window_of(pane) {
                    win.sync_pane_title(pane);
                }
            }
            Event::Bell => {
                let (style, attention) = with_ws(|ws| {
                    (
                        ws.config().notifications.bell,
                        ws.config().notifications.bell_attention,
                    )
                });
                // The visual part (`Frame::flash`) is the core's and the renderer's. A pane of
                // a space that does not show keeps its view, so it rings too.
                if matches!(style, BellStyle::Sound | BellStyle::Both)
                    && let Some(term) = self.terminal(pane)
                {
                    term.error_bell();
                    super::debug::record_bell();
                }
                // GTK 4 has no urgency hint; a notification is how a background window asks.
                if attention && !with_ws(|ws| ws.pane_in_view(pane)) {
                    self.pane_notification(pane, "Bell", &with_ws(|ws| ws.pane_title(pane)));
                }
            }
            Event::Progress(progress) => self.set_progress(pane, progress),
            Event::StatusChanged(_) => {
                if let Some(win) = self.window_of(pane) {
                    win.refresh_pane_status(pane);
                }
            }
            Event::OpenUrl(url) => {
                gtk::UriLauncher::new(&url).launch(
                    self.window_of(pane).as_ref(),
                    gio::Cancellable::NONE,
                    |_| {},
                );
            }
            Event::OpenFile { path, .. } => self.open_file(pane, &path),
            Event::ShowInFileManager { path, directory } => {
                self.show_in_file_manager(pane, path, directory);
            }
            Event::ProgramFailed { program, error } => {
                self.start_failed(pane, &program, &error);
            }
            Event::ClipboardReadRequest { target, confirm } => {
                self.answer_clipboard_read(pane, target, confirm)
            }
            Event::Download { name, data } => self.offer_download(pane, name, data),
            Event::Notification { title, body } => {
                if with_ws(|ws| ws.config().notifications.desktop) {
                    self.notify(pane, &title, &body);
                }
            }
            // The core enforces `clipboard.osc52_write` before sending this.
            Event::ClipboardWrite { target, text } => {
                if let Some(clipboard) = Self::clipboard(target) {
                    clipboard.set_text(&text);
                }
            }
            _ => {}
        }
    }

    /// Platform UI an action asked for.
    fn show_ui(&self, window: WindowId, ui: AppUi) {
        let win = self.window(window).or_else(|| self.main_window());
        match ui {
            AppUi::Preferences => preferences::present(self, win.as_ref()),
            AppUi::Shortcuts => preferences::present_shortcuts(self, win.as_ref()),
            AppUi::ShortcutsOverlay => win.iter().for_each(super::shortcuts_overlay::present),
            AppUi::CommandPalette => win.iter().for_each(super::palette::present),
            AppUi::Activity => win.iter().for_each(super::palette::present_activity),
            AppUi::FindGlobally => win.iter().for_each(super::global_find::present),
            AppUi::RenameSpace(space) => {
                if let Some(win) = win {
                    win.rename_space(space);
                }
            }
            AppUi::ToggleHotkeyWindow => self.toggle_quick_terminal(None),
            AppUi::ConfirmClose(id) => self.ask_close(win, id),
            AppUi::BroadcastChooser(pane) => {
                if let Some(terminal) = self.terminal(pane) {
                    terminal.show_broadcast_chooser();
                }
            }
            AppUi::InsertPath(pane) => {
                if let Some(terminal) = self.terminal(pane)
                    && let Some(win) = terminal.root().and_downcast::<PyTTYWindow>()
                {
                    super::insert_path::open(&win, &terminal, pane);
                }
            }
            _ => {}
        }
    }

    /// `Event::OpenFile`: the system's default application for the file or the folder. Inside
    /// Flatpak `xdg-open` on the host: the portal behind `GtkFileLauncher` opens only files
    /// that the sandbox can open. (`host::open_command` has the exception for text.)
    /// `Event::ProgramFailed` says when it did not start.
    pub fn open_path(&self, pane: PaneId, path: &Path) {
        self.open_file(pane, path);
    }

    fn open_file(&self, pane: PaneId, path: &Path) {
        if super::host::in_flatpak() {
            if let Some(session) = with_ws(|ws| ws.session_handle(pane)) {
                let path = path.to_string_lossy().into_owned();
                glib::spawn_future_local(async move {
                    session.start_program(&super::host::open_command(&path).await);
                });
            }
            return;
        }
        let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(path)));
        launcher.launch(
            self.window_of(pane).as_ref(),
            gio::Cancellable::NONE,
            glib::clone!(
                #[weak(rename_to = app)]
                self,
                #[to_owned]
                path,
                move |result| {
                    if let Err(err) = result
                        && !err.matches(gtk::DialogError::Dismissed)
                    {
                        app.open_failed(pane, &path, err.message());
                    }
                }
            ),
        );
    }

    /// `Event::ShowInFileManager`. A desktop without the service of a file manager opens the
    /// folder with its default application.
    fn show_in_file_manager(&self, pane: PaneId, path: PathBuf, directory: bool) {
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = app)]
            self,
            async move {
                match file_manager::show(&path, directory).await {
                    Ok(()) => {}
                    Err(file_manager::Problem::NoService) => {
                        let folder = path.parent().filter(|_| !directory).unwrap_or(&path);
                        app.open_file(pane, folder);
                    }
                    Err(file_manager::Problem::Failed(reason)) => {
                        app.open_failed(pane, &path, &reason);
                    }
                }
            }
        ));
    }

    fn open_failed(&self, pane: PaneId, path: &Path, reason: &str) {
        let path = path.display();
        glib::g_warning!("pytty", "{path}: {reason}");
        if let Some(win) = self.window_of(pane) {
            win.toast(&format!("Cannot open {path}: {reason}"));
        }
    }

    fn start_failed(&self, pane: PaneId, program: &str, err: &dyn std::fmt::Display) {
        glib::g_warning!("pytty", "{program}: {err}");
        if let Some(win) = self.window_of(pane) {
            win.toast(&format!("Cannot start {program}: {err}"));
        }
    }

    /// OSC 52 read: answer with the clipboard's text, asking first when the core says so
    /// (`clipboard.osc52_read = "ask"`).
    fn answer_clipboard_read(&self, pane: PaneId, target: ClipboardTarget, confirm: bool) {
        let Some(session) = with_ws(|ws| ws.session_handle(pane)) else {
            return;
        };
        let Some(clipboard) = Self::clipboard(target) else {
            return;
        };
        let read = move || {
            glib::spawn_future_local(async move {
                let text = clipboard.read_text_future().await.ok().flatten();
                session.answer_clipboard_read(target, text.as_deref());
            });
        };
        if !confirm {
            read();
            return;
        }
        // The place: the pane can be in a tab or a space that does not show.
        let (title, place) = with_ws(|ws| (ws.pane_title(pane), ws.pane_place(pane)));
        let place = place.map(|p| format!(" ({p})")).unwrap_or_default();
        let dialog = adw::AlertDialog::builder()
            .heading("Allow Reading the Clipboard?")
            .body(format!(
                "The program in \u{201c}{title}\u{201d}{place} asks to read your clipboard \
                 (OSC 52)."
            ))
            .close_response("deny")
            .default_response("deny")
            .build();
        dialog.add_responses(&[("deny", "_Deny"), ("allow", "_Allow")]);
        let session = with_ws(|ws| ws.session_handle(pane));
        let read = std::cell::Cell::new(Some(read));
        dialog.connect_response(None, move |_, response| {
            if response == "allow" {
                if let Some(read) = read.take() {
                    read();
                }
            } else if let Some(session) = &session {
                session.answer_clipboard_read(target, None);
            }
        });
        dialog.present(self.window_of(pane).as_ref());
    }

    /// `AppUi::ConfirmClose`: programs would end. Name them, ask, and answer the core once;
    /// it closes (or emits `Quit`) only when the user agrees.
    fn ask_close(&self, window: Option<PyTTYWindow>, id: pytty_core::CloseRequestId) {
        let Some(prompt) = with_ws(|ws| ws.close_prompt(id)) else {
            return;
        };
        let confirm_label = match prompt.action {
            pytty_core::Action::CloseWindow => "Close _Window",
            pytty_core::Action::CloseTab => "Close _Tab",
            pytty_core::Action::ClosePane => "Close _Pane",
            pytty_core::Action::QuitAndEndPrograms => "_Quit and End",
            pytty_core::Action::Quit => "_Quit",
            _ => prompt.confirm,
        };
        let dialog = adw::AlertDialog::builder()
            .heading(&prompt.heading)
            .body(&prompt.body)
            .close_response("cancel")
            .default_response("cancel")
            // Keep Cancel and longer confirm labels ("Close Window", "Quit and End") side
            // by side so one Tab from the default Cancel button reaches the confirm button.
            .prefer_wide_layout(true)
            .build();
        dialog.add_responses(&[("cancel", "_Cancel"), ("close", confirm_label)]);
        dialog.set_response_appearance("close", adw::ResponseAppearance::Destructive);
        dialog.connect_response(
            None,
            glib::clone!(
                #[weak(rename_to = app)]
                self,
                move |_, response| {
                    with_ws(|ws| ws.confirm_close(id, response == "close"));
                    app.pump();
                }
            ),
        );
        dialog.present(window.or_else(|| self.main_window()).as_ref());
    }

    /// The first activation (`gnome_extension::activate`): reopens the last session's windows
    /// (the core checks `[restore]`), else one new window. They open on the screens of the
    /// GNOME Shell extension (`from_extension`), else on GDK's monitors
    /// (`Workspace::window_opening`). With `forget` their saved places lose their screens
    /// first, so they follow GTK's size and state: on a desktop with no extension, or when
    /// the extension was not there in the run before.
    pub fn first_windows(&self, from_extension: bool, forget: bool) {
        let restored = with_ws(|ws| {
            if !from_extension {
                // No extension places windows now: no window waits for a target.
                for (window, _) in ws.set_screens(quick::gdk_screens()) {
                    ws.cancel_window_target(window);
                }
            }
            let restored = ws.restore_on_launch();
            let placed = |w| {
                ws.window_home(w).is_some_and(|home| home.screen.is_some())
                    || ws.window_away(w).is_some()
            };
            if forget && ws.windows().into_iter().any(placed) {
                ws.forget_screens();
                log::info!("session: the screens of the saved places are forgotten");
            }
            restored
        });
        // The hotkey window of a relaunch gets its native window now, also when it waits for
        // the hotkey: as before the relaunch, it keeps the app when the last terminal window
        // closes.
        let hotkey_window = with_ws(|ws| {
            let shown = ws.hotkey_was_shown();
            ws.waiting_hotkey_window().map(|_| shown)
        });
        match restored {
            Ok(windows) if !windows.is_empty() || hotkey_window.is_some() => {
                // `create_native_window` gives them their size and state.
                self.pump();
                self.finish_startup();
            }
            Ok(_) => self.open_window(),
            Err(err) => {
                glib::g_warning!("pytty", "session restore: {err}");
                self.open_window();
            }
        }
        if let Some(shown) = hotkey_window {
            self.open_quick_terminal(shown);
        }
        if with_ws(|ws| ws.restarted()) {
            gnome_extension::update_after_relaunch();
        }
    }

    /// `UpdateInstalled`: each window shows or hides the notice, and the menus get or lose
    /// Relaunch to Update. On GNOME the notice waits for the check of the extension, so that
    /// each row shows one time with its height (its second line).
    fn update_installed(&self) {
        for win in self.pytty_windows() {
            win.update_menus();
        }
        gnome_extension::recommendation(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |recommend| {
                app.imp().recommend_extension.set(recommend);
                app.show_notice_rows();
            }
        ));
    }

    /// The notice and the reminder of every window, as they are now.
    fn show_notice_rows(&self) {
        let notice = with_ws(|ws| ws.update_notice());
        let imp = self.imp();
        for win in self.pytty_windows() {
            win.show_notice_rows(
                notice.as_ref(),
                imp.recommend_extension.get(),
                imp.reminder.get(),
            );
        }
    }

    /// "Dismiss" of the notice: it goes from every window. `never_again`: the check box "Do
    /// not show again for this version".
    pub fn dismiss_update_notice(&self, never_again: bool) {
        with_ws(|ws| ws.dismiss_update_notice(never_again));
        self.show_notice_rows();
    }

    /// Shows or hides the reminder to log out in every window.
    pub fn set_reminder(&self, shown: bool) {
        if self.imp().reminder.replace(shown) != shown {
            self.show_notice_rows();
        }
    }

    fn save_session(&self) {
        let Some(ws) = self.imp().workspace.get() else {
            return;
        };
        if let Err(err) = ws.borrow().save_on_quit() {
            glib::g_warning!("pytty", "session save: {err}");
        }
    }

    /// A program sent a file (OSC 1337 File `inline=0`): never save silently; a save dialog
    /// in Downloads, named as the program suggested, is the user's yes or no.
    fn offer_download(&self, pane: PaneId, name: String, data: Vec<u8>) {
        glib::g_info!("pytty", "download offered: {name} ({} bytes)", data.len());
        // The place: the pane can be in a tab or a space that does not show.
        let title = match with_ws(|ws| ws.pane_place(pane)) {
            Some(place) => format!("Save Download from {place}"),
            None => "Save Download".to_owned(),
        };
        let dialog = gtk::FileDialog::builder()
            .title(title.as_str())
            .modal(true)
            .build();
        // Only the last path component: a program must not pick the directory.
        let name = std::path::Path::new(&name)
            .file_name()
            .map_or_else(|| "download".into(), |n| n.to_string_lossy().into_owned());
        dialog.set_initial_name(Some(&name));
        if let Some(dir) = glib::user_special_dir(glib::UserDirectory::Downloads) {
            dialog.set_initial_folder(Some(&gio::File::for_path(dir)));
        }
        let parent = self.window_of(pane);
        dialog.save(parent.as_ref(), gio::Cancellable::NONE, move |result| {
            let Ok(file) = result else { return };
            if let Some(path) = file.path()
                && let Err(err) = std::fs::write(&path, &data)
            {
                glib::g_warning!("pytty", "saving {}: {err}", path.display());
            }
        });
    }

    /// A program or long command wants attention: a toast while its pane is in view, else a
    /// desktop notification (or nothing in view with `only_when_unfocused`).
    fn notify(&self, pane: PaneId, title: &str, body: &str) {
        let in_view = with_ws(|ws| ws.pane_in_view(pane));
        if in_view {
            if !with_ws(|ws| ws.config().notifications.only_when_unfocused)
                && let Some(win) = self.window_of(pane)
            {
                win.toast(
                    &[title, body]
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(": "),
                );
            }
            return;
        }
        self.pane_notification(pane, title, body);
    }

    /// A desktop notification about `pane`. The core removes it when the pane comes into
    /// view or closes, and at quit (ADR 0002). A click on it shows the pane.
    pub fn pane_notification(&self, pane: PaneId, title: &str, body: &str) {
        let Some(id) = with_ws(|ws| ws.register_notification(pane)) else {
            return;
        };
        let notification = notification(title, body);
        notification.set_default_action_and_target_value(
            &format!("app.{SHOW_PANE}"),
            Some(&pane.get().to_variant()),
        );
        self.send_notification(Some(&notification_id(id)), &notification);
    }

    /// A click on a pane's notification: the pane's window comes to the front with the
    /// pane's tab selected and the pane focused, so the core removes the notification. A
    /// pane that is gone (a notification of an earlier process) shows a window.
    fn show_pane(&self, pane: PaneId) {
        let activated = with_ws(|ws| {
            if let Some(target) = ws.window_of(pane)
                && ws.is_view(target)
                && let Some(native) = self.main_window().and_then(|win| win.id())
            {
                ws.use_view(native);
            }
            ws.activate_pane(pane)
        });
        if activated {
            self.pump();
            if let Some(win) = self.window_of(pane) {
                win.focus_terminal();
            }
        } else if let Some(win) = self.main_window() {
            if !gnome_extension::is_held(&win) {
                win.present();
            }
        } else {
            self.activate();
        }
    }

    /// `pytty notify` from a script: about no pane, so it stays until the user clears it.
    fn desktop_notification(&self, title: &str, body: &str) {
        self.send_notification(None, &notification(title, body));
    }

    /// pytty quits: no notification stays for a pane that is gone.
    fn withdraw_all_notifications(&self) {
        let Some(ws) = self.imp().workspace.get() else {
            return;
        };
        let ids = ws.borrow_mut().take_notifications();
        for id in ids {
            self.withdraw_notification(&notification_id(id));
        }
    }

    /// OSC 9;4: the pane's tab shows a static working indicator (an error icon on failure),
    /// and the launcher entry (Dash to Dock, KDE task manager) shows the average determinate
    /// progress.
    fn set_progress(&self, pane: PaneId, progress: Progress) {
        {
            let mut map = self.imp().progress.borrow_mut();
            match progress {
                Progress::Remove => map.remove(&pane),
                other => map.insert(pane, other),
            };
        }
        if let Some(win) = self.window_of(pane) {
            win.refresh_pane_status(pane);
        }
        let map = self.imp().progress.borrow();
        let values: Vec<f64> = map
            .values()
            .filter_map(|p| match p {
                Progress::Set(n) | Progress::Error(Some(n)) | Progress::Paused(Some(n)) => {
                    Some(f64::from(*n) / 100.0)
                }
                _ => None,
            })
            .collect();
        let fraction = if values.is_empty() {
            0.0
        } else {
            values.iter().sum::<f64>() / values.len() as f64
        };
        self.update_launcher_entry(!map.is_empty(), fraction);
    }

    /// `com.canonical.Unity.LauncherEntry.Update`, the de-facto dock progress protocol.
    fn update_launcher_entry(&self, visible: bool, fraction: f64) {
        let Some(connection) = self.dbus_connection() else {
            return;
        };
        let properties = glib::VariantDict::new(None);
        properties.insert("progress", fraction);
        properties.insert("progress-visible", visible);
        let params = glib::Variant::tuple_from_iter([
            format!("application://{APP_ID}.desktop").to_variant(),
            properties.end(),
        ]);
        if let Err(err) = connection.emit_signal(
            None,
            "/com/perkelelabs/PyTTY/LauncherEntry",
            "com.canonical.Unity.LauncherEntry",
            "Update",
            Some(&params),
        ) {
            glib::g_debug!("pytty", "launcher entry: {err}");
        }
    }

    /// Reads a clipboard and pastes it, asking first when the core says the text is risky.
    pub fn paste_from(&self, pane: PaneId, target: ClipboardTarget) {
        self.read_clipboard(target, move |app, text| app.paste_text(pane, text));
    }

    /// Reads the text of a clipboard and gives it to `then`.
    fn read_clipboard(&self, target: ClipboardTarget, then: impl FnOnce(&Self, &str) + 'static) {
        let Some(clipboard) = Self::clipboard(target) else {
            return;
        };
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = app)]
            self,
            async move {
                if let Ok(Some(text)) = clipboard.read_text_future().await {
                    then(&app, &text);
                }
            }
        ));
    }

    /// What `paste_escaped` and `insert_path_commit` did: when nothing was typed, the dialog
    /// of dropped files asks first.
    pub fn paste_quoted(&self, pane: PaneId, typed: pytty_core::session::Result<QuotedPaste>) {
        match typed {
            Ok(QuotedPaste::Pasted) => {}
            Ok(QuotedPaste::NeedsConfirmation(quoted)) => self.confirm_paste(pane, quoted, true),
            Err(err) => glib::g_warning!("pytty", "paste: {err}"),
        }
    }

    pub fn paste_text(&self, pane: PaneId, text: &str) {
        self.paste_text_confirmed(pane, text, false);
    }

    /// Like `paste_text`; with `dropped` always asks first, saying why (dropped paths the
    /// core flags).
    pub fn paste_text_confirmed(&self, pane: PaneId, text: &str, dropped: bool) {
        let outcome = if dropped {
            Ok(PasteOutcome::NeedsConfirmation)
        } else {
            with_ws(|ws| ws.paste(pane, text))
        };
        match outcome {
            Ok(PasteOutcome::Pasted) => {}
            Ok(PasteOutcome::NeedsConfirmation) => {
                self.confirm_paste(pane, text.to_owned(), dropped)
            }
            Err(err) => glib::g_warning!("pytty", "paste: {err}"),
        }
    }

    fn confirm_paste(&self, pane: PaneId, text: String, dropped: bool) {
        let why = if dropped {
            pytty_core::shell_quote::WARNING
        } else {
            "The pasted text contains line breaks or control characters:"
        };
        let preview = pytty_core::shell_quote::preview(&text);
        let dialog = adw::AlertDialog::builder()
            .heading("Paste Text That Can Run Commands?")
            .body(format!("{why}\n\n{preview}"))
            .close_response("cancel")
            .default_response("cancel")
            .build();
        dialog.add_responses(&[("cancel", "_Cancel"), ("paste", "_Paste")]);
        dialog.set_response_appearance("paste", adw::ResponseAppearance::Destructive);
        dialog.connect_response(None, move |_, response| {
            if response == "paste"
                && let Err(err) = with_ws(|ws| ws.paste_unchecked(pane, &text))
            {
                glib::g_warning!("pytty", "paste: {err}");
            }
        });
        dialog.present(self.window_of(pane).as_ref());
    }

    /// Opens the quick terminal (`Workspace::open_hotkey_window`); it shows when `shown`.
    fn open_quick_terminal(&self, shown: bool) {
        let imp = self.imp();
        imp.quick_pending.set(true);
        imp.quick_hidden.set(!shown);
        match with_ws(|ws| ws.open_hotkey_window()) {
            Ok(_) => self.pump(),
            Err(err) => glib::g_critical!("pytty", "cannot open the quick terminal: {err}"),
        }
    }

    /// Shows the quick terminal, or hides it when it is already focused. `token` is an
    /// xdg-activation token (from the portal) that lets the compositor focus us.
    pub fn toggle_quick_terminal(&self, token: Option<&str>) {
        let Some(win) = self.quick_window() else {
            self.open_quick_terminal(true);
            return;
        };
        if win.is_visible() && win.is_active() {
            quick::hide(&win);
            return;
        }
        if let Some(token) = token {
            win.set_startup_id(token);
        }
        quick::present(&win);
    }

    fn setup_actions(&self) {
        type Entry = gio::ActionEntry<PyTTYApplication>;
        self.add_action_entries([
            Entry::builder("about")
                .activate(|app: &Self, _, _| app.show_about())
                .build(),
            // Desktop file actions (DBusActivatable): `new-window` and `toggle-quick-terminal`.
            Entry::builder("new-window")
                .activate(|app: &Self, _, _| app.open_window())
                .build(),
            Entry::builder(TOGGLE_QUICK)
                .activate(|app: &Self, _, _| app.toggle_quick_terminal(None))
                .build(),
            // A click on a pane's desktop notification; the target is the pane.
            Entry::builder(SHOW_PANE)
                .parameter_type(Some(glib::VariantTy::UINT64))
                .activate(|app: &Self, _, target| {
                    if let Some(pane) = target.and_then(|t| t.get::<u64>()) {
                        app.show_pane(PaneId::from_raw(pane));
                    }
                })
                .build(),
            // GNOME Shell's "Quit" (app menu, Alt+Tab) activates `app.quit` when the app has
            // it; without it, the Shell asks each window to close.
            Entry::builder("quit")
                .activate(|app: &Self, _, _| app.request_quit())
                .build(),
        ]);
    }

    fn show_about(&self) {
        let about = adw::AboutDialog::builder()
            .application_name("PyTTY")
            .application_icon(APP_ID)
            .developer_name("Perkele Labs")
            .website("https://perkelelabs.com")
            .issue_url("https://github.com/perkelelabs/pytty/issues")
            .copyright("© 2026 Perkele Labs")
            .version(pytty_version::VERSION)
            .license_type(gtk::License::Gpl20)
            .comments("Pyjama TTY - a fast terminal with tabs, splits and a hotkey window.")
            .build();
        about.present(self.main_window().as_ref());
    }
}
