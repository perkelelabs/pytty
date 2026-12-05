//! Pure state machine and physics for finger-following tab swipes.
//!
//! Tracks one continuous horizontal gesture (two-finger touchpad scroll or single-finger
//! touchscreen drag) in logical pixels, locks early to either vertical or horizontal so
//! diagonal terminal scrollback never misfires a tab switch, tracks the offset 1:1 with the
//! fingers, and runs a smooth ease-out settle animation on release to either commit the
//! neighbor tab or snap back.

/// Minimum displacement (logical pixels) before locking to an axis on a touchpad.
const LOCK_THRESHOLD: f64 = 14.0;
/// Horizontal motion must exceed vertical motion by this factor to lock horizontally.
const HORIZONTAL_RATIO: f64 = 1.5;
/// Vertical motion exceeding horizontal motion by this factor locks vertically.
const VERTICAL_RATIO: f64 = 1.2;
/// Multiplier from GTK `ScrollUnit::Surface` touchpad pixels to visual slide pixels
/// (matches GTK's `MAGIC_SCROLL_FACTOR` / `TOUCHPAD_GAIN`).
pub const TOUCHPAD_SWIPE_GAIN: f64 = 2.5;
/// Fraction of tab width dragged that commits the switch even at zero release velocity.
const COMMIT_FRACTION: f64 = 0.25;
/// Minimum flick velocity (logical px/s) in the drag direction to commit a short swipe.
const COMMIT_VELOCITY_PX_S: f64 = 550.0;
/// Minimum displacement (logical px) required for a velocity-based flick commit.
const MIN_FLICK_PX: f64 = 24.0;
/// Rubber-band resistance when there is only one tab to show.
const RUBBER_BAND: f64 = 0.22;
/// Base settle animation duration in microseconds (180 ms).
const SETTLE_DURATION_US: f64 = 180_000.0;
/// Velocity sample window in microseconds (80 ms).
const VELOCITY_WINDOW_US: i64 = 80_000;
const MAX_SAMPLES: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Next,
    Previous,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DragOutcome {
    /// Let the scroll event pass through to the terminal (vertical scroll or undecided).
    Pass,
    /// Interactive horizontal drag is active at `offset_px` (< 0 shows Next on the right,
    /// > 0 shows Previous on the left). Suppresses vertical terminal scroll.
    Drag { offset_px: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TickOutcome {
    /// Animation still running at `offset_px`.
    Running { offset_px: f64 },
    /// Animation reached target: commit `Some(dir)` or cancel (`None`).
    Finished { commit: Option<Direction> },
}

#[derive(Clone, Copy, Debug, Default)]
struct VelocityTracker {
    entries: [(i64, f64); MAX_SAMPLES],
    len: usize,
}

impl VelocityTracker {
    fn new(time_us: i64, offset_px: f64) -> Self {
        let mut entries = [(0, 0.0); MAX_SAMPLES];
        entries[0] = (time_us, offset_px);
        Self { entries, len: 1 }
    }

    fn push(&mut self, time_us: i64, offset_px: f64) {
        if self.len > 0 && self.entries[self.len - 1].0 == time_us {
            self.entries[self.len - 1].1 = offset_px;
            return;
        }
        if self.len < MAX_SAMPLES {
            self.entries[self.len] = (time_us, offset_px);
            self.len += 1;
        } else {
            self.entries.copy_within(1.., 0);
            self.entries[MAX_SAMPLES - 1] = (time_us, offset_px);
        }
    }

    /// Estimated velocity of `offset_px` in logical px/s at release time.
    fn velocity_px_s(&self, end_us: i64) -> f64 {
        if self.len < 2 {
            return 0.0;
        }
        let (last_t, last_x) = self.entries[self.len - 1];
        if end_us - last_t > VELOCITY_WINDOW_US {
            return 0.0;
        }
        let mut oldest = None;
        for &(t, x) in &self.entries[..self.len - 1] {
            if last_t - t <= VELOCITY_WINDOW_US {
                oldest = Some((t, x));
                break;
            }
        }
        let Some((first_t, first_x)) = oldest else {
            return 0.0;
        };
        let dt_us = last_t - first_t;
        if dt_us <= 0 {
            return 0.0;
        }
        (last_x - first_x) / (dt_us as f64 / 1_000_000.0)
    }
}

#[derive(Clone, Copy, Debug, Default)]
enum State {
    #[default]
    Idle,
    Pending {
        sum_x: f64,
        sum_y: f64,
    },
    Vertical,
    Dragging {
        offset_px: f64,
        tracker: VelocityTracker,
    },
    Settling {
        start_px: f64,
        target_px: f64,
        start_us: i64,
        duration_us: f64,
        commit: Option<Direction>,
    },
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TabSwipe(State);

impl TabSwipe {
    /// Starts a new gesture. If a previous settle was mid-commit, returns that pending
    /// commit direction so the caller can complete the tab switch before beginning the new
    /// drag seamlessly.
    pub fn begin(&mut self) -> Option<Direction> {
        let pending_commit = match self.0 {
            State::Settling { commit, .. } => commit,
            _ => None,
        };
        self.0 = State::Pending {
            sum_x: 0.0,
            sum_y: 0.0,
        };
        pending_commit
    }

    /// Starts an already-locked horizontal drag (used by direct touchscreen swipes after
    /// `TouchScroll` has already decided the gesture is horizontal).
    pub fn begin_direct_drag(
        &mut self,
        initial_offset_px: f64,
        time_us: i64,
        width: f64,
        can_switch: bool,
    ) -> (Option<Direction>, f64) {
        let pending_commit = match self.0 {
            State::Settling { commit, .. } => commit,
            _ => None,
        };
        let offset = clamp_offset(initial_offset_px, width, can_switch);
        self.0 = State::Dragging {
            offset_px: offset,
            tracker: VelocityTracker::new(time_us, offset),
        };
        (pending_commit, offset)
    }

    /// Feeds one direct horizontal drag delta (in screen pixels, positive = right).
    pub fn update_direct_drag(
        &mut self,
        delta_px: f64,
        time_us: i64,
        width: f64,
        can_switch: bool,
    ) -> Option<f64> {
        if !delta_px.is_finite() {
            return None;
        }
        let State::Dragging {
            offset_px,
            mut tracker,
        } = self.0
        else {
            return None;
        };
        let step = if can_switch {
            delta_px
        } else {
            delta_px * RUBBER_BAND
        };
        let next = clamp_offset(offset_px + step, width, can_switch);
        tracker.push(time_us, next);
        self.0 = State::Dragging {
            offset_px: next,
            tracker,
        };
        Some(next)
    }

    /// Feeds one touchpad scroll delta `(dx, dy)` in `ScrollUnit::Surface` pixels.
    ///
    /// With natural scrolling (GNOME/macOS default), swiping two fingers left produces
    /// positive `dx` -> content slides left (`offset_px < 0`), revealing `Next` on the right.
    pub fn scroll_touchpad(
        &mut self,
        dx: f64,
        dy: f64,
        time_us: i64,
        width: f64,
        can_switch: bool,
    ) -> DragOutcome {
        if !dx.is_finite() || !dy.is_finite() {
            return DragOutcome::Pass;
        }
        match self.0 {
            State::Idle => {
                self.0 = State::Pending {
                    sum_x: 0.0,
                    sum_y: 0.0,
                };
                self.scroll_touchpad(dx, dy, time_us, width, can_switch)
            }
            State::Vertical => DragOutcome::Pass,
            State::Settling { .. } => {
                // Ignore stray tail events after release while settling.
                DragOutcome::Drag {
                    offset_px: self.current_offset().unwrap_or(0.0),
                }
            }
            State::Pending { sum_x, sum_y } => {
                let sum_x = sum_x + dx;
                let sum_y = sum_y + dy;
                let ax = sum_x.abs();
                let ay = sum_y.abs();
                if ax >= LOCK_THRESHOLD && ax > ay * HORIZONTAL_RATIO {
                    let raw = -sum_x * TOUCHPAD_SWIPE_GAIN;
                    let offset = clamp_offset(
                        if can_switch { raw } else { raw * RUBBER_BAND },
                        width,
                        can_switch,
                    );
                    self.0 = State::Dragging {
                        offset_px: offset,
                        tracker: VelocityTracker::new(time_us, offset),
                    };
                    DragOutcome::Drag { offset_px: offset }
                } else if ay >= LOCK_THRESHOLD && ay >= ax * VERTICAL_RATIO {
                    self.0 = State::Vertical;
                    DragOutcome::Pass
                } else {
                    self.0 = State::Pending { sum_x, sum_y };
                    DragOutcome::Pass
                }
            }
            State::Dragging {
                offset_px,
                mut tracker,
            } => {
                let step = -dx * TOUCHPAD_SWIPE_GAIN;
                let step = if can_switch { step } else { step * RUBBER_BAND };
                let next = clamp_offset(offset_px + step, width, can_switch);
                tracker.push(time_us, next);
                self.0 = State::Dragging {
                    offset_px: next,
                    tracker,
                };
                DragOutcome::Drag { offset_px: next }
            }
        }
    }

    /// Ends the active drag and transitions into a settle animation if dragging.
    /// Returns `true` when a settle animation should be ticked until `Finished`.
    pub fn end(&mut self, time_us: i64, width: f64, can_switch: bool) -> bool {
        let State::Dragging { offset_px, tracker } = self.0 else {
            if !matches!(self.0, State::Settling { .. }) {
                self.0 = State::Idle;
            }
            return false;
        };
        let width = width.max(1.0);
        let vel = tracker.velocity_px_s(time_us);
        let commit = if !can_switch {
            None
        } else if offset_px < 0.0
            && (-offset_px >= width * COMMIT_FRACTION
                || (vel <= -COMMIT_VELOCITY_PX_S && -offset_px >= MIN_FLICK_PX))
        {
            Some(Direction::Next)
        } else if offset_px > 0.0
            && (offset_px >= width * COMMIT_FRACTION
                || (vel >= COMMIT_VELOCITY_PX_S && offset_px >= MIN_FLICK_PX))
        {
            Some(Direction::Previous)
        } else {
            None
        };
        let target_px = match commit {
            Some(Direction::Next) => -width,
            Some(Direction::Previous) => width,
            None => 0.0,
        };
        let remaining = (target_px - offset_px).abs() / width;
        // Scale duration smoothly with remaining distance (110 ms .. 210 ms).
        let duration_us =
            (SETTLE_DURATION_US * (0.6 + 0.55 * remaining)).clamp(110_000.0, 210_000.0);
        self.0 = State::Settling {
            start_px: offset_px,
            target_px,
            start_us: time_us,
            duration_us,
            commit,
        };
        true
    }

    /// Advances the settle animation to `now_us` using cubic ease-out.
    pub fn tick(&mut self, now_us: i64) -> TickOutcome {
        let State::Settling {
            start_px,
            target_px,
            start_us,
            duration_us,
            commit,
        } = self.0
        else {
            return TickOutcome::Finished { commit: None };
        };
        let elapsed = (now_us - start_us).max(0) as f64;
        let t = (elapsed / duration_us).clamp(0.0, 1.0);
        if t >= 1.0 {
            self.0 = State::Idle;
            return TickOutcome::Finished { commit };
        }
        // Smooth cubic ease-out: fast start matching finger momentum, gentle landing.
        let eased = 1.0 - (1.0 - t).powi(3);
        let offset_px = start_px + (target_px - start_px) * eased;
        TickOutcome::Running { offset_px }
    }

    pub fn is_active(&self) -> bool {
        matches!(self.0, State::Dragging { .. } | State::Settling { .. })
    }

    pub fn cancel(&mut self) {
        self.0 = State::Idle;
    }

    fn current_offset(&self) -> Option<f64> {
        match self.0 {
            State::Dragging { offset_px, .. } => Some(offset_px),
            State::Settling { start_px, .. } => Some(start_px),
            _ => None,
        }
    }
}

fn clamp_offset(offset: f64, width: f64, can_switch: bool) -> f64 {
    let limit = if can_switch {
        width.max(1.0)
    } else {
        (width * 0.25).max(1.0)
    };
    offset.clamp(-limit, limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touchpad_drag_follows_fingers_and_commits_past_quarter_width() {
        let mut s = TabSwipe::default();
        assert_eq!(s.begin(), None);
        // Below lock threshold passes through.
        assert_eq!(
            s.scroll_touchpad(8.0, 1.0, 0, 1000.0, true),
            DragOutcome::Pass
        );
        // Crosses lock threshold (16 >= 14): drags left (negative offset).
        let DragOutcome::Drag { offset_px } = s.scroll_touchpad(8.0, 1.0, 10_000, 1000.0, true)
        else {
            panic!("expected Drag");
        };
        assert!((offset_px - (-40.0)).abs() < 1e-6);
        // Drag past 25% width (-250 px) slowly.
        let DragOutcome::Drag { offset_px } = s.scroll_touchpad(100.0, 0.0, 200_000, 1000.0, true)
        else {
            panic!("expected Drag");
        };
        assert!((offset_px - (-290.0)).abs() < 1e-6);
        // Release starts settle to Next (-1000 px).
        assert!(s.end(220_000, 1000.0, true));
        match s.tick(300_000) {
            TickOutcome::Running { offset_px } => {
                assert!(offset_px < -290.0 && offset_px > -1000.0);
            }
            other => panic!("expected Running, got {other:?}"),
        }
        assert_eq!(
            s.tick(600_000),
            TickOutcome::Finished {
                commit: Some(Direction::Next)
            }
        );
    }

    #[test]
    fn quick_flick_commits_even_below_quarter_width() {
        let mut s = TabSwipe::default();
        s.begin();
        // Fast flick right (negative dx -> positive offset): 20 px in 16 ms = 3125 px/s.
        s.scroll_touchpad(-20.0, 0.0, 0, 1200.0, true);
        s.scroll_touchpad(-20.0, 0.0, 16_000, 1200.0, true);
        assert!(s.end(20_000, 1200.0, true));
        assert_eq!(
            s.tick(500_000),
            TickOutcome::Finished {
                commit: Some(Direction::Previous)
            }
        );
    }

    #[test]
    fn slow_short_drag_snaps_back_without_switching() {
        let mut s = TabSwipe::default();
        s.begin();
        s.scroll_touchpad(20.0, 0.0, 0, 1000.0, true);
        s.scroll_touchpad(10.0, 0.0, 200_000, 1000.0, true);
        // Release after holding still (0 velocity, only 75 px < 250 px).
        assert!(s.end(350_000, 1000.0, true));
        assert_eq!(s.tick(700_000), TickOutcome::Finished { commit: None });
    }

    #[test]
    fn vertical_scroll_with_horizontal_drift_never_starts_drag() {
        let mut s = TabSwipe::default();
        s.begin();
        assert_eq!(
            s.scroll_touchpad(4.0, 20.0, 0, 1000.0, true),
            DragOutcome::Pass
        );
        assert_eq!(
            s.scroll_touchpad(100.0, 10.0, 16_000, 1000.0, true),
            DragOutcome::Pass
        );
        assert!(!s.end(32_000, 1000.0, true));
    }

    #[test]
    fn single_tab_rubber_bands_and_never_commits() {
        let mut s = TabSwipe::default();
        s.begin();
        let DragOutcome::Drag { offset_px } = s.scroll_touchpad(200.0, 0.0, 0, 1000.0, false)
        else {
            panic!("expected Drag");
        };
        assert!(offset_px.abs() <= 250.0);
        assert!(s.end(16_000, 1000.0, false));
        assert_eq!(s.tick(500_000), TickOutcome::Finished { commit: None });
    }

    #[test]
    fn starting_new_gesture_mid_settle_returns_pending_commit() {
        let mut s = TabSwipe::default();
        s.begin();
        s.scroll_touchpad(200.0, 0.0, 0, 1000.0, true);
        assert!(s.end(16_000, 1000.0, true));
        // Second gesture starts before settle finishes.
        assert_eq!(s.begin(), Some(Direction::Next));
    }
}
