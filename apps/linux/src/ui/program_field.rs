//! The program of a rule in its form on the Open Links page (`entry_editor.rs`): the known
//! programs for the kind of link that are installed on the host (`pytty_core::link_programs`), a
//! program from the file chooser, or a custom command. The value of the field is the command.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;
use pytty_core::Platform;
use pytty_core::config::{EntryField, LinkKind};
use pytty_core::editors::ProgramState;
use pytty_core::link_programs::{self, ProgramChoice};

use super::entry_editor::help_button;
use super::preferences::Prefs;
use super::program_chooser::{self, Known, ProgramChooser, Selected};

const NOTHING: &str = "Select a Program";
/// A check waits for a pause of the typing.
const CHECK_DELAY: Duration = Duration::from_millis(150);

/// The states of the known programs on the host, shared by the fields of a page.
pub type Found = Rc<RefCell<HashMap<String, ProgramState>>>;

/// Looks for the known programs of each kind of link.
pub async fn find() -> Option<HashMap<String, ProgramState>> {
    let platform = Platform::current();
    let programs = LinkKind::ALL
        .into_iter()
        .flat_map(|kind| link_programs::programs_to_find(platform, kind))
        .collect();
    program_chooser::find(programs).await
}

/// What happened in the field.
pub enum Change {
    /// The user changed the command.
    Edited,
    /// The user chose a known program, which also says where it runs.
    Chosen(ProgramChoice),
    /// The result of [`ProgramField::check`] is there.
    Checked,
}

pub struct ProgramField {
    chooser: Rc<ProgramChooser>,
    found: Found,
    /// The kind of link that the list is for; `None` before the first [`Self::set_kind`].
    kind: Cell<Option<LinkKind>>,
    choices: RefCell<Vec<ProgramChoice>>,
    /// The item to select again after "Choose Program…".
    selected: Cell<Selected>,
    /// The form shows the field.
    visible: Cell<bool>,
    /// The command of the last check, and its result (`None` while it runs).
    checked: RefCell<(String, Option<Result<(), String>>)>,
    changed: OnceCell<Box<dyn Fn(Change)>>,
    prefs: Weak<Prefs>,
    me: Weak<Self>,
}

impl ProgramField {
    pub fn new(
        field: &EntryField,
        command: Option<&str>,
        found: Found,
        prefs: Weak<Prefs>,
    ) -> Rc<Self> {
        let chooser = ProgramChooser::new(field.title, field.help, NOTHING, true);
        chooser.set_command(command.unwrap_or_default());
        chooser.command.add_suffix(&help_button(field.help));
        let program = Rc::new_cyclic(|me| Self {
            chooser,
            found,
            kind: Cell::new(None),
            choices: RefCell::default(),
            selected: Cell::new(Selected::Nothing),
            visible: Cell::new(false),
            checked: RefCell::default(),
            changed: OnceCell::new(),
            prefs,
            me: me.clone(),
        });
        let me = Rc::downgrade(&program);
        program.chooser.connect_selected(glib::clone!(
            #[strong]
            me,
            move |selected| {
                if let Some(program) = me.upgrade() {
                    program.user_selected(selected);
                }
            }
        ));
        program.chooser.connect_edited(glib::clone!(
            #[strong]
            me,
            move || {
                if let Some(program) = me.upgrade() {
                    program.emit(Change::Edited);
                }
            }
        ));
        program.chooser.browse.connect_clicked(move |_| {
            if let Some(program) = me.upgrade() {
                program.browse();
            }
        });
        program
    }

    pub fn connect_changed(&self, changed: impl Fn(Change) + 'static) {
        let connected = self.changed.set(Box::new(changed));
        debug_assert!(connected.is_ok(), "one form has the field");
    }

    fn emit(&self, change: Change) {
        if let Some(changed) = self.changed.get() {
            changed(change);
        }
    }

    /// The rows, in order.
    pub fn rows(&self) -> [gtk::Widget; 2] {
        let chooser = &self.chooser;
        [
            chooser.row.clone().upcast(),
            chooser.command.clone().upcast(),
        ]
    }

    pub fn command(&self) -> String {
        self.chooser.command.text().trim().to_owned()
    }

    pub fn set_visible(&self, visible: bool) {
        self.visible.set(visible);
        self.show_rows();
    }

    fn show_rows(&self) {
        let visible = self.visible.get();
        let custom = self.selected.get() == Selected::Custom;
        self.chooser.row.set_visible(visible);
        self.chooser.command.set_visible(visible && custom);
    }

