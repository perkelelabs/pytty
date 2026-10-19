//! Preferences dialog (`AdwPreferencesDialog`, the libadwaita 1.6+ successor of
//! `AdwPreferencesWindow`). Small by design: common options here, everything else in the
//! TOML config file. Rows bind to `KukkaApplication` properties, which become reads/writes of
//! the `kukka-core` config once it lands.

use adw::prelude::*;
use gtk::{gio, glib, pango};

use super::app::KukkaApplication;

const QUICK_COMMAND: &str = "kukka --toggle-quick-terminal";

pub fn present(app: &KukkaApplication, parent: Option<&gtk::Window>) {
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

    let text = adw::PreferencesGroup::builder().title("Text").build();
    let dialog = gtk::FontDialog::builder().title("Terminal Font").build();
    dialog.set_filter(Some(&gtk::CustomFilter::new(|item| {
        if let Some(family) = item.downcast_ref::<pango::FontFamily>() {
            family.is_monospace()
        } else {
            item.downcast_ref::<pango::FontFace>()
                .is_none_or(|face| face.family().is_monospace())
        }
    })));
    let font_button = gtk::FontDialogButton::builder()
        .dialog(&dialog)
        .level(gtk::FontLevel::Font)
        .valign(gtk::Align::Center)
        .font_desc(&pango::FontDescription::from_string(&app.font()))
        .build();
    font_button.connect_font_desc_notify(glib::clone!(
        #[weak]
        app,
        move |button| {
            if let Some(desc) = button.font_desc() {
                app.set_font(desc.to_string());
            }
        }
    ));
    let font = adw::ActionRow::builder()
        .title("Font")
        .activatable_widget(&font_button)
        .build();
    font.add_suffix(&font_button);
    text.add(&font);
    let dim = adw::SwitchRow::builder()
        .title("Dim Inactive Panes")
        .subtitle("Fade split panes that do not have keyboard focus")
        .build();
    app.bind_property("dim-inactive", &dim, "active")
        .sync_create()
        .bidirectional()
        .build();
    text.add(&dim);
    page.add(&text);

    let config = adw::PreferencesGroup::builder()
        .title("Configuration File")
        .description("Every option, including ones not shown here, lives in one TOML file.")
        .build();
    let path = glib::user_config_dir().join("kukka").join("config.toml");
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
    open.connect_clicked(move |button| {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if !path.exists() {
            let _ = std::fs::write(&path, "# kukka configuration\n");
        }
        let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(&path)));
        let window = button.root().and_downcast::<gtk::Window>();
        launcher.launch(window.as_ref(), gio::Cancellable::NONE, |_| {});
    });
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
