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
    ColorLayer, ConfigValue, SchemeInfo, check_scheme_name, delete_scheme, save_scheme,
    scheme_colors, set_scheme_color,
};
use kukka_core::frame_types::Rgb;
use kukka_core::{Appearance, Config, Theme};

use super::app::{KukkaApplication, with_ws};
use super::preferences::{Prefs, SchemeList, rgba_hex};
use super::scheme_preview::{Css, Sample, hex, swatches, unique_class};

/// What "Add New" starts from: kukka's default colours.
const NEW_SCHEME_SOURCE: &str = "kukka-dark";

const KEYS: [&str; 2] = ["theme.dark", "theme.light"];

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

    /// Shows `list`: the cards, and the open scheme page if any.
    pub fn update(&self, list: &SchemeList) {
        let mut css = String::new();
        let mut names: [Vec<String>; 2] = Default::default();
        for list_box in &self.lists {
            list_box.remove_all();
        }
        for (index, info) in list.schemes.iter().enumerate() {
            let class = unique_class();
            let theme = list.theme(index);
            let _ = writeln!(
                css,
                ".{class} {{ background-color: {}; color: {}; }}",
                hex(theme.background),
                hex(theme.foreground)
            );
            let tags = in_use_tags(list, &info.name);
            let which = usize::from(info.builtin);
            self.lists[which].append(&card(info, theme, &tags, &class));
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
        self.custom.set_description(
            list.dir
                .as_deref()
                .map(|dir| format!("Saved in {}", dir.display()))
                .as_deref(),
        );
        self.builtin.set_visible(!names[1].is_empty());
        self.css.load(&css);
        self.names.replace(names);
        let detail_gone = match &*self.detail.borrow() {
            Some(detail) => !detail.refresh(list),
            None => false,
        };
        if detail_gone && let Some(prefs) = self.prefs.upgrade() {
            prefs.content.pop_to_tag("root");
        }
    }

    /// Opens the page of scheme `name`.
    pub fn open(&self, name: &str) {
        let Some(prefs) = self.prefs.upgrade() else {
            return;
        };
        let list = prefs.scheme_list();
        let Some(detail) = Detail::new(&list, name, self.prefs.clone()) else {
            return;
        };
        let page = detail.page.clone();
        self.detail.replace(Some(detail));
        prefs.content.pop_to_tag("root");
        prefs.content.push(&page);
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

/// "Dark Mode" / "Light Mode" for a scheme that `theme.dark` / `theme.light` names.
fn in_use_tags(list: &SchemeList, name: &str) -> Vec<&'static str> {
    list.in_use
        .iter()
        .zip(["Dark Mode", "Light Mode"])
        .filter(|(used, _)| *used == name)
        .map(|(_, tag)| tag)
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

/// The colours a scheme page lists: config key, title, and what an unset value means.
const MAIN_COLORS: [(&str, &str, &str); 6] = [
    ("foreground", "Text", "Default"),
    ("background", "Background", "Default"),
    (
        "cursor",
        "Cursor",
        "Not set: the color of the text under it",
    ),
    (
        "cursor_text",
        "Text Under the Cursor",
        "Not set: the background",
    ),
    (
        "selection_background",
        "Selection",
        "Not set: inverted colors",
    ),
    (
        "selection_foreground",
        "Selected Text",
        "Not set: the text color",
    ),
];

/// The page of one scheme.
struct Detail {
    name: String,
    page: adw::NavigationPage,
    sample: Sample,
    css: Css,
    use_rows: [adw::ButtonRow; 2],
    /// Config key and row of each colour.
    rows: Vec<(String, adw::ActionRow)>,
}

impl Detail {
    fn new(list: &SchemeList, name: &str, prefs: Weak<Prefs>) -> Option<Self> {
        let index = list.find(name)?;
        let info = &list.schemes[index];
        let editable = info
            .path
            .as_deref()
            .is_some_and(|p| p.extension().is_some_and(|e| e == "toml"));
        let preferences = adw::PreferencesPage::new();

        let sample = Sample::new();
        let sample_group = adw::PreferencesGroup::new();
        sample_group.add(&sample.widget);
        preferences.add(&sample_group);

        let actions = adw::PreferencesGroup::new();
        let use_rows = [0, 1].map(|i| {
            let row = adw::ButtonRow::new();
            row.connect_activated(glib::clone!(
                #[strong]
                prefs,
                #[to_owned]
                name,
                move |_| {
                    if let Some(prefs) = prefs.upgrade() {
                        prefs.set(KEYS[i], ConfigValue::Text(name.clone()));
                    }
                }
            ));
            actions.add(&row);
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
            #[to_owned]
            name,
            move |_| {
                if let Some(prefs) = prefs.upgrade() {
                    ask_name(&prefs, &name, appearance, true);
                }
            }
        ));
        actions.add(&duplicate);
        if !info.builtin {
            let delete = adw::ButtonRow::builder()
                .title("Delete")
                .start_icon_name("user-trash-symbolic")
                .build();
            delete.add_css_class("destructive-action");
            delete.connect_activated(glib::clone!(
                #[strong]
                prefs,
                #[to_owned]
                name,
                move |_| {
                    if let Some(prefs) = prefs.upgrade() {
                        confirm_delete(&prefs, &name);
                    }
                }
            ));
            actions.add(&delete);
        }
        preferences.add(&actions);

        let description = if editable {
            None
        } else if info.builtin {
            Some("Built-in schemes cannot be changed. Duplicate the scheme to edit a copy.")
        } else {
            Some("iTerm2 color presets are read only. Duplicate the scheme to edit a copy.")
        };
        let mut rows = Vec::new();
        let groups = [
            (
                "Colors",
                description,
                MAIN_COLORS
                    .map(|(k, t, _)| (k.to_owned(), t.to_owned()))
                    .to_vec(),
            ),
            (
                "Normal Colors",
                None,
                (0..8)
                    .map(|i| (format!("palette.{i}"), ANSI_NAMES[i].to_owned()))
                    .collect(),
            ),
            (
                "Bright Colors",
                None,
                (8..16)
                    .map(|i| {
                        (
                            format!("palette.{i}"),
                            format!("Bright {}", ANSI_NAMES[i - 8]),
                        )
                    })
                    .collect(),
            ),
        ];
        let theme = list.theme(index);
        for (title, description, colors) in groups {
            let group = adw::PreferencesGroup::builder()
                .title(title)
                .description(description.unwrap_or_default())
                .build();
            for (key, title) in colors {
                let row = adw::ActionRow::builder().title(&title).build();
                let color = effective(theme, &key);
                if editable {
                    row.add_suffix(&color_button(&key, color, name, prefs.clone(), &row));
                } else {
                    row.add_suffix(&swatches(vec![color], 1, 24));
                }
                group.add(&row);
                rows.push((key, row));
            }
            preferences.add(&group);
        }

        let header = adw::HeaderBar::builder()
            .title_widget(&adw::WindowTitle::new(
                &info.title,
                &match &info.path {
                    Some(path) => path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    None => "Built-in".to_owned(),
                },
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
            page,
            sample,
            css: Css::new(),
            use_rows,
            rows,
        };
        detail.refresh(list);
        Some(detail)
    }

    /// Shows the scheme's current colours and whether it is in use; `false` if it is gone.
    fn refresh(&self, list: &SchemeList) -> bool {
        let Some(index) = list.find(&self.name) else {
            return false;
        };
        let info = &list.schemes[index];
        let theme = list.theme(index);
        let family = with_ws(|ws| ws.config().font.family.clone());
        self.css
            .load(&self.sample.show(None, theme, family.as_deref()));
        for (i, row) in self.use_rows.iter().enumerate() {
            let mode = ["Dark", "Light"][i];
            let used = list.in_use[i] == self.name;
            row.set_title(&if used {
                format!("In Use in {mode} Mode")
            } else {
                format!("Use in {mode} Mode")
            });
            row.set_start_icon_name(Some(if used {
                "object-select-symbolic"
            } else {
                ["weather-clear-night-symbolic", "weather-clear-symbolic"][i]
            }));
            row.set_sensitive(!used);
        }
        let colors =
            scheme_colors(&self.name, list.dir.as_deref(), info.appearance).unwrap_or_default();
        for (key, row) in &self.rows {
            row.set_subtitle(&written(&colors, key).unwrap_or_else(|| {
                MAIN_COLORS
                    .iter()
                    .find(|(k, ..)| k == key)
                    .map_or("Default", |(.., unset)| unset)
                    .to_owned()
            }));
        }
        true
    }
}

/// The colour a scheme page shows for `key`, resolved the way the renderer does.
fn effective(theme: &Theme, key: &str) -> Rgb {
    let inverted = theme.selection_background.is_none();
    match key {
        "foreground" => theme.foreground,
        "background" => theme.background,
        "cursor" => theme.cursor.unwrap_or(theme.foreground),
        "cursor_text" => theme.cursor_text.unwrap_or(theme.background),
        "selection_background" => theme.selection_background.unwrap_or(theme.foreground),
        "selection_foreground" => theme.selection_foreground.unwrap_or(if inverted {
            theme.background
        } else {
            theme.foreground
        }),
        _ => key
            .strip_prefix("palette.")
            .and_then(|i| i.parse::<usize>().ok())
            .map_or(theme.foreground, |i| theme.palette[i]),
    }
}

/// The value the scheme file writes for `key`, if any.
fn written(colors: &ColorLayer, key: &str) -> Option<String> {
    match key {
        "foreground" => colors.foreground.clone(),
        "background" => colors.background.clone(),
        "cursor" => colors.cursor.clone(),
        "cursor_text" => colors.cursor_text.clone(),
        "selection_background" => colors.selection_background.clone(),
        "selection_foreground" => colors.selection_foreground.clone(),
        _ => {
            let i: u8 = key.strip_prefix("palette.")?.parse().ok()?;
            colors
                .palette_overrides
                .get(&i)
                .or_else(|| colors.palette.get(usize::from(i)))
                .cloned()
        }
    }
}

fn color_button(
    key: &str,
    color: Rgb,
    scheme: &str,
    prefs: Weak<Prefs>,
    row: &adw::ActionRow,
) -> gtk::ColorDialogButton {
    let button = gtk::ColorDialogButton::builder()
        .dialog(&gtk::ColorDialog::builder().with_alpha(false).build())
        .rgba(&gtk::gdk::RGBA::new(
            f32::from(color.r) / 255.0,
            f32::from(color.g) / 255.0,
            f32::from(color.b) / 255.0,
            1.0,
        ))
        .valign(gtk::Align::Center)
        .build();
    row.set_activatable_widget(Some(&button));
    let (key, scheme) = (key.to_owned(), scheme.to_owned());
    button.connect_rgba_notify(move |button| {
        let Some(prefs) = prefs.upgrade() else {
            return;
        };
        let c = button.rgba();
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        let rgb = Rgb::new(byte(c.red()), byte(c.green()), byte(c.blue()));
        let Some(dir) = themes_dir() else {
            return;
        };
        match set_scheme_color(&dir, &scheme, &key, rgb) {
            Ok(()) => scheme_files_changed(&prefs, &scheme),
            Err(err) => prefs.toast(&format!("Cannot set {}: {err}", rgba_hex(&c))),
        }
    });
    button
}

fn themes_dir() -> Option<PathBuf> {
    with_ws(|ws| ws.config_path().map(Config::themes_dir))
}

/// After a scheme file changed: apply it if it is in use, and show it everywhere.
fn scheme_files_changed(prefs: &Prefs, scheme: &str) {
    let in_use = with_ws(|ws| {
        let theme = &ws.config().theme;
        theme.dark == scheme || theme.light == scheme
    });
    if in_use {
        with_ws(|ws| ws.reload_config());
        if let Some(app) = KukkaApplication::get() {
            app.pump();
        }
    }
    prefs.refresh(true);
}

/// Asks for a new scheme's name, then saves a copy of `source` (in `appearance`) under it
/// and opens it.
fn ask_name(prefs: &Rc<Prefs>, source: &str, appearance: Appearance, duplicate: bool) {
    let list = prefs.scheme_list();
    let Some(dir) = list.dir.clone() else {
        prefs.toast("There is no configuration file to keep schemes next to");
        return;
    };
    let title = list
        .find(source)
        .map_or(source, |i| list.schemes[i].title.as_str());
    let base = if duplicate {
        format!("{title} Copy")
    } else {
        "My Scheme".to_owned()
    };
    let taken = |name: &str| list.find(name).is_some();
    let mut suggestion = base.clone();
    for n in 2.. {
        if !taken(&suggestion) {
            break;
        }
        suggestion = format!("{base} {n}");
    }
    let heading = if duplicate {
        format!("Duplicate “{title}”")
    } else {
        "New Color Scheme".to_owned()
    };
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
    let entry = gtk::Entry::builder()
        .text(&suggestion)
        .activates_default(true)
        .build();
    let problem = gtk::Label::builder()
        .css_classes(["caption", "error"])
        .wrap(true)
        .visible(false)
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.append(&entry);
    content.append(&problem);
    dialog.set_extra_child(Some(&content));
    let names: Vec<String> = list.schemes.iter().map(|s| s.name.clone()).collect();
    let check = move |text: &str| -> Result<(), String> {
        let name = text.trim();
        check_scheme_name(name).map_err(|err| capitalize(&err))?;
        if names.iter().any(|n| n == name) {
            return Err("A scheme with this name exists".to_owned());
        }
        Ok(())
    };
    entry.connect_changed(glib::clone!(
        #[weak]
        dialog,
        #[weak]
        problem,
        #[strong]
        check,
        move |entry| {
            let result = check(&entry.text());
            problem.set_label(result.as_ref().err().map_or("", String::as_str));
            problem.set_visible(result.is_err());
            dialog.set_response_enabled("create", result.is_ok());
        }
    ));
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
                if let Err(err) = check(&name) {
                    prefs.toast(&err);
                    return;
                }
                match create(&dir, &source, &name, appearance) {
                    Ok(()) => {
                        prefs.refresh(true);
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

fn create(dir: &Path, source: &str, name: &str, appearance: Appearance) -> Result<(), String> {
    let colors = scheme_colors(source, Some(dir), appearance)?;
    save_scheme(dir, name, &colors).map_err(|err| err.to_string())
}

fn confirm_delete(prefs: &Rc<Prefs>, name: &str) {
    let list = prefs.scheme_list();
    let Some(dir) = list.dir.clone() else {
        return;
    };
    let in_use: Vec<&'static str> = KEYS
        .iter()
        .zip(&list.in_use)
        .filter(|(_, used)| *used == name)
        .map(|(key, _)| *key)
        .collect();
    let mut body = "The scheme file is deleted. This cannot be undone.".to_owned();
    if !in_use.is_empty() {
        body.push_str(" The scheme is in use: kukka goes back to its default scheme.");
    }
    let dialog = adw::AlertDialog::builder()
        .heading(format!("Delete “{name}”?"))
        .body(body)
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
        if let Err(err) = delete_scheme(&dir, &name) {
            prefs.toast(&err.to_string());
            return;
        }
        for key in &in_use {
            prefs.set(key, ConfigValue::Unset);
        }
        prefs.content.pop_to_tag("root");
        prefs.refresh(true);
    });
    dialog.present(Some(&prefs.window));
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}
