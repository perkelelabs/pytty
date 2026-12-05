//! Pure state machine for direct touchscreen scrolling, kinetic flick glide, tap,
//! one- or two-finger finger-following horizontal tab swipes, and two-finger pinch font zoom.

/// Minimum finger movement (logical pixels) before a touch becomes a drag rather than a tap.
const DRAG_THRESHOLD: f64 = 8.0;
/// Minimum horizontal movement (logical pixels) to lock into a single-finger horizontal tab swipe.
const HORIZONTAL_LOCK: f64 = 20.0;
/// Minimum parallel horizontal movement (logical pixels) to lock into a two-finger tab swipe.
const TWO_FINGER_SWIPE_LOCK: f64 = 16.0;
/// Horizontal motion must exceed vertical motion by this factor to lock horizontally.
const HORIZONTAL_RATIO: f64 = 1.6;
/// Two-finger centroid horizontal travel must exceed separation change by this factor to lock
/// into a tab swipe instead of a pinch (an anchored one-finger pinch has ratio <= 0.5).
const TWO_FINGER_SWIPE_VS_PINCH: f64 = 1.3;
/// Minimum separation change (logical px) to lock a two-finger touch into pinch-to-zoom.
const PINCH_LOCK_PX: f64 = 16.0;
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
pub enum TwoFingerUpdate {
    None,
    /// Two-finger pinch emitted signed font-size steps (`> 0` increase, `< 0` decrease).
    PinchSteps(i32),
    /// Two-finger parallel horizontal drag locked: begin interactive tab swipe at `offset_px`.
    SwipeStartPx(f64),
    /// Continued two-finger horizontal drag delta (logical px, positive = right).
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
    /// Two fingers down; waiting to disambiguate parallel horizontal tab swipe vs pinch zoom.
    TwoFingerPending {
        start_dist: f64,
        start_cx: f64,
        start_cy: f64,
    },
    /// Two-finger parallel horizontal tab swipe active.
    TwoFingerHorizontal {
        last_cx: f64,
    },
    /// Two-finger pinch-to-zoom active; `anchor_dist` updates multiplicatively (with a pixel
    /// floor) on each step for built-in hysteresis without chatter.
    Pinch {
        anchor_dist: f64,
    },
    /// Waiting for all fingers to lift after a multi-touch gesture so lifting one finger first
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

    /// Transitions into two-finger tracking with initial finger separation `dist` and
    /// centroid `(cx, cy)`. If a single-finger horizontal swipe is already active (e.g. when
    /// the second finger of a fast two-finger swipe lands slightly late), it hands off
    /// seamlessly into `TwoFingerHorizontal` without interrupting the active swipe overlay.
    pub fn begin_two_finger(&mut self, dist: f64, cx: f64, cy: f64) {
        if !dist.is_finite() || !cx.is_finite() || !cy.is_finite() {
            self.0 = State::Cooldown;
            return;
        }
        if matches!(self.0, State::Horizontal { .. }) {
            self.0 = State::TwoFingerHorizontal { last_cx: cx };
        } else {
            self.0 = State::TwoFingerPending {
                start_dist: dist.max(0.0),
                start_cx: cx,
                start_cy: cy,
            };
        }
    }

    /// Updates two-finger separation `dist` and centroid `(cx, cy)`. Disambiguates between a
    /// parallel horizontal tab swipe and pinch-to-zoom font sizing.
    pub fn update_two_finger(&mut self, dist: f64, cx: f64, cy: f64) -> TwoFingerUpdate {
        if !dist.is_finite() || !cx.is_finite() || !cy.is_finite() {
            return TwoFingerUpdate::None;
        }
        let dist = dist.max(0.0);
        match self.0 {
            State::TwoFingerPending {
                start_dist,
                start_cx,
                start_cy,
            } => {
                let delta_dist = (dist - start_dist).abs();
                let dx = cx - start_cx;
                let dy = cy - start_cy;
                let ax = dx.abs();
                let ay = dy.abs();
                if ax >= TWO_FINGER_SWIPE_LOCK
                    && ax > ay * HORIZONTAL_RATIO
                    && ax > delta_dist * TWO_FINGER_SWIPE_VS_PINCH
                {
                    self.0 = State::TwoFingerHorizontal { last_cx: cx };
                    TwoFingerUpdate::SwipeStartPx(dx)
                } else if delta_dist >= PINCH_LOCK_PX && delta_dist >= ax * 0.8 {
                    self.0 = State::Pinch {
                        anchor_dist: start_dist,
                    };
                    let steps = self.step_pinch(dist);
                    if steps != 0 {
                        TwoFingerUpdate::PinchSteps(steps)
                    } else {
                        TwoFingerUpdate::None
                    }
                } else {
                    TwoFingerUpdate::None
                }
            }
            State::TwoFingerHorizontal { last_cx } => {
                let dx = cx - last_cx;
                self.0 = State::TwoFingerHorizontal { last_cx: cx };
                if dx.abs() > 0.0 {
                    TwoFingerUpdate::SwipeDeltaPx(dx)
                } else {
                    TwoFingerUpdate::None
                }
            }
            State::Pinch { .. } => {
                let steps = self.step_pinch(dist);
                if steps != 0 {
                    TwoFingerUpdate::PinchSteps(steps)
                } else {
                    TwoFingerUpdate::None
                }
            }
            _ => TwoFingerUpdate::None,
        }
    }

