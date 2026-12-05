//! Where the hotkey (dropdown) window goes for `[hotkey] position`, `height` and `width`,
//! where its content slides in from, which edge resizes it, what a resize writes, and when it
//! hides after its own popup lost the activation. Pure logic, unit-tested.

use kukka_core::config::schema::{COUNTS, PERCENTS};
use kukka_core::config::{HotkeyConfig, HotkeyPosition, PercentOrCount};
use kukka_core::hotkey_frame::{Cells, Frame, Length, hotkey_frame};

use crate::geometry::Rect;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub rect: Rect,
    /// Content offset at which it is fully outside the window (where the slide starts);
    /// `None`: no slide (centred, full screen).
    pub away: Option<(f32, f32)>,
    /// The edge facing the screen centre, which the user can drag; `None` for fixed sizes.
    pub resize_edge: Option<Edge>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

/// `work` is the monitor's work area (taskbar excluded), `monitor` its full rectangle, and
/// `(height, width)` the size from `hotkey_lengths`. The rect is the core's rule
/// (`hotkey_frame`), which Linux and its GNOME Shell extension use too.
pub fn place(
    position: HotkeyPosition,
    (height, width): (Length, Length),
    work: Rect,
    monitor: Rect,
) -> Placement {
    let frame = |r: Rect| Frame::new(r.x.into(), r.y.into(), r.w.into(), r.h.into());
    let f = hotkey_frame(position, height, width, frame(work), frame(monitor));
    let rect = Rect::new(f.x as f32, f.y as f32, f.width as f32, f.height as f32);
    let (away, resize_edge) = match position {
        HotkeyPosition::Top => (Some((0.0, -rect.h)), Some(Edge::Bottom)),
        HotkeyPosition::Bottom => (Some((0.0, rect.h)), Some(Edge::Top)),
        HotkeyPosition::Left => (Some((-rect.w, 0.0)), Some(Edge::Right)),
        HotkeyPosition::Right => (Some((rect.w, 0.0)), Some(Edge::Left)),
        HotkeyPosition::Center | HotkeyPosition::Fullscreen => (None, None),
    };
    Placement {
        rect,
        away,
        resize_edge,
    }
}

/// What a resize of the window by the user writes: the option of the side that it changes
/// (`hotkey.height` at the top and bottom, `hotkey.width` at the left and right), in the
/// unit that the option has now: a share of `work`, or the rows or columns of `cells`
/// (physical pixels, scale 1) that fit.
pub fn resized(
    config: &HotkeyConfig,
    window: Rect,
    work: Rect,
    cells: Cells,
) -> Option<(&'static str, PercentOrCount)> {
    let (key, now, size, whole, cell, extra) = match config.position {
        HotkeyPosition::Top | HotkeyPosition::Bottom => (
            "hotkey.height",
            config.height_in_effect(),
            window.h,
            work.h,
            cells.height,
            cells.extra_height,
        ),
        HotkeyPosition::Left | HotkeyPosition::Right => (
            "hotkey.width",
            config.width_in_effect(),
            window.w,
            work.w,
            cells.width,
            cells.extra_width,
        ),
        HotkeyPosition::Center | HotkeyPosition::Fullscreen => return None,
    };
    let limits =
        |range: std::ops::RangeInclusive<i64>| (*range.start() as f32, *range.end() as f32);
    let value = match now {
        PercentOrCount::Percent(_) => {
            let share = size / whole;
            let (min, max) = limits(PERCENTS);
            let percent = (share * 100.0).round().clamp(min, max);
            share
                .is_finite()
                .then_some(PercentOrCount::Percent(percent as u8))?
        }
        PercentOrCount::Count(_) => {
            let (min, max) = limits(COUNTS);
            let count = ((size - extra as f32) / cell as f32)
                .floor()
                .clamp(min, max);
            (cell > 0).then_some(PercentOrCount::Count(count as u16))?
        }
    };
    Some((key, value))
}

/// The window that has the activation, as the hotkey window sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Foreground {
    /// None, for a moment during a switch.
    Nobody,
    /// The hotkey window or one of its popups (find bar, palette).
    Ours,
    /// Another window, of kukka too.
    Other,
}

