//! The automatic switching rules of a profile (its `when` list) on the profile's page: an
//! expander row for each rule with a host, user, directory and program field, and an "Add
//! Rule" row. All rules are written when a field is applied or a rule is removed
//! (`Workspace::set_profile_rules`); a rule without a field is not written.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::glib;
use pytty_core::ConfigError;
use pytty_core::config::ProfileRule;

use super::app::{PyTTYApplication, with_ws};
use super::preferences::Prefs;

/// The fields of a rule: the key of the core's error, the title and the help.
const FIELDS: [(&str, &str, &str); 4] = [
    (
        "host",
        "Host",
        "The computer that the shell reports, such as *.prod.example.com; any case",
    ),
    (
        "user",
        "User",
        "The user that the shell reports, such as root",
    ),
    (
        "cwd",
        "Directory",
        "The working directory: ~ is your home, * stays in one directory, ** goes into subdirectories, such as ~/work/**",
    ),
    (
        "command",
        "Program",
        "The program that runs in the terminal now, such as ssh or *vim",
    ),
];

/// The rows of one rule.
struct RuleRows {
    row: adw::ExpanderRow,
    fields: [adw::EntryRow; 4],
}

pub struct RulesEditor {
    pub group: adw::PreferencesGroup,
    profile: String,
    add: adw::ButtonRow,
    rules: RefCell<Vec<RuleRows>>,
    /// The rules of the config that the rows show; a refresh builds the rows again only
    /// when the config has other rules.
    shown: RefCell<Vec<ProfileRule>>,
    prefs: Weak<Prefs>,
}

impl RulesEditor {
    pub fn new(profile: &str, rules: &[ProfileRule], prefs: Weak<Prefs>) -> Rc<Self> {
        let group = adw::PreferencesGroup::builder()
            .title("Automatic Switching")
            .description("A terminal switches to this profile while one of these rules matches, and back when none matches. All fields of a rule must match; empty fields match everything; * matches any text.")
            .build();
        let add = adw::ButtonRow::builder()
            .title("Add Rule")
            .start_icon_name("list-add-symbolic")
            .build();
        group.add(&add);
        let editor = Rc::new(Self {
            group,
            profile: profile.to_owned(),
            add,
            rules: RefCell::default(),
            shown: RefCell::default(),
            prefs,
        });
        editor.add.connect_activated(glib::clone!(
            #[weak]
            editor,
            move |_| {
                let rule = editor.add_rule(&ProfileRule::default());
                rule.set_expanded(true);
                editor.number_rules();
                rule.grab_focus();
            }
        ));
        editor.show(rules);
        editor
    }

    /// Shows the rules of the config when they changed outside the rows.
    pub fn update(self: &Rc<Self>, rules: &[ProfileRule]) {
        if *rules != *self.shown.borrow() {
            self.show(rules);
        }
    }

    fn show(self: &Rc<Self>, rules: &[ProfileRule]) {
        for rule in self.rules.take() {
            self.group.remove(&rule.row);
        }
        for rule in rules {
            self.add_rule(rule);
        }
        self.number_rules();
        self.shown.replace(rules.to_vec());
    }

    fn add_rule(self: &Rc<Self>, rule: &ProfileRule) -> adw::ExpanderRow {
        let row = adw::ExpanderRow::new();
        let remove = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Remove Rule")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        remove.update_property(&[gtk::accessible::Property::Label("Remove Rule")]);
        row.add_suffix(&remove);
        let values = [&rule.host, &rule.user, &rule.cwd, &rule.command];
        let fields = FIELDS.map(|(_, title, help)| {
            adw::EntryRow::builder()
                .title(title)
                .tooltip_text(help)
                .show_apply_button(true)
                .build()
        });
        for (field, value) in fields.iter().zip(values) {
            field.set_text(value.as_deref().unwrap_or_default());
            field.connect_apply(glib::clone!(
                #[weak(rename_to = editor)]
                self,
                move |_| editor.commit()
            ));
            field.connect_changed(clear_problem);
            row.add_row(field);
        }
        remove.connect_clicked(glib::clone!(
            #[weak(rename_to = editor)]
            self,
            #[weak]
            row,
            move |_| {
                editor.rules.borrow_mut().retain(|r| r.row != row);
                editor.group.remove(&row);
                editor.number_rules();
                editor.commit();
            }
        ));
        // `AdwPreferencesGroup` adds rows at the end, and "Add Rule" stays last.
        self.group.remove(&self.add);
        self.group.add(&row);
        self.group.add(&self.add);
        self.rules.borrow_mut().push(RuleRows {
            row: row.clone(),
            fields,
        });
        row
    }

