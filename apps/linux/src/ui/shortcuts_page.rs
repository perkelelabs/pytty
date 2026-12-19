//! Keyboard Shortcuts page of the preferences window: every core action with its shortcuts,
//! the GNOME shortcuts that take them first, and a Revert button when the config changes
//! them. A click on a row records a new shortcut for the one that the row shows first; the
//! plus button of a row records another one, and the cross at a shortcut removes it
//! (`capture`). The rules for the file are the core's (`Workspace::set_shortcut`,
//! `add_shortcut`, `remove_shortcut`, `revert_shortcut`, `shortcut_owner`); GNOME's
//! shortcuts come from `gnome_keys`. The Hotkey Window page records `hotkey.shortcut` with
//! the same row and dialog ([`ShortcutsPage::hotkey_row`]), and the first group of this page
//! records `keys.prefix`. The add dialog also records key sequences of two keys (ADR 0029):
//! `Workspace::add_sequence`, `remove_sequence`, `sequence_owner`, `chord_use`.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use pytty_core::config::{ConfigOption, ConfigValue};
use pytty_core::{
    Action, ChordUse, Config, KeyChord, KeySequence, Platform, SequenceKey, ShortcutInfo,
};

use super::app::{PyTTYApplication, with_ws};
use super::gnome_keys::{self, GnomeBinding, GnomeKeys};
use super::keys;
use super::menus::{NOT_ON_LINUX, SHORTCUT_SECTIONS, id_matches};
use super::preferences::Prefs;
use super::send_bindings::SendBindingsSection;

/// X11 keycode (evdev + 8) of the key above Tab, which GNOME calls `Above_Tab`.
const ABOVE_TAB_KEYCODE: u32 = 49;

/// The option of the hotkey window's global shortcut.
const HOTKEY_KEY: &str = "hotkey.shortcut";

/// The option of the prefix key of key sequences.
pub const PREFIX_KEY: &str = "keys.prefix";

fn label(chord: &KeyChord) -> String {
    chord.label(Platform::Linux)
}

/// The prefix key in effect (none while it is off).
fn prefix() -> Option<KeyChord> {
    with_ws(|ws| ws.keybindings().prefix())
}

/// `Ctrl+F, C`: a sequence with the prefix in effect.
fn sequence_label(sequence: &KeySequence) -> String {
    sequence.label(Platform::Linux, prefix())
}

/// What a row and its capture dialog change: the shortcut of a core action, the global
/// shortcut of the hotkey window (`hotkey.shortcut`, on the Hotkey Window page), or the
/// prefix key (`keys.prefix`).
#[derive(Clone, Copy, PartialEq)]
enum Target {
    Action(Action),
    Hotkey,
    Prefix,
}

impl Target {
    /// The config option of a row that is no action.
    fn option(self) -> Option<&'static str> {
        match self {
            Target::Action(_) => None,
            Target::Hotkey => Some(HOTKEY_KEY),
            Target::Prefix => Some(PREFIX_KEY),
        }
    }

    /// The GNOME settings that take `chord` first. pytty's own GNOME custom shortcut for the
    /// hotkey window is not a conflict of the hotkey.
    fn conflicts<'a>(self, gnome: &'a GnomeKeys, chord: &KeyChord) -> Vec<&'a GnomeBinding> {
        gnome
            .conflicts(chord)
            .into_iter()
            .filter(|binding| self != Target::Hotkey || !binding.is_pytty_hotkey())
            .collect()
    }
}

/// `hotkey.shortcut` or `keys.prefix` as a row shows it: no chord when it is off, and its
/// default as the default, for Revert. The action of the hotkey is Toggle Hotkey Window, so
/// the dialog does not name the in-app shortcut of that action (which does the same) as a
/// conflict; the action of the prefix is Send Prefix Key.
fn option_info(target: Target) -> ShortcutInfo {
    let chord = |text: &str| text.parse::<KeyChord>().ok().into_iter().collect();
    let defaults = Config::default();
    let (action, title, now, default) = match target {
        Target::Prefix => (
            Action::SendPrefix,
            "Prefix Key",
            with_ws(|ws| ws.config().keys.prefix.clone()),
            defaults.keys.prefix,
        ),
        _ => (
            Action::ToggleHotkeyWindow,
            "Hotkey Window",
            with_ws(|ws| ws.config().hotkey.shortcut.clone()),
            defaults.hotkey.shortcut,
        ),
    };
    ShortcutInfo {
        action,
        id: target.option().unwrap_or_default().to_owned(),
        title: title.to_owned(),
        chords: chord(&now),
        defaults: chord(&default),
        sequences: Vec::new(),
        default_sequences: Vec::new(),
    }
}

struct Row {
    target: Target,
    page: Weak<ShortcutsPage>,
    row: adw::ActionRow,
    /// One box of keycaps per shortcut; they wrap when the window is narrow.
    keys: adw::WrapBox,
    conflicts: gtk::MenuButton,
    /// Records one more shortcut; only the rows of actions have it.
    add: gtk::Button,
    /// Records one more key sequence; only the rows of actions have it.
    add_sequence: gtk::Button,
    /// The buttons that remove a shortcut, one for each shortcut shown.
    drops: RefCell<Vec<gtk::Button>>,
    revert: gtk::Button,
}

pub struct ShortcutsPage {
    pub page: adw::PreferencesPage,
    rows: Vec<Row>,
    /// The `hotkey.shortcut` row of the Hotkey Window page.
    hotkey: OnceCell<Row>,
    /// The `keys.prefix` row, in the first group of this page.
    prefix: Row,
    /// Global "Send to Terminal" section.
    send_bindings: Rc<SendBindingsSection>,
    /// "Reset Keybindings to Defaults…" button.
    reset_all: gtk::Button,
    gnome: RefCell<Rc<GnomeKeys>>,
    prefs: Weak<Prefs>,
}

