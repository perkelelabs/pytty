//! `KukkaSurface`: one pane's renderer, drawing into the view's `CAMetalLayer`.
//!
//! All GPU work (creating the renderer, resizing, font changes, rendering) happens inside
//! `kukka_surface_draw`, on the frontend's render thread: the renderers of all panes share
//! one wgpu device, and reconfiguring a surface from one thread while another submits work
//! fails in wgpu. The other calls only record what changed.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, MutexGuard};

use kukka_core::{Config, Frame, GridSize, Session};
use kukka_render::{FontConfig, MetalLayer, Padding, Renderer, SurfaceTarget};

use crate::app::{KukkaApp, app, pane};
use crate::log_err;

/// Renders one pane. Opaque. `kukka_surface_draw` runs on a render thread (e.g. a display
/// link on its own run loop); `kukka_surface_resize` and `kukka_surface_metrics` from any
/// thread; `kukka_surface_new` and `kukka_surface_set_font_size` on the main thread (they
/// read the config).
pub struct KukkaSurface {
    session: Arc<Session>,
    inner: Mutex<Inner>,
}

struct Inner {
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
    grid: Option<GridSize>,
    cell: (u32, u32),
    /// Redraw on the next draw even if the terminal did not change.
    force: bool,
    /// Last visible cursor cell, for the IME candidate window while the cursor blinks.
    cursor: (u16, u16, bool),
}

// SAFETY: `layer` is a CAMetalLayer the frontend keeps alive for the surface's lifetime;
// Core Animation layers may be used from any thread, and only the draw (one thread at a
// time, under the mutex) touches it.
unsafe impl Send for Inner {}

/// The renderer font for a window font size, from the `[font]` config.
fn font_config(config: &Config, points: f32) -> FontConfig {
    let mut font = FontConfig {
        families: config.font.family.iter().cloned().collect(),
        size: points,
        line_height: config.font.line_height,
        ..FontConfig::default()
    };
    if !config.font.ligatures {
        font.features = vec!["-calt".into(), "-liga".into()];
    }
    font
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct KukkaGrid {
    pub cols: u16,
    pub rows: u16,
    /// Device pixels.
    pub cell_width: u32,
    pub cell_height: u32,
    pub padding: u32,
}

/// The grid a new window should show: the pane's current size in cells (the config's
/// `[window] columns/rows`, or the source pane's size for `new_window`) with the cell size
/// the font has at `font_points` and `scale`. Lets the frontend size the native window
/// before any renderer exists. All zero on failure.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_initial_grid(app: *mut KukkaApp, pane: u64, font_points: f32, scale: f32) -> KukkaGrid {
    let app = unsafe { self::app(app) };
    let Some(size) = app.ws.session(self::pane(pane)).map(|s| s.size()) else {
        return KukkaGrid::default();
    };
    let font = font_config(app.ws.config(), font_points);
    let Some(fonts) = log_err("fonts", kukka_text::Fonts::new(&font, scale)) else {
        return KukkaGrid::default();
    };
    let m = fonts.metrics();
    KukkaGrid {
        cols: size.cols,
        rows: size.rows,
        cell_width: m.cell_width,
        cell_height: m.cell_height,
        padding: (f32::from(app.ws.config().window.padding) * scale).round() as u32,
    }
}

/// Creates the surface for `pane`, drawing into `layer` (the view's `CAMetalLayer`) at
/// `width` x `height` device pixels and `scale`, with the window's font size in points.
/// The renderer itself is created by the first `kukka_surface_draw`. NULL for an unknown
/// pane.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread); `layer` is a `CAMetalLayer` that outlives the
/// surface.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_surface_new(
    app: *mut KukkaApp,
    pane: u64,
    layer: *mut c_void,
    width: u32,
    height: u32,
    scale: f32,
    font_points: f32,
) -> *mut KukkaSurface {
    let app = unsafe { self::app(app) };
    let (Some(layer), Some(session)) = (NonNull::new(layer), app.ws.session_handle(self::pane(pane))) else {
        return std::ptr::null_mut();
    };
    let inner = Inner {
        renderer: None,
        layer,
        frame: Frame::default(),
        size: (width.max(1), height.max(1)),
        scale,
        font: font_config(app.ws.config(), font_points),
        padding: f32::from(app.ws.config().window.padding),
        stale: true,
        font_stale: false,
        grid: None,
        cell: (0, 0),
        force: true,
        cursor: (0, 0, false),
    };
    Box::into_raw(Box::new(KukkaSurface { session, inner: Mutex::new(inner) }))
}

/// Frees the surface and its renderer. The frontend's render thread must no longer use it.
///
/// # Safety
/// `surface` comes from `kukka_surface_new` (or is NULL) and is not used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_surface_free(surface: *mut KukkaSurface) {
    if !surface.is_null() {
        drop(unsafe { Box::from_raw(surface) });
    }
}