    /// "Rule 1", "Rule 2"... with what each rule matches as the subtitle.
    fn number_rules(&self) {
        for (index, rule) in self.rules.borrow().iter().enumerate() {
            rule.row.set_title(&format!("Rule {}", index + 1));
            rule.row.set_subtitle(&summary(&rule_of(rule)));
        }
    }

    /// Writes the rules that have a field. A pattern that the core refuses shows on its row.
    fn commit(self: &Rc<Self>) {
        let rules: Vec<ProfileRule> = self
            .rules
            .borrow()
            .iter()
            .map(rule_of)
            .filter(|rule| *rule != ProfileRule::default())
            .collect();
        self.number_rules();
        if rules == *self.shown.borrow() {
            return;
        }
        // Before the write: the refresh that follows it keeps these rows and their focus.
        let old = self.shown.replace(rules.clone());
        match with_ws(|ws| ws.set_profile_rules(&self.profile, &rules)) {
            Ok(()) => {
                // The `ConfigReloaded` refreshes the window.
                if let Some(app) = PyTTYApplication::get() {
                    app.pump();
                }
            }
            Err(err) => {
                self.shown.replace(old);
                if !self.show_problem(&rules, &err)
                    && let Some(prefs) = self.prefs.upgrade()
                {
                    prefs.toast(&err.to_string());
                }
            }
        }
    }

    /// Marks the field that `err` names (`profiles.<name>.when.<index>.<field>`), the index
    /// counted in `rules`, the rules that were written. False when no field shows it.
    fn show_problem(&self, rules: &[ProfileRule], err: &ConfigError) -> bool {
        let ConfigError::Invalid { key, message } = err else {
            return false;
        };
        let mut parts = key.rsplit('.');
        let (field, index) = (parts.next(), parts.next());
        let field = FIELDS.iter().position(|(name, ..)| Some(*name) == field);
        let rule = index
            .and_then(|i| i.parse::<usize>().ok())
            .and_then(|i| rules.get(i));
        let (Some(field), Some(rule)) = (field, rule) else {
            return false;
        };
        let shown = self.rules.borrow();
        let Some(rows) = shown.iter().find(|rows| rule_of(rows) == *rule) else {
            return false;
        };
        let row = &rows.fields[field];
        row.add_css_class("error");
        row.set_title(&format!("{}: {message}", FIELDS[field].1));
        rows.row.set_expanded(true);
        true
    }
}

/// The rule that the fields of `rows` give; an empty field matches everything.
fn rule_of(rows: &RuleRows) -> ProfileRule {
    let [host, user, cwd, command] = rows.fields.each_ref().map(|field| {
        let text = field.text().trim().to_owned();
        (!text.is_empty()).then_some(text)
    });
    ProfileRule {
        host,
        user,
        cwd,
        command,
    }
}

/// What a rule matches, such as "Host *.example.com, program ssh".
fn summary(rule: &ProfileRule) -> String {
    let parts: Vec<String> = [
        ("host", &rule.host),
        ("user", &rule.user),
        ("directory", &rule.cwd),
        ("program", &rule.command),
    ]
    .into_iter()
    .filter_map(|(what, value)| Some(format!("{what} {}", value.as_deref()?)))
    .collect();
    if parts.is_empty() {
        return "Empty: fill in a field".to_owned();
    }
    let text = parts.join(", ");
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

fn clear_problem(row: &adw::EntryRow) {
    if row.has_css_class("error") {
        row.remove_css_class("error");
        let title = row.title();
        let plain = title.split(':').next().unwrap_or_default().to_owned();
        row.set_title(&plain);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_summary_names_the_fields_of_a_rule() {
        let rule = ProfileRule {
            host: Some("*.prod".into()),
            command: Some("ssh".into()),
            ..ProfileRule::default()
        };
        assert_eq!(summary(&rule), "Host *.prod, program ssh");
        assert_eq!(summary(&ProfileRule::default()), "Empty: fill in a field");
    }
}
