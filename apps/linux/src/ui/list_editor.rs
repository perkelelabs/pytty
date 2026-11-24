//! The row of a `TextList` option in the preferences window: an expander with one entry row
//! for each item and an "Add" row. An item is written when it is applied or removed, not on
//! each key press, because every write is applied to the terminals at once. The rows are
//! titled by [`ListLabels`]: a command has "Path to command", then "Argument 1",
//! "Argument 2". For a command (`COMMAND_OPTIONS`, `profiles.<name>.command`), a new first
//! item (the program) is written only when a pane can start it: the check runs on a worker
//! thread, and the row shows why not. A program typed with its arguments (`zsh -l`) gets a
//! button that splits it into items. A problem of the option in the config problem banner
//! (a command that ended right after it started) shows in the expander row too.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};
use kukka_core::config::schema::ListLabels;
use kukka_core::config::{
    COMMAND_OPTIONS, ConfigOption, ConfigValue, ProgramError, split_command_line, split_profile_key,
};

use super::app::with_ws;
use super::preferences::current_value;

/// One item row and the text that was last written for it (empty for an added item).
struct Item {
    row: adw::EntryRow,
    applied: String,
    /// Why the program in this row cannot start.
    error: Option<String>,
    /// The program typed with its arguments, as items, when the first word is a program.
    split: Option<Vec<String>>,
    split_button: gtk::Button,
}

/// The editor of one `TextList` option.
pub struct ListEditor {
    pub row: adw::ExpanderRow,
    key: String,
    default: ConfigValue,
    /// Shown while the option has no problem; `set_help` changes it.
    help: RefCell<String>,
    count: gtk::Label,
    /// Shown with a problem of the option in the config problem banner.
    warning: gtk::Image,
    add: adw::ButtonRow,
    labels: ListLabels,
    items: RefCell<Vec<Item>>,
    /// The list of the config that the rows show. A refresh builds the rows again only when
    /// the config has another list, so the focus and a half-typed item stay.
    shown: RefCell<Vec<String>>,
    commit: Box<dyn Fn(ConfigValue)>,
    /// The first item is a program, checked before a write, for this profile (`None` for
    /// `terminal.command`).
    program: Option<Option<String>>,
    /// Counts the program checks; a newer check or a refresh drops an older result.
    checks: Cell<u64>,
}

