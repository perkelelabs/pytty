//! `PyTTYSurface`: one pane's renderer, drawing into the view's `CAMetalLayer`.
//!
//! All GPU work (creating the renderer, resizing, font changes, rendering) happens inside
//! `pytty_surface_draw`, on the frontend's render thread: the renderers of all panes share
//! one wgpu device, and reconfiguring a surface from one thread while another submits work
//! fails in wgpu. The other calls only record what changed.
//!
//! A draw may wait a second for a drawable, so what the main thread calls never takes the
//! draw's lock: the wanted size and font, and the metrics of the last draw, have their own.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use pytty_core::{Frame, GridSize, Session};
use pytty_render::{FontConfig, MetalLayer, Padding, Renderer, SurfaceTarget};

use crate::app::{PyTTYApp, app, pane};
use crate::log_err;

/// Renders one pane. Opaque. `pytty_surface_draw` runs on a render thread (e.g. a display
/// link on its own run loop); `pytty_surface_resize` and `pytty_surface_metrics` from any
/// thread, without waiting for a draw; `pytty_surface_new` and `pytty_surface_set_font_size` on the main thread (they
/// read the config).
pub struct PyTTYSurface {
    session: Arc<Session>,
    /// What the frontend asked for since the last draw. Held only to copy.
    wanted: Mutex<Wanted>,
    /// What the last draw showed. Held only to copy.
    shown: Mutex<Shown>,
    /// The renderer and its frame: held for a whole draw.
    inner: Mutex<Inner>,
    /// When the first frames happened (`Inner::probes` has the same); read without a lock.
    pub(crate) timeline: Arc<crate::latency::Timeline>,
}

/// A draw worth a log entry: frames are missed, and a live resize waits this long.
const SLOW_DRAW: Duration = Duration::from_millis(250);

struct Wanted {
    size: (u32, u32),
    scale: f32,
    font: FontConfig,
    padding: f32,
    /// The size or scale changed since the last draw; the font or padding did.
    resized: bool,
    font_changed: bool,
    /// Redraw on the next draw even if the terminal did not change.
    redraw: bool,
    preview: bool,
}

#[derive(Clone, Copy, Default)]
struct Shown {
    cell: (u32, u32),
    grid: Option<GridSize>,
    cursor: (u16, u16, bool),
    background: u32,
    /// Size of the last frame that was rendered and presented.
    frame: (u32, u32),
}

pub(crate) struct Inner {
    /// Created on the first draw.
    renderer: Option<Renderer>,
    layer: NonNull<c_void>,
    frame: Frame,
    /// Wanted size and scale; applied to the renderer on the next draw.
    size: (u32, u32),
    scale: f32,
    font: FontConfig,
    padding: f32,
    /// The renderer's size / scale, or its font, are behind the wanted ones.
    stale: bool,
    font_stale: bool,
    /// Only shows the terminal ([`pytty_surface_set_preview`]).
    preview: bool,
    grid: Option<GridSize>,
    cell: (u32, u32),
    /// Redraw on the next draw even if the terminal did not change.
    force: bool,
    /// Last visible cursor cell, for the IME candidate window while the cursor blinks.
    cursor: (u16, u16, bool),
    /// Benchmark timings: input latency, first frames, frame pacing.
    pub(crate) probes: crate::latency::Probes,
}

// SAFETY: `layer` is a CAMetalLayer the frontend keeps alive for the surface's lifetime;
// Core Animation layers may be used from any thread, and only the draw (one thread at a
// time, under the mutex) touches it.
unsafe impl Send for Inner {}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PyTTYGrid {
    pub cols: u16,
    pub rows: u16,
    /// Device pixels.
    pub cell_width: u32,
    pub cell_height: u32,
    pub padding: u32,
}

