//! Tabs and split panes as plain data, with the operations every frontend shares: split,
//! close, directional focus, resize, equalize, zoom and divider drags. [`crate::Workspace`]
//! drives it; frontends read it through flat snapshots ([`TabSnapshot`]) and pixel
//! layouts ([`LayoutRects`]).

use std::sync::atomic::{AtomicU64, Ordering};

use crate::action::Direction;
use crate::status::AttentionGroup;

macro_rules! define_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(u64);

        impl $name {
            /// A new id, unique within the process. Never zero.
            pub fn new() -> Self {
                Self(Self::next().fetch_add(1, Ordering::Relaxed))
            }

            fn next() -> &'static AtomicU64 {
                static NEXT: AtomicU64 = AtomicU64::new(1);
                &NEXT
            }

            /// Keep [`Self::new`] from ever returning `raw` or a lower id: ids from an
            /// earlier run that are about to be used again ([`Self::from_raw`]).
            pub fn reserve(raw: u64) {
                Self::next().fetch_max(raw.saturating_add(1), Ordering::Relaxed);
            }

            /// The raw value, for FFI and logs.
            pub const fn get(self) -> u64 {
                self.0
            }

            /// Rebuild an id from [`Self::get`].
            pub const fn from_raw(raw: u64) -> Self {
                Self(raw)
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }
    };
}

define_id!(
    /// Identifies a pane (one terminal session) for the lifetime of the process.
    PaneId
);
define_id!(
    /// Identifies a tab.
    TabId
);
define_id!(
    /// Identifies a split (one divider), for divider drags.
    SplitId
);
define_id!(
    /// Identifies a window.
    WindowId
);
define_id!(
    /// Identifies a space: a group of tabs of a window. Unique in the app, so that a space
    /// can move to another window.
    SpaceId
);

/// How a split arranges its two children.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Axis {
    /// Side by side; the divider is vertical.
    Horizontal,
    /// Stacked; the divider is horizontal.
    Vertical,
}

impl Axis {
    fn of(dir: Direction) -> Self {
        match dir {
            Direction::Left | Direction::Right => Axis::Horizontal,
            Direction::Up | Direction::Down => Axis::Vertical,
        }
    }
}

/// Where a closed pane sat inside a split tree, so Undo Close can put it back in the same
/// split with the same ratio.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SplitAnchor {
    pub split_id: SplitId,
    pub axis: Axis,
    pub ratio: f32,
    pub was_first: bool,
    pub sibling_split: Option<SplitId>,
    pub sibling_panes: Vec<PaneId>,
}

/// Saved dock metadata when closing the last tab promoted the pinned group into a tab.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PromotedPinned {
    pub tab: TabId,
    pub split: SplitId,
    pub edge: Direction,
    pub share: f32,
}

/// What closing a pinned pane removed from the window's dock.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ClosedPinned {
    /// One member of a split dock; the rest stay pinned.
    Split(SplitAnchor),
    /// The only pinned pane; the dock disappeared.
    WholeDock(Pinned),
}

/// The node of a tab's split tree that a zoom shows: one pane, or a split with all of its
/// panes in their own layout. It always holds the focused pane of the tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ZoomRoot {
    Pane(PaneId),
    Split(SplitId),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Pane(PaneId),
    Split {
        id: SplitId,
        axis: Axis,
        /// Share of the space taken by `first`, 0..1.
        ratio: f32,
        first: Box<Node>,
        second: Box<Node>,
    },
}

/// A rectangle in whatever units the caller lays out in (points, pixels or cells).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    fn right(&self) -> f32 {
        self.x + self.width
    }

    fn bottom(&self) -> f32 {
        self.y + self.height
    }

    /// Split along `axis` into two parts with `gap` between them; returns the parts and
    /// the gap.
    fn split(&self, axis: Axis, ratio: f32, gap: f32) -> (Rect, Rect, Rect) {
        let len = match axis {
            Axis::Horizontal => self.width,
            Axis::Vertical => self.height,
        };
        let first = ((len - gap) * ratio).max(0.0);
        self.split_at(axis, first, gap)
    }

    /// Split along `axis`, giving `first_len` units to the first part and the rest after
    /// `gap` to the second; returns `(first, second, divider)`.
    fn split_at(&self, axis: Axis, first_len: f32, gap: f32) -> (Rect, Rect, Rect) {
        match axis {
            Axis::Horizontal => {
                let usable = (self.width - gap).max(0.0);
                let first = first_len.clamp(0.0, usable);
                let second = (usable - first).max(0.0);
                (
                    Rect::new(self.x, self.y, first, self.height),
                    Rect::new(self.right() - second, self.y, second, self.height),
                    Rect::new(self.x + first, self.y, gap, self.height),
                )
            }
            Axis::Vertical => {
                let usable = (self.height - gap).max(0.0);
                let first = first_len.clamp(0.0, usable);
                let second = (usable - first).max(0.0);
                (
                    Rect::new(self.x, self.y, self.width, first),
                    Rect::new(self.x, self.bottom() - second, self.width, second),
                    Rect::new(self.x, self.y + first, self.width, gap),
                )
            }
        }
    }

    fn len(&self, axis: Axis) -> f32 {
        match axis {
            Axis::Horizontal => self.width,
            Axis::Vertical => self.height,
        }
    }
}

/// Ratios stay within this distance of the edges.
const MIN_RATIO: f32 = 0.05;

fn clamp_ratio(ratio: f32) -> f32 {
    if ratio.is_nan() {
        0.5
    } else {
        ratio.clamp(MIN_RATIO, 1.0 - MIN_RATIO)
    }
}

/// Thickness of each collapsed pane layer along an axis of `total` units: `wanted`, capped
/// so the zoomed pane keeps at least 55% of the tab even with many splits.
fn effective_strip(total: f32, layers: f32, gap: f32, wanted: f32) -> f32 {
    if layers <= 0.0 || wanted <= 0.0 {
        return 0.0;
    }
    let budget = (total * 0.45 - layers * gap).max(0.0);
    wanted.min(budget / layers).max(0.0)
}

/// Where panes and dividers go inside an area.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayoutRects {
    pub panes: Vec<PaneRect>,
    pub dividers: Vec<DividerRect>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneRect {
    pub pane: PaneId,
    pub rect: Rect,
    /// When another pane in this tab is zoomed, the axis along which this pane is
    /// collapsed to a thin strip (`Axis::Vertical` = horizontal bar, `Axis::Horizontal` =
    /// vertical side strip); `None` for a full-size pane.
    pub collapsed: Option<Axis>,
}

/// Where a window's pinned pane goes inside an area ([`WindowLayout::pinned_rects`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PinnedRects {
    pub group: Rect,
    /// The divider between the pinned pane and the tabs.
    pub divider: DividerRect,
    /// What is left of the area for the tabs.
    pub tabs: Rect,
}

/// A divider between the two halves of a split.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DividerRect {
    pub split: SplitId,
    pub axis: Axis,
    /// The gap itself, for hit testing and drawing.
    pub rect: Rect,
    /// The whole split, for turning a drag position into a ratio
    /// ([`DividerRect::ratio_at`]).
    pub split_rect: Rect,
    /// False for dividers inside a zoomed tab: drawn as separators, not draggable so
    /// drags do not steal clicks from collapsed strips or alter saved ratios.
    pub draggable: bool,
}

impl PaneRect {
    /// The side of the pane a pointer position is nearest to, relative to its size: where
    /// a pane dropped there goes ([`crate::Workspace::move_pane`]).
    pub fn drop_side(&self, x: f32, y: f32) -> Direction {
        let r = self.rect;
        let fx = if r.width > 0.0 {
            (x - r.x) / r.width
        } else {
            0.5
        };
        let fy = if r.height > 0.0 {
            (y - r.y) / r.height
        } else {
            0.5
        };
        let sides = [
            (fx, Direction::Left),
            (1.0 - fx, Direction::Right),
            (fy, Direction::Up),
            (1.0 - fy, Direction::Down),
        ];
        sides
            .into_iter()
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map_or(Direction::Right, |(_, dir)| dir)
    }
}

impl DividerRect {
    /// The split ratio that puts the divider at a pointer position.
    pub fn ratio_at(&self, x: f32, y: f32) -> f32 {
        let (pos, start, len) = match self.axis {
            Axis::Horizontal => (x, self.split_rect.x, self.split_rect.width),
            Axis::Vertical => (y, self.split_rect.y, self.split_rect.height),
        };
        let gap = match self.axis {
            Axis::Horizontal => self.rect.width,
            Axis::Vertical => self.rect.height,
        };
        let usable = len - gap;
        if usable <= 0.0 {
            return 0.5;
        }
        clamp_ratio((pos - start - gap / 2.0) / usable)
    }
}

/// One node of a [`TabSnapshot`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutNode {
    /// Index of the parent in [`TabSnapshot::nodes`]; `None` for the root.
    pub parent: Option<u32>,
    pub kind: LayoutNodeKind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LayoutNodeKind {
    Pane(PaneId),
    Split {
        id: SplitId,
        axis: Axis,
        ratio: f32,
        /// Indices of the children in [`TabSnapshot::nodes`].
        first: u32,
        second: u32,
    },
}

/// A tab as plain data: the split tree flattened in pre-order (`nodes[0]` is the root;
/// each split is followed by its first subtree, then its second).
#[derive(Clone, Debug, PartialEq)]
pub struct TabSnapshot {
    pub id: TabId,
    pub title: String,
    /// The pane with the focus in this tab; in the active tab that can be the window's
    /// pinned pane.
    pub focused: PaneId,
    pub zoomed: bool,
    /// While `zoomed`, the focused pane of the tab: the pane that fills the tab when
    /// `zoomed_split` is `None` (the pinned pane stays next to it).
    pub zoomed_pane: Option<PaneId>,
    /// While a split is the zoom root: that split. It shows with its own layout, and the
    /// panes outside it are thin strips.
    pub zoomed_split: Option<SplitId>,
    /// Each pane shows its title bar (`window.pane_title_bars`): title, pin, and the
    /// handle to drag the pane by ([`crate::Workspace::move_pane`]).
    pub title_bars: bool,
    /// The user marked the tab as a favorite.
    pub favorite: bool,
    pub nodes: Vec<LayoutNode>,
}

impl Node {
    fn attention(&self, group: &impl Fn(PaneId) -> AttentionGroup) -> AttentionGroup {
        match self {
            Self::Pane(id) => group(*id),
            Self::Split { first, second, .. } => {
                first.attention(group).min(second.attention(group))
            }
        }
    }

    pub(crate) fn first_pane(&self) -> PaneId {
        match self {
            Node::Pane(pane) => *pane,
            Node::Split { first, .. } => first.first_pane(),
        }
    }

    pub(crate) fn contains(&self, pane: PaneId) -> bool {
        match self {
            Node::Pane(id) => *id == pane,
            Node::Split { first, second, .. } => first.contains(pane) || second.contains(pane),
        }
    }

    fn panes(&self, out: &mut Vec<PaneId>) {
        match self {
            Node::Pane(id) => out.push(*id),
            Node::Split { first, second, .. } => {
                first.panes(out);
                second.panes(out);
            }
        }
    }

    fn rects(&self, area: Rect, gap: f32, out: &mut LayoutRects) {
        match self {
            Node::Pane(pane) => out.panes.push(PaneRect {
                pane: *pane,
                rect: area,
                collapsed: None,
            }),
            Node::Split {
                id,
                axis,
                ratio,
                first,
                second,
            } => {
                let (a, b, divider) = area.split(*axis, *ratio, gap);
                out.dividers.push(DividerRect {
                    split: *id,
                    axis: *axis,
                    rect: divider,
                    split_rect: area,
                    draggable: true,
                });
                first.rects(a, gap, out);
                second.rects(b, gap, out);
            }
        }
    }

    fn as_zoom_root(&self) -> ZoomRoot {
        match self {
            Node::Pane(pane) => ZoomRoot::Pane(*pane),
            Node::Split { id, .. } => ZoomRoot::Split(*id),
        }
    }

    /// [`Tab::zoom_levels`] in this tree; `None` when the zoom root does not hold `pane`.
    pub(crate) fn zoom_levels(&self, pane: PaneId, zoom: ZoomRoot) -> Option<u8> {
        match zoom {
            ZoomRoot::Pane(zoomed) => (zoomed == pane).then_some(0),
            ZoomRoot::Split(split) => {
                let splits = self.splits_above(pane);
                let at = splits.iter().position(|&id| id == split)?;
                u8::try_from(splits.len() - at).ok()
            }
        }
    }

    fn is_zoom_root(&self, zoom: ZoomRoot) -> bool {
        self.as_zoom_root() == zoom
    }

    /// The zoom root `zoom` of this tree in `kept`, the tree that [`Node::retain_panes`]
    /// made of this one. When its split went away, the child that stays is the zoom root,
    /// as after a close. `None` when nothing of it stays or it is the root of `kept`.
    pub(crate) fn retained_zoom(&self, zoom: ZoomRoot, kept: &Node) -> Option<ZoomRoot> {
        self.zoom_node(zoom)?
            .retained_part(kept)
            .filter(|&zoom| !kept.is_zoom_root(zoom))
    }

    /// This node in `kept`, or else the part of it that stays there.
    fn retained_part(&self, kept: &Node) -> Option<ZoomRoot> {
        let node = self.as_zoom_root();
        if kept.contains_zoom_root(node) {
            return Some(node);
        }
        match self {
            Node::Pane(_) => None,
            Node::Split { first, second, .. } => first
                .retained_part(kept)
                .or_else(|| second.retained_part(kept)),
        }
    }

    fn contains_zoom_root(&self, zoom: ZoomRoot) -> bool {
        match zoom {
            ZoomRoot::Pane(pane) => self.contains(pane),
            ZoomRoot::Split(split) => self.has_split(split),
        }
    }

    /// The splits from this node down to the leaf `pane`, outermost first. Empty when
    /// `pane` is not in this tree.
    fn splits_above(&self, pane: PaneId) -> Vec<SplitId> {
        let mut path = Vec::new();
        let mut node = self;
        while let Node::Split {
            id, first, second, ..
        } = node
        {
            path.push(*id);
            node = if first.contains(pane) { first } else { second };
        }
        if *node == Node::Pane(pane) {
            path
        } else {
            Vec::new()
        }
    }

    /// The id of the split that has the zoom root as a child.
    fn parent_split(&self, zoom: ZoomRoot) -> Option<SplitId> {
        let Node::Split {
            id, first, second, ..
        } = self
        else {
            return None;
        };
        if first.is_zoom_root(zoom) || second.is_zoom_root(zoom) {
            return Some(*id);
        }
        first
            .parent_split(zoom)
            .or_else(|| second.parent_split(zoom))
    }

    /// The subtree that is the zoom root.
    fn zoom_node(&self, zoom: ZoomRoot) -> Option<&Node> {
        if self.is_zoom_root(zoom) {
            return Some(self);
        }
        match self {
            Node::Pane(_) => None,
            Node::Split { first, second, .. } => {
                first.zoom_node(zoom).or_else(|| second.zoom_node(zoom))
            }
        }
    }

    /// The axis along which `target` is collapsed while `zoom` is zoomed in this tree:
    /// `Axis::Vertical` for a horizontal bar (stacked splits), `Axis::Horizontal` for a
    /// vertical strip (side-by-side splits), or `None` for a pane in the zoom root.
    pub(crate) fn collapsed_axis(&self, zoom: ZoomRoot, target: PaneId) -> Option<Axis> {
        if self.is_zoom_root(zoom) {
            return None;
        }
        let Node::Split {
            axis,
            first,
            second,
            ..
        } = self
        else {
            return None;
        };
        if first.contains_zoom_root(zoom) {
            if second.contains(target) {
                Some(*axis)
            } else {
                first.collapsed_axis(zoom, target)
            }
        } else if second.contains_zoom_root(zoom) {
            if first.contains(target) {
                Some(*axis)
            } else {
                second.collapsed_axis(zoom, target)
            }
        } else {
            None
        }
    }

    /// How many collapsed pane layers sit outside the zoom root along `axis`.
    fn collapsed_weight(&self, zoom: ZoomRoot, axis: Axis) -> f32 {
        if self.is_zoom_root(zoom) {
            return 0.0;
        }
        let Node::Split {
            axis: split_axis,
            first,
            second,
            ..
        } = self
        else {
            return 0.0;
        };
        if first.contains_zoom_root(zoom) {
            let own = if *split_axis == axis {
                second.weight(axis)
            } else {
                0.0
            };
            own + first.collapsed_weight(zoom, axis)
        } else if second.contains_zoom_root(zoom) {
            let own = if *split_axis == axis {
                first.weight(axis)
            } else {
                0.0
            };
            own + second.collapsed_weight(zoom, axis)
        } else {
            0.0
        }
    }

    /// Lay out this tree with the zoom root in most of the area, in its own layout, and
    /// the subtrees outside it collapsed to thin strips (`strip_h` wide for horizontal
    /// splits, `strip_v` tall for vertical splits).
    fn rects_zoomed(
        &self,
        area: Rect,
        gap: f32,
        strip_h: f32,
        strip_v: f32,
        zoom: ZoomRoot,
        out: &mut LayoutRects,
    ) {
        let Node::Split {
            id,
            axis,
            first,
            second,
            ..
        } = self
        else {
            return self.rects(area, gap, out);
        };
        if self.is_zoom_root(zoom) {
            return self.rects(area, gap, out);
        }
        let strip = match axis {
            Axis::Horizontal => strip_h,
            Axis::Vertical => strip_v,
        };
        let usable = (area.len(*axis) - gap).max(0.0);
        let first_has_zoom = first.contains_zoom_root(zoom);
        let collapsed_node = if first_has_zoom { second } else { first };
        let layers = collapsed_node.weight(*axis);
        let collapsed_len = (layers * strip + (layers - 1.0).max(0.0) * gap).clamp(0.0, usable);
        let first_len = if first_has_zoom {
            (usable - collapsed_len).max(0.0)
        } else {
            collapsed_len
        };
        let (a, b, divider) = area.split_at(*axis, first_len, gap);
        out.dividers.push(DividerRect {
            split: *id,
            axis: *axis,
            rect: divider,
            split_rect: area,
            draggable: false,
        });
        if first_has_zoom {
            first.rects_zoomed(a, gap, strip_h, strip_v, zoom, out);
            second.rects_collapsed(b, gap, *axis, out);
        } else {
            first.rects_collapsed(a, gap, *axis, out);
            second.rects_zoomed(b, gap, strip_h, strip_v, zoom, out);
        }
    }

    /// Lay out a collapsed sibling subtree inside `area`: splits along `collapsed_axis`
    /// divide space evenly by layer count so every strip gets the same thickness; splits
    /// along the other axis keep their saved ratio.
    fn rects_collapsed(&self, area: Rect, gap: f32, collapsed_axis: Axis, out: &mut LayoutRects) {
        match self {
            Node::Pane(pane) => out.panes.push(PaneRect {
                pane: *pane,
                rect: area,
                collapsed: Some(collapsed_axis),
            }),
            Node::Split {
                id,
                axis,
                ratio,
                first,
                second,
            } => {
                let (a, b, divider) = if *axis == collapsed_axis {
                    let wf = first.weight(*axis);
                    let ws = second.weight(*axis);
                    let total_len = area.len(*axis);
                    let total_gaps = (wf + ws - 1.0).max(0.0) * gap;
                    let per_layer = (total_len - total_gaps).max(0.0) / (wf + ws);
                    let first_len = wf * per_layer + (wf - 1.0).max(0.0) * gap;
                    area.split_at(*axis, first_len, gap)
                } else {
                    area.split(*axis, *ratio, gap)
                };
                out.dividers.push(DividerRect {
                    split: *id,
                    axis: *axis,
                    rect: divider,
                    split_rect: area,
                    draggable: false,
                });
                first.rects_collapsed(a, gap, collapsed_axis, out);
                second.rects_collapsed(b, gap, collapsed_axis, out);
            }
        }
    }

    fn flatten(&self, parent: Option<u32>, out: &mut Vec<LayoutNode>) -> u32 {
        let index = u32::try_from(out.len()).unwrap_or(u32::MAX);
        match self {
            Node::Pane(pane) => out.push(LayoutNode {
                parent,
                kind: LayoutNodeKind::Pane(*pane),
            }),
            Node::Split {
                id,
                axis,
                ratio,
                first,
                second,
            } => {
                out.push(LayoutNode {
                    parent,
                    kind: LayoutNodeKind::Pane(PaneId::from_raw(0)),
                });
                let first = first.flatten(Some(index), out);
                let second = second.flatten(Some(index), out);
                out[index as usize].kind = LayoutNodeKind::Split {
                    id: *id,
                    axis: *axis,
                    ratio: *ratio,
                    first,
                    second,
                };
            }
        }
        index
    }

    /// Split the leaf `target` and put the tree `new` on its `dir` side; returns the id of
    /// the new split.
    fn split(&mut self, target: PaneId, dir: Direction, new: Node) -> Option<SplitId> {
        let axis = Axis::of(dir);
        let new_first = matches!(dir, Direction::Left | Direction::Up);
        let id = SplitId::new();
        let mut new = Some(new);
        self.replace_leaf(target, &mut |leaf| {
            let new = new.take().expect("a pane is one leaf");
            let (first, second) = if new_first { (new, leaf) } else { (leaf, new) };
            Node::Split {
                id,
                axis,
                ratio: 0.5,
                first: Box::new(first),
                second: Box::new(second),
            }
        })
        .then_some(id)
    }

    fn close(&mut self, pane: PaneId, focused: &mut PaneId) -> Option<Closed> {
        if !self.contains(pane) {
            return None;
        }
        let next = self.focus_after_close(pane);
        let root = std::mem::replace(self, Node::Pane(pane));
        let Some(root) = root.retain_panes(&|id| id != pane) else {
            return Some(Closed::Tab);
        };
        *self = root;
        if !self.contains(*focused) {
            *focused = next.unwrap_or_else(|| self.first_pane());
        }
        Some(Closed::Pane { focus: *focused })
    }

