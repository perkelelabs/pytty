//! Per-pane title bars (`TabSnapshot::title_bars`): a strip at the top of each pane's
//! rectangle with the pane's title and a pin button, double-click to toggle zoom, and the
//! handle to drag the pane by. Panes outside the zoom root of a zoomed tab fill their thin
//! strip as a horizontal bar (`Axis::Vertical`) or a vertical side strip
//! (`Axis::Horizontal`), and clicking them expands them into zoom.
//! Pure geometry, hit testing, click tracking and drag state; drawing is in `win::paint`,
//! the mouse plumbing in `win::window`. Everything is in content-area pixels (below the
//! tab strip), like the core's `layout_rects`.

use std::time::{Duration, Instant};

use pytty_core::{Action, Axis, Direction, PaneId, PaneRect, Platform, Workspace};

use crate::geometry::{Rect, Scale};

/// Title bar height (and collapsed strip thickness) in DIPs.
pub const BAR_HEIGHT: f32 = 24.0;
const PIN_SIZE: f32 = 20.0;
const PIN_RIGHT: f32 = 4.0;
const TITLE_LEFT: f32 = 8.0;
const TITLE_GAP: f32 = 4.0;

/// A pane's rectangle as its title bar (when shown) and the terminal below it. A pane too
/// low for both gives the bar what there is.
pub fn split(pane: Rect, scale: Scale, shown: bool) -> (Option<Rect>, Rect) {
    if !shown {
        return (None, pane);
    }
    let h = scale.px(BAR_HEIGHT).min(pane.h);
    (
        Some(Rect::new(pane.x, pane.y, pane.w, h)),
        Rect::new(pane.x, pane.y + h, pane.w, pane.h - h),
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneBar {
    pub pane: PaneId,
    pub rect: Rect,
    /// The pin button; `None` when `pin_pane` is disabled for the pane, it does not fit, or
    /// the bar is a vertical collapsed strip.
    pub pin: Option<Rect>,
    /// Where the title is drawn.
    pub title: Rect,
    /// True when this pane is collapsed to a thin strip because another pane is zoomed.
    pub collapsed: bool,
    /// True when collapsed along `Axis::Horizontal` (narrow vertical strip; title rotated).
    pub vertical: bool,
}

impl PaneBar {
    fn horizontal(pane: PaneId, rect: Rect, scale: Scale, can_pin: bool, collapsed: bool) -> Self {
        let size = scale.px(PIN_SIZE).min(rect.h);
        let pin_x = rect.right() - scale.px(PIN_RIGHT) - size;
        let left = rect.x + scale.px(TITLE_LEFT);
        let pin = (can_pin && pin_x >= left)
            .then(|| Rect::new(pin_x, rect.y + ((rect.h - size) / 2.0).round(), size, size));
        let right = pin.map_or(rect.right() - scale.px(TITLE_LEFT), |p| {
            p.x - scale.px(TITLE_GAP)
        });
        Self {
            pane,
            rect,
            pin,
            title: Rect::new(left, rect.y, (right - left).max(0.0), rect.h),
            collapsed,
            vertical: false,
        }
    }

    fn vertical_strip(pane: PaneId, rect: Rect) -> Self {
        Self {
            pane,
            rect,
            pin: None,
            title: rect,
            collapsed: true,
            vertical: true,
        }
    }
}

/// What of a pane's title bar a point is on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BarHit {
    #[default]
    None,
    /// The bar itself: focuses/expands the pane, double-clicks to zoom, and drags it.
    Bar(PaneId),
    Pin(PaneId),
}

impl BarHit {
    pub fn pane(self) -> Option<PaneId> {
        match self {
            BarHit::None => None,
            BarHit::Bar(pane) | BarHit::Pin(pane) => Some(pane),
        }
    }
}

/// The title bars (and collapsed strips) of the panes on screen.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaneBars {
    pub bars: Vec<PaneBar>,
}