impl ShortcutsPage {
    pub fn new(prefs: Weak<Prefs>) -> Rc<Self> {
        Rc::new_cyclic(|weak: &Weak<Self>| {
            let page = adw::PreferencesPage::new();
            let (intro, reset_all) = intro_group(weak.clone());
            page.add(&intro);
            let prefix = Row::new(Target::Prefix, &option_info(Target::Prefix), weak.clone());
            page.add(&prefix_group(&prefix.row));
            let send_bindings = SendBindingsSection::global(prefs.clone());
            page.add(&send_bindings.group);
            let shortcuts = with_ws(|ws| ws.shortcuts());
            let sections = SHORTCUT_SECTIONS
                .iter()
                .copied()
                .chain(std::iter::once(("Other", &[][..])));
            let mut placed: Vec<Action> = Vec::new();
            let mut rows = Vec::new();
            for (title, ids) in sections {
                let group = adw::PreferencesGroup::builder().title(title).build();
                for info in &shortcuts {
                    let other = ids.is_empty() && !placed.contains(&info.action);
                    let listed = ids.iter().any(|p| id_matches(&info.id, p));
                    if NOT_ON_LINUX.contains(&info.id.as_str()) || !(listed || other) {
                        continue;
                    }
                    placed.push(info.action);
                    let row = Row::new(Target::Action(info.action), info, weak.clone());
                    group.add(&row.row);
                    rows.push(row);
                }
                if group.first_child().is_some() {
                    page.add(&group);
                }
            }
            Self {
                page,
                rows,
                prefix,
                send_bindings,
                reset_all,
                hotkey: OnceCell::new(),
                gnome: RefCell::default(),
                prefs,
            }
        })
    }

    /// The row of `hotkey.shortcut` for the Hotkey Window page. It records the global
    /// shortcut as the rows of this page record theirs; Backspace in the dialog turns it off.
    pub fn hotkey_row(self: &Rc<Self>, option: &ConfigOption) -> gtk::Widget {
        let row = Row::new(
            Target::Hotkey,
            &option_info(Target::Hotkey),
            Rc::downgrade(self),
        );
        row.row.set_title(option.title);
        row.row.set_tooltip_text(Some(&option.help));
        let widget = row.row.clone().upcast();
        let _ = self.hotkey.set(row);
        widget
    }

    /// The `keys.prefix` row, for search.
    pub fn prefix_row(&self) -> gtk::Widget {
        self.prefix.row.clone().upcast()
    }

    /// Rows for search: action, action title, group title, row.
    pub fn search_rows(&self) -> Vec<(Action, String, String, gtk::Widget)> {
        self.rows
            .iter()
            .filter_map(|r| {
                let Target::Action(action) = r.target else {
                    return None;
                };
                let group = r
                    .row
                    .ancestor(adw::PreferencesGroup::static_type())
                    .and_downcast::<adw::PreferencesGroup>()
                    .map(|g| g.title().to_string())
                    .unwrap_or_default();
                Some((
                    action,
                    r.row.title().to_string(),
                    group,
                    r.row.clone().upcast(),
                ))
            })
            .collect()
    }

    /// Shows the shortcuts in effect and their conflicts with GNOME.
    pub fn update(&self) {
        let shortcuts = with_ws(|ws| ws.shortcuts());
        let gnome = self.gnome.borrow().clone();
        for row in &self.rows {
            if let Some(info) = shortcuts
                .iter()
                .find(|i| Target::Action(i.action) == row.target)
            {
                row.update(info, &gnome);
            }
        }
        if let Some(row) = self.hotkey.get() {
            row.update(&option_info(Target::Hotkey), &gnome);
        }
        self.prefix.update(&option_info(Target::Prefix), &gnome);
        self.send_bindings.update();
        let can_reset = with_ws(|ws| ws.has_custom_shortcuts() || ws.has_profile_keybindings());
        self.reset_all.set_sensitive(can_reset);
    }

    fn confirm_reset_keybindings(self: &Rc<Self>) {
        let Some(prefs) = self.prefs.upgrade() else {
            return;
        };
        let profile_count = with_ws(|ws| ws.profiles_with_keybindings_count());
        let dialog = adw::AlertDialog::builder()
            .heading("Reset Keybindings to Defaults?")
            .body("All entries in [keybindings] will be cleared and the prefix key will be reset to its default.")
            .default_response("cancel")
            .close_response("cancel")
            .build();
        dialog.add_responses(&[("cancel", "Cancel"), ("reset", "Reset Keybindings")]);
        dialog.set_response_appearance("reset", adw::ResponseAppearance::Destructive);

        let profiles_check = if profile_count > 0 {
            let suffix = if profile_count == 1 {
                "1 profile".to_owned()
            } else {
                format!("{profile_count} profiles")
            };
            let check = gtk::CheckButton::builder()
                .label(format!("Also reset keybindings in all profiles ({suffix})"))
                .active(false)
                .build();
            dialog.set_extra_child(Some(&check));
            Some(check)
        } else {
            None
        };

        let page = Rc::downgrade(self);
        dialog.connect_response(None, move |_, response| {
            if response != "reset" {
                return;
            }
            let Some(page) = page.upgrade() else {
                return;
            };
            let include_profiles = profiles_check
                .as_ref()
                .is_some_and(gtk::CheckButton::is_active);
            page.write(|ws| ws.reset_keybindings(include_profiles));
        });
        dialog.present(Some(&prefs.window));
    }

    /// Reads GNOME's shortcuts again (on a worker thread), then updates the rows.
    pub fn reload_gnome(self: &Rc<Self>) {
        self.reload_gnome_then(|| {});
    }