    /// The pane that gets the focus when `pane` closes: the neighbour of `pane` in its
    /// sibling, which gets the space. `None` when `pane` is the whole tree.
    fn focus_after_close(&self, pane: PaneId) -> Option<PaneId> {
        let Node::Split {
            axis,
            first,
            second,
            ..
        } = self
        else {
            return None;
        };
        let is_first = **first == Node::Pane(pane);
        if !is_first && **second != Node::Pane(pane) {
            return first
                .focus_after_close(pane)
                .or_else(|| second.focus_after_close(pane));
        }
        let to_sibling = match (axis, is_first) {
            (Axis::Horizontal, true) => Direction::Right,
            (Axis::Horizontal, false) => Direction::Left,
            (Axis::Vertical, true) => Direction::Down,
            (Axis::Vertical, false) => Direction::Up,
        };
        self.neighbor(pane, to_sibling)
    }

    /// The neighbour of `pane` in `dir`: among the panes on that side that overlap it, the
    /// closest, then the one sharing the most edge, then the first in visual order.
    fn neighbor(&self, pane: PaneId, dir: Direction) -> Option<PaneId> {
        // Rounding makes equal places and lengths differ by less than this.
        const EPS: f32 = 1e-4;
        let mut rects = LayoutRects::default();
        self.rects(Rect::new(0.0, 0.0, 1.0, 1.0), 0.0, &mut rects);
        let from = rects.panes.iter().find(|p| p.pane == pane)?.rect;
        let overlap = |a0: f32, a1: f32, b0: f32, b1: f32| (a1.min(b1) - a0.max(b0)).max(0.0);
        let mut best: Option<(PaneId, f32, f32)> = None;
        for p in rects.panes.iter().filter(|p| p.pane != pane) {
            let r = p.rect;
            let distance = match dir {
                Direction::Left => from.x - r.right(),
                Direction::Right => r.x - from.right(),
                Direction::Up => from.y - r.bottom(),
                Direction::Down => r.y - from.bottom(),
            };
            let shared = match Axis::of(dir) {
                Axis::Horizontal => overlap(r.y, r.bottom(), from.y, from.bottom()),
                Axis::Vertical => overlap(r.x, r.right(), from.x, from.right()),
            };
            if distance < -EPS || shared <= EPS {
                continue;
            }
            let better = best.is_none_or(|(_, best_distance, best_shared)| {
                distance < best_distance - EPS
                    || (distance <= best_distance + EPS && shared > best_shared + EPS)
            });
            if better {
                best = Some((p.pane, distance, shared));
            }
        }
        best.map(|(pane, ..)| pane)
    }

    /// Where `target` sits in this tree: its parent split and sibling, for Undo Close.
    pub(crate) fn split_anchor(&self, target: PaneId) -> Option<SplitAnchor> {
        let Node::Split {
            id,
            axis,
            ratio,
            first,
            second,
        } = self
        else {
            return None;
        };
        let make = |was_first: bool, sibling: &Node| {
            let sibling_split = match sibling {
                Node::Split { id, .. } => Some(*id),
                Node::Pane(_) => None,
            };
            let mut sibling_panes = Vec::new();
            sibling.panes(&mut sibling_panes);
            SplitAnchor {
                split_id: *id,
                axis: *axis,
                ratio: *ratio,
                was_first,
                sibling_split,
                sibling_panes,
            }
        };
        if matches!(&**first, Node::Pane(p) if *p == target) {
            return Some(make(true, second));
        }
        if matches!(&**second, Node::Pane(p) if *p == target) {
            return Some(make(false, first));
        }
        first
            .split_anchor(target)
            .or_else(|| second.split_anchor(target))
    }

    /// Re-insert `pane` using a previously recorded [`SplitAnchor`]: next to its original
    /// sibling split when it still exists, else next to the lowest common ancestor of its
    /// surviving sibling panes, else beside the root.
    pub(crate) fn restore_pane(&mut self, pane: PaneId, anchor: &SplitAnchor) {
        let split_id = if self.has_split(anchor.split_id) {
            SplitId::new()
        } else {
            anchor.split_id
        };
        let wrap = |node: Node| {
            let (first, second) = if anchor.was_first {
                (Node::Pane(pane), node)
            } else {
                (node, Node::Pane(pane))
            };
            Node::Split {
                id: split_id,
                axis: anchor.axis,
                ratio: clamp_ratio(anchor.ratio),
                first: Box::new(first),
                second: Box::new(second),
            }
        };
        if let Some(sid) = anchor.sibling_split
            && self.replace_split(sid, &mut |node| wrap(node))
        {
            return;
        }
        let surviving = self.count_in(&anchor.sibling_panes);
        if surviving > 0 && self.wrap_lca(&anchor.sibling_panes, surviving, &mut |node| wrap(node))
        {
            return;
        }
        let root = std::mem::replace(self, Node::Pane(pane));
        *self = wrap(root);
    }

    /// Replace the split with `target` id with `make(split)`.
    fn replace_split(&mut self, target: SplitId, make: &mut dyn FnMut(Node) -> Node) -> bool {
        match self {
            Node::Pane(_) => false,
            Node::Split { id, .. } if *id == target => {
                let node = std::mem::replace(self, Node::Pane(PaneId::from_raw(0)));
                *self = make(node);
                true
            }
            Node::Split { first, second, .. } => {
                first.replace_split(target, make) || second.replace_split(target, make)
            }
        }
    }

    /// How many panes from `targets` appear in this subtree.
    fn count_in(&self, targets: &[PaneId]) -> usize {
        match self {
            Node::Pane(id) => usize::from(targets.contains(id)),
            Node::Split { first, second, .. } => first.count_in(targets) + second.count_in(targets),
        }
    }

    /// Wrap the lowest common ancestor containing all `total` surviving panes of `targets`.
    fn wrap_lca(
        &mut self,
        targets: &[PaneId],
        total: usize,
        make: &mut dyn FnMut(Node) -> Node,
    ) -> bool {
        match self {
            Node::Pane(id) => {
                let id = *id;
                if total == 1 && targets.contains(&id) {
                    let leaf = std::mem::replace(self, Node::Pane(id));
                    *self = make(leaf);
                    true
                } else {
                    false
                }
            }
            Node::Split { first, second, .. } => {
                let left = first.count_in(targets);
                if left == total {
                    return first.wrap_lca(targets, total, make);
                }
                let right = second.count_in(targets);
                if right == total {
                    return second.wrap_lca(targets, total, make);
                }
                if left + right == total {
                    let node = std::mem::replace(self, Node::Pane(PaneId::from_raw(0)));
                    *self = make(node);
                    true
                } else {
                    false
                }
            }
        }
    }

    /// Replace the leaf `target` with `make(leaf)`. Returns whether it was found.
    fn replace_leaf(&mut self, target: PaneId, make: &mut dyn FnMut(Node) -> Node) -> bool {
        match self {
            Node::Pane(id) if *id == target => {
                let leaf = std::mem::replace(self, Node::Pane(target));
                *self = make(leaf);
                true
            }
            Node::Pane(_) => false,
            Node::Split { first, second, .. } => {
                first.replace_leaf(target, make) || second.replace_leaf(target, make)
            }
        }
    }

    /// The axis of the split directly above the leaf `target`, and whether the leaf is its
    /// first child.
    fn side_of(&self, target: PaneId) -> Option<(Axis, bool)> {
        let Node::Split {
            axis,
            first,
            second,
            ..
        } = self
        else {
            return None;
        };
        match (&**first, &**second) {
            (Node::Pane(pane), _) if *pane == target => Some((*axis, true)),
            (_, Node::Pane(pane)) if *pane == target => Some((*axis, false)),
            _ => first.side_of(target).or_else(|| second.side_of(target)),
        }
    }

    /// Keep matching panes, collapsing splits with a single surviving child.
    pub(crate) fn retain_panes(self, keep: &impl Fn(PaneId) -> bool) -> Option<Node> {
        match self {
            Node::Pane(id) => keep(id).then_some(self),
            Node::Split {
                id,
                axis,
                ratio,
                first,
                second,
            } => match (first.retain_panes(keep), second.retain_panes(keep)) {
                (Some(first), Some(second)) => Some(Node::Split {
                    id,
                    axis,
                    ratio,
                    first: Box::new(first),
                    second: Box::new(second),
                }),
                (Some(only), None) | (None, Some(only)) => Some(only),
                (None, None) => None,
            },
        }
    }

    /// Move the divider of the innermost `axis` split above `pane` by `delta` (positive
    /// moves right/down). Returns the split that moved.
    fn resize(&mut self, pane: PaneId, axis: Axis, delta: f32) -> Option<SplitId> {
        let Node::Split {
            id,
            axis: split_axis,
            ratio,
            first,
            second,
        } = self
        else {
            return None;
        };
        let child = if first.contains(pane) {
            first
        } else if second.contains(pane) {
            second
        } else {
            return None;
        };
        if let Some(moved) = child.resize(pane, axis, delta) {
            return Some(moved);
        }
        if *split_axis == axis {
            *ratio = clamp_ratio(*ratio + delta);
            return Some(*id);
        }
        None
    }

    fn set_ratio(&mut self, split: SplitId, value: f32) -> bool {
        match self {
            Node::Pane(_) => false,
            Node::Split {
                id,
                ratio,
                first,
                second,
                ..
            } => {
                if *id == split {
                    *ratio = clamp_ratio(value);
                    return true;
                }
                first.set_ratio(split, value) || second.set_ratio(split, value)
            }
        }
    }

    fn has_split(&self, split: SplitId) -> bool {
        match self {
            Node::Pane(_) => false,
            Node::Split {
                id, first, second, ..
            } => *id == split || first.has_split(split) || second.has_split(split),
        }
    }

    /// Panes this node spans along `axis` when evenly divided.
    fn weight(&self, axis: Axis) -> f32 {
        match self {
            Node::Pane(_) => 1.0,
            Node::Split {
                axis: split_axis,
                first,
                second,
                ..
            } if *split_axis == axis => first.weight(axis) + second.weight(axis),
            Node::Split { first, second, .. } => first.weight(axis).max(second.weight(axis)),
        }
    }

    fn equalize(&mut self) {
        if let Node::Split {
            axis,
            ratio,
            first,
            second,
            ..
        } = self
        {
            let (a, b) = (first.weight(*axis), second.weight(*axis));
            *ratio = a / (a + b);
            first.equalize();
            second.equalize();
        }
    }
}

/// One tab: a tree of split panes with one focused.
#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    /// Position in its window before grouping by attention.
    manual_index: usize,
    id: TabId,
    root: Node,
    focused: PaneId,
    /// What the zoom shows; `None` shows every pane.
    zoom: Option<ZoomRoot>,
    /// Title set by the user; `None` follows the focused session's title.
    pub title: Option<String>,
    /// The user marked it as a favorite.
    pub favorite: bool,
}

/// What closing a pane left behind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Closed {
    /// The pane was closed; focus is now here.
    Pane { focus: PaneId },
    /// It was the last pane; the tab is empty.
    Tab,
}

impl Tab {
    pub fn new(pane: PaneId) -> Self {
        Self {
            manual_index: 0,
            id: TabId::new(),
            root: Node::Pane(pane),
            focused: pane,
            zoom: None,
            title: None,
            favorite: false,
        }
    }

    /// A tab starting with two panes split along `axis` at `ratio`, focusing `first`.
    pub fn split_pair(first: PaneId, second: PaneId, axis: Axis, ratio: f32) -> Self {
        let root = Node::Split {
            id: SplitId::new(),
            axis,
            ratio: clamp_ratio(ratio),
            first: Box::new(Node::Pane(first)),
            second: Box::new(Node::Pane(second)),
        };
        Self::from_root(root, Some(first), None)
    }

    /// A tab with a whole split tree (a restored session). Focus falls back to the first
    /// pane when `focused` is not in the tree. `zoom_levels` (from [`Tab::zoom_levels`]):
    /// zoomed, with the zoom root that many splits above the focused pane.
    pub fn from_root(root: Node, focused: Option<PaneId>, zoom_levels: Option<u8>) -> Self {
        let mut panes = Vec::new();
        root.panes(&mut panes);
        let focused = focused.filter(|p| panes.contains(p)).unwrap_or(panes[0]);
        let zoom = zoom_levels.map(|levels| {
            let splits = root.splits_above(focused);
            match splits.len().checked_sub(usize::from(levels)) {
                Some(at) if levels > 0 => ZoomRoot::Split(splits[at]),
                _ => ZoomRoot::Pane(focused),
            }
        });
        Self {
            manual_index: 0,
            id: TabId::new(),
            focused,
            zoom: zoom.filter(|&zoom| !root.is_zoom_root(zoom)),
            root,
            title: None,
            favorite: false,
        }
    }

    pub fn id(&self) -> TabId {
        self.id
    }

    /// Replace the split tree (tmux laid the panes out anew); focus stays if its pane is
    /// still there. A zoom stays on the focused pane.
    pub fn set_root(&mut self, root: Node) {
        let mut panes = Vec::new();
        root.panes(&mut panes);
        if !panes.contains(&self.focused) {
            self.focused = panes[0];
        }
        self.zoom =
            (self.zoom.is_some() && panes.len() > 1).then_some(ZoomRoot::Pane(self.focused));
        self.root = root;
    }

    pub fn root(&self) -> &Node {
        &self.root
    }

    /// Take the focus and the zoom of `other`, the same tab in another window, when its
    /// panes are here.
    fn look_like(&mut self, other: &Tab) {
        if !self.root.contains(other.focused) {
            self.zoom = None;
            return;
        }
        self.focused = other.focused;
        self.zoom = (other.zoom).filter(|&zoom| {
            self.root.contains_zoom_root(zoom)
                && self.root.zoom_levels(self.focused, zoom).is_some()
        });
    }

    /// This tab with another tree. The focus and the zoom stay when their panes do.
    pub(crate) fn with_root(&self, root: Node) -> Self {
        let mut tab = Self {
            focused: root.first_pane(),
            zoom: None,
            root,
            ..self.clone()
        };
        tab.look_like(self);
        tab
    }

    pub fn focused(&self) -> PaneId {
        self.focused
    }

    pub fn is_zoomed(&self) -> bool {
        self.zoom.is_some()
    }

    pub fn zoom_root(&self) -> Option<ZoomRoot> {
        self.zoom
    }

    /// The zoom root as the number of split levels from the focused pane up to it (0: the
    /// focused pane), for the saved session, where split ids do not stay the same.
    pub fn zoom_levels(&self) -> Option<u8> {
        self.root.zoom_levels(self.focused, self.zoom?)
    }

    pub fn is_split(&self) -> bool {
        matches!(self.root, Node::Split { .. })
    }

    pub fn contains(&self, pane: PaneId) -> bool {
        self.root.contains(pane)
    }

    pub fn has_split(&self, split: SplitId) -> bool {
        self.root.has_split(split)
    }

    /// Panes in visual order (left to right, top to bottom within each split).
    pub fn panes(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.root.panes(&mut out);
        out
    }

    /// The flat form of this tab, with `title` as its display title.
    pub fn snapshot(&self, title: String) -> TabSnapshot {
        let mut nodes = Vec::new();
        self.root.flatten(None, &mut nodes);
        TabSnapshot {
            id: self.id,
            title,
            focused: self.focused,
            zoomed: self.is_zoomed(),
            zoomed_pane: self.is_zoomed().then_some(self.focused),
            zoomed_split: match self.zoom {
                Some(ZoomRoot::Split(split)) => Some(split),
                _ => None,
            },
            title_bars: false,
            favorite: self.favorite,
            nodes,
        }
    }

    /// Pane and divider rectangles inside `area`, with `gap` units between neighbours.
    /// While zoomed the zoom root takes most of the area, in its own layout, and the other
    /// panes collapse to thin strips of `strip` units along their split axis (capped so the
    /// zoom root keeps at least 55% of each dimension). With `strip <= 0.0`, only the zoom
    /// root is laid out.
    pub fn rects(&self, area: Rect, gap: f32, strip: f32) -> LayoutRects {
        let mut out = LayoutRects::default();
        let Some(zoom) = self.zoom else {
            self.root.rects(area, gap, &mut out);
            return out;
        };
        if strip <= 0.0 {
            if let Some(node) = self.root.zoom_node(zoom) {
                node.rects(area, gap, &mut out);
            }
        } else {
            let strip_h = effective_strip(
                area.width,
                self.root.collapsed_weight(zoom, Axis::Horizontal),
                gap,
                strip,
            );
            let strip_v = effective_strip(
                area.height,
                self.root.collapsed_weight(zoom, Axis::Vertical),
                gap,
                strip,
            );
            self.root
                .rects_zoomed(area, gap, strip_h, strip_v, zoom, &mut out);
        }
        out
    }

    /// If `pane` is currently collapsed to a thin strip because it is outside the zoom
    /// root, returns the axis along which it is collapsed.
    pub fn collapsed_axis(&self, pane: PaneId) -> Option<Axis> {
        self.root.collapsed_axis(self.zoom?, pane)
    }

    /// Split `target`, putting `new` on the `dir` side with half the space, and focus it.
    /// A split in the zoom root keeps the zoom; a split of a hidden pane shows all panes.
    pub fn split(&mut self, target: PaneId, dir: Direction, new: PaneId) -> bool {
        self.graft(target, dir, Node::Pane(new), new)
    }

    /// Split `target` as [`Tab::split`] does, for all panes of `other`: they keep their
    /// splits, and the focused one gets the focus.
    fn merge(&mut self, target: PaneId, dir: Direction, other: Tab) -> bool {
        self.graft(target, dir, other.root, other.focused)
    }

    fn graft(&mut self, target: PaneId, dir: Direction, new: Node, focus: PaneId) -> bool {
        let in_zoom = self.zoom_holds(target);
        let Some(split) = self.root.split(target, dir, new) else {
            return false;
        };
        self.focused = focus;
        self.zoom = match self.zoom {
            Some(ZoomRoot::Pane(pane)) if pane == target => Some(ZoomRoot::Split(split)),
            zoom => zoom.filter(|_| in_zoom),
        };
        true
    }

    /// The subtree that the zoom shows.
    fn zoom_node(&self) -> Option<&Node> {
        self.root.zoom_node(self.zoom?)
    }

    /// Whether the zoom root holds `pane`.
    fn zoom_holds(&self, pane: PaneId) -> bool {
        self.zoom_node().is_some_and(|node| node.contains(pane))
    }

    /// Put `new` in the place of `pane`; it has the focus if `pane` had it.
    pub fn replace_pane(&mut self, pane: PaneId, new: PaneId) -> bool {
        let found = self.root.replace_leaf(pane, &mut |_| Node::Pane(new));
        if found && self.focused == pane {
            self.focused = new;
        }
        if found && self.zoom == Some(ZoomRoot::Pane(pane)) {
            self.zoom = Some(ZoomRoot::Pane(new));
        }
        found
    }

    /// Close `pane`. When it had the focus, the focus moves to the pane next to it in its
    /// sibling, which gets the space. The zoom stays: on what is left of the zoom root, or
    /// on the pane that gets the focus when `pane` was zoomed alone.
    pub fn close(&mut self, pane: PaneId) -> Option<Closed> {
        let zoom = self.zoom_after_close(pane);
        if self.root.close(pane, &mut self.focused)? == Closed::Tab {
            return Some(Closed::Tab);
        }
        self.zoom = zoom.filter(|&zoom| !self.root.is_zoom_root(zoom));
        Some(Closed::Pane {
            focus: self.focused,
        })
    }

    /// End the zoom when `pane` is zoomed alone: before a close of a pane that moves to
    /// another place, so that the zoom does not go to the next pane.
    fn end_zoom_of(&mut self, pane: PaneId) {
        if self.zoom == Some(ZoomRoot::Pane(pane)) {
            self.zoom = None;
        }
    }

    /// Move the focus into the zoom root when it is outside it.
    fn keep_focus_in_zoom(&mut self) {
        if let Some(node) = self.zoom_node()
            && !node.contains(self.focused)
        {
            self.focused = node.first_pane();
        }
    }

    /// The zoom root after a close of `pane`: when its split goes away, the child that
    /// stays. When it is `pane`, the pane that gets the focus.
    fn zoom_after_close(&self, pane: PaneId) -> Option<ZoomRoot> {
        let zoom = self.zoom?;
        if zoom == ZoomRoot::Pane(pane) {
            return self.root.focus_after_close(pane).map(ZoomRoot::Pane);
        }
        if let Some(Node::Split { first, second, .. }) = self.root.zoom_node(zoom) {
            if **first == Node::Pane(pane) {
                return Some(second.as_zoom_root());
            }
            if **second == Node::Pane(pane) {
                return Some(first.as_zoom_root());
            }
        }
        Some(zoom)
    }

    /// Like [`Tab::close`], also recording the split anchor and the zoom root from before
    /// the close, for Undo Close.
    pub(crate) fn close_with_anchor(
        &mut self,
        pane: PaneId,
    ) -> Option<(Closed, Option<SplitAnchor>, Option<ZoomRoot>)> {
        if !self.contains(pane) {
            return None;
        }
        let anchor = self.root.split_anchor(pane);
        let zoom = self.zoom;
        let closed = self.close(pane)?;
        Some((closed, anchor, zoom))
    }

    /// Restore a previously closed split pane into this tab, with `zoom`, the zoom root from
    /// before the close ([`Tab::close_with_anchor`]). The pane gets the focus, unless it is
    /// outside that zoom root: then the focus stays in the zoom root.
    pub(crate) fn restore_pane(
        &mut self,
        pane: PaneId,
        anchor: &SplitAnchor,
        zoom: Option<ZoomRoot>,
    ) {
        self.root.restore_pane(pane, anchor);
        self.zoom = zoom
            .filter(|&zoom| self.root.zoom_node(zoom).is_some() && !self.root.is_zoom_root(zoom));
        if self.zoom.is_none() || self.zoom_holds(pane) {
            self.focused = pane;
        } else {
            self.keep_focus_in_zoom();
        }
    }

    /// Focus `pane`. A zoom root that does not hold it changes to the pane.
    pub fn focus(&mut self, pane: PaneId) -> bool {
        if !self.contains(pane) {
            return false;
        }
        self.focused = pane;
        if self.zoom.is_some() && !self.zoom_holds(pane) {
            self.zoom = Some(ZoomRoot::Pane(pane));
        }
        true
    }

    /// The neighbour of the focused pane in `dir`: among panes on that side that overlap
    /// it, the closest, then the one sharing the most edge.
    pub fn neighbor(&self, dir: Direction) -> Option<PaneId> {
        self.root.neighbor(self.focused, dir)
    }

