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

@Test func zoomShowsOnlyTheFocusedPane() {
    let tab = TabLayout(id: 1, title: "t", focused: PaneID(2), zoomed: true, root: PaneNode(flat: flat)!)
    #expect(tab.visibleRoot == .leaf(PaneID(2)))
}

@Test func divideSplitsAtRatio() {
    let (a, b) = PaneNode.divide(CGRect(x: 0, y: 0, width: 100, height: 40), axis: .horizontal, ratio: 0.25)
    #expect(a.width == 25)
    #expect(b.minX == 25)
    #expect(b.width == 75)
}

@Test func shellQuoting() {
    #expect(ShellEscape.quote("/tmp/a b/it's") == "/tmp/a\\ b/it\\'s")
    #expect(ShellEscape.quote("plain/path-1.txt") == "plain/path-1.txt")
    #expect(ShellEscape.quotePaths(["a", "b c"]) == "a b\\ c")
}
