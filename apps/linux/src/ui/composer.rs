//! `ComposerBar`: native multi-line message editor docked at the bottom of the terminal
//! area. Showing it pushes the terminal panes upward so no terminal rows are covered,
//! allowing the user to scroll terminal output above while composing a reply.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::gdk;
use gtk::glib;
use pytty_core::{Action, KeyAction};

use super::app::with_ws;
use super::keys;

const DEFAULT_HEIGHT: i32 = 112;
const MIN_HEIGHT: i32 = 72;
const GRIP_HEIGHT: i32 = 5;

/// Actions that belong to the `TextView` while the Composer has keyboard focus.
pub fn is_editor_action(action: Action) -> bool {
    matches!(
        action,
        Action::Copy
            | Action::Paste
            | Action::PasteSelection
            | Action::SelectAll
            | Action::UndoClose
            | Action::ScrollLineUp
            | Action::ScrollLineDown
            | Action::ScrollPageUp
            | Action::ScrollPageDown
            | Action::ScrollToTop
            | Action::ScrollToBottom
    )
}

type Callback<T = ()> = Rc<RefCell<Option<Box<dyn Fn(T)>>>>;
type CloseCallback = Rc<RefCell<Option<Box<dyn Fn()>>>>;

/// Docked bottom multi-line composer bar (`PyTTYWindow`).
pub struct ComposerBar {
    pub root: gtk::Box,
    scroll: gtk::ScrolledWindow,
    view: gtk::TextView,
    buffer: gtk::TextBuffer,
    placeholder: gtk::Label,
    paste_button: gtk::Button,
    send_button: gtk::Button,
    syncing: Cell<bool>,
    height: Cell<i32>,
    drag_start_height: Cell<i32>,
    on_send: Callback<bool>,
    on_close: CloseCallback,
    on_change: Callback<String>,
    on_focus_enter: CloseCallback,
}

impl ComposerBar {
    pub fn new() -> Rc<Self> {
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .hexpand(true)
            .vexpand(false)
            .visible(false)
            .css_classes(["pytty-composer"])
            .build();

        let grip = gtk::Box::builder()
            .height_request(GRIP_HEIGHT)
            .hexpand(true)
            .css_classes(["pytty-composer-grip"])
            .tooltip_text("Drag to resize composer")
            .build();
        grip.set_cursor_from_name(Some("ns-resize"));

        let buffer = gtk::TextBuffer::new(None);
        let view = gtk::TextView::builder()
            .buffer(&buffer)
            .wrap_mode(gtk::WrapMode::WordChar)
            .accepts_tab(true)
            .left_margin(12)
            .right_margin(12)
            .top_margin(8)
            .bottom_margin(8)
            .hexpand(true)
            .vexpand(true)
            .css_classes(["pytty-composer-view", "monospace"])
            .build();
        view.update_property(&[gtk::accessible::Property::Label("Composer editor")]);

        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .min_content_height(MIN_HEIGHT)
            .height_request(DEFAULT_HEIGHT)
            .hexpand(true)
            .vexpand(false)
            .child(&view)
            .css_classes(["pytty-composer-scroll"])
            .build();

        let placeholder = gtk::Label::builder()
            .label("Compose message...")
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Start)
            .can_target(false)
            .css_classes(["pytty-composer-placeholder", "monospace"])
            .build();

        let editor_overlay = gtk::Overlay::builder().child(&scroll).build();
        editor_overlay.add_overlay(&placeholder);

        let hint = gtk::Label::builder()
            .label("Enter: newline   Ctrl+Enter: send   Alt+Enter: paste   Esc: close")
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .width_chars(0)
            .hexpand(true)
            .xalign(0.0)
            .css_classes(["dim-label", "pytty-composer-hint"])
            .build();

        let paste_button = gtk::Button::builder()
            .label("Paste")
            .tooltip_text("Paste text without pressing Enter (Alt+Enter)")
            .focus_on_click(false)
            .sensitive(false)
            .css_classes(["flat"])
            .build();

        let send_button = gtk::Button::builder()
            .label("Send")
            .tooltip_text("Send message and press Enter (Ctrl+Enter)")
            .focus_on_click(false)
            .sensitive(false)
            .css_classes(["suggested-action"])
            .build();

        let close_button = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text("Close composer (Esc; keeps draft)")
            .focus_on_click(false)
            .css_classes(["flat", "circular"])
            .build();
        close_button.update_property(&[gtk::accessible::Property::Label("Close composer")]);

        let footer = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .css_classes(["pytty-composer-footer"])
            .build();
        footer.append(&hint);
        footer.append(&paste_button);
        footer.append(&send_button);
        footer.append(&close_button);

        root.append(&grip);
        root.append(&editor_overlay);
        root.append(&footer);

        let bar = Rc::new(Self {
            root: root.clone(),
            scroll: scroll.clone(),
            view: view.clone(),
            buffer: buffer.clone(),
            placeholder,
            paste_button: paste_button.clone(),
            send_button: send_button.clone(),
            syncing: Cell::new(false),
            height: Cell::new(DEFAULT_HEIGHT),
            drag_start_height: Cell::new(DEFAULT_HEIGHT),
            on_send: Rc::new(RefCell::new(None)),
            on_close: Rc::new(RefCell::new(None)),
            on_change: Rc::new(RefCell::new(None)),
            on_focus_enter: Rc::new(RefCell::new(None)),
        });

        // Update placeholder, button sensitivity, and draft callback on text changes.
        buffer.connect_changed(glib::clone!(
            #[weak]
            bar,
            move |_| {
                let text = bar.text();
                bar.sync_empty_state(&text);
                if !bar.syncing.get()
                    && let Some(cb) = bar.on_change.borrow().as_ref()
                {
                    cb(text);
                }
            }
        ));

