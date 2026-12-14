import CoreGraphics
import Testing
@testable import KukkaModel

/// pane1 | (pane2 over pane3), as kukka-core emits it in pre-order.
private let flat: [FlatLayoutNode] = [
    FlatLayoutNode(split: 10, axis: .horizontal, ratio: 0.5, first: 1, second: 2),
    FlatLayoutNode(pane: 1),
    FlatLayoutNode(split: 11, axis: .vertical, ratio: 0.25, first: 3, second: 4),
    FlatLayoutNode(pane: 2),
    FlatLayoutNode(pane: 3),
]

@Test func decodesPreOrderTree() {
    let tree = PaneNode(flat: flat)
    #expect(tree == .split(
        id: SplitID(10), axis: .horizontal, ratio: 0.5,
        first: .leaf(PaneID(1)),
        second: .split(id: SplitID(11), axis: .vertical, ratio: 0.25,
                       first: .leaf(PaneID(2)), second: .leaf(PaneID(3)))))
    #expect(tree?.panes == [PaneID(1), PaneID(2), PaneID(3)])
}

@Test func rejectsMalformedTrees() {
    #expect(PaneNode(flat: []) == nil)
    #expect(PaneNode(flat: [FlatLayoutNode(split: 1, first: 1, second: 5), FlatLayoutNode(pane: 1)]) == nil)
    // A split pointing at itself must not recurse forever.
    #expect(PaneNode(flat: [FlatLayoutNode(split: 1, first: 0, second: 0)]) == nil)
}

@Test func zoomKeepsSiblingPanesCollapsed() {
    var tab = TabLayout(id: 1, title: "t", focused: PaneID(2), root: PaneNode(flat: flat)!)
    #expect(tab.visible(pinned: []).own == tab.root)
    tab.zoomRoot = .pane(PaneID(2))
    #expect(tab.zoomed)
    // Sibling panes remain in the visible tree as thin collapsed strips.
    #expect(tab.visible(pinned: []).own == tab.root)
    #expect(tab.visible(pinned: []).dock == nil)
    #expect(tab.root.collapsedAxis(of: PaneID(1), zoomed: .pane(PaneID(2))) == .horizontal)
    #expect(tab.root.collapsedAxis(of: PaneID(2), zoomed: .pane(PaneID(2))) == nil)
    #expect(tab.root.collapsedAxis(of: PaneID(3), zoomed: .pane(PaneID(2))) == .vertical)

    let laid = tab.root.zoomedLayout(in: CGRect(x: 0, y: 0, width: 800, height: 600),
                                     gap: 1, strip: 22, zoomed: .pane(PaneID(2)))
    #expect(laid.panes == [
        PaneNode.PlacedPane(pane: PaneID(1), rect: CGRect(x: 0, y: 0, width: 22, height: 600), collapsed: .horizontal),
        PaneNode.PlacedPane(pane: PaneID(2), rect: CGRect(x: 23, y: 0, width: 777, height: 577), collapsed: nil),
        PaneNode.PlacedPane(pane: PaneID(3), rect: CGRect(x: 23, y: 578, width: 777, height: 22), collapsed: .vertical),
    ])
    #expect(laid.dividers.allSatisfy { !$0.draggable })
}

