//! The render thread: draws every visible pane off the UI thread, paced by the compositor
//! clock, so output never waits for window messages and typing never waits for a frame.
//!
//! Each pane's renderer, frame and session handle live in a [`SharedPane`]. The UI thread
//! creates and resizes renderers under the pane's lock (and draws synchronously during live
//! resize); this thread locks it once per frame. The core's `Session::needs_render` says
//! which panes changed, so idle panes cost nothing and the thread sleeps when nothing moves.
//!
//! Pacing: a wakeup (core notifier, or the UI after input or a resize) renders at once if the
//! last frame is older than one refresh interval (lowest latency for typing); while frames
//! keep coming it waits for the next composition pass (`DwmFlush`) between them, so panes
//! present at most once per refresh. When `DwmFlush` returns early (monitor off, everything
//! occluded) the refresh interval from `DwmGetCompositionTimingInfo` is used instead.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use kukka_core::frame_types::Rgb;
use kukka_core::{Frame, PaneId, Session};
use kukka_render::Renderer;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmFlush, DwmGetCompositionTimingInfo};
use windows::Win32::System::Performance::QueryPerformanceFrequency;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use super::util::log;
use crate::geometry::Rect;

/// Posted to a window when a pane's cursor cell or background changed (wParam: pane id).
pub const WM_APP_PANE_STATE: u32 = WM_APP + 3;
const DEFAULT_FRAME_INTERVAL: Duration = Duration::from_micros(16_667);
/// DwmFlush returns immediately when nothing is composed (monitor asleep, all occluded).
const MIN_VSYNC_WAIT: Duration = Duration::from_millis(1);

/// What the render thread needs for one pane.
pub struct PaneRender {
    pub pane: PaneId,
    pub session: Arc<Session>,
    pub renderer: Option<Renderer>,
    pub frame: Frame,
    /// Attached to the window (its tab is selected).
    pub visible: bool,
    /// Draw on the next frame even if the session reports nothing new (renderer changed).
    pub force: bool,
    /// Text cursor in pane pixels and the frame background, for the IME and the tab strip.
    pub cursor: Option<Rect>,
    pub background: Option<Rgb>,
    /// Window to tell about cursor/background changes (raw HWND).
    pub window: isize,
}

pub type SharedPane = Arc<Mutex<PaneRender>>;

/// Lock ignoring poisoning: a panic elsewhere must not stop drawing.
pub fn lock(pane: &SharedPane) -> MutexGuard<'_, PaneRender> {
    pane.lock().unwrap_or_else(PoisonError::into_inner)
}

impl PaneRender {
    /// Fill and present the frame if anything changed. Returns whether it drew.
    pub fn draw(&mut self) -> bool {
        if !self.visible || self.renderer.is_none() || !(self.force || self.session.needs_render())
        {
            return false;
        }
        self.refresh();
        true
    }

    /// Bring the frame up to date (and present it when there is a renderer), regardless of
    /// visibility. The frame is only ever filled under this pane's lock.
    pub fn refresh(&mut self) {
        self.force = false;
        match self.session.fill_frame(&mut self.frame) {
            Ok(true) => {
                if let Some(renderer) = self.renderer.as_mut()
                    && let Err(err) = renderer.render(&self.frame)
                {
                    log!("render pane {} failed: {err}", self.pane.get());
                }
            }
            Ok(false) => {}
            Err(err) => log!("fill_frame pane {} failed: {err}", self.pane.get()),
        }
        self.update_state();
    }

