//! Preferences window generated from the core's config schema (`Config::options`) and shared
//! page layout (`SETTINGS_PAGES`): every option becomes a libadwaita row chosen by its
//! `OptionKind`, and edits go through `Workspace::set_config`, which validates, keeps the file's
//! comments and applies at once. It is a separate window with a sidebar, so the terminal stays
//! in view and shows each change. Decided here: the colour scheme preview above the `[theme]`
//! options, the Color Schemes page after Appearance and search; the Color Schemes page is in
//! `color_schemes`, the Profiles page in `profiles_page`. Colours are chosen through schemes, so
//! the window has no rows for the colour override sections (`is_color_override_section` of the
//! core).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{glib, pango};
use pytty_core::config::{
    ColorScheme, ConfigOption, ConfigValue, EntryKind, MACHINES_PAGE, OptionKind,
    PREFIX_OPTION_KEY, SETTINGS_PAGES, SchemeInfo, SettingsPageKind, is_color_override_section,
    load_color_schemes,
};
use pytty_core::frame_types::Rgb;
use pytty_core::{Action, Appearance, Config, ConfigError, Theme, Workspace};

use super::app::{PyTTYApplication, with_ws};
use super::color_schemes::SchemesPage;
use super::editor_chooser::{self, EditorChooser};
use super::entry_editor::EntryEditor;
use super::env_editor::EnvEditor;
use super::extent_row::ExtentRow;
use super::list_editor::ListEditor;
use super::problems_page::{self, ProblemsPage};
use super::profile_picker::ProfilePicker;
use super::profiles_page::ProfilesPage;
use super::scheme_preview::{SchemePreview, swatch_factory};
use super::shortcuts_page::ShortcutsPage;

/// Adwaita symbolic icon for each page of [`SETTINGS_PAGES`].
fn page_icon(id: &str) -> &'static str {
    match id {
        "general" => "emblem-system-symbolic",
        "appearance" => "preferences-desktop-appearance-symbolic",
        "window" => "focus-windows-symbolic",
        "sidebar" => "sidebar-show-symbolic",
        "terminal" => "utilities-terminal-symbolic",
        "profiles" => "system-users-symbolic",
        "shortcuts" => "preferences-desktop-keyboard-shortcuts-symbolic",
        "hotkey" => "input-keyboard-symbolic",
        "notifications" => "preferences-system-notifications-symbolic",
        "links" => "insert-link-symbolic",
        "triggers" => "system-run-symbolic",
        "machines" => "computer-symbolic",
        "cluster" => "network-workgroup-symbolic",
        "web" => "web-browser-symbolic",
        _ => "view-more-symbolic",
    }
}

/// The stack name of the Keyboard Shortcuts page.
const SHORTCUTS_PAGE: &str = "shortcuts";

/// The stack name of the Profiles page.
pub const PROFILES_PAGE: &str = "profiles";

thread_local! {
    /// The open preferences window; there is at most one.
    static PREFS: RefCell<Option<Rc<Prefs>>> = const { RefCell::new(None) };
}

fn current() -> Option<Rc<Prefs>> {
    PREFS.with_borrow(Clone::clone)
}

/// Opens the preferences window, or brings the open one to the front.
pub fn present(app: &PyTTYApplication, parent: Option<&impl IsA<gtk::Window>>) {
    let prefs = current().unwrap_or_else(|| {
        let prefs = Prefs::new(app);
        PREFS.set(Some(prefs.clone()));
        prefs
    });
    prefs.window.set_transient_for(parent);
    prefs.window.present();
}

/// Opens the preferences window on the Keyboard Shortcuts page (`show_shortcuts`).
pub fn present_shortcuts(app: &PyTTYApplication, parent: Option<&impl IsA<gtk::Window>>) {
    present(app, parent);
    if let Some(prefs) = current() {
        prefs.show(SHORTCUTS_PAGE);
    }
}

/// Opens the preferences window at the row of the GNOME Shell extension on the Window
/// page (the button "Show" of the notice of a newer build).
pub fn present_extension(app: &PyTTYApplication, parent: Option<&impl IsA<gtk::Window>>) {
    let new = current().is_none();
    present(app, parent);
    let Some(prefs) = current() else {
        return;
    };
    match new {
        // GNOME can make a new window smaller after its first frame.
        true => after_frame(&prefs.window.clone(), move || prefs.reveal_extension()),
        false => prefs.reveal_extension(),
    }
}

/// Opens the preferences window on the Problems page (the "Show Problems" button of the
/// config problem banner).
pub fn present_problems(app: &PyTTYApplication, parent: Option<&impl IsA<gtk::Window>>) {
    present(app, parent);
    if let Some(prefs) = current() {
        prefs.show(problems_page::PAGE);
    }
}

/// The titles of the rows of the Problems page of the open window, for scripted checks.
pub fn debug_problems() -> Option<Vec<String>> {
    current().map(|prefs| prefs.problems.titles())
}

/// Whether the Problems page of the open window is in the sidebar, for scripted checks.
pub fn debug_problems_shown() -> Option<bool> {
    current().map(|prefs| prefs.stack.page(&prefs.problems.page).is_visible())
}

/// The config was applied (`ConfigReloaded`) or did not load (`ConfigFailed`): show the
/// scheme choices and the lists in effect, and the colours of the scheme files.
pub fn config_changed() {
    if let Some(prefs) = current() {
        prefs.refresh();
    }
}

/// One value for the dark and one for the light appearance.
#[derive(Clone, Default, PartialEq)]
pub struct PerAppearance<T> {
    pub dark: T,
    pub light: T,
}

impl<T> PerAppearance<T> {
    pub fn new(mut value: impl FnMut(Appearance) -> T) -> Self {
        Self {
            dark: value(Appearance::Dark),
            light: value(Appearance::Light),
        }
    }

    pub fn get(&self, appearance: Appearance) -> &T {
        match appearance {
            Appearance::Dark => &self.dark,
            Appearance::Light => &self.light,
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (Appearance, &T)> {
        [
            (Appearance::Dark, &self.dark),
            (Appearance::Light, &self.light),
        ]
        .into_iter()
    }
}

/// The config key that names the scheme in use in `appearance`.
pub fn scheme_key(appearance: Appearance) -> &'static str {
    match appearance {
        Appearance::Dark => "theme.dark",
        Appearance::Light => "theme.light",
    }
}

/// `theme.dark` and `theme.light` of `config`.
pub fn schemes_in_use(config: &Config) -> PerAppearance<String> {
    PerAppearance {
        dark: config.theme.dark.clone(),
        light: config.theme.light.clone(),
    }
}

/// One colour scheme of the list, with its colours.
#[derive(Clone, PartialEq)]
pub struct Scheme {
    pub info: SchemeInfo,
    pub colors: ColorScheme,
}

impl Scheme {
    /// The colours in the scheme's own appearance.
    pub fn theme(&self) -> Theme {
        self.colors.theme(self.info.appearance)
    }
}

/// The colour schemes and the ones in use, as the window shows them.
#[derive(Clone, PartialEq)]
pub struct SchemeList {
    pub dir: Option<PathBuf>,
    pub schemes: Vec<Scheme>,
    pub in_use: PerAppearance<String>,
}

impl SchemeList {
    /// Reads the scheme files (each one time) and the config.
    fn load() -> Self {
        let (dir, in_use) = with_ws(|ws| {
            let dir = ws.config_path().map(Config::themes_dir);
            (dir, schemes_in_use(ws.config()))
        });
        let schemes = load_color_schemes(dir.as_deref())
            .into_iter()
            .map(|(info, colors)| Scheme { info, colors })
            .collect();
        Self {
            dir,
            schemes,
            in_use,
        }
    }

    pub fn position(&self, name: &str) -> Option<usize> {
        self.schemes.iter().position(|s| s.info.name == name)
    }

    pub fn find(&self, name: &str) -> Option<&Scheme> {
        self.schemes.iter().find(|s| s.info.name == name)
    }

