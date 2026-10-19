//! `TerminalWidget`: the view of one core pane. Feeds keys (through the input method), mouse,
//! scroll and drops to the workspace, and draws the pane's renderer output as a `GdkTexture`.
//!
//! Redraws are frame-clock driven: the core's pane notification calls `queue_frame`, which
//! installs a one-shot tick callback; the tick fills the pane's `Frame`, renders it and swaps
//! the texture. An idle terminal costs nothing. Panes sit inside a `GtkGraphicsOffload`, so
//! dmabuf textures can go straight to a compositor subsurface.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::sync::Arc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, glib, graphene, pango};
use kukka_core::{
    ClipboardTarget, Frame, GridSize, KeyAction, KeyEvent, MouseAction, MouseButton, MouseEvent, MouseOutcome,
    PaneId, Session,
};

use super::app::{KukkaApplication, with_ws};
use super::render::{self, PaneRenderer};
use super::{keys, menus};
use crate::shell;

const BLINK_INTERVAL_MS: u64 = 600;

mod imp {
    use super::*;

    #[derive(Default, glib::Properties)]
    #[properties(wrapper_type = super::TerminalWidget)]
    pub struct TerminalWidget {
        /// The tab's focused pane (always true for a single pane); others are dimmed.
        #[property(get, set = Self::set_active)]
        pub active: Cell<bool>,
        pub pane: Cell<Option<PaneId>>,
        /// Shared handle to the pane's session: rendering and input that need no workspace
        /// state go straight to it.
        pub session: std::cell::OnceCell<Arc<Session>>,
        pub frame: RefCell<Frame>,
        pub renderer: RefCell<Option<PaneRenderer>>,
        pub texture: RefCell<Option<gdk::Texture>>,
        /// Allocation in device pixels and the surface scale it was computed with.
        pub size_px: Cell<(u32, u32)>,
        pub scale: Cell<f64>,
        pub needs_resize: Cell<bool>,
        pub needs_render: Cell<bool>,
        pub tick: RefCell<Option<gtk::TickCallbackId>>,
        pub blink: RefCell<Option<glib::SourceId>>,
        pub blink_on: Cell<bool>,
        pub im: RefCell<Option<gtk::IMMulticontext>>,
        /// `Some` while the input method filters a key press: collects text it commits for it.
        pub key_commit: RefCell<Option<String>>,
        pub preedit: RefCell<Option<(String, pango::AttrList)>>,
        /// Keycodes currently down, to tell repeats from presses.
        pub held_keys: RefCell<HashSet<u32>>,
        pub button: Cell<Option<MouseButton>>,
        /// Last pointer position in widget coordinates (wheel events need one).
        pub pointer: Cell<(f64, f64)>,
        pub context_menu: RefCell<Option<gtk::PopoverMenu>>,
        pub scale_handler: RefCell<Option<(gdk::Surface, glib::SignalHandlerId)>>,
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
            obj.set_hexpand(true);
            obj.set_vexpand(true);
            self.active.set(true);
            self.scale.set(1.0);
            obj.setup_input_method();
            obj.setup_controllers();
            obj.rebuild_context_menu();
        }

        fn dispose(&self) {
            if let Some(menu) = self.context_menu.take() {
                menu.unparent();
            }
            if let Some(source) = self.blink.take() {
                source.remove();
            }
            if let (Some(pane), Some(app)) = (self.pane.get(), KukkaApplication::get()) {
                app.unregister_terminal(pane, &self.obj());
            }
        }
    }

    impl WidgetImpl for TerminalWidget {
        fn realize(&self) {
            self.parent_realize();
            let obj = self.obj();
            if let Some(surface) = obj.native().and_then(|n| n.surface()) {
                let handler = surface.connect_scale_notify(glib::clone!(
                    #[weak]
                    obj,
                    move |_| obj.update_size()
                ));
                self.scale_handler.replace(Some((surface, handler)));
            }
            obj.update_size();
        }

        fn unrealize(&self) {
            if let Some((surface, handler)) = self.scale_handler.take() {
                surface.disconnect(handler);
            }
            self.parent_unrealize();
        }

        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let obj = self.obj();
            let (cell_w, cell_h) = obj.cell_size_logical();
            let padding = obj.padding_logical();
            let grid = self.session.get().map(|s| s.size());
            let (cells, min_cells, len) = match orientation {
                gtk::Orientation::Horizontal => (grid.map_or(80, |g| g.cols), 4, cell_w),
                _ => (grid.map_or(24, |g| g.rows), 2, cell_h),
            };
            let px = |n: u16| (f64::from(n) * len + 2.0 * padding).ceil() as i32;
            (px(min_cells), px(cells).max(px(min_cells)), -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            self.obj().update_size();
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let bounds = graphene::Rect::new(0.0, 0.0, obj.width() as f32, obj.height() as f32);
            let background = rgba(self.frame.borrow().background, 1.0);
            match self.texture.borrow().as_ref() {
                Some(texture) => snapshot.append_texture(texture, &bounds),
                None => snapshot.append_color(&background, &bounds),
            }
            obj.snapshot_preedit(snapshot);
            if !self.active.get() {
                snapshot.append_color(&gdk::RGBA::new(background.red(), background.green(), background.blue(), 0.4), &bounds);
            }
        }
    }

    impl TerminalWidget {
        fn set_active(&self, active: bool) {
            if self.active.replace(active) != active {
                self.obj().queue_draw();
            }
        }
    }
}