    fn info(&self, target: Target) -> Option<ShortcutInfo> {
        match target {
            Target::Action(action) => with_ws(|ws| ws.shortcuts())
                .into_iter()
                .find(|i| i.action == action),
            target => Some(option_info(target)),
        }
    }

    /// Takes one shortcut away from the action.
    fn remove(&self, action: Action, chord: KeyChord) {
        self.write(|ws| ws.remove_shortcut(action, chord));
    }

    /// Takes one key sequence away from the action.
    fn remove_sequence(&self, action: Action, sequence: KeySequence) {
        self.write(|ws| ws.remove_sequence(action, sequence));
    }

    fn revert(&self, target: Target) {
        match (target, target.option()) {
            (Target::Action(action), _) => self.write(|ws| ws.revert_shortcut(action)),
            (_, Some(key)) => self.write(|ws| ws.set_config(key, ConfigValue::Unset)),
            _ => {}
        }
    }

    fn write(
        &self,
        change: impl FnOnce(&mut pytty_core::Workspace) -> Result<(), pytty_core::ConfigError>,
    ) {
        if let Err(err) = with_ws(change)
            && let Some(prefs) = self.prefs.upgrade()
        {
            prefs.toast(&err.to_string());
        }
        // `ConfigReloaded` refreshes the window.
        if let Some(app) = PyTTYApplication::get() {
            app.pump();
        }
    }

    /// Removes `chord` from the GNOME settings (on a worker thread), offers an undo, reads
    /// GNOME's shortcuts again and then calls `done`.
    fn remove_from_gnome(
        self: &Rc<Self>,
        bindings: Vec<GnomeBinding>,
        chord: KeyChord,
        done: impl FnOnce() + 'static,
    ) {
        let page = Rc::downgrade(self);
        let above_tab = self.gnome.borrow().above_tab.clone();
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || {
                let mut changed = Vec::new();
                for binding in bindings {
                    match gnome_keys::remove(&binding, &chord, above_tab.as_deref()) {
                        Ok(old) => changed.push((binding, old)),
                        Err(err) => return (changed, Some(err)),
                    }
                }
                (changed, None)
            })
            .await
            .unwrap_or_else(|_| (Vec::new(), Some("the worker thread failed".to_owned())));
            let Some(page) = page.upgrade() else { return };
            if let Some(prefs) = page.prefs.upgrade() {
                let (changed, error) = result;
                if !changed.is_empty() {
                    prefs.add_toast(page.undo_toast(&chord, changed));
                }
                if let Some(err) = error {
                    prefs.toast(&format!("Cannot change the GNOME shortcut: {err}"));
                }
            }
            page.reload_gnome_then(done);
        });
    }

    /// [`ShortcutsPage::reload_gnome`], then `done`.
    fn reload_gnome_then(self: &Rc<Self>, done: impl FnOnce() + 'static) {
        let page = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let above_tab = above_tab_name();
            if let Ok(keys) = gio::spawn_blocking(move || gnome_keys::read(above_tab)).await
                && let Some(page) = page.upgrade()
            {
                page.gnome.replace(Rc::new(keys));
                page.update();
            }
            done();
        });
    }

    /// "Removed Super+D from GNOME: Hide all normal windows", with an Undo button that
    /// writes the old accelerators back.
    fn undo_toast(
        self: &Rc<Self>,
        chord: &KeyChord,
        changed: Vec<(GnomeBinding, Vec<String>)>,
    ) -> adw::Toast {
        let titles: Vec<&str> = changed.iter().map(|(b, _)| b.title.as_str()).collect();
        let toast = adw::Toast::builder()
            .title(format!(
                "Removed {} from GNOME: {}",
                label(chord),
                titles.join(", ")
            ))
            .use_markup(false)
            .button_label("Undo")
            .build();
        let page = Rc::downgrade(self);
        toast.connect_button_clicked(move |_| {
            let (changed, page) = (changed.clone(), page.clone());
            glib::spawn_future_local(async move {
                let restored = gio::spawn_blocking(move || {
                    changed
                        .iter()
                        .try_for_each(|(binding, old)| gnome_keys::write(binding, old))
                })
                .await;
                let Some(page) = page.upgrade() else { return };
                if let Ok(Err(err)) = restored
                    && let Some(prefs) = page.prefs.upgrade()
                {
                    prefs.toast(&format!("Cannot change the GNOME shortcut: {err}"));
                }
                page.reload_gnome();
            });
        });
        toast
    }

    /// Records a new shortcut for `target` in a [`Capture`] dialog: the one that the row shows
    /// first is replaced, or with `add` the shortcut is one more. `sequence`: the dialog
    /// records one more key sequence of two keys.
    fn capture(self: &Rc<Self>, target: Target, add: bool, sequence: bool) {
        if let (Some(prefs), Some(info)) = (self.prefs.upgrade(), self.info(target)) {
            Capture::present(
                Rc::downgrade(self),
                (target, info),
                add,
                sequence,
                &prefs.window,
            );
        }
    }

    /// For scripted checks (`ui/debug.rs`) on the row of action `id`: `revert` clicks its
    /// Revert button, `add` its Add button, `add-sequence` its "Add a Key Sequence" button,
    /// `drop:<n>` the button that removes its shortcut or key sequence `n` (from 0), `conflicts` opens its conflict popover, `remove` clicks the first
    /// "Remove from GNOME" button in that popover.
    pub fn debug_click(&self, id: &str, what: &str) -> bool {
        let Some(row) = self
            .rows
            .iter()
            .find(|r| matches!(r.target, Target::Action(a) if a.id() == id))
        else {
            return false;
        };
        let button = match what {
            "revert" => Some(row.revert.clone()),
            "add" => Some(row.add.clone()),
            "add-sequence" => Some(row.add_sequence.clone()),
            what if what.starts_with("drop:") => what
                .strip_prefix("drop:")
                .and_then(|n| n.parse::<usize>().ok())
                .and_then(|n| row.drops.borrow().get(n).cloned()),
            "remove" => row
                .conflicts
                .popover()
                .and_then(|p| p.child())
                .and_then(|c| find_button(&c)),
            "conflicts" if row.conflicts.is_visible() => {
                row.conflicts.popup();
                return true;
            }
            _ => None,
        };
        button.is_some_and(|b| {
            b.emit_clicked();
            true
        })
    }
}