    /// Each scheme's colours in `appearance`, in list order.
    pub fn themes(&self, appearance: Appearance) -> Vec<Theme> {
        self.schemes
            .iter()
            .map(|s| s.colors.theme(appearance))
            .collect()
    }
}

/// The title of the row of the GNOME Shell extension and of its search result.
const EXTENSION_TITLE: &str = "GNOME Shell Extension";

/// A row that search can find, and where it is: the row of an option, of a shortcut, a page
/// or another row (`key` and `action` are `None`).
struct SearchItem {
    title: String,
    subtitle: String,
    page: &'static str,
    row: gtk::Widget,
    /// The key of the option of the row, for a row of an option.
    key: Option<String>,
    /// The action of a row of the Keyboard Shortcuts page.
    action: Option<Action>,
}

pub struct Prefs {
    pub window: adw::Window,
    toasts: adw::ToastOverlay,
    split: adw::NavigationSplitView,
    stack: adw::ViewStack,
    /// The content side: the selected page, with scheme pages pushed on top.
    pub content: adw::NavigationView,
    root: adw::NavigationPage,
    search_bar: gtk::SearchBar,
    preview: Rc<SchemePreview>,
    overrides: ColorOverrides,
    pickers: Vec<SchemePicker>,
    lists: Vec<Rc<ListEditor>>,
    envs: Vec<Rc<EnvEditor>>,
    profile_pickers: Vec<ProfilePicker>,
    extents: Vec<Rc<ExtentRow>>,
    editor: Option<Rc<EditorChooser>>,
    triggers: Rc<EntryEditor>,
    link_rules: Rc<EntryEditor>,
    open_links: Rc<EntryEditor>,
    machines: Rc<EntryEditor>,
    schemes_page: SchemesPage,
    profiles_page: ProfilesPage,
    shortcuts: Rc<ShortcutsPage>,
    problems: ProblemsPage,
    search: Vec<SearchItem>,
    /// The results that the search shows, by index into `search`.
    found: Rc<RefCell<Vec<usize>>>,
    /// What the scheme lists show, to rebuild them only after a change.
    shown: RefCell<Option<Rc<SchemeList>>>,
    /// True while `set` applies an edit of the config: its refreshes keep the scheme files
    /// of `shown`.
    config_only: Cell<bool>,
}

impl Prefs {
    fn new(app: &PyTTYApplication) -> Rc<Self> {
        Rc::new_cyclic(|weak: &Weak<Self>| {
            let window = adw::Window::builder()
                .title("Preferences")
                .default_width(900)
                .default_height(720)
                .width_request(360)
                .height_request(294)
                .build();
            // Before the key capture of the search: a held second key of a sequence that
            // opens the settings must not start a search with its repeats.
            super::window::keep_held_key_from_fields(&window);
            let stack = adw::ViewStack::new();
            let schemes_page = SchemesPage::new(weak.clone());
            let profiles_page = ProfilesPage::new(weak.clone());
            let overrides = ColorOverrides::new(weak.clone(), overridden_colors);
            let shortcuts = ShortcutsPage::new(weak.clone());
            let problems = ProblemsPage::new(weak.clone());
            problems.attach(&stack);
            let triggers = EntryEditor::new(EntryKind::Trigger, weak.clone());
            let link_rules = EntryEditor::new(EntryKind::LinkRule, weak.clone());
            let open_links = EntryEditor::new(EntryKind::LinkOpen, weak.clone());
            let machines = EntryEditor::new(EntryKind::Machine, weak.clone());
            let (preview, pickers, lists, envs, profile_pickers, extents, editor, search) =
                add_pages(
                    app,
                    weak,
                    &stack,
                    (&schemes_page, &profiles_page),
                    &shortcuts,
                    &overrides,
                    [&triggers, &link_rules, &open_links, &machines],
                );
            // Also while the Problems page, first in the sidebar, shows.
            let first = SETTINGS_PAGES[0];
            stack.set_visible_child_name(first.id);

            let (search_bar, search_entry, results, found) = search_widgets(weak.clone());
            let sidebar = adw::ViewSwitcherSidebar::builder().stack(&stack).build();
            let search_button = gtk::ToggleButton::builder()
                .icon_name("system-search-symbolic")
                .tooltip_text("Search")
                .build();
            search_button
                .bind_property("active", &search_bar, "search-mode-enabled")
                .bidirectional()
                .build();
            let sidebar_header = adw::HeaderBar::new();
            sidebar_header.pack_end(&search_button);
            let sidebar_view = adw::ToolbarView::new();
            sidebar_view.add_top_bar(&sidebar_header);
            sidebar_view.add_top_bar(&search_bar);
            sidebar_view.set_content(Some(&sidebar));
            let sidebar_page = adw::NavigationPage::builder()
                .title("Preferences")
                .child(&sidebar_view)
                .build();
            search_bar.set_key_capture_widget(Some(&window));

            let pages_or_results = gtk::Stack::new();
            pages_or_results.add_named(&stack, Some("pages"));
            pages_or_results.add_named(&results, Some("search"));
            let content_view = adw::ToolbarView::new();
            content_view.add_top_bar(&adw::HeaderBar::new());
            content_view.set_content(Some(&pages_or_results));
            let root = adw::NavigationPage::builder()
                .tag("root")
                .title(first.title)
                .child(&content_view)
                .build();
            let content = adw::NavigationView::new();
            content.add(&root);
            let prefs = weak.clone();
            content.connect_popped(move |_, page| {
                if let Some(prefs) = prefs.upgrade() {
                    prefs.schemes_page.forget(page);
                    prefs.profiles_page.forget(page);
                }
            });
            let content_page = adw::NavigationPage::builder()
                .title(first.title)
                .child(&content)
                .build();
            root.bind_property("title", &content_page, "title")
                .sync_create()
                .build();

            let split = adw::NavigationSplitView::builder()
                .sidebar(&sidebar_page)
                .content(&content_page)
                .min_sidebar_width(200.0)
                .max_sidebar_width(260.0)
                .show_content(true)
                .build();
            let toasts = adw::ToastOverlay::new();
            toasts.set_child(Some(&split));
            window.set_content(Some(&toasts));

            let breakpoint = adw::Breakpoint::new(
                adw::BreakpointCondition::parse("max-width: 600sp").expect("a valid condition"),
            );
            breakpoint.add_setter(&split, "collapsed", Some(&true.to_value()));
            window.add_breakpoint(breakpoint);
            split.connect_collapsed_notify(glib::clone!(
                #[weak]
                sidebar,
                move |split| sidebar.set_mode(if split.is_collapsed() {
                    adw::SidebarMode::Page
                } else {
                    adw::SidebarMode::Sidebar
                })
            ));
            let prefs = weak.clone();
            split.connect_collapsed_notify(move |_| {
                if let Some(prefs) = prefs.upgrade() {
                    prefs.update_problems();
                }
            });
            sidebar.connect_activated(glib::clone!(
                #[weak]
                split,
                move |_| split.set_show_content(true)
            ));
            // Another page: leave search and any scheme page open on top.
            stack.connect_visible_child_notify(glib::clone!(
                #[weak]
                root,
                #[weak]
                content,
                #[weak]
                search_entry,
                #[strong]
                shortcuts,
                move |stack| {
                    // GNOME's shortcuts can have changed since the page was last shown.
                    if matches!(
                        stack.visible_child_name().as_deref(),
                        Some(SHORTCUTS_PAGE | "hotkey")
                    ) {
                        shortcuts.reload_gnome();
                    }
                    if let Some(title) = stack.visible_child().map(|c| stack.page(&c).title()) {
                        root.set_title(title.as_deref().unwrap_or_default());
                    }
                    content.pop_to_page(&root);
                    search_entry.set_text("");
                }
            ));
            search_entry.connect_search_changed(glib::clone!(
                #[weak]
                pages_or_results,
                #[weak]
                root,
                #[weak]
                content,
                #[weak]
                stack,
                #[weak]
                split,
                move |entry| {
                    let searching = !entry.text().is_empty();
                    pages_or_results.set_visible_child_name(if searching {
                        "search"
                    } else {
                        "pages"
                    });
                    let title = if searching {
                        Some("Search Results".into())
                    } else {
                        stack.visible_child().and_then(|c| stack.page(&c).title())
                    };
                    root.set_title(title.as_deref().unwrap_or_default());
                    if searching {
                        // The results are on the root page, under a scheme or profile page.
                        content.pop_to_page(&root);
                        split.set_show_content(true);
                    }
                }
            ));

            // Esc closes the search, goes back from a scheme page, then closes the window
            // (the search entry takes it first while it has the focus).
            let escape = gtk::ShortcutController::new();
            escape.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("Escape"),
                Some(gtk::CallbackAction::new(glib::clone!(
                    #[weak]
                    content,
                    #[weak]
                    window,
                    #[weak]
                    search_bar,
                    #[upgrade_or]
                    glib::Propagation::Proceed,
                    move |_, _| {
                        if search_bar.is_search_mode() {
                            search_bar.set_search_mode(false);
                        } else if !content.pop() {
                            window.close();
                        }
                        glib::Propagation::Stop
                    }
                ))),
            ));
            window.add_controller(escape);
            // Ctrl+F opens the search as the magnifying glass does, with the focus in its
            // entry. In the bubble phase: a shortcut recorder that has the focus gets the
            // key first, and a text field does not use it.
            let find = gtk::ShortcutController::new();
            find.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Control>f"),
                Some(gtk::CallbackAction::new(glib::clone!(
                    #[weak]
                    search_bar,
                    #[weak]
                    search_entry,
                    #[upgrade_or]
                    glib::Propagation::Proceed,
                    move |_, _| {
                        search_bar.set_search_mode(true);
                        search_entry.grab_focus();
                        search_entry.select_region(0, -1);
                        glib::Propagation::Stop
                    }
                ))),
            ));
            window.add_controller(find);
            window.connect_close_request(|_| {
                PREFS.take();
                glib::Propagation::Proceed
            });

