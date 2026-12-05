//! Pure state machine for two-finger horizontal touchpad swipe tab switching.
//!
//! Tracks one continuous touchpad scroll gesture (`begin` -> `scroll`* -> `end`) in surface
//! pixels, locks to either the vertical or horizontal axis early so diagonal scrollback never
//! misfires a tab switch, and fires at most one tab change per gesture.

/// Minimum displacement (in logical surface pixels) before locking to an axis.
const LOCK_THRESHOLD: f64 = 16.0;
/// Minimum horizontal displacement (in logical surface pixels) to switch tabs.
const TRIGGER_THRESHOLD: f64 = 64.0;
/// Horizontal motion must exceed vertical motion by this factor to lock horizontally.
const HORIZONTAL_RATIO: f64 = 1.5;
/// Vertical motion exceeding horizontal motion by this factor locks vertically.
const VERTICAL_RATIO: f64 = 1.2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Next,
    Previous,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Let the scroll event pass through to the terminal (vertical scroll or undecided).
    Pass,
    /// Horizontal swipe is active or already triggered: suppress vertical terminal scroll.
    Consume,
    /// Threshold crossed once for this gesture: switch tab and suppress terminal scroll.
    Switch(Direction),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum State {
    #[default]
    Idle,
    Pending {
        sum_x: f64,
        sum_y: f64,
    },
    Vertical,
    Horizontal {
        sum_x: f64,
    },
    Triggered,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TabSwipe(State);

impl TabSwipe {
    pub fn begin(&mut self) {
        self.0 = State::Pending {
            sum_x: 0.0,
            sum_y: 0.0,
        };
    }

    pub fn end(&mut self) {
        self.0 = State::Idle;
    }

    /// Feed one touchpad scroll delta `(dx, dy)` in surface pixels.
    ///
    /// With natural scrolling (GNOME/macOS default), swiping two fingers left produces positive
    /// `dx` (moving the viewport right to the next tab) and swiping right produces negative `dx`
    /// (moving to the previous tab).
    pub fn scroll(&mut self, dx: f64, dy: f64) -> Outcome {
        if !dx.is_finite() || !dy.is_finite() {
            return Outcome::Pass;
        }
        match self.0 {
            State::Idle => {
                self.0 = State::Pending {
                    sum_x: 0.0,
                    sum_y: 0.0,
                };
                self.scroll(dx, dy)
            }
            State::Vertical => Outcome::Pass,
            State::Triggered => Outcome::Consume,
            State::Pending { sum_x, sum_y } => {
                let sum_x = sum_x + dx;
                let sum_y = sum_y + dy;
                let ax = sum_x.abs();
                let ay = sum_y.abs();
                if ax >= LOCK_THRESHOLD && ax > ay * HORIZONTAL_RATIO {
                    self.0 = State::Horizontal { sum_x };
                    self.check_trigger(sum_x)
                } else if ay >= LOCK_THRESHOLD && ay >= ax * VERTICAL_RATIO {
                    self.0 = State::Vertical;
                    Outcome::Pass
                } else {
                    self.0 = State::Pending { sum_x, sum_y };
                    Outcome::Pass
                }
            }
            State::Horizontal { sum_x } => {
                let sum_x = sum_x + dx;
                self.0 = State::Horizontal { sum_x };
                self.check_trigger(sum_x)
            }
        }
    }

    fn check_trigger(&mut self, sum_x: f64) -> Outcome {
        if sum_x >= TRIGGER_THRESHOLD {
            self.0 = State::Triggered;
            Outcome::Switch(Direction::Next)
        } else if sum_x <= -TRIGGER_THRESHOLD {
            self.0 = State::Triggered;
            Outcome::Switch(Direction::Previous)
        } else {
            Outcome::Consume
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn horizontal_swipe_left_switches_to_next_tab_once_per_gesture() {
        let mut s = TabSwipe::default();
        s.begin();
        assert_eq!(s.scroll(10.0, 1.0), Outcome::Pass);
        // Crosses lock (20 >= 16, 20 > 2 * 1.5) but not trigger yet.
        assert_eq!(s.scroll(10.0, 1.0), Outcome::Consume);
        assert_eq!(s.scroll(30.0, 2.0), Outcome::Consume);
        // Crosses 64 px trigger.
        assert_eq!(s.scroll(20.0, 0.0), Outcome::Switch(Direction::Next));
        // Further motion in the same gesture is consumed without firing again.
        assert_eq!(s.scroll(100.0, 0.0), Outcome::Consume);
        assert_eq!(s.scroll(-200.0, 0.0), Outcome::Consume);
        // Next gesture can fire again.
        s.end();
        s.begin();
        assert_eq!(s.scroll(-80.0, 0.0), Outcome::Switch(Direction::Previous));
    }

    #[test]
    fn vertical_scroll_with_horizontal_drift_never_switches_tabs() {
        let mut s = TabSwipe::default();
        s.begin();
        assert_eq!(s.scroll(5.0, 20.0), Outcome::Pass);
        // Even large horizontal drift after locking vertically stays Pass.
        assert_eq!(s.scroll(120.0, 10.0), Outcome::Pass);
        s.end();
    }

    #[test]
    fn short_horizontal_wiggle_does_not_switch_tabs() {
        let mut s = TabSwipe::default();
        s.begin();
        assert_eq!(s.scroll(25.0, 0.0), Outcome::Consume);
        assert_eq!(s.scroll(20.0, 0.0), Outcome::Consume);
        s.end();
        s.begin();
        assert_eq!(s.scroll(25.0, 0.0), Outcome::Consume);
    }

    #[test]
    fn works_even_if_scroll_arrives_without_begin() {
        let mut s = TabSwipe::default();
        assert_eq!(s.scroll(70.0, 0.0), Outcome::Switch(Direction::Next));
        assert_eq!(s.scroll(70.0, 0.0), Outcome::Consume);
        s.end();
    }
}