/// The dialog that records a new shortcut, as GNOME Settings does: Escape cancels,
/// Backspace removes the shortcut, a modifier key alone waits for the key. A shortcut
/// without conflicts is saved at once. For a conflict the dialog names the other action
/// or the GNOME shortcut, and waits for the user.
///
/// The button "Add a Key Sequence" of a row opens it to record a key sequence: the first
/// key (it must not type text), then the second key, which can be a plain key. Escape
/// cancels there too: it is never a key of a sequence (ADR 0029).
struct Capture {
    page: Weak<ShortcutsPage>,
    target: Target,
    info: ShortcutInfo,
    /// The shortcut is one more, not a replacement of the first.
    add: bool,
    /// Weak: the dialog's handlers own the `Capture`.
    dialog: glib::WeakRef<adw::AlertDialog>,
    shortcut: gtk::Label,
    problem: gtk::Label,
    gnome_box: gtk::Box,
    /// The dialog records a key sequence of two keys.
    sequence: bool,
    /// The first key of the sequence that waits for its second key.
    first: Cell<Option<KeyChord>>,
    /// What was recorded and waits for "Set Anyway" or "Move Here".
    pending: Cell<Option<Pending>>,
}

/// A recorded shortcut and the changes that make room for it.
#[derive(Clone, Copy)]
struct Pending {
    recorded: Recorded,
    /// The action that loses this chord first: a key that starts a sequence, or the prefix,
    /// cannot be a shortcut alone.
    take_from: Option<(Action, KeyChord)>,
    /// Turn the prefix off first: the new shortcut is on its key.
    prefix_off: bool,
}

#[derive(Clone, Copy)]
enum Recorded {
    Chord(KeyChord),
    Sequence(KeySequence),
}

impl Pending {
    fn new(recorded: Recorded) -> Self {
        Self {
            recorded,
            take_from: None,
            prefix_off: false,
        }
    }
}

impl Capture {
    fn present(
        page: Weak<ShortcutsPage>,
        (target, info): (Target, ShortcutInfo),
        add: bool,
        sequence: bool,
        parent: &adw::Window,
    ) {
        // The dialog replaces only the shown (first) shortcut, or adds one.
        let (current, body) = match info.chords.first().filter(|_| !add) {
            _ if sequence => (
                "New key sequence".to_owned(),
                format!(
                    "Press the first key, then the second key, to add a key sequence to {}. Press Escape to cancel.",
                    info.title
                ),
            ),
            Some(shown) => (
                label(shown),
                format!(
                    "Press the new key combination to replace {}. Press Escape to cancel, or Backspace to remove {}.",
                    label(shown),
                    label(shown)
                ),
            ),
            None if add => ("New shortcut".to_owned(), add_body(&info.title)),
            None => (
                "Disabled".to_owned(),
                "Press the new key combination. Press Escape to cancel.".to_owned(),
            ),
        };
        let shortcut = gtk::Label::builder()
            .label(current)
            .css_classes(["title-2"])
            .build();
        let problem = gtk::Label::builder()
            .wrap(true)
            .css_classes(["warning"])
            .visible(false)
            .build();
        let gnome_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.append(&shortcut);
        content.append(&problem);
        content.append(&gnome_box);
        let heading = match (sequence, add) {
            (true, _) => format!("Add Key Sequence for {}", info.title),
            (false, true) => format!("Add Shortcut for {}", info.title),
            (false, false) => format!("Set Shortcut for {}", info.title),
        };
        let dialog = adw::AlertDialog::builder()
            .heading(heading)
            .body(body)
            .extra_child(&content)
            .close_response("cancel")
            .build();
        dialog.add_responses(&[("cancel", "Cancel"), ("set", "Set")]);
        dialog.set_response_appearance("set", adw::ResponseAppearance::Suggested);
        dialog.set_response_enabled("set", false);
        let capture = Rc::new(Self {
            page,
            target,
            info,
            add,
            dialog: dialog.downgrade(),
            shortcut,
            problem,
            gnome_box,
            sequence,
            first: Cell::new(None),
            pending: Cell::new(None),
        });

        let keys_controller = gtk::EventControllerKey::new();
        // The capture phase gets the keys before the dialog's buttons do.
        keys_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys_controller.connect_key_pressed(glib::clone!(
            #[strong]
            capture,
            move |controller, keyval, _, state| {
                capture.key_pressed(controller, keyval, state);
                glib::Propagation::Stop
            }
        ));
        dialog.add_controller(keys_controller);
        // Without this, GNOME Shell takes its own shortcuts (Super+D) before the dialog
        // sees them. GNOME may ask the user first.
        dialog.connect_map(|dialog| {
            if let Some(toplevel) = toplevel(dialog) {
                toplevel.inhibit_system_shortcuts(None::<&gdk::Event>);
            }
        });
        dialog.connect_unmap(|dialog| {
            if let Some(toplevel) = toplevel(dialog) {
                toplevel.restore_system_shortcuts();
            }
        });
        dialog.connect_response(None, move |_, response| {
            if let ("set", Some(pending)) = (response, capture.pending.get()) {
                capture.save(Some(pending));
            }
        });
        dialog.present(Some(parent));
    }