            Self {
                window,
                toasts,
                split,
                stack,
                content,
                root,
                search_bar,
                preview,
                overrides,
                pickers,
                lists,
                envs,
                profile_pickers,
                extents,
                editor,
                triggers,
                link_rules,
                open_links,
                machines,
                schemes_page,
                profiles_page,
                shortcuts,
                problems,
                search,
                found,
                shown: RefCell::new(None),
                config_only: Cell::new(false),
            }
        })
        .init()
    }

    fn init(self: Rc<Self>) -> Rc<Self> {
        self.refresh();
        self.shortcuts.reload_gnome();
        self
    }

    /// The scheme list that the window shows.
    pub fn scheme_list(&self) -> Rc<SchemeList> {
        let shown = self.shown.borrow().clone();
        shown.expect("the window refreshes when it opens")
    }

    pub fn schemes_page(&self) -> &SchemesPage {
        &self.schemes_page
    }

    pub fn profiles_page(&self) -> &ProfilesPage {
        &self.profiles_page
    }

    pub fn add_toast(&self, toast: adw::Toast) {
        self.toasts.add_toast(toast);
    }

    /// Shows `message` as plain text (it can hold scheme names and paths).
    pub fn toast(&self, message: &str) {
        self.toasts.add_toast(
            adw::Toast::builder()
                .title(message)
                .use_markup(false)
                .build(),
        );
    }

    /// Writes one option; problems (validation, unreadable file) show as a toast. The
    /// `ConfigReloaded` that follows refreshes the window; after a problem, the refresh
    /// here makes a scheme picker show the scheme in use again. No scheme file changes, so
    /// these refreshes do not read the scheme files again.
    pub fn set(&self, key: &str, value: ConfigValue) {
        self.edit_config(|ws| ws.set_config(key, value));
    }

    /// [`Prefs::set`] for any edit of the config file through the workspace, such as
    /// `Workspace::create_profile`. Returns whether the edit was applied.
    pub fn edit_config(
        &self,
        edit: impl FnOnce(&mut Workspace) -> Result<(), ConfigError>,
    ) -> bool {
        self.config_only.set(true);
        let result = with_ws(edit);
        if let Err(err) = &result {
            self.toast(&err.to_string());
            self.refresh();
        }
        if let Some(app) = PyTTYApplication::get() {
            app.pump();
        }
        self.config_only.set(false);
        result.is_ok()
    }

    /// Shows the current config and schemes. The scheme pickers and cards are rebuilt
    /// only when a scheme, its colours or the schemes in use changed, and the rows of a
    /// list editor only when its list changed.
    pub fn refresh(&self) {
        let shown = self.shown.borrow().clone();
        let list = match &shown {
            Some(shown) if self.config_only.get() => SchemeList {
                in_use: with_ws(|ws| schemes_in_use(ws.config())),
                ..SchemeList::clone(shown)
            },
            _ => SchemeList::load(),
        };
        let (rebuild, changed) = match &shown {
            Some(shown) => {
                let rebuild = shown.schemes != list.schemes;
                (rebuild, rebuild || shown.in_use != list.in_use)
            }
            None => (true, true),
        };
        let list = Rc::new(list);
        self.shown.replace(Some(list.clone()));
        // Also without a change: a picker can show a selection that `set_config` rejected.
        for picker in &self.pickers {
            picker.update(&list, rebuild);
        }
        if changed {
            self.schemes_page.update_cards(&list);
        }
        self.schemes_page.update_detail(&list);
        self.preview.refresh();
        self.overrides.update();
        for list in &self.lists {
            list.update();
        }
        for env in &self.envs {
            env.update();
        }
        for picker in &self.profile_pickers {
            picker.update();
        }
        for extent in &self.extents {
            extent.update();
        }
        if let Some(editor) = &self.editor {
            editor.update();
        }
        self.shortcuts.update();
        self.triggers.update();
        self.link_rules.update();
        self.open_links.update();
        self.machines.update();
        self.profiles_page.update(&list, rebuild);
        self.update_problems();
    }

    /// Shows the problems of the config on the Problems page, with icon buttons in a narrow
    /// window.
    fn update_problems(&self) {
        let problems = with_ws(|ws| ws.config_problems());
        let compact = self.split.is_collapsed();
        self.problems.update(&self.stack, self, problems, compact);
    }

    /// Shows a page by stack name, a scheme's page with `scheme:<name>`, a profile's page
    /// with `profile:<name>`, the results of `search:<text>`, or with `pages` the page list
    /// of the narrow layout.
    pub fn show(&self, target: &str) {
        if target == "pages" {
            self.split.set_show_content(false);
            return;
        }
        if let Some(text) = target.strip_prefix("search:") {
            self.search_bar.set_search_mode(true);
            if let Some(entry) = self.search_bar.child().and_downcast::<gtk::SearchEntry>() {
                entry.set_text(text);
            }
            return;
        }
        if let Some(profile) = target.strip_prefix("profile:") {
            self.stack.set_visible_child_name(PROFILES_PAGE);
            self.profiles_page.open(profile);
            self.split.set_show_content(true);
            return;
        }
        match target.strip_prefix("scheme:") {
            Some(scheme) => {
                self.stack.set_visible_child_name("color-schemes");
                self.schemes_page.open(scheme);
            }
            None => {
                self.stack.set_visible_child_name(target);
                self.content.pop_to_tag("root");
            }
        }
        self.split.set_show_content(true);
    }

    /// Whether the window has a row for the option at `key`: a field of a profile is on the
    /// page of its profile.
    pub fn has_row(&self, key: &str) -> bool {
        match pytty_core::config::split_profile_key(key) {
            Some((profile, _)) => with_ws(|ws| ws.config().profiles.contains_key(&profile)),
            None => self
                .search
                .iter()
                .any(|item| item.key.as_deref() == Some(key)),
        }
    }

    /// Shows the row of the option at `key`, or the page of the profile of a field of a
    /// profile (a problem of the Problems page leads there).
    pub fn reveal_option(&self, key: &str) {
        if let Some((profile, _)) = pytty_core::config::split_profile_key(key) {
            self.show(&format!("profile:{profile}"));
        } else if let Some(item) = self.search.iter().find(|i| i.key.as_deref() == Some(key)) {
            self.reveal(item.page, &item.row);
        }
    }

    /// Shows the row of the GNOME Shell extension, on the desktop that has it.
    fn reveal_extension(&self) {
        let found = self.search.iter().find(|item| {
            item.page == "window" && item.key.is_none() && item.title == EXTENSION_TITLE
        });
        if let Some(item) = found {
            self.reveal(item.page, &item.row);
        }
    }

    fn reveal(&self, page: &str, row: &gtk::Widget) {
        self.search_bar.set_search_mode(false);
        self.stack.set_visible_child_name(page);
        self.root.set_title(
            self.stack
                .child_by_name(page)
                .and_then(|c| self.stack.page(&c).title())
                .as_deref()
                .unwrap_or_default(),
        );
        self.split.set_show_content(true);
        // Focus scrolls the page to the row by the row's allocation. A page that was never
        // shown has none yet, and a hidden page keeps an old one when the window size
        // changes: focus the row after the layout of the next frame.
        let row = row.clone();
        after_frame(&self.window, move || {
            // A group (the extension) takes no focus: its first row takes it.
            if !row.grab_focus() {
                row.child_focus(gtk::DirectionType::TabForward);
            }
        });
    }
}