glib::wrapper! {
    pub struct TerminalWidget(ObjectSubclass<imp::TerminalWidget>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

fn rgba(c: kukka_core::frame_types::Rgb, alpha: f32) -> gdk::RGBA {
    gdk::RGBA::new(f32::from(c.r) / 255.0, f32::from(c.g) / 255.0, f32::from(c.b) / 255.0, alpha)
}

fn mouse_button(button: u32) -> Option<MouseButton> {
    Some(match button {
        gdk::BUTTON_PRIMARY => MouseButton::Left,
        gdk::BUTTON_MIDDLE => MouseButton::Middle,
        gdk::BUTTON_SECONDARY => MouseButton::Right,
        8 => MouseButton::Back,
        9 => MouseButton::Forward,
        _ => return None,
    })
}

impl TerminalWidget {
    pub fn new(pane: PaneId) -> Self {
        let term: Self = glib::Object::new();
        term.imp().pane.set(Some(pane));
        if let Some(session) = with_ws(|ws| ws.session_handle(pane)) {
            let _ = term.imp().session.set(session);
        }
        if let Some(app) = KukkaApplication::get() {
            app.register_terminal(pane, &term);
        }
        term.create_renderer();
        term
    }

    pub fn pane(&self) -> Option<PaneId> {
        self.imp().pane.get()
    }

    fn session(&self) -> Option<Arc<Session>> {
        self.imp().session.get().cloned()
    }

    /// Schedules a render on the next frame clock tick. Cheap to call repeatedly.
    pub fn queue_frame(&self) {
        let imp = self.imp();
        if imp.tick.borrow().is_some() {
            return;
        }
        let id = self.add_tick_callback(|term, _clock| {
            term.imp().tick.borrow_mut().take();
            term.render_frame();
            glib::ControlFlow::Break
        });
        imp.tick.replace(Some(id));
    }

    /// A render is scheduled for the next frame.
    pub fn frame_pending(&self) -> bool {
        self.imp().tick.borrow().is_some()
    }

    /// Text currently on screen, rows joined with newlines (tests and debugging).
    pub fn screen_text(&self) -> String {
        let frame = self.imp().frame.borrow();
        frame.rows.iter().map(|row| row.cells.iter().map(|c| c.text.as_str()).collect::<String>()).collect::<Vec<_>>().join("\n")
    }

    /// Font family/size or padding changed (config reload, zoom): re-rasterize and relayout.
    pub fn reload_font(&self) {
        let font = self.font_config();
        if let Some(renderer) = self.imp().renderer.borrow_mut().as_mut()
            && let Err(err) = renderer.set_font(font)
        {
            glib::g_warning!("kukka", "font: {err}");
        }
        self.imp().needs_resize.set(true);
        self.queue_resize();
        self.queue_frame();
    }

    /// Config reloaded: fonts, padding and the shortcuts shown in the context menu.
    pub fn config_changed(&self) {
        self.rebuild_context_menu();
        self.reload_font();
    }

    /// Simulates an input method commit (debug hooks) or forwards one from the IM.
    pub fn commit_text(&self, text: &str) {
        if let Some(session) = self.session() {
            session.write(text.as_bytes());
        }
    }

    /// Shows `text` as IME pre-edit at the cursor (`None` ends composing).
    pub fn set_preedit(&self, text: Option<&str>) {
        let preedit = text.filter(|t| !t.is_empty()).map(|t| {
            let attrs = pango::AttrList::new();
            attrs.insert(pango::AttrInt::new_underline(pango::Underline::Single));
            (t.to_owned(), attrs)
        });
        self.imp().preedit.replace(preedit);
        self.queue_draw();
    }

    /// Cell size and padding in logical pixels, for scripted mouse input.
    pub fn cell_geometry(&self) -> ((f64, f64), f64) {
        (self.cell_size_logical(), self.padding_logical())
    }

    pub fn send_mouse(&self, action: MouseAction, button: Option<MouseButton>, x: f64, y: f64, state: gdk::ModifierType) -> Option<MouseOutcome> {
        let pane = self.pane()?;
        let scale = self.imp().scale.get();
        let event = MouseEvent { action, button, mods: keys::mods(state), x: (x * scale) as f32, y: (y * scale) as f32 };
        match with_ws(|ws| ws.mouse(pane, &event)) {
            Ok(outcome) => Some(outcome),
            Err(err) => {
                glib::g_warning!("kukka", "mouse: {err}");
                None
            }
        }
    }

    fn font_config(&self) -> kukka_render::FontConfig {
        let pane = self.pane();
        with_ws(|ws| {
            let points = pane
                .and_then(|p| ws.window_of(p))
                .and_then(|w| ws.snapshot(w))
                .map_or(ws.config().font.size, |s| s.font_size);
            render::font_config(&ws.config().font, points)
        })
    }

    fn padding_logical(&self) -> f64 {
        f64::from(with_ws(|ws| ws.config().window.padding))
    }

    fn cell_size_logical(&self) -> (f64, f64) {
        let imp = self.imp();
        let scale = imp.scale.get();
        let (cw, ch) = imp.renderer.borrow().as_ref().map_or((8, 16), PaneRenderer::cell_size);
        (f64::from(cw) / scale, f64::from(ch) / scale)
    }

    fn create_renderer(&self) {
        let font = self.font_config();
        match PaneRenderer::new((1, 1), self.imp().scale.get() as f32, font) {
            Ok(renderer) => {
                glib::g_debug!("kukka", "pane renderer: {}", if renderer.is_dmabuf() { "dmabuf" } else { "offscreen" });
                self.imp().renderer.replace(Some(renderer));
            }
            Err(err) => glib::g_critical!("kukka", "cannot create a renderer: {err}"),
        }
    }

    /// Recomputes the device-pixel size from the allocation and the surface scale.
    fn update_size(&self) {
        let imp = self.imp();
        let scale = self.native().and_then(|n| n.surface()).map_or(f64::from(self.scale_factor()), |s| s.scale());
        let px = |v: i32| (f64::from(v) * scale).round().max(1.0) as u32;
        let size = (px(self.width()), px(self.height()));
        if size != imp.size_px.get() || scale != imp.scale.get() {
            imp.size_px.set(size);
            imp.scale.set(scale);
            imp.needs_resize.set(true);
            self.queue_frame();
        }
    }

    fn render_frame(&self) {
        let imp = self.imp();
        let Some(session) = self.session() else { return };
        let (width, height) = imp.size_px.get();
        if width <= 1 || height <= 1 {
            return;
        }
        let mut renderer = imp.renderer.borrow_mut();
        let Some(renderer) = renderer.as_mut() else { return };
        let scale = imp.scale.get() as f32;
        if imp.needs_resize.take() {
            let padding = self.padding_logical() as f32;
            if let Err(err) = renderer.resize((width, height), scale, padding) {
                glib::g_warning!("kukka", "resize: {err}");
            }
            let (cols, rows) = renderer.grid_size_for((width, height));
            let (cell_width, cell_height) = renderer.cell_size();
            let pad = (padding * scale).round() as u32;
            let grid = GridSize { cols, rows, cell_width, cell_height, padding_x: pad, padding_y: pad };
            if let Err(err) = session.resize(grid) {
                glib::g_warning!("kukka", "resize: {err}");
            }
            imp.needs_render.set(true);
        }
        let mut frame = imp.frame.borrow_mut();
        let changed = session.needs_render()
            && session.fill_frame(&mut frame).unwrap_or_else(|err| {
                glib::g_warning!("kukka", "frame: {err}");
                false
            });
        if changed || imp.needs_render.take() {
            match renderer.render(&frame) {
                Ok(texture) => {
                    imp.texture.replace(Some(texture));
                    self.queue_draw();
                }
                Err(err) => glib::g_warning!("kukka", "render: {err}"),
            }
        }
        drop(frame);
        if changed
            && let (Some(pane), Some(win)) = (self.pane(), self.root().and_downcast::<super::window::KukkaWindow>())
        {
            win.pane_rendered(pane, &session);
        }
        self.update_blink(&session);
    }

    /// Runs the blink timer only while the cursor blinks and the window has focus.
    fn update_blink(&self, session: &Session) {
        let imp = self.imp();
        let blinking = self.has_focus() && session.cursor_blinking();
        match (blinking, imp.blink.borrow().is_some()) {
            (true, false) => {
                imp.blink_on.set(true);
                let source = glib::timeout_add_local(
                    std::time::Duration::from_millis(BLINK_INTERVAL_MS),
                    glib::clone!(
                        #[weak(rename_to = term)]
                        self,
                        #[upgrade_or]
                        glib::ControlFlow::Break,
                        move || {
                            let on = !term.imp().blink_on.get();
                            term.imp().blink_on.set(on);
                            if let Some(session) = term.session() {
                                session.set_cursor_blink_on(on);
                            }
                            term.queue_frame();
                            glib::ControlFlow::Continue
                        }
                    ),
                );
                imp.blink.replace(Some(source));
            }
            (false, true) => {
                if let Some(source) = imp.blink.take() {
                    source.remove();
                }
                session.set_cursor_blink_on(true);
            }
            _ => {}
        }
    }

    fn im(&self) -> gtk::IMMulticontext {
        self.imp().im.borrow().clone().expect("set up in constructed")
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
                        term.commit_text(text);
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
                term.imp().preedit.replace((!text.is_empty()).then(|| (text.to_string(), attrs)));
                term.queue_draw();
            }
        ));
        im.connect_preedit_end(glib::clone!(
            #[weak(rename_to = term)]
            self,
            move |_| term.set_preedit(None)
        ));
        self.imp().im.replace(Some(im));
    }

    fn on_key(&self, controller: &gtk::EventControllerKey, keyval: gdk::Key, pressed: bool) -> glib::Propagation {
        let (Some(pane), Some(event)) = (self.pane(), controller.current_event().and_then(|e| e.downcast::<gdk::KeyEvent>().ok())) else {
            return glib::Propagation::Proceed;
        };
        let imp = self.imp();
        let keycode = event.keycode();
        let action = if !pressed {
            imp.held_keys.borrow_mut().remove(&keycode);
            KeyAction::Release
        } else if imp.held_keys.borrow_mut().insert(keycode) {
            KeyAction::Press
        } else {
            KeyAction::Repeat
        };
        let mut key = keys::key_event(&event, action);

        // Shortcuts first, so a bound key never reaches the input method.
        if pressed && with_ws(|ws| ws.lookup_key(&key)).is_some() {
            return self.send_key(pane, &key);
        }
        imp.key_commit.replace(Some(String::new()));
        let filtered = self.im().filter_keypress(&event);
        let committed = imp.key_commit.take().unwrap_or_default();
        if !committed.is_empty() {
            key.text = Some(committed);
        } else if filtered || imp.preedit.borrow().is_some() {
            // The input method is composing (dead key, CJK pre-edit).
            return glib::Propagation::Stop;
        } else if pressed {
            key.text = keys::typed_text(keyval);
        }
        self.send_key(pane, &key)
    }

    fn send_key(&self, pane: PaneId, key: &KeyEvent) -> glib::Propagation {
        match with_ws(|ws| ws.key(pane, key)) {
            Ok(true) => glib::Propagation::Stop,
            Ok(false) => glib::Propagation::Proceed,
            Err(err) => {
                glib::g_warning!("kukka", "key: {err}");
                glib::Propagation::Proceed
            }
        }
    }

    /// Pointer position of `event` in this widget's coordinates.
    fn event_point(&self, event: &gdk::Event) -> Option<(f64, f64)> {
        let (x, y) = event.position()?;
        let native = self.native()?;
        let (sx, sy) = native.surface_transform();
        let point = native.compute_point(self, &graphene::Point::new((x - sx) as f32, (y - sy) as f32))?;
        Some((f64::from(point.x()), f64::from(point.y())))
    }

    fn on_pointer(&self, event: &gdk::Event) -> glib::Propagation {
        let imp = self.imp();
        let button = || event.downcast_ref::<gdk::ButtonEvent>().and_then(|b| mouse_button(b.button()));
        let (action, button) = match event.event_type() {
            gdk::EventType::ButtonPress => (MouseAction::Press, button()),
            gdk::EventType::ButtonRelease => (MouseAction::Release, button()),
            gdk::EventType::MotionNotify => (MouseAction::Motion, imp.button.get()),
            _ => return glib::Propagation::Proceed,
        };
        let Some((x, y)) = self.event_point(event) else {
            return glib::Propagation::Proceed;
        };
        imp.pointer.set((x, y));
        match action {
            MouseAction::Press => {
                self.grab_focus();
                imp.button.set(button);
            }
            MouseAction::Release => imp.button.set(None),
            MouseAction::Motion => {}
        }
        let outcome = self.send_mouse(action, button, x, y, event.modifier_state());
        if let (Some(MouseOutcome::Ignored), MouseAction::Press, Some(pane)) = (outcome, action, self.pane()) {
            match button {
                Some(MouseButton::Right) => self.popup_context_menu(x, y),
                Some(MouseButton::Middle) => {
                    if let Some(app) = KukkaApplication::get() {
                        app.paste_from(pane, ClipboardTarget::Primary);
                    }
                }
                _ => {}
            }
        }
        match action {
            MouseAction::Motion => glib::Propagation::Proceed,
            _ => glib::Propagation::Stop,
        }
    }

    /// Touchpads report pixels, wheels notches (three lines each, fractional on high-resolution
    /// wheels). The core accumulates fractions and routes it like a wheel (scrollback, mouse
    /// reporting at the last pointer position, or arrow keys on the alternate screen).
    fn on_scroll(&self, controller: &gtk::EventControllerScroll, dy: f64) {
        let Some(pane) = self.pane() else { return };
        let lines = match controller.unit() {
            gdk::ScrollUnit::Surface => dy / self.cell_size_logical().1,
            _ => dy * 3.0,
        };
        if let Err(err) = with_ws(|ws| ws.scroll(pane, lines)) {
            glib::g_warning!("kukka", "scroll: {err}");
        }
    }

    fn setup_controllers(&self) {
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = term)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |ctl, keyval, _keycode, _state| term.on_key(ctl, keyval, true)
        ));
        keys.connect_key_released(glib::clone!(
            #[weak(rename_to = term)]
            self,
            move |ctl, keyval, _keycode, _state| {
                term.on_key(ctl, keyval, false);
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
                term.imp().held_keys.borrow_mut().clear();
                term.queue_frame();
            }
        ));
        self.add_controller(focus);

        let pointer = gtk::EventControllerLegacy::new();
        pointer.connect_event(glib::clone!(
            #[weak(rename_to = term)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, event| term.on_pointer(event)
        ));
        self.add_controller(pointer);

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        scroll.connect_scroll(glib::clone!(
            #[weak(rename_to = term)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |ctl, _dx, dy| {
                term.on_scroll(ctl, dy);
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
                let text = if let Ok(files) = value.get::<gdk::FileList>() {
                    let paths: Vec<String> = files
                        .files()
                        .iter()
                        .map(|f| f.path().map_or_else(|| f.uri().to_string(), |p| p.to_string_lossy().into_owned()))
                        .collect();
                    shell::quote_paths(paths.iter().map(String::as_str))
                } else if let Ok(text) = value.get::<String>() {
                    text
                } else {
                    return false;
                };
                if let (Some(app), Some(pane)) = (KukkaApplication::get(), term.pane()) {
                    app.paste_text(pane, &text);
                }
                true
            }
        ));
        self.add_controller(drop);
    }

    fn rebuild_context_menu(&self) {
        if let Some(old) = self.imp().context_menu.take() {
            old.unparent();
        }
        let popover = gtk::PopoverMenu::from_model(Some(&menus::terminal_context()));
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

    /// IME pre-edit, drawn underlined over the cell at the cursor; also tells the input method
    /// where to put its candidate window.
    fn snapshot_preedit(&self, snapshot: &gtk::Snapshot) {
        let imp = self.imp();
        let frame = imp.frame.borrow();
        let Some(cursor) = frame.cursor else { return };
        let ((cw, ch), padding) = (self.cell_size_logical(), self.padding_logical());
        let x = padding + f64::from(cursor.col) * cw;
        let y = padding + f64::from(cursor.row) * ch;
        self.im().set_cursor_location(&gdk::Rectangle::new(x as i32, y as i32, cw as i32, ch as i32));
        let preedit = imp.preedit.borrow();
        let Some((text, attrs)) = preedit.as_ref() else { return };
        let layout = self.create_pango_layout(Some(text));
        let mut font = pango::FontDescription::from_string(&self.font_config().families.first().cloned().unwrap_or_else(|| "Monospace".into()));
        font.set_absolute_size(ch * 0.75 * f64::from(pango::SCALE));
        layout.set_font_description(Some(&font));
        layout.set_attributes(Some(attrs));
        let (width, _) = layout.pixel_size();
        snapshot.save();
        snapshot.translate(&graphene::Point::new(x as f32, y as f32));
        snapshot.append_color(&rgba(frame.background, 1.0), &graphene::Rect::new(0.0, 0.0, width as f32, ch as f32));
        snapshot.append_layout(&layout, &rgba(cursor.color, 1.0));
        snapshot.restore();
    }
}
