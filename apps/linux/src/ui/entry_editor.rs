//! The editors of the triggers, the link rules and the rules of Open Links (a page each): one
//! expander row for each entry of the list, with a row for each field of
//! `EntryKind::fields`, a Save row, and buttons that move or remove the entry. "Add" opens an
//! empty entry that is written when it is saved. One module serves all lists, because the
//! core describes the fields (`EntryField`) and checks and writes the entries
//! (`Config::check_entry`, `Workspace::add_entry`, `set_entry`, `delete_entry`,
//! `move_entry`). The form shows what is wrong with a draft as the core finds it; Save is off
//! until the entry has no problem and differs from the saved one. The core does not look for the
//! program of a rule, because it is on the host: the Program field does (`program_field.rs`).

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::glib;
use pytty_core::config::{
    EntryField, EntryFieldKind, EntryKind, EntryValues, FieldProblem, LinkKind, LinkOpener,
    OpenPlace,
};
use pytty_core::link_programs::ProgramChoice;

use super::app::with_ws;
use super::preferences::{Prefs, widen_combo_row};
use super::program_field::{self, Change, Found, ProgramField};

/// A help text of more characters has a button in place of a subtitle: a subtitle of this
/// length leaves no space for the selection of a combo row.
const LONG_HELP: usize = 100;

/// The widgets of one field.
enum FieldWidget {
    Entry(adw::EntryRow),
    /// The values of the items: a choice (`Some(id)`), or a profile (`None`: all).
    Combo(adw::ComboRow, Vec<Option<String>>),
    Switch(adw::SwitchRow),
    Program(Rc<ProgramField>),
}

impl FieldWidget {
    fn rows(&self) -> Vec<gtk::Widget> {
        match self {
            Self::Entry(row) => vec![row.clone().upcast()],
            Self::Combo(row, _) => vec![row.clone().upcast()],
            Self::Switch(row) => vec![row.clone().upcast()],
            Self::Program(program) => program.rows().into(),
        }
    }

    fn set_visible(&self, visible: bool) {
        match self {
            Self::Program(program) => program.set_visible(visible),
            _ => self.rows().iter().for_each(|row| row.set_visible(visible)),
        }
    }

    fn set_wrong(&self, wrong: bool) {
        if let Self::Program(program) = self {
            return program.set_wrong(wrong);
        }
        for row in self.rows() {
            if wrong {
                row.add_css_class("error");
            } else {
                row.remove_css_class("error");
            }
        }
    }
}

/// One entry of the list, or a draft that is not written yet.
struct Item {
    editor: Weak<EntryEditor>,
    /// The index in the list; `None` for a draft.
    index: Cell<Option<usize>>,
    /// What the file has (the empty entry for a draft).
    saved: RefCell<EntryValues>,
    row: adw::ExpanderRow,
    fields: Vec<(&'static EntryField, FieldWidget)>,
    problem: adw::ActionRow,
    save: adw::ButtonRow,
    up: gtk::Button,
    down: gtk::Button,
    /// The user changed a field: from then on the form of a draft shows problems.
    touched: Cell<bool>,
}

pub struct EntryEditor {
    pub group: adw::PreferencesGroup,
    kind: EntryKind,
    /// The row that adds a draft.
    pub add: adw::ButtonRow,
    empty: adw::ActionRow,
    items: RefCell<Vec<Rc<Item>>>,
    /// What the rows show: the entries and the profile names.
    shown: RefCell<(Vec<EntryValues>, Vec<String>)>,
    /// The index that the next rebuild expands (and no other).
    expand: Cell<Option<usize>>,
    /// The rows are in the group.
    built: Cell<bool>,
    /// For the Program fields.
    found: Found,
    prefs: Weak<Prefs>,
}

fn button(icon: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tooltip)
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    button.update_property(&[gtk::accessible::Property::Label(tooltip)]);
    button
}

