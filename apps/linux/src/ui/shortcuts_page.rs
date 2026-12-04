//! Keyboard Shortcuts page of the preferences window: every core action with its shortcuts,
//! the GNOME shortcuts that take them first, and a Revert button when the config changes
//! them. A click on a row records a new shortcut for the one that the row shows first; the
//! plus button of a row records another one, and the cross at a shortcut removes it
//! (`capture`). The rules for the file are the core's (`Workspace::set_shortcut`,
//! `add_shortcut`, `remove_shortcut`, `revert_shortcut`, `shortcut_owner`); GNOME's
//! shortcuts come from `gnome_keys`. The Hotkey Window page records `hotkey.shortcut` with
//! the same row and dialog ([`ShortcutsPage::hotkey_row`]).

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use kukka_core::config::{ConfigOption, ConfigValue};
use kukka_core::{Action, Config, KeyChord, Platform, ShortcutInfo};

use super::app::{KukkaApplication, with_ws};
use super::gnome_keys::{self, GnomeBinding, GnomeKeys};
use super::keys;
use super::menus::{SHORTCUT_SECTIONS, id_matches};
use super::preferences::Prefs;

/// X11 keycode (evdev + 8) of the key above Tab, which GNOME calls `Above_Tab`.
const ABOVE_TAB_KEYCODE: u32 = 49;

/// Actions that the page leaves out: Linux has no settings to import.
const HIDDEN: &[&str] = &["import_settings"];

/// The option of the hotkey window's global shortcut.
const HOTKEY_KEY: &str = "hotkey.shortcut";

fn label(chord: &KeyChord) -> String {
    chord.label(Platform::Linux)
}

/// What a row and its capture dialog change: the shortcut of a core action, or the global
/// shortcut of the hotkey window (`hotkey.shortcut`, on the Hotkey Window page).
#[derive(Clone, Copy, PartialEq)]
enum Target {
    Action(Action),
    Hotkey,
}

impl Target {
    /// The GNOME settings that take `chord` first. kukka's own GNOME custom shortcut for the
    /// hotkey window is not a conflict of the hotkey.
    fn conflicts<'a>(self, gnome: &'a GnomeKeys, chord: &KeyChord) -> Vec<&'a GnomeBinding> {
        gnome
            .conflicts(chord)
            .into_iter()
            .filter(|binding| self != Target::Hotkey || !binding.is_kukka_hotkey())
            .collect()
    }
}

