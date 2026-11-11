//! Preferences dialog generated from the core's config schema (`Config::options`): every
//! option becomes a libadwaita row chosen by its `OptionKind`, and edits go through
//! `Workspace::set_config`, which validates, keeps the file's comments and applies at once.
//! Only the grouping of sections into pages is decided here.

use adw::prelude::*;
use gtk::{glib, pango};
use kukka_core::Config;
use kukka_core::config::{ConfigOption, ConfigValue, OptionKind, color_schemes};

use super::app::{KukkaApplication, with_ws};

const QUICK_COMMAND: &str = "kukka --toggle-quick-terminal";

/// Pages and the config sections they show, in order; sections not listed go to "Other".
const PAGES: &[(&str, &str, &[&str])] = &[
    (
        "Appearance",
        "preferences-desktop-appearance-symbolic",
        &[
            "theme",
            "font",
            "window",
            "colors",
            "dark_colors",
            "light_colors",
        ],
    ),
    (
        "Terminal",
        "utilities-terminal-symbolic",
        &["", "terminal", "clipboard", "notifications"],
    ),
    ("Hotkey Window", "input-keyboard-symbolic", &["hotkey"]),
];

pub fn present(app: &KukkaApplication, parent: Option<&impl IsA<gtk::Widget>>) {
    let dialog = adw::PreferencesDialog::builder()
        .search_enabled(true)
        .build();
    let options = with_ws(|ws| ws.config().options());
    let schemes = with_ws(|ws| {
        let themes = ws.config_path().map(Config::themes_dir);
        color_schemes(themes.as_deref())
    });
    let known: Vec<&str> = PAGES
        .iter()
        .flat_map(|(_, _, sections)| sections.iter().copied())
        .collect();
    let other: Vec<&str> = options
        .iter()
        .map(|o| o.section)
        .filter(|s| !known.contains(s))
        .collect();
    let pages = PAGES.iter().copied().chain(std::iter::once((
        "Other",
        "view-more-symbolic",
        other.as_slice(),
    )));
    for (title, icon, sections) in pages {
        let page = adw::PreferencesPage::builder()
            .title(title)
            .icon_name(icon)
            .build();
        if sections.contains(&"hotkey") {
            page.add(&quick_terminal_status(app, &dialog));
        }
        let mut groups: Vec<(&str, adw::PreferencesGroup)> = Vec::new();
        for option in options.iter().filter(|o| sections.contains(&o.section)) {
            let group = match groups
                .iter()
                .find(|(section, _)| *section == option.section)
            {
                Some((_, group)) => group.clone(),
                None => {
                    let title = if option.section.is_empty() {
                        "General"
                    } else {
                        option.section_title
                    };
                    let group = adw::PreferencesGroup::builder().title(title).build();
                    page.add(&group);
                    groups.push((option.section, group.clone()));
                    group
                }
            };
            group.add(&row(option, &schemes, &dialog));
        }
        if title == "Terminal" {
            page.add(&config_file_group(app));
        }
        if !groups.is_empty() {
            dialog.add(&page);
        }
    }
    dialog.present(parent);
}

/// Writes one option; problems (validation, unreadable file) show as a toast.
fn set(dialog: &adw::PreferencesDialog, key: &str, value: ConfigValue) {
    if let Err(err) = with_ws(|ws| ws.set_config(key, value)) {
        dialog.add_toast(adw::Toast::new(&err.to_string()));
    }
    if let Some(app) = KukkaApplication::get() {
        app.pump();
    }
}

fn current(option: &ConfigOption) -> &ConfigValue {
    match &option.value {
        ConfigValue::Unset => &option.default,
        value => value,
    }
}

fn text_of(value: &ConfigValue) -> String {
    match value {
        ConfigValue::Text(s) => s.clone(),
        ConfigValue::List(items) => items.join(", "),
        ConfigValue::Integer(i) => i.to_string(),
        ConfigValue::Float(f) => f.to_string(),
        ConfigValue::Bool(b) => b.to_string(),
        ConfigValue::Unset | ConfigValue::Table(_) => String::new(),
    }
}

