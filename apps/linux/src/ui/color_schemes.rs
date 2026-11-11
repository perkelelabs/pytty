//! The Color Schemes preferences page: every scheme as a card in its own colours, a page per
//! scheme with all its colours, and editing of user schemes (files in the themes
//! directory). The files are written by the core (`kukka_core::config::save_scheme`...);
//! a changed scheme that is in use is applied with `Workspace::reload_config`, because the
//! config watcher does not see the themes directory.

use std::cell::RefCell;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::glib;
use kukka_core::config::{
    ConfigError, ConfigValue, Profile, SchemeColor, SchemeInfo, builtin_scheme, check_new_scheme,
    create_scheme, delete_scheme, scheme_colors, set_scheme_color,
};
use kukka_core::{Appearance, Config, Theme, Workspace};

use super::app::{KukkaApplication, with_ws};
use super::preferences::{
    PerAppearance, Prefs, SchemeList, rgb_of, rgba_of, scheme_key, schemes_in_use,
};
use super::scheme_preview::{Css, Sample, swatches, unique_class};

/// What "Add New" starts from: kukka's default colours.
const NEW_SCHEME_SOURCE: &str = "kukka-dark";

const ANSI_NAMES: [&str; 8] = [
    "Black", "Red", "Green", "Yellow", "Blue", "Magenta", "Cyan", "White",
];

pub struct SchemesPage {
    pub page: adw::PreferencesPage,
    custom: adw::PreferencesGroup,
    builtin: adw::PreferencesGroup,
    lists: [gtk::ListBox; 2],
    /// Scheme names of each list's rows.
    names: Rc<RefCell<[Vec<String>; 2]>>,
    css: Css,
    detail: RefCell<Option<Detail>>,
    prefs: Weak<Prefs>,
}

impl SchemesPage {
    pub fn new(prefs: Weak<Prefs>) -> Self {
        let add = gtk::Button::builder()
            .child(
                &adw::ButtonContent::builder()
                    .icon_name("list-add-symbolic")
                    .label("Add New")
                    .build(),
            )
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        add.connect_clicked(glib::clone!(
            #[strong]
            prefs,
            move |_| {
                if let Some(prefs) = prefs.upgrade() {
                    ask_name(&prefs, NEW_SCHEME_SOURCE, Appearance::Dark, false);
                }
            }
        ));
        let custom = adw::PreferencesGroup::builder()
            .title("Your Schemes")
            .header_suffix(&add)
            .build();
        let builtin = adw::PreferencesGroup::builder()
            .title("Built-In Schemes")
            .description("Built-in schemes cannot be changed. Duplicate one to edit a copy.")
            .build();
        let names: Rc<RefCell<[Vec<String>; 2]>> = Rc::default();
        let lists = [0, 1].map(|i| {
            let list = gtk::ListBox::builder()
                .selection_mode(gtk::SelectionMode::None)
                .css_classes(["boxed-list-separate", "kukka-scheme-list"])
                .build();
            list.connect_row_activated(glib::clone!(
                #[strong]
                names,
                #[strong]
                prefs,
                move |_, row| {
                    let name = names.borrow()[i].get(row.index() as usize).cloned();
                    if let (Some(name), Some(prefs)) = (name, prefs.upgrade()) {
                        prefs.schemes_page().open(&name);
                    }
                }
            ));
            list
        });
        custom.add(&lists[0]);
        builtin.add(&lists[1]);
        let page = adw::PreferencesPage::builder()
            .description("A scheme sets the text, background, cursor, selection and 16 ANSI colors. Pick the schemes in use on the Appearance page or here.")
            .build();
        page.add(&custom);
        page.add(&builtin);
        Self {
            page,
            custom,
            builtin,
            lists,
            names,
            css: Css::new(),
            detail: RefCell::new(None),
            prefs,
        }
    }

