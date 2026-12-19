import CoreGraphics
import Testing
@testable import PyTTYModel

/// Two panes side by side as tmux makes them in a 100-column window: 49 + border + 50.
private let grid = TmuxGrid(cols: 100, rows: 30, panes: [
    PaneID(1): CellRect(col: 0, row: 0, cols: 49, rows: 30),
    PaneID(2): CellRect(col: 50, row: 0, cols: 50, rows: 30),
])
/// 8 x 16 px cells, 4 px padding, 2x.
private let metrics = CellMetrics(cellWidth: 8, cellHeight: 16, padding: 4, scale: 2)
private let root = PaneNode.split(id: SplitID(7), axis: .horizontal, ratio: 0.5, first: .leaf(PaneID(1)), second: .leaf(PaneID(2)))

@Test func viewsHaveExactlyTheirPanesGrids() {
    // The window is exactly the tab's size: 100 cells plus padding.
    let bounds = CGRect(x: 0, y: 0, width: (100 * 8 + 8) / 2, height: (30 * 16 + 8) / 2)
    let frames = grid.frames(in: bounds, metrics: metrics)
    let left = frames[PaneID(1)]!, right = frames[PaneID(2)]!
    // Pixels inside a view minus padding, divided by the cell: the core's grid.
    #expect(Int((left.width * 2 - 8) / 8) == 49)
    #expect(Int((right.width * 2 - 8) / 8) == 50)
    // The right pane's grid starts on cell 50, one border cell after the left's last.
    #expect(right.minX * 2 + 4 == CGFloat(4 + 50 * 8))
    #expect(Int((left.height * 2 - 8) / 16) == 30)
}

@Test func edgePanesTakeTheExtraRoom() {
    let bounds = CGRect(x: 0, y: 0, width: 600, height: 400)
    let frames = grid.frames(in: bounds, metrics: metrics)
    #expect(frames[PaneID(2)]!.maxX == 600)
    #expect(frames[PaneID(1)]!.maxY == 400)
    // An inner edge stays on the cells.
    #expect(frames[PaneID(1)]!.width == CGFloat(49 * 8 + 8) / 2)
}

@Test func dividerSitsInTheBorderCell() {
    let bounds = CGRect(x: 0, y: 0, width: 600, height: 400)
    let divider = grid.dividers(of: root, in: bounds, metrics: metrics).first!
    #expect(divider.split == SplitID(7))
    // Border cell 49 spans pixels 4 + 392 ..< 4 + 400: its middle is pixel 400, 200 pt.
    #expect(divider.line.minX == 200)
    #expect(divider.area.minX == 0 && divider.area.maxX == 600)
    #expect(divider.line.minY == 0 && divider.line.maxY == 400)
}

@Test func paddingWiderThanACellDoesNotFit() {
    #expect(grid.fits(metrics))
    #expect(!grid.fits(CellMetrics(cellWidth: 8, cellHeight: 16, padding: 10, scale: 2)))
}
