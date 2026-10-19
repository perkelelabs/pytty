//! Where the hotkey (dropdown) window goes for `[hotkey] position` and `size`, where its
//! content slides in from, and which edge resizes it. Pure geometry, unit-tested.

use kukka_core::config::HotkeyPosition;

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

/// `work` is the monitor's work area (taskbar excluded), `monitor` its full rectangle.
pub fn place(position: HotkeyPosition, percent: u8, work: Rect, monitor: Rect) -> Placement {
    let share = f32::from(percent.clamp(10, 100)) / 100.0;
    let (h, w) = ((work.h * share).round(), (work.w * share).round());
    let (rect, away, resize_edge) = match position {
        HotkeyPosition::Top => (
            Rect::new(work.x, work.y, work.w, h),
            Some((0.0, -h)),
            Some(Edge::Bottom),
        ),
        HotkeyPosition::Bottom => (
            Rect::new(work.x, work.bottom() - h, work.w, h),
            Some((0.0, h)),
            Some(Edge::Top),
        ),
        HotkeyPosition::Left => (
            Rect::new(work.x, work.y, w, work.h),
            Some((-w, 0.0)),
            Some(Edge::Right),
        ),
        HotkeyPosition::Right => (
            Rect::new(work.right() - w, work.y, w, work.h),
            Some((w, 0.0)),
            Some(Edge::Left),
        ),
        HotkeyPosition::Center => {
            let (cx, cy) = (work.x + (work.w - w) / 2.0, work.y + (work.h - h) / 2.0);
            (Rect::new(cx.round(), cy.round(), w, h), None, None)
        }
        HotkeyPosition::Fullscreen => (monitor, None, None),
    };
    Placement {
        rect,
        away,
        resize_edge,
    }
}

/// The `size` percent a user-resized window corresponds to.
pub fn percent_for(position: HotkeyPosition, window: Rect, work: Rect) -> Option<u8> {
    let share = match position {
        HotkeyPosition::Top | HotkeyPosition::Bottom => window.h / work.h,
        HotkeyPosition::Left | HotkeyPosition::Right => window.w / work.w,
        HotkeyPosition::Center | HotkeyPosition::Fullscreen => return None,
    };
    share
        .is_finite()
        .then(|| (share * 100.0).round().clamp(10.0, 100.0) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Rect = Rect::new(0.0, 0.0, 1920.0, 1040.0);
    const MONITOR: Rect = Rect::new(0.0, 0.0, 1920.0, 1080.0);

    #[test]
    fn edges() {
        let top = place(HotkeyPosition::Top, 40, WORK, MONITOR);
        assert_eq!(top.rect, Rect::new(0.0, 0.0, 1920.0, 416.0));
        assert_eq!(top.away, Some((0.0, -416.0)));
        assert_eq!(top.resize_edge, Some(Edge::Bottom));
        let bottom = place(HotkeyPosition::Bottom, 50, WORK, MONITOR);
        assert_eq!(bottom.rect.bottom(), WORK.bottom());
        assert_eq!(bottom.away, Some((0.0, 520.0)));
        let right = place(HotkeyPosition::Right, 25, WORK, MONITOR);
        assert_eq!(right.rect, Rect::new(1440.0, 0.0, 480.0, 1040.0));
        assert_eq!(right.resize_edge, Some(Edge::Left));
    }

    #[test]
    fn fixed() {
        let full = place(HotkeyPosition::Fullscreen, 40, WORK, MONITOR);
        assert_eq!(
            (full.rect, full.away, full.resize_edge),
            (MONITOR, None, None)
        );
        let center = place(HotkeyPosition::Center, 50, WORK, MONITOR);
        assert_eq!(center.rect, Rect::new(480.0, 260.0, 960.0, 520.0));
    }

    #[test]
    fn percent_round_trip() {
        let top = place(HotkeyPosition::Top, 40, WORK, MONITOR);
        assert_eq!(percent_for(HotkeyPosition::Top, top.rect, WORK), Some(40));
        assert_eq!(percent_for(HotkeyPosition::Center, top.rect, WORK), None);
        assert_eq!(
            percent_for(HotkeyPosition::Left, Rect::new(0.0, 0.0, 5.0, 10.0), WORK),
            Some(10)
        );
    }
}
