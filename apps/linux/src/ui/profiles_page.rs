//! The Profiles page of the preferences window, the one place where profiles are made and
//! edited: the profiles of the config as a list with "New Profile", and a page for each
//! profile with "Rename…", "Duplicate…" and "Delete". The page of a profile edits each field
//! with the row that the main pages use for that kind of option (`option_row`,
//! `SchemePicker`, `ListEditor`, `EnvEditor`). A field that the profile does not set shows the
//! general setting; a set field has a reset button that takes it back to the general setting.
//! The core writes the file (`Workspace::create_profile`, `set_config` with the keys
//! `profiles.<name>.<field>` of `Config::profile_options`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::glib;
use kukka_core::Config;
use kukka_core::config::{
    ConfigOption, ConfigValue, OptionKind, PROFILES_DESCRIPTION, Profile, is_color_override_section,
};

use super::app::with_ws;
use super::color_schemes::name_dialog;
use super::env_editor::EnvEditor;
use super::list_editor::ListEditor;
use super::preferences::{
    ColorOverrides, Prefs, SchemeList, SchemePicker, current_value, option_row,
};
use super::profile_rules::RulesEditor;
use super::send_bindings::SendBindingsSection;

/// The tooltip and the accessible name of the reset button of a field.
const RESET: &str = "Reset to the General Setting";

pub struct ProfilesPage {
    pub page: adw::PreferencesPage,
    group: adw::PreferencesGroup,
    new_button: gtk::Button,
    list: gtk::ListBox,
    /// The name and the summary of each row of the list.
    shown: RefCell<Option<Vec<(String, String)>>>,
    detail: RefCell<Option<Rc<Detail>>>,
    prefs: Weak<Prefs>,
}

impl ProfilesPage {
    pub fn new(prefs: Weak<Prefs>) -> Self {
        let new_button = gtk::Button::builder()
            .child(
                &adw::ButtonContent::builder()
                    .icon_name("list-add-symbolic")
                    .label("New Profile")
                    .build(),
            )
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        new_button.connect_clicked(glib::clone!(
            #[strong]
            prefs,
            move |_| {
                if let Some(prefs) = prefs.upgrade() {
                    ask_new(&prefs);
                }
            }
        ));
        let group = adw::PreferencesGroup::builder()
            .title("Profiles")
            .header_suffix(&new_button)
            .build();
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        group.add(&list);
        let page = adw::PreferencesPage::builder()
            .description(glib::markup_escape_text(PROFILES_DESCRIPTION))
            .build();
        page.add(&group);
        Self {
            page,
            group,
            new_button,
            list,
            shown: RefCell::default(),
            detail: RefCell::default(),
            prefs,
        }
    }

    /// What search finds on the page besides the page: "New Profile" and the fields of a
    /// profile.
    pub fn search_rows(&self) -> Vec<(String, String, gtk::Widget)> {
        let group: gtk::Widget = self.group.clone().upcast();
        let mut rows = vec![(
            "New Profile".to_owned(),
            "Profiles".to_owned(),
            self.new_button.clone().upcast(),
        )];
        let fields = field_options()
            .into_iter()
            .filter(|option| !is_color_override_section(option.section))
            .map(|option| {
                let subtitle = format!("Profiles › {}", option.section_title);
                (option.title.to_owned(), subtitle, group.clone())
            });
        rows.extend(fields);
        rows.push((
            "Automatic switching".to_owned(),
            "Profiles › Rules".to_owned(),
            group,
        ));
        rows
    }

    /// Shows the profiles of the config, and the open profile's page with `schemes` (with
    /// `rebuild`: the scheme pickers list the schemes again).
    pub fn update(&self, schemes: &SchemeList, rebuild: bool) {
        let entries: Vec<(String, String)> = with_ws(|ws| {
            let config = ws.config();
            config
                .profiles
                .keys()
                .map(|name| (name.clone(), config.profile_uses(name).summary()))
                .collect()
        });
        if self.shown.borrow().as_ref() != Some(&entries) {
            self.show_list(&entries);
            self.shown.replace(Some(entries));
        }
        let Some(prefs) = self.prefs.upgrade() else {
            return;
        };
        let detail = self.detail.borrow().clone();
        let Some(detail) = detail else {
            return;
        };
        match detail.refresh(schemes, rebuild) {
            Shown::Current => {}
            Shown::Gone => {
                self.detail.take();
                prefs.content.pop_to_tag("root");
            }
            Shown::Stale => {
                let page = Detail::new(&detail.name, schemes, &self.prefs);
                if let (Some(root), Some(page)) = (prefs.content.find_page("root"), page) {
                    let navigation = page.page.clone();
                    self.detail.replace(Some(page));
                    prefs.content.replace(&[root, navigation]);
                }
            }
        }
    }

