//! The find bar over the top right corner of its pane (ADR 0003): where it goes, which of its
//! controls fit, and the area of the pane that it covers. Platform independent so it is
//! unit-tested on every host; `win/findbar.rs` applies it.

use crate::geometry::{Rect, Scale};

/// The controls of the find bar, left to right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Field,
    Regex,
    Case,
    Count,
    Previous,
    Next,
    Close,
}

/// The controls with their widths in DIPs; the field takes what the others leave.
const CONTROLS: [(Control, f32); 7] = [
    (Control::Field, 0.0),
    (Control::Regex, 28.0),
    (Control::Case, 28.0),
    (Control::Count, 96.0),
    (Control::Previous, 28.0),
    (Control::Next, 28.0),
    (Control::Close, 28.0),
];
/// In a narrow pane these go, the first first, until the field keeps `FIELD_MIN` (the order
/// of the Linux find panel).
const DROP_ORDER: [&[Control]; 5] = [
    &[Control::Case],
    &[Control::Regex],
    &[Control::Count],
    &[Control::Previous, Control::Next],
    &[Control::Close],
];
/// The bar where the pane has room for it, and its gap to the top and right edges of the pane
/// (DIPs).
const WIDTH: f32 = 424.0;
const HEIGHT: f32 = 36.0;
const MARGIN: f32 = 8.0;
/// Space before the first control and after the last one, and between two controls (DIPs).
const PAD_LEFT: f32 = 6.0;
const PAD_RIGHT: f32 = 10.0;
const GAP: f32 = 2.0;
const CONTROL_TOP: f32 = 4.0;
const CONTROL_HEIGHT: f32 = 28.0;
/// The field keeps this width (DIPs) before other controls go.
const FIELD_MIN: f32 = 100.0;

/// The opacity of the bar while the selected match is under it: 35 %, as on Linux.
pub const SEE_THROUGH_ALPHA: u8 = 89;

#[derive(Clone, Debug, PartialEq)]
pub struct FindBarLayout {
    /// The bar, in the coordinates of the pane's rectangle.
    pub bar: Rect,
    /// The controls that show, in the coordinates of the bar. The others hide.
    pub controls: Vec<(Control, Rect)>,
    /// What the bar covers, in pixels from the pane's top left corner: everything right of
    /// `.0` and above `.1` (`pytty_core::SearchCover`).
    pub cover: (u32, u32),
}

/// The find bar over `pane` (physical pixels) in a window at `dpi`: never wider or taller
/// than the pane less the margins.
pub fn layout(pane: Rect, dpi: u32) -> FindBarLayout {
    let s = Scale::from_dpi(dpi);
    let margin = s.px(MARGIN);
    let width = s.px(WIDTH).min(pane.w - 2.0 * margin).max(1.0);
    let height = s.px(HEIGHT).min(pane.h - 2.0 * margin).max(1.0);
    let bar = Rect::new(
        pane.right() - margin - width,
        pane.y + margin,
        width,
        height,
    );

    let room = width - s.px(PAD_LEFT) - s.px(PAD_RIGHT);
    let field_width = |shown: &[(Control, f32)]| {
        let others: f32 = shown.iter().map(|(_, w)| s.px(*w)).sum();
        room - others - s.px(GAP) * (shown.len() - 1) as f32
    };
    let mut shown = CONTROLS.to_vec();
    for dropped in DROP_ORDER {
        if field_width(&shown) >= s.px(FIELD_MIN) {
            break;
        }
        shown.retain(|(control, _)| !dropped.contains(control));
    }
    let field = field_width(&shown).max(0.0);
    let mut x = s.px(PAD_LEFT);
    let controls = shown
        .iter()
        .map(|(control, w)| {
            let w = if *control == Control::Field {
                field
            } else {
                s.px(*w)
            };
            let at = Rect::new(x, s.px(CONTROL_TOP), w, s.px(CONTROL_HEIGHT));
            x += w + s.px(GAP);
            (*control, at)
        })
        .collect();
    FindBarLayout {
        bar,
        controls,
        cover: (
            (bar.x - pane.x).max(0.0) as u32,
            (bar.bottom() - pane.y).max(0.0) as u32,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(layout: &FindBarLayout) -> Vec<Control> {
        layout.controls.iter().map(|(c, _)| *c).collect()
    }

    /// The bar and its controls are inside the pane less the margins.
    fn inside(layout: &FindBarLayout, pane: Rect, margin: f32) -> bool {
        let bar = layout.bar;
        bar.x >= pane.x + margin
            && bar.right() <= pane.right() - margin
            && bar.y == pane.y + margin
            && bar.bottom() <= pane.bottom()
            && layout.controls.iter().all(|(_, c)| c.right() <= bar.w)
    }

    #[test]
    fn a_wide_pane_gets_the_whole_bar_at_its_top_right() {
        let pane = Rect::new(100.0, 40.0, 1000.0, 600.0);
        let layout = layout(pane, 96);
        assert_eq!(layout.bar, Rect::new(668.0, 48.0, 424.0, 36.0));
        assert_eq!(shown(&layout).len(), 7);
        // The field as before this rule: 160 DIPs, then the toggles.
        assert_eq!(layout.controls[0].1, Rect::new(6.0, 4.0, 160.0, 28.0));
        assert_eq!(layout.controls[1].1, Rect::new(168.0, 4.0, 28.0, 28.0));
        assert_eq!(layout.cover, (568, 44));
        assert!(inside(&layout, pane, 8.0));
    }

    #[test]
    fn sizes_follow_the_dpi() {
        let pane = Rect::new(0.0, 0.0, 2000.0, 1000.0);
        let layout = layout(pane, 144);
        assert_eq!(layout.bar, Rect::new(1352.0, 12.0, 636.0, 54.0));
        assert_eq!(layout.controls[0].1.w, 240.0);
        assert_eq!(layout.cover, (1352, 66));
    }

    #[test]
    fn a_narrow_pane_drops_controls_in_the_order_of_linux() {
        // 300 px: the toggles and the count go, the arrows and close stay.
        let pane = Rect::new(500.0, 0.0, 300.0, 400.0);
        let narrow = layout(pane, 96);
        assert_eq!(narrow.bar.w, 284.0);
        assert_eq!(
            shown(&narrow),
            [
                Control::Field,
                Control::Previous,
                Control::Next,
                Control::Close
            ]
        );
        assert!(narrow.controls[0].1.w >= 100.0);
        assert!(inside(&narrow, pane, 8.0));
        // 370 px: only Match Case goes.
        let medium = layout(Rect::new(0.0, 0.0, 370.0, 400.0), 96);
        assert!(!shown(&medium).contains(&Control::Case));
        assert!(shown(&medium).contains(&Control::Regex));
        // 120 px: the field alone, as wide as the bar less its padding.
        let tiny = layout(Rect::new(0.0, 0.0, 120.0, 400.0), 96);
        assert_eq!(shown(&tiny), [Control::Field]);
        assert_eq!(tiny.controls[0].1.w, 104.0 - 16.0);
        assert!(inside(&tiny, Rect::new(0.0, 0.0, 120.0, 400.0), 8.0));
    }

    #[test]
    fn a_short_pane_gets_a_lower_bar() {
        let pane = Rect::new(0.0, 0.0, 800.0, 40.0);
        let layout = layout(pane, 96);
        assert_eq!(layout.bar.h, 24.0);
        assert_eq!(layout.cover.1, 32);
    }
}
