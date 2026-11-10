//! Timing probes for benchmarks (docs/performance.md): input latency (the `latency:` debug
//! automation step, from a key event to the display showing the frame with its echo), when
//! a surface's first frames were rendered and shown (launch and new-pane timings), and when
//! each frame reached the display while recording (frame pacing). They cost nothing until
//! armed, besides a few clock reads for a surface's first frames.

use std::ffi::c_char;
use std::fmt::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use kukka_core::Frame;
use kukka_render::Renderer;

use crate::owned_string;
use crate::surface::KukkaSurface;

/// `clock_gettime_nsec_np` clock: `mach_absolute_time` in nanoseconds, the timebase of
/// Metal's `presentedTime` and `CACurrentMediaTime`.
const CLOCK_UPTIME_RAW: u32 = 8;

/// The system's own declaration (`<time.h>`), not part of the C API.
/// cbindgen:ignore
mod sys {
    unsafe extern "C" {
        pub fn clock_gettime_nsec_np(clock: u32) -> u64;
    }
}

fn now_ns() -> u64 {
    // SAFETY: a plain clock read.
    unsafe { sys::clock_gettime_nsec_np(CLOCK_UPTIME_RAW) }
}

/// Called with Metal's presented time (seconds; 0 when the frame was never displayed).
type PresentHook = Box<dyn FnOnce(f64) + Send>;

/// A surface's probes.
#[derive(Default)]
pub(crate) struct Probes {
    pub(crate) latency: LatencyProbe,
    pub(crate) timeline: Timeline,
    pub(crate) presents: PresentLog,
}

impl Probes {
    /// For a surface created now.
    pub(crate) fn new() -> Self {
        Self {
            timeline: Timeline {
                created: now_ns(),
                ..Timeline::default()
            },
            ..Self::default()
        }
    }

    /// Before `frame` is rendered: every probe that wants to know when it reaches the
    /// display gets told (one presented handler for all of them).
    pub(crate) fn frame(
        &mut self,
        frame: &Frame,
        cursor: (u16, u16, bool),
        renderer: &mut Renderer,
    ) {
        let mut hooks: Vec<PresentHook> = Vec::new();
        self.latency.frame(frame, cursor, &mut hooks);
        self.timeline.frame(frame, &mut hooks);
        self.presents.frame(&mut hooks);
        if !hooks.is_empty() {
            renderer.trace_next_present(move |presented| {
                for hook in hooks {
                    hook(presented);
                }
            });
        }
    }
}

/// When a surface's first frames happened, in `CLOCK_UPTIME_RAW` nanoseconds (0: not yet).
#[derive(Default)]
pub(crate) struct Timeline {
    created: u64,
    first_draw: u64,
    renderer_ready: u64,
    first_render: u64,
    content_render: u64,
    /// Written by Metal's presented handler.
    first_present: Arc<AtomicU64>,
    content_present: Arc<AtomicU64>,
}

impl Timeline {
    pub(crate) fn draw_started(&mut self) {
        if self.first_draw == 0 {
            self.first_draw = now_ns();
        }
    }

    pub(crate) fn renderer_ready(&mut self) {
        if self.renderer_ready == 0 {
            self.renderer_ready = now_ns();
        }
    }

    /// The first frames rendered, and the first that reach the display: a frame rendered
    /// while the window is not shown yet never does (the frontend draws again once it is).
    fn frame(&mut self, frame: &Frame, hooks: &mut Vec<PresentHook>) {
        if self.first_render == 0 {
            self.first_render = now_ns();
        }
        if self.first_present.load(Ordering::Acquire) == 0 {
            hooks.push(store_first_presented(&self.first_present));
        }
        // The first text a new pane shows is the shell's prompt (it stays: later frames
        // count as having it without looking again).
        if self.content_render == 0
            && frame
                .rows
                .iter()
                .any(|row| row.cells.iter().any(|cell| !cell.text.trim().is_empty()))
        {
            self.content_render = now_ns();
        }
        if self.content_render != 0 && self.content_present.load(Ordering::Acquire) == 0 {
            hooks.push(store_first_presented(&self.content_present));
        }
    }
}

/// Stores the presented time in `slot` (nanoseconds; frames never displayed are left out).
fn store_presented(slot: &Arc<AtomicU64>) -> PresentHook {
    let slot = slot.clone();
    Box::new(move |presented| {
        if presented > 0.0 {
            slot.store((presented * 1e9) as u64, Ordering::Release);
        }
    })
}