    fn show_list(&self, entries: &[(String, String)]) {
        self.list.remove_all();
        for (name, summary) in entries {
            // Profile names come from the file: plain text.
            let row = adw::ActionRow::builder()
                .title(name)
                .subtitle(summary)
                .use_markup(false)
                .activatable(true)
                .build();
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            let name = name.clone();
            let prefs = self.prefs.clone();
            row.connect_activated(move |_| {
                if let Some(prefs) = prefs.upgrade() {
                    prefs.profiles_page().open(&name);
                }
            });
            self.list.append(&row);
        }
        if entries.is_empty() {
            self.list.append(
                &adw::ActionRow::builder()
                    .title("No profiles yet")
                    .subtitle("New Profile makes one. It uses the general settings until you change them.")
                    .build(),
            );
        }
    }

    /// Opens the page of profile `name`.
    pub fn open(&self, name: &str) {
        let Some(prefs) = self.prefs.upgrade() else {
            return;
        };
        let Some(detail) = Detail::new(name, &prefs.scheme_list(), &self.prefs) else {
            return;
        };
        let page = detail.page.clone();
        self.detail.replace(Some(detail));
        prefs.content.pop_to_tag("root");
        prefs.content.push(&page);
    }

    /// A page left the content side: forget it if it was the open profile.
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

/// The options of every field that a profile can set.
fn field_options() -> Vec<ConfigOption> {
    let mut config = Config::default();
    config.profiles.insert(String::new(), Profile::default());
    config.profile_options("")
}

/// What the page of a profile shows after `Detail::refresh`.
enum Shown {
    Current,
    /// A field changed outside its row, which shows a new value only when built again.
    Stale,
    /// The profile is gone (deleted, renamed, or the file changed).
    Gone,
}

/// One field of a profile on its page.
struct Field {
    /// The option as the row shows it.
    option: RefCell<ConfigOption>,
    row: gtk::Widget,
    reset: gtk::Button,
    /// Built by `option_row`, which shows a value from outside the row only when it is
    /// built again. The other rows update themselves.
    plain: bool,
}

/// The page of one profile.
struct Detail {
    name: String,
    page: adw::NavigationPage,
    actions: adw::PreferencesGroup,
    fields: Vec<Field>,
    pickers: Vec<SchemePicker>,
    lists: Vec<Rc<ListEditor>>,
    envs: Vec<Rc<EnvEditor>>,
    colors: ColorOverrides,
    rules: Rc<RulesEditor>,
    send_bindings: Rc<SendBindingsSection>,
    /// The value that each plain row wrote last, by key: a refresh that shows this value
    /// needs no new row.
    written: Rc<RefCell<HashMap<String, ConfigValue>>>,
}

impl Detail {
    fn new(name: &str, schemes: &SchemeList, prefs: &Weak<Prefs>) -> Option<Rc<Self>> {
        let (options, rules) = with_ws(|ws| {
            let config = ws.config();
            let rules = config.profiles.get(name)?.when.clone();
            Some((config.profile_options(name), rules))
        })?;
        let preferences = adw::PreferencesPage::builder()
            .description("A setting that this profile does not set uses the general setting. The reset button of a setting removes it from the profile.")
            .build();
        let actions = actions_group(name, prefs);
        preferences.add(&actions);
        let written: Rc<RefCell<HashMap<String, ConfigValue>>> = Rc::default();
        let mut groups: Vec<(&str, adw::PreferencesGroup)> = Vec::new();
        let (mut fields, mut pickers, mut lists, mut envs) = (vec![], vec![], vec![], vec![]);
        // Colours are chosen through schemes, as on the main pages: `colors` below only
        // removes the colours that the file sets.
        for option in options
            .iter()
            .filter(|o| !is_color_override_section(o.section))
        {
            let group = match groups.iter().find(|(s, _)| *s == option.section) {
                Some((_, group)) => group.clone(),
                None => {
                    let group = adw::PreferencesGroup::builder()
                        .title(option.section_title)
                        .build();
                    preferences.add(&group);
                    groups.push((option.section, group.clone()));
                    group
                }
            };
            let commit = committer(prefs, &option.key, &written);
            let (row, plain): (gtk::Widget, bool) = match option.kind {
                OptionKind::ColorScheme => {
                    let picker = SchemePicker::new(option, commit);
                    picker.update(schemes, true);
                    let row = picker.row.clone().upcast();
                    pickers.push(picker);
                    (row, false)
                }
                OptionKind::TextList => {
                    let list = ListEditor::new(option, commit);
                    let row = list.row.clone().upcast();
                    lists.push(list);
                    (row, false)
                }
                OptionKind::Environment => {
                    let env = EnvEditor::new(option, commit);
                    let row = env.row.clone().upcast();
                    envs.push(env);
                    (row, false)
                }
                _ => (option_row(&shown_option(option), commit), true),
            };
            let reset = reset_button(prefs, &option.key);
            add_suffix(&row, &reset);
            group.add(&row);
            fields.push(Field {
                option: RefCell::new(option.clone()),
                row,
                reset,
                plain,
            });
        }
        let profile = name.to_owned();
        let colors = ColorOverrides::new(prefs.clone(), move || set_colors(&profile));
        preferences.add(&colors.group);
        let rules = RulesEditor::new(name, &rules, prefs.clone());
        preferences.add(&rules.group);
        let send_bindings = SendBindingsSection::for_profile(name, prefs.clone());
        send_bindings.update();
        preferences.add(&send_bindings.group);

        let header = adw::HeaderBar::builder()
            .title_widget(&adw::WindowTitle::new(name, "Profile"))
            .build();
        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.set_content(Some(&preferences));
        let page = adw::NavigationPage::builder()
            .title(name)
            .child(&view)
            .build();
        let detail = Rc::new(Self {
            name: name.to_owned(),
            page,
            actions,
            fields,
            pickers,
            lists,
            envs,
            colors,
            rules,
            send_bindings,
            written,
        });
        detail.show_state(&options);
        Some(detail)
    }