/// The button that shows `help`, in a row that has no place for the text.
pub fn help_button(help: &str) -> gtk::MenuButton {
    let label = gtk::Label::builder()
        .label(help)
        .wrap(true)
        .max_width_chars(45)
        .xalign(0.0)
        .build();
    let button = gtk::MenuButton::builder()
        .icon_name("help-about-symbolic")
        .tooltip_text("Help")
        .popover(&gtk::Popover::builder().child(&label).build())
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    button.update_property(&[gtk::accessible::Property::Label("Help")]);
    button
}

/// The state of the config that the rows show.
fn snapshot(kind: EntryKind) -> (Vec<EntryValues>, Vec<String>) {
    with_ws(|ws| {
        let config = ws.config();
        (
            config.entries(kind),
            config.profiles.keys().cloned().collect(),
        )
    })
}

impl EntryEditor {
    pub fn new(kind: EntryKind, prefs: Weak<Prefs>) -> Rc<Self> {
        let group = adw::PreferencesGroup::builder()
            .title(kind.title())
            .description(kind.description())
            .build();
        let add = adw::ButtonRow::builder()
            .title(kind.add_label())
            .start_icon_name("list-add-symbolic")
            .build();
        let empty = adw::ActionRow::builder()
            .title(kind.empty_text())
            .css_classes(["dim-label"])
            .build();
        let editor = Rc::new(Self {
            group,
            kind,
            add,
            empty,
            items: RefCell::default(),
            shown: RefCell::default(),
            expand: Cell::new(None),
            built: Cell::new(false),
            found: Found::default(),
            prefs,
        });
        if kind
            .fields()
            .iter()
            .any(|f| f.kind == EntryFieldKind::Program)
        {
            editor.find_programs();
        }
        editor.add.connect_activated(glib::clone!(
            #[weak]
            editor,
            move |_| editor.add_draft()
        ));
        editor.rebuild(&[]);
        editor
    }

    /// Finds the programs that the Program fields offer.
    fn find_programs(self: &Rc<Self>) {
        let editor = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let found = program_field::find().await;
            let (Some(found), Some(editor)) = (found, editor.upgrade()) else {
                return;
            };
            editor.found.replace(found);
            for item in editor.items.borrow().iter() {
                item.programs().for_each(|(_, p)| p.update_choices());
            }
        });
    }

    /// The page of the list (Triggers, Link Rules, Open Links).
    pub fn page(self: &Rc<Self>) -> adw::PreferencesPage {
        let page = adw::PreferencesPage::new();
        page.add(&self.group);
        page
    }

    /// Shows the entries of the config when they changed outside the rows. A draft stays.
    pub fn update(self: &Rc<Self>) {
        let now = snapshot(self.kind);
        if now == *self.shown.borrow() {
            return;
        }
        let expanded: Vec<usize> = self
            .items
            .borrow()
            .iter()
            .filter(|item| item.row.is_expanded())
            .filter_map(|item| item.index.get())
            .collect();
        self.rebuild(&expanded);
    }

    /// Makes the rows of the saved entries again, then the drafts, "Add" last.
    fn rebuild(self: &Rc<Self>, expanded: &[usize]) {
        let (entries, profiles) = snapshot(self.kind);
        let old = self.items.take();
        if self.built.replace(true) {
            self.group.remove(&self.empty);
            self.group.remove(&self.add);
            for item in &old {
                self.group.remove(&item.row);
            }
        }
        let only = self.expand.take();
        let count = entries.len();
        let mut items: Vec<Rc<Item>> = entries
            .iter()
            .enumerate()
            .map(|(index, values)| {
                let item = Item::new(self, Some(index), values, &profiles);
                let open = match only {
                    Some(only) => only == index,
                    None => expanded.contains(&index),
                };
                item.row.set_expanded(open);
                item.up.set_sensitive(index > 0);
                item.down.set_sensitive(index + 1 < count);
                item
            })
            .collect();
        items.extend(old.into_iter().filter(|item| item.index.get().is_none()));
        self.empty.set_visible(items.is_empty());
        self.group.add(&self.empty);
        for item in &items {
            self.group.add(&item.row);
        }
        self.group.add(&self.add);
        self.items.replace(items);
        self.shown.replace((entries, profiles));
    }

    fn add_draft(self: &Rc<Self>) {
        let profiles = self.shown.borrow().1.clone();
        for other in self.items.borrow().iter() {
            other.row.set_expanded(false);
        }
        let item = Item::new(self, None, &self.kind.empty_values(), &profiles);
        item.row.set_expanded(true);
        self.empty.set_visible(false);
        self.group.remove(&self.add);
        self.group.add(&item.row);
        self.group.add(&self.add);
        self.items.borrow_mut().push(item.clone());
        item.row.grab_focus();
    }

    /// Removes the row of a draft.
    fn discard(&self, item: &Rc<Item>) {
        self.group.remove(&item.row);
        self.items.borrow_mut().retain(|i| !Rc::ptr_eq(i, item));
        self.empty.set_visible(self.items.borrow().is_empty());
    }

    /// An edit of the config through the preferences window (a problem shows as a toast).
    fn edit(
        &self,
        edit: impl FnOnce(&mut pytty_core::Workspace) -> Result<(), pytty_core::ConfigError>,
    ) -> bool {
        self.prefs
            .upgrade()
            .is_some_and(|prefs| prefs.edit_config(edit))
    }
}

