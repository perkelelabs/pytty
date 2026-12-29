//! `TerminalWidget`: the view of one core pane. Feeds keys (through the input method), mouse,
//! scroll and drops to the workspace, and draws the pane's renderer output as a `GdkTexture`.
//!
//! Redraws are frame-clock driven: the core's pane notification calls `queue_frame`, which
//! installs a one-shot tick callback; the tick fills the pane's `Frame`, renders it and swaps
//! the texture. An idle terminal costs nothing: `TRIM_DELAY_MS` after its last frame a pane
//! trims its renderer, `DROP_SPARE_DELAY_MS` after it the pane drops the spare dmabuf, and
//! then no timer runs. Panes sit inside a `GtkGraphicsOffload`, so dmabuf textures can go
//! straight to a compositor subsurface.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::sync::Arc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, glib, graphene};
use pytty_core::{
    ClipboardTarget, Frame, GridSize, KeyAction, KeyEvent, MouseAction, MouseButton, MouseEvent,
    MouseOutcome, MouseShape, PaneId, SELECTION_AUTOSCROLL_INTERVAL, SearchCover, Session,
};

use super::app::{PyTTYApplication, with_ws};
use super::render::PaneRenderer;
use super::touch_scroll::{TouchEnd, TouchScroll, TouchUpdate, TouchpadPinch, TwoFingerUpdate};
use super::{keys, menus};
use crate::a11y_text::{self, Granularity};

/// Screen readers hear at most this often about new output (each update is a diff).
const A11Y_THROTTLE_MS: u64 = 250;

const BLINK_INTERVAL_MS: u64 = 600;

/// A pane that has not rendered for this long trims its renderer (`PaneRenderer::trim`).
/// GTK releases the frames it no longer shows soon (the time is not measured), so by then only the shown
/// frame is held; a pause in typing shorter than this trims nothing.
const TRIM_DELAY_MS: u64 = 1000;

/// A pane that has not rendered for this long drops its spare dmabuf too
/// (`PaneRenderer::drop_spare`), so it keeps only the frame GTK shows. Its next frame creates
/// a buffer again: about 1 ms more for a 4010x3236 pane on radv.
const DROP_SPARE_DELAY_MS: u64 = 30_000;

/// Grace period after `unmap()` before dropping the pane's renderer, resetting its cached
/// `Frame`, and trimming core render state.
const DROP_RENDERER_DELAY_MS: u64 = 20_000;

fn debug_script_active() -> bool {
    static ACTIVE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ACTIVE.get_or_init(|| std::env::var_os("PYTTY_DEBUG_SCRIPT").is_some())
}

/// Minimum frame interval for non-focused panes in an active window (~10 FPS), keeping
/// side-pane spinners from driving continuous GPU and compositor wakeups.
const INACTIVE_PANE_FRAME_MS: u64 = 100;

/// Minimum frame interval while the window itself is unfocused (~4 FPS).
const UNFOCUSED_WINDOW_FRAME_MS: u64 = 250;

/// Retry interval while `Session::fill_frame` holds a frame (DECSET 2026 synchronized output)
/// so a program that forgets to end sync still paints once the core's hold timeout expires.
const RENDER_HOLD_RETRY_MS: u64 = 50;

const MAX_RENDERER_FAILURES: u32 = 2;

/// Touchpad pixels and the glide velocity are multiplied by this for the scrollback, as GTK
/// does for each `GtkScrolledWindow` (`MAGIC_SCROLL_FACTOR`), so the scrollback moves as far
/// as the other applications. Programs with mouse reporting get the pixels unscaled: they
/// multiply each wheel report themselves.
const TOUCHPAD_GAIN: f64 = 2.5;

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
        /// Delayed frame timer for throttled inactive panes / unfocused windows.
        pub throttle: RefCell<Option<glib::SourceId>>,
        /// Short retry timer when `fill_frame` holds back a frame (DECSET 2026).
        pub hold_retry: RefCell<Option<glib::SourceId>>,
        /// Monotonic time of the last rendered frame (for throttling and trim coalescing).
        pub last_render: Cell<Option<std::time::Instant>>,
        /// Ticks the core's glide after the fingers lifted from the touchpad.
        pub glide: RefCell<Option<gtk::TickCallbackId>>,
        pub blink: RefCell<Option<glib::SourceId>>,
        /// Selection autoscroll while a drag holds the pointer above or below the pane.
        pub autoscroll: RefCell<Option<glib::SourceId>>,
        pub blink_on: Cell<bool>,
        pub blink_epoch: Cell<u64>,
        /// Runs `TRIM_DELAY_MS`, then `DROP_SPARE_DELAY_MS`, after the last render.
        pub trim: RefCell<Option<glib::SourceId>>,
        /// Drops the renderer and resets cached frame/render state `DROP_RENDERER_DELAY_MS`
        /// after `unmap()`.
        pub drop_renderer: RefCell<Option<glib::SourceId>>,
        /// Cached background color so `snapshot()` never flashes while the renderer is dropped.
        pub last_background: Cell<pytty_core::frame_types::Rgb>,
        /// Renderer panics so far (see `recover_renderer`).
        pub renderer_failures: Cell<u32>,
        /// `window.dim_inactive_panes`: veil opacity over inactive panes (0 is off).
        pub dim: Cell<f32>,
        pub im: RefCell<Option<gtk::IMMulticontext>>,
        /// `Some` while the input method filters a key press: collects text it commits for it.
        pub key_commit: RefCell<Option<String>>,
        /// Pointer shape last applied (OSC 22 or a hovered link).
        pub shape: Cell<Option<MouseShape>>,
        /// Keycodes currently down, to tell repeats from presses.
        pub held_keys: RefCell<HashSet<u32>>,
        pub button: Cell<Option<MouseButton>>,
        /// Last pointer position in widget coordinates (wheel events need one).
        pub pointer: Cell<(f64, f64)>,
        /// Active fingers touching this pane on a touchscreen (`(sequence, (x, y))`).
        pub touch_points: RefCell<Vec<(gdk::EventSequence, (f64, f64))>>,
        /// Direct touchscreen scrolling / tap / horizontal swipe / pinch-zoom state machine.
        pub touch_scroll: Cell<TouchScroll>,
        /// Two-finger touchpad pinch-to-zoom state machine.
        pub touchpad_pinch: Cell<TouchpadPinch>,
        pub context_menu: RefCell<Option<gtk::PopoverMenu>>,
        pub scale_handler: RefCell<Option<(gdk::Surface, glib::SignalHandlerId)>>,
        /// Screen text, caret and selection as last reported to assistive technologies
        /// (character offsets, from `Session::accessibility_text`).
        pub a11y_text: RefCell<String>,
        pub a11y_caret: Cell<u32>,
        pub a11y_selection: Cell<Option<(u32, u32)>>,
        pub a11y_scheduled: Cell<bool>,
        pub a11y_gen: Cell<Option<u64>>,
        pub a11y_cursor_pos: Cell<Option<(u16, u16)>>,
        pub a11y_has_sel: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TerminalWidget {
        const NAME: &'static str = "PyTTYTerminalWidget";
        type Type = super::TerminalWidget;
        type ParentType = gtk::Widget;
        type Interfaces = (gtk::AccessibleText,);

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
            if let Some(source) = self.autoscroll.take() {
                source.remove();
            }
            if let Some(source) = self.trim.take() {
                source.remove();
            }
            if let Some(source) = self.drop_renderer.take() {
                source.remove();
            }
            if let Some(source) = self.throttle.take() {
                source.remove();
            }
            if let Some(source) = self.hold_retry.take() {
                source.remove();
            }
            if let Some(id) = self.tick.take() {
                id.remove();
            }
            if let (Some(pane), Some(app)) = (self.pane.get(), PyTTYApplication::get()) {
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

        fn map(&self) {
            self.parent_map();
            let obj = self.obj();
            if let Some(source) = self.drop_renderer.take() {
                source.remove();
            }
            if let Some(renderer) = self.renderer.borrow_mut().as_mut() {
                renderer.set_unmapped(false);
            }
            if let (Some(pane), Some(app)) = (self.pane.get(), PyTTYApplication::get()) {
                app.register_terminal(pane, &obj);
            }
            if self.texture.borrow().is_none()
                || self.needs_render.get()
                || self.session.get().is_some_and(|s| s.needs_render())
            {
                obj.queue_frame();
            }
        }

        fn unmap(&self) {
            self.parent_unmap();
            let obj = self.obj();
            if let Some(id) = self.tick.take() {
                id.remove();
            }
            if let Some(source) = self.throttle.take() {
                source.remove();
            }
            if let Some(source) = self.hold_retry.take() {
                source.remove();
            }
            if let Some(source) = self.trim.take() {
                source.remove();
            }
            if let Some(source) = self.blink.take() {
                source.remove();
                if let Some(session) = self.session.get() {
                    session.set_cursor_blink_on(true);
                }
            }
            self.touch_points.borrow_mut().clear();
            self.touch_scroll.set(TouchScroll::default());
            self.touchpad_pinch.set(TouchpadPinch::default());
            // Drop the displayed texture so hidden tabs release their dmabuf buffers
            // immediately instead of holding tens of MiB per hidden tab.
            self.texture.replace(None);
            if let Some(renderer) = self.renderer.borrow_mut().as_mut() {
                renderer.set_unmapped(true);
                renderer.trim();
                renderer.drop_all();
            }
            self.a11y_text.borrow_mut().clear();
            self.a11y_gen.set(None);
            self.a11y_cursor_pos.set(None);
            self.a11y_has_sel.set(false);
            self.needs_render.set(true);
            obj.schedule_drop_renderer();
        }

        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let obj = self.obj();
            let scale = self.scale.get();
            let (cell_w, cell_h) = obj.cell_size_px();
            // The renderer rounds the padding to device pixels on each side.
            let padding = (obj.padding_logical() * scale).round();
            let grid = self.session.get().map(|s| s.pane_size());
            let (cells, min_cells, len) = match orientation {
                gtk::Orientation::Horizontal => (grid.map_or(80, |g| g.cols), 4, cell_w),
                _ => (grid.map_or(24, |g| g.rows), 2, cell_h),
            };
            // Whole logical pixels that hold `n` cells of device pixels at any scale.
            let px =
                |n: u16| ((f64::from(n) * f64::from(len) + 2.0 * padding) / scale).ceil() as i32;
            (px(min_cells), px(cells).max(px(min_cells)), -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            self.obj().update_size();
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let bounds = graphene::Rect::new(0.0, 0.0, obj.width() as f32, obj.height() as f32);
            let background = rgba(self.last_background.get(), 1.0);
            match self.texture.borrow().as_ref() {
                Some(texture) => {
                    // 1:1 texels to device pixels. Not `append_scaled_texture` with nearest
                    // filtering: at any scale but 1 GSK draws that through a logical-size
                    // offscreen, which then gets upscaled (blurry text, lost hairlines).
                    snapshot.append_texture(texture, &obj.device_aligned_rect(texture));
                }
                None => {
                    crate::ui::debug::record_blank();
                    snapshot.append_color(&background, &bounds);
                }
            }
            if !self.active.get() && self.dim.get() > 0.0 {
                snapshot.append_color(
                    &gdk::RGBA::new(
                        background.red(),
                        background.green(),
                        background.blue(),
                        self.dim.get(),
                    ),
                    &bounds,
                );
            }
        }
    }

    /// AT-SPI text of the viewport, as the core builds it for screen readers.
    impl AccessibleTextImpl for TerminalWidget {
        fn contents(&self, start: u32, end: u32) -> Option<glib::Bytes> {
            let text = self.a11y_text.borrow();
            Some(glib::Bytes::from(
                a11y_text::slice(&text, start, end).as_bytes(),
            ))
        }

        fn contents_at(
            &self,
            offset: u32,
            granularity: gtk::AccessibleTextGranularity,
        ) -> Option<(u32, u32, glib::Bytes)> {
            let granularity = match granularity {
                gtk::AccessibleTextGranularity::Character => Granularity::Character,
                gtk::AccessibleTextGranularity::Word => Granularity::Word,
                _ => Granularity::Line,
            };
            let text = self.a11y_text.borrow();
            let (start, end) = a11y_text::boundaries(&text, offset, granularity);
            Some((
                start,
                end,
                glib::Bytes::from(a11y_text::slice(&text, start, end).as_bytes()),
            ))
        }

        fn caret_position(&self) -> u32 {
            self.a11y_caret.get()
        }

        fn selection(&self) -> Vec<gtk::AccessibleTextRange> {
            self.a11y_selection
                .get()
                .map(|(start, end)| {
                    gtk::AccessibleTextRange::new(start as usize, (end - start) as usize)
                })
                .into_iter()
                .collect()
        }

        fn attributes(
            &self,
            _offset: u32,
        ) -> Vec<(gtk::AccessibleTextRange, glib::GString, glib::GString)> {
            Vec::new()
        }

        fn default_attributes(&self) -> Vec<(glib::GString, glib::GString)> {
            Vec::new()
        }
    }

    impl TerminalWidget {
        fn set_active(&self, active: bool) {
            if self.active.replace(active) != active {
                if active {
                    self.obj().flush_throttled_frame();
                }
                self.obj().queue_draw();
            }
        }
    }
}

