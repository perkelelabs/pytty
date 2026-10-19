//! Preferences dialog (`AdwPreferencesDialog`, the libadwaita 1.6+ successor of
//! `AdwPreferencesWindow`). Only frontend settings live here (colour scheme, quick terminal);
//! everything else is the core's TOML config, which the dialog opens in the user's editor.

use std::path::Path;

use adw::prelude::*;
use gtk::glib;
use kukka_core::Config;

use super::app::{KukkaApplication, with_ws};

const QUICK_COMMAND: &str = "kukka --toggle-quick-terminal";

pub fn present(app: &KukkaApplication, parent: Option<&impl IsA<gtk::Widget>>) {
    let dialog = adw::PreferencesDialog::new();
    dialog.add(&appearance_page(app));
    dialog.add(&quick_terminal_page(app, &dialog));
    dialog.present(parent);
}

fn appearance_page(app: &KukkaApplication) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .title("Appearance")
        .icon_name("applications-graphics-symbolic")
        .build();

    let style = adw::PreferencesGroup::builder().title("Style").build();
    let manager = adw::StyleManager::default();
    let schemes = [
        adw::ColorScheme::Default,
        adw::ColorScheme::ForceLight,
        adw::ColorScheme::ForceDark,
    ];
    let scheme = adw::ComboRow::builder()
        .title("Color Scheme")
        .model(&gtk::StringList::new(&["Follow System", "Light", "Dark"]))
        .selected(
            schemes
                .iter()
                .position(|s| *s == manager.color_scheme())
                .unwrap_or(0) as u32,
        )
        .build();
    scheme.connect_selected_notify(move |row| {
        manager.set_color_scheme(schemes[row.selected() as usize]);
    });
    style.add(&scheme);
    page.add(&style);

    let config = adw::PreferencesGroup::builder()
        .title("Configuration File")
        .description("Fonts, colours, shortcuts, profiles and everything else live in one TOML file. Changes apply when you save it.")
        .build();
    let path = with_ws(|ws| ws.config_path().map(Path::to_path_buf)).or_else(Config::default_path).unwrap_or_default();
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
    config.add(&row);
    page.add(&config);
    page
}

fn quick_terminal_page(
    app: &KukkaApplication,
    dialog: &adw::PreferencesDialog,
) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .title("Quick Terminal")
        .icon_name("utilities-terminal-symbolic")
        .build();
    let group = adw::PreferencesGroup::builder()
        .title("Quick Terminal")
        .description(
            "A terminal window you can show and hide from anywhere with a global shortcut.",
        )
        .build();

    let enable = adw::SwitchRow::builder().title("Global Shortcut").build();
    app.bind_property("hotkey-enabled", &enable, "active")
        .sync_create()
        .bidirectional()
        .build();
    app.bind_property("hotkey-status", &enable, "subtitle")
        .sync_create()
        .build();
    group.add(&enable);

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
        .title("Custom Shortcut")
        .subtitle(format!(
            "If your desktop has no global shortcuts portal, bind \"{QUICK_COMMAND}\" in its keyboard settings"
        ))
        .activatable_widget(&copy)
        .build();
    fallback.add_suffix(&copy);
    group.add(&fallback);
    page.add(&group);
    page
}