/// The grid a new window should show: the pane's current size in cells (the config's
/// `[window] columns/rows`, or the source pane's size for `new_window`) with the cell size
/// the pane's font has at `font_points` and `scale`. Lets the frontend size the native
/// window before any renderer exists, from the fonts the renderers share (warmed up by
/// `pytty_app_warm_up`). All zero on failure.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_initial_grid(
    app: *mut PyTTYApp,
    pane: u64,
    font_points: f32,
    scale: f32,
) -> PyTTYGrid {
    let app = unsafe { self::app(app) };
    let Some(size) = app.ws.session(self::pane(pane)).map(|s| s.pane_size()) else {
        return PyTTYGrid::default();
    };
    let font = app
        .ws
        .config()
        .profile_font_config(app.ws.effective_profile(self::pane(pane)), font_points);
    let Some(m) = log_err("fonts", pytty_render::cell_metrics(&font, scale)) else {
        return PyTTYGrid::default();
    };
    PyTTYGrid {
        cols: size.cols,
        rows: size.rows,
        cell_width: m.cell_width,
        cell_height: m.cell_height,
        padding: (f32::from(app.ws.config().window.padding) * scale).round() as u32,
    }
}

/// The pane's background colour as 0xRRGGBB (its theme's, or what its program set), for
/// the view to show before its first frame. Black for an unknown pane.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_pane_background(app: *mut PyTTYApp, pane: u64) -> u32 {
    let app = unsafe { self::app(app) };
    app.ws
        .session(self::pane(pane))
        .map_or(0, |s| rgb(s.colors().background))
}

/// 0xRRGGBB.
pub(crate) fn rgb(c: pytty_core::frame_types::Rgb) -> u32 {
    u32::from(c.r) << 16 | u32::from(c.g) << 8 | u32::from(c.b)
}

/// Creates the surface for `pane`, drawing into `layer` (the view's `CAMetalLayer`) at
/// `width` x `height` device pixels and `scale`, with the pane's font (its profile's font at
/// the window's size).
/// The renderer itself is created by the first `pytty_surface_draw`. NULL for an unknown
/// pane.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `layer` is a `CAMetalLayer` that outlives the
/// surface.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_surface_new(
    app: *mut PyTTYApp,
    pane: u64,
    layer: *mut c_void,
    width: u32,
    height: u32,
    scale: f32,
) -> *mut PyTTYSurface {
    let app = unsafe { self::app(app) };
    let (Some(layer), Some(session)) =
        (NonNull::new(layer), app.ws.session_handle(self::pane(pane)))
    else {
        return std::ptr::null_mut();
    };
    let wanted = Wanted {
        size: (width.max(1), height.max(1)),
        scale,
        font: app.ws.pane_font_config(self::pane(pane)),
        padding: f32::from(app.ws.config().window.padding),
        resized: false,
        font_changed: false,
        redraw: false,
        preview: false,
    };
    let inner = Inner {
        renderer: None,
        layer,
        frame: Frame::default(),
        size: wanted.size,
        scale,
        font: wanted.font.clone(),
        padding: wanted.padding,
        stale: true,
        font_stale: false,
        preview: false,
        grid: None,
        cell: (0, 0),
        force: true,
        cursor: (0, 0, false),
        probes: crate::latency::Probes::new(),
    };
    let timeline = inner.probes.timeline.clone();
    Box::into_raw(Box::new(PyTTYSurface {
        session,
        wanted: Mutex::new(wanted),
        shown: Mutex::new(Shown::default()),
        inner: Mutex::new(inner),
        timeline,
    }))
}

/// Frees spare GPU buffers and the session's cached render state while a surface is hidden
/// or covered, or under memory pressure. Safe to call from any thread.
///
/// # Safety
/// `surface` is live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_surface_trim(surface: *mut PyTTYSurface) {
    let surface = unsafe { &*surface };
    let mut guard = surface.lock();
    if let Some(renderer) = guard.renderer.as_mut() {
        renderer.trim();
    }
    surface.session.trim_render_state();
    guard.force = true;
    guard.stale = true;
}

/// Frees the surface and its renderer. The frontend's render thread must no longer use it.
///
/// # Safety
/// `surface` comes from `pytty_surface_new` (or is NULL) and is not used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_surface_free(surface: *mut PyTTYSurface) {
    if !surface.is_null() {
        drop(unsafe { Box::from_raw(surface) });
    }
}