    /// Shows the cards of `list`.
    pub fn update_cards(&self, list: &SchemeList) {
        let mut css = String::new();
        let mut names: [Vec<String>; 2] = Default::default();
        for list_box in &self.lists {
            list_box.remove_all();
        }
        for scheme in &list.schemes {
            let info = &scheme.info;
            let class = unique_class();
            let theme = scheme.theme();
            let _ = writeln!(
                css,
                ".{class} {{ background-color: {}; color: {}; }}",
                theme.background.to_hex(),
                theme.foreground.to_hex()
            );
            let tags = in_use_tags(list, &info.name);
            let which = usize::from(info.builtin);
            self.lists[which].append(&card(info, &theme, &tags, &class));
            names[which].push(info.name.clone());
        }
        if names[0].is_empty() {
            self.lists[0].append(
                &adw::ActionRow::builder()
                    .title("No schemes of your own yet")
                    .subtitle("Add a new scheme, or open a built-in one and duplicate it")
                    .build(),
            );
        }
        // The description is Pango markup.
        let saved_in = list
            .dir
            .as_deref()
            .map(|dir| glib::markup_escape_text(&dir.to_string_lossy()))
            .map(|dir| format!("Saved in {dir}"));
        self.custom.set_description(saved_in.as_deref());
        self.builtin.set_visible(!names[1].is_empty());
        self.css.load(&css);
        self.names.replace(names);
    }

    /// Shows the open scheme page with `list`. Leaves the page if the scheme is gone, and
    /// builds it again in place if its swatches are stale.
    pub fn update_detail(&self, list: &SchemeList) {
        let Some(prefs) = self.prefs.upgrade() else {
            return;
        };
        let shown = self
            .detail
            .borrow()
            .as_ref()
            .map(|d| (d.refresh(list), d.name.clone()));
        match shown {
            Some((Shown::Gone, _)) => {
                prefs.content.pop_to_tag("root");
            }
            Some((Shown::Stale, name)) => {
                if let (Some(root), Some(page)) = (
                    prefs.content.find_page("root"),
                    self.new_detail(list, &name),
                ) {
                    prefs.content.replace(&[root, page]);
                }
            }
            Some((Shown::Current, _)) | None => {}
        }
    }

    /// Opens the page of scheme `name`.
    pub fn open(&self, name: &str) {
        let Some(prefs) = self.prefs.upgrade() else {
            return;
        };
        if let Some(page) = self.new_detail(&prefs.scheme_list(), name) {
            prefs.content.pop_to_tag("root");
            prefs.content.push(&page);
        }
    }

    /// Makes a new page of scheme `name` the open scheme page, and returns it to show.
    fn new_detail(&self, list: &SchemeList, name: &str) -> Option<adw::NavigationPage> {
        let detail = Detail::new(list, name, &self.prefs)?;
        let page = detail.page.clone();
        self.detail.replace(Some(detail));
        Some(page)
    }

    /// A page left the content side: forget it if it was the open scheme.
    pub fn forget(&self, page: &adw::NavigationPage) {
        if self
            .detail
            .borrow()
            .as_ref()
            .is_some_and(|d| &d.page == page)
        {
            self.detail.take();
        }
    }
}

/// "Dark Mode" or "Light Mode".
fn mode_name(appearance: Appearance) -> &'static str {
    match appearance {
        Appearance::Dark => "Dark Mode",
        Appearance::Light => "Light Mode",
    }
}

/// The appearances in which `in_use` (`theme.dark` / `theme.light`) names scheme `name`.
fn used_in(in_use: &PerAppearance<String>, name: &str) -> Vec<Appearance> {
    in_use
        .iter()
        .filter(|(_, used)| *used == name)
        .map(|(appearance, _)| appearance)
        .collect()
}

/// "Dark Mode" / "Light Mode" for a scheme that `theme.dark` / `theme.light` names.
fn in_use_tags(list: &SchemeList, name: &str) -> Vec<&'static str> {
    used_in(&list.in_use, name)
        .into_iter()
        .map(mode_name)
        .collect()
}

/// A scheme's card: its background with the 16 ANSI colours, its name in its text colour.
fn card(info: &SchemeInfo, theme: &Theme, tags: &[&str], class: &str) -> gtk::ListBoxRow {
    let content = gtk::Box::builder()
        .spacing(16)
        .css_classes(["kukka-scheme-card", class])
        .build();
    content.append(&swatches(theme.palette[..16].to_vec(), 8, 14));
    let name = gtk::Label::builder()
        .label(&info.title)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["heading"])
        .build();
    let text = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();
    text.append(&name);
    if !tags.is_empty() {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        for tag in tags {
            row.append(
                &gtk::Label::builder()
                    .label(*tag)
                    .css_classes(["kukka-scheme-tag"])
                    .build(),
            );
        }
        text.append(&row);
    }
    content.append(&text);
    content.append(&gtk::Image::from_icon_name("go-next-symbolic"));
    gtk::ListBoxRow::builder()
        .child(&content)
        .activatable(true)
        .overflow(gtk::Overflow::Hidden)
        .build()
}