    /// Focus the neighbour in `dir`, if there is one.
    pub fn focus_direction(&mut self, dir: Direction) -> Option<PaneId> {
        let pane = self.neighbor(dir)?;
        self.focus(pane);
        Some(pane)
    }

    /// Focus the next (or previous) pane in visual order, wrapping around.
    pub fn focus_next(&mut self, forward: bool) -> PaneId {
        let panes = self.panes();
        let index = panes.iter().position(|p| *p == self.focused).unwrap_or(0);
        let next = if forward {
            (index + 1) % panes.len()
        } else {
            (index + panes.len() - 1) % panes.len()
        };
        self.focus(panes[next]);
        self.focused
    }

    /// Move the divider nearest the focused pane in `dir` by `amount` (a fraction of the
    /// split's size). Unzooms if a split outside the zoom root moved, so the change is
    /// visible.
    pub fn resize(&mut self, dir: Direction, amount: f32) -> bool {
        let delta = match dir {
            Direction::Left | Direction::Up => -amount,
            Direction::Right | Direction::Down => amount,
        };
        let Some(moved) = self.root.resize(self.focused, Axis::of(dir), delta) else {
            return false;
        };
        let in_zoom = self.zoom_node().is_some_and(|node| node.has_split(moved));
        if !in_zoom {
            self.zoom = None;
        }
        true
    }

    /// Set a split's ratio (a divider drag). Clamped away from the edges.
    pub fn set_ratio(&mut self, split: SplitId, ratio: f32) -> bool {
        self.root.set_ratio(split, ratio)
    }

    /// Give every pane an equal share along each axis, unzooming so the equalized layout
    /// shows.
    pub fn equalize(&mut self) {
        self.zoom = None;
        self.root.equalize();
    }

    /// Zoom Pane on the focused pane ([`Tab::toggle_zoom_pane`]).
    pub fn toggle_zoom(&mut self) {
        self.toggle_zoom_pane(self.focused);
    }

    /// Zoom Pane on `pane`, focusing it: remove the zoom when `pane` is the zoom root, else
    /// make `pane` the zoom root (also when the zoom root is a split that holds it).
    /// Returns false when the tab has one pane, which a zoom would not change.
    pub fn toggle_zoom_pane(&mut self, pane: PaneId) -> bool {
        if !self.is_split() || !self.contains(pane) {
            return false;
        }
        self.focused = pane;
        self.zoom = if self.zoom == Some(ZoomRoot::Pane(pane)) {
            None
        } else {
            Some(ZoomRoot::Pane(pane))
        };
        true
    }

    /// Zoom Pane Group on `pane`, focusing it: the zoom root changes to its parent split, so
    /// that the panes of that group show. A zoom root that does not hold `pane` changes to
    /// `pane` first. At the root of the tab, all panes show. Returns whether the zoom or the
    /// focus changed.
    pub fn zoom_pane_group(&mut self, pane: PaneId) -> bool {
        if !self.is_split() || !self.contains(pane) {
            return false;
        }
        let before = (self.zoom, self.focused);
        let from = match self.zoom {
            Some(zoom) if self.zoom_holds(pane) => zoom,
            _ => ZoomRoot::Pane(pane),
        };
        self.focused = pane;
        self.zoom = self
            .root
            .parent_split(from)
            .map(ZoomRoot::Split)
            .filter(|&group| !self.root.is_zoom_root(group));
        (self.zoom, self.focused) != before
    }

    /// Where `pane` sits in the tab: the side of its split it is on and its share of the
    /// tab that way. `None` for a pane that fills the tab (or is not in it).
    pub fn placement(&self, pane: PaneId) -> Option<(Direction, f32)> {
        let (axis, first) = self.root.side_of(pane)?;
        let mut rects = LayoutRects::default();
        self.root
            .rects(Rect::new(0.0, 0.0, 1.0, 1.0), 0.0, &mut rects);
        let rect = rects.panes.iter().find(|p| p.pane == pane)?.rect;
        Some(match (axis, first) {
            (Axis::Horizontal, true) => (Direction::Left, rect.width),
            (Axis::Horizontal, false) => (Direction::Right, rect.width),
            (Axis::Vertical, true) => (Direction::Up, rect.height),
            (Axis::Vertical, false) => (Direction::Down, rect.height),
        })
    }

    /// Put a pane that was pinned back into the tab, at the edge it was docked at, and
    /// focus it.
    fn dock(&mut self, pinned: &Pinned) {
        let root = std::mem::replace(&mut self.root, Node::Pane(pinned.selected));
        self.root = pinned.wrap(root);
        self.focused = pinned.selected;
        self.zoom = None;
    }

    /// Zoom `pane`, focusing it, or with `None` show every pane again (as tmux has its
    /// windows). Returns whether anything changed.
    pub fn set_zoom(&mut self, pane: Option<PaneId>) -> bool {
        let before = (self.zoom, self.focused);
        match pane.filter(|&p| self.contains(p)) {
            Some(pane) => {
                self.focused = pane;
                self.zoom = self.is_split().then_some(ZoomRoot::Pane(pane));
            }
            None => self.zoom = None,
        }
        (self.zoom, self.focused) != before
    }
}

/// A split subtree docked outside the tabs ([`WindowLayout::pin`]). The outermost
/// split of each tab snapshot joins its own tree to this shared group.
#[derive(Clone, Debug, PartialEq)]
pub struct Pinned {
    pub root: Node,
    /// Last focused member, including while keyboard focus is in a tab.
    pub selected: PaneId,
    /// The divider between it and the tabs.
    pub split: SplitId,
    /// The window edge it is docked at.
    pub edge: Direction,
    /// Its share of the window towards that edge, 0..1.
    pub share: f32,
    /// It has the window's focus, instead of the active tab's focused pane.
    pub focused: bool,
}

impl Pinned {
    /// The share a pane gets when its tab does not say ([`Tab::placement`]).
    const DEFAULT_PLACEMENT: (Direction, f32) = (Direction::Down, 0.3);
    /// A pinned pane starts out with at most this share of the window.
    const MAX_INITIAL_SHARE: f32 = 0.5;

    pub fn new(pane: PaneId, edge: Direction, share: f32) -> Self {
        Self {
            root: Node::Pane(pane),
            selected: pane,
            split: SplitId::new(),
            edge,
            share: clamp_ratio(share),
            focused: false,
        }
    }

    pub fn panes(&self) -> Vec<PaneId> {
        let mut panes = Vec::new();
        self.root.panes(&mut panes);
        panes
    }

    pub fn is_split(&self) -> bool {
        matches!(self.root, Node::Split { .. })
    }

    pub fn rects(&self, area: Rect, gap: f32) -> LayoutRects {
        let mut rects = LayoutRects::default();
        self.root.rects(area, gap, &mut rects);
        rects
    }

    pub fn axis(&self) -> Axis {
        Axis::of(self.edge)
    }

    /// Whether it comes first (left or top) in its split with the tabs.
    fn is_first(&self) -> bool {
        matches!(self.edge, Direction::Left | Direction::Up)
    }

    /// The ratio of its split with the tabs: the share of whichever comes first.
    pub fn ratio(&self) -> f32 {
        if self.is_first() {
            self.share
        } else {
            1.0 - self.share
        }
    }

    fn set_ratio(&mut self, ratio: f32) -> bool {
        let ratio = clamp_ratio(ratio);
        let share = if self.is_first() { ratio } else { 1.0 - ratio };
        let changed = share != self.share;
        self.share = share;
        changed
    }

    /// `root` and the pinned pane as one split tree.
    fn wrap(&self, root: Node) -> Node {
        let (first, second) = if self.is_first() {
            (self.root.clone(), root)
        } else {
            (root, self.root.clone())
        };
        Node::Split {
            id: self.split,
            axis: self.axis(),
            ratio: self.ratio(),
            first: Box::new(first),
            second: Box::new(second),
        }
    }
}

/// The place of a tab in a window: its space, and its position among the tabs of that
/// space.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TabPlace {
    /// An index of [`WindowLayout::spaces`].
    pub space: usize,
    /// An index of [`Space::tabs`].
    pub tab: usize,
}

/// How the functions of [`WindowLayout`] name a tab. A `usize` is an index of
/// [`WindowLayout::tabs`]: a tab of the active space, as a frontend that reads
/// [`crate::WindowSnapshot`] knows it. A [`TabPlace`] names a tab of any space.
pub trait TabRef: Copy {
    fn place(self, layout: &WindowLayout) -> TabPlace;
}

impl TabRef for usize {
    fn place(self, layout: &WindowLayout) -> TabPlace {
        TabPlace {
            space: layout.active_space,
            tab: self,
        }
    }
}

impl TabRef for TabPlace {
    fn place(self, _: &WindowLayout) -> TabPlace {
        self
    }
}

/// Where a closed tab was, for Undo Close: its space, which closes with its last tab, and
/// its position there.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TabHome {
    pub space: SpaceId,
    pub space_name: Option<String>,
    pub space_machine: Option<String>,
    /// The position of the space among the spaces of its window.
    pub space_index: usize,
    pub tab: usize,
}

/// The tabs of a closed space, for Undo Close: with its id, its name and its position
/// among the spaces of its window ([`WindowLayout::take_space`]).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ClosedSpace {
    pub id: SpaceId,
    pub name: Option<String>,
    pub machine: Option<String>,
    pub index: usize,
    /// In the order of the user.
    pub tabs: Vec<Tab>,
    /// The index in `tabs` of the tab that was active.
    pub active: usize,
}

/// One space of a window: tabs, with one of them active. A window shows the tabs of its
/// active space (ADR 0030).
#[derive(Clone, Debug, PartialEq)]
pub struct Space {
    id: SpaceId,
    /// The name set by the user; `None` follows the directory of its first tab.
    pub name: Option<String>,
    /// The machine of the space (ADR 0037): the name of a `[[hosts]]` entry or an SSH host,
    /// where its new tabs start. `None` is this computer. It never changes.
    machine: Option<String>,
    tabs: Vec<Tab>,
    active: usize,
}

impl Space {
    /// A space with one tab.
    pub fn new(tab: Tab) -> Self {
        Self::from_tabs(vec![tab], 0).expect("one tab")
    }

    /// A space of existing tabs (a restored window); `None` without any.
    pub fn from_tabs(tabs: Vec<Tab>, active: usize) -> Option<Self> {
        Self::with_id(SpaceId::new(), tabs, active)
    }

    pub(crate) fn with_id(id: SpaceId, mut tabs: Vec<Tab>, active: usize) -> Option<Self> {
        for (index, tab) in tabs.iter_mut().enumerate() {
            tab.manual_index = index;
        }
        (!tabs.is_empty()).then(|| Self {
            id,
            name: None,
            machine: None,
            active: active.min(tabs.len() - 1),
            tabs,
        })
    }

    fn from_closed(closed: ClosedSpace) -> Self {
        let mut space =
            Self::with_id(closed.id, closed.tabs, closed.active).expect("a closed space has tabs");
        space.name = closed.name;
        space.machine = closed.machine;
        space
    }

    /// The same space on `machine` (`None`: this computer).
    pub fn on_machine(mut self, machine: Option<String>) -> Self {
        self.machine = machine;
        self
    }

    /// The machine of the space; `None` is this computer.
    pub fn machine(&self) -> Option<&str> {
        self.machine.as_deref()
    }

    pub fn id(&self) -> SpaceId {
        self.id
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    /// The active tab. Panics on a space without tabs (see [`WindowLayout::is_empty`]).
    pub fn active_tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    /// Every pane of the space, tab by tab in visual order.
    pub fn panes(&self) -> Vec<PaneId> {
        self.tabs.iter().flat_map(Tab::panes).collect()
    }

    /// The tabs in the order of the user, which `window.tab_order = "attention"` does not
    /// change.
    pub(crate) fn manual_tabs(&self) -> Vec<&Tab> {
        let mut tabs: Vec<_> = self.tabs.iter().collect();
        tabs.sort_unstable_by_key(|tab| tab.manual_index);
        tabs
    }

    fn tab_index(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id() == id)
    }

    fn order_tabs<K: Ord>(&mut self, key: impl Fn(&Tab) -> K) -> bool {
        if self.tabs.iter().is_sorted_by_key(&key) {
            return false;
        }
        let active = self.active_tab().id;
        self.tabs.sort_by_cached_key(key);
        self.active = self
            .tab_index(active)
            .expect("the active tab stayed in the space");
        true
    }

    /// Insert a tab at `index` (clamped to the end) and select it.
    fn insert(&mut self, index: usize, tab: Tab) -> usize {
        let index = index.min(self.tabs.len());
        let manual = match self.tabs.get(index) {
            Some(_) if index == 0 => 0,
            Some(next) => next.manual_index,
            None => self.tabs.len(),
        };
        self.insert_at(index, manual, tab);
        self.active = index;
        index
    }

    /// Remove tab `index`. The tab after it becomes the active one when it was active.
    fn take(&mut self, index: usize) -> Tab {
        let tab = self.remove_at(index);
        if self.active > index || self.active == self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        tab
    }

    fn remove_at(&mut self, index: usize) -> Tab {
        let tab = self.tabs.remove(index);
        for other in &mut self.tabs {
            if other.manual_index > tab.manual_index {
                other.manual_index -= 1;
            }
        }
        tab
    }

    fn insert_at(&mut self, index: usize, manual: usize, mut tab: Tab) {
        for other in &mut self.tabs {
            if other.manual_index >= manual {
                other.manual_index += 1;
            }
        }
        tab.manual_index = manual;
        self.tabs.insert(index, tab);
    }

    /// Move within the manual order while keeping the current tab active.
    fn reorder(&mut self, from: usize, index: usize) -> Option<usize> {
        self.tabs.get(from)?;
        let active = self.active_tab().id;
        let index = index.min(self.tabs.len() - 1);
        // Place relative to the tab under the pointer, even when groups separate the two
        // in manual order. Moving right lands after the target, moving left before it.
        let slot = self.tabs[index].manual_index + usize::from(from < index);
        let tab = self.remove_at(from);
        let manual = slot - usize::from(tab.manual_index < slot);
        self.insert_at(index, manual, tab);
        self.active = self
            .tab_index(active)
            .expect("the active tab stayed in the space");
        Some(index)
    }
}

/// The spaces of one window with their tabs, and the pane pinned to all tabs if there is
/// one. A layout has one space or more. A space without tabs closes; only the last space of
/// an empty layout ([`WindowLayout::is_empty`]) has none.
///
/// The functions that take a tab ([`TabRef`]) take an index of the tabs of the active
/// space, or a [`TabPlace`]. The functions that find a pane or a tab search all spaces.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowLayout {
    spaces: Vec<Space>,
    active_space: usize,
    pinned: Option<Pinned>,
}

impl WindowLayout {
    pub fn new(first: PaneId) -> Self {
        Self::from_tab(Tab::new(first))
    }

    /// A layout holding one existing tab (e.g. one dragged out of another window).
    pub fn from_tab(tab: Tab) -> Self {
        Self::from_tabs(vec![tab], 0).expect("one tab")
    }

    /// A layout of existing tabs in one space (a restored window); `None` without any.
    pub fn from_tabs(tabs: Vec<Tab>, active: usize) -> Option<Self> {
        Self::from_spaces(vec![Space::from_tabs(tabs, active)?], 0)
    }

    /// A layout of existing spaces (a restored window); `None` without any.
    pub fn from_spaces(spaces: Vec<Space>, active: usize) -> Option<Self> {
        (!spaces.is_empty()).then(|| Self {
            active_space: active.min(spaces.len() - 1),
            spaces,
            pinned: None,
        })
    }

    pub fn spaces(&self) -> &[Space] {
        &self.spaces
    }

    pub fn active_space_index(&self) -> usize {
        self.active_space
    }

    /// The space that the window shows.
    pub fn active_space(&self) -> &Space {
        &self.spaces[self.active_space]
    }

    pub fn space_index(&self, id: SpaceId) -> Option<usize> {
        self.spaces.iter().position(|space| space.id == id)
    }

    /// Space `index`, to set its name.
    pub fn space_mut(&mut self, index: usize) -> Option<&mut Space> {
        self.spaces.get_mut(index)
    }

    /// The index of the space whose tabs hold `pane`: none for the pinned pane, which is
    /// in no space.
    pub fn space_of(&self, pane: PaneId) -> Option<usize> {
        self.tab_of(pane).map(|at| at.space)
    }

    /// Insert a space at `index` (clamped to the end). The active space stays the same.
    pub fn insert_space(&mut self, index: usize, space: Space) -> usize {
        if self.is_empty() {
            self.spaces = vec![space];
            self.active_space = 0;
            return 0;
        }
        let index = index.min(self.spaces.len());
        self.spaces.insert(index, space);
        if index <= self.active_space {
            self.active_space += 1;
        }
        index
    }

    /// Show space `index`. A change of the space takes the focus out of the pinned pane.
    pub fn select_space(&mut self, index: usize) -> bool {
        if index >= self.spaces.len() {
            return false;
        }
        if index != self.active_space {
            self.active_space = index;
            self.focus_tabs();
        }
        true
    }

    /// Remove space `index`. When it was on screen, the window shows the next space of the
    /// same machine, else the one before it, and a space of another machine only when the
    /// machine has no other space.
    fn remove_space(&mut self, index: usize) {
        let gone = self.spaces.remove(index);
        if self.active_space == index {
            let same = |space: &Space| space.machine == gone.machine;
            let (before, after) = self.spaces.split_at(index);
            let next = after.iter().position(same).map(|at| index + at);
            self.active_space = next
                .or_else(|| before.iter().rposition(same))
                .unwrap_or(index.min(self.spaces.len().saturating_sub(1)));
        } else if self.active_space > index {
            self.active_space -= 1;
        }
    }

    /// Take the spaces, the tabs and the pinned group of `source`, a window that shows the
    /// same set, or of a new state of this one. What the window has of its own stays while
    /// it can: the space on screen, the active tab of each space, and the focus and the
    /// zoom of each tab. `false` when nothing changes.
    pub(crate) fn follow(&mut self, source: &WindowLayout) -> bool {
        if source.is_empty() {
            return false;
        }
        let mut new = source.clone();
        if !self.is_empty() {
            for space in &mut new.spaces {
                let old = self.spaces.iter().find(|old| old.id == space.id);
                if let Some(old) = old.filter(|old| !old.tabs.is_empty()) {
                    let same = space.tab_index(old.active_tab().id);
                    space.active = same.unwrap_or(old.active).min(space.tabs.len() - 1);
                }
                for tab in &mut space.tabs {
                    if let Some(old) = self.all_tabs().find(|old| old.id == tab.id) {
                        tab.look_like(old);
                    }
                }
            }
            if let (Some(new), Some(old)) = (&mut new.pinned, &self.pinned) {
                new.focused = old.focused;
                if new.root.contains(old.selected) {
                    new.selected = old.selected;
                }
            }
            let shown = self.active_tab().id;
            let old = self.active_space();
            new.active_space = new.space_index(old.id).unwrap_or_else(|| {
                // The tab on screen is in another space now, or its space is gone: the next
                // one of its machine.
                let moved = |space: &Space| space.tab_index(shown).is_some();
                let near = new.spaces_of_machine(old.machine());
                let place = self.place_on_machine(self.active_space);
                let last = near.len().saturating_sub(1);
                let near = near.get(place.min(last)).copied();
                (new.spaces.iter().position(moved)).or(near).unwrap_or(0)
            });
            if let Some(tab) = new.spaces[new.active_space].tab_index(shown) {
                new.spaces[new.active_space].active = tab;
            }
            new.focus_new_tab(shown);
        }
        let changed = *self != new;
        *self = new;
        changed
    }

    /// Add a space with one tab after the other spaces, on the machine of the space on
    /// screen, and show it.
    pub fn add_space(&mut self, tab: Tab) -> usize {
        let machine = self.active_space().machine.clone();
        self.add_space_on(machine, tab)
    }

    /// Add a space of `machine` with one tab after the other spaces, and show it.
    pub fn add_space_on(&mut self, machine: Option<String>, tab: Tab) -> usize {
        let index = self.insert_space(usize::MAX, Space::new(tab).on_machine(machine));
        self.select_space(index);
        index
    }

    /// Add a tab after the other tabs of space `index`. What is on screen stays.
    pub fn append_tab(&mut self, index: usize, tab: Tab) {
        if let Some(space) = self.spaces.get_mut(index) {
            let active = space.active;
            space.insert(usize::MAX, tab);
            space.active = active;
        }
    }

    /// The indexes of the spaces of `machine` (`None`: this computer), in their order.
    pub fn spaces_of_machine(&self, machine: Option<&str>) -> Vec<usize> {
        let spaces = self.spaces.iter().enumerate();
        spaces
            .filter(|(_, space)| space.machine() == machine)
            .map(|(index, _)| index)
            .collect()
    }

    /// The indexes of the spaces of the machine on screen: the spaces list of the sidebar.
    /// The number of a space is its place in this list.
    pub fn listed_spaces(&self) -> Vec<usize> {
        self.spaces_of_machine(self.active_space().machine())
    }

    /// The position of space `index` among the spaces of its machine.
    pub fn place_on_machine(&self, index: usize) -> usize {
        let machine = self.spaces[index].machine();
        let before = self.spaces[..index].iter();
        before.filter(|space| space.machine() == machine).count()
    }

    /// `n` is 1-based (as the `select_space` action), among the spaces of the machine on
    /// screen.
    pub fn select_space_number(&mut self, n: u8) -> bool {
        let index = usize::from(n)
            .checked_sub(1)
            .and_then(|at| self.listed_spaces().get(at).copied());
        index.is_some_and(|index| self.select_space(index))
    }

    /// Show the next (or previous) space of the machine on screen, wrapping around.
    pub fn cycle_space(&mut self, forward: bool) {
        let listed = self.listed_spaces();
        let len = listed.len();
        let at = self.place_on_machine(self.active_space);
        let next = if forward {
            (at + 1) % len
        } else {
            (at + len - 1) % len
        };
        self.select_space(listed[next]);
    }