impl PaneBars {
    /// Bars for `panes` (pane, its whole rectangle snapped to pixels, whether it can be
    /// pinned, and whether zoom collapsed it); full-size panes get bars only when `shown`,
    /// collapsed panes always get a bar or vertical strip.
    pub fn compute(
        panes: impl IntoIterator<Item = (PaneId, Rect, bool, Option<Axis>)>,
        scale: Scale,
        shown: bool,
    ) -> Self {
        let bars = panes
            .into_iter()
            .filter_map(|(pane, rect, can_pin, collapsed)| match collapsed {
                Some(Axis::Horizontal) => Some(PaneBar::vertical_strip(pane, rect)),
                Some(Axis::Vertical) => Some(PaneBar::horizontal(pane, rect, scale, can_pin, true)),
                None => {
                    let (bar, _) = split(rect, scale, shown);
                    bar.map(|bar| PaneBar::horizontal(pane, bar, scale, can_pin, false))
                }
            })
            .collect();
        Self { bars }
    }

    /// The height the horizontal bars take from each pane (0 without bars), for sizing a
    /// window to a grid.
    pub fn height(&self) -> f32 {
        self.bars
            .iter()
            .find(|bar| !bar.vertical)
            .map_or(0.0, |bar| bar.rect.h)
    }

    pub fn hit(&self, x: f32, y: f32) -> BarHit {
        self.bars
            .iter()
            .find(|bar| bar.rect.contains(x, y))
            .map_or(BarHit::None, |bar| {
                if bar.pin.is_some_and(|pin| pin.contains(x, y)) {
                    BarHit::Pin(bar.pane)
                } else {
                    BarHit::Bar(bar.pane)
                }
            })
    }

    pub fn get(&self, pane: PaneId) -> Option<&PaneBar> {
        self.bars.iter().find(|bar| bar.pane == pane)
    }
}

/// Outcome of a left-button press on a pane bar (not its pin button).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarPress {
    /// Focus the pane now and arm a drag.
    Focus,
    /// Double-click on a non-collapsed bar: toggle zoom on this pane.
    ToggleZoom,
    /// Collapsed bar: arm a drag; expand on release if it was a click rather than a drag.
    ArmCollapsed,
}

/// Tracks double-clicks on pane title bars without enabling `CS_DBLCLKS` on the window
/// class (which would intercept rapid clicks meant for the terminal), and suppresses an
/// accidental toggle-off when click 1 expanded a collapsed bar right under the pointer.
#[derive(Clone, Debug, Default)]
pub struct BarClickTracker {
    last_click: Option<(PaneId, (f32, f32), Instant)>,
    expanded: Option<(PaneId, Instant)>,
}

impl BarClickTracker {
    pub fn on_press(
        &mut self,
        pane: PaneId,
        collapsed: bool,
        at: (f32, f32),
        now: Instant,
        interval: Duration,
        slop: (f32, f32),
    ) -> BarPress {
        if collapsed {
            self.last_click = None;
            return BarPress::ArmCollapsed;
        }
        // If click 1 just expanded this pane from collapsed, absorb the follow-up click
        // of a double-click so it stays zoomed instead of immediately unzooming.
        if let Some((exp_pane, exp_at)) = self.expanded.take()
            && exp_pane == pane
            && now.saturating_duration_since(exp_at) <= interval
        {
            self.last_click = None;
            return BarPress::Focus;
        }
        let is_double = self
            .last_click
            .is_some_and(|(prev_pane, prev_at, prev_time)| {
                prev_pane == pane
                    && now.saturating_duration_since(prev_time) <= interval
                    && (at.0 - prev_at.0).abs() <= slop.0
                    && (at.1 - prev_at.1).abs() <= slop.1
            });
        if is_double {
            self.last_click = None;
            BarPress::ToggleZoom
        } else {
            self.last_click = Some((pane, at, now));
            BarPress::Focus
        }
    }

    /// Record that a collapsed bar click just expanded `pane` into zoom.
    pub fn record_expanded(&mut self, pane: PaneId, now: Instant) {
        self.last_click = None;
        self.expanded = Some((pane, now));
    }

    pub fn reset(&mut self) {
        self.last_click = None;
        self.expanded = None;
    }
}

/// The half of `rect` on its `side`: what a pane dropped there takes.
pub fn half(rect: Rect, side: Direction) -> Rect {
    let (w, h) = (rect.w / 2.0, rect.h / 2.0);
    match side {
        Direction::Left => Rect::new(rect.x, rect.y, w, rect.h),
        Direction::Right => Rect::new(rect.x + w, rect.y, rect.w - w, rect.h),
        Direction::Up => Rect::new(rect.x, rect.y, rect.w, h),
        Direction::Down => Rect::new(rect.x, rect.y + h, rect.w, rect.h - h),
    }
}

