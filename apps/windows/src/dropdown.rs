//! Where the hotkey (dropdown) window goes for `[hotkey] position` and `size`, where its
//! content slides in from, and which edge resizes it. Pure geometry, unit-tested.

use kukka_core::config::HotkeyPosition;
use kukka_core::hotkey_frame::{Frame, hotkey_frame};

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

/// `work` is the monitor's work area (taskbar excluded), `monitor` its full rectangle. The
/// rect is the core's rule (`hotkey_frame`), which Linux and its GNOME Shell extension use too.
pub fn place(position: HotkeyPosition, percent: u8, work: Rect, monitor: Rect) -> Placement {
    let frame = |r: Rect| Frame::new(r.x.into(), r.y.into(), r.w.into(), r.h.into());
    let f = hotkey_frame(position, percent, frame(work), frame(monitor));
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