/// `hotkey.shortcut` as a row shows it: no chord when it is off, and its default as the
/// default, for Revert. Its action is Toggle Hotkey Window, so the dialog does not name the
/// in-app shortcut of that action (which does the same) as a conflict.
fn hotkey_info() -> ShortcutInfo {
    let chord = |text: &str| text.parse::<KeyChord>().ok().into_iter().collect();
    ShortcutInfo {
        action: Action::ToggleHotkeyWindow,
        id: HOTKEY_KEY.to_owned(),
        title: "Hotkey Window".to_owned(),
        chords: chord(&with_ws(|ws| ws.config().hotkey.shortcut.clone())),
        defaults: chord(&Config::default().hotkey.shortcut),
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
    /// The buttons that remove a shortcut, one for each shortcut shown.
    drops: RefCell<Vec<gtk::Button>>,
    revert: gtk::Button,
}

pub struct ShortcutsPage {
    pub page: adw::PreferencesPage,
    rows: Vec<Row>,
    /// The `hotkey.shortcut` row of the Hotkey Window page.
    hotkey: OnceCell<Row>,
    gnome: RefCell<Rc<GnomeKeys>>,
    prefs: Weak<Prefs>,
}

impl ShortcutsPage {
    pub fn new(prefs: Weak<Prefs>) -> Rc<Self> {
        Rc::new_cyclic(|weak: &Weak<Self>| {
            let page = adw::PreferencesPage::new();
            page.add(&intro_group());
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
                    if HIDDEN.contains(&info.id.as_str()) || !(listed || other) {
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
                hotkey: OnceCell::new(),
                gnome: RefCell::default(),
                prefs,
            }
        })
    }

    /// The row of `hotkey.shortcut` for the Hotkey Window page. It records the global
    /// shortcut as the rows of this page record theirs; Backspace in the dialog turns it off.
    pub fn hotkey_row(self: &Rc<Self>, option: &ConfigOption) -> gtk::Widget {
        let row = Row::new(Target::Hotkey, &hotkey_info(), Rc::downgrade(self));
        row.row.set_title(option.title);
        row.row.set_tooltip_text(Some(&option.help));
        let widget = row.row.clone().upcast();
        let _ = self.hotkey.set(row);
        widget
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
            row.update(&hotkey_info(), &gnome);
        }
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
            Target::Hotkey => Some(hotkey_info()),
        }
    }

    /// Writes the shortcut of `target` (`None`: no shortcut, which turns the hotkey off);
    /// problems show as a toast.
    fn set(&self, target: Target, chord: Option<KeyChord>) {
        match target {
            Target::Action(action) => self.write(|ws| ws.set_shortcut(action, chord)),
            Target::Hotkey => {
                let text = chord.map(|c| c.to_string()).unwrap_or_default();
                self.write(|ws| ws.set_config(HOTKEY_KEY, ConfigValue::Text(text)));
            }
        }
    }

    /// Gives the action one more shortcut; problems show as a toast.
    fn add(&self, action: Action, chord: KeyChord) {
        self.write(|ws| ws.add_shortcut(action, chord));
    }

    /// Takes one shortcut away from the action.
    fn remove(&self, action: Action, chord: KeyChord) {
        self.write(|ws| ws.remove_shortcut(action, chord));
    }

    fn revert(&self, target: Target) {
        match target {
            Target::Action(action) => self.write(|ws| ws.revert_shortcut(action)),
            Target::Hotkey => self.write(|ws| ws.set_config(HOTKEY_KEY, ConfigValue::Unset)),
        }
    }

    fn write(
        &self,
        change: impl FnOnce(&mut kukka_core::Workspace) -> Result<(), kukka_core::ConfigError>,
    ) {
        if let Err(err) = with_ws(change)
            && let Some(prefs) = self.prefs.upgrade()
        {
            prefs.toast(&err.to_string());
        }
        // `ConfigReloaded` refreshes the window.
        if let Some(app) = KukkaApplication::get() {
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
    /// first is replaced, or with `add` the shortcut is one more.
    fn capture(self: &Rc<Self>, target: Target, add: bool) {
        if let (Some(prefs), Some(info)) = (self.prefs.upgrade(), self.info(target)) {
            Capture::present(Rc::downgrade(self), target, info, add, &prefs.window);
        }
    }

    /// For scripted checks (`ui/debug.rs`) on the row of action `id`: `revert` clicks its
    /// Revert button, `add` its Add button, `drop:<n>` the button that removes its shortcut
    /// `n` (from 0), `conflicts` opens its conflict popover, `remove` clicks the first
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
    /// The recorded shortcut that waits for "Set Anyway" or "Move Here".
    pending: Cell<Option<KeyChord>>,
}

impl Capture {
    fn present(
        page: Weak<ShortcutsPage>,
        target: Target,
        info: ShortcutInfo,
        add: bool,
        parent: &adw::Window,
    ) {
        // The dialog replaces only the shown (first) shortcut, or adds one.
        let (current, body) = match info.chords.first().filter(|_| !add) {
            Some(shown) => (
                label(shown),
                format!(
                    "Press the new key combination to replace {}. Press Escape to cancel, or Backspace to remove {}.",
                    label(shown),
                    label(shown)
                ),
            ),
            None if add => (
                "New shortcut".to_owned(),
                format!(
                    "Press the key combination to add to {}. Press Escape to cancel.",
                    info.title
                ),
            ),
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
        let dialog = adw::AlertDialog::builder()
            .heading(format!(
                "{} Shortcut for {}",
                if add { "Add" } else { "Set" },
                info.title
            ))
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
            if let ("set", Some(chord)) = (response, capture.pending.get()) {
                capture.save(Some(chord));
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
        let plain = keys::mods(state).binding_mods().is_empty();
        if plain && keyval == gdk::Key::Escape {
            self.close();
        } else if plain && keyval == gdk::Key::BackSpace {
            if !self.add && !self.info.chords.is_empty() {
                self.save(None);
            }
            self.close();
        } else if let Some(chord) = controller
            .current_event()
            .and_then(|event| event.downcast::<gdk::KeyEvent>().ok())
            .and_then(|event| keys::chord(&event))
        {
            self.offer(chord);
        }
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
        if chord.blocks_typing() {
            self.problem.set_label(&format!(
                "Programs in the terminal need {}. Add Ctrl, Alt or Super.",
                label(&chord)
            ));
            self.problem.set_visible(true);
            return;
        }
        let action = self.info.action;
        let owner = with_ws(|ws| ws.shortcut_owner(&chord)).filter(|a| *a != action);
        let gnome = page.gnome.borrow().clone();
        let conflicts = self.target.conflicts(&gnome, &chord);
        if owner.is_none() && conflicts.is_empty() {
            // The hotkey is written also when it is the default: without the portal, GNOME
            // gets only a shortcut that the file sets.
            let known = if self.add {
                self.info.chords.contains(&chord)
            } else {
                self.info.chords.first() == Some(&chord)
            };
            if self.target == Target::Hotkey || !known {
                self.save(Some(chord));
            }
            self.close();
            return;
        }
        self.pending.set(Some(chord));
        dialog.set_response_enabled("set", true);
        match (owner, self.target) {
            // The global shortcut takes the key first; the action keeps it in the file.
            (Some(owner), Target::Hotkey) => {
                self.problem.set_label(&format!(
                    "{} is the shortcut of {} in kukka. The hotkey takes it first.",
                    label(&chord),
                    owner.title()
                ));
                dialog.set_response_label("set", "Set Anyway");
            }
            (Some(owner), Target::Action(_)) => {
                self.problem.set_label(&format!(
                    "{} is the shortcut of {}. Move it to {}?",
                    label(&chord),
                    owner.title(),
                    self.info.title
                ));
                dialog.set_response_label("set", "Move Here");
            }
            (None, _) => dialog.set_response_label("set", "Set Anyway"),
        }
        self.problem.set_visible(owner.is_some());
        for binding in &conflicts {
            self.gnome_box.append(&conflict_label(&chord, binding));
        }
        // One button for every GNOME setting that the dialog can change, as in Rektangel.
        let removable: Vec<GnomeBinding> = conflicts
            .into_iter()
            .filter(|b| !b.is_custom())
            .cloned()
            .collect();
        if removable.is_empty() {
            return;
        }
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
            let capture = capture.clone();
            // Without a conflict left, `offer` saves the shortcut and closes the dialog.
            page.remove_from_gnome(removable.clone(), chord, move || {
                if let Some(capture) = capture.upgrade() {
                    capture.offer(chord);
                }
            });
        });
        self.gnome_box.append(&remove);
    }

    fn save(&self, chord: Option<KeyChord>) {
        let Some(page) = self.page.upgrade() else {
            return;
        };
        match (self.target, chord) {
            (Target::Action(action), Some(chord)) if self.add => page.add(action, chord),
            _ => page.set(self.target, chord),
        }
    }

    fn close(&self) {
        if let Some(dialog) = self.dialog.upgrade() {
            dialog.close();
        }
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
        row.add_suffix(&revert);
        row.connect_activated(glib::clone!(
            #[strong]
            page,
            move |_| {
                if let Some(page) = page.upgrade() {
                    page.capture(target, false);
                }
            }
        ));
        add.connect_clicked(glib::clone!(
            #[strong]
            page,
            move |_| {
                if let Some(page) = page.upgrade() {
                    page.capture(target, true);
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
            drops: RefCell::default(),
            revert,
        }
    }

    fn update(&self, info: &ShortcutInfo, gnome: &GnomeKeys) {
        self.keys.remove_all();
        if info.chords.is_empty() {
            self.keys.append(
                &gtk::Label::builder()
                    .label("Disabled")
                    .css_classes(["dim-label"])
                    .build(),
            );
        }
        let mut drops = Vec::new();
        for chord in &info.chords {
            let keycaps = gtk::Box::builder()
                .spacing(4)
                .css_classes(["kukka-keys"])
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
        self.drops.replace(drops);
        self.revert.set_visible(info.is_overridden());

        let conflicts: Vec<(KeyChord, &GnomeBinding)> = info
            .chords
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

/// How the page works, and the config file with its copy and open buttons.
fn intro_group() -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .description("Click a row to change its first shortcut. Use the plus button to add another shortcut to an action, and the cross at a shortcut to remove it. A warning names the GNOME shortcut that uses the same keys: GNOME gets these keys first.")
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