    fn step_pinch(&mut self, dist: f64) -> i32 {
        let State::Pinch { mut anchor_dist } = self.0 else {
            return 0;
        };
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

    /// Ends a two-finger gesture while one or more fingers are still touching: enters cooldown
    /// until all fingers lift. Returns `true` if a horizontal tab swipe was active and should
    /// settle now.
    pub fn end_two_finger(&mut self) -> bool {
        let was_swipe = matches!(
            self.0,
            State::Horizontal { .. } | State::TwoFingerHorizontal { .. }
        );
        if !matches!(self.0, State::Idle) {
            self.0 = State::Cooldown;
        }
        was_swipe
    }

    pub fn is_two_finger(&self) -> bool {
        matches!(
            self.0,
            State::TwoFingerPending { .. }
                | State::TwoFingerHorizontal { .. }
                | State::Pinch { .. }
        )
    }

    pub fn is_multi_touch(&self) -> bool {
        matches!(
            self.0,
            State::TwoFingerPending { .. }
                | State::TwoFingerHorizontal { .. }
                | State::Pinch { .. }
                | State::Cooldown
        )
    }

    pub fn update(&mut self, x: f64, y: f64, time_ms: u32) -> TouchUpdate {
        if !x.is_finite() || !y.is_finite() {
            return TouchUpdate::None;
        }
        match self.0 {
            State::Idle
            | State::TwoFingerPending { .. }
            | State::TwoFingerHorizontal { .. }
            | State::Pinch { .. }
            | State::Cooldown => TouchUpdate::None,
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
            State::Horizontal { .. } | State::TwoFingerHorizontal { .. } => TouchEnd::SwipeEnd,
            _ => TouchEnd::None,
        }
    }

    pub fn cancel(&mut self) -> bool {
        let was_horizontal = matches!(
            self.0,
            State::Horizontal { .. } | State::TwoFingerHorizontal { .. }
        );
        self.0 = State::Idle;
        was_horizontal
    }
}

/// Pure state machine for two-finger touchpad pinch-to-zoom (`TouchpadPinch` scale events).
/// Uses the same multiplicative `PINCH_STEP_RATIO` anchor hysteresis as touchscreen pinch so
/// font-size steps feel consistent across both input devices with zero boundary chatter.
#[derive(Clone, Copy, Debug, Default)]
pub struct TouchpadPinch {
    anchor_scale: Option<f64>,
}

impl TouchpadPinch {
    pub fn begin(&mut self, scale: f64) {
        self.anchor_scale = Some(if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        });
    }

    pub fn update(&mut self, scale: f64) -> i32 {
        if !scale.is_finite() || scale <= 0.0 {
            return 0;
        }
        let Some(mut anchor) = self.anchor_scale else {
            return 0;
        };
        let mut steps = 0;
        while steps < MAX_PINCH_STEPS_PER_EVENT && scale >= anchor * PINCH_STEP_RATIO {
            anchor *= PINCH_STEP_RATIO;
            steps += 1;
        }
        while steps > -MAX_PINCH_STEPS_PER_EVENT && scale <= anchor / PINCH_STEP_RATIO {
            anchor /= PINCH_STEP_RATIO;
            steps -= 1;
        }
        self.anchor_scale = Some(anchor);
        steps
    }

    pub fn end(&mut self) {
        self.anchor_scale = None;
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
        t.begin_two_finger(200.0, 200.0, 100.0);
        assert!(t.is_two_finger());
        // Small spread (10 px) stays undecided and emits nothing.
        assert_eq!(
            t.update_two_finger(210.0, 200.0, 100.0),
            TwoFingerUpdate::None
        );
        // Spread past 240 (+20%) locks pinch and emits +1 step, anchor moves to 240.
        assert_eq!(
            t.update_two_finger(245.0, 200.0, 100.0),
            TwoFingerUpdate::PinchSteps(1)
        );
        // Moving back slightly (230) does NOT immediately step down (hysteresis!).
        assert_eq!(
            t.update_two_finger(230.0, 200.0, 100.0),
            TwoFingerUpdate::None
        );
        // Spread further to 350 (240 -> 288 -> 345.6) -> +2 steps.
        assert_eq!(
            t.update_two_finger(350.0, 200.0, 100.0),
            TwoFingerUpdate::PinchSteps(2)
        );
        // Pinch tightly back to 235 (345.6 -> 288 -> 240) -> -2 steps.
        assert_eq!(
            t.update_two_finger(235.0, 200.0, 100.0),
            TwoFingerUpdate::PinchSteps(-2)
        );
        // Lifting one finger enters cooldown: no stray scroll or tap until all lift.
        assert!(!t.end_two_finger());
        assert!(!t.is_two_finger());
        assert!(t.is_multi_touch());
        assert_eq!(t.update(150.0, 250.0, 50), TouchUpdate::None);
        assert_eq!(t.end(150.0, 250.0, 60), TouchEnd::None);
    }

