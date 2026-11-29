//! Timing probes for benchmarks (docs/performance.md): input latency (the `latency:` debug
//! automation step, from a key event to the display showing the frame with its echo), when
//! a surface's first frames were rendered and shown (launch and new-pane timings), when
//! each frame reached the display while recording (frame pacing), and the text of each frame
//! presented while recording screens (what the user saw, frame by frame). They cost nothing
//! until armed, besides a few clock reads for a surface's first frames.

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
    /// Shared with the surface, which reads it without waiting for a draw.
    pub(crate) timeline: Arc<Timeline>,
    pub(crate) presents: PresentLog,
    pub(crate) screens: ScreenLog,
}

impl Probes {
    /// For a surface created now.
    pub(crate) fn new() -> Self {
        let timeline = Timeline::default();
        timeline.created.store(now_ns(), Ordering::Release);
        Self {
            timeline: Arc::new(timeline),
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
/// Atomics, so the main thread reads them (`until:` steps poll them) while a draw waits for
/// a drawable.
#[derive(Default)]
pub(crate) struct Timeline {
    created: AtomicU64,
    first_draw: AtomicU64,
    renderer_ready: AtomicU64,
    first_render: AtomicU64,
    content_render: AtomicU64,
    /// Written by Metal's presented handler.
    first_present: Arc<AtomicU64>,
    content_present: Arc<AtomicU64>,
}

/// Stores the time now in `slot` unless it holds one.
fn mark_first(slot: &AtomicU64) {
    let _ = slot.compare_exchange(0, now_ns(), Ordering::AcqRel, Ordering::Acquire);
}

impl Timeline {
    pub(crate) fn draw_started(&self) {
        mark_first(&self.first_draw);
    }

    pub(crate) fn renderer_ready(&self) {
        mark_first(&self.renderer_ready);
    }

    /// The first frames rendered, and the first that reach the display: a frame rendered
    /// while the window is not shown yet never does (the frontend draws again once it is).
    fn frame(&self, frame: &Frame, hooks: &mut Vec<PresentHook>) {
        mark_first(&self.first_render);
        if self.first_present.load(Ordering::Acquire) == 0 {
            hooks.push(store_first_presented(&self.first_present));
        }
        // The first text a new pane shows is the shell's prompt (it stays: later frames
        // count as having it without looking again).
        if self.content_render.load(Ordering::Acquire) == 0
            && frame
                .rows
                .iter()
                .any(|row| row.cells.iter().any(|cell| !cell.text.trim().is_empty()))
        {
            mark_first(&self.content_render);
        }
        if self.content_render.load(Ordering::Acquire) != 0
            && self.content_present.load(Ordering::Acquire) == 0
        {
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

/// The text of every frame presented while recording, with when it was presented.
#[derive(Default)]
pub(crate) struct ScreenLog {
    recording: bool,
    /// Per frame: "frame <presented ns>" and a "|<text>" line per row (blank cells as spaces,
    /// trailing blanks cut).
    out: String,
    frames: usize,
}

/// A recording keeps at most this many frames (a few MB of text).
const MAX_SCREENS: usize = 20_000;

impl ScreenLog {
    /// After `frame` was rendered and handed to the display (not for a frame skipped for
    /// want of a drawable, which never shows).
    pub(crate) fn presented(&mut self, frame: &Frame) {
        if !self.recording || self.frames >= MAX_SCREENS {
            return;
        }
        self.frames += 1;
        let _ = writeln!(self.out, "frame {}", now_ns());
        for row in &frame.rows {
            let start = self.out.len();
            self.out.push('|');
            for cell in &row.cells {
                self.out.push_str(if cell.text.is_empty() {
                    " "
                } else {
                    &cell.text
                });
            }
            let end = self.out[start..].trim_end().len() + start;
            self.out.truncate(end);
            self.out.push('\n');
        }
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
/// Does not wait for a draw in progress.
///
/// # Safety
/// `surface` is live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_surface_debug_timeline(
    surface: *mut KukkaSurface,
) -> KukkaSurfaceTimeline {
    let t = &unsafe { &*surface }.timeline;
    let get = |slot: &AtomicU64| slot.load(Ordering::Acquire);
    KukkaSurfaceTimeline {
        created: get(&t.created),
        first_draw: get(&t.first_draw),
        renderer_ready: get(&t.renderer_ready),
        first_render: get(&t.first_render),
        first_present: get(&t.first_present),
        content_render: get(&t.content_render),
        content_present: get(&t.content_present),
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

/// Starts or stops recording the text of each frame of `surface` that is presented: what
/// the pane showed, frame by frame (`kukka_surface_debug_screens_take`). Starting drops
/// what an earlier recording left.
///
/// # Safety
/// `surface` is live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_surface_debug_record_screens(surface: *mut KukkaSurface, on: bool) {
    let screens = &mut unsafe { &*surface }.lock().probes.screens;
    if on && !screens.recording {
        *screens = ScreenLog::default();
    }
    screens.recording = on;
}

/// The frames recorded since recording started or the last call: per frame a line
/// "frame <ns>" (when it was presented, `CLOCK_UPTIME_RAW`), then one line per row, its text after a "|"
/// (blank cells as spaces, trailing blanks cut). At most 20000 frames per recording.
/// Owned (`kukka_string_free`); NULL without any.
///
/// # Safety
/// `surface` is live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_surface_debug_screens_take(
    surface: *mut KukkaSurface,
) -> *mut c_char {
    let out = std::mem::take(&mut unsafe { &*surface }.lock().probes.screens.out);
    if out.is_empty() {
        return std::ptr::null_mut();
    }
    owned_string(&out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kukka_core::frame_types::{Cell, Row};

    fn row(text: &str) -> Row {
        Row {
            cells: text
                .chars()
                .map(|c| Cell {
                    text: if c == ' ' {
                        "".into()
                    } else {
                        c.to_string().into()
                    },
                    ..Cell::default()
                })
                .collect(),
            ..Row::default()
        }
    }

    /// Each presented frame comes as its rows' text, blanks as spaces, trailing ones cut;
    /// nothing while not recording.
    #[test]
    fn screens_record_the_text_of_presented_frames() {
        let frame = Frame {
            rows: vec![row("ab c  "), row("   "), row(" x")],
            ..Frame::default()
        };
        let mut log = ScreenLog::default();
        log.presented(&frame);
        assert!(log.out.is_empty(), "not recording");
        log.recording = true;
        log.presented(&frame);
        let (header, rows) = log.out.split_once('\n').unwrap();
        assert!(header.starts_with("frame "), "{header}");
        assert_eq!(rows, "|ab c\n|\n| x\n");
    }
}
