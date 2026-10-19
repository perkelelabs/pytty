//! `KukkaWindow`: `AdwApplicationWindow` with a header bar, `AdwTabBar`/`AdwTabView`,
//! `AdwTabOverview` and a toast overlay. Window actions (`win.*`) operate on the selected tab.

use std::cell::{OnceCell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gio, glib};

use super::tab::TabContent;
use super::terminal::TerminalWidget;
use crate::layout::{Axis, Direction};

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct KukkaWindow {
        pub tab_view: OnceCell<adw::TabView>,
        pub overview: OnceCell<adw::TabOverview>,
        pub toasts: OnceCell<adw::ToastOverlay>,
        pub title: OnceCell<adw::WindowTitle>,
        /// Selected page title -> header bar title and window title.
        pub title_bindings: RefCell<Vec<glib::Binding>>,
        /// Page whose tab context menu is open; `None` means the selected page.
        pub menu_page: RefCell<Option<adw::TabPage>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for KukkaWindow {
        const NAME: &'static str = "KukkaWindow";
        type Type = super::KukkaWindow;
        type ParentType = adw::ApplicationWindow;
    }

    impl ObjectImpl for KukkaWindow {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.build_ui();
            obj.setup_actions();
        }
    }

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
    /// A new window with one tab.
    pub fn new(app: &impl IsA<gtk::Application>) -> Self {
        let win = Self::empty(app);
        win.add_tab();
        win
    }

    /// A window without tabs, used as the target when a tab is dragged out.
    fn empty(app: &impl IsA<gtk::Application>) -> Self {
        glib::Object::builder()
            .property("application", app)
            .property("default-width", 860)
            .property("default-height", 580)
            .property("title", "kukka")
            .build()
    }

    pub fn tab_view(&self) -> &adw::TabView {
        self.imp().tab_view.get().expect("built in constructed")
    }

    pub fn toast(&self, message: &str) {
        self.imp()
            .toasts
            .get()
            .expect("built in constructed")
            .add_toast(adw::Toast::new(message));
    }

    pub fn terminals(&self) -> Vec<TerminalWidget> {
        self.tabs().iter().flat_map(TabContent::terminals).collect()
    }

    pub fn add_tab(&self) -> adw::TabPage {
        let content = TabContent::new();
        let page = self.tab_view().append(&content);
        content
            .bind_property("title", &page, "title")
            .sync_create()
            .build();
        self.tab_view().set_selected_page(&page);
        page
    }

    fn tabs(&self) -> Vec<TabContent> {
        let pages = self.tab_view().pages();
        (0..pages.n_items())
            .filter_map(|i| pages.item(i).and_downcast::<adw::TabPage>())
            .filter_map(|page| page.child().downcast::<TabContent>().ok())
            .collect()
    }

    fn current_tab(&self) -> Option<TabContent> {
        self.tab_view().selected_page()?.child().downcast().ok()
    }

    fn with_tab(&self, f: impl FnOnce(&TabContent)) {
        if let Some(tab) = self.current_tab() {
            f(&tab);
        }
    }

    fn with_terminal(&self, f: impl FnOnce(&TerminalWidget)) {
        self.with_tab(|tab| f(&tab.focused_terminal()));
    }

    /// Target of tab context-menu actions: the page the menu was opened on, else the selected one.
    fn action_page(&self) -> Option<adw::TabPage> {
        self.imp()
            .menu_page
            .borrow()
            .clone()
            .or_else(|| self.tab_view().selected_page())
    }

    fn close_pane(&self) {
        let view = self.tab_view();
        if let (Some(page), Some(tab)) = (view.selected_page(), self.current_tab())
            && tab.close_focused()
        {
            view.close_page(&page);
        }
    }

    fn build_ui(&self) {
        let imp = self.imp();
        let tab_view = adw::TabView::new();
        tab_view.set_menu_model(Some(&tab_menu()));

        let title = adw::WindowTitle::new("kukka", "");
        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&title));
        header.pack_start(
            &gtk::Button::builder()
                .icon_name("tab-new-symbolic")
                .action_name("win.new-tab")
                .tooltip_text("New Tab")
                .build(),
        );
        header.pack_end(
            &gtk::MenuButton::builder()
                .icon_name("open-menu-symbolic")
                .menu_model(&primary_menu())
                .primary(true)
                .tooltip_text("Main Menu")
                .build(),
        );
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
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&tab_view));

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.add_top_bar(&tab_bar);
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
            move |_| win.add_tab()
        ));
        self.set_content(Some(&overview));

        tab_view.connect_selected_page_notify(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |view| win.on_selected_page(view.selected_page())
        ));
        tab_view.connect_n_pages_notify(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |view| {
                if view.n_pages() == 0 {
                    win.close();
                }
            }
        ));
        tab_view.connect_setup_menu(glib::clone!(
            #[weak(rename_to = win)]
            self,
            move |_, page| {
                win.imp().menu_page.replace(page.cloned());
            }
        ));
        tab_view.connect_create_window(glib::clone!(
            #[weak(rename_to = win)]
            self,
            #[upgrade_or]
            None,
            move |_| {
                let app = win.application()?;
                let new = KukkaWindow::empty(&app);
                new.present();
                Some(new.tab_view().clone())
            }
        ));

        imp.tab_view.set(tab_view).expect("once");
        imp.overview.set(overview).expect("once");
        imp.toasts.set(toasts).expect("once");
        imp.title.set(title).expect("once");
    }

    fn on_selected_page(&self, page: Option<adw::TabPage>) {
        let imp = self.imp();
        for old in imp.title_bindings.take() {
            old.unbind();
        }
        let Some(page) = page else { return };
        let title = imp.title.get().expect("built in constructed");
        imp.title_bindings.replace(vec![
            page.bind_property("title", title, "title")
                .sync_create()
                .build(),
            page.bind_property("title", self, "title")
                .sync_create()
                .build(),
        ]);
        if let Ok(tab) = page.child().downcast::<TabContent>() {
            glib::idle_add_local_once(move || tab.focus_terminal());
        }
    }

    fn setup_actions(&self) {
        type Entry = gio::ActionEntry<KukkaWindow>;
        let simple = |name: &str, f: fn(&KukkaWindow)| {
            Entry::builder(name)
                .activate(move |win: &KukkaWindow, _, _| f(win))
                .build()
        };
        self.add_action_entries([
            simple("new-tab", |w| {
                w.add_tab();
            }),
            simple("close-tab", |w| {
                if let Some(page) = w.action_page() {
                    w.tab_view().close_page(&page);
                }
            }),
            simple("close-other-tabs", |w| {
                if let Some(page) = w.action_page() {
                    w.tab_view().close_other_pages(&page);
                }
            }),
            simple("move-to-new-window", |w| {
                let (Some(page), Some(app)) = (w.action_page(), w.application()) else {
                    return;
                };
                let new = KukkaWindow::empty(&app);
                w.tab_view().transfer_page(&page, new.tab_view(), 0);
                new.present();
            }),
            simple("tab-overview", |w| {
                let overview = w.imp().overview.get().expect("built");
                overview.set_open(!overview.is_open());
            }),
            simple("split-right", |w| w.with_tab(|t| t.split(Axis::Horizontal))),
            simple("split-down", |w| w.with_tab(|t| t.split(Axis::Vertical))),
            simple("close-pane", Self::close_pane),
            simple("zoom-pane", |w| w.with_tab(TabContent::toggle_zoom)),
            simple("copy", |w| w.with_terminal(TerminalWidget::copy)),
            simple("paste", |w| w.with_terminal(TerminalWidget::paste)),
            simple("select-all", |w| {
                w.with_terminal(TerminalWidget::select_all)
            }),
            simple("font-bigger", |w| {
                w.with_terminal(|t| t.zoom_font(Some(1.0)))
            }),
            simple("font-smaller", |w| {
                w.with_terminal(|t| t.zoom_font(Some(-1.0)))
            }),
            simple("font-reset", |w| w.with_terminal(|t| t.zoom_font(None))),
            Entry::builder("focus-pane")
                .parameter_type(Some(glib::VariantTy::STRING))
                .activate(|win: &KukkaWindow, _, param| {
                    let dir = match param.and_then(|p| p.str()) {
                        Some("left") => Direction::Left,
                        Some("right") => Direction::Right,
                        Some("up") => Direction::Up,
                        Some("down") => Direction::Down,
                        _ => return,
                    };
                    win.with_tab(|t| t.focus_direction(dir));
                })
                .build(),
        ]);
        self.add_action(&gio::PropertyAction::new(
            "fullscreen",
            self,
            "fullscreened",
        ));
    }
}

fn primary_menu() -> gio::Menu {
    let menu = gio::Menu::new();
    let new = gio::Menu::new();
    new.append(Some("_New Window"), Some("app.new-window"));
    new.append(Some("New _Tab"), Some("win.new-tab"));
    menu.append_section(None, &new);
    let view = gio::Menu::new();
    view.append(Some("_Fullscreen"), Some("win.fullscreen"));
    menu.append_section(None, &view);
    let app = gio::Menu::new();
    app.append(Some("_Preferences"), Some("app.preferences"));
    app.append(Some("_Keyboard Shortcuts"), Some("app.shortcuts"));
    app.append(Some("_About kukka"), Some("app.about"));
    menu.append_section(None, &app);
    menu
}

fn tab_menu() -> gio::Menu {
    let menu = gio::Menu::new();
    let move_section = gio::Menu::new();
    move_section.append(Some("Move to New _Window"), Some("win.move-to-new-window"));
    menu.append_section(None, &move_section);
    let close = gio::Menu::new();
    close.append(Some("Close _Other Tabs"), Some("win.close-other-tabs"));
    close.append(Some("_Close"), Some("win.close-tab"));
    menu.append_section(None, &close);
    menu
}