@Test func splitZoomRootKeepsItsLayoutAndCollapsesTheRest() {
    // (a | b) / c with the zoom root on split (a | b).
    let ab = SplitID(20)
    let rootSplit = SplitID(21)
    let tree = PaneNode.split(
        id: rootSplit, axis: .vertical, ratio: 0.5,
        first: .split(id: ab, axis: .horizontal, ratio: 0.5, first: .leaf(PaneID(1)), second: .leaf(PaneID(2))),
        second: .leaf(PaneID(3)))
    var tab = TabLayout(id: 1, title: "t", focused: PaneID(1), root: tree)
    tab.zoomRoot = .split(ab)
    #expect(tab.zoomed)
    #expect(tree.collapsedAxis(of: PaneID(1), zoomed: .split(ab)) == nil)
    #expect(tree.collapsedAxis(of: PaneID(2), zoomed: .split(ab)) == nil)
    #expect(tree.collapsedAxis(of: PaneID(3), zoomed: .split(ab)) == .vertical)

    let area = CGRect(x: 0, y: 0, width: 800, height: 600)
    let laid = tree.zoomedLayout(in: area, gap: 1, strip: 25, zoomed: .split(ab))
    #expect(laid.panes == [
        PaneNode.PlacedPane(pane: PaneID(1), rect: CGRect(x: 0, y: 0, width: 399.5, height: 574), collapsed: nil),
        PaneNode.PlacedPane(pane: PaneID(2), rect: CGRect(x: 400.5, y: 0, width: 399.5, height: 574), collapsed: nil),
        PaneNode.PlacedPane(pane: PaneID(3), rect: CGRect(x: 0, y: 575, width: 800, height: 25), collapsed: .vertical),
    ])
    #expect(laid.dividers == [
        PaneNode.PlacedDivider(split: rootSplit, axis: .vertical, rect: CGRect(x: 0, y: 574, width: 800, height: 1),
                               splitRect: area, draggable: false),
        PaneNode.PlacedDivider(split: ab, axis: .horizontal, rect: CGRect(x: 399.5, y: 0, width: 1, height: 574),
                               splitRect: CGRect(x: 0, y: 0, width: 800, height: 574), draggable: true),
    ])

    let noStrip = tree.zoomedLayout(in: area, gap: 1, strip: 0, zoomed: .split(ab))
    #expect(noStrip.panes == [
        PaneNode.PlacedPane(pane: PaneID(1), rect: CGRect(x: 0, y: 0, width: 399.5, height: 600), collapsed: nil),
        PaneNode.PlacedPane(pane: PaneID(2), rect: CGRect(x: 400.5, y: 0, width: 399.5, height: 600), collapsed: nil),
    ])
    #expect(noStrip.dividers == [
        PaneNode.PlacedDivider(split: ab, axis: .horizontal, rect: CGRect(x: 399.5, y: 0, width: 1, height: 600),
                               splitRect: area, draggable: true),
    ])
}

/// The tree above with pane 9 pinned at the bottom (or the top) of the window, as the core
/// sends it: the outermost split of the tab.
private func pinnedTab(id: UInt64 = 1, focused: UInt64 = 2, own: PaneNode = PaneNode(flat: flat)!,
                       atTop: Bool = false, pinned: PaneNode = .leaf(PaneID(9))) -> TabLayout {
    return TabLayout(id: id, title: "t", focused: PaneID(focused), root: .split(
        id: SplitID(99), axis: .vertical, ratio: atTop ? 0.3 : 0.7,
        first: atTop ? pinned : own, second: atTop ? own : pinned))
}

@Test func thePinnedPaneIsDockedNextToTheTab() {
    let own = PaneNode(flat: flat)!
    let bottom = pinnedTab().visible(pinned: [PaneID(9)])
    #expect(bottom.own == own)
    #expect(bottom.dock == PinnedDock(root: .leaf(PaneID(9)), split: SplitID(99), axis: .vertical, ratio: 0.7, isFirst: false))
    let top = pinnedTab(atTop: true).visible(pinned: [PaneID(9)])
    #expect(top.own == own)
    #expect(top.dock == PinnedDock(root: .leaf(PaneID(9)), split: SplitID(99), axis: .vertical, ratio: 0.3, isFirst: true))
    // Only the outermost split docks: a pane deeper in the tree, or no pinned pane, is the
    // tab's own.
    #expect(pinnedTab().visible(pinned: [PaneID(2)]).dock == nil)
    #expect(pinnedTab().visible(pinned: [PaneID(2)]).own == pinnedTab().root)
    #expect(pinnedTab().visible(pinned: []).own == pinnedTab().root)
    #expect(PaneNode.leaf(PaneID(9)).undocking([PaneID(9)]) == nil)
}

@Test func zoomKeepsThePinnedPane() {
    // The focus is in the pinned pane, the zoomed pane is another one.
    var tab = pinnedTab(focused: 9)
    tab.zoomRoot = .pane(PaneID(3))
    let visible = tab.visible(pinned: [PaneID(9)])
    #expect(visible.own == PaneNode(flat: flat)!)
    #expect(visible.dock?.root == .leaf(PaneID(9)))
    #expect(visible.dock?.split == SplitID(99))
}

