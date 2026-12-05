//! Pure state machine for direct touchscreen scrolling, kinetic flick glide, tap,
//! finger-following horizontal tab swipes, and two-finger pinch-to-zoom font sizing.

/// Minimum finger movement (logical pixels) before a touch becomes a drag rather than a tap.
const DRAG_THRESHOLD: f64 = 8.0;
/// Minimum horizontal movement (logical pixels) to lock into a horizontal tab swipe.
const HORIZONTAL_LOCK: f64 = 20.0;
/// Horizontal motion must exceed vertical motion by this factor to lock horizontally.
const HORIZONTAL_RATIO: f64 = 1.6;
/// Maximum age (ms) of velocity samples used on finger lift.
const VELOCITY_WINDOW_MS: u32 = 100;
/// Minimum release velocity (logical px/s) to start a kinetic glide.
const MIN_GLIDE_PX_PER_SEC: f64 = 120.0;
/// Cap extreme release velocities from noisy touch digitizers.
const MAX_GLIDE_PX_PER_SEC: f64 = 8000.0;
/// Number of recent `(time_ms, y)` samples retained for velocity estimation.
const MAX_SAMPLES: usize = 8;
/// Multiplicative scale factor per +/-1 pt font zoom step (~20% spread/pinch per point).
const PINCH_STEP_RATIO: f64 = 1.20;
/// Minimum finger separation change (logical px) per step so close fingers stay calm.
const MIN_PINCH_STEP_PX: f64 = 22.0;
/// Maximum steps emitted from a single noisy event.
const MAX_PINCH_STEPS_PER_EVENT: i32 = 6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TouchUpdate {
    None,
    /// Scroll the terminal by this many logical pixels (negative = up into history,
    /// positive = down toward newer lines).
    ScrollPx(f64),
    /// Horizontal drag locked on the touchscreen: begin interactive tab swipe at `offset_px`.
    SwipeStartPx(f64),
    /// Continued horizontal drag delta on the touchscreen (logical px, positive = right).
    SwipeDeltaPx(f64),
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
    /// Finger lifted from an interactive horizontal tab swipe: settle or snap back.
    SwipeEnd,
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
        last_x: f64,
    },
    /// Two-finger pinch-to-zoom active; `anchor_dist` updates multiplicatively on each step
    /// for built-in hysteresis without chatter.
    Pinch {
        anchor_dist: f64,
    },
    /// Waiting for all fingers to lift after a multi-touch pinch so lifting one finger first
    /// never triggers a stray scroll, tap, or tab swipe.
    Cooldown,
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

    /// Transitions into two-finger pinch-to-zoom with initial finger separation `dist`.
    /// Returns `true` if an interactive horizontal tab swipe was active and should be ended.
    pub fn begin_pinch(&mut self, dist: f64) -> bool {
        let was_horizontal = matches!(self.0, State::Horizontal { .. });
        let anchor_dist = if dist.is_finite() { dist.max(0.0) } else { 0.0 };
        self.0 = State::Pinch { anchor_dist };
        was_horizontal
    }

    /// Updates two-finger pinch distance and returns the signed number of font-size steps
    /// (`> 0` increase, `< 0` decrease, `0` unchanged).
    pub fn update_pinch(&mut self, dist: f64) -> i32 {
        if !dist.is_finite() {
            return 0;
        }
        let State::Pinch { mut anchor_dist } = self.0 else {
            return 0;
        };
        let dist = dist.max(0.0);
        let mut steps = 0;
        while steps < MAX_PINCH_STEPS_PER_EVENT {
            let next_up = (anchor_dist * PINCH_STEP_RATIO).max(anchor_dist + MIN_PINCH_STEP_PX);
            if dist >= next_up {
                anchor_dist = next_up;
                steps += 1;
            } else {
                break;
            }
        }
        while steps > -MAX_PINCH_STEPS_PER_EVENT {
            let next_down = (anchor_dist / PINCH_STEP_RATIO).min(anchor_dist - MIN_PINCH_STEP_PX);
            if next_down >= 0.0 && dist <= next_down {
                anchor_dist = next_down;
                steps -= 1;
            } else {
                break;
            }
        }
        self.0 = State::Pinch { anchor_dist };
        steps
    }

    /// Ends a two-finger pinch while one or more fingers are still touching: enters cooldown
    /// until all fingers lift.
    pub fn end_pinch(&mut self) {
        if matches!(self.0, State::Pinch { .. }) {
            self.0 = State::Cooldown;
        }
    }

    pub fn is_pinching(&self) -> bool {
        matches!(self.0, State::Pinch { .. })
    }

    pub fn is_multi_touch(&self) -> bool {
        matches!(self.0, State::Pinch { .. } | State::Cooldown)
    }

    pub fn update(&mut self, x: f64, y: f64, time_ms: u32) -> TouchUpdate {
        if !x.is_finite() || !y.is_finite() {
            return TouchUpdate::None;
        }
        match self.0 {
            State::Idle | State::Pinch { .. } | State::Cooldown => TouchUpdate::None,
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
                    self.0 = State::Horizontal { last_x: x };
                    TouchUpdate::SwipeStartPx(dx)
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
            State::Horizontal { last_x } => {
                let dx = x - last_x;
                self.0 = State::Horizontal { last_x: x };
                if dx.abs() > 0.0 {
                    TouchUpdate::SwipeDeltaPx(dx)
                } else {
                    TouchUpdate::None
                }
            }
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
            State::Horizontal { .. } => TouchEnd::SwipeEnd,
            _ => TouchEnd::None,
        }
    }

    pub fn cancel(&mut self) -> bool {
        let was_horizontal = matches!(self.0, State::Horizontal { .. });
        self.0 = State::Idle;
        was_horizontal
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
        assert_eq!(t.update(101.0, 120.0, 116), TouchUpdate::ScrollPx(-20.0));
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
        assert_eq!(t.end(100.0, 240.0, 320), TouchEnd::None);
    }

    #[test]
    fn horizontal_touch_drag_emits_continuous_deltas_and_swipe_end() {
        let mut t = TouchScroll::default();
        t.begin(300.0, 200.0, 10);
        assert_eq!(t.update(270.0, 202.0, 25), TouchUpdate::SwipeStartPx(-30.0));
        assert_eq!(t.update(210.0, 205.0, 40), TouchUpdate::SwipeDeltaPx(-60.0));
        assert_eq!(t.end(210.0, 205.0, 55), TouchEnd::SwipeEnd);
    }

    #[test]
    fn pinch_spread_and_shrink_emit_font_size_steps_with_hysteresis() {
        let mut t = TouchScroll::default();
        t.begin(100.0, 100.0, 0);
        assert!(!t.begin_pinch(200.0));
        assert!(t.is_pinching());
        // Small noise (< 20%) does nothing.
        assert_eq!(t.update_pinch(230.0), 0);
        // Spread past 240 (+20%) -> +1 step, anchor moves to 240.
        assert_eq!(t.update_pinch(245.0), 1);
        // Moving back slightly (230) does NOT immediately step down (hysteresis!).
        assert_eq!(t.update_pinch(230.0), 0);
        // Spread further to 350 (240 -> 288 -> 345.6) -> +2 steps.
        assert_eq!(t.update_pinch(350.0), 2);
        // Pinch tightly back to 235 (345.6 -> 288 -> 240) -> -2 steps.
        assert_eq!(t.update_pinch(235.0), -2);
        // Lifting one finger enters cooldown: no stray scroll or tap until all lift.
        t.end_pinch();
        assert!(!t.is_pinching());
        assert!(t.is_multi_touch());
        assert_eq!(t.update(150.0, 250.0, 50), TouchUpdate::None);
        assert_eq!(t.end(150.0, 250.0, 60), TouchEnd::None);
    }

    #[test]
    fn pinch_from_close_fingers_uses_minimum_pixel_step() {
        let mut t = TouchScroll::default();
        assert!(!t.begin_pinch(40.0));
        // 15 px spread is > 20% of 40 px, yet stays below the 22 px floor -> 0 steps.
        assert_eq!(t.update_pinch(55.0), 0);
        // Reaching 62 px (+22 px) emits +1 step, and returning to 40 px emits -1 step.
        assert_eq!(t.update_pinch(62.0), 1);
        assert_eq!(t.update_pinch(40.0), -1);
    }

    #[test]
    fn second_finger_during_horizontal_swipe_signals_swipe_cleanup() {
        let mut t = TouchScroll::default();
        t.begin(300.0, 200.0, 0);
        assert_eq!(t.update(260.0, 200.0, 16), TouchUpdate::SwipeStartPx(-40.0));
        assert!(t.begin_pinch(180.0));
    }
}