impl Drop for PyTTYSurface {
    fn drop(&mut self) {
        self.session.release_size();
    }
}

impl PyTTYSurface {
    pub(crate) fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panic while rendering aborts the process, so the lock cannot be poisoned.
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wanted(&self) -> MutexGuard<'_, Wanted> {
        self.wanted.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn shown(&self) -> MutexGuard<'_, Shown> {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Inner {
    /// Takes over what the frontend asked for since the last draw.
    fn adopt(&mut self, wanted: &mut Wanted) {
        if std::mem::take(&mut wanted.font_changed) {
            self.font = wanted.font.clone();
            self.padding = wanted.padding;
            self.font_stale = true;
            self.stale = true;
        }
        if std::mem::take(&mut wanted.resized) {
            self.size = wanted.size;
            self.scale = wanted.scale;
            self.stale = true;
        }
        if self.preview != wanted.preview {
            self.preview = wanted.preview;
            self.stale = true;
        }
        self.force |= std::mem::take(&mut wanted.redraw);
    }

    /// Brings the renderer to the wanted size, scale and font (render thread), then fits
    /// the terminal grid and tells the session.
    fn update_renderer(&mut self, session: &Session) -> Option<&mut Renderer> {
        if self.renderer.is_none() {
            // SAFETY: guaranteed by the caller of `pytty_surface_new`.
            let target = SurfaceTarget::MetalLayer(unsafe { MetalLayer::new(self.layer) });
            let mut renderer = log_err(
                "renderer",
                Renderer::new(target, self.size, self.scale, self.font.clone()),
            )?;
            renderer.set_padding(Padding::uniform(self.padding));
            self.renderer = Some(renderer);
            self.probes.timeline.renderer_ready();
            self.stale = true;
            self.font_stale = false;
        }
        let renderer = self.renderer.as_mut()?;
        if std::mem::take(&mut self.font_stale) {
            renderer.set_padding(Padding::uniform(self.padding));
            log_err("font", renderer.set_font(self.font.clone()));
        }
        if std::mem::take(&mut self.stale) {
            log_err(
                "resize",
                renderer.resize(self.size.0, self.size.1, self.scale),
            );
            let (cols, rows) = renderer.grid_size_for(self.size.0, self.size.1);
            let (cell_width, cell_height) = renderer.cell_size();
            self.cell = (cell_width, cell_height);
            let padding_px = (self.padding * self.scale).round() as u32;
            let grid = GridSize {
                cols,
                rows,
                cell_width,
                cell_height,
                padding_x: padding_px,
                padding_y: padding_px,
            };
            if self.preview {
                self.grid = None;
                session.release_size();
            } else if self.grid != Some(grid) {
                self.grid = Some(grid);
                log_err("resize", session.resize(grid));
            }
            self.force = true;
        }
        Some(renderer)
    }
}

/// The view changed size or moved to a screen with another scale factor. Takes effect on
/// the next draw.
///
/// # Safety
/// `surface` is live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_surface_resize(
    surface: *mut PyTTYSurface,
    width: u32,
    height: u32,
    scale: f32,
) {
    let mut w = unsafe { &*surface }.wanted();
    let size = (width.max(1), height.max(1));
    if size != w.size || scale != w.scale {
        w.size = size;
        w.scale = scale;
        w.resized = true;
    }
}

/// A preview shows the terminal in the size that it has, cut at the edges: the surface does not
/// give its size to the program. Set it before the first draw, and turn it off when the user
/// comes to the pane. A new surface is no preview.
///
/// # Safety
/// `surface` is live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_surface_set_preview(surface: *mut PyTTYSurface, preview: bool) {
    let surface = unsafe { &*surface };
    surface.wanted().preview = preview;
    if preview {
        surface.session.release_size();
    }
}