/// Runs `then` once after the next frame of `widget`.
fn after_frame(widget: &impl IsA<gtk::Widget>, then: impl FnOnce() + 'static) {
    let Some(clock) = widget.frame_clock() else {
        return;
    };
    let then = Cell::new(Some(then));
    let handler = Rc::new(Cell::new(None));
    let id = clock.connect_after_paint(glib::clone!(
        #[strong]
        handler,
        move |clock| {
            if let Some(id) = handler.take() {
                clock.disconnect(id);
            }
            if let Some(then) = then.take() {
                then();
            }
        }
    ));
    handler.set(Some(id));
    clock.request_phase(gtk::gdk::FrameClockPhase::AFTER_PAINT);
}

/// The rows of the pages that a refresh updates, and the rows that search finds.
type PageRows = (
    Rc<SchemePreview>,
    Vec<SchemePicker>,
    Vec<Rc<ListEditor>>,
    Vec<Rc<EnvEditor>>,
    Vec<ProfilePicker>,
    Vec<Rc<ExtentRow>>,
    Option<Rc<EditorChooser>>,
    Vec<SearchItem>,
);

/// Adds the pages of [`SETTINGS_PAGES`] in order, then [`MACHINES_PAGE`], with the Color Schemes page after Appearance,
/// to `stack`.
fn add_pages(
    app: &PyTTYApplication,
    weak: &Weak<Prefs>,
    stack: &adw::ViewStack,
    (schemes_page, profiles_page): (&SchemesPage, &ProfilesPage),
    shortcuts: &Rc<ShortcutsPage>,
    overrides: &ColorOverrides,
    [triggers, link_rules, open_links, machines]: [&Rc<EntryEditor>; 4],
) -> PageRows {
    let (preview, preview_group) = SchemePreview::new();
    let mut pickers = Vec::new();
    let mut lists = Vec::new();
    let mut envs = Vec::new();
    let mut profile_pickers = Vec::new();
    let mut extents = Vec::new();
    let mut editor: Option<Rc<EditorChooser>> = None;
    let mut search = Vec::new();
    // The prefix key has its row on the Keyboard Shortcuts page.
    let options: Vec<ConfigOption> = with_ws(|ws| ws.config().options())
        .into_iter()
        .filter(|o| !is_color_override_section(o.section) && o.key != PREFIX_OPTION_KEY)
        .collect();
    // The group of the GNOME Shell extension on the Window page, which comes before Hotkey Window.
    let mut extension: Option<adw::PreferencesGroup> = None;
    for def in SETTINGS_PAGES.iter().chain([&MACHINES_PAGE]) {
        let name = def.id;
        let title = def.title;
        let icon = page_icon(name);
        match def.kind {
            SettingsPageKind::Profiles => {
                add_page(stack, &mut search, &profiles_page.page, (name, title, icon));
                for (row_title, subtitle, row) in profiles_page.search_rows() {
                    search.push(SearchItem {
                        title: row_title,
                        subtitle,
                        page: name,
                        row,
                        key: None,
                        action: None,
                    });
                }
            }
            SettingsPageKind::Shortcuts => {
                add_page(stack, &mut search, &shortcuts.page, (name, title, icon));
                search.push(SearchItem {
                    title: "Prefix key".to_owned(),
                    subtitle: format!("{title} › Key Sequences"),
                    page: name,
                    row: shortcuts.prefix_row(),
                    key: Some(PREFIX_OPTION_KEY.to_owned()),
                    action: None,
                });
                for (action, row_title, group, row) in shortcuts.search_rows() {
                    search.push(SearchItem {
                        title: row_title,
                        subtitle: format!("{title} › {group}"),
                        page: name,
                        row,
                        key: None,
                        action: Some(action),
                    });
                }
            }
            SettingsPageKind::Entries(EntryKind::Trigger) => {
                add_page(stack, &mut search, &triggers.page(), (name, title, icon));
            }
            SettingsPageKind::Entries(EntryKind::Machine) => {
                add_page(stack, &mut search, &machines.page(), (name, title, icon));
            }
            SettingsPageKind::Entries(_) => {}
            SettingsPageKind::Sections => {
                let page = adw::PreferencesPage::new();
                if name == "hotkey" {
                    page.add(&quick_terminal_status(app, weak.clone()));
                    if let Some(extension) = &extension {
                        page.add(&extension_link(app, weak.clone(), extension));
                    }
                }
                let mut groups: Vec<(&str, adw::PreferencesGroup)> = Vec::new();
                for &section in def.sections {
                    for option in options.iter().filter(|o| o.section == section) {
                        let group = match groups.iter().find(|(s, _)| *s == option.section) {
                            Some((_, group)) => group.clone(),
                            None => {
                                if option.section == "theme" {
                                    page.add(&preview_group);
                                    page.add(&overrides.group);
                                }
                                let group = adw::PreferencesGroup::builder()
                                    .title(section_title(option))
                                    .build();
                                page.add(&group);
                                groups.push((option.section, group.clone()));
                                group
                            }
                        };
                        // Link Rules and Open Links are shown inline as EntryEditor groups below.
                        if option.kind == OptionKind::Table {
                            continue;
                        }
                        let row = match option.kind {
                            OptionKind::ColorScheme => {
                                let picker =
                                    SchemePicker::new(option, committer(option, weak.clone()));
                                let row = picker.row.clone().upcast();
                                pickers.push(picker);
                                row
                            }
                            OptionKind::TextList => {
                                let list = ListEditor::new(option, committer(option, weak.clone()));
                                let row = list.row.clone().upcast();
                                lists.push(list);
                                row
                            }
                            OptionKind::Environment => {
                                let env = EnvEditor::new(option, committer(option, weak.clone()));
                                let row = env.row.clone().upcast();
                                envs.push(env);
                                row
                            }
                            OptionKind::Profile => {
                                let picker =
                                    ProfilePicker::new(option, committer(option, weak.clone()));
                                let row = picker.row.clone().upcast();
                                profile_pickers.push(picker);
                                row
                            }
                            OptionKind::PercentOrCount { .. } => {
                                let extent =
                                    ExtentRow::new(option, committer(option, weak.clone()));
                                let row = extent.row.clone().upcast();
                                extents.push(extent);
                                row
                            }
                            OptionKind::Shortcut => shortcuts.hotkey_row(option),
                            _ if option.key == editor_chooser::EDITOR => {
                                let chooser = EditorChooser::new(weak.clone());
                                let row = chooser.program.row.clone().upcast();
                                editor = Some(chooser);
                                row
                            }
                            _ => match &editor {
                                Some(chooser) if option.key == editor_chooser::IN_TERMINAL => {
                                    chooser.in_terminal.clone().upcast()
                                }
                                _ => row(option, weak.clone()),
                            },
                        };
                        if let Some(row) = row.downcast_ref::<adw::ActionRow>() {
                            super::quick::adapt_row(row, &option.key, &option.help);
                        }
                        group.add(&row);
                        if option.kind == OptionKind::Profile
                            && let Some(picker) = profile_pickers.last()
                        {
                            group.add(&picker.manage);
                        }
                        if option.key == editor_chooser::EDITOR
                            && let Some(chooser) = &editor
                        {
                            group.add(&chooser.program.command);
                            group.add(&chooser.problem);
                        }
                        search.push(SearchItem {
                            title: option.title.to_owned(),
                            subtitle: format!("{title} › {}", section_title(option)),
                            page: name,
                            row,
                            key: Some(option.key.clone()),
                            action: None,
                        });
                    }
                }
                for &kind in def.entries {
                    let entry_editor = match kind {
                        EntryKind::LinkOpen => open_links,
                        EntryKind::LinkRule => link_rules,
                        EntryKind::Trigger => triggers,
                        EntryKind::Machine => machines,
                    };
                    page.add(&entry_editor.group);
                    search.push(SearchItem {
                        title: kind.title().to_owned(),
                        subtitle: format!("{title} › {}", kind.title()),
                        page: name,
                        row: entry_editor.add.clone().upcast(),
                        key: Some(kind.key().to_owned()),
                        action: None,
                    });
                }
                if name == "general" {
                    page.add(&config_file_group());
                }
                if name == "window" {
                    extension = super::gnome_extension::group();
                    if let Some(group) = &extension {
                        page.add(group);
                        search.push(SearchItem {
                            title: EXTENSION_TITLE.to_owned(),
                            subtitle: format!("{title} › GNOME Shell"),
                            page: name,
                            row: group.clone().upcast(),
                            key: None,
                            action: None,
                        });
                    }
                }
                if !groups.is_empty() || !def.entries.is_empty() {
                    add_page(stack, &mut search, &page, (name, title, icon));
                }
                if name == "appearance" {
                    add_page(
                        stack,
                        &mut search,
                        &schemes_page.page,
                        (
                            "color-schemes",
                            "Color Schemes",
                            "applications-graphics-symbolic",
                        ),
                    );
                }
            }
        }
    }
    (
        preview,
        pickers,
        lists,
        envs,
        profile_pickers,
        extents,
        editor,
        search,
    )
}

