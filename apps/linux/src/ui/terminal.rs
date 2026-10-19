//! `TerminalWidget`: one terminal surface. Owns input (keys via the input method, mouse,
//! scroll, drag and drop, clipboard) and draws the renderer's texture in `snapshot`.
//!
//! Redraws are frame-clock driven: `queue_frame` installs a one-shot tick callback only when
//! something is dirty, so an idle terminal costs nothing. The pane wraps this widget in a
//! `GtkGraphicsOffload`, so once the renderer hands over dmabuf textures they can go straight
//! to a compositor subsurface.

use std::cell::{Cell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, gio, glib, graphene, gsk, pango};

use super::placeholder::{CellPos, Placeholder};
use crate::shell;

const DEFAULT_COLS: f64 = 80.0;
const DEFAULT_ROWS: f64 = 24.0;
const PADDING: f64 = 6.0;
const MIN_FONT_POINTS: f64 = 4.0;

/// Interim colours until the core resolves them into a `kukka_frame::Frame`.
struct Palette {
    bg: gdk::RGBA,
    fg: gdk::RGBA,
    cursor: gdk::RGBA,
    selection: gdk::RGBA,
    dim: gdk::RGBA,
}

impl Palette {
    fn current() -> Self {
        let rgba = |r, g, b, a| gdk::RGBA::new(r, g, b, a);
        if adw::StyleManager::default().is_dark() {
            Self {
                bg: rgba(0.118, 0.118, 0.118, 1.0),
                fg: rgba(0.92, 0.92, 0.92, 1.0),
                cursor: rgba(0.92, 0.92, 0.92, 1.0),
                selection: rgba(0.21, 0.52, 0.89, 0.45),
                dim: rgba(0.118, 0.118, 0.118, 0.4),
            }
        } else {
            Self {
                bg: rgba(1.0, 1.0, 1.0, 1.0),
                fg: rgba(0.14, 0.14, 0.14, 1.0),
                cursor: rgba(0.14, 0.14, 0.14, 1.0),
                selection: rgba(0.21, 0.52, 0.89, 0.3),
                dim: rgba(1.0, 1.0, 1.0, 0.4),
            }
        }
    }
}

mod imp {
    use super::*;

    #[derive(Default, glib::Properties)]
    #[properties(wrapper_type = super::TerminalWidget)]
    pub struct TerminalWidget {
        /// Window/tab title (OSC 0/2 once the core is connected).
        #[property(get, set)]
        pub title: RefCell<String>,
        /// Pango font description string, e.g. "Monospace 11".
        #[property(get, set = Self::set_font)]
        pub font: RefCell<String>,
        /// Draw a veil over this pane while it is not `active`.
        #[property(get, set = Self::set_dim_inactive)]
        pub dim_inactive: Cell<bool>,
        /// The focused pane of its tab (or the only one); set by `TabContent`.
        #[property(get, set = Self::set_active)]
        pub active: Cell<bool>,
        /// Font zoom relative to `font`, in points.
        pub zoom: Cell<f64>,
        pub im: RefCell<Option<gtk::IMMulticontext>>,
        /// `Some` while the input method filters a key press: collects text it commits for it.
        pub key_commit: RefCell<Option<String>>,
        pub preedit: RefCell<Option<(String, pango::AttrList)>>,
        pub session: RefCell<Placeholder>,
        /// Selection in (col, row) screen cells: anchor and head.
        pub selection: Cell<Option<(CellPos, CellPos)>>,
        /// Latest frame from the renderer; `None` until a renderer is attached.
        pub texture: RefCell<Option<gdk::Texture>>,
        pub dirty: Cell<bool>,
        pub tick: RefCell<Option<gtk::TickCallbackId>>,
        pub context_menu: RefCell<Option<gtk::PopoverMenu>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TerminalWidget {
        const NAME: &'static str = "KukkaTerminalWidget";
        type Type = super::TerminalWidget;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("terminal");
            klass.set_accessible_role(gtk::AccessibleRole::Terminal);
        }
    }

    #[glib::derived_properties]
    impl ObjectImpl for TerminalWidget {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_focusable(true);
            obj.set_focus_on_click(true);
            obj.set_overflow(gtk::Overflow::Hidden);
            obj.set_cursor_from_name(Some("text"));
            obj.set_title("Terminal");
            obj.setup_input_method();
            obj.setup_controllers();
            obj.setup_context_menu();
            adw::StyleManager::default().connect_dark_notify(glib::clone!(
                #[weak]
                obj,
                move |_| obj.queue_frame()
            ));
        }

