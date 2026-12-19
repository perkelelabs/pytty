//! The `links.editor` and `links.editor_in_terminal` rows of the preferences window. The
//! editor is "System Default" (the empty value), one of the known editors that are
//! installed on the host (`pytty_core::editors`), or "Custom Command". The Command row shows
//! the command of the selection and takes a custom command, typed or chosen with the file
//! chooser. A custom command is written only when its program is found on the host; else
//! the row below it tells why. That row also shows why a command from the file cannot run.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;
use pytty_core::Platform;
use pytty_core::config::ConfigValue;
use pytty_core::editors::{self, EditorChoice, ProgramState};

use super::app::with_ws;
use super::preferences::Prefs;
use super::program_chooser::{self, Known, ProgramChooser, Selected};

pub const EDITOR: &str = "links.editor";
pub const IN_TERMINAL: &str = "links.editor_in_terminal";
const SYSTEM_DEFAULT: &str = "System Default";

/// What a successful check of a command does.
enum Then {
    /// Only show that the command can run.
    Show,
    /// Write it, and `links.editor_in_terminal` when it is `Some`.
    Write { in_terminal: Option<bool> },
}

pub struct EditorChooser {
    /// "Editor" (System Default, the installed editors, Custom Command), and the command of the
    /// selected editor or a custom command.
    pub program: Rc<ProgramChooser>,
    /// Why the command cannot run; hidden when it can.
    pub problem: adw::ActionRow,
    /// "Editor runs in a tab".
    pub in_terminal: adw::SwitchRow,
    /// The installed editors.
    choices: RefCell<Vec<EditorChoice>>,
    /// The values of the config that the rows show.
    shown: RefCell<Option<(String, bool)>>,
    /// True while the switch changes to show the config: it writes nothing.
    updating: Cell<bool>,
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
        let program = ProgramChooser::new(editor.title, &editor.help, SYSTEM_DEFAULT, false);
        program.command.set_show_apply_button(true);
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
            program,
            problem,
            in_terminal,
            choices: RefCell::default(),
            shown: RefCell::default(),
            updating: Cell::new(false),
            prefs,
            me: me.clone(),
        });
        let me = Rc::downgrade(&chooser);
        chooser.program.connect_selected(glib::clone!(
            #[strong]
            me,
            move |selected| {
                if let Some(chooser) = me.upgrade() {
                    chooser.selected(selected);
                }
            }
        ));
        chooser.program.command.connect_apply(glib::clone!(
            #[strong]
            me,
            move |_| {
                if let Some(chooser) = me.upgrade() {
                    chooser.apply();
                }
            }
        ));
        chooser.program.browse.connect_clicked(glib::clone!(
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
        let program = &self.program;
        let item = program.item_of(editor);
        program.select(item);
        program.set_command(editor);
        program.command.set_visible(item != Selected::Nothing);
        self.updating.set(true);
        self.in_terminal.set_active(in_terminal);
        // The system's handler does not use it.
        self.in_terminal.set_sensitive(!editor.is_empty());
        self.updating.set(false);
        self.show_problem(None);
        if item == Selected::Custom {
            self.check(editor.to_owned(), Then::Show);
        } else {
            // A check that is still running is for another command.
            program.cancel_check();
        }
    }

    fn set_choices(&self, choices: Vec<EditorChoice>) {
        self.program.set_known(
            choices
                .iter()
                .map(|choice| Known {
                    name: choice.name,
                    command: choice.command.clone(),
                })
                .collect(),
        );
        self.choices.replace(choices);
        let shown = self.shown.borrow().clone();
        if let Some((editor, in_terminal)) = shown {
            self.show(&editor, in_terminal);
        }
    }

    /// Finds the installed editors on the host.
    fn detect(&self) {
        let platform = Platform::current();
        let me = self.me.clone();
        glib::spawn_future_local(async move {
            let found = program_chooser::find(editors::editor_programs(platform)).await;
            let (Some(found), Some(chooser)) = (found, me.upgrade()) else {
                return;
            };
            chooser.set_choices(editors::installed_editors(platform, |program| {
                found.get(program).copied().unwrap_or(ProgramState::Missing)
            }));
        });
    }

    /// The user selected an item: write it, or for Custom Command start the edit.
    fn selected(&self, selected: Selected) {
        let (editor, in_terminal) = match selected {
            Selected::Nothing => (ConfigValue::Unset, false),
            Selected::Known(index) => {
                let Some(choice) = self.choices.borrow().get(index).cloned() else {
                    return;
                };
                (ConfigValue::Text(choice.command), choice.in_terminal)
            }
            Selected::Choose | Selected::Custom => {
                self.program.command.set_visible(true);
                self.program.command.grab_focus();
                return;
            }
        };
        self.write(EDITOR, editor);
        self.write(IN_TERMINAL, terminal_value(in_terminal));
    }

    /// Enter or the apply button in the Command row.
    fn apply(&self) {
        let text = self.program.command.text().trim().to_owned();
        if text.is_empty() {
            self.write(EDITOR, ConfigValue::Unset);
        } else {
            self.check(text, Then::Write { in_terminal: None });
        }
    }

    /// The file chooser: the program becomes the command, with the arguments of a known
    /// editor of the same name.
    fn browse(&self) {
        let parent = self.prefs.upgrade().map(|prefs| prefs.window.clone());
        let me = self.me.clone();
        glib::spawn_future_local(async move {
            let chosen =
                program_chooser::choose("Choose the Editor Program", parent.as_ref()).await;
            let Some(chooser) = me.upgrade() else {
                return;
            };
            let path = match chosen {
                Ok(Some(path)) => path,
                Ok(None) => return,
                Err(message) => return chooser.toast(&message),
            };
            let (command, in_terminal) =
                match editors::editor_for_program(Platform::current(), &path) {
                    Some(choice) => (choice.command, Some(choice.in_terminal)),
                    None => (editors::program_command(&path), None),
                };
            chooser.program.set_command(&command);
            chooser.program.command.set_visible(true);
            chooser.check(command, Then::Write { in_terminal });
        });
    }

    /// Looks for the program of `command` on the host, then does `then` or shows why the
    /// command cannot run.
    fn check(&self, command: String, then: Then) {
        let program = self.program.clone();
        let me = self.me.clone();
        glib::spawn_future_local(async move {
            let result = program.check(&command, Duration::ZERO).await;
            let (Some(result), Some(chooser)) = (result, me.upgrade()) else {
                return;
            };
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
        let command = &self.program.command;
        if problem.is_some() {
            command.add_css_class("error");
        } else {
            command.remove_css_class("error");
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