    /// Move space `from` to position `index` (clamped to the end) among the spaces of its
    /// machine. The window shows the same space as before.
    pub fn place_space(&mut self, from: usize, index: usize) -> bool {
        if from >= self.spaces.len() {
            return false;
        }
        let places = self.spaces_of_machine(self.spaces[from].machine());
        let index = places[index.min(places.len() - 1)];
        let on_screen = self.active_space().id;
        let space = self.spaces.remove(from);
        let index = index.min(self.spaces.len());
        self.spaces.insert(index, space);
        self.active_space = self.space_index(on_screen).expect("the space stayed");
        true
    }

    /// Move tab `from` to the end of space `space` and make it the active tab there. The
    /// window shows the same space as before. A space left without tabs closes, and when
    /// that was the space on screen, the window shows the space of the tab.
    pub fn move_tab_to_space(&mut self, from: impl TabRef, space: usize) -> bool {
        self.move_tab_to_space_at(from, space, usize::MAX)
    }

    /// Move tab `from` to position `index` (clamped to the end) of space `space` and make
    /// it the active tab there. The window shows the same space as before. A space left
    /// without tabs closes, and when that was the space on screen, the window shows the
    /// space of the tab.
    pub fn move_tab_to_space_at(&mut self, from: impl TabRef, space: usize, index: usize) -> bool {
        let from = from.place(self);
        if from.space == space || space >= self.spaces.len() || self.tab(from).is_none() {
            return false;
        }
        let target = self.spaces[space].id;
        let on_screen = self.active_space().id;
        let shown = self.active_tab().id;
        if self.spaces[from.space].machine != self.spaces[space].machine {
            return false;
        }
        let tab = self.spaces[from.space].take(from.tab);
        if self.spaces[from.space].tabs.is_empty() {
            self.spaces.remove(from.space);
        }
        let target = self.space_index(target).expect("the target space stayed");
        let end = self.spaces[target].tabs.len();
        self.spaces[target].insert(index.min(end), tab);
        self.active_space = self.space_index(on_screen).unwrap_or(target);
        self.focus_new_tab(shown);
        true
    }

    /// Take the tabs out of space `index` for Undo Close, but not the tabs that `stays`
    /// names (tmux closes its own tabs). A space left without tabs closes, and the window
    /// then shows the space after it (else the one before). `None` for the only space of a
    /// window, which closes with its window, and when no tab goes.
    pub(crate) fn take_space(
        &mut self,
        index: usize,
        stays: impl Fn(&Tab) -> bool,
    ) -> Option<ClosedSpace> {
        if self.spaces.len() < 2 {
            return None;
        }
        let shown = self.active_tab().id;
        let space = self.spaces.get_mut(index)?;
        let active = space.active_tab().id;
        // In the order of the user, which is not the order on screen with
        // `window.tab_order = "attention"`.
        let going = space.manual_tabs().into_iter().filter(|tab| !stays(tab));
        let going: Vec<TabId> = going.map(Tab::id).collect();
        if going.is_empty() {
            return None;
        }
        let mut take = |id: &TabId| space.take(space.tab_index(*id).expect("a tab of the space"));
        let tabs: Vec<Tab> = going.iter().map(&mut take).collect();
        let closed = ClosedSpace {
            id: space.id,
            name: space.name.clone(),
            machine: space.machine.clone(),
            index,
            active: tabs.iter().position(|tab| tab.id == active).unwrap_or(0),
            tabs,
        };
        if space.tabs.is_empty() {
            self.remove_space(index);
        }
        self.focus_new_tab(shown);
        Some(closed)
    }

    /// Put the tabs of [`WindowLayout::take_space`] back and show their space. A space
    /// that closed comes back with its id, its name and its position.
    pub(crate) fn restore_space(&mut self, closed: ClosedSpace) -> usize {
        let index = match self.space_index(closed.id) {
            Some(index) => {
                let space = &mut self.spaces[index];
                let first = space.tabs.len();
                for tab in closed.tabs {
                    space.insert(usize::MAX, tab);
                }
                space.active = first + closed.active;
                index
            }
            None => {
                let index = closed.index;
                self.insert_space(index, Space::from_closed(closed))
            }
        };
        self.select_space(index);
        index
    }

    /// A layout for a new window with the tabs of a closed space, when its window is gone.
    /// The space keeps its name and gets a new id: the id can be that of a space of a
    /// closed window, which Undo Close can open again.
    pub(crate) fn from_closed_space(closed: ClosedSpace) -> Self {
        let mut space = Space::from_tabs(closed.tabs, closed.active)
            .expect("a closed space")
            .on_machine(closed.machine);
        space.name = closed.name;
        Self::from_spaces(vec![space], 0).expect("one space")
    }

    /// A layout for a new window with a closed tab, when its window is gone: as
    /// [`WindowLayout::from_closed_space`] for the space of the tab.
    pub(crate) fn from_closed_tab(home: TabHome, tab: Tab) -> Self {
        Self::from_closed_space(ClosedSpace {
            id: home.space,
            name: home.space_name,
            machine: home.space_machine,
            index: 0,
            tabs: vec![tab],
            active: 0,
        })
    }

    /// The tabs of the active space: the tabs that the window shows.
    pub fn tabs(&self) -> &[Tab] {
        &self.active_space().tabs
    }

    /// The tabs of all spaces, space by space.
    pub fn all_tabs(&self) -> impl Iterator<Item = &Tab> {
        self.spaces.iter().flat_map(|space| &space.tabs)
    }

    /// The number of tabs in all spaces.
    pub fn tab_count(&self) -> usize {
        self.spaces.iter().map(|space| space.tabs.len()).sum()
    }

    pub fn tab(&self, at: impl TabRef) -> Option<&Tab> {
        let at = at.place(self);
        self.spaces.get(at.space)?.tabs.get(at.tab)
    }

    pub fn tab_mut(&mut self, at: impl TabRef) -> Option<&mut Tab> {
        let at = at.place(self);
        self.spaces.get_mut(at.space)?.tabs.get_mut(at.tab)
    }

    /// Apply the visible order without changing keyboard focus or the saved manual order.
    pub(crate) fn order_tabs(&mut self, group: impl Fn(PaneId) -> AttentionGroup) -> bool {
        let pinned = self
            .pinned
            .as_ref()
            .map(|p| p.root.attention(&group))
            .unwrap_or_default();
        let key = |tab: &Tab| (pinned.min(tab.root.attention(&group)), tab.manual_index);
        let mut changed = false;
        for space in &mut self.spaces {
            changed |= space.order_tabs(key);
        }
        changed
    }

    /// The index of the active tab among the tabs of the active space.
    pub fn active_index(&self) -> usize {
        self.active_space().active
    }

    /// The tab that the window shows.
    fn active_place(&self) -> TabPlace {
        TabPlace {
            space: self.active_space,
            tab: self.active_index(),
        }
    }

    /// The active tab. Panics on an empty layout (see [`WindowLayout::is_empty`]).
    pub fn active_tab(&self) -> &Tab {
        self.active_space().active_tab()
    }

    pub fn active_tab_mut(&mut self) -> &mut Tab {
        let space = &mut self.spaces[self.active_space];
        &mut space.tabs[space.active]
    }

    /// The place of the tab whose split tree holds `pane`, in any space: none for the
    /// pinned pane (see [`WindowLayout::place_showing`]).
    pub fn tab_of(&self, pane: PaneId) -> Option<TabPlace> {
        self.spaces.iter().enumerate().find_map(|(space, s)| {
            let tab = s.tabs.iter().position(|tab| tab.contains(pane))?;
            Some(TabPlace { space, tab })
        })
    }

    /// The place of the tab `pane` is seen in: its own, or the tab on screen for the pinned
    /// pane.
    pub fn place_showing(&self, pane: PaneId) -> Option<TabPlace> {
        if self.is_pinned(pane) && !self.is_empty() {
            Some(self.active_place())
        } else {
            self.tab_of(pane)
        }
    }

    /// [`WindowLayout::place_showing`] as an index of [`WindowLayout::tabs`]: none for a
    /// pane in a space that is not active.
    pub fn tab_showing(&self, pane: PaneId) -> Option<usize> {
        self.place_showing(pane)
            .filter(|at| at.space == self.active_space)
            .map(|at| at.tab)
    }

    /// The pane shown in every tab of every space, if one is pinned.
    pub fn pinned(&self) -> Option<&Pinned> {
        self.pinned.as_ref()
    }

    pub fn is_pinned(&self, pane: PaneId) -> bool {
        self.pinned.as_ref().is_some_and(|p| p.root.contains(pane))
    }

    pub fn contains(&self, pane: PaneId) -> bool {
        self.is_pinned(pane) || self.tab_of(pane).is_some()
    }

    /// Every pane of the window: space by space, tab by tab in visual order, then the
    /// pinned pane.
    pub fn panes(&self) -> Vec<PaneId> {
        self.all_tabs()
            .flat_map(Tab::panes)
            .chain(self.pinned.iter().flat_map(Pinned::panes))
            .collect()
    }

    /// The pane with the window's focus: the pinned pane when it was focused, otherwise the
    /// active tab's. Panics on an empty layout (see [`WindowLayout::is_empty`]).
    pub fn focused(&self) -> PaneId {
        match &self.pinned {
            Some(p) if p.focused => p.selected,
            _ => self.active_tab().focused(),
        }
    }

    /// Focus a pane, selecting its space and its tab. The pinned pane takes the focus in
    /// whichever tab is active.
    pub fn focus(&mut self, pane: PaneId) -> bool {
        if let Some(p) = self.pinned.as_mut().filter(|p| p.root.contains(pane)) {
            p.selected = pane;
            p.focused = true;
            return true;
        }
        let Some(at) = self.tab_of(pane) else {
            return false;
        };
        self.show(at);
        self.tab_at_mut(at).focus(pane)
    }

    /// Focus a pane in its tab and select the tab in its space, as [`WindowLayout::focus`]
    /// does, but the space on screen stays. A pane of a space that does not show gets the
    /// focus when its space shows. For an event that the user did not cause.
    pub fn focus_in_space(&mut self, pane: PaneId) -> bool {
        match self.tab_of(pane) {
            Some(at) if at.space != self.active_space => {
                self.spaces[at.space].active = at.tab;
                self.tab_at_mut(at).focus(pane)
            }
            _ => self.focus(pane),
        }
    }

    /// Make tab `at` the tab on screen, with the focus in it.
    fn show(&mut self, at: TabPlace) {
        self.active_space = at.space;
        self.spaces[at.space].active = at.tab;
        self.focus_tabs();
    }

    /// The focus is in the active tab (again), not in the pinned pane.
    fn focus_tabs(&mut self) {
        if let Some(p) = &mut self.pinned {
            p.focused = false;
        }
    }

    /// After a change of the spaces: when the tab on screen is not `shown`, the tab that
    /// was there before, the focus goes to the new one. A change that the screen does not
    /// show leaves the focus in the pinned pane.
    fn focus_new_tab(&mut self, shown: TabId) {
        if self.active_tab().id != shown {
            self.focus_tabs();
        }
    }

    fn tab_at(&self, at: TabPlace) -> &Tab {
        &self.spaces[at.space].tabs[at.tab]
    }

    fn tab_at_mut(&mut self, at: TabPlace) -> &mut Tab {
        &mut self.spaces[at.space].tabs[at.tab]
    }

    /// Tab `at` with the pinned pane in its tree, as the tab on screen is navigated; `None`
    /// for other tabs and without a pinned pane.
    fn with_pinned(&self, at: TabPlace) -> Option<Tab> {
        let pinned = self.pinned.as_ref().filter(|_| at == self.active_place())?;
        let tab = self.tab(at)?;
        Some(Tab {
            manual_index: tab.manual_index,
            id: tab.id,
            root: pinned.wrap(tab.root.clone()),
            focused: self.focused(),
            zoom: None,
            title: None,
            favorite: false,
        })
    }

    /// The flat form of tab `at`, with `title` as its display title. The pinned pane is
    /// the outermost split of every tab.
    pub fn snapshot(&self, at: impl TabRef, title: String) -> Option<TabSnapshot> {
        let at = at.place(self);
        let tab = self.tab(at)?;
        let mut snapshot = tab.snapshot(title);
        if let Some(pinned) = &self.pinned {
            snapshot.nodes.clear();
            pinned
                .wrap(tab.root.clone())
                .flatten(None, &mut snapshot.nodes);
            if pinned.focused && at == self.active_place() {
                snapshot.focused = pinned.selected;
            }
        }
        Some(snapshot)
    }

    /// Where the pinned pane and its divider go inside `area`, and the part left for the
    /// tabs; `None` without a pinned pane. For frontends that keep the pinned pane outside
    /// their tab views: lay each tab out in `tabs` with [`Tab::rects`].
    pub fn pinned_rects(&self, area: Rect, gap: f32) -> Option<PinnedRects> {
        let pinned = self.pinned.as_ref()?;
        let (first, second, divider) = area.split(pinned.axis(), pinned.ratio(), gap);
        let (own, tabs) = if pinned.is_first() {
            (first, second)
        } else {
            (second, first)
        };
        Some(PinnedRects {
            group: own,
            divider: DividerRect {
                split: pinned.split,
                axis: pinned.axis(),
                rect: divider,
                split_rect: area,
                draggable: true,
            },
            tabs,
        })
    }

    /// Pane and divider rectangles of tab `at` inside `area` ([`Tab::rects`]), the pinned
    /// pane at its edge. While zoomed, the tab's sibling panes collapse to thin strips of
    /// `strip` units; the pinned pane stays full-size.
    pub fn rects(&self, at: impl TabRef, area: Rect, gap: f32, strip: f32) -> Option<LayoutRects> {
        let tab = self.tab(at)?;
        let Some(pinned) = self.pinned_rects(area, gap) else {
            return Some(tab.rects(area, gap, strip));
        };
        let mut out = tab.rects(pinned.tabs, gap, strip);
        out.dividers.insert(0, pinned.divider);
        let group = self.pinned.as_ref()?;
        let inside = group.rects(pinned.group, gap);
        let at = if group.is_first() { 0 } else { out.panes.len() };
        out.panes.splice(at..at, inside.panes);
        let at = if group.is_first() {
            1
        } else {
            out.dividers.len()
        };
        out.dividers.splice(at..at, inside.dividers);
        Some(out)
    }

    /// Whether tab `at` has more than one pane, the pinned one included.
    pub fn is_split(&self, at: impl TabRef) -> bool {
        self.pinned.is_some() || self.tab(at).is_some_and(Tab::is_split)
    }

    /// Whether tab `at` has more than one pane on screen: split tabs show their other
    /// panes as thin strips even while zoomed.
    pub fn shows_panes_together(&self, at: impl TabRef) -> bool {
        self.is_split(at)
    }

    /// Take `pane` out of the layout to put it elsewhere ([`WindowLayout::insert_pane`]):
    /// as closing it, but its session lives on, and the zoom ends when it was zoomed alone.
    /// Returns whether it was there.
    pub fn take_pane(&mut self, pane: PaneId) -> bool {
        if !self.contains(pane) {
            return false;
        }
        if let Some(at) = self.tab_of(pane) {
            self.tab_at_mut(at).end_zoom_of(pane);
        }
        self.close_pane(pane);
        true
    }

    /// Put `pane` (from [`WindowLayout::take_pane`], here or in another window) on the
    /// `dir` side of `target`, sharing its space, and focus it.
    pub fn insert_pane(&mut self, pane: PaneId, target: PaneId, dir: Direction) -> bool {
        let Some(at) = self.tab_of(target) else {
            return false;
        };
        if !self.tab_at_mut(at).split(target, dir, pane) {
            return false;
        }
        self.show(at);
        true
    }

    /// Put all panes of `tab` (from [`WindowLayout::take_tab`], here or in another window) on
    /// the `dir` side of `target`, and show the tab of `target`.
    pub(crate) fn merge_tab(&mut self, tab: Tab, target: PaneId, dir: Direction) -> bool {
        let Some(at) = self.tab_of(target) else {
            return false;
        };
        if !self.tab_at_mut(at).merge(target, dir, tab) {
            return false;
        }
        self.show(at);
        true
    }

    /// Split in the tree that owns the target. A new pinned member takes the focus.
    pub fn split(&mut self, target: PaneId, dir: Direction, pane: PaneId) -> bool {
        if let Some(group) = &mut self.pinned
            && group.root.split(target, dir, Node::Pane(pane)).is_some()
        {
            group.selected = pane;
            group.focused = true;
            return true;
        }
        self.tab_of(target)
            .is_some_and(|at| self.tab_at_mut(at).split(target, dir, pane))
    }

    /// The neighbour in `dir` of the focused pane of tab `at` ([`Tab::neighbor`]).
    pub fn neighbor(&self, at: impl TabRef, dir: Direction) -> Option<PaneId> {
        let at = at.place(self);
        match self.with_pinned(at) {
            Some(view) => view.neighbor(dir),
            None => self.tab(at)?.neighbor(dir),
        }
    }

    /// Focus the neighbour in `dir` within tab `at`, if there is one.
    pub fn focus_direction(&mut self, at: impl TabRef, dir: Direction) -> bool {
        let at = at.place(self);
        match self.with_pinned(at) {
            Some(view) => view.neighbor(dir).is_some_and(|pane| self.focus(pane)),
            None => self
                .tab_mut(at)
                .is_some_and(|tab| tab.focus_direction(dir).is_some()),
        }
    }

    /// Focus the next (or previous) pane of tab `at` in visual order, wrapping around.
    /// Returns whether the focus moved.
    pub fn focus_next(&mut self, at: impl TabRef, forward: bool) -> bool {
        let at = at.place(self);
        match self.with_pinned(at) {
            Some(mut view) => {
                let before = view.focused();
                let next = view.focus_next(forward);
                next != before && self.focus(next)
            }
            None => self.tab_mut(at).is_some_and(|tab| {
                let before = tab.focused();
                tab.focus_next(forward) != before
            }),
        }
    }

    /// Move the divider nearest the focused pane of tab `at` in `dir` ([`Tab::resize`]);
    /// the pinned pane's divider when no split of the tab lies that way.
    pub fn resize(&mut self, at: impl TabRef, dir: Direction, amount: f32) -> bool {
        let at = at.place(self);
        let in_pinned =
            at == self.active_place() && self.pinned.as_ref().is_some_and(|p| p.focused);
        if !in_pinned && self.tab_mut(at).is_some_and(|tab| tab.resize(dir, amount)) {
            return true;
        }
        let delta = match dir {
            Direction::Left | Direction::Up => -amount,
            Direction::Right | Direction::Down => amount,
        };
        if in_pinned
            && self
                .pinned
                .as_mut()
                .is_some_and(|p| p.root.resize(p.selected, Axis::of(dir), delta).is_some())
        {
            return true;
        }
        self.pinned
            .as_mut()
            .filter(|p| p.axis() == Axis::of(dir))
            .is_some_and(|p| p.set_ratio(p.ratio() + delta))
    }

    pub fn has_split(&self, split: SplitId) -> bool {
        self.pinned
            .as_ref()
            .is_some_and(|p| p.split == split || p.root.has_split(split))
            || self.all_tabs().any(|tab| tab.has_split(split))
    }

    /// Set a split's ratio (a divider drag), the pinned pane's included.
    pub fn set_ratio(&mut self, split: SplitId, ratio: f32) -> bool {
        if let Some(p) = &mut self.pinned {
            if p.split == split {
                return p.set_ratio(ratio);
            }
            if p.root.set_ratio(split, ratio) {
                return true;
            }
        }
        self.spaces
            .iter_mut()
            .flat_map(|space| &mut space.tabs)
            .any(|tab| tab.set_ratio(split, ratio))
    }

    /// Equalize the internal dividers of the group or tab without moving the dock.
    pub fn equalize(&mut self, at: impl TabRef, target: PaneId) -> bool {
        if let Some(group) = self
            .pinned
            .as_mut()
            .filter(|p| p.is_split() && p.root.contains(target))
        {
            group.root.equalize();
            return true;
        }
        self.tab_mut(at).is_some_and(|tab| {
            tab.equalize();
            tab.is_split()
        })
    }

    /// Zoom or unzoom the focused pane of tab `at`. The pinned pane does not zoom.
    pub fn toggle_zoom(&mut self, at: impl TabRef) -> bool {
        let at = at.place(self);
        if at == self.active_place() && self.pinned.as_ref().is_some_and(|p| p.focused) {
            return false;
        }
        self.tab_mut(at).is_some_and(|tab| {
            tab.toggle_zoom();
            tab.is_split()
        })
    }

    /// Toggle zoom for a specific pane in tab `at`: zooming it if unzoomed (or zoomed on
    /// another pane), unzooming if already zoomed on `target`. The pinned pane does not zoom.
    pub fn toggle_zoom_pane(&mut self, at: impl TabRef, target: PaneId) -> bool {
        let at = at.place(self);
        if self.is_pinned(target) {
            return false;
        }
        let changed = self
            .tab_mut(at)
            .is_some_and(|tab| tab.toggle_zoom_pane(target));
        if changed && at == self.active_place() {
            self.focus_tabs();
        }
        changed
    }

    /// Zoom Pane Group on `target` in tab `at` ([`Tab::zoom_pane_group`]). The pinned pane
    /// does not zoom.
    pub fn zoom_pane_group(&mut self, at: impl TabRef, target: PaneId) -> bool {
        let at = at.place(self);
        if self.is_pinned(target) {
            return false;
        }
        let changed = self
            .tab_mut(at)
            .is_some_and(|tab| tab.zoom_pane_group(target));
        if changed && at == self.active_place() {
            self.focus_tabs();
        }
        changed
    }

    /// Whether pinning `pane` would leave the window without a tab: it is the only pane of
    /// the only tab and no other pane is pinned. [`WindowLayout::pin`] then needs a pane to
    /// take its place.
    pub fn pin_needs_pane(&self, pane: PaneId) -> bool {
        self.pinned.is_none()
            && self.tab_count() == 1
            && self
                .all_tabs()
                .all(|tab| !tab.is_split() && tab.contains(pane))
    }

