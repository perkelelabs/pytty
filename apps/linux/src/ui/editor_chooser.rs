//! The `links.editor` and `links.editor_in_terminal` rows of the preferences window. The
//! editor is "System Default" (the empty value), one of the known editors that are
//! installed on the host (`kukka_core::editors`), or "Custom Command". The Command row shows
//! the command of the selection and takes a custom command, typed or chosen with the file
//! chooser. A custom command is written only when its program is found on the host; else
//! the row below it tells why. That row also shows why a command from the file cannot run.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::glib;
use kukka_core::Platform;
use kukka_core::config::ConfigValue;
use kukka_core::editors::{self, EditorChoice, ProgramState};

use super::app::with_ws;
use super::host;
use super::preferences::Prefs;

pub const EDITOR: &str = "links.editor";
pub const IN_TERMINAL: &str = "links.editor_in_terminal";
const SYSTEM_DEFAULT: &str = "System Default";
const CUSTOM: &str = "Custom Command";
const CHOOSE: &str = "Choose Program";

/// What a successful check of a command does.
enum Then {
    /// Only show that the command can run.
    Show,
    /// Write it, and `links.editor_in_terminal` when it is `Some`.
    Write { in_terminal: Option<bool> },
}

pub struct EditorChooser {
    /// "Editor": System Default, the installed editors, Custom Command.
    pub row: adw::ComboRow,
    /// The command of the selected editor, or a custom command.
    pub command: adw::EntryRow,
    /// Why the command cannot run; hidden when it can.
    pub problem: adw::ActionRow,
    /// "Editor runs in a tab".
    pub in_terminal: adw::SwitchRow,
    /// The installed editors: the items between System Default and Custom Command.
    choices: RefCell<Vec<EditorChoice>>,
    /// The values of the config that the rows show.
    shown: RefCell<Option<(String, bool)>>,
    /// True while the rows change to show the config: their signals write nothing.
    updating: Cell<bool>,
    /// The number of the last check of a command: the result of an earlier one is old.
    checks: Cell<u64>,
    prefs: Weak<Prefs>,
    me: Weak<Self>,
}