/// A colour's title on a scheme page.
fn color_title(color: SchemeColor) -> String {
    match color {
        SchemeColor::Foreground => "Text".into(),
        SchemeColor::Background => "Background".into(),
        SchemeColor::Cursor => "Cursor".into(),
        SchemeColor::CursorText => "Text Under the Cursor".into(),
        SchemeColor::Selection => "Selection".into(),
        SchemeColor::SelectionText => "Selected Text".into(),
        SchemeColor::Ansi(i) if i < 8 => ANSI_NAMES[usize::from(i)].into(),
        SchemeColor::Ansi(i) => format!("Bright {}", ANSI_NAMES[usize::from(i % 8)]),
    }
}

/// What a colour the scheme file does not set means.
fn unset_note(color: SchemeColor) -> &'static str {
    match color {
        SchemeColor::Cursor => "Not set: the color of the text under it",
        SchemeColor::CursorText => "Not set: the background",
        SchemeColor::SelectionText => "Not set: the text color",
        _ => "Default",
    }
}

/// A colour on a scheme page; user schemes have a colour button (with its handler).
struct ColorRow {
    color: SchemeColor,
    row: adw::ActionRow,
    button: Option<(gtk::ColorDialogButton, glib::SignalHandlerId)>,
}

/// What a scheme page shows after `Detail::refresh`.
#[derive(PartialEq)]
enum Shown {
    Current,
    /// The colours of a read-only scheme changed: its swatches are drawn once, so the page
    /// must be built again.
    Stale,
    /// The scheme is gone, cannot be read, or another file now has its name.
    Gone,
}

/// The page of one scheme.
struct Detail {
    name: String,
    /// The scheme's file, `None` for a built-in scheme.
    path: Option<PathBuf>,
    /// The colours that the swatches of a read-only scheme show.
    swatch_theme: Option<Theme>,
    page: adw::NavigationPage,
    sample: Sample,
    css: Css,
    use_rows: PerAppearance<adw::ButtonRow>,
    rows: Vec<ColorRow>,
}

impl Detail {
    fn new(list: &SchemeList, name: &str, prefs: &Weak<Prefs>) -> Option<Self> {
        let scheme = list.find(name)?;
        let info = &scheme.info;
        let theme = scheme.theme();
        let preferences = adw::PreferencesPage::new();
        let sample = Sample::new();
        let sample_group = adw::PreferencesGroup::new();
        sample_group.add(&sample.widget);
        preferences.add(&sample_group);
        let (actions, use_rows) = actions_group(info, prefs);
        preferences.add(&actions);
        let editable = is_editable(info);
        let rows = color_groups(&preferences, info, editable, &theme, prefs);

        let file = match &info.path {
            Some(path) => path.file_name().map(|n| n.to_string_lossy().into_owned()),
            None => Some("Built-in".to_owned()),
        };
        let header = adw::HeaderBar::builder()
            .title_widget(&adw::WindowTitle::new(
                &info.title,
                &file.unwrap_or_default(),
            ))
            .build();
        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.set_content(Some(&preferences));
        let page = adw::NavigationPage::builder()
            .title(&info.title)
            .child(&view)
            .build();
        let detail = Self {
            name: name.to_owned(),
            path: info.path.clone(),
            swatch_theme: (!editable).then_some(theme),
            page,
            sample,
            css: Css::new(),
            use_rows,
            rows,
        };
        (detail.refresh(list) == Shown::Current).then_some(detail)
    }

    /// Shows the scheme's current colours and whether it is in use.
    fn refresh(&self, list: &SchemeList) -> Shown {
        let Some(scheme) = list.find(&self.name).filter(|s| s.info.path == self.path) else {
            return Shown::Gone;
        };
        let theme = scheme.theme();
        if self
            .swatch_theme
            .as_ref()
            .is_some_and(|shown| *shown != theme)
        {
            return Shown::Stale;
        }
        let colors = scheme.colors.variant(scheme.info.appearance);
        let family = with_ws(|ws| ws.config().font.family.clone());
        self.css
            .load(&self.sample.show(None, &theme, family.as_deref()));
        for (appearance, row) in self.use_rows.iter() {
            let mode = mode_name(appearance);
            let used = *list.in_use.get(appearance) == self.name;
            row.set_title(&if used {
                format!("In Use in {mode}")
            } else {
                format!("Use in {mode}")
            });
            row.set_start_icon_name(Some(match (used, appearance) {
                (true, _) => "object-select-symbolic",
                (false, Appearance::Dark) => "weather-clear-night-symbolic",
                (false, Appearance::Light) => "weather-clear-symbolic",
            }));
            row.set_sensitive(!used);
        }
        for ColorRow { color, row, button } in &self.rows {
            // The subtitle is Pango markup.
            row.set_subtitle(&match color.written(colors) {
                Some(value) => glib::markup_escape_text(value),
                None => unset_note(*color).into(),
            });
            // Also after a failed edit: the button shows what the file holds.
            if let Some((button, handler)) = button {
                button.block_signal(handler);
                button.set_rgba(&rgba_of(color.resolve(&theme)));
                button.unblock_signal(handler);
            }
        }
        Shown::Current
    }
}