    /// Offers the programs for links of `kind`. The command stays as it is.
    pub fn set_kind(&self, kind: LinkKind) {
        if self.kind.replace(Some(kind)) != Some(kind) {
            self.update_choices();
        }
    }

    /// Makes the list again, after a change of the kind or of the programs that were found.
    pub fn update_choices(&self) {
        let Some(kind) = self.kind.get() else {
            return;
        };
        let found = self.found.borrow();
        let choices = link_programs::installed_programs(Platform::current(), kind, |program| {
            found.get(program).copied().unwrap_or(ProgramState::Missing)
        });
        self.chooser.set_known(
            choices
                .iter()
                .map(|choice| Known {
                    name: choice.name,
                    command: choice.command.clone(),
                })
                .collect(),
        );
        self.choices.replace(choices);
        self.select(match self.chooser.item_of(&self.command()) {
            // The user selected Custom Command and typed no command yet.
            Selected::Nothing if self.selected.get() == Selected::Custom => Selected::Custom,
            item => item,
        });
    }

    fn select(&self, item: Selected) {
        self.selected.set(item);
        self.chooser.select(item);
        self.show_rows();
    }

    /// Puts `command` in the rows.
    fn show(&self, command: &str) {
        self.chooser.set_command(command);
        self.select(self.chooser.item_of(command));
    }

    /// The user selected an item of the list.
    fn user_selected(&self, selected: Selected) {
        match selected {
            Selected::Nothing => {
                self.show("");
                self.emit(Change::Edited);
            }
            Selected::Known(index) => {
                let choice = self.choices.borrow().get(index).cloned();
                if let Some(choice) = choice {
                    self.choose(choice);
                }
            }
            Selected::Choose => {
                // After the drop-down's own selection handling.
                let me = self.me.clone();
                glib::idle_add_local_once(move || {
                    if let Some(program) = me.upgrade() {
                        program.select(program.selected.get());
                        program.browse();
                    }
                });
            }
            // It starts with the command of the program that was selected.
            Selected::Custom => {
                self.select(Selected::Custom);
                self.chooser.command.grab_focus();
                self.emit(Change::Edited);
            }
        }
    }

    fn choose(&self, choice: ProgramChoice) {
        self.show(&choice.command);
        self.emit(Change::Chosen(choice));
    }

    /// The file chooser: the program becomes the command, with the arguments of a known program
    /// of the same name.
    fn browse(&self) {
        let parent = self.prefs.upgrade().map(|prefs| prefs.window.clone());
        let me = self.me.clone();
        glib::spawn_future_local(async move {
            let chosen = program_chooser::choose("Choose the Program", parent.as_ref()).await;
            let Some(program) = me.upgrade() else {
                return;
            };
            let path = match chosen {
                Ok(Some(path)) => path,
                Ok(None) => return,
                Err(message) => {
                    if let Some(prefs) = program.prefs.upgrade() {
                        prefs.toast(&message);
                    }
                    return;
                }
            };
            let platform = Platform::current();
            let kind = program.kind.get().unwrap_or_default();
            match link_programs::program_for_path(platform, kind, &path) {
                Some(choice) => program.choose(choice),
                None => {
                    program.show(&link_programs::chosen_command(platform, &path));
                    program.emit(Change::Edited);
                }
            }
        });
    }

    /// Why `command` cannot run. `None`: not known yet, and [`Change::Checked`] follows.
    pub fn check(&self, command: &str) -> Option<Result<(), String>> {
        if self.checked.borrow().0 == command {
            return self.checked.borrow().1.clone();
        }
        self.checked.replace((command.to_owned(), None));
        let (me, chooser, command) = (self.me.clone(), self.chooser.clone(), command.to_owned());
        glib::spawn_future_local(async move {
            let result = chooser.check(&command, CHECK_DELAY).await;
            if let (Some(result), Some(program)) = (result, me.upgrade()) {
                program.checked.replace((command, Some(result)));
                program.emit(Change::Checked);
            }
        });
        None
    }

    /// The next [`Self::check`] looks again for the program.
    pub fn forget_check(&self) {
        self.chooser.cancel_check();
        self.checked.take();
    }

    /// Marks the row that the user corrects.
    pub fn set_wrong(&self, wrong: bool) {
        let custom = self.selected.get() == Selected::Custom;
        let [row, command] = self.rows();
        for (row, wrong) in [(row, wrong && !custom), (command, wrong && custom)] {
            if wrong {
                row.add_css_class("error");
            } else {
                row.remove_css_class("error");
            }
        }
    }
}