        fn dispose(&self) {
            if let Some(menu) = self.context_menu.take() {
                menu.unparent();
            }
        }
    }

    impl WidgetImpl for TerminalWidget {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let (cw, ch) = self.obj().cell_size();
            let (cells, min_cells) = match orientation {
                gtk::Orientation::Horizontal => (cw * DEFAULT_COLS, cw * 10.0),
                _ => (ch * DEFAULT_ROWS, ch * 3.0),
            };
            let px = |v: f64| (v + 2.0 * PADDING).ceil() as i32;
            (px(min_cells), px(cells), -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            // Phase 2: session.resize(cols, rows) + renderer.resize(width * scale, height * scale).
            self.obj().queue_frame();
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let bounds = graphene::Rect::new(0.0, 0.0, obj.width() as f32, obj.height() as f32);
            let palette = Palette::current();
            match self.texture.borrow().as_ref() {
                Some(texture) => snapshot.append_texture(texture, &bounds),
                None => obj.snapshot_placeholder(snapshot, &bounds, &palette),
            }
            if self.dim_inactive.get() && !self.active.get() {
                snapshot.append_color(&palette.dim, &bounds);
            }
        }
    }

    impl TerminalWidget {
        fn set_font(&self, font: String) {
            self.font.replace(font);
            let obj = self.obj();
            obj.queue_resize();
            obj.queue_frame();
        }

        fn set_dim_inactive(&self, dim: bool) {
            self.dim_inactive.set(dim);
            self.obj().queue_frame();
        }

        fn set_active(&self, active: bool) {
            self.active.set(active);
            self.obj().queue_frame();
        }
    }
}

