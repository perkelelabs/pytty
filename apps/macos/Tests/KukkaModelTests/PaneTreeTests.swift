import CoreGraphics
import Testing
@testable import KukkaModel

private let a = PaneID(1), b = PaneID(2), c = PaneID(3), d = PaneID(4)

@Test func splitPlacesNewPaneAndFocusesIt() {
    var t = PaneTree(pane: a)
    t.split(a, direction: .right, newPane: b)
    #expect(t.panes == [a, b])
    #expect(t.focused == b)
    t.split(b, direction: .up, newPane: c)
    #expect(t.panes == [a, c, b])
    guard case .split(.horizontal, _, .leaf(a), .split(.vertical, _, .leaf(c), .leaf(b))) = t.root else {
        Issue.record("unexpected tree \(t.root)")
        return
    }
}

@Test func removeCollapsesParentAndRefocuses() {
    var t = PaneTree(pane: a)
    t.split(a, direction: .right, newPane: b)
    t.split(b, direction: .down, newPane: c)
    var removed = t.remove(c)
    #expect(removed)
    #expect(t.root == .split(axis: .horizontal, ratio: 0.5, first: .leaf(a), second: .leaf(b)))
    #expect(t.focused == b)
    removed = t.remove(b)
    #expect(removed)
    #expect(t.root == .leaf(a))
    #expect(t.focused == a)
    removed = t.remove(a)
    #expect(!removed)
}

@Test func neighborsFollowGeometry() {
    // a | (c over (b | d))
    var t = PaneTree(pane: a)
    t.split(a, direction: .right, newPane: b)
    t.split(b, direction: .up, newPane: c)
    t.split(b, direction: .right, newPane: d)
    #expect(t.neighbor(of: a, .right) == c) // c and b overlap equally; top-most wins
    #expect(t.neighbor(of: b, .left) == a)
    #expect(t.neighbor(of: b, .up) == c)
    #expect(t.neighbor(of: d, .up) == c)
    #expect(t.neighbor(of: d, .left) == b)
    #expect(t.neighbor(of: c, .down) == b)
    #expect(t.neighbor(of: a, .left) == nil)
}

@Test func ratioIsClampedAndFramesFollow() {
    var t = PaneTree(pane: a)
    t.split(a, direction: .down, newPane: b)
    t.setRatio(at: [], 0.0)
    let f = t.frames(in: CGRect(x: 0, y: 0, width: 100, height: 200))
    #expect(abs(f[a]!.height - 200 * PaneTree.minRatio) < 1e-9)
    #expect(f[b]!.minY == f[a]!.maxY)
    t.equalize()
    #expect(t.frames(in: CGRect(x: 0, y: 0, width: 100, height: 200))[a]!.height == 100)
}

@Test func zoomShowsOnlyFocusedPane() {
    var t = PaneTree(pane: a)
    t.toggleZoom()
    #expect(t.zoomed == nil) // nothing to zoom with one pane
    t.split(a, direction: .right, newPane: b)
    t.toggleZoom()
    #expect(t.visibleRoot == .leaf(b))
    t.focus(a)
    #expect(t.zoomed == nil)
    #expect(t.cycle(from: b, forward: true) == a)
    #expect(t.cycle(from: a, forward: false) == b)
}

@Test func keyCodesMapToPhysicalKeys() {
    #expect(Key(macKeyCode: 0x00) == .keyA)
    #expect(Key(macKeyCode: 0x24) == .enter)
    #expect(Key(macKeyCode: 0x7E) == .arrowUp)
    #expect(Key(macKeyCode: 0xFF) == .unidentified)
    #expect(KeyEvent.filteredText("\u{F700}") == nil)
    #expect(KeyEvent.filteredText("\u{1B}") == nil)
    #expect(KeyEvent.filteredText("ø") == "ø")
}

@Test func shellQuoting() {
    #expect(ShellEscape.quote("/tmp/a b/it's") == "/tmp/a\\ b/it\\'s")
    #expect(ShellEscape.quote("plain/path-1.txt") == "plain/path-1.txt")
    #expect(ShellEscape.quotePaths(["a", "b c"]) == "a b\\ c")
}
