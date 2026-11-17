//! The row of a `TextList` option in the preferences window: an expander with one entry row
//! for each item and an "Add" row. An item is written when it is applied or removed, not on
//! each key press, because every write is applied to the terminals at once.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use kukka_core::config::{ConfigOption, ConfigValue};

use super::app::with_ws;
use super::preferences::current_value;

/// One item row and the text that was last written for it (empty for an added item).
struct Item {
    row: adw::EntryRow,
    applied: String,
}

/// The editor of one `TextList` option.
pub struct ListEditor {
    pub row: adw::ExpanderRow,
    key: String,
    default: ConfigValue,
    count: gtk::Label,
    add: adw::ButtonRow,
    items: RefCell<Vec<Item>>,
    /// The list of the config that the rows show. A refresh builds the rows again only when
    /// the config has another list, so the focus and a half-typed item stay.
    shown: RefCell<Vec<String>>,
    commit: Box<dyn Fn(ConfigValue)>,
}

impl ListEditor {
    pub fn new(option: &ConfigOption, commit: impl Fn(ConfigValue) + 'static) -> Rc<Self> {
        let count = gtk::Label::builder().css_classes(["dim-label"]).build();
        let row = adw::ExpanderRow::builder()
            .title(option.title)
            .subtitle(&option.help)
            .build();
        row.add_suffix(&count);
        let add = adw::ButtonRow::builder()
            .title("Add")
            .start_icon_name("list-add-symbolic")
            .build();
        row.add_row(&add);
        let editor = Rc::new(Self {
            row,
            key: option.key.clone(),
            default: option.default.clone(),
            count,
            add,
            items: RefCell::default(),
            shown: RefCell::default(),
            commit: Box::new(commit),
        });
        editor.add.connect_activated(glib::clone!(
            #[weak]
            editor,
            move |_| {
                editor.add_item("").grab_focus();
            }
        ));
        let items = items_of(option);
        editor.show(&items);
        editor.row.set_expanded(!items.is_empty());
        editor
    }

    /// Shows the list of the config, after a change of the config from outside the rows
    /// (the file, a write that failed).
    pub fn update(self: &Rc<Self>) {
        let items =
            with_ws(|ws| ws.config().option(&self.key)).map_or_else(Vec::new, |o| items_of(&o));
        if items != *self.shown.borrow() {
            self.show(&items);
        }
    }

    fn show(self: &Rc<Self>, items: &[String]) {
        for item in self.items.take() {
            self.row.remove(&item.row);
        }
        for text in items {
            self.add_item(text);
        }
        self.set_shown(items.to_vec());
    }

    fn set_shown(&self, items: Vec<String>) {
        self.count.set_label(&count_label(items.len()));
        self.shown.replace(items);
    }

    fn add_item(self: &Rc<Self>, text: &str) -> adw::EntryRow {
        let row = adw::EntryRow::builder()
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
        remove.connect_clicked(glib::clone!(
            #[weak(rename_to = editor)]
            self,
            #[weak]
            row,
            move |_| editor.remove(&row)
        ));
        // `AdwExpanderRow` can only add a row at the end, and "Add" stays last.
        self.row.remove(&self.add);
        self.row.add_row(&row);
        self.row.add_row(&self.add);
        self.items.borrow_mut().push(Item {
            row: row.clone(),
            applied: text.to_owned(),
        });
        self.number_items();
        row
    }

    fn apply(&self, row: &adw::EntryRow) {
        let text = row.text().trim().to_owned();
        if text.is_empty() {
            return self.remove(row);
        }
        if let Some(item) = self.items.borrow_mut().iter_mut().find(|i| i.row == *row) {
            item.applied = text;
        }
        self.commit_items();
    }

    fn remove(&self, row: &adw::EntryRow) {
        // The focus was in the removed row: the next item, or "Add", gets it.
        let next = row.next_sibling();
        self.items.borrow_mut().retain(|i| i.row != *row);
        self.row.remove(row);
        if let Some(next) = next {
            next.grab_focus();
        }
        self.number_items();
        self.commit_items();
    }

    /// The titles say where an item is in the list (the order matters for a command).
    fn number_items(&self) {
        for (index, item) in self.items.borrow().iter().enumerate() {
            item.row.set_title(&format!("Item {}", index + 1));
        }
    }

