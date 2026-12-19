//! "Send to Terminal" keybindings section and Add/Edit dialog, shared by the global
//! Keyboard Shortcuts page and each profile's page.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gdk, glib};
use pytty_core::{
    ChordUse, KeyAction, KeyChord, Platform, SendBinding, SendBindingInfo, SendKind, SendScope,
    Shortcut,
};

use super::app::{PyTTYApplication, with_ws};
use super::keys;
use super::preferences::Prefs;

/// Scope of a [`SendBindingsSection`]: global `[keybindings]` or `[profiles.<name>.keybindings]`.
#[derive(Clone)]
enum Scope {
    Global,
    Profile(String),
}

/// Reusable preferences group listing send-to-terminal keybindings with Add, Edit, Remove,
/// Revert, and Reset actions.
pub struct SendBindingsSection {
    pub group: adw::PreferencesGroup,
    scope: Scope,
    list: gtk::ListBox,
    reset: gtk::Button,
    prefs: Weak<Prefs>,
    shown: RefCell<Option<Vec<SendBindingInfo>>>,
}

impl SendBindingsSection {
    pub fn global(prefs: Weak<Prefs>) -> Rc<Self> {
        Self::new(Scope::Global, prefs)
    }

    pub fn for_profile(profile: &str, prefs: Weak<Prefs>) -> Rc<Self> {
        Self::new(Scope::Profile(profile.to_owned()), prefs)
    }

