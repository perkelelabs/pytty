//! Pure state machine for direct touchscreen scrolling, kinetic flick glide, tap, and
//! single-finger horizontal tab swipes.

use super::tab_swipe::Direction;

/// Minimum finger movement (logical pixels) before a touch becomes a drag rather than a tap.
const DRAG_THRESHOLD: f64 = 8.0;
/// Minimum horizontal movement (logical pixels) to lock into a horizontal tab swipe.
const HORIZONTAL_LOCK: f64 = 24.0;
/// Horizontal motion must exceed vertical motion by this factor to lock horizontally.
const HORIZONTAL_RATIO: f64 = 1.6;
/// Minimum horizontal displacement (logical pixels) to switch tabs on a touchscreen.
const SWIPE_THRESHOLD: f64 = 80.0;
/// Maximum age (ms) of velocity samples used on finger lift.
const VELOCITY_WINDOW_MS: u32 = 100;
/// Minimum release velocity (logical px/s) to start a kinetic glide.
const MIN_GLIDE_PX_PER_SEC: f64 = 120.0;
/// Cap extreme release velocities from noisy touch digitizers.
const MAX_GLIDE_PX_PER_SEC: f64 = 8000.0;
/// Number of recent `(time_ms, y)` samples retained for velocity estimation.
const MAX_SAMPLES: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TouchUpdate {
    None,
    /// Scroll the terminal by this many logical pixels (negative = up into history,
    /// positive = down toward newer lines).
    ScrollPx(f64),
    /// Horizontal swipe crossed threshold once for this touch gesture.
    SwitchTab(Direction),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TouchEnd {
    None,
    /// Finger lifted without dragging: treat as a tap at `(x, y)`.
    Tap {
        x: f64,
        y: f64,
    },
    /// Finger flicked vertically: start a kinetic glide in logical pixels per second
    /// (negative = up into history, positive = down).
    GlidePxPerSec(f64),
}

#[derive(Clone, Copy, Debug)]
struct SampleWindow {
    entries: [(u32, f64); MAX_SAMPLES],
    len: usize,
}

impl SampleWindow {
    fn new(time_ms: u32, y: f64) -> Self {
        let mut entries = [(0, 0.0); MAX_SAMPLES];
        entries[0] = (time_ms, y);
        Self { entries, len: 1 }
    }

    fn push(&mut self, time_ms: u32, y: f64) {
        if self.len > 0 && self.entries[self.len - 1].0 == time_ms {
            self.entries[self.len - 1].1 = y;
            return;
        }
        if self.len < MAX_SAMPLES {
            self.entries[self.len] = (time_ms, y);
            self.len += 1;
        } else {
            self.entries.copy_within(1.., 0);
            self.entries[MAX_SAMPLES - 1] = (time_ms, y);
        }
    }

    /// Release scroll velocity in logical px/s (positive = scroll down, i.e. finger moving up).
    fn scroll_velocity(&self, end_time_ms: u32) -> f64 {
        if self.len < 2 {
            return 0.0;
        }
        let (last_t, last_y) = self.entries[self.len - 1];
        if end_time_ms.wrapping_sub(last_t) > VELOCITY_WINDOW_MS {
            return 0.0;
        }
        // Pick the oldest sample within VELOCITY_WINDOW_MS of the last movement.
        let mut oldest = None;
        for &(t, y) in &self.entries[..self.len - 1] {
            if last_t.wrapping_sub(t) <= VELOCITY_WINDOW_MS {
                oldest = Some((t, y));
                break;
            }
        }
        let Some((first_t, first_y)) = oldest else {
            return 0.0;
        };
        let dt_ms = last_t.wrapping_sub(first_t);
        if dt_ms == 0 {
            return 0.0;
        }
        // Finger moving down (+dy) scrolls up (-scroll), so negate.
        let finger_vel = (last_y - first_y) / (f64::from(dt_ms) / 1000.0);
        let scroll_vel = -finger_vel;
        if scroll_vel.abs() < MIN_GLIDE_PX_PER_SEC {
            0.0
        } else {
            scroll_vel.clamp(-MAX_GLIDE_PX_PER_SEC, MAX_GLIDE_PX_PER_SEC)
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
enum State {
    #[default]
    Idle,
    Pending {
        start_x: f64,
        start_y: f64,
        samples: SampleWindow,
    },
    Vertical {
        last_y: f64,
        samples: SampleWindow,
    },
    Horizontal {
        start_x: f64,
    },
    Swiped,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TouchScroll(State);

impl TouchScroll {
    pub fn begin(&mut self, x: f64, y: f64, time_ms: u32) {
        if !x.is_finite() || !y.is_finite() {
            self.0 = State::Idle;
            return;
        }
        self.0 = State::Pending {
            start_x: x,
            start_y: y,
            samples: SampleWindow::new(time_ms, y),
        };
    }

    pub fn update(&mut self, x: f64, y: f64, time_ms: u32) -> TouchUpdate {
        if !x.is_finite() || !y.is_finite() {
            return TouchUpdate::None;
        }
        match self.0 {
            State::Idle | State::Swiped => TouchUpdate::None,
            State::Pending {
                start_x,
                start_y,
                mut samples,
            } => {
                samples.push(time_ms, y);
                let dx = x - start_x;
                let dy = y - start_y;
                let ax = dx.abs();
                let ay = dy.abs();
                if ax >= HORIZONTAL_LOCK && ax > ay * HORIZONTAL_RATIO {
                    self.0 = State::Horizontal { start_x };
                    self.check_horizontal(start_x, x)
                } else if ay >= DRAG_THRESHOLD && ay >= ax {
                    self.0 = State::Vertical { last_y: y, samples };
                    TouchUpdate::ScrollPx(-dy)
                } else {
                    self.0 = State::Pending {
                        start_x,
                        start_y,
                        samples,
                    };
                    TouchUpdate::None
                }
            }
            State::Vertical {
                last_y,
                mut samples,
            } => {
                let dy = y - last_y;
                samples.push(time_ms, y);
                self.0 = State::Vertical { last_y: y, samples };
                if dy.abs() > 0.0 {
                    TouchUpdate::ScrollPx(-dy)
                } else {
                    TouchUpdate::None
                }
            }
            State::Horizontal { start_x } => self.check_horizontal(start_x, x),
        }
    }

    pub fn end(&mut self, x: f64, y: f64, time_ms: u32) -> TouchEnd {
        let state = std::mem::take(&mut self.0);
        match state {
            State::Pending { .. } if x.is_finite() && y.is_finite() => TouchEnd::Tap { x, y },
            State::Vertical { mut samples, .. } => {
                if y.is_finite() {
                    samples.push(time_ms, y);
                }
                let vel = samples.scroll_velocity(time_ms);
                if vel.abs() > 0.0 {
                    TouchEnd::GlidePxPerSec(vel)
                } else {
                    TouchEnd::None
                }
            }
            _ => TouchEnd::None,
        }
    }

    pub fn cancel(&mut self) {
        self.0 = State::Idle;
    }

    fn check_horizontal(&mut self, start_x: f64, x: f64) -> TouchUpdate {
        let dx = x - start_x;
        // Content follows finger: swiping left (-dx) pulls the next tab in from the right.
        if dx <= -SWIPE_THRESHOLD {
            self.0 = State::Swiped;
            TouchUpdate::SwitchTab(Direction::Next)
        } else if dx >= SWIPE_THRESHOLD {
            self.0 = State::Swiped;
            TouchUpdate::SwitchTab(Direction::Previous)
        } else {
            TouchUpdate::None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_without_drag_reports_tap() {
        let mut t = TouchScroll::default();
        t.begin(100.0, 200.0, 10);
        assert_eq!(t.update(102.0, 203.0, 25), TouchUpdate::None);
        assert_eq!(
            t.end(102.0, 203.0, 40),
            TouchEnd::Tap { x: 102.0, y: 203.0 }
        );
    }

    #[test]
    fn dragging_finger_down_scrolls_up_into_history_and_glides() {
        let mut t = TouchScroll::default();
        t.begin(100.0, 100.0, 100);
        // Finger moves down 20 px -> scroll up (-20 px).
        assert_eq!(t.update(101.0, 120.0, 116), TouchUpdate::ScrollPx(-20.0));
        // Finger moves down another 40 px -> scroll up (-40 px).
        assert_eq!(t.update(101.0, 160.0, 132), TouchUpdate::ScrollPx(-40.0));
        match t.end(101.0, 160.0, 136) {
            TouchEnd::GlidePxPerSec(v) => {
                assert!(v < -1000.0, "expected upward glide velocity, got {v}");
            }
            other => panic!("expected glide, got {other:?}"),
        }
    }

    #[test]
    fn pausing_finger_before_lift_produces_no_glide() {
        let mut t = TouchScroll::default();
        t.begin(100.0, 300.0, 100);
        assert_eq!(t.update(100.0, 240.0, 120), TouchUpdate::ScrollPx(60.0));
        // Finger held still for 200 ms before lifting.
        assert_eq!(t.end(100.0, 240.0, 320), TouchEnd::None);
    }

    #[test]
    fn horizontal_touch_swipe_switches_tab_once() {
        let mut t = TouchScroll::default();
        t.begin(300.0, 200.0, 10);
        assert_eq!(t.update(260.0, 204.0, 25), TouchUpdate::None);
        assert_eq!(
            t.update(210.0, 205.0, 40),
            TouchUpdate::SwitchTab(Direction::Next)
        );
        assert_eq!(t.update(120.0, 205.0, 55), TouchUpdate::None);
        assert_eq!(t.end(120.0, 205.0, 70), TouchEnd::None);
    }
}