/// "Use in Dark/Light Mode", "Duplicate…" and, for user schemes, "Delete".
fn actions_group(
    info: &SchemeInfo,
    prefs: &Weak<Prefs>,
) -> (adw::PreferencesGroup, PerAppearance<adw::ButtonRow>) {
    let group = adw::PreferencesGroup::new();
    let name = info.name.clone();
    let use_rows = PerAppearance::new(|appearance| {
        let row = adw::ButtonRow::new();
        row.connect_activated(glib::clone!(
            #[strong]
            prefs,
            #[strong]
            name,
            move |_| {
                if let Some(prefs) = prefs.upgrade() {
                    prefs.set(scheme_key(appearance), ConfigValue::Text(name.clone()));
                }
            }
        ));
        group.add(&row);
        row
    });
    let duplicate = adw::ButtonRow::builder()
        .title("Duplicate…")
        .start_icon_name("edit-copy-symbolic")
        .build();
    let appearance = info.appearance;
    duplicate.connect_activated(glib::clone!(
        #[strong]
        prefs,
        #[strong]
        name,
        move |_| {
            if let Some(prefs) = prefs.upgrade() {
                ask_name(&prefs, &name, appearance, true);
            }
        }
    ));
    group.add(&duplicate);
    if !info.builtin {
        let delete = adw::ButtonRow::builder()
            .title("Delete")
            .start_icon_name("user-trash-symbolic")
            .build();
        delete.add_css_class("destructive-action");
        delete.connect_activated(glib::clone!(
            #[strong]
            prefs,
            move |_| {
                if let Some(prefs) = prefs.upgrade() {
                    confirm_delete(&prefs, &name);
                }
            }
        ));
        group.add(&delete);
    }
    (group, use_rows)
}

/// Only user TOML schemes can be edited.
fn is_editable(info: &SchemeInfo) -> bool {
    info.path
        .as_deref()
        .is_some_and(|p| p.extension().is_some_and(|e| e == "toml"))
}

/// The colour groups of a scheme page: colour buttons for an `editable` scheme, swatches for
/// the read-only ones.
fn color_groups(
    page: &adw::PreferencesPage,
    info: &SchemeInfo,
    editable: bool,
    theme: &Theme,
    prefs: &Weak<Prefs>,
) -> Vec<ColorRow> {
    let note = match (editable, info.builtin) {
        (true, _) => "",
        (false, true) => "Built-in schemes cannot be changed. Duplicate the scheme to edit a copy.",
        (false, false) => {
            "iTerm2 color presets are read only. Duplicate the scheme to edit a copy."
        }
    };
    let groups = [
        ("Colors", note, SchemeColor::MAIN.to_vec()),
        ("Normal Colors", "", (0..8).map(SchemeColor::Ansi).collect()),
        (
            "Bright Colors",
            "",
            (8..16).map(SchemeColor::Ansi).collect(),
        ),
    ];
    let mut rows = Vec::new();
    for (title, description, colors) in groups {
        let group = adw::PreferencesGroup::builder()
            .title(title)
            .description(description)
            .build();
        for color in colors {
            let row = adw::ActionRow::builder().title(color_title(color)).build();
            let button = if editable {
                let (button, handler) = color_button(color, &info.name, prefs.clone());
                row.add_suffix(&button);
                row.set_activatable_widget(Some(&button));
                Some((button, handler))
            } else {
                row.add_suffix(&swatches(vec![color.resolve(theme)], 1, 24));
                None
            };
            group.add(&row);
            rows.push(ColorRow { color, row, button });
        }
        page.add(&group);
    }
    rows
}