/// Like `store_presented`, keeping the first time stored (frames reach the display in order).
fn store_first_presented(slot: &Arc<AtomicU64>) -> PresentHook {
    let slot = slot.clone();
    Box::new(move |presented| {
        if presented > 0.0 {
            let _ = slot.compare_exchange(
                0,
                (presented * 1e9) as u64,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
    })
}

/// A recorded frame: when it was rendered and (written later) when it reached the display,
/// `CLOCK_UPTIME_RAW` nanoseconds. Presented stays 0 until the display reports it (never in a
/// VM: Metal reports no times there).
type RecordedFrame = (u64, Arc<AtomicU64>);

/// When each frame was rendered and when it reached the display, while recording.
#[derive(Default)]
pub(crate) struct PresentLog {
    recording: bool,
    frames: Arc<Mutex<Vec<RecordedFrame>>>,
}

impl PresentLog {
    fn frame(&mut self, hooks: &mut Vec<PresentHook>) {
        if !self.recording {
            return;
        }
        let presented = Arc::new(AtomicU64::new(0));
        self.frames
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((now_ns(), presented.clone()));
        hooks.push(store_presented(&presented));
    }
}

/// A surface's probe and the samples it recorded.
#[derive(Default)]
pub(crate) struct LatencyProbe {
    /// The character to wait for, and when its key event was sent.
    armed: Option<(String, u64)>,
    /// Per sample, ms after the key event: the frame was built, and it reached the display.
    samples: Arc<Mutex<Vec<[f64; 2]>>>,
}

impl LatencyProbe {
    /// Before `frame` is rendered: if it shows the armed character just left of `cursor`
    /// (the echo of the key), traces the frame to the display.
    fn frame(&mut self, frame: &Frame, cursor: (u16, u16, bool), hooks: &mut Vec<PresentHook>) {
        let Some((text, _)) = &self.armed else { return };
        let (col, row, _) = cursor;
        let echoed = col
            .checked_sub(1)
            .and_then(|col| {
                frame
                    .rows
                    .get(usize::from(row))?
                    .cells
                    .get(usize::from(col))
            })
            .is_some_and(|cell| cell.text == text.as_str());
        if !echoed {
            return;
        }
        let Some((_, t0)) = self.armed.take() else {
            return;
        };
        let built = (now_ns() - t0) as f64 / 1e6;
        let samples = self.samples.clone();
        hooks.push(Box::new(move |presented| {
            // 0: never displayed (occluded window); no sample.
            if presented > 0.0 {
                let shown = presented * 1e3 - t0 as f64 / 1e6;
                samples
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push([built, shown]);
            }
        }));
    }
}

/// Arms a latency probe on `surface`: the next frame whose cell just left of the cursor holds
/// `codepoint` (the key's echo) is traced to the display. `t0_ns` is when the key event was
/// sent, from `clock_gettime_nsec_np(CLOCK_UPTIME_RAW)`. Replaces a probe that has not fired.
///
/// # Safety
/// `surface` is live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_surface_debug_latency_arm(
    surface: *mut KukkaSurface,
    codepoint: u32,
    t0_ns: u64,
) {
    let Some(c) = char::from_u32(codepoint) else {
        return;
    };
    unsafe { &*surface }.lock().probes.latency.armed = Some((c.to_string(), t0_ns));
}

/// The latency samples recorded since the last call, one line each: milliseconds from the
/// key event to the frame with its echo being built, then to that frame reaching the
/// display. Owned (`kukka_string_free`); NULL without samples.
///
/// # Safety
/// `surface` is live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_surface_debug_latency_take(
    surface: *mut KukkaSurface,
) -> *mut c_char {
    let samples = unsafe { &*surface }.lock().probes.latency.samples.clone();
    let taken = std::mem::take(&mut *samples.lock().unwrap_or_else(PoisonError::into_inner));
    if taken.is_empty() {
        return std::ptr::null_mut();
    }
    let mut out = String::new();
    for [built, shown] in taken {
        let _ = writeln!(out, "{built:.3} {shown:.3}");
    }
    owned_string(&out)
}

/// When a surface's first frames happened (`kukka_surface_debug_timeline`), in
/// `CLOCK_UPTIME_RAW` nanoseconds; 0 for what has not happened yet.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct KukkaSurfaceTimeline {
    /// `kukka_surface_new` returned.
    pub created: u64,
    /// The first `kukka_surface_draw` started.
    pub first_draw: u64,
    /// The renderer was created (GPU device, pipelines, fonts).
    pub renderer_ready: u64,
    /// The first frame was rendered, then reached the display.
    pub first_render: u64,
    pub first_present: u64,
    /// The first frame with text (a new shell's prompt) was rendered, then displayed.
    pub content_render: u64,
    pub content_present: u64,
}

/// When `surface`'s first frames were rendered and shown (launch and new-pane timings).
///
/// # Safety
/// `surface` is live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_surface_debug_timeline(
    surface: *mut KukkaSurface,
) -> KukkaSurfaceTimeline {
    let s = unsafe { &*surface }.lock();
    let t = &s.probes.timeline;
    KukkaSurfaceTimeline {
        created: t.created,
        first_draw: t.first_draw,
        renderer_ready: t.renderer_ready,
        first_render: t.first_render,
        first_present: t.first_present.load(Ordering::Acquire),
        content_render: t.content_render,
        content_present: t.content_present.load(Ordering::Acquire),
    }
}

/// Starts or stops recording when each frame of `surface` is rendered and reaches the
/// display (frame pacing while scrolling, the first frame after a tab switch).
///
/// # Safety
/// `surface` is live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_surface_debug_record_presents(surface: *mut KukkaSurface, on: bool) {
    unsafe { &*surface }.lock().probes.presents.recording = on;
}

/// The frames recorded since the last call, one per line: when it was rendered and when it
/// reached the display (0: not reported, as in a VM), `CLOCK_UPTIME_RAW` nanoseconds. A frame
/// is returned once its display time came, or 100 ms after it was rendered without one.
/// Owned (`kukka_string_free`); NULL without any.
///
/// # Safety
/// `surface` is live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_surface_debug_presents_take(
    surface: *mut KukkaSurface,
) -> *mut c_char {
    let frames = unsafe { &*surface }.lock().probes.presents.frames.clone();
    let mut frames = frames.lock().unwrap_or_else(PoisonError::into_inner);
    let late = now_ns().saturating_sub(100_000_000);
    let (taken, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut *frames)
        .into_iter()
        .map(|(rendered, presented)| (rendered, presented.load(Ordering::Acquire), presented))
        .partition(|&(rendered, presented, _)| presented > 0 || rendered < late);
    *frames = waiting
        .into_iter()
        .map(|(rendered, _, slot)| (rendered, slot))
        .collect();
    if taken.is_empty() {
        return std::ptr::null_mut();
    }
    let mut out = String::new();
    for (rendered, presented, _) in taken {
        let _ = writeln!(out, "{rendered} {presented}");
    }
    owned_string(&out)
}