    /// Show `pane` in every tab: take it out of its tab and dock it at the window edge it
    /// was nearest to, with its share of the tab (at most half the window). The focus stays
    /// on the pane that had it, `pane` or another; a tab left empty closes, or shows
    /// `replacement` when it was the only one ([`WindowLayout::pin_needs_pane`]). A group
    /// pinned before goes back into the tab.
    pub fn pin(&mut self, pane: PaneId, replacement: Option<PaneId>) -> bool {
        let Some(at) = self.tab_of(pane) else {
            return false;
        };
        if self.pin_needs_pane(pane) && replacement.is_none() {
            return false;
        }
        let focused = self.focused();
        let (edge, share) = self
            .tab_at(at)
            .placement(pane)
            .unwrap_or(Pinned::DEFAULT_PLACEMENT);
        if let Some(old) = self.pinned.take() {
            self.tab_at_mut(at).dock(&old);
        }
        let tab = self.tab_at_mut(at);
        tab.end_zoom_of(pane);
        match tab.close(pane) {
            Some(Closed::Pane { .. }) => {}
            Some(Closed::Tab) if self.tab_count() > 1 => {
                self.take_tab(at);
            }
            Some(Closed::Tab) => match replacement {
                Some(new) => self.tab_at_mut(at).set_root(Node::Pane(new)),
                None => return false,
            },
            None => return false,
        }
        self.pinned = Some(Pinned::new(
            pane,
            edge,
            share.min(Pinned::MAX_INITIAL_SHARE),
        ));
        self.focus(focused);
        true
    }

    /// Put the pinned group back into the tab on screen, at the edge it was docked at. The
    /// focus stays on the pane that had it. Returns the group's last focused member.
    pub fn unpin(&mut self) -> Option<PaneId> {
        if self.is_empty() {
            return None;
        }
        let focused = self.focused();
        let pinned = self.pinned.take()?;
        let at = self.active_place();
        self.tab_at_mut(at).dock(&pinned);
        self.focus(focused);
        Some(pinned.selected)
    }

    /// Restore a pinned pane (a saved window).
    pub fn set_pinned(&mut self, pinned: Pinned) {
        self.pinned = Some(pinned);
    }

    /// The place of tab `id`, in any space.
    pub fn tab_index(&self, id: TabId) -> Option<TabPlace> {
        self.spaces.iter().enumerate().find_map(|(space, s)| {
            let tab = s.tab_index(id)?;
            Some(TabPlace { space, tab })
        })
    }

    /// Open a tab with one pane at the end of the tab bar and select it.
    pub fn add_tab(&mut self, pane: PaneId) -> usize {
        self.insert_tab(self.tabs().len(), Tab::new(pane))
    }

    /// Close tab `at`; returns its panes so their sessions can be closed. `None` if there
    /// is no such tab. A space left without tabs closes. Closing the last tab leaves the
    /// layout empty ([`WindowLayout::is_empty`]): the window should close.
    pub fn close_tab(&mut self, at: impl TabRef) -> Option<Vec<PaneId>> {
        self.take_tab(at).map(|tab| tab.panes())
    }

    /// Remove tab `at` with its panes intact, to insert it elsewhere. A space left without
    /// tabs closes. When it was the last tab of the window, the pinned pane (if any)
    /// becomes the window's tab instead of closing with it.
    pub fn take_tab(&mut self, at: impl TabRef) -> Option<Tab> {
        self.take_tab_for_undo(at).map(|(tab, _)| tab)
    }

    /// Like [`WindowLayout::take_tab`], also returning dock metadata if taking the last tab
    /// promoted the pinned group into a regular tab.
    pub(crate) fn take_tab_for_undo(
        &mut self,
        at: impl TabRef,
    ) -> Option<(Tab, Option<PromotedPinned>)> {
        let at = at.place(self);
        self.tab(at)?;
        let tab = self.spaces[at.space].take(at.tab);
        let mut promoted = None;
        if !self.spaces[at.space].tabs.is_empty() {
            return Some((tab, promoted));
        }
        if self.spaces.len() > 1 {
            self.remove_space(at.space);
        } else if let Some(pinned) = self.pinned.take() {
            let promoted_tab = Tab::from_root(pinned.root, Some(pinned.selected), None);
            promoted = Some(PromotedPinned {
                tab: promoted_tab.id(),
                split: pinned.split,
                edge: pinned.edge,
                share: pinned.share,
            });
            self.spaces[at.space].tabs.push(promoted_tab);
        }
        Some((tab, promoted))
    }

    /// Where tab `at` is, for [`WindowLayout::restore_tab`].
    pub(crate) fn tab_home(&self, at: impl TabRef) -> Option<TabHome> {
        let at = at.place(self);
        self.tab(at)?;
        let space = &self.spaces[at.space];
        Some(TabHome {
            space: space.id,
            space_name: space.name.clone(),
            space_machine: space.machine.clone(),
            space_index: at.space,
            tab: at.tab,
        })
    }

    /// Put a tab taken with [`WindowLayout::take_tab_for_undo`] back into its space and on
    /// screen. A space that closed with its last tab comes back with its id, its name and
    /// its position.
    pub(crate) fn restore_tab(
        &mut self,
        home: TabHome,
        tab: Tab,
        promoted: Option<PromotedPinned>,
    ) -> TabPlace {
        let at = match self.space_index(home.space) {
            Some(space) => {
                let at = TabPlace {
                    space,
                    tab: home.tab,
                };
                TabPlace {
                    space,
                    tab: self.restore_tab_with_pinned(at, tab, promoted),
                }
            }
            None => {
                let mut space = Space::with_id(home.space, vec![tab], 0)
                    .expect("one tab")
                    .on_machine(home.space_machine);
                space.name = home.space_name;
                TabPlace {
                    space: self.insert_space(home.space_index, space),
                    tab: 0,
                }
            }
        };
        self.select_space(at.space);
        at
    }

    /// Re-insert a tab taken with [`WindowLayout::take_tab_for_undo`], demoting a promoted
    /// pinned group back to the dock if it is still the window's only tab.
    pub(crate) fn restore_tab_with_pinned(
        &mut self,
        at: impl TabRef,
        tab: Tab,
        promoted: Option<PromotedPinned>,
    ) -> usize {
        let at = at.place(self);
        // A window with one tab has one space.
        if let Some(meta) = promoted
            && self.pinned.is_none()
            && self.tab_count() == 1
            && self.spaces[0].tabs[0].id() == meta.tab
        {
            let dock_tab = self.spaces[0].tabs.remove(0);
            self.pinned = Some(Pinned {
                root: dock_tab.root,
                selected: dock_tab.focused,
                split: meta.split,
                edge: meta.edge,
                share: meta.share,
                focused: false,
            });
        }
        self.insert_tab(at, tab)
    }

    /// Close a pane inside the pinned dock, returning what was removed for Undo Close.
    pub(crate) fn close_pinned_pane_with_anchor(&mut self, pane: PaneId) -> Option<ClosedPinned> {
        let group = self.pinned.as_mut()?;
        if !group.root.contains(pane) {
            return None;
        }
        if let Some(anchor) = group.root.split_anchor(pane) {
            group.root.close(pane, &mut group.selected)?;
            Some(ClosedPinned::Split(anchor))
        } else {
            let dock = self.pinned.take()?;
            Some(ClosedPinned::WholeDock(dock))
        }
    }

    /// Restore a pinned pane closed with [`WindowLayout::close_pinned_pane_with_anchor`].
    /// Returns `false` if the dock state changed incompatibly (e.g. another dock was pinned).
    pub(crate) fn restore_pinned_pane(&mut self, pane: PaneId, closed: ClosedPinned) -> bool {
        match closed {
            ClosedPinned::WholeDock(mut dock) => {
                if self.pinned.is_some() {
                    return false;
                }
                dock.selected = pane;
                dock.focused = true;
                self.pinned = Some(dock);
                true
            }
            ClosedPinned::Split(anchor) => {
                let Some(group) = &mut self.pinned else {
                    return false;
                };
                group.root.restore_pane(pane, &anchor);
                group.selected = pane;
                group.focused = true;
                true
            }
        }
    }

    /// Insert a tab at `at` (clamped to the end of its space) and make it the active tab
    /// of its space. The active space stays the same. Returns the index of the tab in its
    /// space.
    pub fn insert_tab(&mut self, at: impl TabRef, tab: Tab) -> usize {
        let at = at.place(self);
        let space = at.space.min(self.spaces.len() - 1);
        let index = self.spaces[space].insert(at.tab, tab);
        if space == self.active_space {
            self.focus_tabs();
        }
        index
    }

    /// [`WindowLayout::insert_tab`] of a tab whose panes run on `machine`. When the space at
    /// `at` is of another machine, the tab goes to the end of the first space of its machine,
    /// or into a new one, and shows.
    pub(crate) fn insert_tab_of_machine(
        &mut self,
        at: TabPlace,
        machine: Option<String>,
        tab: Tab,
    ) {
        let space = at.space.min(self.spaces.len() - 1);
        if self.spaces[space].machine == machine {
            self.insert_tab(at, tab);
        } else if let Some(&space) = self.spaces_of_machine(machine.as_deref()).first() {
            let end = self.spaces[space].tabs.len();
            self.insert_tab(TabPlace { space, tab: end }, tab);
            self.select_space(space);
        } else {
            self.add_space_on(machine, tab);
        }
    }

    /// No tab is left: the window should close.
    pub fn is_empty(&self) -> bool {
        self.spaces.iter().all(|space| space.tabs.is_empty())
    }

    /// Close a pane; an emptied tab is removed. Returns the pane to focus next, if any is
    /// left in this window.
    pub fn close_pane(&mut self, pane: PaneId) -> Option<PaneId> {
        if let Some(group) = &mut self.pinned
            && let Some(closed) = group.root.close(pane, &mut group.selected)
        {
            if closed == Closed::Tab {
                self.pinned = None;
            }
            return (!self.is_empty()).then(|| self.focused());
        }
        let at = self.tab_of(pane)?;
        match self.tab_at_mut(at).close(pane)? {
            Closed::Pane { focus } => Some(focus),
            Closed::Tab => {
                self.close_tab(at);
                (!self.is_empty()).then(|| self.focused())
            }
        }
    }

    /// Make tab `at` the active tab of its space. The window shows it only when that space
    /// is the active one. A change of the tab on screen takes the focus out of the pinned
    /// pane.
    pub fn select_tab_in_space(&mut self, at: impl TabRef) -> bool {
        let at = at.place(self);
        if self.tab(at).is_none() {
            return false;
        }
        if at.tab != self.spaces[at.space].active {
            self.spaces[at.space].active = at.tab;
            if at.space == self.active_space {
                self.focus_tabs();
            }
        }
        true
    }

    /// Show tab `at`: select it and its space. Switching tabs takes the focus out of the
    /// pinned pane.
    pub fn select_tab(&mut self, at: impl TabRef) -> bool {
        let at = at.place(self);
        self.select_tab_in_space(at) && self.select_space(at.space)
    }

    /// `n` is 1-based; 0 selects the last tab (as the `select_tab` action does).
    pub fn select_tab_number(&mut self, n: u8) -> bool {
        let index = match n {
            0 => self.tabs().len().saturating_sub(1),
            n => usize::from(n) - 1,
        };
        self.select_tab(index)
    }

    /// Select the next (or previous) tab of the active space, wrapping around.
    pub fn cycle_tab(&mut self, forward: bool) {
        let len = self.tabs().len();
        if len > 0 {
            let active = self.active_index();
            let next = if forward {
                (active + 1) % len
            } else {
                (active + len - 1) % len
            };
            self.select_tab(next);
        }
    }

    /// Move tab `from` to position `index` of its space (clamped to the end) and select it.
    pub fn place_tab(&mut self, from: impl TabRef, index: usize) -> bool {
        let from = from.place(self);
        let Some(index) = self.reorder_tab(from, index) else {
            return false;
        };
        self.spaces[from.space].active = index;
        if from.space == self.active_space {
            self.focus_tabs();
        }
        true
    }

    /// Move within the manual order of its space while keeping the current tab and pane
    /// focused.
    pub(crate) fn reorder_tab(&mut self, from: impl TabRef, index: usize) -> Option<usize> {
        let from = from.place(self);
        self.spaces.get_mut(from.space)?.reorder(from.tab, index)
    }