impl ListEditor {
    /// The editor of `option`, which writes with `commit`. The rows take their titles from
    /// [`ListLabels::of`] the option's key: `terminal.command` and `profiles.<name>.command`
    /// are commands, whose program is checked (with the profile's `PATH`).
    pub fn new(option: &ConfigOption, commit: impl Fn(ConfigValue) + 'static) -> Rc<Self> {
        let count = gtk::Label::builder().css_classes(["dim-label"]).build();
        // Plain text: a problem can name paths with `&` or `<`.
        let row = adw::ExpanderRow::builder()
            .title(option.title)
            .subtitle(&option.help)
            .use_markup(false)
            .build();
        let warning = gtk::Image::builder()
            .icon_name("dialog-warning-symbolic")
            .css_classes(["warning"])
            .build();
        warning.update_property(&[gtk::accessible::Property::Label("Problem")]);
        row.add_suffix(&count);
        let add = adw::ButtonRow::builder()
            .start_icon_name("list-add-symbolic")
            .build();
        row.add_row(&add);
        let editor = Rc::new(Self {
            row,
            key: option.key.clone(),
            default: option.default.clone(),
            help: RefCell::new(option.help.clone()),
            count,
            warning,
            add,
            labels: ListLabels::of(&option.key),
            items: RefCell::default(),
            shown: RefCell::default(),
            commit: Box::new(commit),
            program: program_of(&option.key),
            checks: Cell::default(),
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
        editor.show_problem();
        editor
    }

    /// Shows the list of the config, after a change of the config from outside the rows
    /// (the file, a write that failed), and the problem of the option in the banner.
    pub fn update(self: &Rc<Self>) {
        let items =
            with_ws(|ws| ws.config().option(&self.key)).map_or_else(Vec::new, |o| items_of(&o));
        if items != *self.shown.borrow() {
            self.show(&items);
        }
        self.show_problem();
    }

    /// Shows `help` while the option has no problem. The page of a profile changes the help
    /// when the profile sets or no longer sets the list.
    pub fn set_help(&self, help: &str) {
        self.help.replace(help.to_owned());
        self.show_problem();
    }

    /// The problem of the option that the config problem banner shows, if any, in place of
    /// the help: for example a command that ended right after it started.
    fn show_problem(&self) {
        let problem = with_ws(|ws| {
            ws.config_warnings_shown()
                .iter()
                .find(|w| w.key.as_deref() == Some(self.key.as_str()))
                .map(|w| w.message.clone())
        });
        // A prefix only while there is a problem: a hidden one still moves the title.
        match (&problem, self.warning.parent().is_some()) {
            (Some(_), false) => self.row.add_prefix(&self.warning),
            (None, true) => self.row.remove(&self.warning),
            _ => {}
        }
        self.warning.set_tooltip_text(problem.as_deref());
        self.row
            .set_subtitle(problem.as_deref().unwrap_or(self.help.borrow().as_str()));
    }

    fn show(self: &Rc<Self>, items: &[String]) {
        self.rebuild(items);
        self.set_shown(items.to_vec());
    }

    /// New rows for `items`.
    fn rebuild(self: &Rc<Self>, items: &[String]) {
        self.checks.set(self.checks.get() + 1);
        for item in self.items.take() {
            self.row.remove(&item.row);
        }
        for text in items {
            self.add_item(text);
        }
        self.number_items();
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
        let split_button = gtk::Button::builder()
            .label("Split into Arguments")
            .valign(gtk::Align::Center)
            .visible(false)
            .build();
        row.add_suffix(&split_button);
        row.add_suffix(&remove);
        split_button.connect_clicked(glib::clone!(
            #[weak(rename_to = editor)]
            self,
            #[weak]
            row,
            move |_| editor.split(&row)
        ));
        row.connect_apply(glib::clone!(
            #[weak(rename_to = editor)]
            self,
            move |row| editor.apply(row)
        ));
        // A change of the text clears the error; the next apply checks again.
        row.connect_changed(glib::clone!(
            #[weak(rename_to = editor)]
            self,
            move |row| editor.clear_error(row)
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
            error: None,
            split: None,
            split_button,
        });
        self.number_items();
        row
    }

    /// The program row typed as `zsh -l`: the words become the program and arguments, in
    /// front of the arguments that are there, and are written.
    fn split(self: &Rc<Self>, row: &adw::EntryRow) {
        let items: Vec<String> = {
            let items = self.items.borrow();
            let Some(words) = items
                .iter()
                .find(|i| i.row == *row)
                .and_then(|i| i.split.clone())
            else {
                return;
            };
            items
                .iter()
                .flat_map(|item| {
                    if item.row == *row {
                        words.clone()
                    } else {
                        vec![item.applied.clone()]
                    }
                })
                .collect()
        };
        self.rebuild(&items);
        let first = self.items.borrow().first().map(|item| item.row.clone());
        if let Some(first) = first {
            first.grab_focus();
        }
        self.commit_items();
    }

    fn apply(self: &Rc<Self>, row: &adw::EntryRow) {
        let text = row.text().trim().to_owned();
        if text.is_empty() {
            return self.remove(row);
        }
        if let Some(item) = self.items.borrow_mut().iter_mut().find(|i| i.row == *row) {
            item.applied = text;
        }
        self.commit_items();
    }

    fn remove(self: &Rc<Self>, row: &adw::EntryRow) {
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

    /// The titles say what an item is and where it is in the list (the order matters for a
    /// command), and why its program cannot start. The full title is also the tooltip of a
    /// row with an error: a long PATH does not fit. "Add" says what it adds.
    fn number_items(&self) {
        let items = self.items.borrow();
        self.add.set_title(&self.labels.add(items.len()));
        for (index, item) in items.iter().enumerate() {
            let title = item_title(&self.labels, index, item.error.as_deref());
            item.row.set_title(&title);
            item.row
                .set_tooltip_text(item.error.as_ref().map(|_| title.as_str()));
            item.split_button.set_visible(item.split.is_some());
            if let Some(words) = &item.split {
                item.split_button
                    .set_tooltip_text(Some(&split_tooltip(words)));
            }
            let invalid = if item.error.is_some() {
                item.row.add_css_class("error");
                gtk::AccessibleInvalidState::True
            } else {
                item.row.remove_css_class("error");
                gtk::AccessibleInvalidState::False
            };
            item.row
                .upcast_ref::<gtk::Widget>()
                .update_state(&[gtk::accessible::State::Invalid(invalid)]);
        }
    }

    /// Writes the applied items, unless the config has them already (an added item that is
    /// still empty changes nothing).
    fn commit_items(self: &Rc<Self>) {
        let applied: Vec<String> = self
            .items
            .borrow()
            .iter()
            .map(|i| i.applied.clone())
            .collect();
        let value = list_value(&applied, &self.default);
        let items = list_items(&value);
        if items == *self.shown.borrow() {
            return;
        }
        let program = items.first().filter(|_| self.program.is_some()).cloned();
        match program {
            Some(program) if self.shown.borrow().first() != Some(&program) => {
                self.check_then_commit(program, value);
            }
            _ => self.commit(items, value),
        }
    }

    fn commit(&self, items: Vec<String>, value: ConfigValue) {
        self.set_shown(items);
        (self.commit)(value);
    }

    /// Writes `value` when a new pane can start `program`, its first item; else the row of
    /// the program says why, and offers to split a program typed with its arguments. The
    /// check can wait for the file system and, in the Flatpak, for the host, so it runs on
    /// a worker thread.
    fn check_then_commit(self: &Rc<Self>, program: String, value: ConfigValue) {
        let check = self.checks.get() + 1;
        self.checks.set(check);
        let config = with_ws(|ws| ws.config().clone());
        let profile = self.program.clone().flatten();
        let editor = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let checked = program.clone();
            let found =
                gio::spawn_blocking(move || check_program(&config, profile.as_deref(), &checked))
                    .await;
            let Some(editor) = editor.upgrade().filter(|e| e.checks.get() == check) else {
                return;
            };
            match found {
                Ok((Err(error), split)) if !matches!(error, ProgramError::Unchecked(_)) => {
                    editor.set_error(&program, error.to_string(), split);
                }
                // Found, or the check itself failed: the banner reports a bad command.
                _ => editor.commit(list_items(&value), value),
            }
        });
    }

    /// Shows `error` on the row whose applied text is `program`, unless its text changed,
    /// with a button that splits it into `split` when that is a program and its arguments.
    fn set_error(&self, program: &str, error: String, split: Option<Vec<String>>) {
        let mut items = self.items.borrow_mut();
        let Some(item) = items.iter_mut().find(|i| i.applied.trim() == program) else {
            return;
        };
        if item.row.text().trim() != program {
            return;
        }
        item.error = Some(error);
        item.split = split;
        drop(items);
        self.number_items();
    }

    fn clear_error(&self, row: &adw::EntryRow) {
        let mut items = self.items.borrow_mut();
        let Some(item) = items
            .iter_mut()
            .find(|i| i.row == *row && i.error.is_some())
        else {
            return;
        };
        item.error = None;
        item.split = None;
        drop(items);
        self.number_items();
    }
}

/// Where a new pane of `profile` finds `program` (with that profile's `PATH`), and when it
/// is not found, the program and arguments in it when its first word is a program. Blocks
/// like [`Config::find_program`](kukka_core::Config::find_program).
fn check_program(
    config: &kukka_core::Config,
    profile: Option<&str>,
    program: &str,
) -> (Result<PathBuf, ProgramError>, Option<Vec<String>>) {
    let find = |program: &str| config.find_program(profile, program);
    let found = find(program);
    let split =
        split_command_line(program).filter(|words| found.is_err() && find(&words[0]).is_ok());
    (found, split)
}

/// The first item is a program for `terminal.command` (`Some(None)`) and for the command
/// of a profile (`Some(Some(name))`, also from a quoted key: `profiles."My Work".command`);
/// `None` for other lists.
fn program_of(key: &str) -> Option<Option<String>> {
    if COMMAND_OPTIONS.contains(&key) {
        return Some(None);
    }
    let (profile, field) = split_profile_key(key)?;
    (field == "command").then_some(Some(profile))
}

/// "Argument 2", or with why its program cannot start, "Path to command: the program
/// does not exist".
fn item_title(labels: &ListLabels, index: usize, error: Option<&str>) -> String {
    let title = labels.title(index);
    match error {
        Some(error) => format!("{title}: the program {error}"),
        None => title,
    }
}

/// What the split button does: "Use `zsh` as the program and `-l` as its argument".
fn split_tooltip(words: &[String]) -> String {
    let (program, arguments) = words.split_first().expect("two or more words");
    let quoted: Vec<String> = arguments.iter().map(|a| format!("`{a}`")).collect();
    let noun = if arguments.len() == 1 {
        "its argument"
    } else {
        "its arguments"
    };
    format!(
        "Use `{program}` as the program and {} as {noun}",
        quoted.join(", ")
    )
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
    fn a_title_says_what_the_item_is_and_why_its_program_cannot_start() {
        let command = ListLabels::COMMAND;

        assert_eq!(item_title(&command, 1, None), "Argument 1");
        assert_eq!(
            item_title(&command, 0, Some(&ProgramError::NotFound.to_string())),
            "Path to command: the program does not exist"
        );
        assert_eq!(
            item_title(&ListLabels::of("font.fallback"), 1, None),
            "Family 2"
        );
    }

    #[test]
    fn the_command_of_the_terminal_and_of_a_profile_start_with_a_program() {
        assert_eq!(program_of("terminal.command"), Some(None));
        assert_eq!(
            program_of("profiles.work.command"),
            Some(Some("work".to_owned()))
        );
        assert_eq!(
            program_of("profiles.\"My Work\".command"),
            Some(Some("My Work".to_owned()))
        );
        assert_eq!(
            program_of("profiles.\"Say \\\"hi\\\"\".command"),
            Some(Some("Say \"hi\"".to_owned())),
            "the key as the core writes it, with an escaped quote"
        );
        assert_eq!(program_of("font.fallback"), None);
        assert_eq!(program_of("profiles.work.cwd"), None);
    }

    /// The row of `profiles.<name>.command` checks with the `PATH` of that profile.
    #[cfg(unix)]
    #[test]
    fn the_command_of_a_profile_is_checked_with_the_path_of_the_profile() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("kukka-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let tool = dir.join("kukka-tool");
        std::fs::write(&tool, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = Config::from_toml(&format!(
            "[terminal]\nenv = {{ PATH = \"/no/such/dir\" }}\n\
             [profiles.\"My Work\"]\nenv = {{ PATH = \"{}\" }}\n",
            dir.display()
        ))
        .unwrap();
        let check = |key: &str, program: &str| {
            let profile = program_of(key).expect("a command");
            check_program(&config, profile.as_deref(), program)
        };

        assert_eq!(
            check("profiles.\"My Work\".command", "kukka-tool").0,
            Ok(tool.clone())
        );
        assert_eq!(
            check("terminal.command", "kukka-tool").0,
            Err(ProgramError::NotInPath("/no/such/dir".to_owned()))
        );
        let (found, split) = check("profiles.\"My Work\".command", "kukka-tool -l");
        assert!(found.is_err());
        assert_eq!(split, Some(items(&["kukka-tool", "-l"])));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_split_button_says_what_it_does() {
        assert_eq!(
            split_tooltip(&items(&["zsh", "-l"])),
            "Use `zsh` as the program and `-l` as its argument"
        );
        assert_eq!(
            split_tooltip(&items(&["zsh", "-l", "-i"])),
            "Use `zsh` as the program and `-l`, `-i` as its arguments"
        );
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