    fn key_pressed(
        self: &Rc<Self>,
        controller: &gtk::EventControllerKey,
        keyval: gdk::Key,
        state: gdk::ModifierType,
    ) {
        let chord = controller
            .current_event()
            .and_then(|event| event.downcast::<gdk::KeyEvent>().ok())
            .and_then(|event| keys::chord(&event));
        // Escape with any modifier cancels a sequence, as it cancels the wait of a sequence.
        if self.sequence && keyval == gdk::Key::Escape {
            self.close();
            return;
        }
        if let (Some(first), Some(second)) = (self.first.get(), chord) {
            self.offer_sequence(first, second);
            return;
        }
        let plain = keys::mods(state).binding_mods().is_empty();
        if plain && keyval == gdk::Key::Escape {
            self.close();
        } else if plain && keyval == gdk::Key::BackSpace {
            if !self.add && !self.info.chords.is_empty() {
                self.save(None);
            }
            self.close();
        } else if let Some(chord) = chord {
            if self.sequence {
                self.offer_first(chord);
            } else {
                self.offer(chord);
            }
        }
    }

    /// Shows a problem of the recorded key, or nothing.
    fn show_problem(&self, text: Option<String>) {
        self.problem.set_label(text.as_deref().unwrap_or_default());
        self.problem.set_visible(text.is_some());
    }

    /// Typing keys cannot be shortcuts, nor the first key of a sequence.
    fn blocks_typing(&self, chord: &KeyChord) -> bool {
        if !chord.blocks_typing() {
            return false;
        }
        self.show_problem(Some(format!(
            "Programs in the terminal need {}. Add Ctrl, Alt or Super.",
            label(chord)
        )));
        true
    }

    /// The first key of a key sequence: waits for the second key.
    fn offer_first(&self, chord: KeyChord) {
        let Some(dialog) = self.dialog.upgrade() else {
            return;
        };
        self.shortcut.set_label(&label(&chord));
        self.pending.set(None);
        dialog.set_response_enabled("set", false);
        clear(&self.gnome_box);
        if self.blocks_typing(&chord) {
            return;
        }
        self.show_problem(None);
        self.first.set(Some(chord));
        self.shortcut
            .set_label(&format!("{} \u{2026}", label(&chord)));
    }

    /// Shows the recorded key sequence: saves it when nothing else has it, else shows the
    /// conflicts.
    fn offer_sequence(self: &Rc<Self>, first: KeyChord, second: KeyChord) {
        let (Some(page), Some(dialog)) = (self.page.upgrade(), self.dialog.upgrade()) else {
            return;
        };
        let sequence = KeySequence {
            first: SequenceKey::Chord(first),
            second: SequenceKey::Chord(second),
        };
        self.shortcut.set_label(&sequence_label(&sequence));
        let action = self.info.action;
        let (first_use, owner) = with_ws(|ws| (ws.chord_use(&first), ws.sequence_owner(&sequence)));
        let mut pending = Pending::new(Recorded::Sequence(sequence));
        let mut problems = Vec::new();
        if let Some(ChordUse::Action(user)) = first_use {
            problems.push(format!(
                "{} is the shortcut of {}. A key sequence cannot start with a shortcut: {} loses it.",
                label(&first),
                user.title(),
                user.title()
            ));
            pending.take_from = Some((user, first));
        }
        if let Some(owner) = owner.filter(|o| *o != action) {
            problems.push(format!(
                "{} is the key sequence of {}. Move it to {}?",
                sequence_label(&sequence),
                owner.title(),
                self.info.title
            ));
        }
        let gnome = page.gnome.borrow().clone();
        let conflicts: Vec<(KeyChord, &GnomeBinding)> = [first, second]
            .into_iter()
            .flat_map(|chord| {
                self.target
                    .conflicts(&gnome, &chord)
                    .into_iter()
                    .map(move |b| (chord, b))
            })
            .collect();
        if problems.is_empty() && conflicts.is_empty() {
            self.save(Some(pending));
            self.close();
            return;
        }
        self.first.set(None);
        self.pending.set(Some(pending));
        dialog.set_response_enabled("set", true);
        dialog.set_response_label(
            "set",
            if problems.is_empty() {
                "Set Anyway"
            } else {
                "Move Here"
            },
        );
        self.show_problem((!problems.is_empty()).then(|| problems.join("\n")));
        self.show_gnome_conflicts(&conflicts, move |capture| {
            capture.offer_sequence(first, second);
        });
    }