/// Adds `page` (stack name, title, icon) to the sidebar, and a search result that shows it.
fn add_page(
    stack: &adw::ViewStack,
    search: &mut Vec<SearchItem>,
    page: &impl IsA<gtk::Widget>,
    (name, title, icon): (&'static str, &str, &str),
) {
    stack.add_titled_with_icon(page, Some(name), title, icon);
    search.push(SearchItem {
        title: title.to_owned(),
        subtitle: "Page".to_owned(),
        page: name,
        row: page.clone().upcast(),
        key: None,
        action: None,
    });
}

/// The open preferences window, for scripted checks (`ui/debug.rs`).
pub fn debug_window() -> Option<adw::Window> {
    current().map(|prefs| prefs.window.clone())
}

/// Clicks a button of the shortcut row of action `id` in the open window, for scripted
/// checks (see `ShortcutsPage::debug_click`).
pub fn debug_shortcut_click(id: &str, what: &str) -> bool {
    current().is_some_and(|prefs| prefs.shortcuts.debug_click(id, what))
}

/// What the search of the open window shows, for scripted checks: the key of a row of an
/// option, else the title.
pub fn debug_results() -> Vec<String> {
    current().map_or_else(Vec::new, |prefs| {
        let items = prefs.found.borrow();
        let items = items.iter().filter_map(|&i| prefs.search.get(i));
        items
            .map(|item| item.key.clone().unwrap_or_else(|| item.title.clone()))
            .collect()
    })
}

/// Shows a page or a scheme ([`Prefs::show`]) in the open window, for scripted checks.
pub fn debug_show(target: &str) {
    if let Some(prefs) = current() {
        prefs.show(target);
    }
}

/// Shows the Profiles page of the open window: the rows that name a profile send the user
/// there to make and edit profiles.
pub fn show_profiles() {
    if let Some(prefs) = current() {
        prefs.show(PROFILES_PAGE);
    }
}

/// What the search of the window finds for `query`, by index into `items`, with the
/// characters of the title to embolden. First the options in the order of the core
/// (`Config::search_options`), then the shortcuts in its order (`Workspace::search_shortcuts`),
/// then the pages and the other rows whose title has each word of the query that is not a
/// `!not` word, in sidebar order. A hidden row is no result.
fn search_results(items: &[SearchItem], query: &str) -> Vec<(usize, Vec<u32>)> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    let (options, shortcuts) = with_ws(|ws| {
        (
            ws.config().search_options(query),
            ws.search_shortcuts(query),
        )
    });
    let options = options.into_iter().filter_map(|found| {
        let index = items
            .iter()
            .position(|i| i.key.as_deref() == Some(&found.key))?;
        // `matched` indexes the title of the core: "Rules" for the row "Link Rules".
        let same = items[index].title == found.title;
        Some((index, if same { found.matched } else { Vec::new() }))
    });
    let shortcuts = shortcuts.into_iter().filter_map(|info| {
        let index = items.iter().position(|i| i.action == Some(info.action))?;
        Some((index, Vec::new()))
    });
    let query = query.to_lowercase();
    let words: Vec<&str> = query
        .split_whitespace()
        .filter(|word| !word.starts_with('!'))
        .collect();
    let titles = items.iter().enumerate().filter_map(|(index, item)| {
        let title = item.title.to_lowercase();
        let found = item.key.is_none()
            && item.action.is_none()
            && !words.is_empty()
            && words.iter().all(|word| title.contains(word));
        found.then(|| (index, Vec::new()))
    });
    options
        .chain(shortcuts)
        .chain(titles)
        .filter(|(index, _)| items[*index].row.is_visible())
        .collect()
}

/// The search bar for the sidebar, its entry, the results page for the content side and the
/// results that it shows (by index into `Prefs::search`).
fn search_widgets(
    prefs: Weak<Prefs>,
) -> (
    gtk::SearchBar,
    gtk::SearchEntry,
    gtk::Widget,
    Rc<RefCell<Vec<usize>>>,
) {
    let entry = gtk::SearchEntry::builder()
        .placeholder_text("Search Preferences")
        .hexpand(true)
        .build();
    let bar = gtk::SearchBar::builder().child(&entry).build();
    bar.connect_entry(&entry);
    let results = adw::PreferencesGroup::new();
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    results.add(&list);
    let empty = adw::StatusPage::builder()
        .icon_name("edit-find-symbolic")
        .title("No Results Found")
        .description("Try a different search")
        .build();
    let page = adw::PreferencesPage::new();
    page.add(&results);
    let view = gtk::Stack::new();
    view.add_named(&page, Some("results"));
    view.add_named(&empty, Some("empty"));
    let shown: Rc<RefCell<Vec<usize>>> = Rc::default();
    entry.connect_search_changed(glib::clone!(
        #[strong]
        shown,
        #[strong]
        prefs,
        #[weak]
        list,
        #[weak]
        view,
        move |entry| {
            let Some(prefs) = prefs.upgrade() else {
                return;
            };
            list.remove_all();
            let items = &prefs.search;
            let found = search_results(items, &entry.text());
            for (i, matched) in &found {
                let item = &items[*i];
                let row = adw::ActionRow::builder()
                    .title(super::palette::highlight(&item.title, matched))
                    .subtitle(glib::markup_escape_text(&item.subtitle))
                    .activatable(true)
                    .build();
                row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
                list.append(&row);
            }
            view.set_visible_child_name(if found.is_empty() { "empty" } else { "results" });
            shown.replace(found.into_iter().map(|(i, _)| i).collect());
        }
    ));
    let results = shown.clone();
    list.connect_row_activated(move |_, row| {
        let Some(prefs) = prefs.upgrade() else {
            return;
        };
        let Some(&index) = shown.borrow().get(row.index() as usize) else {
            return;
        };
        if let Some(item) = prefs.search.get(index) {
            prefs.reveal(item.page, &item.row);
        }
    });
    (bar, entry, view.upcast(), results)
}