    /// Shows the profile as the config has it now, unless the page must be built again.
    fn refresh(&self, schemes: &SchemeList, rebuild: bool) -> Shown {
        let Some((options, rules)) = with_ws(|ws| {
            let config = ws.config();
            let rules = config.profiles.get(&self.name)?.when.clone();
            Some((config.profile_options(&self.name), rules))
        }) else {
            return Shown::Gone;
        };
        let written = self.written.borrow();
        for field in self.fields.iter().filter(|f| f.plain) {
            let old = field.option.borrow();
            let Some(new) = options.iter().find(|o| o.key == old.key) else {
                continue;
            };
            let shown = shown_value(new);
            if shown != shown_value(&old) && written.get(&new.key) != Some(&shown) {
                return Shown::Stale;
            }
        }
        drop(written);
        self.show_state(&options);
        for picker in &self.pickers {
            picker.update(schemes, rebuild);
        }
        for list in &self.lists {
            list.update();
        }
        for env in &self.envs {
            env.update();
        }
        self.rules.update(&rules);
        self.send_bindings.update();
        Shown::Current
    }

    /// The help of each field (which tells when the field is not set), its reset button,
    /// and what uses the profile.
    fn show_state(&self, options: &[ConfigOption]) {
        for field in &self.fields {
            let key = field.option.borrow().key.clone();
            let Some(option) = options.iter().find(|o| o.key == key) else {
                continue;
            };
            // Also for a value that kukka skips: the button removes it from the file.
            let set =
                option.value != ConfigValue::Unset || with_ws(|ws| ws.config().is_set(&option.key));
            field.reset.set_visible(set);
            // A list editor shows the help, or the problem of the option in its place.
            let list = self
                .lists
                .iter()
                .find(|list| list.row.upcast_ref::<gtk::Widget>() == &field.row);
            match list {
                Some(list) => list.set_help(&option.help),
                None => set_help(&field.row, &option.help),
            }
            // An entry row has no subtitle: its title tells that an empty field is not set.
            if let Some(row) = field.row.downcast_ref::<adw::EntryRow>() {
                row.set_title(&match set {
                    true => option.title.to_owned(),
                    false => format!("{} (not set)", option.title),
                });
            }
            field.option.replace(option.clone());
        }
        self.colors.update();
        let uses = with_ws(|ws| ws.config().profile_uses(&self.name).summary());
        let description = (!uses.is_empty()).then(|| {
            // The description is Pango markup.
            glib::markup_escape_text(&format!("In use: {uses}")).to_string()
        });
        self.actions.set_description(description.as_deref());
    }
}

/// The option as its row shows it: a text field that the profile does not set is empty,
/// not the general value, so that empty means "not set".
fn shown_option(option: &ConfigOption) -> ConfigOption {
    if option.kind == OptionKind::Text {
        ConfigOption {
            default: ConfigValue::Unset,
            ..option.clone()
        }
    } else {
        option.clone()
    }
}

/// The value that the row of `option` shows.
fn shown_value(option: &ConfigOption) -> ConfigValue {
    current_value(&shown_option(option)).clone()
}

/// Writes a value of field `key`, after the signal handler of its row: the refresh that
/// follows can build the page again.
fn committer(
    prefs: &Weak<Prefs>,
    key: &str,
    written: &Rc<RefCell<HashMap<String, ConfigValue>>>,
) -> impl Fn(ConfigValue) + 'static {
    let (prefs, key, written) = (prefs.clone(), key.to_owned(), written.clone());
    move |value| {
        written.borrow_mut().insert(key.clone(), value.clone());
        let (prefs, key) = (prefs.clone(), key.clone());
        glib::idle_add_local_once(move || {
            if let Some(prefs) = prefs.upgrade() {
                prefs.set(&key, value);
            }
        });
    }
}