impl KukkaSurface {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panic while rendering aborts the process, so the lock cannot be poisoned.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Inner {
    /// Brings the renderer to the wanted size, scale and font (render thread), then fits
    /// the terminal grid and tells the session.
    fn update_renderer(&mut self, session: &Session) -> Option<&mut Renderer> {
        if self.renderer.is_none() {
            // SAFETY: guaranteed by the caller of `kukka_surface_new`.
            let target = SurfaceTarget::MetalLayer(unsafe { MetalLayer::new(self.layer) });
            let mut renderer = log_err("renderer", Renderer::new(target, self.size, self.scale, self.font.clone()))?;
            renderer.set_padding(Padding::uniform(self.padding));
            self.renderer = Some(renderer);
            self.stale = true;
            self.font_stale = false;
        }
        let renderer = self.renderer.as_mut()?;
        if std::mem::take(&mut self.font_stale) {
            renderer.set_padding(Padding::uniform(self.padding));
            log_err("font", renderer.set_font(self.font.clone()));
        }
        if std::mem::take(&mut self.stale) {
            log_err("resize", renderer.resize(self.size.0, self.size.1, self.scale));
            let (cols, rows) = renderer.grid_size_for(self.size.0, self.size.1);
            let (cell_width, cell_height) = renderer.cell_size();
            self.cell = (cell_width, cell_height);
            let padding_px = (self.padding * self.scale).round() as u32;
            let grid = GridSize { cols, rows, cell_width, cell_height, padding_x: padding_px, padding_y: padding_px };
            if self.grid != Some(grid) {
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
pub unsafe extern "C" fn kukka_surface_resize(surface: *mut KukkaSurface, width: u32, height: u32, scale: f32) {
    let mut s = unsafe { &*surface }.lock();
    let size = (width.max(1), height.max(1));
    if size != s.size || scale != s.scale {
        s.size = size;
        s.scale = scale;
        s.stale = true;
    }
}

/// The window's font size changed (or the config was reloaded: re-reads `[font]` and the
/// padding). Takes effect on the next draw.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread); `surface` is live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_surface_set_font_size(surface: *mut KukkaSurface, app: *mut KukkaApp, points: f32) {
    let app = unsafe { self::app(app) };
    let mut s = unsafe { &*surface }.lock();
    s.font = font_config(app.ws.config(), points);
    s.padding = f32::from(app.ws.config().window.padding);
    s.font_stale = true;
    s.stale = true;
}

/// Applies pending size and font changes, brings the frame up to date and renders it if
/// anything changed. Call it on every display refresh while it returns true; it returns
/// whether the pane still needs rendering (more output arrived, or the program holds output
/// with synchronized updates). Render thread only.
///
/// # Safety
/// `surface` is live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_surface_draw(surface: *mut KukkaSurface) -> bool {
    let surface = unsafe { &*surface };
    let mut guard = surface.lock();
    let s = &mut *guard;
    if s.stale || s.font_stale || s.renderer.is_none() {
        s.update_renderer(&surface.session);
    }
    if surface.session.needs_render() || s.force {
        let changed = log_err("frame", surface.session.fill_frame(&mut s.frame)).unwrap_or(false);
        if let Some(c) = s.frame.cursor {
            s.cursor = (c.col, c.row, c.wide);
        }
        if (changed || s.force) && s.frame.cols > 0
            && let Some(renderer) = s.renderer.as_mut()
        {
            s.force = false;
            log_err("render", renderer.render(&s.frame));
        }
    }
    s.stale || surface.session.needs_render()
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct KukkaSurfaceMetrics {
    /// Device pixels.
    pub cell_width: u32,
    pub cell_height: u32,
    pub padding: u32,
    pub cols: u16,
    pub rows: u16,
    /// The cursor cell's rectangle in device pixels from the top-left (IME placement).
    pub cursor_x: u32,
    pub cursor_y: u32,
    pub cursor_width: u32,
}

/// Cell size, grid and cursor rectangle as of the last draw (zero before the first).
///
/// # Safety
/// `surface` is live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_surface_metrics(surface: *mut KukkaSurface) -> KukkaSurfaceMetrics {
    let s = unsafe { &*surface }.lock();
    let (cw, ch) = s.cell;
    let (cols, rows) = s.grid.map_or((0, 0), |g| (g.cols, g.rows));
    let padding = s.grid.map_or(0, |g| g.padding_x);
    let (col, row, wide) = s.cursor;
    KukkaSurfaceMetrics {
        cell_width: cw,
        cell_height: ch,
        padding,
        cols,
        rows,
        cursor_x: padding + u32::from(col) * cw,
        cursor_y: padding + u32::from(row) * ch,
        cursor_width: if wide { 2 * cw } else { cw },
    }
}

/// The visible screen as text as of the last draw (owned, free with `kukka_string_free`):
/// one line per row joined with "\n", wide-character spacer cells skipped, trailing blanks
/// trimmed. For accessibility (VoiceOver).
///
/// # Safety
/// `surface` is live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_surface_text(surface: *mut KukkaSurface) -> *mut std::ffi::c_char {
    let s = unsafe { &*surface }.lock();
    crate::owned_string(&visible_text(&s.frame))
}

fn visible_text(frame: &Frame) -> String {
    let mut out = String::new();
    for (i, row) in frame.rows.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let start = out.len();
        for cell in &row.cells {
            match cell.width {
                kukka_core::frame_types::CellWidth::Spacer => {}
                _ if cell.text.is_empty() => out.push(' '),
                _ => out.push_str(&cell.text),
            }
        }
        let trimmed = out[start..].trim_end_matches(' ').len();
        out.truncate(start + trimmed);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kukka_core::frame_types::{Cell, CellWidth, Row};

    fn row(cells: &[(&str, CellWidth)]) -> Row {
        Row {
            cells: cells
                .iter()
                .map(|(t, w)| Cell { text: (*t).into(), width: *w, ..Cell::default() })
                .collect(),
            ..Row::default()
        }
    }

    #[test]
    fn visible_text_skips_spacers_and_trims() {
        let frame = Frame {
            cols: 4,
            rows: vec![
                row(&[("a", CellWidth::Narrow), ("", CellWidth::Narrow), ("b", CellWidth::Narrow), ("", CellWidth::Narrow)]),
                row(&[("你", CellWidth::Wide), ("", CellWidth::Spacer), ("x", CellWidth::Narrow), ("", CellWidth::Narrow)]),
            ],
            ..Frame::default()
        };
        assert_eq!(visible_text(&frame), "a b\n你x");
    }
}
