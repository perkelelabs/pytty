//! The row of an `Environment` option (`terminal.env`, the `env` of a profile): an expander
//! with one entry row for each variable, written as `NAME=value`, and an "Add Variable" row.
//! The variables are written when a row is applied or removed, not on each key press,
//! because every write is applied to the terminals at once. The core checks the names.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use kukka_core::config::{ConfigOption, ConfigValue};

use super::app::with_ws;

/// The title of a variable's row: the form of its text.
const ROW_TITLE: &str = "NAME=value";

pub struct EnvEditor {
    pub row: adw::ExpanderRow,
    key: String,
    count: gtk::Label,
    add: adw::ButtonRow,
    rows: RefCell<Vec<adw::EntryRow>>,
    /// The variables of the config that the rows show; a refresh builds the rows again only
    /// when the config has other variables, so the focus and a half-typed row stay.
    shown: RefCell<Vec<(String, String)>>,
    commit: Box<dyn Fn(ConfigValue)>,
}

impl EnvEditor {
    pub fn new(option: &ConfigOption, commit: impl Fn(ConfigValue) + 'static) -> Rc<Self> {
        let count = gtk::Label::builder().css_classes(["dim-label"]).build();
        let row = adw::ExpanderRow::builder()
            .title(option.title)
            .subtitle(&option.help)
            .build();
        row.add_suffix(&count);
        let add = adw::ButtonRow::builder()
            .title("Add Variable")
            .start_icon_name("list-add-symbolic")
            .build();
        row.add_row(&add);
        let editor = Rc::new(Self {
            row,
            key: option.key.clone(),
            count,
            add,
            rows: RefCell::default(),
            shown: RefCell::default(),
            commit: Box::new(commit),
        });
        editor.add.connect_activated(glib::clone!(
            #[weak]
            editor,
            move |_| {
                editor.add_row("").grab_focus();
            }
        ));
        let variables = variables_of(&option.value);
        editor.show(&variables);
        editor.row.set_expanded(!variables.is_empty());
        editor
    }

    /// Shows the variables of the config, after a change of the config from outside the
    /// rows (the file, a write that failed).
    pub fn update(self: &Rc<Self>) {
        let variables = with_ws(|ws| ws.config().option(&self.key))
            .map_or_else(Vec::new, |option| variables_of(&option.value));
        if variables != *self.shown.borrow() {
            self.show(&variables);
        }
    }

    fn show(self: &Rc<Self>, variables: &[(String, String)]) {
        for row in self.rows.take() {
            self.row.remove(&row);
        }
        for (name, value) in variables {
            self.add_row(&format!("{name}={value}"));
        }
        self.set_shown(variables.to_vec());
    }

    fn set_shown(&self, variables: Vec<(String, String)>) {
        self.count.set_label(&count_label(variables.len()));
        self.shown.replace(variables);
    }

    fn add_row(self: &Rc<Self>, text: &str) -> adw::EntryRow {
        let row = adw::EntryRow::builder()
            .title(ROW_TITLE)
            .text(text)
            .show_apply_button(true)
            .build();
        let remove = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Remove")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        remove.update_property(&[gtk::accessible::Property::Label("Remove")]);
        row.add_suffix(&remove);
        row.connect_apply(glib::clone!(
            #[weak(rename_to = editor)]
            self,
            move |row| editor.apply(row)
        ));
        row.connect_changed(|row| show_problem(row, None));
        remove.connect_clicked(glib::clone!(
            #[weak(rename_to = editor)]
            self,
            #[weak]
            row,
            move |_| editor.remove(&row)
        ));
        // `AdwExpanderRow` can only add a row at the end, and "Add Variable" stays last.
        self.row.remove(&self.add);
        self.row.add_row(&row);
        self.row.add_row(&self.add);
        self.rows.borrow_mut().push(row.clone());
        row
    }

    fn apply(self: &Rc<Self>, row: &adw::EntryRow) {
        if row.text().trim().is_empty() {
            return self.remove(row);
        }
        if parse(&row.text()).is_none() {
            return show_problem(row, Some("write it as NAME=value"));
        }
        self.commit_rows();
    }

    fn remove(self: &Rc<Self>, row: &adw::EntryRow) {
        // The focus was in the removed row: the next one, or "Add Variable", gets it.
        let next = row.next_sibling();
        self.rows.borrow_mut().retain(|r| r != row);
        self.row.remove(row);
        if let Some(next) = next {
            next.grab_focus();
        }
        self.commit_rows();
    }

    /// Writes the variables of the rows that have one, unless the config has them already.
    fn commit_rows(&self) {
        let mut variables: Vec<(String, String)> = self
            .rows
            .borrow()
            .iter()
            .filter_map(|row| parse(&row.text()))
            .collect();
        // In the order of the config, which sorts them by name.
        variables.sort();
        if variables == *self.shown.borrow() {
            return;
        }
        let value = if variables.is_empty() {
            ConfigValue::Unset
        } else {
            ConfigValue::Table(variables.clone())
        };
        self.set_shown(variables);
        (self.commit)(value);
    }
}

/// `NAME=value` as a variable: the name without the spaces around it, the value as typed.
/// `None` without a name or without `=`.
fn parse(text: &str) -> Option<(String, String)> {
    let (name, value) = text.trim().split_once('=')?;
    let name = name.trim();
    (!name.is_empty()).then(|| (name.to_owned(), value.to_owned()))
}

/// Shows why the text of `row` is not a variable, or with `None` that it is.
fn show_problem(row: &adw::EntryRow, problem: Option<&str>) {
    match problem {
        Some(problem) => {
            row.set_title(&format!("{ROW_TITLE}: {problem}"));
            row.add_css_class("error");
        }
        None => {
            row.set_title(ROW_TITLE);
            row.remove_css_class("error");
        }
    }
}

fn variables_of(value: &ConfigValue) -> Vec<(String, String)> {
    match value {
        ConfigValue::Table(pairs) => pairs.clone(),
        _ => Vec::new(),
    }
}

/// The variable count that the collapsed row shows; nothing without variables.
fn count_label(count: usize) -> String {
    match count {
        0 => String::new(),
        1 => "1 variable".to_owned(),
        _ => format!("{count} variables"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_is_a_name_and_a_value() {
        assert_eq!(parse("EDITOR=vim"), Some(("EDITOR".into(), "vim".into())));
        assert_eq!(
            parse("  PS1 = $ x=y "),
            Some(("PS1".into(), " $ x=y".into())),
            "the value keeps its spaces and its `=`"
        );
        assert_eq!(parse("EMPTY="), Some(("EMPTY".into(), String::new())));
        assert_eq!(parse("EDITOR"), None);
        assert_eq!(parse("=vim"), None);
    }

    #[test]
    fn counts_the_variables_for_the_collapsed_row() {
        assert_eq!(count_label(0), "");
        assert_eq!(count_label(1), "1 variable");
        assert_eq!(count_label(3), "3 variables");
    }
}
