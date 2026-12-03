//! The glide of the view after the fingers lift from a touchpad, for a frontend whose
//! toolkit gives only the velocity (GTK `decelerate`). It is the model of GTK's
//! `GtkScrolledWindow`, so the scrollback glides as far as other applications.

use std::time::Duration;

/// Per second: velocity = v0 * e^(-FRICTION * t). The value of GTK (DECELERATION_FRICTION).
const FRICTION: f64 = 4.0;
/// Lines per second. Below this, less than one line of travel remains (velocity / FRICTION).
const STOP_VELOCITY: f64 = 4.0;
/// Lines per second. A limit for a wrong value from a device.
const MAX_VELOCITY: f64 = 2000.0;
/// A step longer than this ends the glide: the frame clock had stopped (a hidden tab).
const MAX_STEP: Duration = Duration::from_millis(250);

#[derive(Debug)]
pub(crate) struct ScrollGlide {
    /// Lines per second at the start (negative: up).
    velocity: f64,
    /// Seconds since the start; infinite after a step longer than `MAX_STEP`.
    elapsed: f64,
}

impl ScrollGlide {
    /// `None` when the velocity is not finite or its size is below `STOP_VELOCITY`.
    pub(crate) fn start(lines_per_second: f64) -> Option<Self> {
        if !lines_per_second.is_finite() || lines_per_second.abs() < STOP_VELOCITY {
            return None;
        }
        Some(Self {
            velocity: lines_per_second.clamp(-MAX_VELOCITY, MAX_VELOCITY),
            elapsed: 0.0,
        })
    }

    /// The lines to scroll for this step (negative: up). Each step is the travel between
    /// two times of the closed formula, so the sum does not depend on the frame rate.
    pub(crate) fn advance(&mut self, dt: Duration) -> f64 {
        let t0 = self.elapsed;
        if dt > MAX_STEP {
            self.elapsed = f64::INFINITY;
            return 0.0;
        }
        let t1 = t0 + dt.as_secs_f64();
        self.elapsed = t1;
        self.velocity / FRICTION * ((-FRICTION * t0).exp() - (-FRICTION * t1).exp())
    }

    pub(crate) fn finished(&self) -> bool {
        self.velocity.abs() * (-FRICTION * self.elapsed).exp() < STOP_VELOCITY
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_millis(16);

    /// The sum of all steps until the glide is finished.
    fn travel(glide: &mut ScrollGlide, steps: impl IntoIterator<Item = Duration>) -> f64 {
        let mut sum = 0.0;
        for dt in steps.into_iter().take(10_000) {
            sum += glide.advance(dt);
            if glide.finished() {
                break;
            }
        }
        sum
    }

    #[test]
    fn starts_only_above_the_stop_velocity() {
        for v in [0.0, 3.9, -3.9, f64::NAN, f64::INFINITY] {
            assert!(ScrollGlide::start(v).is_none(), "{v}");
        }
        for v in [4.1, -50.0] {
            assert!(ScrollGlide::start(v).is_some(), "{v}");
        }
    }

    #[test]
    fn travels_the_distance_of_the_model() {
        let mut glide = ScrollGlide::start(42.0).unwrap();
        let sum = travel(&mut glide, std::iter::repeat(FRAME));
        assert!(glide.finished());
        // (v0 - STOP_VELOCITY) / FRICTION, and at most one frame more.
        assert!((9.5..9.6).contains(&sum), "{sum}");
    }

    #[test]
    fn the_frame_rate_does_not_change_the_travel() {
        let total = Duration::from_millis(480);
        let sums: Vec<f64> = [
            vec![Duration::from_millis(8); 60],
            vec![FRAME; 30],
            [3, 20, 7, 50, 16, 100, 4, 33, 47, 200]
                .map(Duration::from_millis)
                .to_vec(),
        ]
        .into_iter()
        .map(|steps| {
            assert_eq!(steps.iter().sum::<Duration>(), total);
            let mut glide = ScrollGlide::start(300.0).unwrap();
            steps.into_iter().map(|dt| glide.advance(dt)).sum()
        })
        .collect();
        assert!(sums[0] > 50.0, "{sums:?}");
        assert!((sums[0] - sums[1]).abs() < 1e-9, "{sums:?}");
        assert!((sums[0] - sums[2]).abs() < 1e-9, "{sums:?}");
    }

    #[test]
    fn a_glide_up_slows_down() {
        let mut glide = ScrollGlide::start(-200.0).unwrap();
        let mut last = f64::NEG_INFINITY;
        while !glide.finished() {
            let step = glide.advance(FRAME);
            assert!(step < 0.0, "{step}");
            assert!(step > last, "{step} after {last}");
            last = step;
        }
    }

    #[test]
    fn the_velocity_has_a_limit() {
        let mut glide = ScrollGlide::start(1e9).unwrap();
        let sum = travel(&mut glide, std::iter::repeat(FRAME));
        assert!(sum > 400.0 && sum <= MAX_VELOCITY / FRICTION, "{sum}");
    }

    #[test]
    fn a_long_step_ends_the_glide() {
        let mut glide = ScrollGlide::start(100.0).unwrap();
        assert_eq!(glide.advance(Duration::from_millis(251)), 0.0);
        assert!(glide.finished());
    }
}
