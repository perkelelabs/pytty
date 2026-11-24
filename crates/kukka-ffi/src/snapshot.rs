//! Window layout snapshots as flat C arrays.

use std::ffi::{CString, c_char};

use kukka_core::{Axis, LayoutNodeKind, PaneId, WindowId};

use crate::app::{KukkaApp, app};
use crate::c_string;

/// `KukkaLayoutNode::parent` of the root.
pub const KUKKA_NO_PARENT: u32 = u32::MAX;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KukkaAxis {
    /// Children side by side; the divider is vertical.
    Horizontal,
    /// Children stacked; the divider is horizontal.
    Vertical,
}

/// One node of a tab's split tree, in pre-order: a split is followed by its first subtree,
/// then its second. Indices point into the tab's `nodes`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct KukkaLayoutNode {
    pub parent: u32,
    /// Non-zero for a pane leaf.
    pub pane: u64,
    /// Non-zero for a split.
    pub split: u64,
    pub axis: KukkaAxis,
    /// The first child's share.
    pub ratio: f32,
    pub first: u32,
    pub second: u32,
}

#[repr(C)]
pub struct KukkaTabSnapshot {
    pub id: u64,
    /// User-set title or the focused pane's title.
    pub title: *const c_char,
    pub focused_pane: u64,
    /// One pane fills the tab: `zoomed_pane`. The window's pinned pane stays next to it.
    pub zoomed: bool,
    /// The pane that fills the tab while `zoomed`, else 0. Not always `focused_pane`: the
    /// focus can be in the pinned pane.
    pub zoomed_pane: u64,
    /// Each pane shows its title bar (`window.pane_title_bars`): title, pin button
    /// (`pin_pane`) and the handle to drag the pane by (`kukka_app_move_pane`).
    pub title_bars: bool,
    pub nodes: *const KukkaLayoutNode,
    pub node_count: usize,
}

#[repr(C)]
pub struct KukkaWindowSnapshot {
    pub id: u64,
    pub active_tab: usize,
    pub font_size: f32,
    /// Leaves of the pinned subtree in visual order, shared by all tab trees.
    pub pinned_panes: *const u64,
    pub pinned_count: usize,
    pub tabs: *const KukkaTabSnapshot,
    pub tab_count: usize,
}

/// The C view plus the storage it points into. `c` must stay first: the pointer handed out
/// is a pointer to it.
#[repr(C)]
struct Owned {
    c: KukkaWindowSnapshot,
    pinned: Vec<u64>,
    tabs: Vec<KukkaTabSnapshot>,
    nodes: Vec<Vec<KukkaLayoutNode>>,
    titles: Vec<CString>,
}

/// The window's tabs and split trees, or NULL for an unknown window. Free with
/// `kukka_snapshot_free`.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_snapshot(
    app: *mut KukkaApp,
    window: u64,
) -> *mut KukkaWindowSnapshot {
    let app = unsafe { self::app(app) };
    let Some(snapshot) = app.ws.snapshot(WindowId::from_raw(window)) else {
        return std::ptr::null_mut();
    };
    let nodes: Vec<Vec<KukkaLayoutNode>> = snapshot
        .tabs
        .iter()
        .map(|tab| {
            tab.nodes
                .iter()
                .map(|node| {
                    let mut c = KukkaLayoutNode {
                        parent: node.parent.unwrap_or(KUKKA_NO_PARENT),
                        pane: 0,
                        split: 0,
                        axis: KukkaAxis::Horizontal,
                        ratio: 0.5,
                        first: 0,
                        second: 0,
                    };
                    match node.kind {
                        LayoutNodeKind::Pane(pane) => c.pane = pane.get(),
                        LayoutNodeKind::Split {
                            id,
                            axis,
                            ratio,
                            first,
                            second,
                        } => {
                            c.split = id.get();
                            c.axis = match axis {
                                Axis::Horizontal => KukkaAxis::Horizontal,
                                Axis::Vertical => KukkaAxis::Vertical,
                            };
                            c.ratio = ratio;
                            c.first = first;
                            c.second = second;
                        }
                    }
                    c
                })
                .collect()
        })
        .collect();
    let titles: Vec<CString> = snapshot.tabs.iter().map(|t| c_string(&t.title)).collect();
    let tabs: Vec<KukkaTabSnapshot> = snapshot
        .tabs
        .iter()
        .zip(&nodes)
        .zip(&titles)
        .map(|((tab, nodes), title)| KukkaTabSnapshot {
            id: tab.id.get(),
            title: title.as_ptr(),
            focused_pane: tab.focused.get(),
            zoomed: tab.zoomed,
            zoomed_pane: tab.zoomed_pane.map_or(0, PaneId::get),
            title_bars: tab.title_bars,
            nodes: nodes.as_ptr(),
            node_count: nodes.len(),
        })
        .collect();
    let pinned: Vec<u64> = snapshot.pinned.into_iter().map(PaneId::get).collect();
    let owned = Box::new(Owned {
        c: KukkaWindowSnapshot {
            id: snapshot.id.get(),
            active_tab: snapshot.active_tab,
            font_size: snapshot.font_size,
            pinned_panes: pinned.as_ptr(),
            pinned_count: pinned.len(),
            tabs: tabs.as_ptr(),
            tab_count: tabs.len(),
        },
        pinned,
        tabs,
        nodes,
        titles,
    });
    Box::into_raw(owned).cast()
}

/// # Safety
/// `snapshot` comes from `kukka_app_snapshot` (or is NULL) and is not used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_snapshot_free(snapshot: *mut KukkaWindowSnapshot) {
    if !snapshot.is_null() {
        // SAFETY: it points to the `c` field at offset 0 of a boxed `Owned`.
        drop(unsafe { Box::from_raw(snapshot.cast::<Owned>()) });
    }
}