    /// Shows the recorded `chord`: saves it when nothing else has it, else shows the
    /// conflicts.
    fn offer(self: &Rc<Self>, chord: KeyChord) {
        let (Some(page), Some(dialog)) = (self.page.upgrade(), self.dialog.upgrade()) else {
            return;
        };
        self.shortcut.set_label(&label(&chord));
        self.pending.set(None);
        dialog.set_response_enabled("set", false);
        clear(&self.gnome_box);
        if self.blocks_typing(&chord) {
            return;
        }
        let action = self.info.action;
        let chord_use = with_ws(|ws| ws.chord_use(&chord)).filter(|u| match (u, self.target) {
            (ChordUse::Action(owner), _) => *owner != action,
            // The prefix is no conflict of itself, and it can start other sequences too.
            (ChordUse::Prefix | ChordUse::SequenceStart, Target::Prefix) => false,
            _ => true,
        });
        let gnome = page.gnome.borrow().clone();
        let conflicts = self.target.conflicts(&gnome, &chord);
        let mut pending = Pending::new(Recorded::Chord(chord));
        if chord_use.is_none() && conflicts.is_empty() {
            // The hotkey is written also when it is the default: without the portal, GNOME
            // gets only a shortcut that the file sets.
            let known = if self.add {
                self.info.chords.contains(&chord)
            } else {
                self.info.chords.first() == Some(&chord)
            };
            if self.target == Target::Hotkey || !known {
                self.save(Some(pending));
            }
            self.close();
            return;
        }
        let (problem, button) = match (chord_use, self.target) {
            (None, _) => (None, "Set Anyway"),
            // The global shortcut takes the key first; pytty keeps it in the file.
            (Some(used), Target::Hotkey) => (
                Some(format!(
                    "{} is {} in pytty. The hotkey takes it first.",
                    label(&chord),
                    use_text(used)
                )),
                "Set Anyway",
            ),
            (Some(ChordUse::Action(owner)), Target::Prefix) => {
                pending.take_from = Some((owner, chord));
                (
                    Some(format!(
                        "{} is the shortcut of {}. Make it the prefix key? {} loses it.",
                        label(&chord),
                        owner.title(),
                        owner.title()
                    )),
                    "Move Here",
                )
            }
            (Some(ChordUse::Action(owner)), _) => (
                Some(format!(
                    "{} is the shortcut of {}. Move it to {}?",
                    label(&chord),
                    owner.title(),
                    self.info.title
                )),
                "Move Here",
            ),
            (Some(ChordUse::Send(send)), Target::Prefix) => (
                Some(format!(
                    "{} is bound to {}. Make it the prefix key? The send binding will stop working.",
                    label(&chord),
                    send.summary()
                )),
                "Set Anyway",
            ),
            (Some(ChordUse::Send(send)), _) => (
                Some(format!(
                    "{} is bound to {}. Replace it with {}?",
                    label(&chord),
                    send.summary(),
                    self.info.title
                )),
                "Replace",
            ),
            (Some(ChordUse::Prefix), _) => {
                pending.prefix_off = true;
                (
                    Some(format!(
                        "{} is the prefix key. Turn the prefix and its key sequences off, and give {} to {}?",
                        label(&chord),
                        label(&chord),
                        self.info.title
                    )),
                    "Turn Prefix Off",
                )
            }
            (Some(ChordUse::SequenceStart), _) => (
                Some(format!(
                    "{} starts a key sequence. With this shortcut, the key sequences that start with {} are off.",
                    label(&chord),
                    label(&chord)
                )),
                "Set Anyway",
            ),
        };
        self.pending.set(Some(pending));
        dialog.set_response_enabled("set", true);
        dialog.set_response_label("set", button);
        self.show_problem(problem);
        let conflicts: Vec<(KeyChord, &GnomeBinding)> =
            conflicts.into_iter().map(|b| (chord, b)).collect();
        self.show_gnome_conflicts(&conflicts, move |capture| capture.offer(chord));
    }

    /// Names the GNOME shortcuts on the recorded keys, with one button that removes those
    /// of the first key that the dialog can change, as in Rektangel. Then `again` offers
    /// the recorded keys again: without a conflict left, that saves them.
    fn show_gnome_conflicts(
        self: &Rc<Self>,
        conflicts: &[(KeyChord, &GnomeBinding)],
        again: impl Fn(&Rc<Self>) + Clone + 'static,
    ) {
        clear(&self.gnome_box);
        for (chord, binding) in conflicts {
            self.gnome_box.append(&conflict_label(chord, binding));
        }
        let Some(chord) = conflicts
            .iter()
            .find(|(_, b)| !b.is_custom())
            .map(|(chord, _)| *chord)
        else {
            return;
        };
        let removable: Vec<GnomeBinding> = conflicts
            .iter()
            .filter(|(c, b)| *c == chord && !b.is_custom())
            .map(|(_, b)| (*b).clone())
            .collect();
        let remove = gtk::Button::builder()
            .label("Remove from GNOME")
            .halign(gtk::Align::Center)
            .build();
        let capture = Rc::downgrade(self);
        remove.connect_clicked(move |button| {
            button.set_sensitive(false);
            let Some(page) = capture.upgrade().and_then(|c| c.page.upgrade()) else {
                return;
            };
            let (capture, again) = (capture.clone(), again.clone());
            page.remove_from_gnome(removable.clone(), chord, move || {
                if let Some(capture) = capture.upgrade() {
                    again(&capture);
                }
            });
        });
        self.gnome_box.append(&remove);
    }

    /// Writes what was recorded (`None`: no shortcut, which turns the hotkey or the prefix
    /// off); problems show as a toast.
    fn save(&self, pending: Option<Pending>) {
        let Some(page) = self.page.upgrade() else {
            return;
        };
        let (target, add) = (self.target, self.add);
        page.write(|ws| {
            let Some(pending) = pending else {
                return match (target, target.option()) {
                    (Target::Action(action), _) => ws.set_shortcut(action, None),
                    (_, Some(key)) => ws.set_config(key, ConfigValue::Text(String::new())),
                    _ => Ok(()),
                };
            };
            if pending.prefix_off {
                ws.set_config(PREFIX_KEY, ConfigValue::Text(String::new()))?;
            }
            if let Some((owner, chord)) = pending.take_from {
                ws.remove_shortcut(owner, chord)?;
            }
            match (target, pending.recorded) {
                (Target::Action(action), Recorded::Sequence(sequence)) => {
                    ws.add_sequence(action, sequence)
                }
                (Target::Action(action), Recorded::Chord(chord)) if add => {
                    ws.add_shortcut(action, chord)
                }
                (Target::Action(action), Recorded::Chord(chord)) => {
                    ws.set_shortcut(action, Some(chord))
                }
                (_, Recorded::Chord(chord)) => match target.option() {
                    Some(key) => ws.set_config(key, ConfigValue::Text(chord.to_string())),
                    None => Ok(()),
                },
                (_, Recorded::Sequence(_)) => Ok(()),
            }
        });
    }

    fn close(&self) {
        if let Some(dialog) = self.dialog.upgrade() {
            dialog.close();
        }
    }
}

/// The body of the add dialog.
fn add_body(title: &str) -> String {
    format!("Press the key combination to add to {title}. Press Escape to cancel.")
}