impl EditorChooser {
    pub fn new(prefs: Weak<Prefs>) -> Rc<Self> {
        let (editor, in_terminal) =
            with_ws(|ws| (ws.config().option(EDITOR), ws.config().option(IN_TERMINAL)));
        let (editor, in_terminal) = (
            editor.expect("the schema has links.editor"),
            in_terminal.expect("the schema has links.editor_in_terminal"),
        );
        // The selection is the subtitle: beside a long help text it would be cut.
        let row = adw::ComboRow::builder()
            .title(editor.title)
            .use_subtitle(true)
            .tooltip_text(&editor.help)
            .build();
        let command = adw::EntryRow::builder()
            .title("Command")
            .show_apply_button(true)
            .tooltip_text(&editor.help)
            .build();
        let browse = gtk::Button::builder()
            .icon_name("document-open-symbolic")
            .tooltip_text(CHOOSE)
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        browse.update_property(&[gtk::accessible::Property::Label(CHOOSE)]);
        command.add_suffix(&browse);
        let problem = adw::ActionRow::builder()
            .use_markup(false)
            .visible(false)
            .build();
        problem.add_css_class("error");
        problem.add_prefix(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
        let in_terminal = adw::SwitchRow::builder()
            .title(in_terminal.title)
            .subtitle(&in_terminal.help)
            .build();
        let chooser = Rc::new_cyclic(|me| Self {
            row,
            command,
            problem,
            in_terminal,
            choices: RefCell::default(),
            shown: RefCell::default(),
            updating: Cell::new(false),
            checks: Cell::new(0),
            prefs,
            me: me.clone(),
        });
        let me = Rc::downgrade(&chooser);
        chooser.row.connect_selected_notify(glib::clone!(
            #[strong]
            me,
            move |_| {
                if let Some(chooser) = me.upgrade() {
                    chooser.selected();
                }
            }
        ));
        chooser.command.connect_apply(glib::clone!(
            #[strong]
            me,
            move |_| {
                if let Some(chooser) = me.upgrade() {
                    chooser.apply();
                }
            }
        ));
        browse.connect_clicked(glib::clone!(
            #[strong]
            me,
            move |_| {
                if let Some(chooser) = me.upgrade() {
                    chooser.browse();
                }
            }
        ));
        chooser.in_terminal.connect_active_notify(move |row| {
            if let Some(chooser) = me.upgrade()
                && !chooser.updating.get()
            {
                chooser.write(IN_TERMINAL, ConfigValue::Bool(row.is_active()));
            }
        });
        chooser.set_choices(Vec::new());
        chooser.update();
        chooser.detect();
        chooser
    }

    /// Shows the config again when one of its two options changed.
    pub fn update(&self) {
        let current = with_ws(|ws| {
            let links = &ws.config().links;
            (links.editor.trim().to_owned(), links.editor_in_terminal)
        });
        if self.shown.borrow().as_ref() == Some(&current) {
            return;
        }
        self.shown.replace(Some(current.clone()));
        self.show(&current.0, current.1);
    }

    fn show(&self, editor: &str, in_terminal: bool) {
        let index = self.index_of(editor);
        self.updating.set(true);
        self.row.set_selected(index);
        self.set_command(editor);
        self.command.set_visible(index != 0);
        self.in_terminal.set_active(in_terminal);
        // The system's handler does not use it.
        self.in_terminal.set_sensitive(!editor.is_empty());
        self.updating.set(false);
        self.show_problem(None);
        if index == self.custom_index() {
            self.check(editor.to_owned(), Then::Show);
        } else {
            // A check that is still running is for another command.
            self.checks.set(self.checks.get() + 1);
        }
    }

    /// Puts `text` in the Command row. It is not an edit, so the row shows no apply button
    /// (the row marks a change only while it has the button).
    fn set_command(&self, text: &str) {
        self.command.set_show_apply_button(false);
        self.command.set_text(text);
        self.command.set_show_apply_button(true);
    }

    fn index_of(&self, editor: &str) -> u32 {
        if editor.is_empty() {
            return 0;
        }
        match self
            .choices
            .borrow()
            .iter()
            .position(|c| c.command == editor)
        {
            Some(i) => i as u32 + 1,
            None => self.custom_index(),
        }
    }

    fn custom_index(&self) -> u32 {
        self.choices.borrow().len() as u32 + 1
    }

    fn set_choices(&self, choices: Vec<EditorChoice>) {
        let names = choices.iter().map(|c| c.name);
        let labels: Vec<&str> = std::iter::once(SYSTEM_DEFAULT)
            .chain(names)
            .chain(std::iter::once(CUSTOM))
            .collect();
        let model = gtk::StringList::new(&labels);
        self.choices.replace(choices);
        self.updating.set(true);
        self.row.set_model(Some(&model));
        self.updating.set(false);
        let shown = self.shown.borrow().clone();
        if let Some((editor, in_terminal)) = shown {
            self.show(&editor, in_terminal);
        }
    }

    /// Finds the installed editors on the host.
    fn detect(&self) {
        let platform = Platform::current();
        let programs = editors::editor_programs(platform);
        let me = self.me.clone();
        glib::spawn_future_local(async move {
            let states = match host::program_states(&programs).await {
                Ok(states) => states,
                Err(err) => {
                    glib::g_warning!("kukka", "cannot look for editors: {err}");
                    return;
                }
            };
            let Some(chooser) = me.upgrade() else {
                return;
            };
            let found: HashMap<String, ProgramState> = programs.into_iter().zip(states).collect();
            chooser.set_choices(editors::installed_editors(platform, |program| {
                found.get(program).copied().unwrap_or(ProgramState::Missing)
            }));
        });
    }

    /// The user selected an item: write it, or for Custom Command start the edit.
    fn selected(&self) {
        if self.updating.get() {
            return;
        }
        let index = self.row.selected();
        if index == self.custom_index() {
            self.command.set_visible(true);
            self.command.grab_focus();
            return;
        }
        let choice = index
            .checked_sub(1)
            .and_then(|i| self.choices.borrow().get(i as usize).cloned());
        let (editor, in_terminal) = match choice {
            Some(choice) => (ConfigValue::Text(choice.command), choice.in_terminal),
            None => (ConfigValue::Unset, false),
        };
        self.write(EDITOR, editor);
        self.write(IN_TERMINAL, terminal_value(in_terminal));
    }

    /// Enter or the apply button in the Command row.
    fn apply(&self) {
        let text = self.command.text().trim().to_owned();
        if text.is_empty() {
            self.write(EDITOR, ConfigValue::Unset);
        } else {
            self.check(text, Then::Write { in_terminal: None });
        }
    }

    /// The file chooser: the program becomes the command, with the arguments of a known
    /// editor of the same name.
    fn browse(&self) {
        let dialog = gtk::FileDialog::builder()
            .title("Choose the Editor Program")
            .modal(true)
            .build();
        let parent = self.prefs.upgrade().map(|prefs| prefs.window.clone());
        let me = self.me.clone();
        glib::spawn_future_local(async move {
            let file = match dialog.open_future(parent.as_ref()).await {
                Ok(file) => file,
                Err(err) => {
                    if !err.matches(gtk::DialogError::Dismissed)
                        && let Some(chooser) = me.upgrade()
                    {
                        chooser.toast(&format!("Cannot choose a program: {err}"));
                    }
                    return;
                }
            };
            let path = host::host_path(&file).await;
            let Some(chooser) = me.upgrade() else {
                return;
            };
            let Some(path) = path else {
                chooser.toast("Cannot find the path of the program on this computer");
                return;
            };
            let path = path.to_string_lossy();
            let (command, in_terminal) =
                match editors::editor_for_program(Platform::current(), &path) {
                    Some(choice) => (choice.command, Some(choice.in_terminal)),
                    None => (editors::program_command(&path), None),
                };
            chooser.set_command(&command);
            chooser.command.set_visible(true);
            chooser.check(command, Then::Write { in_terminal });
        });
    }

    /// Looks for the program of `command` on the host, then does `then` or shows why the
    /// command cannot run.
    fn check(&self, command: String, then: Then) {
        let id = self.checks.get() + 1;
        self.checks.set(id);
        let program = match editors::command_program(&command) {
            Ok(Some(program)) => program,
            Ok(None) => return,
            Err(problem) => {
                self.show_problem(Some(&problem));
                return;
            }
        };
        let me = self.me.clone();
        glib::spawn_future_local(async move {
            let states = host::program_states(std::slice::from_ref(&program)).await;
            let Some(chooser) = me.upgrade() else {
                return;
            };
            if chooser.checks.get() != id {
                return;
            }
            let result = states
                .map_err(|err| format!("Cannot look for the program: {err}"))
                .and_then(|mut states| {
                    editors::check_command(&command, |_| {
                        states.pop().unwrap_or(ProgramState::Missing)
                    })
                });
            if let Err(problem) = result {
                chooser.show_problem(Some(&problem));
                return;
            }
            chooser.show_problem(None);
            if let Then::Write { in_terminal } = then {
                chooser.write(EDITOR, ConfigValue::Text(command));
                if let Some(in_terminal) = in_terminal {
                    chooser.write(IN_TERMINAL, terminal_value(in_terminal));
                }
            }
        });
    }

    fn show_problem(&self, problem: Option<&str>) {
        self.problem.set_title(problem.unwrap_or_default());
        self.problem.set_visible(problem.is_some());
        if problem.is_some() {
            self.command.add_css_class("error");
        } else {
            self.command.remove_css_class("error");
        }
    }

    fn write(&self, key: &str, value: ConfigValue) {
        if let Some(prefs) = self.prefs.upgrade() {
            prefs.set(key, value);
        }
    }

    fn toast(&self, message: &str) {
        if let Some(prefs) = self.prefs.upgrade() {
            prefs.toast(message);
        }
    }
}

/// The `links.editor_in_terminal` value: the default (off) is not written.
fn terminal_value(in_terminal: bool) -> ConfigValue {
    if in_terminal {
        ConfigValue::Bool(true)
    } else {
        ConfigValue::Unset
    }
}
