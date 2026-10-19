//! Input latency probes for benchmarks (the `latency:` debug automation step): from a key
//! event to the display showing the frame with its echo.

use std::ffi::c_char;
use std::fmt::Write;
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
    pub(crate) fn check(
        &mut self,
        frame: &Frame,
        cursor: (u16, u16, bool),
        renderer: &mut Renderer,
    ) {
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
        renderer.trace_next_present(move |presented| {
            // 0: never displayed (occluded window); no sample.
            if presented > 0.0 {
                let shown = presented * 1e3 - t0 as f64 / 1e6;
                samples
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push([built, shown]);
            }
        });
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
    unsafe { &*surface }.lock().latency.armed = Some((c.to_string(), t0_ns));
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
    let samples = unsafe { &*surface }.lock().latency.samples.clone();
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
