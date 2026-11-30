//! Rows of the preferences window that select a program of the host: a list of the known
//! programs that are installed, and a command, typed or chosen with the file chooser. The
//! check of a command looks for its program on the host. `links.editor` (`editor_chooser.rs`) and
//! the program of a rule of Open Links (`program_field.rs`) use them.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;
use kukka_core::editors::{self, ProgramState};

use super::host;

const CUSTOM: &str = "Custom Command";
const CHOOSE: &str = "Choose Program";
const CHOOSE_ITEM: &str = "Choose Program…";

/// The selected item of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selected {
    /// The first item: no command.
    Nothing,
    /// The known program with this index.
    Known(usize),
    /// "Choose Program…": it opens the file chooser.
    Choose,
    Custom,
}

/// A known program that is installed.
pub struct Known {
    pub name: &'static str,
    pub command: String,
}

pub struct ProgramChooser {
    /// The list: the first item, the known programs, and Custom Command.
    pub row: adw::ComboRow,
    /// The command.
    pub command: adw::EntryRow,
    /// The button of the command row that opens the file chooser.
    pub browse: gtk::Button,
    /// The label of the item for no command.
    nothing: &'static str,
    /// The list has the item "Choose Program…".
    choose: bool,
    known: RefCell<Vec<Known>>,
    /// True while the rows change to show a command: no edit of the user.
    updating: Cell<bool>,
    /// The number of the last check of a command: the result of an earlier one is old.
    checks: Cell<u64>,
}

impl ProgramChooser {
    /// `help` is the tooltip of the rows. `choose`: the list has the item "Choose Program…".
    pub fn new(title: &str, help: &str, nothing: &'static str, choose: bool) -> Rc<Self> {
        // The selection is the subtitle: beside a long help text it would be cut.
        let row = adw::ComboRow::builder()
            .title(title)
            .use_subtitle(true)
            .tooltip_text(help)
            .build();
        let command = adw::EntryRow::builder()
            .title("Command")
            .tooltip_text(help)
            .build();
        let browse = gtk::Button::builder()
            .icon_name("document-open-symbolic")
            .tooltip_text(CHOOSE)
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        browse.update_property(&[gtk::accessible::Property::Label(CHOOSE)]);
        command.add_suffix(&browse);
        let chooser = Rc::new(Self {
            row,
            command,
            browse,
            nothing,
            choose,
            known: RefCell::default(),
            updating: Cell::new(false),
            checks: Cell::new(0),
        });
        chooser.set_known(Vec::new());
        chooser
    }

    /// Calls `selected` when the user selects an item.
    pub fn connect_selected(self: &Rc<Self>, selected: impl Fn(Selected) + 'static) {
        let chooser = Rc::downgrade(self);
        self.row.connect_selected_notify(move |_| {
            if let Some(chooser) = chooser.upgrade()
                && !chooser.updating.get()
            {
                selected(chooser.selected());
            }
        });
    }

    /// Calls `edited` when the user edits the command.
    pub fn connect_edited(self: &Rc<Self>, edited: impl Fn() + 'static) {
        let chooser = Rc::downgrade(self);
        self.command.connect_changed(move |_| {
            if chooser.upgrade().is_some_and(|c| !c.updating.get()) {
                edited();
            }
        });
    }

    pub fn selected(&self) -> Selected {
        let index = self.row.selected() as usize;
        let known = self.known.borrow().len();
        match index {
            0 => Selected::Nothing,
            i if i <= known => Selected::Known(i - 1),
            i if i == known + 1 && self.choose => Selected::Choose,
            _ => Selected::Custom,
        }
    }

    pub fn select(&self, selected: Selected) {
        let known = self.known.borrow().len();
        let index = match selected {
            Selected::Nothing => 0,
            Selected::Known(i) => i + 1,
            Selected::Choose => known + 1,
            Selected::Custom => known + 1 + usize::from(self.choose),
        };
        self.updating.set(true);
        self.row.set_selected(index as u32);
        self.updating.set(false);
    }

    /// The item for `command`.
    pub fn item_of(&self, command: &str) -> Selected {
        if command.is_empty() {
            return Selected::Nothing;
        }
        let known = self.known.borrow();
        known
            .iter()
            .position(|known| known.command == command)
            .map_or(Selected::Custom, Selected::Known)
    }

    /// The command of the known program `index`.
    pub fn known_command(&self, index: usize) -> Option<String> {
        Some(self.known.borrow().get(index)?.command.clone())
    }

    /// Replaces the known programs of the list. The caller selects an item after that.
    pub fn set_known(&self, known: Vec<Known>) {
        let labels: Vec<&str> = std::iter::once(self.nothing)
            .chain(known.iter().map(|known| known.name))
            .chain(self.choose.then_some(CHOOSE_ITEM))
            .chain(std::iter::once(CUSTOM))
            .collect();
        let model = gtk::StringList::new(&labels);
        self.known.replace(known);
        self.updating.set(true);
        self.row.set_model(Some(&model));
        self.updating.set(false);
    }

    /// Puts `text` in the command row. It is not an edit, so the row shows no apply button
    /// (the row marks a change only while it has the button).
    pub fn set_command(&self, text: &str) {
        let apply = self.command.shows_apply_button();
        self.updating.set(true);
        self.command.set_show_apply_button(false);
        self.command.set_text(text);
        self.command.set_show_apply_button(apply);
        self.updating.set(false);
    }

    /// Drops the result of a check that runs: it is for another command.
    pub fn cancel_check(&self) {
        self.checks.set(self.checks.get() + 1);
    }

    /// Looks for the program of `command` on the host after `delay`: why the command cannot run.
    /// `None` when a later check started or [`Self::cancel_check`] came before the result.
    pub async fn check(&self, command: &str, delay: Duration) -> Option<Result<(), String>> {
        self.cancel_check();
        let id = self.checks.get();
        if !delay.is_zero() {
            glib::timeout_future(delay).await;
        }
        if self.checks.get() != id {
            return None;
        }
        let states = match editors::command_program(command) {
            Ok(Some(program)) => host::program_states(&[program]).await,
            _ => Ok(Vec::new()),
        };
        (self.checks.get() == id).then(|| {
            let mut states = states.map_err(|err| format!("Cannot look for the program: {err}"))?;
            editors::check_command(command, |_| states.pop().unwrap_or(ProgramState::Missing))
        })
    }
}

/// The states of `programs` on the host.
pub async fn find(programs: Vec<String>) -> Option<HashMap<String, ProgramState>> {
    match host::program_states(&programs).await {
        Ok(states) => Some(programs.into_iter().zip(states).collect()),
        Err(err) => {
            glib::g_warning!("kukka", "cannot look for programs: {err}");
            None
        }
    }
}

/// The path on the host of the program that the user chooses in a file chooser, `None` when the
/// user cancels. An error is a message for the user.
pub async fn choose(title: &str, parent: Option<&adw::Window>) -> Result<Option<String>, String> {
    let dialog = gtk::FileDialog::builder().title(title).modal(true).build();
    let file = match dialog.open_future(parent).await {
        Ok(file) => file,
        Err(err) if err.matches(gtk::DialogError::Dismissed) => return Ok(None),
        Err(err) => return Err(format!("Cannot choose a program: {err}")),
    };
    match host::host_path(&file).await {
        Some(path) => Ok(Some(path.to_string_lossy().into_owned())),
        None => Err("Cannot find the path of the program on this computer".to_owned()),
    }
}