    /// Move the active tab by `delta` places in its space, clamped to the ends.
    pub fn move_tab(&mut self, delta: isize) {
        let space = &mut self.spaces[self.active_space];
        let len = space.tabs.len();
        if len < 2 {
            return;
        }
        let target = space.active.saturating_add_signed(delta).min(len - 1);
        space.reorder(space.active, target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full() -> Rect {
        Rect::new(0.0, 0.0, 100.0, 50.0)
    }

    const STRIP: f32 = 10.0;

    fn pane_rects(tab: &Tab) -> Vec<(PaneId, Rect)> {
        tab.rects(full(), 0.0, STRIP)
            .panes
            .iter()
            .map(|p| (p.pane, p.rect))
            .collect()
    }

    fn split_ids(tab: &Tab) -> Vec<SplitId> {
        tab.rects(full(), 0.0, STRIP)
            .dividers
            .iter()
            .map(|d| d.split)
            .collect()
    }

    #[test]
    fn splits_and_lays_out() {
        let (a, b, c) = (PaneId::new(), PaneId::new(), PaneId::new());
        let mut tab = Tab::new(a);
        assert!(tab.split(a, Direction::Right, b));
        assert!(tab.split(b, Direction::Down, c));
        assert_eq!(tab.focused(), c);
        assert_eq!(tab.panes(), vec![a, b, c]);
        let rects = pane_rects(&tab);
        assert_eq!(rects[0], (a, Rect::new(0.0, 0.0, 50.0, 50.0)));
        assert_eq!(rects[1], (b, Rect::new(50.0, 0.0, 50.0, 25.0)));
        assert_eq!(rects[2], (c, Rect::new(50.0, 25.0, 50.0, 25.0)));
        // Splitting left puts the new pane first.
        let d = PaneId::new();
        tab.split(a, Direction::Left, d);
        assert_eq!(tab.panes(), vec![d, a, b, c]);
    }

    #[test]
    fn a_replaced_pane_keeps_its_place_and_focus() {
        let (a, b, c) = (PaneId::new(), PaneId::new(), PaneId::new());
        let mut tab = Tab::new(a);
        tab.split(a, Direction::Right, b);
        let before = pane_rects(&tab);

        assert!(tab.replace_pane(b, c));
        assert_eq!(tab.panes(), vec![a, c]);
        assert_eq!(tab.focused(), c);
        assert_eq!(pane_rects(&tab)[1].1, before[1].1);
        assert!(tab.replace_pane(a, b));
        assert_eq!(tab.focused(), c, "the focus stays where it was");
        assert!(!tab.replace_pane(a, b), "a is gone");
    }

    #[test]
    fn reports_dividers_for_drags() {
        let (a, b) = (PaneId::new(), PaneId::new());
        let mut tab = Tab::new(a);
        tab.split(a, Direction::Right, b);
        let rects = tab.rects(full(), 2.0, STRIP);
        assert_eq!(rects.panes[0].rect, Rect::new(0.0, 0.0, 49.0, 50.0));
        assert_eq!(rects.panes[1].rect, Rect::new(51.0, 0.0, 49.0, 50.0));
        let divider = rects.dividers[0];
        assert!(divider.draggable);
        assert_eq!(divider.rect, Rect::new(49.0, 0.0, 2.0, 50.0));
        // Dragging the divider to x = 25 puts it a quarter of the way across.
        let ratio = divider.ratio_at(25.0, 10.0);
        assert!((ratio - 24.0 / 98.0).abs() < 1e-5);
        assert!(tab.set_ratio(divider.split, ratio));
        assert!(tab.rects(full(), 2.0, STRIP).panes[0].rect.width < 25.0);
        // Drags past the edge are clamped.
        tab.set_ratio(divider.split, -3.0);
        assert!(tab.rects(full(), 0.0, STRIP).panes[0].rect.width >= 5.0 - 1e-4);
        assert!(!tab.set_ratio(SplitId::new(), 0.3));
    }

    #[test]
    fn snapshots_flatten_in_pre_order() {
        let (a, b, c) = (PaneId::new(), PaneId::new(), PaneId::new());
        let mut tab = Tab::new(a);
        tab.split(a, Direction::Right, b);
        tab.split(b, Direction::Down, c);
        let snapshot = tab.snapshot("t".into());
        assert_eq!(snapshot.focused, c);
        assert_eq!(snapshot.nodes.len(), 5);
        let LayoutNodeKind::Split {
            axis,
            first,
            second,
            ..
        } = snapshot.nodes[0].kind
        else {
            panic!("root is a split");
        };
        assert_eq!(axis, Axis::Horizontal);
        assert_eq!(snapshot.nodes[first as usize].kind, LayoutNodeKind::Pane(a));
        assert_eq!(snapshot.nodes[second as usize].parent, Some(0));
        let LayoutNodeKind::Split { first, second, .. } = snapshot.nodes[second as usize].kind
        else {
            panic!("second child is a split");
        };
        assert_eq!(snapshot.nodes[first as usize].kind, LayoutNodeKind::Pane(b));
        assert_eq!(
            snapshot.nodes[second as usize].kind,
            LayoutNodeKind::Pane(c)
        );
        assert_eq!(split_ids(&tab).len(), 2);
    }

    #[test]
    fn moves_focus_by_direction() {
        let (a, b, c) = (PaneId::new(), PaneId::new(), PaneId::new());
        let mut tab = Tab::new(a);
        tab.split(a, Direction::Right, b);
        tab.split(b, Direction::Down, c);
        assert_eq!(tab.neighbor(Direction::Right), None);
        assert_eq!(tab.focus_direction(Direction::Left), Some(a));
        assert_eq!(tab.focus_direction(Direction::Left), None);
        assert_eq!(tab.focus_direction(Direction::Right), Some(b));
        assert_eq!(tab.focus_direction(Direction::Down), Some(c));
        assert_eq!(tab.focus_direction(Direction::Up), Some(b));
        assert_eq!(tab.focus_next(true), c);
        assert_eq!(tab.focus_next(true), a);
        assert_eq!(tab.focus_next(false), c);
    }

    #[test]
    fn close_collapses_the_parent_split() {
        let (a, b, c) = (PaneId::new(), PaneId::new(), PaneId::new());
        let mut tab = Tab::new(a);
        tab.split(a, Direction::Right, b);
        tab.split(b, Direction::Down, c);
        let outer = split_ids(&tab)[0];
        assert_eq!(tab.close(b), Some(Closed::Pane { focus: c }));
        assert_eq!(tab.panes(), vec![a, c]);
        assert_eq!(split_ids(&tab), vec![outer], "the outer split keeps its id");
        assert_eq!(tab.close(c), Some(Closed::Pane { focus: a }));
        assert!(!tab.is_split());
        assert_eq!(tab.close(a), Some(Closed::Tab));
        assert_eq!(tab.close(PaneId::new()), None);
    }

    fn pane(pane: PaneId) -> Node {
        Node::Pane(pane)
    }

    fn split_node(axis: Axis, first: Node, second: Node) -> Node {
        Node::Split {
            id: SplitId::new(),
            axis,
            ratio: 0.5,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    fn beside(left: Node, right: Node) -> Node {
        split_node(Axis::Horizontal, left, right)
    }

    fn stacked(top: Node, bottom: Node) -> Node {
        split_node(Axis::Vertical, top, bottom)
    }

    fn tab_of(root: Node, focused: PaneId) -> Tab {
        Tab::from_root(root, Some(focused), None)
    }

    #[test]
    fn a_close_of_the_focused_pane_focuses_the_sibling_that_gets_the_space() {
        let [a, b, c] = std::array::from_fn(|_| PaneId::new());
        let [pa, pb, pc] = [a, b, c].map(pane);
        let focus_after = |root: &Node, closed| {
            let mut tab = tab_of(root.clone(), closed);
            tab.close(closed);
            tab.focused()
        };
        // The sibling is one pane.
        let root = beside(pa.clone(), stacked(pb.clone(), pc.clone()));
        assert_eq!(focus_after(&root, b), c);
        assert_eq!(focus_after(&root, c), b);
        let root = beside(pa.clone(), beside(pb.clone(), pc.clone()));
        assert_eq!(focus_after(&root, b), c);
        let root = beside(beside(pa.clone(), pb.clone()), pc.clone());
        assert_eq!(focus_after(&root, b), a);
        // The sibling is a split along the closed pane: the pane that touches it.
        assert_eq!(focus_after(&root, c), b);
    }

    #[test]
    fn a_close_next_to_a_split_focuses_the_pane_with_the_longest_shared_edge() {
        let [a, b, c] = std::array::from_fn(|_| PaneId::new());
        let [pa, pb, pc] = [a, b, c].map(pane);
        // Each layout, the closed pane, and the first and second pane of its sibling.
        let layouts = [
            (stacked(beside(pa.clone(), pb.clone()), pc.clone()), c, a, b),
            (beside(stacked(pa.clone(), pb.clone()), pc.clone()), c, a, b),
            (beside(pa.clone(), stacked(pb.clone(), pc.clone())), a, b, c),
            (stacked(pa.clone(), beside(pb.clone(), pc.clone())), a, b, c),
        ];
        for (root, closed, first, second) in layouts {
            for (ratio, expected) in [(0.5, first), (0.7, first), (0.3, second)] {
                let mut tab = tab_of(root.clone(), closed);
                let inner = split_ids(&tab)[1];
                tab.set_ratio(inner, ratio);
                assert_eq!(tab.close(closed), Some(Closed::Pane { focus: expected }));
            }
        }
    }

    #[test]
    fn a_close_focuses_the_first_of_the_panes_with_equal_edges() {
        // Thirds are not exact in binary: the difference must not select a pane.
        let [a, b, c, d] = std::array::from_fn(|_| PaneId::new());
        for (axis, inner) in [
            (Axis::Horizontal, Axis::Vertical),
            (Axis::Vertical, Axis::Horizontal),
        ] {
            let thirds = split_node(inner, pane(a), split_node(inner, pane(b), pane(c)));
            for root in [
                split_node(axis, pane(d), thirds.clone()),
                split_node(axis, thirds, pane(d)),
            ] {
                let mut tab = tab_of(root, d);
                tab.equalize();
                tab.close(d);
                assert_eq!(tab.focused(), a);
            }
        }
    }

    #[test]
    fn a_close_of_a_pane_without_the_focus_keeps_the_focus() {
        let [a, b, c] = std::array::from_fn(|_| PaneId::new());
        let mut tab = tab_of(beside(pane(a), stacked(pane(b), pane(c))), a);
        assert_eq!(tab.close(b), Some(Closed::Pane { focus: a }));
        assert_eq!(tab.focused(), a);
    }

    #[test]
    fn a_close_in_the_pinned_group_focuses_the_sibling() {
        // The group `a | (b / c)`, next to the tab of `d`.
        let [a, b, c, d] = std::array::from_fn(|_| PaneId::new());
        let mut layout = WindowLayout::new(a);
        assert!(layout.pin(a, Some(d)));
        assert!(layout.split(a, Direction::Right, b));
        assert!(layout.split(b, Direction::Down, c));
        assert!(layout.focus(b));
        assert_eq!(layout.close_pane(b), Some(c));
        assert_eq!(layout.pinned().unwrap().selected, c);
    }

    #[test]
    fn resizes_equalizes_and_zooms() {
        let (a, b, c) = (PaneId::new(), PaneId::new(), PaneId::new());
        let mut tab = Tab::new(a);
        tab.split(a, Direction::Right, b);
        tab.split(b, Direction::Right, c);
        // Focus is on c (second of the inner split): moving left moves the inner divider.
        assert!(tab.resize(Direction::Left, 0.1));
        assert!(!tab.resize(Direction::Up, 0.1), "no vertical split to move");
        tab.equalize();
        for (_, rect) in pane_rects(&tab) {
            assert!((rect.width - 100.0 / 3.0).abs() < 0.01);
        }
        tab.toggle_zoom();
        // Sibling panes stay visible as thin strips; dividers are non-draggable.
        let zoomed = tab.rects(full(), 0.0, STRIP);
        assert_eq!(
            zoomed.panes,
            vec![
                PaneRect {
                    pane: a,
                    rect: Rect::new(0.0, 0.0, 10.0, 50.0),
                    collapsed: Some(Axis::Horizontal),
                },
                PaneRect {
                    pane: b,
                    rect: Rect::new(10.0, 0.0, 10.0, 50.0),
                    collapsed: Some(Axis::Horizontal),
                },
                PaneRect {
                    pane: c,
                    rect: Rect::new(20.0, 0.0, 80.0, 50.0),
                    collapsed: None,
                },
            ]
        );
        assert!(zoomed.dividers.iter().all(|d| !d.draggable));
        // Focusing another pane while zoomed moves the zoom to it; toggling off restores sizes.
        tab.focus(a);
        assert!(tab.is_zoomed(), "focusing another pane moves the zoom");
        assert_eq!(tab.collapsed_axis(a), None);
        assert_eq!(tab.collapsed_axis(b), Some(Axis::Horizontal));
        assert_eq!(tab.collapsed_axis(c), Some(Axis::Horizontal));
        tab.toggle_zoom();
        assert!(!tab.is_zoomed());
        for (_, rect) in pane_rects(&tab) {
            assert!((rect.width - 100.0 / 3.0).abs() < 0.01);
        }
    }

    #[test]
    fn new_tabs_go_last_whichever_tab_is_active() {
        let (a, b, c) = (PaneId::new(), PaneId::new(), PaneId::new());
        let mut window = WindowLayout::new(a);
        window.add_tab(b);
        assert!(window.select_tab_number(1));
        assert_eq!(window.add_tab(c), 2);
        assert_eq!(window.active_index(), 2);
        assert_eq!(
            window.tabs().iter().map(Tab::focused).collect::<Vec<_>>(),
            [a, b, c]
        );
    }

    #[test]
    fn manages_tabs() {
        let (a, b, c) = (PaneId::new(), PaneId::new(), PaneId::new());
        let mut window = WindowLayout::new(a);
        assert_eq!(window.add_tab(b), 1);
        assert_eq!(window.add_tab(c), 2);
        assert!(window.select_tab_number(1));
        assert_eq!(window.active_tab().focused(), a);
        assert!(window.select_tab_number(0));
        assert_eq!(window.active_index(), 2);
        window.cycle_tab(true);
        assert_eq!(window.active_index(), 0);
        window.move_tab(5);
        assert_eq!(window.active_index(), 2);
        assert_eq!(window.tabs()[2].focused(), a);
        // Closing the only pane of the active tab removes the tab.
        assert_eq!(window.close_pane(a), Some(c));
        assert_eq!(window.tabs().len(), 2);
        assert_eq!(window.close_tab(0), Some(vec![b]));
        assert_eq!(window.close_pane(c), None);
        assert!(window.is_empty());
    }

    #[test]
    fn moves_tabs_between_layouts() {
        let (a, b, c) = (PaneId::new(), PaneId::new(), PaneId::new());
        let mut first = WindowLayout::new(a);
        first.add_tab(b);
        let moved = first.take_tab(1).unwrap();
        assert_eq!(first.active_index(), 0);
        let mut second = WindowLayout::new(c);
        assert_eq!(
            second.insert_tab(99, moved.clone()),
            1,
            "clamped to the end"
        );
        assert_eq!(second.active_tab().focused(), b);
        let fresh = WindowLayout::from_tab(moved);
        assert_eq!(fresh.tabs().len(), 1);
        assert!(first.take_tab(5).is_none());
    }

    /// One window: `a | b` in the first tab, `c` in the second (active).
    fn two_tabs() -> (WindowLayout, [PaneId; 3]) {
        let [a, b, c] = [PaneId::new(), PaneId::new(), PaneId::new()];
        let mut layout = WindowLayout::new(a);
        layout.active_tab_mut().split(a, Direction::Right, b);
        layout.add_tab(c);
        (layout, [a, b, c])
    }

    #[test]
    fn pinned_status_counts_for_each_tab_and_focus_survives_grouping() {
        use AttentionGroup::{Blocked, Done, Other};
        let (mut window, [_, pinned, last]) = two_tabs();
        window.pin(pinned, None);
        window.focus(pinned);
        let active = window.active_tab().id();
        let group = |pane| if pane == last { Done } else { Other };
        assert!(window.order_tabs(group));
        assert_eq!(window.active_index(), 0);
        assert_eq!(window.active_tab().id(), active);
        assert_eq!(window.focused(), pinned);
        assert!(!window.order_tabs(group));
        // A blocked pinned pane puts every tab in the same group.
        assert!(window.order_tabs(|p| if p == pinned { Blocked } else { group(p) }));
        assert_eq!(window.active_index(), 1);
        assert_eq!(window.focused(), pinned);
    }

    fn window_rects(layout: &WindowLayout, tab: usize) -> Vec<(PaneId, Rect)> {
        let rects = layout.rects(tab, full(), 0.0, STRIP).unwrap();
        rects.panes.iter().map(|p| (p.pane, p.rect)).collect()
    }

    #[test]
    fn a_pinned_pane_is_in_every_tab() {
        let (mut layout, [a, b, c]) = two_tabs();
        assert_eq!(layout.tabs()[0].placement(b), Some((Direction::Right, 0.5)));
        assert_eq!(layout.tabs()[1].placement(c), None);
        assert!(layout.pin(b, None));
        assert_eq!(layout.pinned().map(|p| p.selected), Some(b));
        assert_eq!(layout.tab_of(b), None);
        assert_eq!(layout.tab_showing(b), Some(1));
        assert_eq!(layout.panes(), vec![a, c, b]);
        // Docked where it was, in both tabs.
        let right = Rect::new(50.0, 0.0, 50.0, 50.0);
        let left = Rect::new(0.0, 0.0, 50.0, 50.0);
        assert_eq!(window_rects(&layout, 0), vec![(a, left), (b, right)]);
        assert_eq!(window_rects(&layout, 1), vec![(c, left), (b, right)]);
        for tab in 0..2 {
            let snapshot = layout.snapshot(tab, String::new()).unwrap();
            assert_eq!(snapshot.nodes.len(), 3, "the pinned split wraps the tab");
            assert!(matches!(snapshot.nodes[2].kind, LayoutNodeKind::Pane(p) if p == b));
        }

        // Its divider drags and resizes like any other.
        let divider = layout.rects(1, full(), 0.0, STRIP).unwrap().dividers[0];
        assert!(layout.has_split(divider.split));
        assert!(layout.set_ratio(divider.split, 0.8));
        assert_eq!(
            window_rects(&layout, 0)[1].1,
            Rect::new(80.0, 0.0, 20.0, 50.0)
        );
        assert!(layout.resize(1, Direction::Left, 0.1));
        assert!((layout.pinned().unwrap().share - 0.3).abs() < 1e-6);
        assert!(!layout.resize(1, Direction::Up, 0.1));

        // Unpinning puts it into the active tab, at the same edge; the focus stays.
        assert_eq!(layout.unpin(), Some(b));
        assert_eq!(layout.tabs()[1].panes(), vec![c, b]);
        assert_eq!(layout.focused(), c);
        assert!(layout.pinned().is_none());
    }

    #[test]
    fn focus_moves_in_and_out_of_the_pinned_pane() {
        let (mut layout, [a, b, c]) = two_tabs();
        assert!(layout.pin(b, None));
        assert_eq!(layout.focused(), c);
        assert_eq!(layout.neighbor(1, Direction::Right), Some(b));
        assert!(layout.focus_direction(1, Direction::Right));
        assert_eq!(layout.focused(), b);
        assert_eq!(layout.snapshot(1, String::new()).unwrap().focused, b);
        assert_eq!(layout.active_tab().focused(), c, "the tab keeps its own");
        assert!(!layout.toggle_zoom(1), "the pinned pane does not zoom");
        assert!(layout.focus_next(1, true));
        assert_eq!(layout.focused(), c);
        assert!(layout.focus(b));
        // Switching tabs leaves it; selecting the same tab again does not.
        assert!(layout.select_tab(1));
        assert_eq!(layout.focused(), b);
        assert!(layout.select_tab(0));
        assert_eq!(layout.focused(), a);
        // An inactive tab is navigated without it.
        assert_eq!(layout.neighbor(1, Direction::Right), None);
    }

    #[test]
    fn pinning_and_unpinning_keep_the_focus() {
        let [a, b, c] = std::array::from_fn(|_| PaneId::new());
        let mut layout = WindowLayout::new(a);
        layout.active_tab_mut().split(a, Direction::Right, b);
        // The focused pane is pinned: it keeps the focus, its tab remembers its own.
        assert!(layout.pin(b, None));
        assert_eq!(layout.focused(), b);
        assert_eq!(layout.snapshot(0, String::new()).unwrap().focused, b);
        assert_eq!(layout.active_tab().focused(), a);
        // Unpinned while the tab has the focus: the tab keeps it.
        assert!(layout.focus(a));
        assert_eq!(layout.unpin(), Some(b));
        assert_eq!(layout.focused(), a);
        // Another pane is pinned: the focus stays where it is.
        assert!(layout.pin(b, None));
        assert_eq!(layout.focused(), a);
        // Swapped: the old group's focused member keeps the focus back in the tab...
        layout.active_tab_mut().split(a, Direction::Down, c);
        assert!(layout.focus(b));
        assert!(layout.pin(c, None));
        assert_eq!(layout.focused(), b);
        assert_eq!(layout.pinned().map(Pinned::panes), Some(vec![c]));
        // ...and the focused pane swapped in keeps it as well.
        assert!(layout.pin(b, None));
        assert_eq!(layout.focused(), b);
        assert_eq!(layout.pinned().map(Pinned::panes), Some(vec![b]));
        // Unpinned while it has the focus: it keeps it in the tab.
        assert_eq!(layout.unpin(), Some(b));
        assert_eq!(layout.focused(), b);
        assert!(layout.pinned().is_none());
        // The only pane, pinned with a new shell taking its place, keeps it too.
        let (d, shell) = (PaneId::new(), PaneId::new());
        let mut alone = WindowLayout::new(d);
        assert!(alone.pin(d, Some(shell)));
        assert_eq!(alone.focused(), d);
        assert_eq!(alone.active_tab().panes(), vec![shell]);
    }

    #[test]
    fn panes_move_next_to_others() {
        let (mut layout, [a, b, c]) = two_tabs();
        // Into another tab, whose own tab closes when it was alone.
        assert!(layout.take_pane(c));
        assert_eq!(layout.tabs().len(), 1);
        assert!(layout.insert_pane(c, a, Direction::Up));
        assert_eq!(layout.tabs()[0].panes(), vec![c, a, b]);
        assert_eq!(layout.focused(), c);
        // A pinned pane dragged out is a pane of the tab again.
        assert!(layout.pin(b, None));
        assert!(layout.take_pane(b));
        assert!(layout.pinned().is_none());
        assert!(layout.insert_pane(b, c, Direction::Left));
        assert_eq!(layout.tabs()[0].panes(), vec![b, c, a]);
        assert!(!layout.insert_pane(PaneId::new(), PaneId::new(), Direction::Left));

        let rect = PaneRect {
            pane: a,
            rect: Rect::new(100.0, 0.0, 200.0, 100.0),
            collapsed: None,
        };
        assert_eq!(rect.drop_side(110.0, 50.0), Direction::Left);
        assert_eq!(rect.drop_side(290.0, 50.0), Direction::Right);
        assert_eq!(rect.drop_side(200.0, 5.0), Direction::Up);
        assert_eq!(rect.drop_side(200.0, 95.0), Direction::Down);
    }

    #[test]
    fn zoom_keeps_the_pinned_pane() {
        let [a, b, c] = [PaneId::new(), PaneId::new(), PaneId::new()];
        let mut layout = WindowLayout::new(a);
        layout.active_tab_mut().split(a, Direction::Right, b);
        layout.active_tab_mut().split(b, Direction::Down, c);
        assert_eq!(layout.tabs()[0].placement(c), Some((Direction::Down, 0.5)));
        assert_eq!(layout.tabs()[0].placement(a), Some((Direction::Left, 0.5)));
        assert!(layout.pin(a, None));
        assert!(layout.toggle_zoom(0));
        let rects = layout.rects(0, full(), 0.0, STRIP).unwrap();
        assert_eq!(
            rects.panes,
            vec![
                PaneRect {
                    pane: a,
                    rect: Rect::new(0.0, 0.0, 50.0, 50.0),
                    collapsed: None,
                },
                PaneRect {
                    pane: b,
                    rect: Rect::new(50.0, 0.0, 50.0, 10.0),
                    collapsed: Some(Axis::Vertical),
                },
                PaneRect {
                    pane: c,
                    rect: Rect::new(50.0, 10.0, 50.0, 40.0),
                    collapsed: None,
                },
            ]
        );
        // The pinned dock's divider stays draggable; the tab's internal zoomed divider does not.
        assert!(rects.dividers[0].draggable);
        assert!(!rects.dividers[1].draggable);
    }

    #[test]
    fn zoom_collapses_stacked_grid_and_crowded_layouts() {
        // 3 stacked panes: zooming the middle leaves top and bottom as thin horizontal bars.
        let [a, b, c] = std::array::from_fn(|_| PaneId::new());
        let mut tab = Tab::new(a);
        tab.split(a, Direction::Down, b);
        tab.split(b, Direction::Down, c);
        tab.focus(b);
        tab.toggle_zoom();
        let area = Rect::new(0.0, 0.0, 800.0, 600.0);
        let rects = tab.rects(area, 1.0, 25.0);
        assert_eq!(
            rects.panes,
            vec![
                PaneRect {
                    pane: a,
                    rect: Rect::new(0.0, 0.0, 800.0, 25.0),
                    collapsed: Some(Axis::Vertical),
                },
                PaneRect {
                    pane: b,
                    rect: Rect::new(0.0, 26.0, 800.0, 548.0),
                    collapsed: None,
                },
                PaneRect {
                    pane: c,
                    rect: Rect::new(0.0, 575.0, 800.0, 25.0),
                    collapsed: Some(Axis::Vertical),
                },
            ]
        );
        // Zooming the top collapses both lower panes evenly even if their saved ratio was skewed.
        tab.toggle_zoom();
        let inner = tab.rects(area, 1.0, 25.0).dividers[1].split;
        tab.set_ratio(inner, 0.85);
        tab.focus(a);
        tab.toggle_zoom();
        let top_zoom = tab.rects(area, 1.0, 25.0);
        assert_eq!(top_zoom.panes[0].rect.height, 548.0);
        assert_eq!(top_zoom.panes[1].rect.height, 25.0);
        assert_eq!(top_zoom.panes[2].rect.height, 25.0);

        // 2x2 grid: zooming top-left collapses bottom-left vertically and right column horizontally.
        let [tl, bl, tr, br] = std::array::from_fn(|_| PaneId::new());
        let mut grid = Tab::new(tl);
        grid.split(tl, Direction::Right, tr);
        grid.split(tl, Direction::Down, bl);
        grid.split(tr, Direction::Down, br);
        grid.focus(tl);
        grid.toggle_zoom();
        let g = grid.rects(Rect::new(0.0, 0.0, 800.0, 600.0), 1.0, 25.0);
        assert_eq!(
            g.panes,
            vec![
                PaneRect {
                    pane: tl,
                    rect: Rect::new(0.0, 0.0, 774.0, 574.0),
                    collapsed: None,
                },
                PaneRect {
                    pane: bl,
                    rect: Rect::new(0.0, 575.0, 774.0, 25.0),
                    collapsed: Some(Axis::Vertical),
                },
                PaneRect {
                    pane: tr,
                    rect: Rect::new(775.0, 0.0, 25.0, 299.5),
                    collapsed: Some(Axis::Horizontal),
                },
                PaneRect {
                    pane: br,
                    rect: Rect::new(775.0, 300.5, 25.0, 299.5),
                    collapsed: Some(Axis::Horizontal),
                },
            ]
        );

        // Many stacked panes in a small window: zoomed pane keeps at least 55% of height.
        let mut many = Tab::new(PaneId::new());
        let mut last = many.focused();
        for _ in 0..19 {
            let next = PaneId::new();
            many.split(last, Direction::Down, next);
            last = next;
        }
        many.toggle_zoom();
        let crowded = many.rects(Rect::new(0.0, 0.0, 400.0, 200.0), 1.0, 25.0);
        let zoomed_rect = crowded.panes.iter().find(|p| p.pane == last).unwrap();
        assert!(zoomed_rect.collapsed.is_none());
        assert!(
            zoomed_rect.rect.height >= 110.0 - 0.1,
            "zoomed pane height {} should be >= 55% of 200",
            zoomed_rect.rect.height
        );

        // Resizing or equalizing unzooms so the adjusted layout is shown.
        assert!(grid.resize(Direction::Right, 0.1));
        assert!(!grid.is_zoomed());
        grid.toggle_zoom();
        assert!(grid.is_zoomed());
        grid.equalize();
        assert!(!grid.is_zoomed());
    }

    /// The tab `(a | b) / c` with the focus in `a`, and the split of `(a | b)`.
    fn two_over_one() -> (Tab, [PaneId; 3], SplitId) {
        let [a, b, c] = std::array::from_fn(|_| PaneId::new());
        let mut tab = Tab::new(a);
        tab.split(a, Direction::Down, c);
        tab.split(a, Direction::Right, b);
        tab.focus(a);
        let group = split_ids(&tab)[1];
        (tab, [a, b, c], group)
    }

    #[test]
    fn a_split_zoom_root_keeps_its_layout_and_collapses_the_rest() {
        let (mut tab, [a, b, c], group) = two_over_one();
        tab.zoom = Some(ZoomRoot::Split(group));
        let area = Rect::new(0.0, 0.0, 800.0, 600.0);
        let rects = tab.rects(area, 1.0, 25.0);
        assert_eq!(
            rects.panes,
            vec![
                PaneRect {
                    pane: a,
                    rect: Rect::new(0.0, 0.0, 399.5, 574.0),
                    collapsed: None,
                },
                PaneRect {
                    pane: b,
                    rect: Rect::new(400.5, 0.0, 399.5, 574.0),
                    collapsed: None,
                },
                PaneRect {
                    pane: c,
                    rect: Rect::new(0.0, 575.0, 800.0, 25.0),
                    collapsed: Some(Axis::Vertical),
                },
            ]
        );
        // The divider inside the zoom root stays draggable; the one outside does not.
        let draggable: Vec<_> = rects
            .dividers
            .iter()
            .map(|d| (d.split, d.draggable))
            .collect();
        assert_eq!(draggable, vec![(split_ids(&tab)[0], false), (group, true)]);
        assert_eq!(tab.collapsed_axis(a), None);
        assert_eq!(tab.collapsed_axis(b), None);
        assert_eq!(tab.collapsed_axis(c), Some(Axis::Vertical));

        // Without strips, only the zoom root shows, with its own layout.
        let alone = tab.rects(area, 1.0, 0.0);
        let shown: Vec<_> = alone.panes.iter().map(|p| (p.pane, p.rect)).collect();
        assert_eq!(
            shown,
            vec![
                (a, Rect::new(0.0, 0.0, 399.5, 600.0)),
                (b, Rect::new(400.5, 0.0, 399.5, 600.0)),
            ]
        );
        assert_eq!(alone.dividers.len(), 1);
        assert!(alone.dividers[0].draggable);
    }

    /// The panes that the zoom of `tab` shows in full size.
    fn zoomed_panes(tab: &Tab) -> Vec<PaneId> {
        tab.panes()
            .into_iter()
            .filter(|&pane| tab.collapsed_axis(pane).is_none())
            .collect()
    }

    #[test]
    fn a_split_in_the_zoom_root_keeps_the_zoom() {
        let (mut tab, [a, b, c], _) = two_over_one();
        tab.toggle_zoom();
        let new = PaneId::new();
        assert!(tab.split(a, Direction::Right, new));
        assert_eq!(tab.focused(), new);
        let Some(ZoomRoot::Split(split)) = tab.zoom_root() else {
            panic!("the new split is the zoom root: {:?}", tab.zoom_root());
        };
        assert_eq!(zoomed_panes(&tab), vec![a, new]);
        assert_eq!(tab.collapsed_axis(b), Some(Axis::Horizontal));
        assert_eq!(tab.collapsed_axis(c), Some(Axis::Vertical));

        // A split inside a split zoom root keeps that zoom root.
        let below = PaneId::new();
        assert!(tab.split(new, Direction::Down, below));
        assert_eq!(tab.zoom_root(), Some(ZoomRoot::Split(split)));
        assert_eq!(zoomed_panes(&tab), vec![a, new, below]);

        // A split of a hidden pane shows all panes again.
        assert!(tab.split(c, Direction::Right, PaneId::new()));
        assert!(!tab.is_zoomed());
    }

    #[test]
    fn the_focus_keeps_a_zoom_root_that_holds_it() {
        let (mut tab, [a, b, c], group) = two_over_one();
        tab.zoom = Some(ZoomRoot::Split(group));
        assert!(tab.focus(b));
        assert_eq!(tab.zoom_root(), Some(ZoomRoot::Split(group)));
        assert_eq!(tab.focus_direction(Direction::Left), Some(a));
        assert_eq!(tab.zoom_root(), Some(ZoomRoot::Split(group)));
        // Out of the zoom root (a key, or a click on a strip): the pane is the zoom root.
        assert_eq!(tab.focus_direction(Direction::Down), Some(c));
        assert_eq!(tab.zoom_root(), Some(ZoomRoot::Pane(c)));
    }

    #[test]
    fn zoom_pane_narrows_a_split_zoom_root_then_shows_all_panes() {
        let (mut tab, [a, b, _], group) = two_over_one();
        tab.zoom = Some(ZoomRoot::Split(group));
        assert!(tab.toggle_zoom_pane(a));
        assert_eq!(tab.zoom_root(), Some(ZoomRoot::Pane(a)));
        assert!(tab.toggle_zoom_pane(a));
        assert_eq!(tab.zoom_root(), None);

        // A double-click on the title bar of another pane of the zoom root zooms that pane.
        tab.zoom = Some(ZoomRoot::Split(group));
        assert!(tab.toggle_zoom_pane(b));
        assert_eq!(tab.zoom_root(), Some(ZoomRoot::Pane(b)));
        assert_eq!(tab.focused(), b);
    }

    #[test]
    fn a_close_keeps_the_zoom_on_what_is_left_of_the_zoom_root() {
        // A pane outside the zoom root.
        let (mut tab, [a, _, c], group) = two_over_one();
        let d = PaneId::new();
        tab.split(c, Direction::Right, d);
        tab.focus(a);
        tab.zoom = Some(ZoomRoot::Split(group));
        tab.close(d);
        assert_eq!(tab.zoom_root(), Some(ZoomRoot::Split(group)));
        assert_eq!(tab.focused(), a);
        // When the zoom root is all that is left, all panes show.
        tab.close(c);
        assert_eq!(tab.zoom_root(), None);

        // A pane in the zoom root: what is left of the zoom root stays zoomed.
        let (mut tab, [a, b, c], group) = two_over_one();
        tab.zoom = Some(ZoomRoot::Split(group));
        let inner = PaneId::new();
        tab.split(b, Direction::Down, inner);
        tab.close(a);
        let Some(ZoomRoot::Split(split)) = tab.zoom_root() else {
            panic!("the split of b and inner is the zoom root");
        };
        assert_ne!(split, group);
        assert_eq!(zoomed_panes(&tab), vec![b, inner]);
        assert_eq!(tab.focused(), inner);
        tab.close(inner);
        assert_eq!(tab.zoom_root(), Some(ZoomRoot::Pane(b)));
        assert_eq!(tab.focused(), b);
        assert_eq!(tab.collapsed_axis(c), Some(Axis::Vertical));

        // The focus stays in the zoom root: `c / (a | b)`, close a.
        let [a, b, c] = std::array::from_fn(|_| PaneId::new());
        let mut tab = Tab::new(c);
        tab.split(c, Direction::Down, a);
        tab.split(a, Direction::Right, b);
        tab.focus(a);
        tab.zoom = Some(ZoomRoot::Split(split_ids(&tab)[1]));
        tab.close(a);
        assert_eq!(tab.zoom_root(), Some(ZoomRoot::Pane(b)));
        assert_eq!(tab.focused(), b);
    }

    #[test]
    fn a_close_of_the_pane_zoomed_alone_zooms_the_pane_that_gets_the_focus() {
        // `a | (b / c)`, b zoomed.
        let [a, b, c] = std::array::from_fn(|_| PaneId::new());
        let mut tab = tab_of(beside(pane(a), stacked(pane(b), pane(c))), b);
        tab.toggle_zoom();
        assert_eq!(tab.close(b), Some(Closed::Pane { focus: c }));
        assert_eq!(tab.zoom_root(), Some(ZoomRoot::Pane(c)));
        assert_eq!(tab.collapsed_axis(a), Some(Axis::Horizontal));

        // One pane is left: the zoom ends.
        assert_eq!(tab.close(c), Some(Closed::Pane { focus: a }));
        assert!(!tab.is_zoomed());
    }

    #[test]
    fn a_zoomed_pane_that_moves_away_ends_the_zoom() {
        let zoomed_b = || {
            let [a, b, c] = std::array::from_fn(|_| PaneId::new());
            let mut layout = WindowLayout::new(a);
            *layout.active_tab_mut() = tab_of(beside(pane(a), stacked(pane(b), pane(c))), b);
            layout.active_tab_mut().toggle_zoom();
            (layout, [a, b, c])
        };

        // In the same tab.
        let (mut layout, [a, b, _]) = zoomed_b();
        assert!(layout.take_pane(b));
        assert!(layout.insert_pane(b, a, Direction::Left));
        assert!(!layout.active_tab().is_zoomed());
        assert_eq!(layout.focused(), b);

        // To another tab.
        let (mut layout, [_, b, c]) = zoomed_b();
        let d = PaneId::new();
        layout.add_tab(d);
        assert!(layout.take_pane(b));
        assert!(layout.insert_pane(b, d, Direction::Right));
        assert!(!layout.tabs()[0].is_zoomed());
        assert_eq!(layout.tabs()[0].focused(), c);

        // Into every tab.
        let (mut layout, [_, b, _]) = zoomed_b();
        assert!(layout.pin(b, None));
        assert!(!layout.active_tab().is_zoomed());
        assert_eq!(layout.focused(), b);

        // A move of a hidden pane keeps the zoom.
        let (mut layout, [a, b, _]) = zoomed_b();
        assert!(layout.take_pane(a));
        assert_eq!(layout.active_tab().zoom_root(), Some(ZoomRoot::Pane(b)));
    }

    #[test]
    fn a_resize_in_the_zoom_root_keeps_the_zoom() {
        let (mut tab, [a, ..], group) = two_over_one();
        tab.zoom = Some(ZoomRoot::Split(group));
        // A divider drag and a resize key in the zoom root.
        assert!(tab.set_ratio(group, 0.3));
        assert!(tab.resize(Direction::Right, 0.1));
        assert_eq!(tab.zoom_root(), Some(ZoomRoot::Split(group)));
        // A resize of a split outside the zoom root shows all panes.
        assert!(tab.resize(Direction::Down, 0.1));
        assert!(!tab.is_zoomed());
        assert_eq!(tab.focused(), a);
    }

    #[test]
    fn zoom_pane_group_widens_the_zoom_root_to_its_parent_split() {
        // `((a | b) / c) | d`, the focus in a.
        let [a, b, c, d] = std::array::from_fn(|_| PaneId::new());
        let mut tab = Tab::new(a);
        tab.split(a, Direction::Right, d);
        tab.split(a, Direction::Down, c);
        tab.split(a, Direction::Right, b);
        tab.focus(a);
        let [_, column, group] = split_ids(&tab)[..] else {
            panic!("three splits");
        };

        // From no zoom: the parent split of the pane.
        assert!(tab.zoom_pane_group(a));
        assert_eq!(tab.zoom_root(), Some(ZoomRoot::Split(group)));
        assert_eq!(zoomed_panes(&tab), vec![a, b]);
        // From a split: its parent split.
        assert!(tab.zoom_pane_group(a));
        assert_eq!(tab.zoom_root(), Some(ZoomRoot::Split(column)));
        assert_eq!(zoomed_panes(&tab), vec![a, b, c]);
        // The parent is the root of the tab: all panes show.
        assert!(tab.zoom_pane_group(a));
        assert_eq!(tab.zoom_root(), None);

        // From a pane zoom.
        tab.toggle_zoom_pane(b);
        assert!(tab.zoom_pane_group(b));
        assert_eq!(tab.zoom_root(), Some(ZoomRoot::Split(group)));
        assert_eq!(tab.focused(), b);

        // A pane outside the zoom root starts from that pane.
        assert!(tab.zoom_pane_group(c));
        assert_eq!(tab.zoom_root(), Some(ZoomRoot::Split(column)));
        assert_eq!(tab.focused(), c);

        // A tab with one pane has no group.
        let mut lone = Tab::new(PaneId::new());
        assert!(!lone.zoom_pane_group(lone.focused()));
        assert!(!lone.is_zoomed());
    }

    #[test]
    fn the_zoom_root_is_a_number_of_split_levels_above_the_focused_pane() {
        let (mut tab, [a, b, _], group) = two_over_one();
        let snapshot = tab.snapshot(String::new());
        assert_eq!((snapshot.zoomed_pane, snapshot.zoomed_split), (None, None));
        assert_eq!(tab.zoom_levels(), None);

        tab.toggle_zoom_pane(b);
        assert_eq!(tab.zoom_levels(), Some(0));
        let snapshot = tab.snapshot(String::new());
        assert_eq!(
            (snapshot.zoomed_pane, snapshot.zoomed_split),
            (Some(b), None)
        );
        let again = Tab::from_root(tab.root.clone(), Some(b), Some(0));
        assert_eq!(again.zoom_root(), Some(ZoomRoot::Pane(b)));

        tab.zoom_pane_group(a);
        assert_eq!(tab.zoom_levels(), Some(1));
        let snapshot = tab.snapshot(String::new());
        assert_eq!(
            (snapshot.zoomed_pane, snapshot.zoomed_split),
            (Some(a), Some(group))
        );
        let again = Tab::from_root(tab.root.clone(), Some(a), Some(1));
        assert_eq!(again.zoom_root(), Some(ZoomRoot::Split(group)));
        // A level count that reaches the root of the tab shows all panes; one beyond it
        // zooms the focused pane.
        assert_eq!(
            Tab::from_root(tab.root.clone(), Some(a), Some(2)).zoom_root(),
            None
        );
        assert_eq!(
            Tab::from_root(tab.root.clone(), Some(a), Some(3)).zoom_root(),
            Some(ZoomRoot::Pane(a))
        );
    }

    #[test]
    fn a_close_gives_the_focus_that_the_zoom_keeps() {
        // `c / (a | b)`, the zoom root `(a | b)`, close a.
        let [a, b, c] = std::array::from_fn(|_| PaneId::new());
        let mut tab = Tab::new(c);
        tab.split(c, Direction::Down, a);
        tab.split(a, Direction::Right, b);
        tab.focus(a);
        tab.zoom_pane_group(a);
        assert_eq!(tab.close(a), Some(Closed::Pane { focus: b }));
        assert_eq!(tab.focused(), b);
    }

    #[test]
    fn undo_close_gives_back_the_zoom_from_before_the_close() {
        // A pane of a zoomed group: the group is the zoom root again.
        let (mut tab, [a, b, _], group) = two_over_one();
        tab.zoom_pane_group(a);
        let (_, anchor, zoom) = tab.close_with_anchor(b).unwrap();
        assert_eq!(tab.zoom_root(), Some(ZoomRoot::Pane(a)));
        tab.restore_pane(b, &anchor.unwrap(), zoom);
        assert_eq!(tab.zoom_root(), Some(ZoomRoot::Split(group)));
        assert_eq!(tab.focused(), b);

        // A hidden pane: it comes back as a strip, and the zoom and the focus stay.
        let (mut tab, [a, _, c], _) = two_over_one();
        tab.toggle_zoom_pane(a);
        let (_, anchor, zoom) = tab.close_with_anchor(c).unwrap();
        tab.restore_pane(c, &anchor.unwrap(), zoom);
        assert_eq!(tab.zoom_root(), Some(ZoomRoot::Pane(a)));
        assert_eq!(tab.focused(), a);
        assert_eq!(tab.collapsed_axis(c), Some(Axis::Vertical));

        // The pane zoomed alone: it is zoomed again.
        let (mut tab, [a, b, _], _) = two_over_one();
        tab.toggle_zoom_pane(a);
        let (_, anchor, zoom) = tab.close_with_anchor(a).unwrap();
        assert_eq!(tab.zoom_root(), Some(ZoomRoot::Pane(b)));
        tab.restore_pane(a, &anchor.unwrap(), zoom);
        assert_eq!(tab.zoom_root(), Some(ZoomRoot::Pane(a)));
        assert_eq!(tab.focused(), a);
    }

    #[test]
    fn zoom_pane_group_tells_whether_the_zoom_changed() {
        let [a, b] = std::array::from_fn(|_| PaneId::new());
        let mut tab = Tab::new(a);
        tab.split(a, Direction::Right, b);
        assert!(!tab.zoom_pane_group(b), "the group of b is the tab");
        assert!(tab.zoom_pane_group(a), "the focus moves to a");
        assert!(!tab.zoom_pane_group(a));
        tab.toggle_zoom_pane(a);
        assert!(tab.zoom_pane_group(a), "the zoom of a ends");
        assert!(!tab.is_zoomed());
    }

    #[test]
    fn the_pinned_pane_has_no_pane_group_zoom() {
        let [a, b, c] = std::array::from_fn(|_| PaneId::new());
        let mut layout = WindowLayout::new(a);
        layout.active_tab_mut().split(a, Direction::Right, b);
        layout.active_tab_mut().split(b, Direction::Down, c);
        assert!(layout.pin(c, None));
        assert!(!layout.zoom_pane_group(0, c));
        assert!(layout.zoom_pane_group(0, a));
        assert_eq!(layout.active_tab().zoom_root(), None, "(a | b) is the tab");
    }

    #[test]
    fn keys_resize_and_equalize_inside_a_pinned_group() {
        let [a, b, c] = std::array::from_fn(|_| PaneId::new());
        let mut layout = WindowLayout::new(a);
        layout.active_tab_mut().split(a, Direction::Down, b);
        assert!(layout.pin(b, None));
        assert!(layout.split(b, Direction::Right, c));
        assert_eq!(layout.focused(), c);
        let inner = |layout: &WindowLayout| match layout.pinned().unwrap().root {
            Node::Split { ratio, .. } => ratio,
            Node::Pane(_) => panic!("a split group"),
        };
        let share = layout.pinned().unwrap().share;
        // Along the group's own split: its divider moves, the dock stays.
        assert!(layout.resize(0, Direction::Left, 0.1));
        assert!((inner(&layout) - 0.4).abs() < 1e-6);
        assert_eq!(layout.pinned().unwrap().share, share);
        // Across it: no split of the group lies that way, the dock's divider moves.
        assert!(layout.resize(0, Direction::Up, 0.1));
        assert_ne!(layout.pinned().unwrap().share, share);
        let share = layout.pinned().unwrap().share;
        // Equalizing from a member evens the group, not the dock.
        assert!(layout.equalize(0, c));
        assert!((inner(&layout) - 0.5).abs() < 1e-6);
        assert_eq!(layout.pinned().unwrap().share, share);
        // From the tab's only pane there is nothing to equalize.
        assert!(!layout.equalize(0, a));
    }

    #[test]
    fn a_pinned_group_survives_swapping_closing_and_losing_the_last_tab() {
        let [a, b, c, d] = std::array::from_fn(|_| PaneId::new());
        let mut layout = WindowLayout::new(a);
        layout.active_tab_mut().split(a, Direction::Down, b);
        assert!(layout.pin(b, None));
        assert!(layout.split(b, Direction::Left, c));
        let group = layout.pinned().unwrap().root.clone();
        let mut swapped = layout.clone();
        assert!(swapped.pin(a, None));
        assert_eq!(swapped.active_tab().root(), &group);
        assert_eq!(swapped.pinned().unwrap().panes(), [a]);
        let mut last = layout.clone();
        assert_eq!(last.close_tab(0), Some(vec![a]));
        assert_eq!(last.active_tab().root(), &group);
        assert_eq!(last.focused(), c);
        assert!(last.pinned().is_none());
        assert!(layout.split(c, Direction::Up, d));
        assert_eq!(layout.close_pane(c), Some(d));
        assert_eq!(layout.pinned().unwrap().panes(), [d, b]);
        assert_eq!(layout.close_pane(d), Some(b));
        assert_eq!(layout.close_pane(b), Some(a));
        assert!(layout.pinned().is_none());
    }

    #[test]
    fn pinning_swaps_and_never_leaves_a_window_empty() {
        let (mut layout, [a, b, c]) = two_tabs();
        // The only pane of a tab: the tab closes, the pane docks at the default edge.
        assert!(layout.pin(c, None));
        assert_eq!(layout.tabs().len(), 1);
        assert_eq!(layout.pinned().unwrap().edge, Direction::Down);
        // Pinning another pane puts the first back into the tab.
        assert!(layout.pin(a, None));
        assert_eq!(layout.pinned().map(|p| p.selected), Some(a));
        assert_eq!(layout.tabs()[0].panes(), vec![b, c]);
        assert!(!layout.pin(a, None), "already pinned");

        // The only pane of the only tab needs a pane to take its place.
        let [d, e] = [PaneId::new(), PaneId::new()];
        let mut lone = WindowLayout::new(d);
        assert!(lone.pin_needs_pane(d));
        assert!(!lone.pin(d, None));
        assert!(lone.pin(d, Some(e)));
        assert_eq!(lone.panes(), vec![e, d]);
        assert_eq!(lone.focused(), d, "the pinned pane keeps the focus");

        // Closing the last tab leaves the pinned pane as the window's tab.
        assert_eq!(lone.close_pane(e), Some(d));
        assert!(lone.pinned().is_none());
        assert_eq!(lone.tabs().len(), 1);
        assert_eq!(lone.panes(), vec![d]);
        // Closing the pinned pane just closes it.
        assert_eq!(layout.close_pane(a), Some(layout.active_tab().focused()));
        assert!(layout.pinned().is_none());
    }

    #[test]
    fn split_anchor_restores_nested_splits_and_ratios() {
        let [a, b, c] = [PaneId::new(), PaneId::new(), PaneId::new()];
        let mut tab = Tab::new(a);
        assert!(tab.split(a, Direction::Right, c));
        assert!(tab.split(a, Direction::Down, b));
        // Root: Split(H, Split(V, A, B), C). Adjust ratios so we verify exact restoration.
        let root_split = match tab.root() {
            Node::Split { id, .. } => *id,
            _ => panic!("expected split"),
        };
        assert!(tab.set_ratio(root_split, 0.35));
        let original = tab.root().clone();

        // Close C, then close B, leaving only A.
        let (Closed::Pane { .. }, Some(anchor_c), None) = tab.close_with_anchor(c).unwrap() else {
            panic!("expected split pane close for c");
        };
        let (Closed::Pane { .. }, Some(anchor_b), None) = tab.close_with_anchor(b).unwrap() else {
            panic!("expected split pane close for b");
        };
        assert_eq!(tab.panes(), vec![a]);

        // Undo in LIFO order: B then C restores the exact original tree!
        tab.restore_pane(b, &anchor_b, None);
        tab.restore_pane(c, &anchor_c, None);
        assert_eq!(tab.root(), &original);
        assert_eq!(tab.focused(), c);

        // Also works if B was gone before C is undone (C falls back to surviving sibling A).
        let (_, anchor_c2, _) = tab.close_with_anchor(c).unwrap();
        let anchor_c2 = anchor_c2.unwrap();
        tab.close(b).unwrap();
        assert_eq!(tab.panes(), vec![a]);
        tab.restore_pane(c, &anchor_c2, None);
        assert_eq!(tab.panes(), vec![a, c]);
        assert_eq!(tab.focused(), c);
    }

    /// Two spaces: `a` and `b` in two tabs of the first (on screen, `b` selected), `c` in
    /// the second.
    fn two_spaces() -> (WindowLayout, [PaneId; 3]) {
        let [a, b, c] = [PaneId::new(), PaneId::new(), PaneId::new()];
        let first = Space::from_tabs(vec![Tab::new(a), Tab::new(b)], 1).unwrap();
        let second = Space::new(Tab::new(c));
        let layout = WindowLayout::from_spaces(vec![first, second], 0).unwrap();
        (layout, [a, b, c])
    }

    fn place(space: usize, tab: usize) -> TabPlace {
        TabPlace { space, tab }
    }

    #[test]
    fn a_window_starts_with_one_space() {
        let a = PaneId::new();
        let mut layout = WindowLayout::new(a);
        assert_eq!(layout.spaces().len(), 1);
        assert_eq!(layout.active_space_index(), 0);
        assert_eq!(layout.active_space().name, None);
        layout.add_tab(PaneId::new());
        assert_eq!(layout.spaces()[0].tabs().len(), 2);
        assert_eq!(layout.tab_count(), 2);
        assert_ne!(
            layout.spaces()[0].id(),
            WindowLayout::new(a).spaces()[0].id(),
            "a space id is unique in the app"
        );
    }

    #[test]
    fn the_window_shows_the_tabs_of_the_active_space() {
        let (mut layout, [a, b, c]) = two_spaces();
        assert_eq!(layout.tabs().len(), 2);
        assert_eq!(layout.active_index(), 1);
        assert_eq!(layout.focused(), b);
        assert_eq!(layout.tab_count(), 3);
        assert_eq!(
            layout.all_tabs().map(Tab::focused).collect::<Vec<_>>(),
            [a, b, c]
        );

        assert!(layout.select_space(1));
        assert_eq!(layout.tabs().len(), 1);
        assert_eq!(layout.active_index(), 0);
        assert_eq!(layout.focused(), c);
        assert!(!layout.select_space(2));
        assert_eq!(layout.active_space_index(), 1);
    }

    #[test]
    fn finding_a_pane_or_a_tab_searches_all_spaces() {
        let (mut layout, [a, b, c]) = two_spaces();
        let hidden = layout.spaces()[1].tabs()[0].id();
        assert!(layout.contains(c));
        assert_eq!(layout.panes(), [a, b, c]);
        assert_eq!(layout.tab_of(c), Some(place(1, 0)));
        assert_eq!(layout.tab_index(hidden), Some(place(1, 0)));
        assert_eq!(layout.space_of(c), Some(1));
        assert_eq!(layout.tab(place(1, 0)).map(Tab::id), Some(hidden));
        assert_eq!(layout.place_showing(c), Some(place(1, 0)));
        // An index is for the tabs on screen.
        assert_eq!(layout.tab_showing(c), None);
        assert_eq!(layout.tab_showing(a), Some(0));

        // Focus selects the space and the tab.
        assert!(layout.focus(c));
        assert_eq!(layout.active_space_index(), 1);
        assert_eq!(layout.focused(), c);
        assert!(layout.focus(a));
        assert_eq!(layout.active_space_index(), 0);
        assert_eq!(layout.active_index(), 0);
    }

    #[test]
    fn tab_indexes_are_for_the_active_space() {
        let (mut layout, [a, b, c]) = two_spaces();
        let d = PaneId::new();
        assert_eq!(layout.add_tab(d), 2);
        assert_eq!(layout.spaces()[1].tabs().len(), 1);
        assert!(layout.select_tab_number(1));
        assert_eq!(layout.focused(), a);
        layout.cycle_tab(false);
        assert_eq!(layout.focused(), d);
        layout.move_tab(-5);
        assert_eq!(layout.tabs()[0].focused(), d);
        assert_eq!(layout.close_tab(0), Some(vec![d]));
        assert_eq!(layout.snapshot(1, String::new()).unwrap().focused, b);
        assert!(layout.rects(2, full(), 0.0, STRIP).is_none());
        assert!(!layout.select_tab(2));
        assert_eq!(layout.spaces()[1].panes(), [c]);
        assert_eq!(layout.active_space_index(), 0);
    }

    #[test]
    fn a_place_names_a_tab_of_a_space_that_does_not_show() {
        let (mut layout, [_, b, c]) = two_spaces();
        let d = PaneId::new();
        assert!(layout.split(c, Direction::Right, d));
        assert_eq!(
            layout.snapshot(place(1, 0), String::new()).unwrap().focused,
            d
        );
        assert_eq!(
            layout
                .rects(place(1, 0), full(), 0.0, STRIP)
                .unwrap()
                .panes
                .len(),
            2
        );
        assert!(layout.is_split(place(1, 0)));
        assert!(layout.focus_next(place(1, 0), true));
        assert!(layout.toggle_zoom(place(1, 0)));
        assert!(layout.tab(place(1, 0)).unwrap().is_zoomed());
        assert_eq!(layout.focused(), b, "the tab on screen keeps the focus");

        // A new tab in that space becomes its active tab; the window shows what it showed.
        let e = PaneId::new();
        assert_eq!(layout.insert_tab(place(1, 9), Tab::new(e)), 1);
        assert_eq!(layout.spaces()[1].active_index(), 1);
        assert_eq!(layout.active_space_index(), 0);
        assert!(layout.select_tab_in_space(place(1, 0)));
        assert_eq!(layout.spaces()[1].active_index(), 0);
        assert_eq!(layout.active_space_index(), 0);
        // To select a tab shows it.
        assert!(layout.select_tab(place(1, 1)));
        assert_eq!(layout.active_space_index(), 1);
        assert_eq!(layout.focused(), e);
    }

    /// The first pane of each tab of each space.
    fn space_tabs(layout: &WindowLayout) -> Vec<Vec<PaneId>> {
        let panes = |space: &Space| space.tabs().iter().map(|tab| tab.panes()[0]).collect();
        layout.spaces().iter().map(panes).collect()
    }

    #[test]
    fn a_new_space_goes_after_the_others_and_shows() {
        let (mut layout, [a, b, c]) = two_spaces();
        let d = PaneId::new();
        assert_eq!(layout.add_space(Tab::new(d)), 2);
        assert_eq!(space_tabs(&layout), [vec![a, b], vec![c], vec![d]]);
        assert_eq!(layout.active_space_index(), 2);
        assert_eq!(layout.focused(), d);
    }

    #[test]
    fn spaces_are_selected_by_number_and_in_a_cycle() {
        let (mut layout, [_, b, c]) = two_spaces();
        assert!(layout.select_space_number(2));
        assert_eq!(layout.focused(), c);
        assert!(!layout.select_space_number(3));
        assert!(!layout.select_space_number(0));
        assert_eq!(layout.active_space_index(), 1);
        layout.cycle_space(true);
        assert_eq!(layout.focused(), b, "the cycle wraps around");
        layout.cycle_space(false);
        assert_eq!(layout.active_space_index(), 1);
        layout.cycle_space(false);
        assert_eq!(layout.active_space_index(), 0);
    }

    #[test]
    fn a_space_moves_and_the_window_shows_the_same_space() {
        let (mut layout, [a, b, c]) = two_spaces();
        let d = PaneId::new();
        layout.insert_space(usize::MAX, Space::new(Tab::new(d)));
        // The space on screen is the first one.
        assert!(layout.place_space(0, 1));
        assert_eq!(space_tabs(&layout), [vec![c], vec![a, b], vec![d]]);
        assert_eq!(layout.active_space_index(), 1);
        assert!(layout.place_space(1, 5), "clamped to the end");
        assert_eq!(space_tabs(&layout), [vec![c], vec![d], vec![a, b]]);
        assert!(layout.place_space(2, 0));
        assert_eq!(space_tabs(&layout), [vec![a, b], vec![c], vec![d]]);
        assert_eq!(layout.focused(), b);
        // A space that is not on screen moves, and the screen stays.
        assert!(layout.place_space(2, 0));
        assert_eq!(space_tabs(&layout), [vec![d], vec![a, b], vec![c]]);
        assert_eq!(layout.focused(), b);
        assert!(!layout.place_space(3, 0));
    }

    #[test]
    fn a_tab_moves_to_another_space() {
        let (mut layout, [a, b, c]) = two_spaces();
        // The active tab of the space on screen moves: the space stays on screen.
        assert!(layout.move_tab_to_space(1, 1));
        assert_eq!(space_tabs(&layout), [vec![a], vec![c, b]]);
        assert_eq!(layout.active_space_index(), 0);
        assert_eq!(layout.focused(), a);
        assert_eq!(
            layout.spaces()[1].active_index(),
            1,
            "active in its new space"
        );
        // Its own space, and a space that the window does not have.
        assert!(!layout.move_tab_to_space(0, 0));
        assert!(!layout.move_tab_to_space(0, 2));
        // The last tab of the space on screen moves: the space closes, and the window
        // shows the space of the tab.
        assert!(layout.move_tab_to_space(0, 1));
        assert_eq!(space_tabs(&layout), [vec![c, b, a]]);
        assert_eq!(layout.active_space_index(), 0);
        assert_eq!(layout.focused(), a);

        // A tab of a space that does not show moves to the space on screen: it is the
        // active tab there, so it shows.
        let (mut layout, [a, b, c]) = two_spaces();
        assert!(layout.move_tab_to_space(place(1, 0), 0));
        assert_eq!(space_tabs(&layout), [vec![a, b, c]]);
        assert_eq!(layout.focused(), c);

        // A move between two spaces that do not show leaves the focus in the pinned pane.
        let (mut layout, [a, b, c]) = two_spaces();
        let (d, pinned) = (PaneId::new(), PaneId::new());
        layout.insert_space(usize::MAX, Space::new(Tab::new(d)));
        assert!(layout.select_space(2));
        assert!(layout.split(d, Direction::Right, pinned));
        assert!(layout.pin(pinned, None));
        assert!(layout.focus(pinned));
        // The space of the tab closes, and the space on screen gets its index.
        assert!(layout.move_tab_to_space(place(1, 0), 0));
        assert_eq!(space_tabs(&layout), [vec![a, b, c], vec![d]]);
        assert_eq!(layout.active_space_index(), 1);
        assert_eq!(layout.focused(), pinned);
    }

    #[test]
    fn a_space_closes_and_comes_back() {
        let (mut layout, [a, b, c]) = two_spaces();
        layout.space_mut(0).unwrap().name = Some("pytty".into());
        let id = layout.spaces()[0].id();
        let closed = layout.take_space(0, |_| false).unwrap();
        assert_eq!(space_tabs(&layout), [vec![c]]);
        assert_eq!(layout.focused(), c, "the next space shows");
        assert_eq!((closed.index, closed.active), (0, 1));
        // The only space of a window closes with its window.
        assert_eq!(layout.take_space(0, |_| false), None);

        assert_eq!(layout.restore_space(closed), 0);
        assert_eq!(space_tabs(&layout), [vec![a, b], vec![c]]);
        assert_eq!(layout.spaces()[0].id(), id);
        assert_eq!(layout.spaces()[0].name.as_deref(), Some("pytty"));
        assert_eq!(layout.focused(), b, "the space shows with its active tab");

        // The last space closes: the space before it shows.
        let closed = layout.take_space(1, |_| false).unwrap();
        assert_eq!(layout.active_space_index(), 0);
        assert_eq!(layout.restore_space(closed), 1);
        assert_eq!(layout.focused(), c);
    }

    /// `window.tab_order = "attention"` shows the tabs in another order than that of the
    /// user. A space that closes and comes back keeps the order of the user.
    #[test]
    fn a_space_comes_back_with_the_tab_order_of_the_user() {
        use AttentionGroup::{Blocked, Other};
        let [a, b, c, d] = [(); 4].map(|()| PaneId::new());
        let first = Space::from_tabs(vec![Tab::new(a), Tab::new(b), Tab::new(c)], 0).unwrap();
        let mut layout =
            WindowLayout::from_spaces(vec![first, Space::new(Tab::new(d))], 0).unwrap();
        let manual = |layout: &WindowLayout| -> Vec<PaneId> {
            let tabs = layout.spaces()[0].manual_tabs();
            tabs.iter().map(|tab| tab.panes()[0]).collect()
        };
        // The last tab of the user waits for an answer: it shows first.
        assert!(layout.order_tabs(|pane| if pane == c { Blocked } else { Other }));
        assert_eq!(space_tabs(&layout)[0], [c, a, b]);
        assert_eq!(manual(&layout), [a, b, c]);

        let closed = layout.take_space(0, |_| false).unwrap();
        let taken: Vec<_> = closed.tabs.iter().map(|tab| tab.panes()[0]).collect();
        assert_eq!(taken, [a, b, c]);
        assert_eq!(closed.active, 0, "the tab of `a` was active");
        layout.restore_space(closed);
        assert_eq!(manual(&layout), [a, b, c]);
        assert_eq!(layout.focused(), a);
    }

    /// The keyboard focus stays in the pinned pane when a change in a space that does not
    /// show leaves the tab on screen as it was.
    #[test]
    fn a_change_off_screen_keeps_the_focus_of_the_pinned_pane() {
        let (mut layout, [a, b, c]) = two_spaces();
        let pinned = PaneId::new();
        assert!(layout.split(b, Direction::Right, pinned));
        assert!(layout.pin(pinned, None));
        assert!(layout.focus(pinned));

        // The space that is not on screen closes and comes back.
        let closed = layout.take_space(1, |_| false).unwrap();
        assert_eq!(space_tabs(&layout), [vec![a, b]]);
        assert_eq!(layout.focused(), pinned);
        layout.restore_space(closed);
        assert_eq!(layout.focused(), c, "Undo Close shows the space");

        // A tab that is not the tab on screen moves out of the space on screen.
        assert!(layout.select_space(0));
        assert!(layout.focus(pinned));
        assert!(layout.move_tab_to_space(place(0, 0), 1));
        assert_eq!(space_tabs(&layout), [vec![b], vec![c, a]]);
        assert_eq!(layout.focused(), pinned);

        // The tab on screen moves out: the focus goes to the tab that shows now.
        assert!(layout.move_tab_to_space(place(1, 0), 0));
        assert!(layout.focus(pinned));
        assert!(layout.move_tab_to_space(place(0, 1), 1));
        assert_eq!(space_tabs(&layout), [vec![b], vec![a, c]]);
        assert_eq!(layout.focused(), b);

        // The space on screen closes: the focus goes to the space that shows now.
        assert!(layout.focus(pinned));
        layout.take_space(0, |_| false).unwrap();
        assert_eq!(layout.focused(), c);
    }

    #[test]
    fn a_tab_that_stays_keeps_its_space_open() {
        let (mut layout, [a, b, c]) = two_spaces();
        let stays = layout.spaces()[0].tabs()[0].id();
        let closed = layout.take_space(0, |tab| tab.id() == stays).unwrap();
        assert_eq!(space_tabs(&layout), [vec![a], vec![c]]);
        assert_eq!(layout.active_space_index(), 0);
        assert_eq!(layout.focused(), a);
        // No tab goes.
        assert_eq!(layout.take_space(0, |_| true), None);
        // The tabs go back into the space, which is still there.
        layout.select_space(1);
        assert_eq!(layout.restore_space(closed), 0);
        assert_eq!(space_tabs(&layout), [vec![a, b], vec![c]]);
        assert_eq!(layout.focused(), b);
    }

    #[test]
    fn a_closed_tab_or_space_keeps_its_name_in_a_new_window() {
        let (mut layout, [_, _, c]) = two_spaces();
        layout.space_mut(1).unwrap().name = Some("logs".into());
        let id = layout.spaces()[1].id();
        let home = layout.tab_home(place(1, 0)).unwrap();
        let tab = layout.take_tab(place(1, 0)).unwrap();
        let window = WindowLayout::from_closed_tab(home, tab);
        assert_eq!(space_tabs(&window), [vec![c]]);
        assert_ne!(
            window.spaces()[0].id(),
            id,
            "the id can be in a closed window"
        );
        assert_eq!(window.spaces()[0].name.as_deref(), Some("logs"));
    }

    #[test]
    fn a_focus_in_a_space_does_not_show_the_space() {
        let (mut layout, [a, b, c]) = two_spaces();
        let d = PaneId::new();
        assert!(layout.split(c, Direction::Right, d));
        assert!(layout.focus_in_space(c));
        assert_eq!(layout.active_space_index(), 0);
        assert_eq!(layout.focused(), b);
        assert!(layout.select_space(1));
        assert_eq!(
            layout.focused(),
            c,
            "the pane has the focus when its space shows"
        );

        // It selects the tab of the pane in its space.
        assert!(layout.focus_in_space(a));
        assert_eq!(layout.active_space_index(), 1);
        assert_eq!(layout.spaces()[0].active_index(), 0);
        // In the space on screen it is `focus`.
        assert!(layout.focus_in_space(d));
        assert_eq!(layout.focused(), d);
        assert!(!layout.focus_in_space(PaneId::new()));
    }

    #[test]
    fn the_last_tab_of_a_space_closes_the_space() {
        let (mut layout, [a, b, c]) = two_spaces();
        let first = layout.spaces()[0].id();
        // A space that does not show.
        assert_eq!(layout.close_pane(c), Some(b));
        assert_eq!(layout.spaces().len(), 1);
        assert_eq!(layout.spaces()[0].id(), first);

        // The last tab of the last space leaves the layout empty.
        assert_eq!(layout.close_pane(a), Some(b));
        assert_eq!(layout.close_pane(b), None);
        assert!(layout.is_empty());
        assert_eq!(layout.spaces().len(), 1);

        // The space on screen: the next space shows.
        let (mut layout, [a, b, c]) = two_spaces();
        let second = layout.spaces()[1].id();
        assert_eq!(layout.close_tab(1), Some(vec![b]));
        assert_eq!(layout.spaces().len(), 2);
        assert_eq!(layout.close_tab(0), Some(vec![a]));
        assert_eq!(layout.spaces().len(), 1);
        assert_eq!(layout.spaces()[0].id(), second);
        assert_eq!(layout.active_space_index(), 0);
        assert_eq!(layout.focused(), c);
    }

    #[test]
    fn a_pinned_pane_is_in_every_space_and_becomes_a_tab_after_the_last_space() {
        let (mut layout, [a, b, c]) = two_spaces();
        assert!(layout.pin(a, None));
        assert!(layout.contains(a));
        assert_eq!(layout.tab_of(a), None);
        assert_eq!(layout.place_showing(a), Some(place(0, 0)));
        for at in [place(0, 0), place(1, 0)] {
            let rects = layout.rects(at, full(), 0.0, STRIP).unwrap();
            assert!(rects.panes.iter().any(|p| p.pane == a));
        }
        assert!(layout.focus(a));
        assert!(layout.select_space(1));
        assert_eq!(layout.focused(), c, "a space change takes the focus out");
        assert_eq!(layout.place_showing(a), Some(place(1, 0)));

        // The last tab of a space closes the space: the pinned pane stays pinned.
        assert_eq!(layout.close_pane(c), Some(b));
        assert_eq!(layout.spaces().len(), 1);
        assert!(layout.is_pinned(a));
        // The last tab of the last space: the pinned pane becomes the tab.
        let (_, promoted) = layout.take_tab_for_undo(0).unwrap();
        assert!(promoted.is_some());
        assert!(layout.pinned().is_none());
        assert_eq!(layout.tabs()[0].panes(), [a]);
    }

    #[test]
    fn pinning_the_only_pane_of_a_space_closes_the_space() {
        let (mut layout, [a, b, c]) = two_spaces();
        assert!(!layout.pin_needs_pane(c));
        assert!(layout.pin(c, None));
        assert_eq!(layout.spaces().len(), 1);
        assert_eq!(layout.panes(), [a, b, c]);
        assert_eq!(layout.focused(), b);
    }

    #[test]
    fn a_closed_tab_goes_back_into_its_space() {
        // The space is still there.
        let (mut layout, [a, b, c]) = two_spaces();
        let home = layout.tab_home(0).unwrap();
        let (tab, promoted) = layout.take_tab_for_undo(0).unwrap();
        assert!(layout.select_space(1));
        assert_eq!(layout.restore_tab(home, tab, promoted), place(0, 0));
        assert_eq!(layout.active_space_index(), 0);
        assert_eq!(layout.focused(), a);
        assert_eq!(layout.panes(), [a, b, c]);

        // The space closed with the tab: it comes back with its id, name and position.
        let (mut layout, [a, b, c]) = two_spaces();
        layout.close_tab(1);
        layout.space_mut(0).unwrap().name = Some("work".to_owned());
        let id = layout.spaces()[0].id();
        let home = layout.tab_home(0).unwrap();
        let (tab, promoted) = layout.take_tab_for_undo(0).unwrap();
        assert_eq!(layout.spaces().len(), 1);
        assert_eq!(layout.restore_tab(home, tab, promoted), place(0, 0));
        assert_eq!(layout.spaces().len(), 2);
        assert_eq!(layout.spaces()[0].id(), id);
        assert_eq!(layout.spaces()[0].name.as_deref(), Some("work"));
        assert_eq!(layout.active_space_index(), 0);
        assert_eq!(layout.focused(), a);
        assert_eq!(layout.panes(), [a, c]);
        let _ = b;
    }

    #[test]
    fn each_space_has_its_own_attention_order() {
        use AttentionGroup::{Done, Other};
        let (mut layout, [a, b, c]) = two_spaces();
        let d = PaneId::new();
        layout.insert_tab(place(1, 1), Tab::new(d));
        let group = |pane| if pane == b || pane == d { Done } else { Other };
        assert!(layout.order_tabs(group));
        assert_eq!(layout.spaces()[0].panes(), [b, a]);
        assert_eq!(layout.spaces()[1].panes(), [d, c]);
        // The manual order and the active tabs stay.
        let manual = |space: &Space| -> Vec<PaneId> {
            space.manual_tabs().into_iter().map(Tab::focused).collect()
        };
        assert_eq!(manual(&layout.spaces()[0]), [a, b]);
        assert_eq!(manual(&layout.spaces()[1]), [c, d]);
        assert_eq!(layout.focused(), b);
        assert_eq!(layout.spaces()[1].active_tab().focused(), d);
    }

    #[test]
    fn a_space_goes_in_at_its_position() {
        let (mut layout, [_, b, _]) = two_spaces();
        let d = PaneId::new();
        assert_eq!(layout.insert_space(0, Space::new(Tab::new(d))), 0);
        assert_eq!(layout.active_space_index(), 1, "the space on screen stays");
        assert_eq!(layout.focused(), b);
        assert_eq!(
            layout.insert_space(9, Space::new(Tab::new(PaneId::new()))),
            3
        );
        assert_eq!(layout.space_index(layout.spaces()[0].id()), Some(0));
        assert_eq!(layout.space_of(d), Some(0));
    }

    #[test]
    fn take_and_restore_tab_with_promoted_pinned_dock() {
        let [a, b] = [PaneId::new(), PaneId::new()];
        let mut layout = WindowLayout::new(a);
        assert!(layout.pin(a, Some(b)));
        let orig_edge = layout.pinned().unwrap().edge;
        let orig_share = layout.pinned().unwrap().share;

        // Taking the only tab promotes the pinned pane to a regular tab.
        let (tab, promoted) = layout.take_tab_for_undo(0).unwrap();
        assert!(promoted.is_some());
        assert!(layout.pinned().is_none());
        assert_eq!(layout.tabs().len(), 1);
        assert_eq!(layout.tabs()[0].panes(), vec![a]);

        // Restoring the tab demotes the promoted tab back into the dock.
        layout.restore_tab_with_pinned(0, tab, promoted);
        assert_eq!(layout.tabs().len(), 1);
        assert_eq!(layout.tabs()[0].panes(), vec![b]);
        let pinned = layout.pinned().expect("dock restored");
        assert_eq!(pinned.panes(), vec![a]);
        assert_eq!(pinned.edge, orig_edge);
        assert_eq!(pinned.share, orig_share);
    }

    #[test]
    fn close_and_restore_pinned_panes() {
        let [a, b, c] = [PaneId::new(), PaneId::new(), PaneId::new()];
        let mut layout = WindowLayout::new(a);
        assert!(layout.pin(a, Some(b)));
        assert!(layout.split(a, Direction::Right, c));
        assert_eq!(layout.pinned().unwrap().panes(), vec![a, c]);

        let closed_c = layout.close_pinned_pane_with_anchor(c).unwrap();
        assert_eq!(layout.pinned().unwrap().panes(), vec![a]);
        let closed_a = layout.close_pinned_pane_with_anchor(a).unwrap();
        assert!(layout.pinned().is_none());

        assert!(layout.restore_pinned_pane(a, closed_a));
        assert!(layout.restore_pinned_pane(c, closed_c));
        assert_eq!(layout.pinned().unwrap().panes(), vec![a, c]);
        assert_eq!(layout.focused(), c);
    }
}