        // Dragging the top grip resizes the docked editor height smoothly.
        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin(glib::clone!(
            #[weak]
            bar,
            move |_, _, _| {
                bar.drag_start_height.set(bar.height.get());
            }
        ));
        drag.connect_drag_update(glib::clone!(
            #[weak]
            bar,
            move |_, _, dy| {
                let max_h = bar
                    .root
                    .parent()
                    .map_or(300, |p| (p.height() / 2).max(MIN_HEIGHT));
                let next =
                    (bar.drag_start_height.get() - dy.round() as i32).clamp(MIN_HEIGHT, max_h);
                if bar.height.replace(next) != next {
                    bar.scroll.set_height_request(next);
                }
            }
        ));
        grip.add_controller(drag);

        paste_button.connect_clicked(glib::clone!(
            #[weak]
            bar,
            move |_| bar.trigger_send(false)
        ));
        send_button.connect_clicked(glib::clone!(
            #[weak]
            bar,
            move |_| bar.trigger_send(true)
        ));
        close_button.connect_clicked(glib::clone!(
            #[weak]
            bar,
            move |_| bar.trigger_close()
        ));

        // Key handling on the TextView in capture phase so Submit / Paste / Close and lnxmac
        // Cmd+C/V/A shortcuts never leak or get swallowed.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(glib::clone!(
            #[weak]
            bar,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |ctl, keyval, _, mods| {
                let is_enter = matches!(keyval, gdk::Key::Return | gdk::Key::KP_Enter);
                let clean_mods = mods
                    & (gdk::ModifierType::CONTROL_MASK
                        | gdk::ModifierType::ALT_MASK
                        | gdk::ModifierType::SUPER_MASK
                        | gdk::ModifierType::SHIFT_MASK);

                if keyval == gdk::Key::Escape && clean_mods.is_empty() {
                    bar.trigger_close();
                    return glib::Propagation::Stop;
                }
                if is_enter && clean_mods == gdk::ModifierType::CONTROL_MASK {
                    bar.trigger_send(true);
                    return glib::Propagation::Stop;
                }
                if is_enter && clean_mods == gdk::ModifierType::ALT_MASK {
                    bar.trigger_send(false);
                    return glib::Propagation::Stop;
                }

                // Route configured clipboard/selection actions (such as lnxmac's Cmd+C/V/A ->
                // Ctrl+Shift+C/V/A) to GtkTextView rather than the terminal.
                if let Some(event) = ctl
                    .current_event()
                    .and_then(|e| e.downcast::<gdk::KeyEvent>().ok())
                {
                    let key = keys::key_event(&event, KeyAction::Press);
                    if let Some(action) = with_ws(|ws| ws.lookup_key(&key)) {
                        match action {
                            Action::Copy => {
                                bar.view.emit_by_name::<()>("copy-clipboard", &[]);
                                return glib::Propagation::Stop;
                            }
                            Action::Paste => {
                                bar.view.emit_by_name::<()>("paste-clipboard", &[]);
                                return glib::Propagation::Stop;
                            }
                            Action::SelectAll => {
                                let (start, end) = bar.buffer.bounds();
                                bar.buffer.select_range(&start, &end);
                                return glib::Propagation::Stop;
                            }
                            _ => {}
                        }
                    }
                }
                glib::Propagation::Proceed
            }
        ));
        view.add_controller(keys);

        let focus = gtk::EventControllerFocus::new();
        focus.connect_enter(glib::clone!(
            #[weak]
            bar,
            move |_| {
                if let Some(cb) = bar.on_focus_enter.borrow().as_ref() {
                    cb();
                }
            }
        ));
        view.add_controller(focus);

        bar
    }

    pub fn connect_callbacks(
        &self,
        on_send: impl Fn(bool) + 'static,
        on_close: impl Fn() + 'static,
        on_change: impl Fn(String) + 'static,
        on_focus_enter: impl Fn() + 'static,
    ) {
        self.on_send.replace(Some(Box::new(on_send)));
        self.on_close.replace(Some(Box::new(on_close)));
        self.on_change.replace(Some(Box::new(on_change)));
        self.on_focus_enter.replace(Some(Box::new(on_focus_enter)));
    }

    pub fn text(&self) -> String {
        let (start, end) = self.buffer.bounds();
        self.buffer.text(&start, &end, true).into()
    }

    pub fn set_text(&self, text: &str) {
        if self.text() == text {
            return;
        }
        self.syncing.set(true);
        self.buffer.set_text(text);
        let end = self.buffer.end_iter();
        self.buffer.place_cursor(&end);
        self.sync_empty_state(text);
        self.syncing.set(false);
    }

    pub fn set_visible(&self, visible: bool) {
        self.root.set_visible(visible);
    }

    pub fn is_visible(&self) -> bool {
        self.root.is_visible()
    }

    pub fn grab_focus(&self) {
        self.view.grab_focus();
    }

    pub fn contains(&self, widget: &gtk::Widget) -> bool {
        widget == self.root.upcast_ref::<gtk::Widget>() || widget.is_ancestor(&self.root)
    }

    fn sync_empty_state(&self, text: &str) {
        let has_text = !text.is_empty();
        self.placeholder.set_visible(!has_text);
        self.paste_button.set_sensitive(has_text);
        self.send_button.set_sensitive(has_text);
    }

    fn trigger_send(&self, submit: bool) {
        if self.text().is_empty() {
            return;
        }
        if let Some(cb) = self.on_send.borrow().as_ref() {
            cb(submit);
        }
    }

    fn trigger_close(&self) {
        if let Some(cb) = self.on_close.borrow().as_ref() {
            cb();
        }
    }
}
