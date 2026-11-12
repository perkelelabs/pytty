import CoreGraphics
import Testing
@testable import KukkaModel

/// The same cases as the core's `PaneRect::drop_side` test (a 200x100 pane), in the pane's
/// own coordinates.
@Test func dropSideIsTheNearestEdgeRelativeToThePanesSize() {
    let size = CGSize(width: 200, height: 100)
    #expect(PaneSide.nearest(to: CGPoint(x: 10, y: 50), in: size) == .left)
    #expect(PaneSide.nearest(to: CGPoint(x: 190, y: 50), in: size) == .right)
    #expect(PaneSide.nearest(to: CGPoint(x: 100, y: 5), in: size) == .up)
    #expect(PaneSide.nearest(to: CGPoint(x: 100, y: 95), in: size) == .down)
    // Relative, not absolute: 30 points from the left edge is 15% of the width, 20 points
    // from the top is 20% of the height.
    #expect(PaneSide.nearest(to: CGPoint(x: 30, y: 20), in: size) == .left)
    #expect(PaneSide.nearest(to: CGPoint(x: 50, y: 20), in: size) == .up)
}

@Test func dropSideTiesGoInTheCoresOrder() {
    let size = CGSize(width: 200, height: 100)
    // The centre is as far from every edge: left, then right, up, down.
    #expect(PaneSide.nearest(to: CGPoint(x: 100, y: 50), in: size) == .left)
    #expect(PaneSide.nearest(to: CGPoint(x: 150, y: 25), in: size) == .right)
    #expect(PaneSide.nearest(to: CGPoint(x: 100, y: 25), in: size) == .up)
    // A pane without a size counts as its centre.
    #expect(PaneSide.nearest(to: CGPoint(x: 5, y: 5), in: .zero) == .left)
}

@Test func aDroppedPaneTakesThatHalf() {
    let rect = CGRect(x: 10, y: 20, width: 200, height: 100)
    #expect(PaneSide.left.half(of: rect) == CGRect(x: 10, y: 20, width: 100, height: 100))
    #expect(PaneSide.right.half(of: rect) == CGRect(x: 110, y: 20, width: 100, height: 100))
    #expect(PaneSide.up.half(of: rect) == CGRect(x: 10, y: 20, width: 200, height: 50))
    #expect(PaneSide.down.half(of: rect) == CGRect(x: 10, y: 70, width: 200, height: 50))
}