    /// The visible screen as text, one line per row, trailing blanks trimmed.
    pub fn screen_text(&self) -> String {
        self.frame
            .rows
            .iter()
            .map(|row| {
                let line: String = row
                    .cells
                    .iter()
                    .map(|c| {
                        if c.text.is_empty() {
                            " "
                        } else {
                            c.text.as_str()
                        }
                    })
                    .collect();
                line.trim_end().to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn update_state(&mut self) {
        let cursor = match (self.frame.cursor, self.renderer.as_ref()) {
            (Some(c), Some(r)) => {
                let (cw, ch) = r.cell_size();
                let size = self.session.size();
                Some(Rect::new(
                    size.padding_x as f32 + f32::from(c.col) * cw as f32,
                    size.padding_y as f32 + f32::from(c.row) * ch as f32,
                    cw as f32 * if c.wide { 2.0 } else { 1.0 },
                    ch as f32,
                ))
            }
            // Hidden cursor (blink phase, DECTCEM): keep the IME anchored where it was.
            _ => self.cursor,
        };
        let background = Some(self.frame.background);
        if cursor != self.cursor || background != self.background {
            self.cursor = cursor;
            self.background = background;
            // SAFETY: posting to a window owned by the UI thread; a stale HWND just fails.
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(self.window as _)),
                    WM_APP_PANE_STATE,
                    WPARAM(self.pane.get() as usize),
                    LPARAM(0),
                )
            };
        }
    }
}

/// Wakeup flag the core's notifier (any thread) and the UI set.
#[derive(Default)]
pub struct Signal {
    woken: Mutex<bool>,
    cv: Condvar,
}

impl Signal {
    pub fn wake(&self) {
        let mut woken = self.woken.lock().unwrap_or_else(PoisonError::into_inner);
        if !*woken {
            *woken = true;
            self.cv.notify_one();
        }
    }

    fn wait(&self) {
        let mut woken = self.woken.lock().unwrap_or_else(PoisonError::into_inner);
        while !*woken {
            woken = self.cv.wait(woken).unwrap_or_else(PoisonError::into_inner);
        }
        *woken = false;
    }
}

pub struct RenderThread {
    panes: Arc<Mutex<Vec<SharedPane>>>,
    signal: Arc<Signal>,
}

impl RenderThread {
    pub fn spawn() -> Self {
        let panes: Arc<Mutex<Vec<SharedPane>>> = Arc::default();
        let signal: Arc<Signal> = Arc::default();
        let (thread_panes, thread_signal) = (panes.clone(), signal.clone());
        std::thread::Builder::new()
            .name("kukka-render".into())
            .spawn(move || run(&thread_panes, &thread_signal))
            .expect("spawn render thread");
        Self { panes, signal }
    }

    pub fn signal(&self) -> Arc<Signal> {
        self.signal.clone()
    }

    pub fn wake(&self) {
        self.signal.wake();
    }

    pub fn add(&self, pane: SharedPane) {
        self.panes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(pane);
        self.wake();
    }

    pub fn remove(&self, pane: &SharedPane) {
        self.panes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|p| !Arc::ptr_eq(p, pane));
    }
}

fn run(panes: &Mutex<Vec<SharedPane>>, signal: &Signal) {
    let interval = refresh_interval().unwrap_or(DEFAULT_FRAME_INTERVAL);
    let mut last = Instant::now() - interval;
    loop {
        signal.wait();
        // Keep drawing once per refresh while panes change; sleep when a frame finds nothing.
        loop {
            if last.elapsed() < interval {
                wait_for_vblank(interval);
            }
            last = Instant::now();
            let list: Vec<SharedPane> =
                panes.lock().unwrap_or_else(PoisonError::into_inner).clone();
            let mut drew = false;
            for pane in &list {
                drew |= lock(pane).draw();
            }
            if !drew {
                break;
            }
        }
    }
}

fn wait_for_vblank(interval: Duration) {
    let start = Instant::now();
    // SAFETY: blocks until the next DWM composition pass.
    let ok = unsafe { DwmFlush() }.is_ok();
    let waited = start.elapsed();
    if !ok || waited < MIN_VSYNC_WAIT {
        std::thread::sleep(interval.saturating_sub(waited));
    }
}

fn refresh_interval() -> Option<Duration> {
    let mut timing = DWM_TIMING_INFO {
        cbSize: size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    let mut qpc_per_second = 0i64;
    // SAFETY: valid out-structs.
    unsafe {
        DwmGetCompositionTimingInfo(HWND::default(), &mut timing).ok()?;
        QueryPerformanceFrequency(&mut qpc_per_second).ok()?;
    }
    let secs = timing.qpcRefreshPeriod as f64 / qpc_per_second.max(1) as f64;
    (0.002..0.1)
        .contains(&secs)
        .then(|| Duration::from_secs_f64(secs))
}