    fn new(scope: Scope, prefs: Weak<Prefs>) -> Rc<Self> {
        Rc::new_cyclic(|weak: &Weak<Self>| {
            let header_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);

            let reset_label = match scope {
                Scope::Global => "Reset Send Bindings",
                Scope::Profile(_) => "Reset",
            };
            let reset = gtk::Button::builder()
                .label(reset_label)
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .sensitive(false)
                .build();
            {
                let weak = weak.clone();
                reset.connect_clicked(move |_| {
                    if let Some(section) = weak.upgrade() {
                        section.confirm_reset();
                    }
                });
            }
            header_box.append(&reset);

            let add = gtk::Button::builder()
                .child(
                    &adw::ButtonContent::builder()
                        .icon_name("list-add-symbolic")
                        .label("Add…")
                        .build(),
                )
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            {
                let weak = weak.clone();
                add.connect_clicked(move |_| {
                    if let Some(section) = weak.upgrade() {
                        section.open_editor(None);
                    }
                });
            }
            header_box.append(&add);

            let description = match scope {
                Scope::Global => {
                    "Send escape sequences, text, or raw hex bytes directly to the terminal. \
                     Bindings marked “Primary screen” pass through to full-screen programs and \
                     programs using the kitty keyboard protocol."
                }
                Scope::Profile(_) => {
                    "Override or unbind global send-to-terminal bindings for panes using this \
                     profile (single key combinations only)."
                }
            };
            let group = adw::PreferencesGroup::builder()
                .title("Send to Terminal")
                .description(description)
                .header_suffix(&header_box)
                .build();

            let list = gtk::ListBox::builder()
                .selection_mode(gtk::SelectionMode::None)
                .css_classes(["boxed-list"])
                .build();
            group.add(&list);

            Self {
                group,
                scope,
                list,
                reset,
                prefs,
                shown: RefCell::default(),
            }
        })
    }

    pub fn update(self: &Rc<Self>) {
        let items = match &self.scope {
            Scope::Global => with_ws(|ws| ws.send_bindings()),
            Scope::Profile(name) => with_ws(|ws| ws.profile_send_bindings_info(name)),
        };
        let has_changes = match &self.scope {
            Scope::Global => items.iter().any(|item| item.overridden),
            Scope::Profile(_) => !items.is_empty(),
        };
        self.reset.set_sensitive(has_changes);
        if self.shown.borrow().as_ref() == Some(&items) {
            return;
        }
        self.rebuild(&items);
        self.shown.replace(Some(items));
    }

    fn rebuild(self: &Rc<Self>, items: &[SendBindingInfo]) {
        self.list.remove_all();
        if items.is_empty() {
            self.list.append(
                &adw::ActionRow::builder()
                    .title("No profile keybindings")
                    .subtitle("Add a keybinding to send bytes or unbind a global binding in this profile.")
                    .build(),
            );
            return;
        }
        let prefix = with_ws(|ws| ws.keybindings().prefix());
        for info in items {
            let shortcut_label = match info.shortcut {
                Shortcut::Chord(chord) => chord.label(Platform::Linux),
                Shortcut::Sequence(seq) => seq.label(Platform::Linux, prefix),
            };
            let title = if info.unbound {
                match self.scope {
                    Scope::Global => format!("{} (Unbound)", info.kind.title()),
                    Scope::Profile(_) => "Unbound (uses terminal default)".to_owned(),
                }
            } else {
                format!("{} \"{}\"", info.kind.title(), info.value)
            };
            let subtitle = if info.unbound {
                match self.scope {
                    Scope::Global => {
                        format!(
                            "Default was {} \"{}\" ({})",
                            info.kind.title(),
                            info.value,
                            SendBinding::new(
                                info.kind,
                                info.value.as_str(),
                                if info.primary_only {
                                    SendScope::PrimaryScreen
                                } else {
                                    SendScope::Always
                                }
                            )
                            .map(|b| b.hex_preview())
                            .unwrap_or_default()
                        )
                    }
                    Scope::Profile(_) => {
                        "Disables global/default send binding in this profile".to_owned()
                    }
                }
            } else {
                let hex = info.hex_preview();
                if info.primary_only {
                    format!("Bytes: {hex}  •  Primary screen")
                } else {
                    format!("Bytes: {hex}")
                }
            };

            let row = adw::ActionRow::builder()
                .title(title)
                .subtitle(subtitle)
                .use_markup(false)
                .activatable(true)
                .build();

            let keycap = gtk::Label::builder()
                .label(&shortcut_label)
                .valign(gtk::Align::Center)
                .css_classes(["caption", "keycap"])
                .build();
            if info.unbound {
                keycap.add_css_class("dim-label");
            }
            row.add_suffix(&keycap);

            let edit = gtk::Button::builder()
                .icon_name("document-edit-symbolic")
                .tooltip_text("Edit")
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            edit.update_property(&[gtk::accessible::Property::Label("Edit")]);
            {
                let section = Rc::downgrade(self);
                let info = info.clone();
                edit.connect_clicked(move |_| {
                    if let Some(section) = section.upgrade() {
                        section.open_editor(Some(info.clone()));
                    }
                });
            }
            row.add_suffix(&edit);

            if info.is_default && info.overridden {
                let revert = gtk::Button::builder()
                    .icon_name("edit-undo-symbolic")
                    .tooltip_text("Revert to Default")
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .build();
                revert.update_property(&[gtk::accessible::Property::Label("Revert to Default")]);
                let section = Rc::downgrade(self);
                let shortcut = info.shortcut;
                revert.connect_clicked(move |_| {
                    if let Some(section) = section.upgrade() {
                        section.write(|ws| ws.revert_send_binding(shortcut));
                    }
                });
                row.add_suffix(&revert);
            }

            if !info.unbound || matches!(self.scope, Scope::Profile(_)) {
                let remove = gtk::Button::builder()
                    .icon_name("user-trash-symbolic")
                    .tooltip_text("Remove")
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .build();
                remove.update_property(&[gtk::accessible::Property::Label("Remove")]);
                let section = Rc::downgrade(self);
                let shortcut = info.shortcut;
                remove.connect_clicked(move |_| {
                    if let Some(section) = section.upgrade() {
                        match &section.scope {
                            Scope::Global => {
                                section.write(|ws| ws.remove_send_binding(shortcut));
                            }
                            Scope::Profile(name) => {
                                if let Shortcut::Chord(chord) = shortcut {
                                    let name = name.clone();
                                    section
                                        .write(|ws| ws.remove_profile_send_binding(&name, chord));
                                }
                            }
                        }
                    }
                });
                row.add_suffix(&remove);
            }

            {
                let section = Rc::downgrade(self);
                let info = info.clone();
                row.connect_activated(move |_| {
                    if let Some(section) = section.upgrade() {
                        section.open_editor(Some(info.clone()));
                    }
                });
            }
            self.list.append(&row);
        }
    }

    fn confirm_reset(self: &Rc<Self>) {
        let Some(prefs) = self.prefs.upgrade() else {
            return;
        };
        let (heading, body): (&str, String) = match &self.scope {
            Scope::Global => (
                "Reset Send Bindings?",
                "All custom send-to-terminal bindings will be removed and the default Ctrl+Left and Ctrl+Right word movement bindings will be restored. Other custom keyboard shortcuts will be kept.".to_owned(),
            ),
            Scope::Profile(name) => (
                "Reset Profile Keybindings?",
                format!("All send-to-terminal keybindings in profile “{name}” will be removed."),
            ),
        };
        let dialog = adw::AlertDialog::builder()
            .heading(heading)
            .body(&body)
            .default_response("cancel")
            .close_response("cancel")
            .build();
        dialog.add_responses(&[("cancel", "Cancel"), ("reset", "Reset")]);
        dialog.set_response_appearance("reset", adw::ResponseAppearance::Destructive);
        let section = Rc::downgrade(self);
        dialog.connect_response(None, move |_, response| {
            if response != "reset" {
                return;
            }
            let Some(section) = section.upgrade() else {
                return;
            };
            match &section.scope {
                Scope::Global => section.write(|ws| ws.reset_send_bindings()),
                Scope::Profile(name) => {
                    let name = name.clone();
                    section.write(|ws| ws.reset_profile_send_bindings(&name));
                }
            }
        });
        dialog.present(Some(&prefs.window));
    }

    fn open_editor(self: &Rc<Self>, editing: Option<SendBindingInfo>) {
        let Some(prefs) = self.prefs.upgrade() else {
            return;
        };
        let is_profile = matches!(self.scope, Scope::Profile(_));
        let heading = if editing.is_some() {
            "Edit Send Binding"
        } else {
            "Add Send Binding"
        };
        let dialog = adw::AlertDialog::builder()
            .heading(heading)
            .default_response("save")
            .close_response("cancel")
            .build();
        dialog.add_responses(&[("cancel", "Cancel"), ("save", "Save")]);
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);

        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .width_request(360)
            .build();

        let original_shortcut = editing.as_ref().map(|e| e.shortcut);
        let recorded: Rc<RefCell<Option<Shortcut>>> = Rc::new(RefCell::new(original_shortcut));
        let recording = Rc::new(std::cell::Cell::new(false));

        let shortcut_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let shortcut_title = gtk::Label::builder()
            .label("Shortcut")
            .xalign(0.0)
            .hexpand(true)
            .build();
        let record_button = gtk::ToggleButton::builder()
            .label(match original_shortcut {
                Some(Shortcut::Chord(c)) => c.label(Platform::Linux),
                Some(Shortcut::Sequence(s)) => {
                    let prefix = with_ws(|ws| ws.keybindings().prefix());
                    s.label(Platform::Linux, prefix)
                }
                None => "Click to record…".to_owned(),
            })
            .build();
        shortcut_row.append(&shortcut_title);
        shortcut_row.append(&record_button);
        content.append(&shortcut_row);

        let conflict_label = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .max_width_chars(44)
            .visible(false)
            .css_classes(["warning", "caption"])
            .build();
        content.append(&conflict_label);

        let mut kind_labels: Vec<&str> = SendKind::ALL.iter().map(|k| k.title()).collect();
        if is_profile {
            kind_labels.push("Unbind global/default");
        }
        let kind_model = gtk::StringList::new(&kind_labels);
        let kind_dropdown = gtk::DropDown::builder()
            .model(&kind_model)
            .hexpand(true)
            .build();
        let initial_kind_idx = match &editing {
            Some(info) if is_profile && info.unbound => 3,
            Some(info) => match info.kind {
                SendKind::Escape => 0,
                SendKind::Text => 1,
                SendKind::Hex => 2,
            },
            None => 0,
        };
        kind_dropdown.set_selected(initial_kind_idx);
        let kind_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
        kind_box.append(&gtk::Label::builder().label("Action").xalign(0.0).build());
        kind_box.append(&kind_dropdown);
        content.append(&kind_box);

        let value_entry = gtk::Entry::builder()
            .hexpand(true)
            .placeholder_text("e.g. b or [1;5D")
            .text(editing.as_ref().map_or("", |e| e.value.as_str()))
            .build();
        let value_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
        value_box.append(&gtk::Label::builder().label("Value").xalign(0.0).build());
        value_box.append(&value_entry);
        content.append(&value_box);

        let primary_check = gtk::CheckButton::builder()
            .label("Only on primary screen")
            .active(editing.as_ref().is_some_and(|e| e.primary_only))
            .build();
        content.append(&primary_check);

        let preview_label = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .max_width_chars(44)
            .css_classes(["caption", "monospace", "dim-label"])
            .build();
        content.append(&preview_label);

        let error_label = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .max_width_chars(44)
            .visible(false)
            .css_classes(["error", "caption"])
            .build();
        content.append(&error_label);

        dialog.set_extra_child(Some(&content));

        let validate = {
            let dialog = dialog.downgrade();
            let recorded = recorded.clone();
            let kind_dropdown = kind_dropdown.clone();
            let value_entry = value_entry.clone();
            let value_box = value_box.clone();
            let primary_check = primary_check.clone();
            let preview_label = preview_label.clone();
            let error_label = error_label.clone();
            let conflict_label = conflict_label.clone();
            move || {
                let Some(dialog) = dialog.upgrade() else {
                    return;
                };
                let selected = kind_dropdown.selected();
                let is_unbind = is_profile && selected == 3;
                value_box.set_visible(!is_unbind);
                primary_check.set_visible(!is_unbind);

                let placeholder = match selected {
                    0 => "e.g. b or [1;5D",
                    1 => r"e.g. git status\r",
                    2 => "e.g. 1b 7f or 0x1b 0x62",
                    _ => "",
                };
                value_entry.set_placeholder_text(Some(placeholder));

                // Conflict check on the recorded shortcut.
                let shortcut = *recorded.borrow();
                let mut conflict: Option<String> = None;
                if let Some(Shortcut::Chord(chord)) = shortcut
                    && let Some(used) = with_ws(|ws| ws.chord_use(&chord))
                {
                    conflict = match used {
                        ChordUse::Action(action) if is_profile => Some(format!(
                            "Warning: {} is bound to global app action “{}”, which takes priority over profile send bindings.",
                            chord.label(Platform::Linux),
                            action.title()
                        )),
                        ChordUse::Action(action) => Some(format!(
                            "{} is currently bound to “{}”. Saving will replace it.",
                            chord.label(Platform::Linux),
                            action.title()
                        )),
                        ChordUse::Prefix => Some(format!(
                            "{} is the prefix key. Saving will disable the prefix key.",
                            chord.label(Platform::Linux)
                        )),
                        ChordUse::SequenceStart => Some(format!(
                            "{} starts a key sequence. Saving will disable those sequences.",
                            chord.label(Platform::Linux)
                        )),
                        ChordUse::Send(send) => {
                            if original_shortcut != Some(Shortcut::Chord(chord)) && !is_profile {
                                Some(format!(
                                    "{} is currently bound to {}. Saving will replace it.",
                                    chord.label(Platform::Linux),
                                    send.summary()
                                ))
                            } else {
                                None
                            }
                        }
                    };
                }
                match conflict {
                    Some(msg) => {
                        conflict_label.set_label(&msg);
                        conflict_label.set_visible(true);
                    }
                    None => conflict_label.set_visible(false),
                }

                if is_unbind {
                    preview_label.set_visible(false);
                    error_label.set_visible(false);
                    dialog.set_response_enabled("save", shortcut.is_some());
                    return;
                }

                let kind = SendKind::ALL
                    .get(selected as usize)
                    .copied()
                    .unwrap_or(SendKind::Escape);
                let text = value_entry.text();
                let scope = if primary_check.is_active() {
                    SendScope::PrimaryScreen
                } else {
                    SendScope::Always
                };
                match SendBinding::new(kind, text.as_str(), scope) {
                    Ok(binding) => {
                        preview_label.set_label(&format!("Bytes: {}", binding.hex_preview()));
                        preview_label.set_visible(true);
                        error_label.set_visible(false);
                        dialog.set_response_enabled("save", shortcut.is_some());
                    }
                    Err(err) => {
                        preview_label.set_visible(false);
                        if text.is_empty() {
                            error_label.set_visible(false);
                        } else {
                            error_label.set_label(&err.to_string());
                            error_label.set_visible(true);
                        }
                        dialog.set_response_enabled("save", false);
                    }
                }
            }
        };

        // Shortcut key capture on the ToggleButton.
        {
            let recording_t = recording.clone();
            let recorded_t = recorded.clone();
            record_button.connect_toggled(move |btn| {
                let active = btn.is_active();
                recording_t.set(active);
                if active {
                    btn.set_label("Press a key combination…");
                } else {
                    let label = match *recorded_t.borrow() {
                        Some(Shortcut::Chord(c)) => c.label(Platform::Linux),
                        Some(Shortcut::Sequence(s)) => {
                            let prefix = with_ws(|ws| ws.keybindings().prefix());
                            s.label(Platform::Linux, prefix)
                        }
                        None => "Click to record…".to_owned(),
                    };
                    btn.set_label(&label);
                }
            });

            let controller = gtk::EventControllerKey::new();
            controller.set_propagation_phase(gtk::PropagationPhase::Capture);
            let recording_k = recording.clone();
            let recorded_k = recorded.clone();
            let record_button_k = record_button.clone();
            let error_label_k = error_label.clone();
            let validate = validate.clone();
            controller.connect_key_pressed(move |ctl, keyval, _, _| {
                if !recording_k.get() {
                    return glib::Propagation::Proceed;
                }
                if keyval == gdk::Key::Escape {
                    record_button_k.set_active(false);
                    return glib::Propagation::Stop;
                }
                let Some(event) = ctl
                    .current_event()
                    .and_then(|e| e.downcast::<gdk::KeyEvent>().ok())
                else {
                    return glib::Propagation::Stop;
                };
                let key = keys::key_event(&event, KeyAction::Press);
                let Some(chord) = KeyChord::from_key_event(&key) else {
                    return glib::Propagation::Stop;
                };
                if chord.blocks_typing() {
                    error_label_k.set_label(
                        "That key is needed for typing. Add Ctrl, Alt, or Super, or use a function key.",
                    );
                    error_label_k.set_visible(true);
                    return glib::Propagation::Stop;
                }
                *recorded_k.borrow_mut() = Some(Shortcut::Chord(chord));
                record_button_k.set_active(false);
                validate();
                glib::Propagation::Stop
            });
            record_button.add_controller(controller);
        }

        {
            let validate = validate.clone();
            kind_dropdown.connect_selected_notify(move |_| validate());
        }
        {
            let validate = validate.clone();
            value_entry.connect_changed(move |_| validate());
        }
        {
            let validate = validate.clone();
            primary_check.connect_toggled(move |_| validate());
        }
        validate();

        let section = Rc::downgrade(self);
        dialog.connect_response(None, move |_, response| {
            if response != "save" {
                return;
            }
            let Some(section) = section.upgrade() else {
                return;
            };
            let Some(shortcut) = *recorded.borrow() else {
                return;
            };
            let selected = kind_dropdown.selected();
            let is_unbind = is_profile && selected == 3;
            match &section.scope {
                Scope::Global => {
                    let kind = SendKind::ALL
                        .get(selected as usize)
                        .copied()
                        .unwrap_or(SendKind::Escape);
                    let scope = if primary_check.is_active() {
                        SendScope::PrimaryScreen
                    } else {
                        SendScope::Always
                    };
                    let Ok(binding) = SendBinding::new(kind, value_entry.text().as_str(), scope)
                    else {
                        return;
                    };
                    section.write(|ws| {
                        if let Some(old) = original_shortcut
                            && old != shortcut
                        {
                            ws.remove_send_binding(old)?;
                        }
                        ws.set_send_binding(shortcut, binding)
                    });
                }
                Scope::Profile(name) => {
                    let Shortcut::Chord(chord) = shortcut else {
                        return;
                    };
                    let binding = if is_unbind {
                        None
                    } else {
                        let kind = SendKind::ALL
                            .get(selected as usize)
                            .copied()
                            .unwrap_or(SendKind::Escape);
                        let scope = if primary_check.is_active() {
                            SendScope::PrimaryScreen
                        } else {
                            SendScope::Always
                        };
                        let Ok(b) = SendBinding::new(kind, value_entry.text().as_str(), scope)
                        else {
                            return;
                        };
                        Some(b)
                    };
                    let name = name.clone();
                    section.write(|ws| {
                        if let Some(Shortcut::Chord(old)) = original_shortcut
                            && old != chord
                        {
                            ws.remove_profile_send_binding(&name, old)?;
                        }
                        ws.set_profile_send_binding(&name, chord, binding)
                    });
                }
            }
        });
        dialog.present(Some(&prefs.window));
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
        if let Some(app) = PyTTYApplication::get() {
            app.pump();
        }
    }
}
