//! What the tab strip needs from a window snapshot beyond titles: which panes each tab stands
//! for. The core puts a window's pinned pane (`pin_pane`, shown in every tab) into every
//! tab's nodes, so "the panes of this tab" needs care wherever it means more than layout.

use pytty_core::{LayoutNodeKind, PaneId, TabSnapshot, WindowSnapshot};

/// Prefix a tab or agent title with a star (`★ `) when the tab is a favorite, matching Linux.
pub fn favorite_title(title: &str, favorite: bool) -> String {
    if favorite {
        format!("\u{2605} {title}")
    } else {
        title.to_owned()
    }
}

/// The label of the favorite item in an agent row's context menu, matching Linux.
pub fn agent_favorite_label(favorite: bool) -> &'static str {
    if favorite {
        "Remove from Favorites"
    } else {
        "Add to Favorites"
    }
}

/// Every pane in a tab's nodes, in visual order: the tab's own and the window's pinned pane.
pub fn panes(tab: &TabSnapshot) -> impl Iterator<Item = PaneId> + '_ {
    tab.nodes.iter().filter_map(|node| match node.kind {
        LayoutNodeKind::Pane(pane) => Some(pane),
        LayoutNodeKind::Split { .. } => None,
    })
}

/// Per tab, the panes its status dot speaks for: the tab's own panes, and the pinned pane
/// only for the active tab. The dot says "something in this tab needs you"; the pinned pane
/// is in view whichever tab is selected (the core's `tab_showing`), so it must not light up
/// every tab at once.
pub fn status_panes(snapshot: &WindowSnapshot) -> Vec<Vec<PaneId>> {
    snapshot
        .tabs
        .iter()
        .enumerate()
        .map(|(index, tab)| {
            panes(tab)
                .filter(|pane| !snapshot.pinned.contains(pane) || index == snapshot.active_tab)
                .collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pytty_core::layout::WindowLayout;
    use pytty_core::{Direction, WindowId};

    /// `a | b` in the first tab, `c` in the second (active), as the core snapshots it.
    fn window(pin: bool) -> (WindowLayout, [PaneId; 3]) {
        let [a, b, c] = [PaneId::new(), PaneId::new(), PaneId::new()];
        let mut layout = WindowLayout::new(a);
        layout.active_tab_mut().split(a, Direction::Right, b);
        layout.add_tab(c);
        if pin {
            assert!(layout.pin(b, None));
        }
        (layout, [a, b, c])
    }

    fn snapshot(layout: &WindowLayout) -> WindowSnapshot {
        WindowSnapshot {
            id: WindowId::new(),
            active_tab: layout.active_index(),
            font_size: 12.0,
            pinned: layout.pinned().map(|p| p.panes()).unwrap_or_default(),
            tabs: (0..layout.tabs().len())
                .map(|i| layout.snapshot(i, String::new()).expect("a tab"))
                .collect(),
        }
    }

    #[test]
    fn tabs_stand_for_their_own_panes() {
        let (layout, [a, b, c]) = window(false);
        let snap = snapshot(&layout);
        assert_eq!(status_panes(&snap), vec![vec![a, b], vec![c]]);
        assert_eq!(panes(&snap.tabs[0]).collect::<Vec<_>>(), vec![a, b]);
    }

    #[test]
    fn the_pinned_pane_counts_for_the_active_tab_only() {
        let (mut layout, [a, b, c]) = window(true);
        let snap = snapshot(&layout);
        // The layout has it in every tab...
        for tab in &snap.tabs {
            assert!(panes(tab).any(|p| p == b));
        }
        // ...the dots only in the one selected.
        assert_eq!(status_panes(&snap), vec![vec![a], vec![c, b]]);

        assert!(layout.select_tab(0));
        assert_eq!(status_panes(&snapshot(&layout)), vec![vec![a, b], vec![c]]);

        let child = PaneId::new();
        assert!(layout.split(b, Direction::Right, child));
        assert_eq!(
            status_panes(&snapshot(&layout)),
            vec![vec![a, b, child], vec![c]]
        );
        assert!(layout.select_tab(1));
        assert_eq!(
            status_panes(&snapshot(&layout)),
            vec![vec![a], vec![c, b, child]]
        );

        // Unpinned, both become ordinary panes of the tab they went back into.
        assert_eq!(layout.unpin(), Some(child));
        assert!(layout.select_tab(0));
        assert_eq!(
            status_panes(&snapshot(&layout)),
            vec![vec![a], vec![c, b, child]]
        );
    }

    #[test]
    fn favorite_title_and_menu_label_match_linux() {
        assert_eq!(favorite_title("shell", false), "shell");
        assert_eq!(favorite_title("shell", true), "\u{2605} shell");
        assert_eq!(agent_favorite_label(false), "Add to Favorites");
        assert_eq!(agent_favorite_label(true), "Remove from Favorites");
    }
}