/// The pane's font may have changed (window font size, config reload, profile switch):
/// re-reads it and the padding. Takes effect on the next draw.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `surface` is live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_surface_reload_font(
    surface: *mut PyTTYSurface,
    app: *mut PyTTYApp,
    pane: u64,
) {
    let app = unsafe { self::app(app) };
    let mut w = unsafe { &*surface }.wanted();
    let font = app.ws.pane_font_config(self::pane(pane));
    let padding = f32::from(app.ws.config().window.padding);
    if font != w.font || padding != w.padding {
        w.font = font;
        w.padding = padding;
        w.font_changed = true;
    }
}

/// Renders the pane again on the next draw even if nothing changed: its window was hidden,
/// so the renderer skipped presenting what changed meanwhile.
///
/// # Safety
/// `surface` is live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_surface_redraw(surface: *mut PyTTYSurface) {
    unsafe { &*surface }.wanted().redraw = true;
}

/// Applies pending size and font changes, brings the frame up to date and renders it if
/// anything changed. Call it on every display refresh while it returns true; it returns
/// whether the pane still needs rendering (more output arrived, or the program holds output
/// with synchronized updates, or no drawable was free for the frame). Render thread only.
///
/// # Safety
/// `surface` is live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_surface_draw(surface: *mut PyTTYSurface) -> bool {
    let surface = unsafe { &*surface };
    let started = Instant::now();
    let mut guard = surface.lock();
    let s = &mut *guard;
    s.probes.timeline.draw_started();
    s.adopt(&mut surface.wanted());
    // The first draw also creates the renderer (pipelines, fonts): slow, and expected.
    let first = s.renderer.is_none();
    let (mut owed, mut presented) = (false, false);
    if s.stale || s.font_stale || s.renderer.is_none() {
        s.update_renderer(&surface.session);
    }
    if surface.session.needs_render() || s.force {
        let changed = log_err("frame", surface.session.fill_frame(&mut s.frame)).unwrap_or(false);
        if let Some(c) = s.frame.cursor {
            s.cursor = (c.col, c.row, c.wide);
        }
        if (changed || s.force)
            && s.frame.cols > 0
            && let Some(renderer) = s.renderer.as_mut()
        {
            s.force = false;
            s.probes.frame(&s.frame, s.cursor, renderer);
            let rendered = log_err("render", renderer.render(&s.frame)).is_some();
            // Skipped for want of a drawable: the pane would keep showing its last frame
            // (scaled to a new size) until the terminal changes again.
            owed = renderer.starved();
            // An occluded window presents nothing either (not owed: it redraws on showing).
            presented = rendered && !owed && !renderer.occluded();
            s.force = owed;
            if presented {
                s.probes.screens.presented(&s.frame);
            }
        }
    }
    {
        let mut shown = surface.shown();
        *shown = Shown {
            cell: s.cell,
            grid: s.grid,
            cursor: s.cursor,
            background: rgb(s.frame.background),
            frame: if presented { s.size } else { shown.frame },
        };
    }
    let took = started.elapsed();
    if took >= SLOW_DRAW && !first {
        log::warn!(
            "draw of a {}x{} pane took {} ms{}",
            s.size.0,
            s.size.1,
            took.as_millis(),
            if owed { ", frame still owed" } else { "" }
        );
    }
    owed || s.stale || surface.session.needs_render()
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PyTTYSurfaceMetrics {
    /// Device pixels.
    pub cell_width: u32,
    pub cell_height: u32,
    pub padding: u32,
    pub cols: u16,
    pub rows: u16,
    /// The terminal background as 0xRRGGBB (from the last frame; for veils over the pane).
    pub background: u32,
    /// The cursor cell's rectangle in device pixels from the top-left (IME placement).
    pub cursor_x: u32,
    pub cursor_y: u32,
    pub cursor_width: u32,
    /// Size in device pixels of the last frame rendered and presented (zero before the
    /// first). Differs from the view's size only until the frame for a new size is shown.
    pub frame_width: u32,
    pub frame_height: u32,
}