    /// Writes the applied items, unless the config has them already (an added item that is
    /// still empty changes nothing).
    fn commit_items(&self) {
        let applied: Vec<String> = self
            .items
            .borrow()
            .iter()
            .map(|i| i.applied.clone())
            .collect();
        let value = list_value(&applied, &self.default);
        let items = list_items(&value);
        if items != *self.shown.borrow() {
            self.set_shown(items);
            (self.commit)(value);
        }
    }
}

/// The items of `option`: of its default when the config does not set it.
fn items_of(option: &ConfigOption) -> Vec<String> {
    list_items(current_value(option))
}

fn list_items(value: &ConfigValue) -> Vec<String> {
    match value {
        ConfigValue::List(items) => items.clone(),
        _ => Vec::new(),
    }
}

/// The value to write for `items`: each item trimmed, empty items left out. An empty list
/// removes the option from the file, unless the `default` of the option has items: the
/// file then gets `[]`, because without the key the default items apply again.
fn list_value(items: &[String], default: &ConfigValue) -> ConfigValue {
    let items: Vec<String> = items
        .iter()
        .map(|item| item.trim().to_owned())
        .filter(|item| !item.is_empty())
        .collect();
    if items.is_empty() && list_items(default).is_empty() {
        ConfigValue::Unset
    } else {
        ConfigValue::List(items)
    }
}

/// The item count that the collapsed row shows; nothing for an empty list.
fn count_label(count: usize) -> String {
    match count {
        0 => String::new(),
        1 => "1 item".to_owned(),
        _ => format!("{count} items"),
    }
}

#[cfg(test)]
mod tests {
    use kukka_core::Config;

    use super::*;

    /// The default of an option such as `terminal.command`.
    const NO_ITEMS: ConfigValue = ConfigValue::List(Vec::new());

    fn items(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn keeps_the_items_in_order() {
        assert_eq!(
            list_value(&items(&["/bin/zsh", "-l"]), &NO_ITEMS),
            ConfigValue::List(items(&["/bin/zsh", "-l"]))
        );
    }

    #[test]
    fn keeps_an_item_with_a_comma_or_a_space_as_one_item() {
        assert_eq!(
            list_value(&items(&["a, b", "My Font"]), &NO_ITEMS),
            ConfigValue::List(items(&["a, b", "My Font"]))
        );
    }

    #[test]
    fn trims_items_and_drops_empty_items() {
        assert_eq!(
            list_value(&items(&["  /bin/zsh ", "", "   ", "-l"]), &NO_ITEMS),
            ConfigValue::List(items(&["/bin/zsh", "-l"]))
        );
    }

    #[test]
    fn writes_unset_for_a_list_without_items_when_the_default_is_empty() {
        assert_eq!(list_value(&[], &NO_ITEMS), ConfigValue::Unset);
        assert_eq!(
            list_value(&items(&["", " "]), &NO_ITEMS),
            ConfigValue::Unset
        );
        assert_eq!(list_value(&[], &ConfigValue::Unset), ConfigValue::Unset);
    }

    #[test]
    fn writes_an_empty_list_for_a_list_without_items_when_the_default_has_items() {
        let default = ConfigValue::List(items(&["marks", "cwd"]));

        assert_eq!(list_value(&[], &default), NO_ITEMS);
        assert_eq!(list_value(&items(&[" "]), &default), NO_ITEMS);
    }

    #[test]
    fn counts_the_items_for_the_collapsed_row() {
        assert_eq!(count_label(0), "");
        assert_eq!(count_label(1), "1 item");
        assert_eq!(count_label(2), "2 items");
    }

    #[test]
    fn shows_the_default_items_of_an_option_that_the_config_does_not_set() {
        let config = Config::default();
        let command = config.option("terminal.command").unwrap();
        let features = config.option("shell_integration.features").unwrap();

        assert_eq!(items_of(&command), Vec::<String>::new());
        assert_eq!(items_of(&features), kukka_core::shell_integration::FEATURES);
    }

    #[test]
    fn shows_an_empty_list_of_the_config_and_not_the_default_items() {
        let config = Config::from_toml("[shell_integration]\nfeatures = []\n").unwrap();
        let features = config.option("shell_integration.features").unwrap();

        assert_eq!(items_of(&features), Vec::<String>::new());
    }
}