/// A colour button that writes `color` of user scheme `scheme`; its colour is set by
/// `Detail::refresh`.
fn color_button(
    color: SchemeColor,
    scheme: &str,
    prefs: Weak<Prefs>,
) -> (gtk::ColorDialogButton, glib::SignalHandlerId) {
    let button = gtk::ColorDialogButton::builder()
        .dialog(&gtk::ColorDialog::builder().with_alpha(false).build())
        .valign(gtk::Align::Center)
        .build();
    let scheme = scheme.to_owned();
    let handler = button.connect_rgba_notify(move |button| {
        let (Some(prefs), Some(dir)) = (prefs.upgrade(), themes_dir()) else {
            return;
        };
        match set_scheme_color(&dir, &scheme, color, rgb_of(&button.rgba())) {
            Ok(()) => scheme_file_changed(&prefs, &scheme),
            Err(err) => {
                prefs.toast(&err.to_string());
                prefs.refresh();
            }
        }
    });
    (button, handler)
}

fn themes_dir() -> Option<PathBuf> {
    with_ws(|ws| ws.config_path().map(Config::themes_dir))
}

/// After a scheme file changed: reload the config if it uses the scheme, also in a profile
/// (the `ConfigReloaded` refreshes the window), else refresh the window.
fn scheme_file_changed(prefs: &Prefs, scheme: &str) {
    let in_use = with_ws(|ws| ws.config().uses_scheme(scheme));
    match KukkaApplication::get().filter(|_| in_use) {
        Some(app) => {
            with_ws(|ws| ws.reload_config());
            app.pump();
        }
        None => prefs.refresh(),
    }
}

/// Asks for a new scheme's name, then saves a copy of `source` (in `appearance`) under it
/// and opens it. Kukka's TOML scheme format has one variant, so a copy of an iTerm2 preset
/// with dark and light colours keeps only the variant of `appearance`.
fn ask_name(prefs: &Rc<Prefs>, source: &str, appearance: Appearance, duplicate: bool) {
    let list = prefs.scheme_list();
    let Some(dir) = list.dir.clone() else {
        prefs.toast("There is no configuration file to keep schemes next to");
        return;
    };
    let title = list.find(source).map_or(source, |s| s.info.title.as_str());
    let (heading, base) = if duplicate {
        (format!("Duplicate “{title}”"), format!("{title} Copy"))
    } else {
        ("New Color Scheme".to_owned(), "My Scheme".to_owned())
    };
    // A limit: a title with a character that a name cannot have never gives a valid name.
    // The dialog then tells why the suggestion cannot be used.
    let suggestion = (1..100)
        .map(|n| {
            if n == 1 {
                base.clone()
            } else {
                format!("{base} {n}")
            }
        })
        .find(|name| check_new_scheme(&dir, name).is_ok())
        .unwrap_or(base);
    let (dialog, entry) = name_dialog(&heading, &dir, &suggestion);
    let source = source.to_owned();
    let weak = Rc::downgrade(prefs);
    dialog.connect_response(
        None,
        glib::clone!(
            #[weak]
            entry,
            move |_, response| {
                let Some(prefs) = weak.upgrade().filter(|_| response == "create") else {
                    return;
                };
                let name = entry.text().trim().to_owned();
                let result = scheme_colors(&source, Some(&dir), appearance).and_then(|colors| {
                    create_scheme(&dir, &name, &colors).map_err(|e| e.to_string())
                });
                match result {
                    Ok(()) => {
                        prefs.refresh();
                        prefs.schemes_page().open(&name);
                    }
                    Err(err) => prefs.toast(&err),
                }
            }
        ),
    );
    dialog.present(Some(&prefs.window));
    entry.grab_focus();
}

/// A dialog that asks for the name of a new scheme in `dir`; "Create" is enabled only for
/// a name the core accepts (`check_new_scheme`).
fn name_dialog(heading: &str, dir: &Path, suggestion: &str) -> (adw::AlertDialog, gtk::Entry) {
    let dialog = adw::AlertDialog::builder()
        .heading(heading)
        .body(format!(
            "The scheme is saved as a file in {}, named after the scheme.",
            dir.display()
        ))
        .default_response("create")
        .close_response("cancel")
        .build();
    dialog.add_responses(&[("cancel", "Cancel"), ("create", "Create")]);
    dialog.set_response_appearance("create", adw::ResponseAppearance::Suggested);
    let entry = gtk::Entry::builder().activates_default(true).build();
    let problem = gtk::Label::builder()
        .css_classes(["caption", "error"])
        .wrap(true)
        .visible(false)
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.append(&entry);
    content.append(&problem);
    dialog.set_extra_child(Some(&content));
    let dir = dir.to_owned();
    entry.connect_changed(glib::clone!(
        #[weak]
        dialog,
        move |entry| {
            let result = check_new_scheme(&dir, entry.text().trim());
            problem.set_label(result.as_ref().err().map_or("", String::as_str));
            problem.set_visible(result.is_err());
            dialog.set_response_enabled("create", result.is_ok());
        }
    ));
    // After the handler, so that a suggestion that cannot be used shows why.
    entry.set_text(suggestion);
    (dialog, entry)
}