fn row(
    option: &ConfigOption,
    schemes: &[kukka_core::config::SchemeInfo],
    dialog: &adw::PreferencesDialog,
) -> gtk::Widget {
    let key = option.key.clone();
    let dialog = dialog.downgrade();
    let commit = move |value: ConfigValue| {
        if let Some(dialog) = dialog.upgrade() {
            set(&dialog, &key, value);
        }
    };
    let value = current(option);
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
            let row = combo(option, &labels, selected);
            let values: Vec<&'static str> = choices.iter().map(|c| c.value).collect();
            row.connect_selected_notify(move |row| {
                if let Some(v) = values.get(row.selected() as usize) {
                    commit(ConfigValue::Text((*v).to_owned()));
                }
            });
            row.upcast()
        }
        OptionKind::ColorScheme => {
            let labels: Vec<&str> = schemes.iter().map(|s| s.title.as_str()).collect();
            let selected = schemes
                .iter()
                .position(|s| text_of(value) == s.name)
                .unwrap_or(0);
            let row = combo(option, &labels, selected);
            let names: Vec<String> = schemes.iter().map(|s| s.name.clone()).collect();
            row.connect_selected_notify(move |row| {
                if let Some(name) = names.get(row.selected() as usize) {
                    commit(ConfigValue::Text(name.clone()));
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
                let c = button.rgba();
                let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                commit(ConfigValue::Text(format!(
                    "#{:02x}{:02x}{:02x}",
                    byte(c.red()),
                    byte(c.green()),
                    byte(c.blue())
                )));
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
        OptionKind::Text | OptionKind::Shortcut | OptionKind::TextList => {
            let list = matches!(option.kind, OptionKind::TextList);
            let row = adw::EntryRow::builder()
                .title(option.title)
                .text(text_of(value))
                .show_apply_button(true)
                .tooltip_text(&option.help)
                .build();
            row.connect_apply(move |row| {
                let text = row.text().trim().to_owned();
                commit(match (text.is_empty(), list) {
                    (true, _) => ConfigValue::Unset,
                    (false, true) => ConfigValue::List(
                        text.split(',')
                            .map(|s| s.trim().to_owned())
                            .filter(|s| !s.is_empty())
                            .collect(),
                    ),
                    (false, false) => ConfigValue::Text(text),
                });
            });
            row.upcast()
        }
        OptionKind::ColorList | OptionKind::Table => adw::ActionRow::builder()
            .title(option.title)
            .subtitle(format!("{} Edit in the configuration file.", option.help))
            .build()
            .upcast(),
    }
}

fn combo(option: &ConfigOption, labels: &[&str], selected: usize) -> adw::ComboRow {
    adw::ComboRow::builder()
        .title(option.title)
        .subtitle(&option.help)
        .model(&gtk::StringList::new(labels))
        .selected(selected as u32)
        .build()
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

fn config_file_group(app: &KukkaApplication) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title("Configuration File")
        .description("Everything here is saved to one TOML file, with your comments kept. Profiles, key bindings and colour lists are edited there.")
        .build();
    let path = with_ws(|ws| ws.config_path().map(std::path::Path::to_path_buf))
        .or_else(Config::default_path)
        .unwrap_or_default();
    let open = gtk::Button::builder()
        .icon_name("document-edit-symbolic")
        .tooltip_text("Open in Text Editor")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    let row = adw::ActionRow::builder()
        .title("config.toml")
        .subtitle(path.to_string_lossy())
        .subtitle_selectable(true)
        .activatable_widget(&open)
        .build();
    // The core writes the commented template if the file is missing, then asks us to open it.
    open.connect_clicked(glib::clone!(
        #[weak]
        app,
        move |_| app.perform("open_config", None)
    ));
    row.add_suffix(&open);
    group.add(&row);
    group
}

/// Portal status and the desktop-shortcut fallback, above the `[hotkey]` options.
fn quick_terminal_status(
    app: &KukkaApplication,
    dialog: &adw::PreferencesDialog,
) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title("Global Shortcut")
        .description("The shortcut is registered with the desktop's GlobalShortcuts portal (GNOME 48+, KDE Plasma, Hyprland), which may ask you to confirm it.")
        .build();
    let status = adw::ActionRow::builder().title("Status").build();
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
    copy.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        move |button| {
            button.clipboard().set_text(QUICK_COMMAND);
            dialog.add_toast(adw::Toast::new("Command copied"));
        }
    ));
    let fallback = adw::ActionRow::builder()
        .title("Without the Portal")
        .subtitle(format!(
            "Bind \"{QUICK_COMMAND}\" as a custom shortcut in your desktop's keyboard settings"
        ))
        .activatable_widget(&copy)
        .build();
    fallback.add_suffix(&copy);
    group.add(&fallback);
    group
}