/// What field `key` has in `values`, or its default.
fn value_of<'a>(kind: EntryKind, values: &'a EntryValues, key: &str) -> Option<&'a str> {
    let fields = kind.fields();
    let at = fields.iter().position(|f| f.key == key)?;
    Some(values[at].as_deref().unwrap_or(fields[at].default))
}

/// Whether `field` shows with `values`: the field that `only_when` names has one of its
/// values, or its default.
fn is_shown(kind: EntryKind, field: &EntryField, values: &EntryValues) -> bool {
    field.only_when.is_none_or(|(key, wanted)| {
        value_of(kind, values, key).is_none_or(|current| wanted.contains(&current))
    })
}

impl Item {
    fn new(
        editor: &Rc<EntryEditor>,
        index: Option<usize>,
        values: &EntryValues,
        profiles: &[String],
    ) -> Rc<Self> {
        let kind = editor.kind;
        let row = adw::ExpanderRow::builder().use_markup(false).build();
        let up = button("go-up-symbolic", "Move Up");
        let down = button("go-down-symbolic", "Move Down");
        let remove = button("user-trash-symbolic", &format!("Remove {}", kind.noun()));
        // A suffix goes before the one that was added before it.
        for b in [&remove, &down, &up] {
            row.add_suffix(b);
        }
        up.set_visible(index.is_some());
        down.set_visible(index.is_some());
        let fields: Vec<(&'static EntryField, FieldWidget)> = kind
            .fields()
            .iter()
            .zip(values)
            .map(|(field, value)| {
                let widget = field_widget(editor, field, value.as_deref(), profiles);
                for part in widget.rows() {
                    row.add_row(&part);
                }
                (field, widget)
            })
            .collect();
        let problem = adw::ActionRow::builder()
            .css_classes(["error"])
            .subtitle_lines(0)
            .use_markup(false)
            .visible(false)
            .build();
        problem.add_prefix(&gtk::Image::from_icon_name("dialog-error-symbolic"));
        row.add_row(&problem);
        let save = adw::ButtonRow::builder()
            .title("Save")
            .css_classes(["suggested-action"])
            .build();
        row.add_row(&save);
        let item = Rc::new(Self {
            editor: Rc::downgrade(editor),
            index: Cell::new(index),
            saved: RefCell::new(if index.is_some() {
                values.clone()
            } else {
                kind.empty_values()
            }),
            row,
            fields,
            problem,
            save,
            up,
            down,
            touched: Cell::new(false),
        });
        item.refresh();
        for (_, widget) in &item.fields {
            let weak = Rc::downgrade(&item);
            let changed = move || {
                if let Some(item) = weak.upgrade() {
                    item.touched.set(true);
                    item.refresh();
                }
            };
            match widget {
                FieldWidget::Entry(row) => {
                    row.connect_changed(move |_| changed());
                }
                FieldWidget::Combo(row, _) => {
                    row.connect_selected_notify(move |_| changed());
                }
                FieldWidget::Switch(row) => {
                    row.connect_active_notify(move |_| changed());
                }
                FieldWidget::Program(program) => {
                    let weak = Rc::downgrade(&item);
                    program.connect_changed(move |change| {
                        let Some(item) = weak.upgrade() else {
                            return;
                        };
                        match change {
                            Change::Checked => return item.refresh(),
                            Change::Chosen(choice) => item.set_opener(&choice),
                            Change::Edited => {}
                        }
                        changed();
                    });
                }
            }
        }
        // An open entry says if its program is there.
        item.row.connect_expanded_notify(glib::clone!(
            #[weak]
            item,
            move |_| {
                item.programs().for_each(|(_, p)| p.forget_check());
                item.refresh();
            }
        ));
        item.save.connect_activated(glib::clone!(
            #[weak]
            item,
            move |_| item.save()
        ));
        item.up.connect_clicked(glib::clone!(
            #[weak]
            item,
            move |_| item.move_by(-1)
        ));
        item.down.connect_clicked(glib::clone!(
            #[weak]
            item,
            move |_| item.move_by(1)
        ));
        remove.connect_clicked(glib::clone!(
            #[weak]
            item,
            move |_| item.ask_remove()
        ));
        item
    }

    /// The values that the fields show; a field that is hidden has none.
    fn values(&self) -> EntryValues {
        let kind = self.kind();
        let mut values: EntryValues = self
            .fields
            .iter()
            .map(|(field, widget)| match widget {
                FieldWidget::Entry(row) => {
                    let text = row.text().to_string();
                    let text = match field.kind {
                        // A space can matter in a regular expression or in typed text.
                        EntryFieldKind::Regex => text,
                        EntryFieldKind::Text if field.key == "text" => text,
                        _ => text.trim().to_owned(),
                    };
                    (!text.is_empty()).then_some(text)
                }
                FieldWidget::Combo(row, options) => options
                    .get(row.selected() as usize)
                    .cloned()
                    .flatten()
                    .filter(|value| value != field.default),
                FieldWidget::Switch(row) => row.is_active().then(|| "true".to_owned()),
                FieldWidget::Program(program) => {
                    Some(program.command()).filter(|command| !command.is_empty())
                }
            })
            .collect();
        for (i, (field, _)) in self.fields.iter().enumerate() {
            if !is_shown(kind, field, &values) {
                values[i] = None;
            }
        }
        values
    }

    fn kind(&self) -> EntryKind {
        self.editor
            .upgrade()
            .map_or(EntryKind::Trigger, |editor| editor.kind)
    }

    /// The Program fields, with their place in the values.
    fn programs(&self) -> impl Iterator<Item = (usize, &Rc<ProgramField>)> {
        self.fields
            .iter()
            .enumerate()
            .filter_map(|(i, (_, widget))| match widget {
                FieldWidget::Program(program) => Some((i, program)),
                _ => None,
            })
    }

    /// Selects what `choice` runs in. A program of the terminal stays in a tab or split pane.
    fn set_opener(&self, choice: &ProgramChoice) {
        let Some((row, options)) = self.fields.iter().find_map(|(field, widget)| match widget {
            FieldWidget::Combo(row, options) if field.key == "open" => Some((row, options)),
            _ => None,
        }) else {
            return;
        };
        let at = |opener: &str| options.iter().position(|o| o.as_deref() == Some(opener));
        let keep_in_tab_or_split = [
            LinkOpener::Tab,
            LinkOpener::SplitRight,
            LinkOpener::SplitDown,
        ]
        .iter()
        .any(|opener| at(opener.as_str()) == Some(row.selected() as usize));
        if choice.place == OpenPlace::Window && keep_in_tab_or_split {
            return;
        }
        if let Some(index) = at(choice.open()) {
            row.set_selected(index as u32);
        }
    }

    /// Shows what the fields say: the title, the fields that matter, the problem, and whether
    /// Save works.
    fn refresh(&self) {
        let kind = self.kind();
        let values = self.values();
        let (title, subtitle, mut problems) = with_ws(|ws| {
            let config = ws.config();
            let (title, subtitle) = config.entry_summary(kind, &values);
            (title, subtitle, config.check_entry(kind, &values))
        });
        self.row.set_title(&title);
        self.row.set_subtitle(&subtitle);
        // A new entry has no problem before the first edit.
        let show = self.touched.get() || self.index.get().is_some();
        let mut checking = false;
        for (i, program) in self.programs() {
            let link_kind = value_of(kind, &values, "kind").and_then(LinkKind::from_value);
            program.set_kind(link_kind.unwrap_or_default());
            let key = kind.fields()[i].key;
            let Some(command) = &values[i] else { continue };
            if !self.row.is_expanded() || problems.iter().any(|p| p.field == key) {
                continue;
            }
            match program.check(command) {
                None => checking = true,
                Some(Ok(())) => {}
                Some(Err(message)) => {
                    problems.push(FieldProblem {
                        field: key,
                        message,
                    });
                }
            }
        }
        for (field, widget) in &self.fields {
            widget.set_visible(is_shown(kind, field, &values));
            widget.set_wrong(show && problems.iter().any(|p| p.field == field.key));
        }
        let shown = problems.first().filter(|_| show);
        self.problem
            .set_title(shown.map_or("", |p| p.message.as_str()));
        self.problem
            .set_subtitle(&shown.map_or_else(String::new, |p| field_title(kind, p.field)));
        self.problem.set_visible(shown.is_some());
        self.save
            .set_sensitive(problems.is_empty() && !checking && values != *self.saved.borrow());
    }

    /// Writes the entry: a draft is added at the end of the list.
    fn save(self: &Rc<Self>) {
        let (Some(editor), values, kind) = (self.editor.upgrade(), self.values(), self.kind())
        else {
            return;
        };
        // The core does not look for the program of a rule.
        if !self.save.is_sensitive() {
            return;
        }
        let written = match self.index.get() {
            Some(index) => {
                editor.expand.set(Some(index));
                editor.edit(|ws| ws.set_entry(kind, index, &values))
            }
            None => {
                let next = editor.shown.borrow().0.len();
                editor.expand.set(Some(next));
                let written = editor.edit(|ws| ws.add_entry(kind, &values));
                if written {
                    editor.discard(self);
                }
                written
            }
        };
        if written {
            self.saved.replace(values);
            self.touched.set(false);
            self.refresh();
        } else {
            editor.expand.set(None);
        }
    }

    /// Moves the entry one place up (`-1`) or down (`1`).
    fn move_by(&self, step: isize) {
        let (Some(editor), Some(index)) = (self.editor.upgrade(), self.index.get()) else {
            return;
        };
        let Some(to) = index.checked_add_signed(step) else {
            return;
        };
        editor.expand.set(Some(to));
        let kind = editor.kind;
        if !editor.edit(|ws| ws.move_entry(kind, index, to)) {
            editor.expand.set(None);
        }
    }

    /// Asks before the entry goes; a draft goes at once.
    fn ask_remove(self: &Rc<Self>) {
        let Some(editor) = self.editor.upgrade() else {
            return;
        };
        let Some(index) = self.index.get() else {
            editor.discard(self);
            return;
        };
        let Some(prefs) = editor.prefs.upgrade() else {
            return;
        };
        let kind = editor.kind;
        let (title, _) = with_ws(|ws| ws.config().entry_summary(kind, &self.saved.borrow()));
        let dialog = adw::AlertDialog::builder()
            .heading(format!("Remove {}?", kind.noun()))
            .body(format!(
                "The {} {title} is removed from the configuration file.",
                kind.noun()
            ))
            .close_response("cancel")
            .build();
        dialog.add_responses(&[("cancel", "Cancel"), ("remove", "Remove")]);
        dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
        dialog.connect_response(None, move |_, response| {
            if response == "remove" {
                editor.edit(|ws| ws.delete_entry(kind, index));
            }
        });
        dialog.present(Some(&prefs.window));
    }
}

/// The title of the field with key `key`.
fn field_title(kind: EntryKind, key: &str) -> String {
    kind.fields()
        .iter()
        .find(|f| f.key == key)
        .map_or_else(String::new, |f| f.title.to_owned())
}

/// The widget that edits `field`, showing `value`.
fn field_widget(
    editor: &EntryEditor,
    field: &EntryField,
    value: Option<&str>,
    profiles: &[String],
) -> FieldWidget {
    match field.kind {
        EntryFieldKind::Program => {
            let (found, prefs) = (editor.found.clone(), editor.prefs.clone());
            FieldWidget::Program(ProgramField::new(field, value, found, prefs))
        }
        EntryFieldKind::Text
        | EntryFieldKind::Regex
        | EntryFieldKind::Color
        | EntryFieldKind::Command => {
            let row = adw::EntryRow::builder()
                .title(field.title)
                .tooltip_text(field.help)
                .text(value.unwrap_or_default())
                .build();
            if field.kind == EntryFieldKind::Regex {
                row.add_css_class("monospace");
            }
            if field.help.len() > LONG_HELP {
                row.add_suffix(&help_button(field.help));
            }
            FieldWidget::Entry(row)
        }
        EntryFieldKind::Choice => {
            let options: Vec<Option<String>> = field
                .choices
                .iter()
                .map(|c| Some(c.value.to_owned()))
                .collect();
            let labels: Vec<&str> = field.choices.iter().map(|c| c.label).collect();
            let wanted = Some(value.unwrap_or(field.default).to_owned());
            let row = combo(field, &labels);
            row.set_selected(options.iter().position(|o| *o == wanted).unwrap_or(0) as u32);
            FieldWidget::Combo(row, options)
        }
        EntryFieldKind::Bool => FieldWidget::Switch(
            adw::SwitchRow::builder()
                .title(field.title)
                .subtitle(field.help)
                .active(value == Some("true"))
                .build(),
        ),
        EntryFieldKind::Profile => {
            let mut options: Vec<Option<String>> = vec![None];
            options.extend(profiles.iter().cloned().map(Some));
            // A name that no profile has stays visible, so that the row does not hide it.
            if let Some(name) = value.filter(|v| !profiles.iter().any(|p| p == v)) {
                options.push(Some(name.to_owned()));
            }
            let labels: Vec<&str> = options
                .iter()
                .map(|o| o.as_deref().unwrap_or(field.empty_label))
                .collect();
            let row = combo(field, &labels);
            let wanted = value.map(str::to_owned);
            row.set_selected(options.iter().position(|o| *o == wanted).unwrap_or(0) as u32);
            FieldWidget::Combo(row, options)
        }
    }
}

fn combo(field: &EntryField, labels: &[&str]) -> adw::ComboRow {
    let long_help = field.help.len() > LONG_HELP;
    // Before the model: the row does not show the selection of a model that it already has.
    let row = adw::ComboRow::builder()
        .title(field.title)
        .use_subtitle(long_help)
        .build();
    widen_combo_row(&row);
    row.set_model(Some(&gtk::StringList::new(labels)));
    if long_help {
        row.add_suffix(&help_button(field.help));
    } else {
        row.set_subtitle(field.help);
    }
    row
}