/// Asks before deleting user scheme `name`, then deletes its file. What the delete changes
/// in the config is decided when the user confirms (see `delete`).
fn confirm_delete(prefs: &Rc<Prefs>, name: &str) {
    let list = prefs.scheme_list();
    let (Some(dir), Some(scheme)) = (list.dir.clone(), list.find(name)) else {
        return;
    };
    let file = scheme
        .info
        .path
        .as_deref()
        .and_then(Path::file_name)
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let dialog = adw::AlertDialog::builder()
        .heading(format!("Delete “{}”?", scheme.info.title))
        .body(delete_body(&list, name, &file))
        .default_response("cancel")
        .close_response("cancel")
        .build();
    dialog.add_responses(&[("cancel", "Cancel"), ("delete", "Delete")]);
    dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    let name = name.to_owned();
    let weak = Rc::downgrade(prefs);
    dialog.connect_response(None, move |_, response| {
        let Some(prefs) = weak.upgrade().filter(|_| response == "delete") else {
            return;
        };
        let mut applied = false;
        let result = with_ws(|ws| delete(ws, &dir, &name, &mut applied));
        if let Err(err) = result {
            prefs.toast(&err.to_string());
        }
        // A `ConfigReloaded` or `ConfigFailed` refreshes the window, without the scheme.
        match KukkaApplication::get().filter(|_| applied) {
            Some(app) => app.pump(),
            None => prefs.refresh(),
        }
    });
    dialog.present(Some(&prefs.window));
}

/// Deletes user scheme `name`. If no built-in scheme has the name, `theme.dark` /
/// `theme.light` that name it go back to the default first, and the file stays if that
/// fails. If the config still uses the name (in a profile, or as the built-in scheme that
/// the file hid), the config is loaded again. `applied` is set when the config was applied
/// again, so that a `ConfigReloaded` or `ConfigFailed` follows.
fn delete(
    ws: &mut Workspace,
    dir: &Path,
    name: &str,
    applied: &mut bool,
) -> Result<(), ConfigError> {
    if builtin_scheme(name).is_none() {
        for appearance in used_in(&schemes_in_use(ws.config()), name) {
            ws.set_config(scheme_key(appearance), ConfigValue::Unset)?;
            *applied = true;
        }
    }
    delete_scheme(dir, name)?;
    if ws.config().uses_scheme(name) {
        *applied |= ws.reload_config();
    }
    Ok(())
}

/// The body of the delete dialog: what the delete changes, from the config as it is now.
fn delete_body(list: &SchemeList, name: &str, file: &str) -> String {
    let mut body = format!("The file “{file}” is deleted. This cannot be undone.");
    if builtin_scheme(name).is_some() {
        body.push_str(&format!(
            " The built-in scheme “{name}” takes its place, also where the scheme is in use."
        ));
        return body;
    }
    if !used_in(&list.in_use, name).is_empty() {
        body.push_str(" Where it is the Dark Mode or Light Mode scheme, kukka goes back to its default scheme.");
    }
    let profiles = with_ws(|ws| profiles_using(ws.config(), name));
    if !profiles.is_empty() {
        body.push_str(&format!(
            " The profiles that name it ({}) keep the name in the configuration file: kukka uses its default scheme for them and shows a configuration problem.",
            profiles.join(", ")
        ));
    }
    body
}

/// The names of the profiles whose `dark_theme` or `light_theme` is scheme `name`.
fn profiles_using(config: &Config, name: &str) -> Vec<String> {
    let names_it = |p: &Profile| {
        [&p.dark_theme, &p.light_theme]
            .into_iter()
            .flatten()
            .any(|n| n == name)
    };
    config
        .profiles
        .iter()
        .filter(|(_, profile)| names_it(profile))
        .map(|(profile_name, _)| profile_name.clone())
        .collect()
}