/// Whether the hotkey window hides after its popup lost the activation: with
/// `hide_on_focus_loss`, while it shows, when another window took it. The window's own
/// deactivation went to the popup before, so it hid nothing then.
pub fn hides_after_popup(hide_on_focus_loss: bool, visible: bool, foreground: Foreground) -> bool {
    hide_on_focus_loss && visible && foreground == Foreground::Other
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Rect = Rect::new(0.0, 0.0, 1920.0, 1040.0);
    const MONITOR: Rect = Rect::new(0.0, 0.0, 1920.0, 1080.0);
    /// Cells of 9x18 physical pixels; 12 of padding and a tab strip of 40 above the rows.
    const CELLS: Cells = Cells {
        width: 9,
        height: 18,
        extra_width: 12,
        extra_height: 52,
        scale: 1.0,
    };

    fn share(percent: u8) -> Length {
        Length::Share(f64::from(percent) / 100.0)
    }

    #[test]
    fn edges() {
        let top = place(HotkeyPosition::Top, (share(40), share(100)), WORK, MONITOR);
        assert_eq!(top.rect, Rect::new(0.0, 0.0, 1920.0, 416.0));
        assert_eq!(top.away, Some((0.0, -416.0)));
        assert_eq!(top.resize_edge, Some(Edge::Bottom));
        let bottom = place(
            HotkeyPosition::Bottom,
            (share(50), share(100)),
            WORK,
            MONITOR,
        );
        assert_eq!(bottom.rect.bottom(), WORK.bottom());
        assert_eq!(bottom.away, Some((0.0, 520.0)));
        let right = place(
            HotkeyPosition::Right,
            (share(100), share(25)),
            WORK,
            MONITOR,
        );
        assert_eq!(right.rect, Rect::new(1440.0, 0.0, 480.0, 1040.0));
        assert_eq!(right.resize_edge, Some(Edge::Left));
        // 1452 physical pixels wide (160 columns): at the centre of the top edge.
        let columns = place(
            HotkeyPosition::Top,
            (share(40), Length::Pixels(1452.0)),
            WORK,
            MONITOR,
        );
        assert_eq!(columns.rect, Rect::new(234.0, 0.0, 1452.0, 416.0));
    }

    #[test]
    fn fixed() {
        let full = place(
            HotkeyPosition::Fullscreen,
            (share(40), share(40)),
            WORK,
            MONITOR,
        );
        assert_eq!(
            (full.rect, full.away, full.resize_edge),
            (MONITOR, None, None)
        );
        let center = place(
            HotkeyPosition::Center,
            (share(50), share(50)),
            WORK,
            MONITOR,
        );
        assert_eq!(center.rect, Rect::new(480.0, 260.0, 960.0, 520.0));
    }

    #[test]
    fn hides_after_its_popup_only_for_another_window() {
        assert!(hides_after_popup(true, true, Foreground::Other));
        // Back to the window (Esc, Enter), or no window for a moment.
        assert!(!hides_after_popup(true, true, Foreground::Ours));
        assert!(!hides_after_popup(true, true, Foreground::Nobody));
        // The option is off, or the window is hidden already.
        assert!(!hides_after_popup(false, true, Foreground::Other));
        assert!(!hides_after_popup(true, false, Foreground::Other));
    }

    /// A resize writes the side that it changes, in the unit that the option has now.
    #[test]
    fn a_resize_keeps_the_unit() {
        let config = |position, height, width| HotkeyConfig {
            position,
            height,
            width,
            ..HotkeyConfig::default()
        };
        let top = config(HotkeyPosition::Top, None, None);
        let window = Rect::new(0.0, 0.0, 1920.0, 416.0);
        assert_eq!(
            resized(&top, window, WORK, CELLS),
            Some(("hotkey.height", PercentOrCount::Percent(40)))
        );
        // 30 rows: 30 * 18 + 52 = 592 pixels; 600 still hold 30 rows.
        let rows = config(
            HotkeyPosition::Bottom,
            Some(PercentOrCount::Count(20)),
            None,
        );
        let window = Rect::new(0.0, 440.0, 1920.0, 600.0);
        assert_eq!(
            resized(&rows, window, WORK, CELLS),
            Some(("hotkey.height", PercentOrCount::Count(30)))
        );
        let left = config(HotkeyPosition::Left, None, Some(PercentOrCount::Count(80)));
        let window = Rect::new(0.0, 0.0, 912.0, 1040.0);
        assert_eq!(
            resized(&left, window, WORK, CELLS),
            Some(("hotkey.width", PercentOrCount::Count(100)))
        );
        let narrow = Rect::new(0.0, 0.0, 5.0, 10.0);
        assert_eq!(
            resized(
                &config(HotkeyPosition::Right, None, None),
                narrow,
                WORK,
                CELLS
            ),
            Some(("hotkey.width", PercentOrCount::Percent(10)))
        );
        let center = config(HotkeyPosition::Center, None, None);
        assert_eq!(resized(&center, window, WORK, CELLS), None);
    }
}