/// "the shortcut of Find", "the prefix key", "the first key of a key sequence".
fn use_text(used: ChordUse) -> String {
    match used {
        ChordUse::Action(action) => format!("the shortcut of {}", action.title()),
        ChordUse::Send(send) => format!("bound to {}", send.summary()),
        ChordUse::Prefix => "the prefix key".to_owned(),
        ChordUse::SequenceStart => "the first key of a key sequence".to_owned(),
    }
}

impl Row {
    fn new(target: Target, info: &ShortcutInfo, page: Weak<ShortcutsPage>) -> Self {
        let row = adw::ActionRow::builder()
            .title(&info.title)
            .use_markup(false)
            .activatable(true)
            .build();
        let conflicts = gtk::MenuButton::builder()
            .icon_name("dialog-warning-symbolic")
            .tooltip_text("Used by GNOME")
            .valign(gtk::Align::Center)
            .css_classes(["flat", "warning"])
            .visible(false)
            .popover(&gtk::Popover::new())
            .build();
        let keys = adw::WrapBox::builder()
            .child_spacing(12)
            .line_spacing(4)
            .align(1.0)
            .valign(gtk::Align::Center)
            .build();
        let add = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text("Add Another Shortcut")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .visible(matches!(target, Target::Action(_)))
            .build();
        add.update_property(&[gtk::accessible::Property::Label("Add Another Shortcut")]);
        let add_sequence = gtk::Button::builder()
            .icon_name("input-keyboard-symbolic")
            .tooltip_text("Add a Key Sequence")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .visible(matches!(target, Target::Action(_)))
            .build();
        add_sequence.update_property(&[gtk::accessible::Property::Label("Add a Key Sequence")]);
        let revert = gtk::Button::builder()
            .icon_name("edit-undo-symbolic")
            .tooltip_text("Revert to Default")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .visible(false)
            .build();
        row.add_suffix(&conflicts);
        row.add_suffix(&keys);
        row.add_suffix(&add);
        row.add_suffix(&add_sequence);
        row.add_suffix(&revert);
        row.connect_activated(glib::clone!(
            #[strong]
            page,
            move |_| {
                if let Some(page) = page.upgrade() {
                    page.capture(target, false, false);
                }
            }
        ));
        add.connect_clicked(glib::clone!(
            #[strong]
            page,
            move |_| {
                if let Some(page) = page.upgrade() {
                    page.capture(target, true, false);
                }
            }
        ));
        add_sequence.connect_clicked(glib::clone!(
            #[strong]
            page,
            move |_| {
                if let Some(page) = page.upgrade() {
                    page.capture(target, true, true);
                }
            }
        ));
        revert.connect_clicked(glib::clone!(
            #[strong]
            page,
            move |_| {
                if let Some(page) = page.upgrade() {
                    page.revert(target);
                }
            }
        ));
        Self {
            target,
            page,
            row,
            keys,
            conflicts,
            add,
            add_sequence,
            drops: RefCell::default(),
            revert,
        }
    }

    fn update(&self, info: &ShortcutInfo, gnome: &GnomeKeys) {
        self.keys.remove_all();
        if info.chords.is_empty() && info.sequences.is_empty() {
            self.keys.append(
                &gtk::Label::builder()
                    .label(if self.target == Target::Prefix {
                        "Off"
                    } else {
                        "Disabled"
                    })
                    .css_classes(["dim-label"])
                    .build(),
            );
        }
        let mut drops = Vec::new();
        for chord in &info.chords {
            let keycaps = gtk::Box::builder()
                .spacing(4)
                .css_classes(["pytty-keys"])
                .build();
            for key in super::palette::keycaps(&label(chord)) {
                keycaps.append(
                    &gtk::Label::builder()
                        .label(key)
                        .css_classes(["keycap"])
                        .build(),
                );
            }
            let Target::Action(action) = self.target else {
                self.keys.append(&keycaps);
                continue;
            };
            // A shortcut and the button that removes it stay together when the row wraps.
            let drop = gtk::Button::builder()
                .icon_name("window-close-symbolic")
                .tooltip_text(format!("Remove {}", label(chord)))
                .valign(gtk::Align::Center)
                .css_classes(["flat", "circular"])
                .build();
            drop.update_property(&[gtk::accessible::Property::Label(&format!(
                "Remove {}",
                label(chord)
            ))]);
            let (page, chord) = (self.page.clone(), *chord);
            drop.connect_clicked(move |_| {
                if let Some(page) = page.upgrade() {
                    page.remove(action, chord);
                }
            });
            let together = gtk::Box::new(gtk::Orientation::Horizontal, 2);
            together.append(&keycaps);
            together.append(&drop);
            self.keys.append(&together);
            drops.push(drop);
        }
        let prefix = prefix();
        for sequence in &info.sequences {
            let Target::Action(action) = self.target else {
                break;
            };
            let together = gtk::Box::new(gtk::Orientation::Horizontal, 2);
            let keycaps = gtk::Box::builder()
                .spacing(4)
                .css_classes(["pytty-keys"])
                .build();
            let text = sequence_label(sequence);
            super::palette::append_keycaps(&keycaps, &text);
            if sequence.chords(prefix).is_none() {
                // A sequence of the prefix while the prefix is off.
                keycaps.add_css_class("dim-label");
                keycaps.set_tooltip_text(Some("Off: set a prefix key at the top of this page"));
            }
            let drop = gtk::Button::builder()
                .icon_name("window-close-symbolic")
                .tooltip_text(format!("Remove {text}"))
                .valign(gtk::Align::Center)
                .css_classes(["flat", "circular"])
                .build();
            drop.update_property(&[gtk::accessible::Property::Label(&format!("Remove {text}"))]);
            let (page, sequence) = (self.page.clone(), *sequence);
            drop.connect_clicked(move |_| {
                if let Some(page) = page.upgrade() {
                    page.remove_sequence(action, sequence);
                }
            });
            together.append(&keycaps);
            together.append(&drop);
            self.keys.append(&together);
            drops.push(drop);
        }
        self.drops.replace(drops);
        self.revert.set_visible(info.is_overridden());

        // GNOME takes each key of a sequence too.
        let mut chords = info.chords.clone();
        for sequence in &info.sequences {
            if let Some((first, second)) = sequence.chords(prefix) {
                for chord in [first, second] {
                    if !chords.contains(&chord) {
                        chords.push(chord);
                    }
                }
            }
        }
        let conflicts: Vec<(KeyChord, &GnomeBinding)> = chords
            .iter()
            .flat_map(|chord| {
                self.target
                    .conflicts(gnome, chord)
                    .into_iter()
                    .map(|b| (*chord, b))
            })
            .collect();
        let lines: Vec<String> = conflicts
            .iter()
            .map(|(chord, binding)| conflict_text(chord, binding))
            .collect();
        self.row.set_subtitle(&lines.join("\n"));
        self.conflicts.set_visible(!conflicts.is_empty());
        let popover_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(6)
            .margin_end(6)
            .build();
        for (chord, binding) in conflicts {
            popover_box.append(&conflict_label(&chord, binding));
            if binding.is_custom() {
                continue;
            }
            let remove = gtk::Button::builder()
                .label("Remove from GNOME")
                .halign(gtk::Align::Start)
                .build();
            let (binding, page) = (binding.clone(), self.page.clone());
            let popover = self.conflicts.popover();
            remove.connect_clicked(move |button| {
                button.set_sensitive(false);
                if let Some(popover) = &popover {
                    popover.popdown();
                }
                if let Some(page) = page.upgrade() {
                    page.remove_from_gnome(vec![binding.clone()], chord, || {});
                }
            });
            popover_box.append(&remove);
        }
        if let Some(popover) = self.conflicts.popover() {
            popover.set_child(Some(&popover_box));
        }
    }
}