@Test func aPinnedPaneBelongsToTheActiveTab() {
    let first = pinnedTab(id: 1, focused: 2)
    let second = pinnedTab(id: 2, focused: 9, own: .leaf(PaneID(4)))
    var window = WindowLayout(id: 1, activeTab: 1, fontSize: 13, pinned: [PaneID(9)], tabs: [first, second])
    #expect(window.panes == Set([1, 2, 3, 4, 9].map { PaneID($0) }))
    #expect(window.tab(of: PaneID(9))?.id == 2)
    #expect(window.tab(of: PaneID(3))?.id == 1)
    #expect(window.tab(of: PaneID(7)) == nil)
    #expect(window.panes(of: first) == [1, 2, 3].map { PaneID($0) })
    #expect(window.panes(of: second) == [PaneID(4), PaneID(9)])
    window.activeTab = 0
    #expect(window.tab(of: PaneID(9))?.id == 1)
    #expect(window.panes(of: first) == [1, 2, 3, 9].map { PaneID($0) })
    #expect(window.panes(of: second) == [PaneID(4)])
}

@Test func zoomAndTabIndicatorsIncludeEveryPinnedMember() {
    let group = PaneNode.split(id: SplitID(88), axis: .horizontal, ratio: 0.4,
                               first: .leaf(PaneID(9)), second: .leaf(PaneID(10)))
    let other = pinnedTab(id: 2, focused: 4, own: .leaf(PaneID(4)), pinned: group)
    var active = pinnedTab(focused: 10, pinned: group)
    active.zoomRoot = .pane(PaneID(3))
    let window = WindowLayout(id: 1, activeTab: 0, fontSize: 13, pinned: group.panes, tabs: [active, other])
    let visible = active.visible(pinned: group.panes)
    #expect(visible.own == PaneNode(flat: flat)!)
    #expect(visible.dock?.root == group)
    #expect(window.unfocusedPanes == [PaneID(1), PaneID(2), PaneID(3), PaneID(9)])
    #expect(window.panes(of: other) == [PaneID(4)])
    #expect(window.tab(of: PaneID(10))?.id == active.id)
}

@Test func panesNextToTheFocusedOneAreUnfocused() {
    func ids(_ raw: UInt64...) -> Set<PaneID> { Set(raw.map { PaneID($0) }) }
    let split = TabLayout(id: 1, title: "t", focused: PaneID(2), root: PaneNode(flat: flat)!)
    let single = TabLayout(id: 2, title: "t", focused: PaneID(4), root: .leaf(PaneID(4)))
    var window = WindowLayout(id: 1, activeTab: 0, fontSize: 13, tabs: [split, single])
    #expect(window.unfocusedPanes == ids(1, 3))
    // Zoomed split tabs keep collapsed siblings visible: unfocused panes dim, focused does not.
    window.tabs[0].zoomRoot = .pane(PaneID(2))
    #expect(window.unfocusedPanes == ids(1, 3))

    // With a pinned pane: it is unfocused unless the active tab's focus is in it, and other
    // tabs do not decide about it.
    window = WindowLayout(id: 1, activeTab: 1, fontSize: 13, pinned: [PaneID(9)], tabs: [
        pinnedTab(id: 1, focused: 2), pinnedTab(id: 2, focused: 9, own: .leaf(PaneID(4))),
    ])
    #expect(window.unfocusedPanes == ids(1, 3, 4))
    window.tabs[1].focused = PaneID(4)
    #expect(window.unfocusedPanes == ids(1, 3, 9))
    // Zoomed next to the pinned pane: collapsed siblings and the unfocused side dim.
    window.activeTab = 0
    window.tabs[0].zoomRoot = .pane(PaneID(2))
    #expect(window.unfocusedPanes == ids(1, 3, 9))
    window.tabs[0].focused = PaneID(9)
    #expect(window.unfocusedPanes == ids(1, 2, 3))
}

@Test func divideSplitsAtRatio() {
    let (a, b) = PaneNode.divide(CGRect(x: 0, y: 0, width: 100, height: 40), axis: .horizontal, ratio: 0.25)
    #expect(a.width == 25)
    #expect(b.minX == 25)
    #expect(b.width == 75)
}