/// A point well inside the `side` half of `rect` (scripted drags aim there).
pub fn side_point(rect: Rect, side: Direction) -> (f32, f32) {
    let (cx, cy) = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    match side {
        Direction::Left => (rect.x + rect.w * 0.1, cy),
        Direction::Right => (rect.x + rect.w * 0.9, cy),
        Direction::Up => (cx, rect.y + rect.h * 0.1),
        Direction::Down => (cx, rect.y + rect.h * 0.9),
    }
}

/// Where a dragged pane would land.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropTarget {
    pub pane: PaneId,
    pub side: Direction,
    /// The half of the target the pane would take, snapped to pixels.
    pub highlight: Rect,
}

/// The drop target under a point: the pane there and its nearest side
/// (`PaneRect::drop_side`). Not the dragged pane itself and not the window's pinned pane
/// (nothing lands next to it, `Workspace::move_pane`).
pub fn drop_target(
    panes: &[PaneRect],
    dragged: PaneId,
    pinned: &[PaneId],
    x: f32,
    y: f32,
) -> Option<DropTarget> {
    let under = panes
        .iter()
        .find(|p| Rect::from(p.rect).contains(x, y))
        .filter(|p| p.pane != dragged && !pinned.contains(&p.pane))?;
    let side = under.drop_side(x, y);
    Some(DropTarget {
        pane: under.pane,
        side,
        highlight: half(Rect::from(under.rect).snapped(), side),
    })
}

/// A press on a pane's title bar: a click until the pointer leaves the slop, then a drag
/// that moves the pane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneDrag {
    pub pane: PaneId,
    /// True if the bar was collapsed when pressed (click expands on release).
    pub was_collapsed: bool,
    start: (f32, f32),
    /// Where the pointer was last seen.
    at: (f32, f32),
    dragging: bool,
    target: Option<DropTarget>,
}

impl PaneDrag {
    pub fn new(pane: PaneId, x: f32, y: f32, was_collapsed: bool) -> Self {
        Self {
            pane,
            was_collapsed,
            start: (x, y),
            at: (x, y),
            dragging: false,
            target: None,
        }
    }

    /// The pointer left the slop: the pane is being dragged.
    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    pub fn target(&self) -> Option<DropTarget> {
        self.target
    }

    /// The pointer moved. `slop` is how far (x, y) it may stray from the press before the
    /// drag starts. Returns whether what is shown (dragging, the highlight) changed.
    pub fn move_to(
        &mut self,
        x: f32,
        y: f32,
        slop: (f32, f32),
        panes: &[PaneRect],
        pinned: &[PaneId],
    ) -> bool {
        let before = (self.dragging, self.target);
        self.at = (x, y);
        self.dragging = self.dragging
            || (x - self.start.0).abs() >= slop.0
            || (y - self.start.1).abs() >= slop.1;
        self.retarget(panes, pinned);
        before != (self.dragging, self.target)
    }

    /// The target for where the pointer is (also after the layout changed under the drag,
    /// e.g. a pane closed or a title bar appeared).
    pub fn retarget(&mut self, panes: &[PaneRect], pinned: &[PaneId]) {
        self.target = self
            .dragging
            .then(|| drop_target(panes, self.pane, pinned, self.at.0, self.at.1))
            .flatten();
    }

    /// The button was released: the `move_pane(pane, target, side)` to make, if any.
    pub fn finish(self) -> Option<(PaneId, PaneId, Direction)> {
        self.target.map(|t| (self.pane, t.pane, t.side))
    }
}

/// An entry in the pane title-bar context menu (`pane_bar_context` on Linux).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaneBarMenuEntry {
    Item {
        action: Action,
        id: String,
        title: String,
        shortcut: Option<String>,
        enabled: bool,
        checked: bool,
    },
    Separator,
}

/// Actions in the pane title-bar context menu, in the same order as Linux `pane_bar_context`.
/// Each `(Action, bool)` pairs an action with whether the menu shows a check mark for it.
const CONTEXT_MENU_ACTIONS: &[Option<(Action, bool)>] = &[
    Some((Action::ToggleZoom, true)),
    Some((Action::ZoomPaneGroup, false)),
    Some((Action::PinPane, true)),
    None,
    Some((Action::ClosePane, false)),
];