glib::wrapper! {
    pub struct TerminalWidget(ObjectSubclass<imp::TerminalWidget>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for TerminalWidget {
    fn default() -> Self {
        glib::Object::builder()
            .property("font", "Monospace 11")
            .build()
    }
}

impl TerminalWidget {
    /// Schedules a render on the next frame clock tick. Cheap to call repeatedly.
    pub fn queue_frame(&self) {
        let imp = self.imp();
        imp.dirty.set(true);
        if imp.tick.borrow().is_some() {
            return;
        }
        let id = self.add_tick_callback(|term, _clock| {
            let imp = term.imp();
            imp.tick.borrow_mut().take();
            if imp.dirty.replace(false) {
                // Phase 2: renderer.render(session.frame()) -> imp.texture.
                term.queue_draw();
            }
            glib::ControlFlow::Break
        });
        imp.tick.replace(Some(id));
    }

    /// Writes bytes to the session (the PTY, once the core is connected).
    pub fn write(&self, bytes: &[u8]) {
        self.imp().session.borrow_mut().write(bytes);
        self.imp().selection.set(None);
        self.queue_frame();
    }

    /// Pastes text as the user would; bracketed paste and paste warnings belong to the core.
    pub fn paste_text(&self, text: &str) {
        self.write(text.as_bytes());
    }

    pub fn paste_clipboard(&self, clipboard: gdk::Clipboard) {
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = term)]
            self,
            async move {
                if let Ok(Some(text)) = clipboard.read_text_future().await {
                    term.paste_text(&text);
                }
            }
        ));
    }

    pub fn paste(&self) {
        self.paste_clipboard(self.clipboard());
    }

    pub fn selected_text(&self) -> Option<String> {
        let (a, b) = self.imp().selection.get()?;
        Some(self.imp().session.borrow().text_between(a, b, self.rows()))
    }

    pub fn copy(&self) {
        if let Some(text) = self.selected_text() {
            self.clipboard().set_text(&text);
        }
    }

    pub fn select_all(&self) {
        let rows = self.rows();
        let last = self
            .imp()
            .session
            .borrow()
            .visible(rows)
            .len()
            .saturating_sub(1);
        self.imp()
            .selection
            .set(Some(((0, 0), (usize::MAX / 2, last))));
        self.publish_primary();
        self.queue_frame();
    }

    /// Adjusts font zoom by `delta` points; `None` resets it.
    pub fn zoom_font(&self, delta: Option<f64>) {
        let imp = self.imp();
        imp.zoom.set(delta.map_or(0.0, |d| imp.zoom.get() + d));
        self.queue_resize();
        self.queue_frame();
    }

    fn font_description(&self) -> pango::FontDescription {
        let mut desc = pango::FontDescription::from_string(&self.imp().font.borrow());
        let base = match desc.size() {
            0 => 11.0,
            size => f64::from(size) / f64::from(pango::SCALE),
        };
        let points = (base + self.imp().zoom.get()).max(MIN_FONT_POINTS);
        desc.set_size((points * f64::from(pango::SCALE)) as i32);
        desc
    }

    /// Cell width and height in logical pixels.
    fn cell_size(&self) -> (f64, f64) {
        let metrics = self
            .pango_context()
            .metrics(Some(&self.font_description()), None);
        let scale = f64::from(pango::SCALE);
        (
            f64::from(metrics.approximate_digit_width()) / scale,
            f64::from(metrics.height()) / scale,
        )
    }

    fn rows(&self) -> usize {
        let (_, ch) = self.cell_size();
        ((f64::from(self.height()) - 2.0 * PADDING) / ch)
            .floor()
            .max(1.0) as usize
    }

    /// Screen cell under a point in widget coordinates.
    fn cell_at(&self, x: f64, y: f64) -> CellPos {
        let (cw, ch) = self.cell_size();
        let col = ((x - PADDING) / cw).floor().max(0.0) as usize;
        let row = ((y - PADDING) / ch).floor().max(0.0) as usize;
        (col, row.min(self.rows() - 1))
    }

    fn publish_primary(&self) {
        if let Some(text) = self.selected_text().filter(|t| !t.is_empty()) {
            self.primary_clipboard().set_text(&text);
        }
    }

    fn im(&self) -> gtk::IMMulticontext {
        self.imp()
            .im
            .borrow()
            .clone()
            .expect("set up in constructed")
    }

    fn setup_input_method(&self) {
        let im = gtk::IMMulticontext::new();
        im.set_client_widget(Some(self));
        im.set_use_preedit(true);
        im.connect_commit(glib::clone!(
            #[weak(rename_to = term)]
            self,
            move |_, text| {
                // Commits during `filter_keypress` belong to that key event; others (async IMEs,
                // on-screen keyboards) are plain text input.
                let mut pending = term.imp().key_commit.borrow_mut();
                match pending.as_mut() {
                    Some(buf) => buf.push_str(text),
                    None => {
                        drop(pending);
                        term.write(text.as_bytes());
                    }
                }
            }
        ));
        im.connect_preedit_changed(glib::clone!(
            #[weak(rename_to = term)]
            self,
            move |im| {
                let (text, attrs, _cursor) = im.preedit_string();
                attrs.insert(pango::AttrInt::new_underline(pango::Underline::Single));
                term.imp()
                    .preedit
                    .replace((!text.is_empty()).then(|| (text.to_string(), attrs)));
                term.queue_frame();
            }
        ));
        im.connect_preedit_end(glib::clone!(
            #[weak(rename_to = term)]
            self,
            move |_| {
                term.imp().preedit.replace(None);
                term.queue_frame();
            }
        ));
        self.imp().im.replace(Some(im));
    }

    fn on_key(
        &self,
        controller: &gtk::EventControllerKey,
        keyval: gdk::Key,
        state: gdk::ModifierType,
    ) -> glib::Propagation {
        let Some(event) = controller.current_event() else {
            return glib::Propagation::Proceed;
        };
        let imp = self.imp();
        imp.key_commit.replace(Some(String::new()));
        let filtered = self.im().filter_keypress(&event);
        let committed = imp.key_commit.take().unwrap_or_default();
        if event.event_type() == gdk::EventType::KeyRelease {
            // Phase 2: release events for the kitty keyboard protocol.
            return glib::Propagation::Proceed;
        }
        if !committed.is_empty() {
            self.write(committed.as_bytes());
            return glib::Propagation::Stop;
        }
        if filtered || imp.preedit.borrow().is_some() {
            // The input method is composing (dead key, CJK preedit).
            return glib::Propagation::Stop;
        }
        match legacy_key_bytes(keyval, state) {
            Some(bytes) => {
                self.write(&bytes);
                glib::Propagation::Stop
            }
            None => glib::Propagation::Proceed,
        }
    }

    fn setup_controllers(&self) {
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = term)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |ctl, keyval, _keycode, state| term.on_key(ctl, keyval, state)
        ));
        keys.connect_key_released(glib::clone!(
            #[weak(rename_to = term)]
            self,
            move |ctl, keyval, _keycode, state| {
                term.on_key(ctl, keyval, state);
            }
        ));
        self.add_controller(keys);

        let focus = gtk::EventControllerFocus::new();
        focus.connect_enter(glib::clone!(
            #[weak(rename_to = term)]
            self,
            move |_| {
                term.im().focus_in();
                term.queue_frame();
            }
        ));
        focus.connect_leave(glib::clone!(
            #[weak(rename_to = term)]
            self,
            move |_| {
                term.im().focus_out();
                term.queue_frame();
            }
        ));
        self.add_controller(focus);

        let click = gtk::GestureClick::builder().button(0).build();
        click.connect_pressed(glib::clone!(
            #[weak(rename_to = term)]
            self,
            move |gesture, _n_press, x, y| {
                term.grab_focus();
                match gesture.current_button() {
                    gdk::BUTTON_MIDDLE => term.paste_clipboard(term.primary_clipboard()),
                    gdk::BUTTON_SECONDARY => term.popup_context_menu(x, y),
                    _ => {}
                }
            }
        ));
        self.add_controller(click);

        let drag = gtk::GestureDrag::builder()
            .button(gdk::BUTTON_PRIMARY)
            .build();
        drag.connect_drag_begin(glib::clone!(
            #[weak(rename_to = term)]
            self,
            move |_, x, y| {
                let cell = term.cell_at(x, y);
                term.imp().selection.set(Some((cell, cell)));
                term.queue_frame();
            }
        ));
        drag.connect_drag_update(glib::clone!(
            #[weak(rename_to = term)]
            self,
            move |gesture, dx, dy| {
                let (Some((x, y)), Some((anchor, _))) =
                    (gesture.start_point(), term.imp().selection.get())
                else {
                    return;
                };
                term.imp()
                    .selection
                    .set(Some((anchor, term.cell_at(x + dx, y + dy))));
                term.queue_frame();
            }
        ));
        drag.connect_drag_end(glib::clone!(
            #[weak(rename_to = term)]
            self,
            move |_, dx, dy| {
                if dx == 0.0 && dy == 0.0 {
                    term.imp().selection.set(None);
                    term.queue_frame();
                } else {
                    term.publish_primary();
                }
            }
        ));
        self.add_controller(drag);

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        scroll.connect_scroll(glib::clone!(
            #[weak(rename_to = term)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, _dx, dy| {
                // Phase 2: core decides between scrollback and mouse reporting.
                let rows = term.rows();
                term.imp()
                    .session
                    .borrow_mut()
                    .scroll(-(dy * 3.0).round() as isize, rows);
                term.imp().selection.set(None);
                term.queue_frame();
                glib::Propagation::Stop
            }
        ));
        self.add_controller(scroll);

        let drop = gtk::DropTarget::new(glib::Type::INVALID, gdk::DragAction::COPY);
        drop.set_types(&[gdk::FileList::static_type(), glib::Type::STRING]);
        drop.connect_drop(glib::clone!(
            #[weak(rename_to = term)]
            self,
            #[upgrade_or]
            false,
            move |_, value, _, _| {
                if let Ok(files) = value.get::<gdk::FileList>() {
                    let paths: Vec<String> = files
                        .files()
                        .iter()
                        .map(|f| {
                            f.path().map_or_else(
                                || f.uri().to_string(),
                                |p| p.to_string_lossy().into_owned(),
                            )
                        })
                        .collect();
                    term.paste_text(&shell::quote_paths(paths.iter().map(String::as_str)));
                    true
                } else if let Ok(text) = value.get::<String>() {
                    term.paste_text(&text);
                    true
                } else {
                    false
                }
            }
        ));
        self.add_controller(drop);
    }

    fn setup_context_menu(&self) {
        let menu = gio::Menu::new();
        let edit = gio::Menu::new();
        edit.append(Some("_Copy"), Some("win.copy"));
        edit.append(Some("_Paste"), Some("win.paste"));
        edit.append(Some("Select _All"), Some("win.select-all"));
        menu.append_section(None, &edit);
        let panes = gio::Menu::new();
        panes.append(Some("Split _Right"), Some("win.split-right"));
        panes.append(Some("Split _Down"), Some("win.split-down"));
        panes.append(Some("_Zoom Pane"), Some("win.zoom-pane"));
        menu.append_section(None, &panes);
        let close = gio::Menu::new();
        close.append(Some("C_lose Pane"), Some("win.close-pane"));
        menu.append_section(None, &close);

        let popover = gtk::PopoverMenu::from_model(Some(&menu));
        popover.set_parent(self);
        popover.set_has_arrow(false);
        popover.set_halign(gtk::Align::Start);
        self.imp().context_menu.replace(Some(popover));
    }

    fn popup_context_menu(&self, x: f64, y: f64) {
        if let Some(popover) = self.imp().context_menu.borrow().as_ref() {
            popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
            popover.popup();
        }
    }

    fn snapshot_placeholder(
        &self,
        snapshot: &gtk::Snapshot,
        bounds: &graphene::Rect,
        palette: &Palette,
    ) {
        let imp = self.imp();
        snapshot.append_color(&palette.bg, bounds);
        let (cw, ch) = self.cell_size();
        let rows = self.rows();
        let session = imp.session.borrow();
        let lines = session.visible(rows);
        let layout = self.create_pango_layout(None);
        layout.set_font_description(Some(&self.font_description()));

        if let Some((a, b)) = imp.selection.get() {
            for (row, from, to) in session.selection_spans(a, b, rows) {
                let rect = graphene::Rect::new(
                    (PADDING + from as f64 * cw) as f32,
                    (PADDING + row as f64 * ch) as f32,
                    ((to - from) as f64 * cw) as f32,
                    ch as f32,
                );
                snapshot.append_color(&palette.selection, &rect);
            }
        }

        for (row, line) in lines.iter().enumerate() {
            snapshot.save();
            snapshot.translate(&graphene::Point::new(
                PADDING as f32,
                (PADDING + row as f64 * ch) as f32,
            ));
            layout.set_text(line);
            layout.set_attributes(None);
            snapshot.append_layout(&layout, &palette.fg);
            snapshot.restore();
        }

        // Cursor after the last line, with any IME preedit drawn underlined in front of it.
        let Some(last) = lines.last().filter(|_| session.at_bottom()) else {
            return;
        };
        let row = lines.len() - 1;
        let mut x = PADDING + last.chars().count() as f64 * cw;
        let y = PADDING + row as f64 * ch;
        if let Some((text, attrs)) = imp.preedit.borrow().as_ref() {
            layout.set_text(text);
            layout.set_attributes(Some(attrs));
            snapshot.save();
            snapshot.translate(&graphene::Point::new(x as f32, y as f32));
            snapshot.append_color(
                &palette.bg,
                &graphene::Rect::new(0.0, 0.0, layout.pixel_size().0 as f32, ch as f32),
            );
            snapshot.append_layout(&layout, &palette.fg);
            snapshot.restore();
            x += f64::from(layout.pixel_size().0);
        }
        self.im().set_cursor_location(&gdk::Rectangle::new(
            x as i32, y as i32, cw as i32, ch as i32,
        ));
        let cursor = graphene::Rect::new(x as f32, y as f32, cw as f32, ch as f32);
        if self.has_focus() {
            snapshot.append_color(&palette.cursor, &cursor);
        } else {
            let outline = gsk::RoundedRect::from_rect(cursor, 0.0);
            snapshot.append_border(&outline, &[1.0; 4], &[palette.cursor; 4]);
        }
    }
}

/// Minimal legacy encoding for non-text keys, for the placeholder session only.
/// Phase 2 hands key events to `kukka-core`'s encoder (legacy, modifyOtherKeys, kitty).
fn legacy_key_bytes(keyval: gdk::Key, state: gdk::ModifierType) -> Option<Vec<u8>> {
    let bytes: &[u8] = match keyval {
        gdk::Key::Return | gdk::Key::KP_Enter => b"\r",
        gdk::Key::BackSpace => b"\x7f",
        gdk::Key::Tab | gdk::Key::ISO_Left_Tab => b"\t",
        gdk::Key::Escape => b"\x1b",
        gdk::Key::Up => b"\x1b[A",
        gdk::Key::Down => b"\x1b[B",
        gdk::Key::Right => b"\x1b[C",
        gdk::Key::Left => b"\x1b[D",
        _ if state.contains(gdk::ModifierType::CONTROL_MASK) => {
            let c = keyval.to_lower().to_unicode()?;
            return c.is_ascii_alphabetic().then(|| vec![c as u8 & 0x1f]);
        }
        _ => return None,
    };
    Some(bytes.to_vec())
}