glib::wrapper! {
    pub struct TerminalWidget(ObjectSubclass<imp::TerminalWidget>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::AccessibleText, gtk::Buildable, gtk::ConstraintTarget;
}

fn rgba(c: pytty_core::frame_types::Rgb, alpha: f32) -> gdk::RGBA {
    gdk::RGBA::new(
        f32::from(c.r) / 255.0,
        f32::from(c.g) / 255.0,
        f32::from(c.b) / 255.0,
        alpha,
    )
}

/// GTK cursor name for the pointer shape the core asks for.
fn cursor_name(shape: MouseShape) -> &'static str {
    match shape {
        MouseShape::Text => "text",
        MouseShape::Pointer => "pointer",
        MouseShape::Crosshair => "crosshair",
        MouseShape::Wait => "wait",
        MouseShape::Progress => "progress",
        MouseShape::Help => "help",
        MouseShape::NotAllowed => "not-allowed",
        MouseShape::Grab => "grab",
        MouseShape::Grabbing => "grabbing",
        MouseShape::Move => "move",
        MouseShape::ColResize => "col-resize",
        MouseShape::RowResize => "row-resize",
        _ => "default",
    }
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
        if let Some(app) = PyTTYApplication::get() {
            app.register_terminal(pane, &term);
        }
        term.imp()
            .last_background
            .set(term.imp().frame.borrow().background);
        term.refresh_dimming();
        term
    }

    pub fn pane(&self) -> Option<PaneId> {
        self.imp().pane.get()
    }

    fn session(&self) -> Option<Arc<Session>> {
        self.imp().session.get().cloned()
    }

    /// Minimum interval between frames for this pane: zero when focused, throttled for
    /// non-focused panes or unfocused windows to save battery and compositor wakeups.
    fn frame_interval(&self) -> Option<std::time::Duration> {
        let win_active = self
            .root()
            .and_downcast::<gtk::Window>()
            .is_some_and(|w| w.is_active());
        if !win_active {
            // Keep scripted headless runs snappy while throttling real background windows.
            if debug_script_active() {
                return None;
            }
            return Some(std::time::Duration::from_millis(UNFOCUSED_WINDOW_FRAME_MS));
        }
        if !self.imp().active.get() {
            return Some(std::time::Duration::from_millis(INACTIVE_PANE_FRAME_MS));
        }
        None
    }

    /// Cancels any throttle delay and renders on the next frame clock tick (e.g. when a
    /// window or pane regains focus).
    pub fn flush_throttled_frame(&self) {
        if let Some(source) = self.imp().throttle.take() {
            source.remove();
            if self.is_mapped() {
                self.install_tick();
            }
        }
    }

    /// Schedules a render on the next frame clock tick (or after the inactive throttle
    /// interval). Cheap to call repeatedly.
    pub fn queue_frame(&self) {
        let imp = self.imp();
        if imp.tick.borrow().is_some() || imp.throttle.borrow().is_some() {
            return;
        }
        if !self.is_mapped() {
            imp.needs_render.set(true);
            return;
        }
        if let Some(interval) = self.frame_interval()
            && let Some(last) = imp.last_render.get()
        {
            let elapsed = last.elapsed();
            if elapsed < interval {
                let delay = interval - elapsed;
                let source = glib::timeout_add_local_once(
                    delay,
                    glib::clone!(
                        #[weak(rename_to = term)]
                        self,
                        move || {
                            term.imp().throttle.take();
                            if term.is_mapped() {
                                term.install_tick();
                            }
                        }
                    ),
                );
                imp.throttle.replace(Some(source));
                return;
            }
        }
        self.install_tick();
    }

    fn install_tick(&self) {
        let imp = self.imp();
        if let Some(source) = imp.hold_retry.take() {
            source.remove();
        }
        if imp.tick.borrow().is_some() {
            return;
        }
        let id = self.add_tick_callback(|term, _clock| {
            term.imp().tick.borrow_mut().take();
            // A panic must not unwind into GTK (that aborts the whole app): contain it to
            // this pane. The default hook has already printed the message.
            let rendered =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| term.render_frame()));
            if rendered.is_err() {
                term.recover_renderer();
            }
            glib::ControlFlow::Break
        });
        imp.tick.replace(Some(id));
    }

    fn schedule_hold_retry(&self) {
        let imp = self.imp();
        if imp.tick.borrow().is_some()
            || imp.throttle.borrow().is_some()
            || imp.hold_retry.borrow().is_some()
        {
            return;
        }
        let source = glib::timeout_add_local_once(
            std::time::Duration::from_millis(RENDER_HOLD_RETRY_MS),
            glib::clone!(
                #[weak(rename_to = term)]
                self,
                move || {
                    term.imp().hold_retry.take();
                    if term.is_mapped() {
                        term.queue_frame();
                    }
                }
            ),
        );
        imp.hold_retry.replace(Some(source));
    }

    /// Saves the renderer's last frame as rendered, before GTK draws it (debug scripts).
    pub fn save_texture(&self, path: &std::path::Path) -> Result<(), glib::BoolError> {
        match self.imp().texture.borrow().as_ref() {
            Some(texture) => texture.save_to_png(path),
            None => Err(glib::bool_error!("no frame yet")),
        }
    }

    /// The pane has drawn at least one frame.
    pub fn has_texture(&self) -> bool {
        self.imp().texture.borrow().is_some()
    }

    /// Returns `(texture, background, inactive_dim_veil, rendered_on_demand)` for an
    /// interactive tab-swipe preview. For mapped panes this clones the existing GPU texture
    /// at zero cost; for unmapped neighbor tabs it renders one fresh frame on demand.
    pub fn swipe_preview(
        &self,
        width_px: u32,
        height_px: u32,
        scale: f64,
    ) -> Option<(gdk::Texture, gdk::RGBA, Option<gdk::RGBA>, bool)> {
        if width_px <= 1 || height_px <= 1 {
            return None;
        }
        let imp = self.imp();
        let dim_veil = |bg: gdk::RGBA| {
            let dim = imp.dim.get();
            (!imp.active.get() && dim > 0.0)
                .then(|| gdk::RGBA::new(bg.red(), bg.green(), bg.blue(), dim))
        };
        if let Some(tex) = imp.texture.borrow().as_ref()
            && imp.size_px.get() == (width_px, height_px)
        {
            let bg = rgba(imp.last_background.get(), 1.0);
            return Some((tex.clone(), bg, dim_veil(bg), false));
        }
        let session = self.session()?;
        if (imp.scale.get() - scale).abs() > 1e-4 {
            imp.scale.set(scale);
            self.rescale_renderer();
        }
        if imp.renderer.borrow().is_none() {
            self.create_renderer();
        }
        let mut renderer_guard = imp.renderer.borrow_mut();
        let renderer = renderer_guard.as_mut()?;
        let scale_f32 = scale as f32;
        if imp.size_px.get() != (width_px, height_px) || imp.needs_resize.take() {
            let padding = self.padding_logical() as f32;
            if let Err(err) = renderer.resize((width_px, height_px), scale_f32, padding) {
                glib::g_warning!("pytty", "swipe preview resize: {err}");
            }
            let (cols, rows) = renderer.grid_size_for((width_px, height_px));
            let (cell_width, cell_height) = renderer.cell_size();
            let pad = (padding * scale_f32).round() as u32;
            let grid = GridSize {
                cols,
                rows,
                cell_width,
                cell_height,
                padding_x: pad,
                padding_y: pad,
            };
            if let Err(err) = session.resize(grid) {
                glib::g_warning!("pytty", "swipe preview session resize: {err}");
            }
            imp.size_px.set((width_px, height_px));
        }
        let mut frame = imp.frame.borrow_mut();
        if session.needs_render() || frame.rows.is_empty() {
            let _ = session.fill_frame(&mut frame);
            imp.last_background.set(frame.background);
        }
        let tex = renderer.render(&frame).ok()?;
        let bg = rgba(imp.last_background.get(), 1.0);
        Some((tex, bg, dim_veil(bg), true))
    }

    /// Hands a pre-rendered swipe-preview texture to this pane on commit so switching tabs
    /// displays the exact frame on tick 0 with zero flicker.
    pub fn install_swipe_texture(&self, texture: gdk::Texture) {
        let imp = self.imp();
        imp.texture.replace(Some(texture));
        imp.needs_render.set(false);
        imp.last_render.set(Some(std::time::Instant::now()));
        self.queue_draw();
        self.schedule_trim();
    }

    /// Reclaims dmabufs rendered for a cancelled neighbor-tab swipe preview.
    pub fn release_swipe_preview(&self) {
        if self.is_mapped() {
            return;
        }
        let imp = self.imp();
        let can_drop = {
            let mut renderer_guard = imp.renderer.borrow_mut();
            match renderer_guard.as_mut() {
                Some(renderer) => {
                    renderer.set_unmapped(true);
                    renderer.trim();
                    renderer.drop_all();
                    !renderer.has_held_dmabufs()
                }
                None => false,
            }
        };
        if can_drop {
            if let Some(source) = imp.drop_renderer.take() {
                source.remove();
            }
            imp.renderer.replace(None);
            *imp.frame.borrow_mut() = Frame::default();
            if let Some(session) = self.session() {
                session.trim_render_state();
            }
        } else {
            self.schedule_drop_renderer();
        }
    }

    /// Called on the main loop when GTK releases a dmabuf while this widget is unmapped.
    pub(super) fn dmabuf_released(&self) {
        let mut renderer_guard = self.imp().renderer.borrow_mut();
        let Some(renderer) = renderer_guard.as_mut() else {
            return;
        };
        if self.is_mapped() {
            renderer.apply_releases();
        } else {
            renderer.drop_all();
        }
    }

    fn schedule_drop_renderer(&self) {
        let imp = self.imp();
        if let Some(source) = imp.drop_renderer.take() {
            source.remove();
        }
        let source = glib::timeout_add_local_once(
            std::time::Duration::from_millis(DROP_RENDERER_DELAY_MS),
            glib::clone!(
                #[weak(rename_to = term)]
                self,
                move || {
                    let imp = term.imp();
                    imp.drop_renderer.take();
                    if term.is_mapped() {
                        return;
                    }
                    imp.renderer.replace(None);
                    *imp.frame.borrow_mut() = Frame::default();
                    if let Some(session) = term.session() {
                        session.trim_render_state();
                    }
                }
            ),
        );
        imp.drop_renderer.replace(Some(source));
    }

    /// A render is scheduled for the next frame.
    pub fn frame_pending(&self) -> bool {
        let imp = self.imp();
        imp.tick.borrow().is_some()
            || imp.throttle.borrow().is_some()
            || imp.hold_retry.borrow().is_some()
    }

    /// The selected text, as it would be copied (tests).
    pub fn selected_text(&self) -> Option<String> {
        self.session()?.selected_text()
    }

    /// Text currently on screen, rows joined with newlines (accessibility, tests).
    pub fn screen_text(&self) -> String {
        self.session()
            .map(|s| s.accessibility_text().text)
            .unwrap_or_default()
    }

    /// Tells assistive technologies what changed on screen, at most every
    /// `A11Y_THROTTLE_MS`, as one replaced range (usually appended output) plus the caret.
    fn schedule_a11y_update(&self) {
        if self.imp().a11y_scheduled.replace(true) {
            return;
        }
        glib::timeout_add_local_once(
            std::time::Duration::from_millis(A11Y_THROTTLE_MS),
            glib::clone!(
                #[weak(rename_to = term)]
                self,
                move || term.update_a11y()
            ),
        );
    }

    fn update_a11y(&self) {
        let imp = self.imp();
        imp.a11y_scheduled.set(false);
        let Some(session) = self.session() else {
            return;
        };
        let content_gen = session.content_generation();
        let cursor_pos = imp.frame.borrow().cursor.map(|c| (c.col, c.row));
        let has_sel = session.has_selection();
        if imp.a11y_gen.get() == Some(content_gen)
            && imp.a11y_cursor_pos.get() == cursor_pos
            && imp.a11y_has_sel.get() == has_sel
            && !has_sel
        {
            return;
        }
        let pane = self.pane();
        let _phase = pytty_core::diagnostics::enter_ui_phase(pytty_core::Op::UiA11yUpdate, pane);
        let start = std::time::Instant::now();
        let a11y = session.accessibility_text();
        let (text, caret) = (a11y.text, a11y.cursor.map(|c| c as u32));
        let selection = a11y.selection.map(|r| (r.start as u32, r.end as u32));
        let change = a11y_text::diff(&imp.a11y_text.borrow(), &text);
        let text_len = text.len();
        imp.a11y_text.replace(text);
        imp.a11y_gen.set(Some(content_gen));
        imp.a11y_cursor_pos.set(cursor_pos);
        imp.a11y_has_sel.set(has_sel);
        if let Some((start, old_end, new_end)) = change {
            if old_end > start {
                self.update_contents(gtk::AccessibleTextContentChange::Remove, start, old_end);
            }
            if new_end > start {
                self.update_contents(gtk::AccessibleTextContentChange::Insert, start, new_end);
            }
        }
        if let Some(caret) = caret
            && imp.a11y_caret.replace(caret) != caret
        {
            self.update_caret_position();
        }
        if imp.a11y_selection.replace(selection) != selection {
            self.update_selection_bound();
        }
        pytty_core::diagnostics::record_op(
            pytty_core::Op::UiA11yUpdate,
            start.elapsed(),
            pane,
            || format!("text_bytes={text_len}"),
        );
    }

    /// Font family/size or padding changed (config reload, zoom): re-rasterize and relayout.
    pub fn reload_font(&self) {
        let font = self.font_config();
        if let Some(renderer) = self.imp().renderer.borrow_mut().as_mut()
            && let Err(err) = renderer.set_font(font)
        {
            glib::g_warning!("pytty", "font: {err}");
        }
        self.imp().needs_resize.set(true);
        self.queue_resize();
        self.queue_frame();
    }

    /// Config reloaded: fonts, padding, dimming and the context menu's shortcuts.
    pub fn config_changed(&self) {
        self.rebuild_context_menu();
        self.appearance_changed();
    }

    /// The pane's profile-dependent font changed or the config was reloaded.
    pub fn appearance_changed(&self) {
        self.refresh_dimming();
        self.reload_font();
    }

    /// Dimming from the config (cheap; no font reload).
    fn refresh_dimming(&self) {
        let dim = with_ws(|ws| ws.config().window.dim_inactive_panes);
        self.imp().dim.set(dim);
        self.queue_draw();
    }

    /// Simulates an input method commit (debug hooks) or forwards one from the IM: typed
    /// text without a key, so that it scrolls to the bottom and ends the selection as typing.
    /// The text goes past `Workspace::key`, so it ends the wait of a key sequence first, and
    /// it does not go to the program while navigation mode is on.
    pub fn commit_text(&self, text: &str) {
        let (Some(pane), Some(session)) = (self.pane(), self.session()) else {
            return;
        };
        if !with_ws(|ws| ws.text_without_key(pane)) {
            return;
        }
        let event = KeyEvent {
            text: Some(text.to_owned()),
            ..KeyEvent::default()
        };
        if let Err(err) = session.key(&event) {
            glib::g_warning!("pytty", "commit: {err}");
        }
        self.update_blink(&session);
    }

    /// IME pre-edit at the cursor with the caret at `caret` characters (`None` ends
    /// composing); the core puts it in `Frame::preedit` and the renderer draws it.
    pub fn set_preedit(&self, text: Option<&str>, caret: usize) {
        let text = text.filter(|t| !t.is_empty());
        if let Some(session) = self.session() {
            let byte = |t: &str| t.char_indices().nth(caret).map_or(t.len(), |(i, _)| i);
            session.set_preedit(text.map(|t| (t, byte(t))));
            self.update_blink(&session);
        }
        self.queue_frame();
    }

    /// Moves the (scripted) pointer to a cell's centre and hovers it as if the link
    /// modifier were `held`.
    pub fn hover_cell(&self, col: u16, row: u16, held: bool) {
        let ((cw, ch), padding) = (self.cell_size_logical(), self.padding_logical());
        self.imp().pointer.set((
            padding + (f64::from(col) + 0.5) * cw,
            padding + (f64::from(row) + 0.5) * ch,
        ));
        self.update_hover(held);
    }

    /// Ctrl-click on a cell: opens the link there. Returns whether there was one.
    pub fn click_link(&self, col: u16, row: u16) -> bool {
        let Some(pane) = self.pane() else {
            return false;
        };
        with_ws(|ws| ws.open_link(pane, Some(pytty_core::CellPoint { col, row })))
    }

    /// The find panel covers this pane right of `left` and above `bottom` (logical pixels
    /// from the pane's top left corner), or nothing (`None`).
    pub fn set_search_cover(&self, cover: Option<(i32, i32)>) {
        let Some(session) = self.session() else {
            return;
        };
        let scale = self.imp().scale.get();
        let px = |v: i32| (f64::from(v.max(0)) * scale).round() as u32;
        session.set_search_cover(cover.map(|(left, bottom)| SearchCover {
            left: px(left),
            bottom: px(bottom),
        }));
    }

    /// Cell size and padding in logical pixels, for scripted mouse input.
    pub fn cell_geometry(&self) -> ((f64, f64), f64) {
        (self.cell_size_logical(), self.padding_logical())
    }

    pub fn send_mouse(
        &self,
        action: MouseAction,
        button: Option<MouseButton>,
        x: f64,
        y: f64,
        state: gdk::ModifierType,
    ) -> Option<MouseOutcome> {
        let pane = self.pane()?;
        let scale = self.imp().scale.get();
        let event = MouseEvent {
            action,
            button,
            mods: keys::mods(state),
            x: (x * scale) as f32,
            y: (y * scale) as f32,
        };
        if action == MouseAction::Release {
            self.stop_selection_autoscroll();
        }
        match with_ws(|ws| ws.mouse(pane, &event)) {
            Ok(outcome) => {
                if outcome == MouseOutcome::Selection {
                    self.start_selection_autoscroll(pane);
                }
                Some(outcome)
            }
            Err(err) => {
                glib::g_warning!("pytty", "mouse: {err}");
                None
            }
        }
    }

    /// A selection drag left the pointer above or below the pane: the core scrolls on a
    /// timer, as the pointer standing still there sends no events. It stops when a tick
    /// says so (button up, pointer back inside, pane gone), at the release and at dispose.
    fn start_selection_autoscroll(&self, pane: PaneId) {
        let imp = self.imp();
        if imp.autoscroll.borrow().is_some() || !with_ws(|ws| ws.selection_autoscrolling(pane)) {
            return;
        }
        let source = glib::timeout_add_local(
            SELECTION_AUTOSCROLL_INTERVAL,
            glib::clone!(
                #[weak(rename_to = term)]
                self,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move || {
                    let keep = with_ws(|ws| ws.selection_autoscroll_tick(pane))
                        .inspect_err(|err| glib::g_warning!("pytty", "autoscroll: {err}"))
                        .unwrap_or(false);
                    if keep {
                        glib::ControlFlow::Continue
                    } else {
                        // Ended by returning Break: the id must not be removed again.
                        term.imp().autoscroll.take();
                        glib::ControlFlow::Break
                    }
                }
            ),
        );
        imp.autoscroll.replace(Some(source));
    }

    fn stop_selection_autoscroll(&self) {
        if let Some(source) = self.imp().autoscroll.take() {
            source.remove();
        }
    }

    /// The pane's font (its profile's `[font]` at the window's size), mapped by the core.
    fn font_config(&self) -> pytty_render::FontConfig {
        let pane = self.pane();
        with_ws(|ws| match pane {
            Some(pane) => ws.pane_font_config(pane),
            None => ws.config().font_config(ws.config().font.size),
        })
    }

    fn padding_logical(&self) -> f64 {
        f64::from(with_ws(|ws| ws.config().window.padding))
    }

    fn cell_size_logical(&self) -> (f64, f64) {
        let scale = self.imp().scale.get();
        let (cw, ch) = self.cell_size_px();
        (f64::from(cw) / scale, f64::from(ch) / scale)
    }

    /// The cell size in device pixels at the widget's scale.
    fn cell_size_px(&self) -> (u32, u32) {
        if let Some(renderer) = self.imp().renderer.borrow().as_ref() {
            return renderer.cell_size();
        }
        let font = self.font_config();
        let scale = self.imp().scale.get() as f32;
        match pytty_render::cell_metrics(&font, scale) {
            Ok(m) => (m.cell_width, m.cell_height),
            Err(_) => (8, 16),
        }
    }

    /// After a renderer panic: start a fresh renderer, at most `MAX_RENDERER_FAILURES` times;
    /// then keep showing the last frame.
    fn recover_renderer(&self) {
        let imp = self.imp();
        let failures = imp.renderer_failures.get() + 1;
        imp.renderer_failures.set(failures);
        imp.renderer.replace(None);
        if failures > MAX_RENDERER_FAILURES {
            glib::g_critical!(
                "pytty",
                "pane renderer failed {failures} times; this pane stops drawing"
            );
            return;
        }
        glib::g_critical!("pytty", "pane renderer failed; starting a new one");
        self.create_renderer();
        imp.needs_resize.set(true);
        self.queue_frame();
    }

    fn create_renderer(&self) {
        let font = self.font_config();
        let imp = self.imp();
        match PaneRenderer::new(
            (1, 1),
            imp.scale.get() as f32,
            font,
            imp.pane.get(),
            !self.is_mapped(),
        ) {
            Ok(renderer) => {
                glib::g_debug!(
                    "pytty",
                    "pane renderer: {}",
                    if renderer.is_dmabuf() {
                        "dmabuf"
                    } else {
                        "offscreen"
                    }
                );
                imp.renderer.replace(Some(renderer));
                imp.needs_resize.set(true);
            }
            Err(err) => glib::g_critical!("pytty", "cannot create a renderer: {err}"),
        }
    }

    /// Recomputes the device-pixel size from the allocation and the surface scale.
    fn update_size(&self) {
        let imp = self.imp();
        let scale = self
            .native()
            .and_then(|n| n.surface())
            .map_or(f64::from(self.scale_factor()), |s| s.scale());
        let px = |v: i32| (f64::from(v) * scale).round().max(1.0) as u32;
        let size = (px(self.width()), px(self.height()));
        if size != imp.size_px.get() || scale != imp.scale.get() {
            let rescaled = scale != imp.scale.get();
            imp.size_px.set(size);
            imp.scale.set(scale);
            imp.needs_resize.set(true);
            if rescaled {
                self.rescale_renderer();
            }
            self.queue_frame();
        }
    }

    /// The cell size depends on the scale. Give the renderer the new scale now, not at the
    /// next frame: `measure` divides its cell size by the new scale, and a new window takes
    /// its size from that measure (the configured columns and rows).
    fn rescale_renderer(&self) {
        let imp = self.imp();
        if let Some(renderer) = imp.renderer.borrow_mut().as_mut() {
            let padding = self.padding_logical() as f32;
            if let Err(err) = renderer.resize(imp.size_px.get(), imp.scale.get() as f32, padding) {
                glib::g_warning!("pytty", "resize: {err}");
            }
        }
        self.queue_resize();
    }

    /// The frame tick: render, then let the rest of the UI catch up with what changed.
    fn render_frame(&self) {
        let Some(session) = self.session() else {
            return;
        };
        let pane = self.pane();
        let _phase = pytty_core::diagnostics::enter_ui_phase(pytty_core::Op::UiRenderFrame, pane);
        let start = std::time::Instant::now();
        let (changed, rendered_gpu) = self.render(&session);
        if changed {
            self.schedule_a11y_update();
            self.update_im_cursor();
            self.update_pointer_shape(&session);
            if let Some(pane) = pane {
                if let Some(win) = self.root().and_downcast::<super::window::PyTTYWindow>() {
                    win.pane_rendered(pane, &session);
                }
                super::debug::record_frame(pane, start);
            }
        }
        let elapsed = start.elapsed();
        if let Some((gpu_elapsed, dmabuf, gpu_bytes)) = rendered_gpu {
            super::watchdog::record_activity();
            pytty_core::diagnostics::record_op(
                pytty_core::Op::UiRenderFrame,
                elapsed,
                pane,
                || {
                    let (w, h) = self.imp().size_px.get();
                    format!(
                        "{w}x{h} gpu={:.1}ms dmabuf={dmabuf}",
                        gpu_elapsed.as_secs_f64() * 1000.0
                    )
                },
            );
            if let Some(pane) = pane {
                pytty_core::diagnostics::record_pane_render(
                    pane,
                    elapsed,
                    gpu_elapsed,
                    dmabuf,
                    gpu_bytes,
                );
            }
        }
        self.update_blink(&session);
        if self.is_mapped() && session.needs_render() {
            if changed {
                self.queue_frame();
            } else if rendered_gpu.is_none()
                && self.imp().size_px.get().0 > 1
                && self.imp().size_px.get().1 > 1
                && self.imp().renderer.borrow().is_some()
            {
                self.schedule_hold_retry();
            }
        }
    }

    /// Resizes if needed, fills the frame and renders it; returns whether content changed
    /// and, when a frame was rendered, `(gpu_duration, dmabuf, gpu_bytes)`.
    /// Holds the renderer borrowed throughout, so it calls nothing that reads it.
    fn render(&self, session: &Session) -> (bool, Option<(std::time::Duration, bool, u64)>) {
        let imp = self.imp();
        let (width, height) = imp.size_px.get();
        if width <= 1 || height <= 1 {
            return (false, None);
        }
        if imp.renderer.borrow().is_none() {
            self.create_renderer();
        }
        let mut renderer = imp.renderer.borrow_mut();
        let Some(renderer) = renderer.as_mut() else {
            return (false, None);
        };
        let scale = imp.scale.get() as f32;
        if imp.needs_resize.take() {
            let padding = self.padding_logical() as f32;
            if let Err(err) = renderer.resize((width, height), scale, padding) {
                glib::g_warning!("pytty", "resize: {err}");
            }
            let (cols, rows) = renderer.grid_size_for((width, height));
            let (cell_width, cell_height) = renderer.cell_size();
            let pad = (padding * scale).round() as u32;
            let grid = GridSize {
                cols,
                rows,
                cell_width,
                cell_height,
                padding_x: pad,
                padding_y: pad,
            };
            if let Err(err) = session.resize(grid) {
                glib::g_warning!("pytty", "resize: {err}");
            }
            imp.needs_render.set(true);
        }
        let mut frame = imp.frame.borrow_mut();
        let changed = session.needs_render()
            && session.fill_frame(&mut frame).unwrap_or_else(|err| {
                glib::g_warning!("pytty", "frame: {err}");
                false
            });
        if changed {
            imp.last_background.set(frame.background);
        }
        let mut rendered_gpu = None;
        if changed || imp.needs_render.take() {
            let pane = self.pane();
            let _gpu_phase =
                pytty_core::diagnostics::enter_ui_phase(pytty_core::Op::UiGpuRender, pane);
            let gpu_start = std::time::Instant::now();
            let result = renderer.render(&frame);
            let gpu_elapsed = gpu_start.elapsed();
            let dmabuf = renderer.is_dmabuf();
            let gpu_bytes = renderer.gpu_memory_bytes();
            pytty_core::diagnostics::record_op(
                pytty_core::Op::UiGpuRender,
                gpu_elapsed,
                pane,
                || format!("{width}x{height} dmabuf={dmabuf}"),
            );
            rendered_gpu = Some((gpu_elapsed, dmabuf, gpu_bytes));
            match result {
                Ok(texture) => {
                    imp.last_render.set(Some(std::time::Instant::now()));
                    imp.texture.replace(Some(texture));
                    self.queue_draw();
                    self.schedule_trim();
                }
                Err(err) => glib::g_warning!("pytty", "render: {err}"),
            }
        }
        (changed, rendered_gpu)
    }

    /// Ensures the idle cleanup timers (trim, then drop spare) will run once the pane stops
    /// rendering, without removing and recreating a GLib timer on every single frame.
    fn schedule_trim(&self) {
        if self.imp().trim.borrow().is_some() {
            return;
        }
        self.after_idle(TRIM_DELAY_MS, "trim", |term, renderer| {
            if let Some(last) = term.imp().last_render.get() {
                let elapsed = last.elapsed();
                let wait = std::time::Duration::from_millis(TRIM_DELAY_MS);
                if elapsed < wait {
                    let remaining = (wait - elapsed).as_millis().max(1) as u64;
                    term.after_idle(remaining, "trim", |term, renderer| {
                        renderer.trim();
                        term.schedule_drop_spare();
                    });
                    return;
                }
            }
            renderer.trim();
            term.schedule_drop_spare();
        });
    }

    fn schedule_drop_spare(&self) {
        self.after_idle(
            DROP_SPARE_DELAY_MS - TRIM_DELAY_MS,
            "drop spare",
            |term, renderer| {
                if let Some(last) = term.imp().last_render.get()
                    && last.elapsed() < std::time::Duration::from_millis(DROP_SPARE_DELAY_MS)
                {
                    term.schedule_trim();
                    return;
                }
                renderer.drop_spare();
            },
        );
    }

    /// Runs `step` on the renderer `delay_ms` from now, in place of the step that is pending.
    /// The timer holds the pane weakly and neither renders nor draws.
    fn after_idle(
        &self,
        delay_ms: u64,
        name: &'static str,
        step: impl FnOnce(&Self, &mut PaneRenderer) + 'static,
    ) {
        let imp = self.imp();
        if let Some(source) = imp.trim.take() {
            source.remove();
        }
        let source = glib::timeout_add_local_once(
            std::time::Duration::from_millis(delay_ms),
            glib::clone!(
                #[weak(rename_to = term)]
                self,
                move || {
                    let imp = term.imp();
                    imp.trim.take();
                    if let Some(renderer) = imp.renderer.borrow_mut().as_mut() {
                        let (width, height) = imp.size_px.get();
                        log::debug!(
                            "{name} timer fires: pane {} {width}x{height}, dmabuf {}",
                            imp.pane.get().map_or(0, PaneId::get),
                            renderer.is_dmabuf()
                        );
                        step(&term, renderer);
                    }
                }
            ),
        );
        imp.trim.replace(Some(source));
    }

    /// Runs the blink timer only while the cursor blinks and the window has focus, and
    /// restarts the cycle when typing, focus or cursor movement keeps the cursor visible.
    fn update_blink(&self, session: &Session) {
        let imp = self.imp();
        let blinking = self.has_focus() && session.cursor_blinking();
        let epoch = session.cursor_blink_epoch();
        let reset = imp.blink_epoch.replace(epoch) != epoch;
        // Not borrowed while replacing `imp.blink` below.
        let running = imp.blink.borrow().is_some();
        if blinking {
            if running && !reset {
                return;
            }
            if let Some(source) = imp.blink.take() {
                source.remove();
            }
            let was_off = !imp.blink_on.replace(true);
            if was_off {
                session.set_cursor_blink_on(true);
                self.queue_frame();
            }
            let source = glib::timeout_add_local(
                std::time::Duration::from_millis(BLINK_INTERVAL_MS),
                glib::clone!(
                    #[weak(rename_to = term)]
                    self,
                    #[upgrade_or]
                    glib::ControlFlow::Break,
                    move || {
                        let Some(session) = term.session() else {
                            return glib::ControlFlow::Break;
                        };
                        if session.cursor_blink_epoch() != term.imp().blink_epoch.get() {
                            // Returning `Break` removes this source; detach it first so
                            // `update_blink` installs a fresh one without removing it twice.
                            let _ = term.imp().blink.take();
                            term.update_blink(&session);
                            return glib::ControlFlow::Break;
                        }
                        let on = !term.imp().blink_on.get();
                        term.imp().blink_on.set(on);
                        session.set_cursor_blink_on(on);
                        term.queue_frame();
                        glib::ControlFlow::Continue
                    }
                ),
            );
            imp.blink.replace(Some(source));
        } else if running {
            if let Some(source) = imp.blink.take() {
                source.remove();
            }
            imp.blink_on.set(true);
            session.set_cursor_blink_on(true);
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
                        term.commit_text(text);
                    }
                }
            }
        ));
        im.connect_preedit_changed(glib::clone!(
            #[weak(rename_to = term)]
            self,
            move |im| {
                let (text, _attrs, cursor) = im.preedit_string();
                term.set_preedit(Some(&text), usize::try_from(cursor).unwrap_or(0));
            }
        ));
        im.connect_preedit_end(glib::clone!(
            #[weak(rename_to = term)]
            self,
            move |_| term.set_preedit(None, 0)
        ));
        self.imp().im.replace(Some(im));
    }

    fn on_key(
        &self,
        controller: &gtk::EventControllerKey,
        keyval: gdk::Key,
        pressed: bool,
    ) -> glib::Propagation {
        let (Some(pane), Some(event)) = (
            self.pane(),
            controller
                .current_event()
                .and_then(|e| e.downcast::<gdk::KeyEvent>().ok()),
        ) else {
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
        // Pressing or releasing Ctrl over a link shows or hides its underline.
        if matches!(keyval, gdk::Key::Control_L | gdk::Key::Control_R) {
            self.update_hover(pressed);
        }

        // Shortcuts and key sequences first, so a bound key never reaches the input method.
        // It keeps its text: the core gives it to the program when its shortcut cannot run
        // there (a space shortcut in the hotkey window), and Ctrl+Shift+B needs the "B".
        if pressed && with_ws(|ws| ws.key_is_bound_in(pane, &key)) {
            key.text = keys::typed_text(keyval);
            return self.send_key(pane, &key);
        }
        imp.key_commit.replace(Some(String::new()));
        let filtered = self.im().filter_keypress(&event);
        let committed = imp.key_commit.take().unwrap_or_default();
        if filtered {
            // The input method took the key: still composing (dead key, CJK pre-edit), or
            // what it committed is this key's text.
            if committed.is_empty() {
                return glib::Propagation::Stop;
            }
            key.text = Some(committed);
        } else {
            // Not taken: a commit now finished an earlier pre-edit (Return or an arrow key ends
            // a Hangul syllable, ibus), so it goes first, then the key itself.
            if !committed.is_empty() {
                self.commit_text(&committed);
            }
            if pressed {
                key.text = keys::typed_text(keyval);
            }
        }
        self.send_key(pane, &key)
    }

    fn send_key(&self, pane: PaneId, key: &KeyEvent) -> glib::Propagation {
        let result = match with_ws(|ws| ws.key(pane, key)) {
            Ok(true) => glib::Propagation::Stop,
            Ok(false) => glib::Propagation::Proceed,
            Err(err) => {
                glib::g_warning!("pytty", "key: {err}");
                glib::Propagation::Proceed
            }
        };
        if key.action != KeyAction::Release
            && let Some(session) = self.session()
        {
            self.update_blink(&session);
        }
        result
    }

    /// Pointer position of `event` in this widget's coordinates.
    fn event_point(&self, event: &gdk::Event) -> Option<(f64, f64)> {
        let (x, y) = event.position()?;
        let native = self.native()?;
        let (sx, sy) = native.surface_transform();
        let point = native.compute_point(
            self,
            &graphene::Point::new((x - sx) as f32, (y - sy) as f32),
        )?;
        Some((f64::from(point.x()), f64::from(point.y())))
    }

    /// Underlines the link under the pointer while the link modifier (Ctrl) is held, and
    /// shows the pointer shape the core asks for (`Session::mouse_shape`).
    fn update_hover(&self, held: bool) {
        let (Some(pane), Some(session)) = (self.pane(), self.session()) else {
            return;
        };
        let (x, y) = self.imp().pointer.get();
        let scale = self.imp().scale.get();
        let cell = held.then(|| session.cell_at((x * scale) as f32, (y * scale) as f32));
        with_ws(|ws| ws.set_hover(pane, cell));
        self.update_pointer_shape(&session);
    }

    fn update_pointer_shape(&self, session: &Session) {
        let shape = session.mouse_shape();
        if self.imp().shape.replace(Some(shape)) != Some(shape) {
            self.set_cursor_from_name(Some(cursor_name(shape)));
        }
    }

    fn link_modifier_held(&self, state: gdk::ModifierType) -> bool {
        let modifier = with_ws(|ws| ws.link_modifier());
        keys::mods(state).contains(modifier)
    }

    fn on_pointer(&self, event: &gdk::Event) -> glib::Propagation {
        if matches!(
            event.event_type(),
            gdk::EventType::TouchBegin
                | gdk::EventType::TouchUpdate
                | gdk::EventType::TouchEnd
                | gdk::EventType::TouchCancel
        ) {
            return self.on_touch(event);
        }
        if event.event_type() == gdk::EventType::TouchpadPinch {
            return self.on_touchpad_pinch(event);
        }
        let imp = self.imp();
        let button = || {
            event
                .downcast_ref::<gdk::ButtonEvent>()
                .and_then(|b| mouse_button(b.button()))
        };
        let (action, button) = match event.event_type() {
            gdk::EventType::ButtonPress => (MouseAction::Press, button()),
            gdk::EventType::ButtonRelease => (MouseAction::Release, button()),
            gdk::EventType::MotionNotify => (MouseAction::Motion, imp.button.get()),
            gdk::EventType::LeaveNotify => {
                self.update_hover(false);
                return glib::Propagation::Proceed;
            }
            _ => return glib::Propagation::Proceed,
        };
        let Some((x, y)) = self.event_point(event) else {
            return glib::Propagation::Proceed;
        };
        imp.pointer.set((x, y));
        let held = self.link_modifier_held(event.modifier_state());
        if action == MouseAction::Motion {
            self.update_hover(held);
        }
        match action {
            MouseAction::Press => {
                self.grab_focus();
                // Ctrl-click opens the link instead of selecting.
                if held
                    && button == Some(MouseButton::Left)
                    && let (Some(pane), Some(session)) = (self.pane(), self.session())
                {
                    let scale = imp.scale.get();
                    let cell = session.cell_at((x * scale) as f32, (y * scale) as f32);
                    if with_ws(|ws| ws.open_link(pane, Some(cell))) {
                        return glib::Propagation::Stop;
                    }
                }
                // Ctrl and a right click on a file: the menu, also when the program has the mouse.
                if held && button == Some(MouseButton::Right) && self.file_link_at(x, y).is_some() {
                    self.popup_context_menu(x, y);
                    return glib::Propagation::Stop;
                }
                imp.button.set(button);
            }
            MouseAction::Release => imp.button.set(None),
            MouseAction::Motion => {}
        }
        let outcome = self.send_mouse(action, button, x, y, event.modifier_state());
        if let (Some(MouseOutcome::Ignored), MouseAction::Press, Some(pane)) =
            (outcome, action, self.pane())
        {
            match button {
                Some(MouseButton::Right) => self.popup_context_menu(x, y),
                Some(MouseButton::Middle) => {
                    if let Some(app) = PyTTYApplication::get() {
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

    /// Direct touchscreen handling: vertical 1:1 drag + kinetic flick glide, tap to focus/click,
    /// one- or two-finger horizontal swipe to switch tabs, and two-finger pinch to zoom font size.
    /// Returning `Stop` prevents GTK from turning touch drags into emulated mouse selections.
    fn on_touch(&self, event: &gdk::Event) -> glib::Propagation {
        let Some(pane) = self.pane() else {
            return glib::Propagation::Proceed;
        };
        let imp = self.imp();
        let seq = event.event_sequence();
        let time_ms = event.time();
        match event.event_type() {
            gdk::EventType::TouchBegin => {
                let Some((x, y)) = self.event_point(event) else {
                    return glib::Propagation::Proceed;
                };
                self.stop_glide();
                with_ws(|ws| ws.scroll_glide_stop(pane));
                imp.pointer.set((x, y));
                let mut points = imp.touch_points.borrow_mut();
                if let Some(existing) = points.iter_mut().find(|(s, _)| *s == seq) {
                    existing.1 = (x, y);
                } else {
                    points.push((seq, (x, y)));
                }
                let count = points.len();
                if count == 1 {
                    drop(points);
                    let mut touch = imp.touch_scroll.get();
                    touch.begin(x, y, time_ms);
                    imp.touch_scroll.set(touch);
                } else if count == 2 {
                    let (dist, cx, cy) = touch_pair_metrics(points[0].1, points[1].1);
                    drop(points);
                    let mut touch = imp.touch_scroll.get();
                    touch.begin_two_finger(dist, cx, cy);
                    imp.touch_scroll.set(touch);
                } else {
                    // 3+ fingers: end any active swipe/pinch cleanly until fingers lift.
                    drop(points);
                    let mut touch = imp.touch_scroll.get();
                    let was_swipe = touch.end_two_finger();
                    imp.touch_scroll.set(touch);
                    if was_swipe
                        && let Some(win) = self.root().and_downcast::<super::window::PyTTYWindow>()
                    {
                        win.touch_swipe_end();
                    }
                }
                glib::Propagation::Stop
            }
            gdk::EventType::TouchUpdate => {
                let Some((x, y)) = self.event_point(event) else {
                    return glib::Propagation::Stop;
                };
                let mut points = imp.touch_points.borrow_mut();
                let Some(entry) = points.iter_mut().find(|(s, _)| *s == seq) else {
                    return glib::Propagation::Stop;
                };
                entry.1 = (x, y);
                let mut touch = imp.touch_scroll.get();
                if touch.is_two_finger() && points.len() == 2 {
                    let (dist, cx, cy) = touch_pair_metrics(points[0].1, points[1].1);
                    drop(points);
                    let outcome = touch.update_two_finger(dist, cx, cy);
                    imp.touch_scroll.set(touch);
                    match outcome {
                        TwoFingerUpdate::None => {}
                        TwoFingerUpdate::PinchSteps(steps) => {
                            self.apply_font_zoom_steps(pane, steps);
                        }
                        TwoFingerUpdate::SwipeStartPx(offset_px) => {
                            if let Some(win) =
                                self.root().and_downcast::<super::window::PyTTYWindow>()
                            {
                                win.touch_swipe_start(offset_px);
                            }
                        }
                        TwoFingerUpdate::SwipeDeltaPx(delta_px) => {
                            if let Some(win) =
                                self.root().and_downcast::<super::window::PyTTYWindow>()
                            {
                                win.touch_swipe_update(delta_px);
                            }
                        }
                    }
                    return glib::Propagation::Stop;
                }
                if touch.is_multi_touch() || points.len() != 1 {
                    return glib::Propagation::Stop;
                }
                drop(points);
                imp.pointer.set((x, y));
                let outcome = touch.update(x, y, time_ms);
                imp.touch_scroll.set(touch);
                match outcome {
                    TouchUpdate::None => {}
                    TouchUpdate::ScrollPx(px) => {
                        let lines = px / self.cell_size_logical().1;
                        if let Err(err) = with_ws(|ws| ws.scroll(pane, lines)) {
                            glib::g_warning!("pytty", "touch scroll: {err}");
                        }
                    }
                    TouchUpdate::SwipeStartPx(offset_px) => {
                        if let Some(win) = self.root().and_downcast::<super::window::PyTTYWindow>()
                        {
                            win.touch_swipe_start(offset_px);
                        }
                    }
                    TouchUpdate::SwipeDeltaPx(delta_px) => {
                        if let Some(win) = self.root().and_downcast::<super::window::PyTTYWindow>()
                        {
                            win.touch_swipe_update(delta_px);
                        }
                    }
                }
                glib::Propagation::Stop
            }
            gdk::EventType::TouchEnd => {
                let mut points = imp.touch_points.borrow_mut();
                let Some(idx) = points.iter().position(|(s, _)| *s == seq) else {
                    return glib::Propagation::Stop;
                };
                let (_, last_pt) = points.remove(idx);
                let remaining = points.len();
                drop(points);
                let (x, y) = self.event_point(event).unwrap_or(last_pt);
                imp.pointer.set((x, y));
                let mut touch = imp.touch_scroll.get();
                if remaining > 0 {
                    let was_swipe = touch.end_two_finger();
                    imp.touch_scroll.set(touch);
                    if was_swipe
                        && let Some(win) = self.root().and_downcast::<super::window::PyTTYWindow>()
                    {
                        win.touch_swipe_end();
                    }
                    return glib::Propagation::Stop;
                }
                let outcome = touch.end(x, y, time_ms);
                imp.touch_scroll.set(touch);
                match outcome {
                    TouchEnd::None => {}
                    TouchEnd::Tap { x, y } => {
                        self.grab_focus();
                        let state = event.modifier_state();
                        self.send_mouse(MouseAction::Press, Some(MouseButton::Left), x, y, state);
                        self.send_mouse(MouseAction::Release, Some(MouseButton::Left), x, y, state);
                    }
                    TouchEnd::GlidePxPerSec(vel_px) => {
                        self.start_glide(vel_px / self.cell_size_logical().1);
                    }
                    TouchEnd::SwipeEnd => {
                        if let Some(win) = self.root().and_downcast::<super::window::PyTTYWindow>()
                        {
                            win.touch_swipe_end();
                        }
                    }
                }
                glib::Propagation::Stop
            }
            gdk::EventType::TouchCancel => {
                let mut points = imp.touch_points.borrow_mut();
                points.retain(|(s, _)| *s != seq);
                let empty = points.is_empty();
                drop(points);
                let mut touch = imp.touch_scroll.get();
                let was_swipe = if empty {
                    touch.cancel()
                } else {
                    touch.end_two_finger()
                };
                imp.touch_scroll.set(touch);
                if was_swipe
                    && let Some(win) = self.root().and_downcast::<super::window::PyTTYWindow>()
                {
                    win.touch_swipe_end();
                }
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        }
    }

    /// Two-finger touchpad pinch-to-zoom font sizing (`zwp_pointer_gesture_pinch_v1`).
    /// Leaves 3+ finger compositor gestures untouched.
    fn on_touchpad_pinch(&self, event: &gdk::Event) -> glib::Propagation {
        let (Some(pane), Some(pinch_event)) =
            (self.pane(), event.downcast_ref::<gdk::TouchpadEvent>())
        else {
            return glib::Propagation::Proceed;
        };
        if pinch_event.n_fingers() != 2 {
            return glib::Propagation::Proceed;
        }
        let imp = self.imp();
        let mut pinch = imp.touchpad_pinch.get();
        match pinch_event.gesture_phase() {
            gdk::TouchpadGesturePhase::Begin => {
                pinch.begin(pinch_event.pinch_scale());
                imp.touchpad_pinch.set(pinch);
            }
            gdk::TouchpadGesturePhase::Update => {
                let steps = pinch.update(pinch_event.pinch_scale());
                imp.touchpad_pinch.set(pinch);
                if steps != 0 {
                    self.apply_font_zoom_steps(pane, steps);
                }
            }
            gdk::TouchpadGesturePhase::End | gdk::TouchpadGesturePhase::Cancel => {
                pinch.end();
                imp.touchpad_pinch.set(pinch);
            }
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    }

    fn apply_font_zoom_steps(&self, pane: PaneId, steps: i32) {
        if steps == 0 {
            return;
        }
        if let Some(win) = self.root().and_downcast::<super::window::PyTTYWindow>() {
            let action = if steps > 0 {
                "increase_font_size"
            } else {
                "decrease_font_size"
            };
            for _ in 0..steps.unsigned_abs() {
                win.perform(action, Some(pane));
            }
        }
    }

    /// Touchpads report pixels, wheels notches (three lines each, fractional on high-resolution
    /// wheels). The core accumulates fractions and routes it like a wheel (scrollback, mouse
    /// reporting at the last pointer position, or arrow keys on the alternate screen).
    fn on_scroll(&self, controller: &gtk::EventControllerScroll, dy: f64) {
        let Some(pane) = self.pane() else { return };
        let lines = dy * self.lines_per_unit(controller.unit());
        if let Err(err) = with_ws(|ws| ws.scroll(pane, lines)) {
            glib::g_warning!("pytty", "scroll: {err}");
        }
    }

    /// Lines for one unit of a scroll delta, or of a velocity per second.
    fn lines_per_unit(&self, unit: gdk::ScrollUnit) -> f64 {
        match unit {
            gdk::ScrollUnit::Surface => {
                let reported = self
                    .imp()
                    .session
                    .get()
                    .is_some_and(|session| session.wheel_reported());
                let gain = if reported { 1.0 } else { TOUCHPAD_GAIN };
                gain / self.cell_size_logical().1
            }
            _ => 3.0,
        }
    }

    /// The view glides on at `lines_per_second` (negative: up), as after the fingers lift
    /// from a touchpad: the core steps the glide on each frame until it ends.
    pub fn start_glide(&self, lines_per_second: f64) {
        let Some(pane) = self.pane() else { return };
        self.stop_glide();
        if !with_ws(|ws| ws.scroll_glide_start(pane, lines_per_second)) {
            return;
        }
        // The frame clock can be idle now, and its old frame time would make a long first
        // step.
        let last = Cell::new(glib::monotonic_time());
        let id = self.add_tick_callback(move |term, clock| {
            let now = clock.frame_time();
            let dt = u64::try_from(now - last.replace(now)).unwrap_or(0);
            let keep =
                with_ws(|ws| ws.scroll_glide_tick(pane, std::time::Duration::from_micros(dt)))
                    .inspect_err(|err| glib::g_warning!("pytty", "glide: {err}"))
                    .unwrap_or(false);
            if keep {
                glib::ControlFlow::Continue
            } else {
                // Ended by returning Break: the id must not be removed again.
                term.imp().glide.take();
                glib::ControlFlow::Break
            }
        });
        self.imp().glide.replace(Some(id));
    }

    fn stop_glide(&self) {
        if let Some(id) = self.imp().glide.take() {
            id.remove();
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
                // A click on the find bar or a button ends the wait of a key sequence, as a
                // click in a pane does. After this handler: GTK can move the focus while
                // the workspace is borrowed.
                glib::idle_add_local_once(|| with_ws(pytty_core::Workspace::end_key_sequence));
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

        let scroll = gtk::EventControllerScroll::new(
            gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::KINETIC,
        );
        // The fingers touched the touchpad: a glide stops.
        scroll.connect_scroll_begin(glib::clone!(
            #[weak(rename_to = term)]
            self,
            move |_| {
                term.stop_glide();
                if let Some(pane) = term.pane() {
                    with_ws(|ws| ws.scroll_glide_stop(pane));
                }
            }
        ));
        // The fingers lifted: GTK gives their velocity in units per second (its
        // documentation says per millisecond, its code divides by milliseconds and
        // multiplies by 1000).
        scroll.connect_decelerate(glib::clone!(
            #[weak(rename_to = term)]
            self,
            move |ctl, _vel_x, vel_y| term.start_glide(vel_y * term.lines_per_unit(ctl.unit()))
        ));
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
                let (Some(app), Some(pane)) = (PyTTYApplication::get(), term.pane()) else {
                    return false;
                };
                if let Ok(files) = value.get::<gdk::FileList>() {
                    // A name that is not UTF-8 would reach the shell as another name: skip it.
                    let paths: Vec<String> = files
                        .files()
                        .iter()
                        .filter_map(|f| match f.path() {
                            Some(p) => p.to_str().map(str::to_owned),
                            None => Some(f.uri().to_string()),
                        })
                        .collect();
                    if paths.is_empty() {
                        return false;
                    }
                    let dropped =
                        with_ws(|ws| ws.dropped_paths(pane, paths.iter().map(String::as_str)));
                    // Trailing space so typing can continue.
                    app.paste_text_confirmed(pane, &format!("{} ", dropped.text), dropped.confirm);
                } else if let Ok(text) = value.get::<String>() {
                    app.paste_text(pane, &text);
                } else {
                    return false;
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

    /// The file that the link at a point of the widget names.
    fn file_link_at(&self, x: f64, y: f64) -> Option<pytty_core::FileLink> {
        let (pane, session, scale) = (self.pane()?, self.session()?, self.imp().scale.get());
        let cell = session.cell_at((x * scale) as f32, (y * scale) as f32);
        with_ws(|ws| ws.file_link(pane, cell))
    }

    /// The labels of the items for the file at a cell in the context menu, and with `run` it
    /// activates the one with this action (debug scripts).
    pub fn debug_file_menu(&self, col: u16, row: u16, run: Option<&str>) -> Option<Vec<String>> {
        let pane = self.pane()?;
        let link = with_ws(|ws| ws.file_link(pane, pytty_core::CellPoint { col, row }))?;
        let (_, actions) = menus::file_context(pane, &link);
        if let Some(name) = run {
            gtk::gio::prelude::ActionGroupExt::activate_action(&actions, name, None);
        }
        let mut names: Vec<String> = actions
            .list_actions()
            .iter()
            .map(ToString::to_string)
            .collect();
        names.sort_unstable();
        Some(names)
    }

    fn popup_context_menu(&self, x: f64, y: f64) {
        let link = self.file_link_at(x, y);
        if let Some(popover) = self.imp().context_menu.borrow().as_ref() {
            match self.pane().zip(link) {
                Some((pane, link)) => {
                    let (menu, actions) = menus::file_context(pane, &link);
                    self.insert_action_group(menus::FILE_GROUP, Some(&actions));
                    popover.set_menu_model(Some(&menu));
                }
                None => popover.set_menu_model(Some(&menus::terminal_context())),
            }
            popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
            popover.popup();
        }
    }

    /// Where to draw `texture` (rendered at device resolution) so each texel lands on exactly
    /// one device pixel: at fractional scales a widget's origin can fall between device pixels
    /// (a 46 px header at 1.25 puts the pane at 57.5), which a filtered draw would blur. The
    /// origin snaps down to the device grid and the size is the texture's, in logical units.
    fn device_aligned_rect(&self, texture: &gdk::Texture) -> graphene::Rect {
        let scale = self.imp().scale.get();
        let w = (f64::from(texture.width()) / scale) as f32;
        let h = (f64::from(texture.height()) / scale) as f32;
        if scale <= 1.0 {
            return graphene::Rect::new(0.0, 0.0, w, h);
        }
        let origin = self
            .native()
            .and_then(|native| {
                let (sx, sy) = native.surface_transform();
                let p = self.compute_point(&native, &graphene::Point::new(0.0, 0.0))?;
                Some((f64::from(p.x()) + sx, f64::from(p.y()) + sy))
            })
            .unwrap_or((0.0, 0.0));
        // Snap forward (>= 0.0) to the nearest device pixel so the texture rectangle never
        // starts at negative widget coordinates, which can fail GTK's subsurface source-rect
        // containment check under fractional scaling and abort graphics offload.
        let snap = |v: f64| {
            let scaled = v * scale;
            let frac = scaled - scaled.floor();
            if frac < 1e-4 || (1.0 - frac) < 1e-4 {
                0.0
            } else {
                ((scaled.ceil() / scale) - v) as f32
            }
        };
        let x = snap(origin.0);
        let y = snap(origin.1);
        let max_w = (self.width() as f32 - x).max(0.0);
        let max_h = (self.height() as f32 - y).max(0.0);
        graphene::Rect::new(x, y, w.min(max_w), h.min(max_h))
    }

    /// Tells the input method where the cursor (or the pre-edit the renderer draws) is, for
    /// its candidate window.
    fn update_im_cursor(&self) {
        if let Some(at) = self.cursor_rect() {
            self.im().set_cursor_location(&at);
        }
    }

    /// The cell of the cursor (or of the pre-edit the renderer draws), in widget coordinates.
    pub fn cursor_rect(&self) -> Option<gdk::Rectangle> {
        let frame = self.imp().frame.borrow();
        let (col, row) = frame
            .preedit
            .as_ref()
            .map(|p| (p.col, p.row))
            .or(frame.cursor.map(|c| (c.col, c.row)))?;
        let ((cw, ch), padding) = (self.cell_size_logical(), self.padding_logical());
        let x = padding + f64::from(col) * cw;
        let y = padding + f64::from(row) * ch;
        Some(gdk::Rectangle::new(
            x as i32, y as i32, cw as i32, ch as i32,
        ))
    }

    /// `AppUi::BroadcastChooser` (the broadcast shortcut is held down): the core's choices
    /// as a popover menu at the cursor. Rows, titles, check marks and enabled state are the
    /// core's; a pick performs that action on this pane.
    pub fn show_broadcast_chooser(&self) {
        let Some(pane) = self.pane() else { return };
        let (menu, actions) = menus::broadcast_chooser(pane);
        let popover = gtk::PopoverMenu::from_model(Some(&menu));
        popover.insert_action_group(menus::CHOOSER_GROUP, Some(&actions));
        popover.set_parent(self);
        popover.set_has_arrow(false);
        popover.set_halign(gtk::Align::Start);
        let at = self
            .cursor_rect()
            .unwrap_or_else(|| gdk::Rectangle::new(self.width() / 2, self.height() / 2, 1, 1));
        popover.set_pointing_to(Some(&at));
        // One use: gone once closed (after the pick's action has run).
        popover.connect_closed(|popover| {
            let popover = popover.clone();
            glib::idle_add_local_once(move || popover.unparent());
        });
        popover.popup();
    }
}

fn touch_pair_metrics(a: (f64, f64), b: (f64, f64)) -> (f64, f64, f64) {
    let dist = (a.0 - b.0).hypot(a.1 - b.1);
    let cx = (a.0 + b.0) * 0.5;
    let cy = (a.1 + b.1) * 0.5;
    (dist, cx, cy)
}