/// A picker of a `ColorScheme` option (`theme.dark`, `theme.light`, the `dark_theme` and
/// `light_theme` of a profile): the schemes with their swatches.
pub struct SchemePicker {
    pub row: adw::ComboRow,
    key: String,
    /// The scheme in use when it is not in the list.
    missing: RefCell<Option<String>>,
    appearance: Appearance,
    names: Rc<RefCell<Vec<String>>>,
    updating: Rc<Cell<bool>>,
}

impl SchemePicker {
    pub fn new(option: &ConfigOption, commit: impl Fn(ConfigValue) + 'static) -> Self {
        let row = adw::ComboRow::builder()
            .title(option.title)
            .subtitle(&option.help)
            .build();
        row.set_factory(Some(&combo_value_factory()));
        let names: Rc<RefCell<Vec<String>>> = Rc::default();
        let updating = Rc::new(Cell::new(false));
        let commit = Rc::new(commit);
        row.connect_selected_notify(glib::clone!(
            #[strong]
            names,
            #[strong]
            updating,
            move |row| {
                let name = names.borrow().get(row.selected() as usize).cloned();
                if let (false, Some(name)) = (updating.get(), name) {
                    // After the drop-down's own selection handling: the refresh that follows
                    // the write can replace its entries (a missing scheme goes away).
                    let commit = commit.clone();
                    glib::idle_add_local_once(move || commit(ConfigValue::Text(name)));
                }
            }
        ));
        let light =
            option.key == scheme_key(Appearance::Light) || option.key.ends_with(".light_theme");
        Self {
            key: option.key.clone(),
            missing: RefCell::new(None),
            appearance: if light {
                Appearance::Light
            } else {
                Appearance::Dark
            },
            row,
            names,
            updating,
        }
    }

    /// Selects the scheme in use; with `rebuild` also lists the schemes again.
    pub fn update(&self, list: &SchemeList, rebuild: bool) {
        let Some(option) = with_ws(|ws| ws.config().option(&self.key)) else {
            return;
        };
        self.updating.set(true);
        let name = &text_of(current_value(&option));
        let selected = list.position(name);
        // A scheme that is gone (or never was) gets an entry of its own, last.
        let missing = selected.is_none().then(|| name.clone());
        if rebuild || *self.missing.borrow() != missing {
            self.rebuild(list, missing.as_deref());
            self.missing.replace(missing);
        }
        let position = selected.unwrap_or(list.schemes.len()) as u32;
        if self.row.selected() != position {
            self.row.set_selected(position);
        }
        self.row.set_subtitle(&match selected {
            Some(_) => option.help,
            // `AdwComboRow` shows its subtitle without markup.
            None => format!("The scheme “{name}” is missing. Pick another one."),
        });
        self.updating.set(false);
    }

    /// Lists the schemes, and `missing` after them. Picking the missing entry writes
    /// nothing: it has no name in `names`.
    fn rebuild(&self, list: &SchemeList, missing: Option<&str>) {
        let mut labels: Vec<String> = list.schemes.iter().map(|s| s.info.title.clone()).collect();
        labels.extend(missing.map(|name| format!("{name} (Missing)")));
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        self.row.set_model(Some(&gtk::StringList::new(&labels)));
        let themes = list.themes(self.appearance);
        self.row.set_list_factory(Some(&swatch_factory(themes)));
        self.names
            .replace(list.schemes.iter().map(|s| s.info.name.clone()).collect());
    }
}

/// One row, below the preview, for a config that sets colour override options (or
/// on the page of a profile, colours of the profile): it names them, and "Remove" removes
/// them from the file. Hidden when the config sets none.
pub struct ColorOverrides {
    pub group: adw::PreferencesGroup,
    row: adw::ActionRow,
    /// The keys of the colour options that the config sets.
    keys: Rc<dyn Fn() -> Vec<String>>,
}

impl ColorOverrides {
    pub fn new(prefs: Weak<Prefs>, keys: impl Fn() -> Vec<String> + 'static) -> Self {
        let keys: Rc<dyn Fn() -> Vec<String>> = Rc::new(keys);
        let remove = gtk::Button::builder()
            .child(
                &adw::ButtonContent::builder()
                    .icon_name("edit-clear-symbolic")
                    .label("Remove")
                    .build(),
            )
            .valign(gtk::Align::Center)
            .build();
        remove.connect_clicked(glib::clone!(
            #[strong]
            keys,
            move |_| {
                if let Some(prefs) = prefs.upgrade() {
                    for key in keys() {
                        prefs.set(&key, ConfigValue::Unset);
                    }
                }
            }
        ));
        let warning = gtk::Image::builder()
            .icon_name("dialog-warning-symbolic")
            .css_classes(["warning"])
            .build();
        warning.update_property(&[gtk::accessible::Property::Label("Warning")]);
        let row = adw::ActionRow::builder()
            .title("Colors Set in config.toml")
            .build();
        row.add_prefix(&warning);
        row.add_suffix(&remove);
        let group = adw::PreferencesGroup::new();
        group.add(&row);
        Self { group, row, keys }
    }

    pub fn update(&self) {
        let keys = (self.keys)();
        self.row.set_subtitle(&format!(
            "These colors replace the colors of the schemes in use: {}",
            keys.join(", ")
        ));
        self.group.set_visible(!keys.is_empty());
    }
}

/// The keys of the colour override options that the config sets.
fn overridden_colors() -> Vec<String> {
    with_ws(|ws| ws.config().options())
        .into_iter()
        // Not `Unset`: an absent `palette` or `palette_overrides` is an empty list or table.
        .filter(|o| is_color_override_section(o.section) && o.value != o.default)
        .map(|o| o.key)
        .collect()
}

fn section_title(option: &ConfigOption) -> &'static str {
    if option.section.is_empty() {
        "General"
    } else {
        option.section_title
    }
}

pub fn current_value(option: &ConfigOption) -> &ConfigValue {
    match &option.value {
        ConfigValue::Unset => &option.default,
        value => value,
    }
}

pub fn text_of(value: &ConfigValue) -> String {
    match value {
        ConfigValue::Text(s) => s.clone(),
        ConfigValue::Integer(i) => i.to_string(),
        ConfigValue::Float(f) => f.to_string(),
        ConfigValue::Bool(b) => b.to_string(),
        ConfigValue::Unset | ConfigValue::List(_) | ConfigValue::Table(_) => String::new(),
    }
}

/// A colour button's colour, without alpha.
pub fn rgb_of(c: &gtk::gdk::RGBA) -> Rgb {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Rgb::new(byte(c.red()), byte(c.green()), byte(c.blue()))
}

pub fn rgba_of(c: Rgb) -> gtk::gdk::RGBA {
    let unit = |v: u8| f32::from(v) / 255.0;
    gtk::gdk::RGBA::new(unit(c.r), unit(c.g), unit(c.b), 1.0)
}

/// Writes a value of `option` through [`Prefs::set`].
fn committer(option: &ConfigOption, prefs: Weak<Prefs>) -> impl Fn(ConfigValue) + 'static {
    let key = option.key.clone();
    move |value| {
        if let Some(prefs) = prefs.upgrade() {
            prefs.set(&key, value);
        }
    }
}

fn row(option: &ConfigOption, prefs: Weak<Prefs>) -> gtk::Widget {
    option_row(option, committer(option, prefs))
}

/// Maximum width (in logical pixels) for a closed `AdwComboRow` value to stay unellipsized.
/// In `AdwActionRow`, a wrapping multi-line subtitle has a large unwrapped natural width, so
/// GTK's box allocation shrinks any ellipsized suffix to its minimum width ("..."). Keeping
/// values up to this width unellipsized ensures every built-in option displays in full beside
/// multi-line subtitles while still fitting in a 360 px window.
const COMBO_VALUE_MAX_UNELLIPSIZED_PX: i32 = 220;

/// Minimum width (in average characters) for an ellipsized value on a closed `AdwComboRow`
/// so a long subtitle cannot crush a long user-defined name to "...".
const COMBO_VALUE_MIN_CHARS: i32 = 20;