/// Cell size, grid and cursor rectangle as of the last draw (zero before the first).
///
/// # Safety
/// `surface` is live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_surface_metrics(surface: *mut PyTTYSurface) -> PyTTYSurfaceMetrics {
    let s = *unsafe { &*surface }.shown();
    let (cw, ch) = s.cell;
    let (cols, rows) = s.grid.map_or((0, 0), |g| (g.cols, g.rows));
    let padding = s.grid.map_or(0, |g| g.padding_x);
    let (col, row, wide) = s.cursor;
    PyTTYSurfaceMetrics {
        cell_width: cw,
        cell_height: ch,
        padding,
        cols,
        rows,
        cursor_x: padding + u32::from(col) * cw,
        cursor_y: padding + u32::from(row) * ch,
        cursor_width: if wide { 2 * cw } else { cw },
        background: s.background,
        frame_width: s.frame.0,
        frame_height: s.frame.1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    struct Shared(*mut PyTTYSurface, *mut PyTTYApp, u64);
    // SAFETY: the test keeps the surface and the app alive and uses them from one thread at
    // a time, apart from the lock under test.
    unsafe impl Send for Shared {}

    impl Shared {
        /// Takes the whole value, so a closure captures it and not its pointers one by one.
        fn parts(self) -> (*mut PyTTYSurface, *mut PyTTYApp, u64) {
            (self.0, self.1, self.2)
        }
    }

    /// A draw holds its lock while it waits for a drawable (up to a second, and again for
    /// every frame while none comes). Whatever the main thread calls must not wait with it,
    /// or the app stalls: resizing in a layout pass, metrics on every batch of output.
    #[test]
    fn main_thread_calls_do_not_wait_for_a_draw() {
        let dir = std::env::temp_dir().join(format!("pytty-ffi-surface-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // SAFETY: tests of this crate do not read the variable from other threads.
        unsafe { std::env::set_var("XDG_STATE_HOME", &dir) };
        let config = dir.join("config.toml");
        std::fs::write(&config, "").unwrap();
        let config = std::ffi::CString::new(config.to_str().unwrap()).unwrap();
        let app = unsafe { crate::pytty_app_new(config.as_ptr(), None, std::ptr::null_mut()) };
        let window = unsafe { crate::pytty_app_open_window(app) };
        assert_ne!(window, 0, "a window with a shell");
        let pane = unsafe { crate::pytty_app_focused_pane(app, window) };
        // Never drawn into: no draw runs in this test.
        let mut layer = 0u8;
        let surface =
            unsafe { pytty_surface_new(app, pane, (&raw mut layer).cast(), 800, 600, 2.0) };
        assert!(!surface.is_null());

        let draw = unsafe { &*surface }.lock();
        let (done, finished) = mpsc::channel();
        let shared = Shared(surface, app, pane);
        let main = std::thread::spawn(move || {
            let (surface, app, pane) = shared.parts();
            unsafe {
                pytty_surface_resize(surface, 1000, 700, 2.0);
                pytty_surface_redraw(surface);
                pytty_surface_reload_font(surface, app, pane);
                // What the checks' `until:` steps poll on the main thread.
                let timeline = crate::latency::pytty_surface_debug_timeline(surface);
                assert_ne!(timeline.created, 0);
                done.send(pytty_surface_metrics(surface)).unwrap();
            }
        });
        let metrics = finished
            .recv_timeout(Duration::from_secs(5))
            .expect("resize, redraw, reload_font, metrics and the timeline return while a draw holds its lock");
        main.join().unwrap();
        assert_eq!(
            (metrics.frame_width, metrics.frame_height),
            (0, 0),
            "no frame presented yet"
        );
        drop(draw);

        // The next draw takes over what was asked for meanwhile.
        let mut inner = unsafe { &*surface }.lock();
        (inner.stale, inner.force) = (false, false);
        inner.adopt(&mut unsafe { &*surface }.wanted());
        assert_eq!(
            (inner.size, inner.stale, inner.force),
            ((1000, 700), true, true)
        );
        inner.stale = false;
        inner.adopt(&mut unsafe { &*surface }.wanted());
        assert!(!inner.stale, "a change is adopted once");
        drop(inner);

        unsafe {
            pytty_surface_free(surface);
            crate::pytty_app_free(app);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
