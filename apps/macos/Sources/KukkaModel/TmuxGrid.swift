import CoreGraphics

/// A rectangle of terminal cells.
public struct CellRect: Equatable, Sendable {
    public var col: Int
    public var row: Int
    public var cols: Int
    public var rows: Int

    public init(col: Int, row: Int, cols: Int, rows: Int) {
        self.col = col
        self.row = row
        self.cols = cols
        self.rows = rows
    }
}

/// Cell size and padding of the panes' views, in device pixels, and the backing scale.
public struct CellMetrics: Equatable, Sendable {
    public var cellWidth: Int
    public var cellHeight: Int
    public var padding: Int
    public var scale: Double

    public init(cellWidth: Int, cellHeight: Int, padding: Int, scale: Double) {
        self.cellWidth = cellWidth
        self.cellHeight = cellHeight
        self.padding = padding
        self.scale = scale
    }
}

/// A tab showing a tmux window, laid out as tmux lays it out: each pane's cells, with
/// tmux's one-cell borders between them (core `tmux_cells`). Views placed from it have
/// exactly the grids of tmux's panes, so the core never has to ask tmux for another size
/// after a split (zsh would print its "%" mark on the resize).
public struct TmuxGrid: Equatable, Sendable {
    /// The whole tab, borders included.
    public var cols: Int
    public var rows: Int
    public var panes: [PaneID: CellRect]

    public init(cols: Int, rows: Int, panes: [PaneID: CellRect]) {
        self.cols = cols
        self.rows = rows
        self.panes = panes
    }

    /// Whether views can be placed on the cells: a view's padding must fit into the
    /// border cell next to it, or it would cover its neighbour's text.
    public func fits(_ m: CellMetrics) -> Bool {
        m.cellWidth > 0 && m.cellHeight > 0 && m.padding <= m.cellWidth && m.padding <= m.cellHeight
    }

    /// Each pane's view frame in points, top-left origin, within `bounds`: its grid starts
    /// on its first cell, and it is exactly as big as its cells plus padding. Panes on the
    /// right or bottom edge take the rest of `bounds`, so a bigger window still shows the
    /// core that there is room (and tmux grows the window).
    public func frames(in bounds: CGRect, metrics m: CellMetrics) -> [PaneID: CGRect] {
        panes.mapValues { r in
            let x = bounds.minX + Double(r.col * m.cellWidth) / m.scale
            let y = bounds.minY + Double(r.row * m.cellHeight) / m.scale
            let w = r.col + r.cols >= cols ? bounds.maxX - x : Double(r.cols * m.cellWidth + 2 * m.padding) / m.scale
            let h = r.row + r.rows >= rows ? bounds.maxY - y : Double(r.rows * m.cellHeight + 2 * m.padding) / m.scale
            return CGRect(x: x, y: y, width: max(0, w), height: max(0, h))
        }
    }

    /// A split's divider: the middle of tmux's border cells between its two sides.
    public struct Divider: Equatable, Sendable {
        public var split: SplitID
        public var axis: SplitAxis
        /// The hairline, in points (one point thick).
        public var line: CGRect
        /// The split's whole area in points, to turn a drag into the split's ratio.
        public var area: CGRect
    }

    /// The dividers of `root`'s splits (`frames` places the panes around them).
    public func dividers(of root: PaneNode, in bounds: CGRect, metrics m: CellMetrics) -> [Divider] {
        var out: [Divider] = []
        func extent(_ node: PaneNode) -> CellRect? {
            let rects = node.panes.compactMap { panes[$0] }
            guard let first = rects.first else { return nil }
            let minCol = rects.map(\.col).min() ?? first.col, minRow = rects.map(\.row).min() ?? first.row
            let maxCol = rects.map { $0.col + $0.cols }.max() ?? 0, maxRow = rects.map { $0.row + $0.rows }.max() ?? 0
            return CellRect(col: minCol, row: minRow, cols: maxCol - minCol, rows: maxRow - minRow)
        }
        // Cell edges in points from the tab's top-left, grids starting after the padding.
        func x(_ col: Int) -> Double { bounds.minX + Double(m.padding + col * m.cellWidth) / m.scale }
        func y(_ row: Int) -> Double { bounds.minY + Double(m.padding + row * m.cellHeight) / m.scale }
        func visit(_ node: PaneNode) {
            guard case .split(let id, let axis, _, let first, let second) = node,
                  let all = extent(node), let a = extent(first) else { return }
            // On the tab's outer edges the split reaches the edge of the view, like the
            // dividers of other tabs.
            let left = all.col == 0 ? bounds.minX : x(all.col), top = all.row == 0 ? bounds.minY : y(all.row)
            let right = all.col + all.cols >= cols ? bounds.maxX : x(all.col + all.cols)
            let bottom = all.row + all.rows >= rows ? bounds.maxY : y(all.row + all.rows)
            let area = CGRect(x: left, y: top, width: right - left, height: bottom - top)
            let line: CGRect
            switch axis {
            case .horizontal:
                let border = a.col + a.cols
                let mid = ((x(border) + x(border + 1)) / 2 * m.scale).rounded() / m.scale
                line = CGRect(x: mid, y: area.minY, width: 1, height: area.height)
            case .vertical:
                let border = a.row + a.rows
                let mid = ((y(border) + y(border + 1)) / 2 * m.scale).rounded() / m.scale
                line = CGRect(x: area.minX, y: mid, width: area.width, height: 1)
            }
            out.append(Divider(split: id, axis: axis, line: line, area: area))
            visit(first)
            visit(second)
        }
        visit(root)
        return out
    }
}
