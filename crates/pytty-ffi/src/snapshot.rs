//! Window layout snapshots as flat C arrays.

use std::ffi::{CString, c_char};

use pytty_core::{Axis, LayoutNode, LayoutNodeKind, PaneId, SplitId, TabSnapshot, WindowId};

use crate::app::{PyTTYApp, app};
use crate::c_string;

/// `PyTTYLayoutNode::parent` of the root.
pub const PYTTY_NO_PARENT: u32 = u32::MAX;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PyTTYAxis {
    /// Children side by side; the divider is vertical.
    Horizontal,
    /// Children stacked; the divider is horizontal.
    Vertical,
}

/// One node of a tab's split tree, in pre-order: a split is followed by its first subtree,
/// then its second. Indices point into the tab's `nodes`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PyTTYLayoutNode {
    pub parent: u32,
    /// Non-zero for a pane leaf.
    pub pane: u64,
    /// Non-zero for a split.
    pub split: u64,
    pub axis: PyTTYAxis,
    /// The first child's share.
    pub ratio: f32,
    pub first: u32,
    pub second: u32,
}

#[repr(C)]
pub struct PyTTYTabSnapshot {
    pub id: u64,
    /// User-set title or the focused pane's title.
    pub title: *const c_char,
    pub focused_pane: u64,
    /// The tab shows its zoom root: `zoomed_split`, else the pane `zoomed_pane`. The panes
    /// outside the zoom root are thin strips; the window's pinned pane stays next to it.
    pub zoomed: bool,
    /// The focused pane of the tab while `zoomed`, else 0: the zoom root when
    /// `zoomed_split` is 0. Not always `focused_pane`: the focus can be in the pinned pane.
    pub zoomed_pane: u64,
    /// The split that is the zoom root while `zoomed`, else 0. It shows with its own
    /// layout and draggable dividers; it holds `zoomed_pane`.
    pub zoomed_split: u64,
    /// Each pane shows its title bar (`window.pane_title_bars`): title, pin button
    /// (`pin_pane`) and the handle to drag the pane by (`pytty_app_move_pane`).
    pub title_bars: bool,
    pub nodes: *const PyTTYLayoutNode,
    pub node_count: usize,
    /// The user marked the tab as a favorite (`pytty_app_set_tab_favorite`).
    pub favorite: bool,
}

#[repr(C)]
pub struct PyTTYWindowSnapshot {
    pub id: u64,
    pub active_tab: usize,
    pub font_size: f32,
    /// Leaves of the pinned subtree in visual order, shared by all tab trees.
    pub pinned_panes: *const u64,
    pub pinned_count: usize,
    pub tabs: *const PyTTYTabSnapshot,
    pub tab_count: usize,
}

/// C tabs plus the storage they point into. Moving it keeps the pointers: they point into
/// the heap buffers of the vectors.
pub(crate) struct Tabs {
    pub(crate) c: Vec<PyTTYTabSnapshot>,
    _nodes: Vec<Vec<PyTTYLayoutNode>>,
    _titles: Vec<CString>,
}

/// The C form of `tabs`.
pub(crate) fn tabs(tabs: &[TabSnapshot]) -> Tabs {
    let nodes: Vec<Vec<PyTTYLayoutNode>> = tabs
        .iter()
        .map(|tab| tab.nodes.iter().map(node).collect())
        .collect();
    let titles: Vec<CString> = tabs.iter().map(|t| c_string(&t.title)).collect();
    let c = tabs
        .iter()
        .zip(&nodes)
        .zip(&titles)
        .map(|((tab, nodes), title)| PyTTYTabSnapshot {
            id: tab.id.get(),
            title: title.as_ptr(),
            focused_pane: tab.focused.get(),
            zoomed: tab.zoomed,
            zoomed_pane: tab.zoomed_pane.map_or(0, PaneId::get),
            zoomed_split: tab.zoomed_split.map_or(0, SplitId::get),
            title_bars: tab.title_bars,
            nodes: nodes.as_ptr(),
            node_count: nodes.len(),
            favorite: tab.favorite,
        })
        .collect();
    Tabs {
        c,
        _nodes: nodes,
        _titles: titles,
    }
}

fn node(node: &LayoutNode) -> PyTTYLayoutNode {
    let mut c = PyTTYLayoutNode {
        parent: node.parent.unwrap_or(PYTTY_NO_PARENT),
        pane: 0,
        split: 0,
        axis: PyTTYAxis::Horizontal,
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
                Axis::Horizontal => PyTTYAxis::Horizontal,
                Axis::Vertical => PyTTYAxis::Vertical,
            };
            c.ratio = ratio;
            c.first = first;
            c.second = second;
        }
    }
    c
}

/// The C view plus the storage it points into. `c` must stay first: the pointer handed out
/// is a pointer to it.
#[repr(C)]
struct Owned {
    c: PyTTYWindowSnapshot,
    pinned: Vec<u64>,
    tabs: Tabs,
}

/// The window's tabs and split trees, or NULL for an unknown window. Free with
/// `pytty_snapshot_free`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_snapshot(
    app: *mut PyTTYApp,
    window: u64,
) -> *mut PyTTYWindowSnapshot {
    let app = unsafe { self::app(app) };
    let Some(snapshot) = app.ws.snapshot(WindowId::from_raw(window)) else {
        return std::ptr::null_mut();
    };
    let tabs = tabs(&snapshot.tabs);
    let pinned: Vec<u64> = snapshot.pinned.into_iter().map(PaneId::get).collect();
    let owned = Box::new(Owned {
        c: PyTTYWindowSnapshot {
            id: snapshot.id.get(),
            active_tab: snapshot.active_tab,
            font_size: snapshot.font_size,
            pinned_panes: pinned.as_ptr(),
            pinned_count: pinned.len(),
            tabs: tabs.c.as_ptr(),
            tab_count: tabs.c.len(),
        },
        pinned,
        tabs,
    });
    Box::into_raw(owned).cast()
}

/// # Safety
/// `snapshot` comes from `pytty_app_snapshot` (or is NULL) and is not used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_snapshot_free(snapshot: *mut PyTTYWindowSnapshot) {
    if !snapshot.is_null() {
        // SAFETY: it points to the `c` field at offset 0 of a boxed `Owned`.
        drop(unsafe { Box::from_raw(snapshot.cast::<Owned>()) });
    }
}

#[cfg(test)]
mod tests {
    use pytty_core::TabId;

    use super::*;

    #[test]
    fn a_split_zoom_root_is_the_zoomed_split() {
        let pane = PaneId::new();
        let split = SplitId::new();
        let group = TabSnapshot {
            id: TabId::new(),
            title: "zoomed".into(),
            focused: pane,
            zoomed: true,
            zoomed_pane: Some(pane),
            zoomed_split: Some(split),
            title_bars: true,
            favorite: true,
            nodes: Vec::new(),
        };
        let alone = TabSnapshot {
            zoomed_split: None,
            ..group.clone()
        };
        let c = tabs(&[group, alone]);
        assert_eq!(c.c[0].zoomed_split, split.get());
        assert_eq!(c.c[0].zoomed_pane, pane.get());
        assert_eq!(c.c[1].zoomed_split, 0);
    }
}