    #[test]
    fn pinch_from_close_fingers_uses_minimum_pixel_step() {
        let mut t = TouchScroll::default();
        t.begin_two_finger(40.0, 100.0, 100.0);
        // 15 px spread is > 20% of 40 px, yet stays below the 22 px floor -> 0 steps.
        assert_eq!(
            t.update_two_finger(55.0, 100.0, 100.0),
            TwoFingerUpdate::None
        );
        // Reaching 62 px (+22 px) emits +1 step, and returning to 40 px emits -1 step.
        assert_eq!(
            t.update_two_finger(62.0, 100.0, 100.0),
            TwoFingerUpdate::PinchSteps(1)
        );
        assert_eq!(
            t.update_two_finger(40.0, 100.0, 100.0),
            TwoFingerUpdate::PinchSteps(-1)
        );
    }

    #[test]
    fn two_finger_parallel_horizontal_swipe_drives_tab_swipe_and_settles_on_first_lift() {
        let mut t = TouchScroll::default();
        t.begin(200.0, 200.0, 0);
        t.begin_two_finger(80.0, 240.0, 200.0);
        // Both fingers move left by 24 px with minor 3 px separation wobble -> swipe starts.
        assert_eq!(
            t.update_two_finger(83.0, 216.0, 202.0),
            TwoFingerUpdate::SwipeStartPx(-24.0)
        );
        // Further parallel drag streams continuous deltas and ignores separation drift.
        assert_eq!(
            t.update_two_finger(110.0, 160.0, 204.0),
            TwoFingerUpdate::SwipeDeltaPx(-56.0)
        );
        // Lifting the first finger settles the swipe immediately and enters cooldown.
        assert!(t.end_two_finger());
        assert!(t.is_multi_touch());
        assert_eq!(t.update(160.0, 250.0, 40), TouchUpdate::None);
        assert_eq!(t.end(160.0, 250.0, 50), TouchEnd::None);
    }

    #[test]
    fn anchored_one_finger_pinch_never_triggers_horizontal_swipe() {
        let mut t = TouchScroll::default();
        // Finger 0 fixed at x=100, finger 1 moves from x=200 to x=240:
        // dist grows 100 -> 140 (+40), centroid shifts 150 -> 170 (+20).
        t.begin_two_finger(100.0, 150.0, 200.0);
        assert_eq!(
            t.update_two_finger(140.0, 170.0, 200.0),
            TwoFingerUpdate::PinchSteps(1)
        );
    }

    #[test]
    fn late_second_finger_hands_off_active_horizontal_swipe_smoothly() {
        let mut t = TouchScroll::default();
        t.begin(300.0, 200.0, 0);
        assert_eq!(t.update(260.0, 200.0, 16), TouchUpdate::SwipeStartPx(-40.0));
        // Second finger lands late during a fast two-finger swipe: keeps swiping cleanly.
        t.begin_two_finger(70.0, 295.0, 200.0);
        assert_eq!(
            t.update_two_finger(72.0, 245.0, 201.0),
            TwoFingerUpdate::SwipeDeltaPx(-50.0)
        );
        assert!(t.end_two_finger());
    }

    #[test]
    fn touchpad_pinch_emits_font_size_steps_with_hysteresis() {
        let mut p = TouchpadPinch::default();
        p.begin(1.0);
        // Below +20% emits nothing.
        assert_eq!(p.update(1.15), 0);
        // Past 1.20 -> +1 step, anchor advances to 1.20.
        assert_eq!(p.update(1.22), 1);
        // Pulling back slightly to 1.15 stays silent (hysteresis).
        assert_eq!(p.update(1.15), 0);
        // Continuing out to 1.75 (1.20 -> 1.44 -> 1.728) -> +2 steps.
        assert_eq!(p.update(1.75), 2);
        // Pinching back to 1.18 (1.728 -> 1.44 -> 1.20) -> -2 steps.
        assert_eq!(p.update(1.18), -2);
        p.end();
        assert_eq!(p.update(2.0), 0);
    }
}
