//! `KukkaApplication`: single-instance `AdwApplication`. Owns app-wide settings (interim, until
//! `kukka-core` config lands), `app.*` actions, accelerators and the quick (hotkey) terminal.

use std::cell::{Cell, RefCell};
use std::ops::ControlFlow;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, gio, glib};

use super::window::KukkaWindow;
use super::{debug, hotkey, preferences};
use crate::APP_ID;
use crate::bindings::{BINDINGS, Section};

const TOGGLE_QUICK: &str = "toggle-quick-terminal";

mod imp {
    use super::*;

    #[derive(glib::Properties)]
    #[properties(wrapper_type = super::KukkaApplication)]
    pub struct KukkaApplication {
        /// Pango font description for all terminals.
        #[property(get, set)]
        pub font: RefCell<String>,
        #[property(get, set)]
        pub dim_inactive: Cell<bool>,
        /// Listen for the global hotkey through the GlobalShortcuts portal.
        #[property(get, set = Self::set_hotkey_enabled)]
        pub hotkey_enabled: Cell<bool>,
        /// Human-readable hotkey state for the preferences page.
        #[property(get, set)]
        pub hotkey_status: RefCell<String>,
        pub hotkey_task: RefCell<Option<glib::JoinHandle<()>>>,
        pub quick: glib::WeakRef<KukkaWindow>,
        /// Launched with `--toggle-quick-terminal` while no instance was running.
        pub start_quick: Cell<bool>,
    }

    impl Default for KukkaApplication {
        fn default() -> Self {
            Self {
                font: RefCell::new("Monospace 11".into()),
                dim_inactive: Cell::new(true),
                hotkey_enabled: Cell::default(),
                hotkey_status: RefCell::new("Off".into()),
                hotkey_task: RefCell::default(),
                quick: glib::WeakRef::new(),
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
            for binding in BINDINGS {
                obj.set_accels_for_action(binding.action, binding.accels);
            }
            if let Some(display) = gdk::Display::default() {
                let theme = gtk::IconTheme::for_display(&display);
                theme.add_search_path(concat!(env!("CARGO_MANIFEST_DIR"), "/data/icons"));
            }
        }

        fn activate(&self) {
            self.parent_activate();
            let obj = self.obj();
            if self.start_quick.take() {
                obj.toggle_quick_terminal(None);
                return;
            }
            // Like other GNOME terminals, launching again opens another window.
            let win = KukkaWindow::new(&*obj);
            debug::install(&obj, &win);
            win.present();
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

impl KukkaApplication {
    pub fn new() -> Self {
        glib::Object::builder()
            .property("application-id", APP_ID)
            .build()
    }

    /// The running application, from anywhere on the UI thread.
    pub fn get() -> Option<Self> {
        gio::Application::default().and_downcast()
    }

    fn active_kukka_window(&self) -> Option<KukkaWindow> {
        self.active_window().and_downcast()
    }

    /// Shows the quick terminal, or hides it when it is already focused. `token` is an
    /// xdg-activation token (from the portal) that lets the compositor focus us.
    pub fn toggle_quick_terminal(&self, token: Option<&str>) {
        let imp = self.imp();
        let win = match imp.quick.upgrade() {
            Some(win) if win.is_visible() && win.is_active() => {
                win.set_visible(false);
                return;
            }
            Some(win) => win,
            None => {
                let win = KukkaWindow::new(self);
                win.add_css_class("quick-terminal");
                win.set_default_size(1100, 420);
                win.set_hide_on_close(true);
                imp.quick.set(Some(&win));
                win
            }
        };
        if let Some(token) = token {
            win.set_startup_id(token);
        }
        win.present();
    }

    fn setup_actions(&self) {
        type Entry = gio::ActionEntry<KukkaApplication>;
        self.add_action_entries([
            Entry::builder("new-window")
                .activate(|app: &Self, _, _| KukkaWindow::new(app).present())
                .build(),
            Entry::builder("preferences")
                .activate(|app: &Self, _, _| {
                    preferences::present(app, app.active_window().as_ref())
                })
                .build(),
            Entry::builder("shortcuts")
                .activate(|app: &Self, _, _| app.show_shortcuts())
                .build(),
            Entry::builder("about")
                .activate(|app: &Self, _, _| app.show_about())
                .build(),
            Entry::builder("quit")
                .activate(|app: &Self, _, _| app.quit())
                .build(),
            Entry::builder(TOGGLE_QUICK)
                .activate(|app: &Self, _, _| app.toggle_quick_terminal(None))
                .build(),
        ]);
    }

    fn show_shortcuts(&self) {
        let dialog = adw::ShortcutsDialog::new();
        for section in Section::ALL {
            let group = adw::ShortcutsSection::new(Some(section.title()));
            for binding in BINDINGS
                .iter()
                .filter(|b| b.section == section && !b.accels.is_empty())
            {
                group.add(adw::ShortcutsItem::from_action(
                    binding.title,
                    binding.action,
                ));
            }
            dialog.add(group);
        }
        dialog.present(self.active_kukka_window().as_ref());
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
        about.present(self.active_kukka_window().as_ref());
    }
}