/// How the page works, the config file with its copy and open buttons, and the
/// "Reset Keybindings to Defaults…" action.
fn intro_group(page: Weak<ShortcutsPage>) -> (adw::PreferencesGroup, gtk::Button) {
    let reset = gtk::Button::builder()
        .label("Reset Keybindings to Defaults…")
        .valign(gtk::Align::Center)
        .css_classes(["destructive-action"])
        .sensitive(false)
        .build();
    reset.connect_clicked(move |_| {
        if let Some(page) = page.upgrade() {
            page.confirm_reset_keybindings();
        }
    });
    let group = adw::PreferencesGroup::builder()
        .description("Click a row to change its first shortcut. Use the plus button to add another shortcut to an action, the keyboard button to add a key sequence, and the cross at a shortcut to remove it. A warning names the GNOME shortcut that uses the same keys: GNOME gets these keys first.")
        .header_suffix(&reset)
        .build();
    let config_file = super::preferences::config_file_path();
    let path = gtk::Label::builder()
        .label(config_file.to_string_lossy())
        .selectable(true)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::Char)
        .xalign(0.0)
        .hexpand(true)
        .css_classes(["caption", "dim-label", "monospace"])
        .build();
    let file = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    file.append(&path);
    for button in super::preferences::config_file_buttons(&config_file) {
        file.append(&button);
    }
    let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
    content.set_margin_top(6);
    content.append(&file);
    group.add(&content);
    (group, reset)
}

/// The group of the prefix key, with how to use it.
fn prefix_group(row: &adw::ActionRow) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title("Key Sequences")
        .description("A key sequence is two keys, one after the other, as in tmux. The prefix key starts the key sequences of the prefix: press it, then the second key. Escape cancels. To send the prefix key to the program, use Send Prefix Key. No prefix key: these key sequences are off.")
        .build();
    if let Some(option) = with_ws(|ws| ws.config().options())
        .into_iter()
        .find(|o| o.key == PREFIX_KEY)
    {
        row.set_title(option.title);
        row.set_tooltip_text(Some(&option.help));
    }
    group.add(row);
    group
}

/// "Super+D is used by GNOME: Hide all normal windows".
fn conflict_text(chord: &KeyChord, binding: &GnomeBinding) -> String {
    if binding.is_custom() {
        format!(
            "{} is a custom shortcut of GNOME Settings: {}. Change it in Settings > Keyboard.",
            label(chord),
            binding.title
        )
    } else {
        format!("{} is used by GNOME: {}", label(chord), binding.title)
    }
}

fn conflict_label(chord: &KeyChord, binding: &GnomeBinding) -> gtk::Label {
    gtk::Label::builder()
        .label(conflict_text(chord, binding))
        .wrap(true)
        .max_width_chars(40)
        .xalign(0.0)
        .css_classes(["warning"])
        .build()
}

fn clear(container: &gtk::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

fn find_button(root: &gtk::Widget) -> Option<gtk::Button> {
    let mut child = root.first_child();
    while let Some(widget) = child {
        if let Some(button) = widget.downcast_ref::<gtk::Button>() {
            return Some(button.clone());
        }
        if let Some(found) = find_button(&widget) {
            return Some(found);
        }
        child = widget.next_sibling();
    }
    None
}

fn toplevel(widget: &impl IsA<gtk::Widget>) -> Option<gdk::Toplevel> {
    widget.native()?.surface().and_downcast::<gdk::Toplevel>()
}

/// The key name of the key above Tab in the current layout (`grave` on US, `section` on
/// Finnish).
fn above_tab_name() -> Option<String> {
    let display = gdk::Display::default()?;
    let (_, keyval) = display
        .map_keycode(ABOVE_TAB_KEYCODE)?
        .into_iter()
        .find(|(key, _)| key.group() == 0 && key.level() == 0)?;
    keyval.name().map(|n| n.to_string())
}