/// The button that removes field `key` from the profile, so that the general setting
/// applies again.
fn reset_button(prefs: &Weak<Prefs>, key: &str) -> gtk::Button {
    let button = gtk::Button::builder()
        .icon_name("edit-undo-symbolic")
        .tooltip_text(RESET)
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .visible(false)
        .build();
    button.update_property(&[gtk::accessible::Property::Label(RESET)]);
    let (prefs, key) = (prefs.clone(), key.to_owned());
    button.connect_clicked(move |_| {
        let (prefs, key) = (prefs.clone(), key.clone());
        // The refresh that follows builds the page again, with this button.
        glib::idle_add_local_once(move || {
            if let Some(prefs) = prefs.upgrade() {
                prefs.set(&key, ConfigValue::Unset);
            }
        });
    });
    button
}

fn add_suffix(row: &gtk::Widget, widget: &impl IsA<gtk::Widget>) {
    if let Some(row) = row.downcast_ref::<adw::ActionRow>() {
        row.add_suffix(widget);
    } else if let Some(row) = row.downcast_ref::<adw::ExpanderRow>() {
        row.add_suffix(widget);
    } else if let Some(row) = row.downcast_ref::<adw::EntryRow>() {
        row.add_suffix(widget);
    }
}

/// The help of a row is its subtitle; an entry row has none, so there it is the tooltip.
fn set_help(row: &gtk::Widget, help: &str) {
    if let Some(row) = row.downcast_ref::<adw::ActionRow>() {
        row.set_subtitle(help);
    } else if let Some(row) = row.downcast_ref::<adw::ExpanderRow>() {
        row.set_subtitle(help);
    } else {
        row.set_tooltip_text(Some(help));
    }
}

/// The keys of the colours that profile `name` sets.
fn set_colors(name: &str) -> Vec<String> {
    with_ws(|ws| ws.config().profile_options(name))
        .into_iter()
        .filter(|o| is_color_override_section(o.section) && o.value != ConfigValue::Unset)
        .map(|o| o.key)
        .collect()
}

/// What a button of a profile's page does with the profile of that name.
type ProfileAction = fn(&Rc<Prefs>, &str);

/// "Rename…", "Duplicate…", "Reset to General Settings…" and "Delete"; the description tells
/// what uses the profile.
fn actions_group(name: &str, prefs: &Weak<Prefs>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::new();
    let actions: [(&str, &str, ProfileAction); 4] = [
        ("Rename…", "document-edit-symbolic", ask_rename),
        ("Duplicate…", "edit-copy-symbolic", ask_duplicate),
        (
            "Reset to General Settings…",
            "edit-undo-symbolic",
            confirm_reset_profile,
        ),
        ("Delete", "user-trash-symbolic", confirm_delete),
    ];
    for (title, icon, action) in actions {
        let row = adw::ButtonRow::builder()
            .title(title)
            .start_icon_name(icon)
            .build();
        if title == "Delete" {
            row.add_css_class("destructive-action");
        }
        let (prefs, name) = (prefs.clone(), name.to_owned());
        row.connect_activated(move |_| {
            if let Some(prefs) = prefs.upgrade() {
                action(&prefs, &name);
            }
        });
        group.add(&row);
    }
    group
}

/// `base`, or `base 2`, `base 3`... the first name that no profile has.
fn free_name(base: &str) -> String {
    with_ws(|ws| {
        let config = ws.config();
        (1..100)
            .map(|n| match n {
                1 => base.to_owned(),
                n => format!("{base} {n}"),
            })
            .find(|name| config.check_profile_name(name, None).is_ok())
            .unwrap_or_else(|| base.to_owned())
    })
}