/// Maximum natural width (in average characters) for the selected value on a closed
/// `AdwComboRow`.
pub const COMBO_VALUE_MAX_CHARS: i32 = 32;

/// Maximum natural width (in average characters) for items in an open `AdwComboRow` popover.
pub const COMBO_LIST_MAX_CHARS: i32 = 48;

/// Factory for the selected value on a closed `AdwComboRow`.
pub fn combo_value_factory() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("a ListItem");
        let label = gtk::Label::builder()
            .xalign(0.0)
            .valign(gtk::Align::Center)
            .build();
        item.set_child(Some(&label));
    });
    factory.connect_bind(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("a ListItem");
        let label = item.child().and_downcast::<gtk::Label>().expect("a Label");
        let text = item
            .item()
            .and_downcast::<gtk::StringObject>()
            .map(|s| s.string())
            .unwrap_or_default();
        label.set_label(&text);
        label.set_tooltip_text((!text.is_empty()).then_some(text.as_str()));
        let (text_px, _) = label.create_pango_layout(Some(&text)).pixel_size();
        if text_px <= COMBO_VALUE_MAX_UNELLIPSIZED_PX {
            label.set_ellipsize(pango::EllipsizeMode::None);
            label.set_width_chars(-1);
            label.set_max_width_chars(-1);
        } else {
            label.set_ellipsize(pango::EllipsizeMode::End);
            label.set_width_chars(COMBO_VALUE_MIN_CHARS);
            label.set_max_width_chars(COMBO_VALUE_MAX_CHARS);
        }
    });
    factory
}

/// Factory for the popup list of a text `AdwComboRow`, with full option labels (up to
/// [`COMBO_LIST_MAX_CHARS`]), tooltips and a checkmark on the selected item.
fn combo_list_factory(row: &adw::ComboRow) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("a ListItem");
        let box_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let label = gtk::Label::builder()
            .xalign(0.0)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .ellipsize(pango::EllipsizeMode::End)
            .max_width_chars(COMBO_LIST_MAX_CHARS)
            .build();
        let check = gtk::Image::builder()
            .icon_name("object-select-symbolic")
            .valign(gtk::Align::Center)
            .opacity(0.0)
            .build();
        box_row.append(&label);
        box_row.append(&check);
        item.set_child(Some(&box_row));
    });
    let handlers: Rc<RefCell<HashMap<usize, glib::SignalHandlerId>>> = Rc::default();
    let row_bind = row.downgrade();
    let handlers_bind = handlers.clone();
    factory.connect_bind(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("a ListItem");
        let box_row = item.child().and_downcast::<gtk::Box>().expect("a Box");
        let label = box_row
            .first_child()
            .and_downcast::<gtk::Label>()
            .expect("a Label");
        let check = box_row
            .last_child()
            .and_downcast::<gtk::Image>()
            .expect("an Image");
        let text = item
            .item()
            .and_downcast::<gtk::StringObject>()
            .map(|s| s.string())
            .unwrap_or_default();
        label.set_label(&text);
        label.set_tooltip_text((!text.is_empty()).then_some(text.as_str()));
        let key = item.as_ptr() as usize;
        if let Some(row) = row_bind.upgrade() {
            if let Some(old) = handlers_bind.borrow_mut().remove(&key) {
                row.disconnect(old);
            }
            check.set_opacity(if row.selected() == item.position() {
                1.0
            } else {
                0.0
            });
            let id = row.connect_selected_notify(glib::clone!(
                #[weak]
                item,
                #[weak]
                check,
                move |row| {
                    check.set_opacity(if row.selected() == item.position() {
                        1.0
                    } else {
                        0.0
                    });
                }
            ));
            handlers_bind.borrow_mut().insert(key, id);
        }
    });
    let row_unbind = row.downgrade();
    factory.connect_unbind(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().expect("a ListItem");
        let key = item.as_ptr() as usize;
        if let Some(id) = handlers.borrow_mut().remove(&key)
            && let Some(row) = row_unbind.upgrade()
        {
            row.disconnect(id);
        }
    });
    factory
}

/// Attaches widened value and popup list factories to a text `AdwComboRow`. When the row uses
/// its subtitle for the selected value, only the popup list factory is set.
pub fn widen_combo_row(row: &adw::ComboRow) {
    if !row.uses_subtitle() {
        row.set_factory(Some(&combo_value_factory()));
    }
    row.set_list_factory(Some(&combo_list_factory(row)));
}

/// The row of `option` by its kind, showing its value (its default when unset), that writes
/// a new value with `commit`.
pub fn option_row(option: &ConfigOption, commit: impl Fn(ConfigValue) + 'static) -> gtk::Widget {
    let value = current_value(option);
    match &option.kind {
        OptionKind::Bool => {
            let row = adw::SwitchRow::builder()
                .title(option.title)
                .subtitle(&option.help)
                .active(matches!(value, ConfigValue::Bool(true)))
                .build();
            row.connect_active_notify(move |row| commit(ConfigValue::Bool(row.is_active())));
            row.upcast()
        }
        OptionKind::Integer { min, max } => {
            let row = adw::SpinRow::with_range(*min as f64, *max as f64, 1.0);
            row.set_title(option.title);
            row.set_subtitle(&option.help);
            row.set_value(match value {
                ConfigValue::Integer(i) => *i as f64,
                _ => *min as f64,
            });
            row.connect_value_notify(move |row| {
                commit(ConfigValue::Integer(row.value().round() as i64))
            });
            row.upcast()
        }
        OptionKind::Float { min, max } => {
            let step = if max - min > 10.0 { 0.5 } else { 0.05 };
            let row = adw::SpinRow::with_range(*min, *max, step);
            row.set_digits(2);
            row.set_title(option.title);
            row.set_subtitle(&option.help);
            row.set_value(match value {
                ConfigValue::Float(f) => *f,
                ConfigValue::Integer(i) => *i as f64,
                _ => *min,
            });
            row.connect_value_notify(move |row| commit(ConfigValue::Float(row.value())));
            row.upcast()
        }
        OptionKind::Choice(choices) => {
            let labels: Vec<&str> = choices.iter().map(|c| c.label).collect();
            let selected = choices
                .iter()
                .position(|c| text_of(value) == c.value)
                .unwrap_or(0);
            let row = adw::ComboRow::builder()
                .title(option.title)
                .subtitle(&option.help)
                .model(&gtk::StringList::new(&labels))
                .selected(selected as u32)
                .build();
            widen_combo_row(&row);
            let values: Vec<&'static str> = choices.iter().map(|c| c.value).collect();
            row.connect_selected_notify(move |row| {
                if let Some(v) = values.get(row.selected() as usize) {
                    commit(ConfigValue::Text((*v).to_owned()));
                }
            });
            row.upcast()
        }
        OptionKind::Color => {
            let button = gtk::ColorDialogButton::builder()
                .dialog(&gtk::ColorDialog::builder().with_alpha(false).build())
                .valign(gtk::Align::Center)
                .build();
            if let Ok(rgba) = gtk::gdk::RGBA::parse(text_of(value).as_str()) {
                button.set_rgba(&rgba);
            }
            button.connect_rgba_notify(move |button| {
                commit(ConfigValue::Text(rgb_of(&button.rgba()).to_hex()));
            });
            suffix_row(option, &button)
        }
        OptionKind::FontFamily => {
            let dialog = gtk::FontDialog::builder().title(option.title).build();
            dialog.set_filter(Some(&gtk::CustomFilter::new(|item| {
                item.downcast_ref::<pango::FontFamily>()
                    .is_none_or(pango::FontFamily::is_monospace)
            })));
            let family = text_of(value);
            let button = gtk::FontDialogButton::builder()
                .dialog(&dialog)
                .level(gtk::FontLevel::Family)
                .valign(gtk::Align::Center)
                .font_desc(&pango::FontDescription::from_string(if family.is_empty() {
                    "Monospace"
                } else {
                    &family
                }))
                .build();
            button.connect_font_desc_notify(move |button| {
                if let Some(family) = button.font_desc().and_then(|d| d.family()) {
                    commit(ConfigValue::Text(family.to_string()));
                }
            });
            suffix_row(option, &button)
        }
        OptionKind::Text => {
            let row = adw::EntryRow::builder()
                .title(option.title)
                .text(text_of(value))
                .show_apply_button(true)
                .tooltip_text(&option.help)
                .build();
            row.connect_apply(move |row| {
                let text = row.text().trim().to_owned();
                commit(if text.is_empty() {
                    ConfigValue::Unset
                } else {
                    ConfigValue::Text(text)
                });
            });
            row.upcast()
        }
        // Handled by `SchemePicker`, `ListEditor`, `EnvEditor`, `ProfilePicker`, `ExtentRow`
        // and the rows of `ShortcutsPage` (the hotkey and the prefix key).
        OptionKind::ColorScheme
        | OptionKind::TextList
        | OptionKind::Environment
        | OptionKind::Profile
        | OptionKind::PercentOrCount { .. }
        | OptionKind::Shortcut => {
            unreachable!(
                "scheme pickers, list editors, profile pickers, extent rows and shortcut rows are built separately"
            )
        }
        // No row of the schema has these kinds in a page: the colours come from schemes
        // and the link rules have their own editor.
        OptionKind::ColorList | OptionKind::Table => adw::ActionRow::builder()
            .title(option.title)
            .subtitle(&option.help)
            .build()
            .upcast(),
    }
}

