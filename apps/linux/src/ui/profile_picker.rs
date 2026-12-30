//! The rows of an option that names a profile (`OptionKind::Profile`: `default_profile`,
//! `hotkey.profile`): a drop-down of "None" and the profiles of the config, not free text.
//! A name that no profile has is the last entry, "(Missing)", and the row has the error style.
//! When the config has no profiles or names a missing one, the subtitle of the drop-down says
//! what to do. A "Manage Profiles" row below it opens the Profiles page, the one place where
//! profiles are made and edited.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use pytty_core::config::{ConfigOption, ConfigValue, ProfileChoices};

use super::app::with_ws;
use super::preferences::{show_profiles, widen_combo_row};

pub struct ProfilePicker {
    pub row: adw::ComboRow,
    /// Below `row`: opens the Profiles page.
    pub manage: adw::ButtonRow,
    key: String,
    help: String,
    /// What the rows show; `None` before the first update.
    shown: Rc<RefCell<Option<ProfileChoices>>>,
    /// True while `update` changes the drop-down, so that its selection writes nothing.
    updating: Rc<Cell<bool>>,
}

impl ProfilePicker {
    pub fn new(option: &ConfigOption, commit: impl Fn(ConfigValue) + 'static) -> Self {
        // Profile names come from the file: plain text.
        let row = adw::ComboRow::builder()
            .title(option.title)
            .subtitle(&option.help)
            .use_markup(false)
            .build();
        widen_combo_row(&row);
        let manage = adw::ButtonRow::builder()
            .title("Manage Profiles")
            .end_icon_name("go-next-symbolic")
            .build();
        manage.connect_activated(|_| show_profiles());
        let shown: Rc<RefCell<Option<ProfileChoices>>> = Rc::default();
        let updating = Rc::new(Cell::new(false));
        let commit = Rc::new(commit);
        row.connect_selected_notify(glib::clone!(
            #[strong]
            shown,
            #[strong]
            updating,
            move |row| {
                if updating.get() {
                    return;
                }
                let value = shown
                    .borrow()
                    .as_ref()
                    .and_then(|choices| choices.value(row.selected() as usize));
                // After the drop-down's own selection handling: the refresh that follows
                // the write can replace its entries.
                if let Some(value) = value {
                    let commit = commit.clone();
                    glib::idle_add_local_once(move || commit(value));
                }
            }
        ));
        Self {
            row,
            manage,
            key: option.key.clone(),
            help: option.help.clone(),
            shown,
            updating,
        }
    }

    /// Shows the profiles of the config and the option's value. The entries are built
    /// again only when they changed.
    pub fn update(&self) {
        let Some(choices) = with_ws(|ws| {
            let config = ws.config();
            let option = config.option(&self.key)?;
            Some(config.profile_choices(&option.value))
        }) else {
            return;
        };
        self.updating.set(true);
        let labels = choices.labels();
        let same = self
            .shown
            .borrow()
            .as_ref()
            .is_some_and(|shown| shown.labels() == labels);
        if !same {
            let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
            self.row.set_model(Some(&gtk::StringList::new(&labels)));
        }
        if self.row.selected() != choices.selected as u32 {
            self.row.set_selected(choices.selected as u32);
        }
        self.row
            .set_subtitle(&choices.note().unwrap_or_else(|| self.help.clone()));
        if choices.missing.is_some() {
            self.row.add_css_class("error");
        } else {
            self.row.remove_css_class("error");
        }
        self.shown.replace(Some(choices));
        self.updating.set(false);
    }
}