/// Asks for the name of a new profile, makes it and opens its page.
fn ask_new(prefs: &Rc<Prefs>) {
    let (dialog, entry) = name_dialog(
        "New Profile",
        "A new profile has no settings of its own: it uses the general settings until you change them on its page.",
        "Create",
        &free_name("New Profile"),
        |name| with_ws(|ws| ws.config().check_profile_name(name, None)),
    );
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
                if prefs.edit_config(|ws| ws.create_profile(&name)) {
                    prefs.profiles_page().open(&name);
                }
            }
        ),
    );
    dialog.present(Some(&prefs.window));
    entry.grab_focus();
}

fn ask_rename(prefs: &Rc<Prefs>, name: &str) {
    let old = name.to_owned();
    let (dialog, entry) = name_dialog(
        &format!("Rename “{name}”"),
        "The default profile, the hotkey window and the triggers that use the profile get the new name too.",
        "Rename",
        name,
        move |new| with_ws(|ws| ws.config().check_profile_name(new, Some(&old))),
    );
    let (weak, old) = (Rc::downgrade(prefs), name.to_owned());
    dialog.connect_response(
        None,
        glib::clone!(
            #[weak]
            entry,
            move |_, response| {
                let Some(prefs) = weak.upgrade().filter(|_| response == "create") else {
                    return;
                };
                let new = entry.text().trim().to_owned();
                if new != old && prefs.edit_config(|ws| ws.rename_profile(&old, &new)) {
                    prefs.profiles_page().open(&new);
                }
            }
        ),
    );
    dialog.present(Some(&prefs.window));
    entry.grab_focus();
}

fn ask_duplicate(prefs: &Rc<Prefs>, name: &str) {
    let (dialog, entry) = name_dialog(
        &format!("Duplicate “{name}”"),
        "The copy gets the settings and the automatic switching rules of the profile.",
        "Duplicate",
        &free_name(&format!("{name} Copy")),
        |new| with_ws(|ws| ws.config().check_profile_name(new, None)),
    );
    let (weak, source) = (Rc::downgrade(prefs), name.to_owned());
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
                if prefs.edit_config(|ws| ws.duplicate_profile(&source, &name)) {
                    prefs.profiles_page().open(&name);
                }
            }
        ),
    );
    dialog.present(Some(&prefs.window));
    entry.grab_focus();
}

/// Asks before resetting all overrides of profile `name` back to the general settings.
fn confirm_reset_profile(prefs: &Rc<Prefs>, name: &str) {
    let dialog = adw::AlertDialog::builder()
        .heading(format!("Reset “{name}” to General Settings?"))
        .body("All field overrides, automatic switching rules, and per-profile keybindings will be cleared. The profile name stays intact and inherits the general settings.")
        .default_response("cancel")
        .close_response("cancel")
        .build();
    dialog.add_responses(&[("cancel", "Cancel"), ("reset", "Reset Profile")]);
    dialog.set_response_appearance("reset", adw::ResponseAppearance::Destructive);
    let (weak, name) = (Rc::downgrade(prefs), name.to_owned());
    dialog.connect_response(None, move |_, response| {
        if let Some(prefs) = weak.upgrade().filter(|_| response == "reset")
            && prefs.edit_config(|ws| ws.reset_profile(&name))
        {
            prefs.toast("Profile reset to general settings");
        }
    });
    dialog.present(Some(&prefs.window));
}

/// Asks before profile `name` is deleted, and tells what else the delete changes.
fn confirm_delete(prefs: &Rc<Prefs>, name: &str) {
    let uses = with_ws(|ws| ws.config().profile_uses(name));
    let dialog = adw::AlertDialog::builder()
        .heading(format!("Delete “{name}”?"))
        .body(uses.delete_text())
        .default_response("cancel")
        .close_response("cancel")
        .build();
    dialog.add_responses(&[("cancel", "Cancel"), ("delete", "Delete")]);
    dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    let (weak, name) = (Rc::downgrade(prefs), name.to_owned());
    dialog.connect_response(None, move |_, response| {
        if let Some(prefs) = weak.upgrade().filter(|_| response == "delete") {
            // The refresh that follows leaves the page of the profile.
            prefs.edit_config(|ws| ws.delete_profile(&name));
        }
    });
    dialog.present(Some(&prefs.window));
}