/// Build the pane title-bar context menu entries for `pane` from the core's `action_info` and
/// `keybindings`.
pub fn context_menu(ws: &Workspace, pane: PaneId) -> Vec<PaneBarMenuEntry> {
    let bindings = ws.keybindings();
    CONTEXT_MENU_ACTIONS
        .iter()
        .map(|entry| match *entry {
            None => PaneBarMenuEntry::Separator,
            Some((action, checkable)) => {
                let info = ws.action_info(action, pane);
                let shortcut = bindings.shortcut_label(action, Platform::Windows);
                PaneBarMenuEntry::Item {
                    action,
                    id: info.id,
                    title: info.title,
                    shortcut,
                    enabled: info.enabled,
                    checked: checkable && info.checked,
                }
            }
        })
        .collect()
}

/// Format a menu item's label for Win32 `AppendMenuW`: escape `&` so it is not treated as an
/// access key, and append `\t<shortcut>` when a shortcut is bound so Windows right-aligns it.
pub fn menu_label(title: &str, shortcut: Option<&str>) -> String {
    let escaped = title.replace('&', "&&");
    match shortcut {
        Some(s) if !s.is_empty() => format!("{escaped}\t{s}"),
        _ => escaped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SLOP: (f32, f32) = (4.0, 4.0);

    fn ids<const N: usize>() -> [PaneId; N] {
        std::array::from_fn(|_| PaneId::new())
    }

    /// `a | b` side by side, 200 x 100 each.
    fn side_by_side(a: PaneId, b: PaneId) -> Vec<PaneRect> {
        vec![
            PaneRect {
                pane: a,
                rect: pytty_core::Rect::new(0.0, 0.0, 200.0, 100.0),
                collapsed: None,
            },
            PaneRect {
                pane: b,
                rect: pytty_core::Rect::new(202.0, 0.0, 200.0, 100.0),
                collapsed: None,
            },
        ]
    }

    fn bars(panes: &[PaneRect], scale: Scale, can_pin: bool) -> PaneBars {
        PaneBars::compute(
            panes
                .iter()
                .map(|p| (p.pane, Rect::from(p.rect), can_pin, p.collapsed)),
            scale,
            true,
        )
    }

    #[test]
    fn the_bar_takes_the_top_of_the_pane() {
        let pane = Rect::new(10.0, 20.0, 300.0, 200.0);
        assert_eq!(split(pane, Scale(1.0), false), (None, pane));
        let (bar, body) = split(pane, Scale(1.0), true);
        assert_eq!(bar, Some(Rect::new(10.0, 20.0, 300.0, 24.0)));
        assert_eq!(body, Rect::new(10.0, 44.0, 300.0, 176.0));
        // DPI aware.
        let (bar, body) = split(pane, Scale(1.5), true);
        assert_eq!(bar.unwrap().h, 36.0);
        assert_eq!(body.bottom(), pane.bottom());
        // A pane lower than a bar is all bar.
        let low = Rect::new(0.0, 0.0, 300.0, 10.0);
        let (bar, body) = split(low, Scale(1.0), true);
        assert_eq!(bar, Some(low));
        assert_eq!(body.h, 0.0);
    }

    #[test]
    fn hits_bar_and_pin() {
        let [a, b] = ids();
        let panes = side_by_side(a, b);
        let bars = bars(&panes, Scale(1.0), true);
        assert_eq!(bars.height(), 24.0);
        assert_eq!(bars.hit(50.0, 5.0), BarHit::Bar(a));
        assert_eq!(bars.hit(250.0, 23.0), BarHit::Bar(b));
        let pin = bars.get(b).unwrap().pin.unwrap();
        assert_eq!(pin, Rect::new(378.0, 2.0, 20.0, 20.0));
        let (px, py) = pin.center();
        assert_eq!(bars.hit(px, py), BarHit::Pin(b));
        assert_eq!(BarHit::Pin(b).pane(), Some(b));
        // Below the bar is the terminal; the gap between panes is nobody's.
        assert_eq!(bars.hit(50.0, 24.0), BarHit::None);
        assert_eq!(bars.hit(201.0, 5.0), BarHit::None);
        // The title ends before the pin.
        let title = bars.get(b).unwrap().title;
        assert_eq!(title.x, 210.0);
        assert_eq!(title.right(), pin.x - 4.0);
    }

    #[test]
    fn collapsed_panes_always_get_strips_even_when_bars_hidden() {
        let [a, b, c] = ids();
        let computed = PaneBars::compute(
            [
                (
                    a,
                    Rect::new(0.0, 0.0, 24.0, 300.0),
                    true,
                    Some(Axis::Horizontal),
                ),
                (b, Rect::new(25.0, 0.0, 400.0, 275.0), true, None),
                (
                    c,
                    Rect::new(25.0, 276.0, 400.0, 24.0),
                    true,
                    Some(Axis::Vertical),
                ),
            ],
            Scale(1.0),
            false,
        );
        // Full-size pane b has no bar (`shown = false`); collapsed panes a and c do.
        assert_eq!(computed.bars.len(), 2);
        let strip = computed.get(a).unwrap();
        assert!(strip.collapsed && strip.vertical);
        assert_eq!(strip.pin, None);
        assert_eq!(computed.hit(12.0, 150.0), BarHit::Bar(a));

        let bar = computed.get(c).unwrap();
        assert!(bar.collapsed && !bar.vertical);
        assert!(bar.pin.is_some());
        assert_eq!(computed.hit(100.0, 288.0), BarHit::Bar(c));
    }

    #[test]
    fn bar_click_tracker_handles_double_click_and_collapsed_expand_guard() {
        let [a, b] = ids();
        let mut tracker = BarClickTracker::default();
        let t0 = Instant::now();
        let interval = Duration::from_millis(500);

        // Normal single click then double click toggles zoom.
        assert_eq!(
            tracker.on_press(a, false, (50.0, 10.0), t0, interval, SLOP),
            BarPress::Focus
        );
        assert_eq!(
            tracker.on_press(
                a,
                false,
                (52.0, 11.0),
                t0 + Duration::from_millis(120),
                interval,
                SLOP,
            ),
            BarPress::ToggleZoom
        );
        // A third click starts a fresh single click.
        assert_eq!(
            tracker.on_press(
                a,
                false,
                (52.0, 11.0),
                t0 + Duration::from_millis(200),
                interval,
                SLOP,
            ),
            BarPress::Focus
        );

        // Pressing a collapsed bar arms it; releasing expands it and suppresses the 2nd click
        // of a double-click on that bar so it stays zoomed.
        let t1 = t0 + Duration::from_secs(2);
        assert_eq!(
            tracker.on_press(b, true, (50.0, 10.0), t1, interval, SLOP),
            BarPress::ArmCollapsed
        );
        tracker.record_expanded(b, t1 + Duration::from_millis(20));
        assert_eq!(
            tracker.on_press(
                b,
                false,
                (50.0, 10.0),
                t1 + Duration::from_millis(150),
                interval,
                SLOP,
            ),
            BarPress::Focus,
            "second click after expanding from collapsed must not immediately unzoom"
        );
        // A later deliberate double click on b toggles zoom off.
        let t2 = t1 + Duration::from_secs(1);
        assert_eq!(
            tracker.on_press(b, false, (50.0, 10.0), t2, interval, SLOP),
            BarPress::Focus
        );
        assert_eq!(
            tracker.on_press(
                b,
                false,
                (50.0, 10.0),
                t2 + Duration::from_millis(100),
                interval,
                SLOP,
            ),
            BarPress::ToggleZoom
        );
    }

    #[test]
    fn no_pin_when_disabled_or_too_narrow() {
        let [a, b] = ids();
        let panes = side_by_side(a, b);
        let without = bars(&panes, Scale(1.0), false);
        assert_eq!(without.get(a).unwrap().pin, None);
        assert_eq!(without.hit(190.0, 12.0), BarHit::Bar(a));
        assert_eq!(without.get(a).unwrap().title.right(), 192.0);

        let narrow = PaneBars::compute(
            [(a, Rect::new(0.0, 0.0, 20.0, 100.0), true, None)],
            Scale(1.0),
            true,
        );
        assert_eq!(narrow.bars[0].pin, None);

        let hidden = PaneBars::compute(
            [(a, Rect::new(0.0, 0.0, 200.0, 100.0), true, None)],
            Scale(1.0),
            false,
        );
        assert!(hidden.bars.is_empty());
        assert_eq!(hidden.height(), 0.0);
        assert_eq!(hidden.hit(10.0, 10.0), BarHit::None);
    }

    #[test]
    fn halves_cover_the_pane() {
        let r = Rect::new(10.0, 20.0, 101.0, 51.0);
        assert_eq!(half(r, Direction::Left), Rect::new(10.0, 20.0, 50.5, 51.0));
        assert_eq!(half(r, Direction::Right).right(), r.right());
        assert_eq!(half(r, Direction::Up).h, 25.5);
        assert_eq!(half(r, Direction::Down).bottom(), r.bottom());
        // A scripted drag to a side lands in that side's half, and the core agrees.
        let pane = PaneRect {
            pane: PaneId::new(),
            rect: r.to_core(),
            collapsed: None,
        };
        for side in [
            Direction::Left,
            Direction::Right,
            Direction::Up,
            Direction::Down,
        ] {
            let (x, y) = side_point(r, side);
            assert!(half(r, side).contains(x, y));
            assert_eq!(pane.drop_side(x, y), side);
        }
    }

    #[test]
    fn drop_targets_skip_self_and_pinned() {
        let [a, b] = ids();
        let panes = side_by_side(a, b);
        // Over b's right part: lands right of b.
        let target = drop_target(&panes, a, &[], 390.0, 50.0).unwrap();
        assert_eq!((target.pane, target.side), (b, Direction::Right));
        assert_eq!(target.highlight, Rect::new(302.0, 0.0, 100.0, 100.0));
        assert_eq!(
            drop_target(&panes, a, &[], 300.0, 5.0).map(|t| t.side),
            Some(Direction::Up)
        );
        // Not on itself, not on the pinned pane, not in the gap or outside.
        assert_eq!(drop_target(&panes, a, &[], 50.0, 50.0), None);
        assert_eq!(drop_target(&panes, a, &[b], 390.0, 50.0), None);
        assert_eq!(drop_target(&panes, a, &[], 201.0, 50.0), None);
        assert_eq!(drop_target(&panes, a, &[], 900.0, 50.0), None);
        // The pinned pane itself can be dragged away.
        assert!(drop_target(&panes, a, &[a], 390.0, 50.0).is_some());
    }

    #[test]
    fn a_drag_starts_after_the_slop() {
        let [a, b] = ids();
        let panes = side_by_side(a, b);
        let mut drag = PaneDrag::new(a, 50.0, 10.0, false);
        assert!(!drag.move_to(52.0, 11.0, SLOP, &panes, &[]));
        assert!(!drag.is_dragging());
        assert_eq!(drag.finish(), None, "a click moves nothing");

        // Past the slop, still over itself: dragging, no target.
        assert!(drag.move_to(60.0, 10.0, SLOP, &panes, &[]));
        assert!(drag.is_dragging());
        assert_eq!(drag.target(), None);
        assert_eq!(drag.finish(), None);

        // Over the other pane: a target; the same half again changes nothing.
        assert!(drag.move_to(220.0, 50.0, SLOP, &panes, &[]));
        assert_eq!(drag.target().map(|t| t.side), Some(Direction::Left));
        assert!(!drag.move_to(222.0, 52.0, SLOP, &panes, &[]));
        assert!(drag.move_to(390.0, 50.0, SLOP, &panes, &[]));
        assert_eq!(drag.finish(), Some((a, b, Direction::Right)));

        // Back inside the slop it stays a drag.
        assert!(drag.move_to(50.0, 10.0, SLOP, &panes, &[]));
        assert!(drag.is_dragging());
        assert_eq!(drag.finish(), None);

        // A layout change under a resting pointer finds the target again: here the panes
        // swapped places, then the target became the pinned pane.
        drag.move_to(390.0, 50.0, SLOP, &panes, &[]);
        let swapped = side_by_side(b, a);
        drag.retarget(&swapped, &[]);
        assert_eq!(drag.finish(), None, "now over itself");
        drag.retarget(&panes, &[]);
        assert_eq!(drag.finish(), Some((a, b, Direction::Right)));
        drag.retarget(&panes, &[b]);
        assert_eq!(drag.finish(), None, "the pinned pane takes no drops");
        assert!(!drag.move_to(390.0, 50.0, SLOP, &panes, &[b]));
    }

    #[test]
    fn menu_label_escapes_ampersands_and_appends_shortcut() {
        assert_eq!(
            menu_label("Zoom Pane", Some("Ctrl+Shift+Enter")),
            "Zoom Pane\tCtrl+Shift+Enter"
        );
        assert_eq!(menu_label("Close Pane", None), "Close Pane");
        assert_eq!(menu_label("Close Pane", Some("")), "Close Pane");
        assert_eq!(
            menu_label("Copy & Paste", Some("Ctrl+V")),
            "Copy && Paste\tCtrl+V"
        );
    }

    #[test]
    fn context_menu_follows_core_action_info() {
        let (mut ws, _) =
            Workspace::new(pytty_core::Config::default(), std::sync::Arc::new(|_| {}));
        let win = ws.open_window(None).expect("window");
        let p1 = ws.focused_pane(win).expect("p1");

        let find =
            |entries: &[PaneBarMenuEntry], want: Action| -> (bool, bool, String, Option<String>) {
                entries
                    .iter()
                    .find_map(|e| match e {
                        PaneBarMenuEntry::Item {
                            action,
                            enabled,
                            checked,
                            title,
                            shortcut,
                            ..
                        } if *action == want => {
                            Some((*enabled, *checked, title.clone(), shortcut.clone()))
                        }
                        _ => None,
                    })
                    .expect("action present")
            };

        // Single-pane tab: Zoom Pane Group is disabled; structure matches Linux pane_bar_context.
        let one = context_menu(&ws, p1);
        assert_eq!(one.len(), 5);
        assert!(matches!(one[3], PaneBarMenuEntry::Separator));
        let (zoom_en, zoom_chk, zoom_title, zoom_key) = find(&one, Action::ToggleZoom);
        assert!(!zoom_en && !zoom_chk);
        assert_eq!(zoom_title, "Zoom Pane");
        assert!(zoom_key.is_some());
        let (grp_en, grp_chk, grp_title, grp_key) = find(&one, Action::ZoomPaneGroup);
        assert!(!grp_en && !grp_chk);
        assert_eq!(grp_title, "Zoom Pane Group");
        assert!(grp_key.is_some());
        let (pin_en, pin_chk, _, _) = find(&one, Action::PinPane);
        assert!(pin_en && !pin_chk);
        let (close_en, close_chk, _, _) = find(&one, Action::ClosePane);
        assert!(close_en && !close_chk);

        // Split `(p1 | p2) / p3`: Zoom Pane Group and Zoom Pane are enabled.
        ws.perform(Action::Split(Direction::Right), p1)
            .expect("split right");
        let p2 = ws.focused_pane(win).expect("p2");
        assert_ne!(p1, p2);
        ws.perform(Action::Split(Direction::Down), p1)
            .expect("split down");
        let split_menu = context_menu(&ws, p2);
        assert!(find(&split_menu, Action::ToggleZoom).0);
        assert!(!find(&split_menu, Action::ToggleZoom).1);
        assert!(find(&split_menu, Action::ZoomPaneGroup).0);
        assert!(!find(&split_menu, Action::ZoomPaneGroup).1);

        // Zoom p2 alone: Zoom Pane is checked for p2 (and unchecked for p1); Zoom Pane Group
        // is never checked.
        ws.perform(Action::ToggleZoom, p2).expect("zoom p2");
        let zoomed_p2 = context_menu(&ws, p2);
        assert!(find(&zoomed_p2, Action::ToggleZoom).1);
        assert!(!find(&zoomed_p2, Action::ZoomPaneGroup).1);
        let zoomed_p1 = context_menu(&ws, p1);
        assert!(!find(&zoomed_p1, Action::ToggleZoom).1);

        // Zoom pane group of p1: Zoom Pane is not checked (group is zoomed, not p1 alone).
        ws.perform(Action::ToggleZoom, p2).expect("unzoom");
        ws.perform(Action::ZoomPaneGroup, p1).expect("zoom group");
        let group_p1 = context_menu(&ws, p1);
        assert!(!find(&group_p1, Action::ToggleZoom).1);
        assert!(!find(&group_p1, Action::ZoomPaneGroup).1);

        // Pin p2: Pin is checked, Zoom Pane Group is disabled for the pinned pane.
        ws.perform(Action::PinPane, p2).expect("pin p2");
        let pinned_p2 = context_menu(&ws, p2);
        assert!(find(&pinned_p2, Action::PinPane).1);
        assert!(!find(&pinned_p2, Action::ZoomPaneGroup).0);
    }
}