fn suffix_row(option: &ConfigOption, widget: &impl IsA<gtk::Widget>) -> gtk::Widget {
    let row = adw::ActionRow::builder()
        .title(option.title)
        .subtitle(&option.help)
        .activatable_widget(widget)
        .build();
    row.add_suffix(widget);
    row.upcast()
}

/// The config file as pytty resolves it (inside Flatpak the host's file).
pub fn config_file_path() -> PathBuf {
    with_ws(|ws| ws.config_path().map(std::path::Path::to_path_buf))
        .or_else(Config::default_path)
        .unwrap_or_default()
}

fn config_file_group() -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title("Configuration File")
        .description("Everything here is saved to one TOML file, with your comments kept.")
        .build();
    let path = config_file_path();
    let [copy, open] = config_file_buttons(&path);
    let row = adw::ActionRow::builder()
        .title("config.toml")
        .subtitle(glib::markup_escape_text(&path.to_string_lossy()))
        .subtitle_selectable(true)
        .activatable_widget(&open)
        .build();
    row.add_suffix(&copy);
    row.add_suffix(&open);
    group.add(&row);
    let reset_all = adw::ButtonRow::builder()
        .title("Reset All Settings to Defaults…")
        .start_icon_name("edit-undo-symbolic")
        .css_classes(["destructive-action"])
        .build();
    reset_all.connect_activated(|_| {
        let Some(prefs) = current() else {
            return;
        };
        let dialog = adw::AlertDialog::builder()
            .heading("Reset All Settings to Defaults?")
            .body("All settings, profiles, triggers, link rules, and keybindings in config.toml will be replaced with defaults. Custom colour scheme files in themes/ are kept. This cannot be undone.")
            .default_response("cancel")
            .close_response("cancel")
            .build();
        dialog.add_responses(&[("cancel", "Cancel"), ("reset", "Reset All")]);
        dialog.set_response_appearance("reset", adw::ResponseAppearance::Destructive);
        let weak = Rc::downgrade(&prefs);
        dialog.connect_response(None, move |_, response| {
            if let Some(prefs) = weak.upgrade().filter(|_| response == "reset")
                && prefs.edit_config(|ws| ws.reset_all_settings())
            {
                prefs.toast("Settings reset to defaults");
            }
        });
        dialog.present(Some(&prefs.window));
    });
    group.add(&reset_all);
    group
}

/// "Copy Path" and "Open in Text Editor" for the config file at `path`.
pub fn config_file_buttons(path: &std::path::Path) -> [gtk::Button; 2] {
    let button = |icon, title| {
        let button = gtk::Button::builder()
            .icon_name(icon)
            .tooltip_text(title)
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        button.update_property(&[gtk::accessible::Property::Label(title)]);
        button
    };
    let copy = button("edit-copy-symbolic", "Copy Path");
    let text = path.to_string_lossy().into_owned();
    copy.connect_clicked(move |button| {
        button.clipboard().set_text(&text);
        if let Some(prefs) = current() {
            prefs.toast("Path copied");
        }
    });
    let open = button("document-edit-symbolic", "Open in Text Editor");
    // The core writes the commented template if the file is missing, then asks to open it.
    open.connect_clicked(|_| {
        if let Some(app) = PyTTYApplication::get() {
            app.perform("open_config", None);
        }
    });
    [copy, open]
}

/// Shows `message` in the open preferences window; false when no window is open.
pub fn toast(message: &str) -> bool {
    current().inspect(|prefs| prefs.toast(message)).is_some()
}

/// How the global shortcut is registered, and the command to bind by hand, above the
/// `[hotkey]` options.
fn quick_terminal_status(app: &PyTTYApplication, prefs: Weak<Prefs>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title("Global Shortcut")
        .description("PyTTY registers the shortcut with the desktop's GlobalShortcuts portal (GNOME 48+, KDE Plasma, Hyprland), which can ask you to confirm it. On GNOME without the portal, PyTTY adds a shortcut that you record as a custom shortcut in Settings > Keyboard.")
        .build();
    // The status can quote the portal's error or key description, which are not markup.
    let status = adw::ActionRow::builder()
        .title("Status")
        .use_markup(false)
        .build();
    app.bind_property("hotkey-status", &status, "subtitle")
        .sync_create()
        .build();
    group.add(&status);

    let copy = gtk::Button::builder()
        .icon_name("edit-copy-symbolic")
        .tooltip_text("Copy Command")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    let command = super::hotkey::manual_command();
    let fallback = adw::ActionRow::builder()
        .title("Toggle Command")
        .subtitle(format!(
            "On other desktops without the portal, bind \"{command}\" as a custom shortcut in the keyboard settings"
        ))
        .use_markup(false)
        .activatable_widget(&copy)
        .build();
    copy.connect_clicked(move |button| {
        button.clipboard().set_text(&command);
        if let Some(prefs) = prefs.upgrade() {
            prefs.toast("Command copied");
        }
    });
    fallback.add_suffix(&copy);
    group.add(&fallback);
    group
}

/// On the Hotkey Window page, while the hotkey window is enabled and the GNOME Shell extension
/// is not active: a row that leads to the row of the extension (in `extension`) on the
/// Window page. It has no Install button: the extension has one place.
fn extension_link(
    app: &PyTTYApplication,
    prefs: Weak<Prefs>,
    extension: &adw::PreferencesGroup,
) -> adw::PreferencesGroup {
    let show = gtk::Button::builder()
        .label("Show")
        .valign(gtk::Align::Center)
        .build();
    show.connect_clicked(glib::clone!(
        #[weak]
        extension,
        move |_| {
            if let Some(prefs) = prefs.upgrade() {
                prefs.reveal("window", extension.upcast_ref());
            }
        }
    ));
    let row = adw::ActionRow::builder()
        .title("GNOME Shell Extension")
        .subtitle("It puts this window at the screen edge. Find it on the Window page.")
        .activatable_widget(&show)
        .build();
    row.add_suffix(&show);
    let group = adw::PreferencesGroup::new();
    group.add(&row);
    let update = |group: &adw::PreferencesGroup, status: &str| {
        group.set_visible(
            super::hotkey::is_active(status) && super::gnome_extension::active().is_none(),
        );
    };
    update(&group, &app.hotkey_status());
    app.connect_hotkey_status_notify(glib::clone!(
        #[weak]
        group,
        move |app| update(&group, &app.hotkey_status())
    ));
    let weak = (group.downgrade(), app.downgrade());
    super::gnome_extension::connect_changed(move || {
        if let (Some(group), Some(app)) = (weak.0.upgrade(), weak.1.upgrade()) {
            update(&group, &app.hotkey_status());
        }
    });
    group
}
