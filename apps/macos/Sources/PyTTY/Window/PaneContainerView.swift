import AppKit
import PyTTYModel

/// Displays a tab's split tree as the core describes it. Rebuilt only when the tree's
/// shape changes; ratio-only changes just relayout. Terminal views are reused, so their
/// layers and renderers survive.
///
/// A window's pinned pane is in every tab's tree but has one view, so every tab keeps a slot
/// for it next to its own panes (`tabArea`), and the tab on screen holds the view
/// (`hostPinned`).
final class PaneContainerView: NSView {
    /// Divider drags report back here; the owner sends the ratio to the core.
    var onRatioChange: ((SplitID, Double) -> Void)?
    /// Theme-aware colour for split dividers (so dividers over dark panes stay dark under a light system).
    var dividerColor: NSColor? {
        didSet {
            guard oldValue != dividerColor else { return }
            applyDividerColor()
        }
    }
    /// The tab's own panes.
    private let tabArea = NSView()
    private var shown: PaneNode?
    private let pinnedSlot = PinnedSlotView()
    private var dock: PinnedDock?

    override var isFlipped: Bool { true }

    /// Shows the tab's own panes (`own`) and, with `dock`, the slot of the window's pinned
    /// pane next to them. With `tmux`, the own panes sit on tmux's cells (a tmux tab). With
    /// `zoomed`, the zoom root expands with its normal layout and sibling subtrees collapse
    /// to thin strips.
    func show(_ own: PaneNode, zoomed: ZoomRoot? = nil, dock: PinnedDock? = nil, views: [PaneID: NSView],
              tmux: (TmuxGrid, CellMetrics)? = nil) {
        show(dock)
        if let (grid, metrics) = tmux {
            shown = nil
            let content = tabArea.subviews.first as? TmuxTabView ?? {
                let view = TmuxTabView()
                view.dividerColor = dividerColor
                view.onRatioChange = { [weak self] split, ratio in self?.onRatioChange?(split, ratio) }
                fill(tabArea, with: view)
                return view
            }()
            content.dividerColor = dividerColor
            content.show(own, views: views, grid: grid, metrics: metrics)
            return
        }
        if let zoomed {
            shown = nil
            let content = tabArea.subviews.first as? ZoomedTabView ?? {
                let view = ZoomedTabView()
                view.dividerColor = dividerColor
                view.onRatioChange = { [weak self] split, ratio in self?.onRatioChange?(split, ratio) }
                fill(tabArea, with: view)
                return view
            }()
            content.dividerColor = dividerColor
            content.show(own, zoomed: zoomed, views: views)
            return
        }
        if let shown, shown.sameShape(as: own), let content = tabArea.subviews.first {
            Self.updateRatios(content, own)
            self.shown = own
            return
        }
        shown = own
        fill(tabArea, with: build(own, views: views))
    }

    /// Takes the pinned pane's view into this tab, out of the tab that showed it. False when
    /// it is here already or this tab has no slot.
    @discardableResult
    func hostPinned(_ view: NSView) -> Bool {
        guard dock != nil, view.superview !== pinnedSlot else { return false }
        fill(pinnedSlot, with: view)
        return true
    }

    /// What an empty slot shows (a tab that is not on screen, or shown by AppKit a moment
    /// before the core selects it): the pinned pane's background, not the window's grey.
    var pinnedBackground: CGColor? {
        get { pinnedSlot.layer?.backgroundColor }
        set { pinnedSlot.layer?.backgroundColor = newValue }
    }

    /// The outer level: the tab's panes alone, or split with the pinned pane's slot.
    private func show(_ dock: PinnedDock?) {
        defer { self.dock = dock }
        if let dock, let old = self.dock, let split = subviews.first as? PaneSplitView,
           (old.split, old.axis, old.isFirst) == (dock.split, dock.axis, dock.isFirst) {
            split.setRatioFromModel(dock.ratio)
            return
        }
        if dock == nil, self.dock == nil, tabArea.superview === self { return }
        guard let dock else { return fill(self, with: tabArea) }
        let split = PaneSplitView(axis: dock.axis, ratio: dock.ratio,
                                  first: dock.isFirst ? pinnedSlot : tabArea,
                                  second: dock.isFirst ? tabArea : pinnedSlot)
        split.dividerColor = dividerColor
        split.onRatioChange = { [weak self] ratio in self?.onRatioChange?(dock.split, ratio) }
        fill(self, with: split)
    }

    /// Makes `content` the only subview of `parent`, following its size.
    private func fill(_ parent: NSView, with content: NSView) {
        for view in parent.subviews where view !== content { view.removeFromSuperview() }
        content.frame = parent.bounds
        content.autoresizingMask = [.width, .height]
        if content.superview !== parent { parent.addSubview(content) }
    }

    private func build(_ node: PaneNode, views: [PaneID: NSView]) -> NSView {
        switch node {
        case .leaf(let id):
            let view = views[id] ?? NSView()
            view.removeFromSuperview()
            return view
        case .split(let id, let axis, let ratio, let first, let second):
            let split = PaneSplitView(axis: axis, ratio: ratio,
                                      first: build(first, views: views),
                                      second: build(second, views: views))
            split.dividerColor = dividerColor
            split.onRatioChange = { [weak self] ratio in self?.onRatioChange?(id, ratio) }
            return split
        }
    }

    private func applyDividerColor() {
        for view in subviews {
            if let split = view as? PaneSplitView { split.dividerColor = dividerColor }
        }
        for view in tabArea.subviews {
            if let split = view as? PaneSplitView { split.dividerColor = dividerColor }
            else if let zoomed = view as? ZoomedTabView { zoomed.dividerColor = dividerColor }
            else if let tmux = view as? TmuxTabView { tmux.dividerColor = dividerColor }
        }
    }

    private static func updateRatios(_ view: NSView, _ node: PaneNode) {
        guard case .split(_, _, let ratio, let first, let second) = node,
              let split = view as? PaneSplitView else { return }
        split.setRatioFromModel(ratio)
        updateRatios(split.first, first)
        updateRatios(split.second, second)
    }
}

private extension PaneNode {
    /// Same panes in the same arrangement; ratios may differ.
    func sameShape(as other: PaneNode) -> Bool {
        switch (self, other) {
        case (.leaf(let a), .leaf(let b)): a == b
        case (.split(let a, let axisA, _, let a1, let a2), .split(let b, let axisB, _, let b1, let b2)):
            a == b && axisA == axisB && a1.sameShape(as: b1) && a2.sameShape(as: b2)
        default: false
        }
    }
}

/// Where a tab shows the window's pinned pane: holds its view while the tab is on screen.
private final class PinnedSlotView: NSView {
    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    override var isFlipped: Bool { true }
}

/// A zoomed tab: the zoom root (a pane or a split group) takes most of the area with its
/// normal layout and draggable dividers, while sibling subtrees stay visible as thin strips
/// (`PaneNode.zoomedLayout`) separated by non-draggable hairlines.
private final class ZoomedTabView: NSView {
    var onRatioChange: ((SplitID, Double) -> Void)?
    var dividerColor: NSColor? {
        didSet {
            guard oldValue != dividerColor else { return }
            draggableDividers.forEach { $0.lineColor = dividerColor }
            needsDisplay = true
        }
    }
    private var root: PaneNode?
    private var zoomed: ZoomRoot?
    private var views: [PaneID: NSView] = [:]
    private var staticDividers: [CGRect] = []
    private var draggableDividers: [DividerView] = []

    override var isFlipped: Bool { true }

    func show(_ root: PaneNode, zoomed: ZoomRoot, views: [PaneID: NSView]) {
        let panes = Set(root.panes)
        let wanted = views.filter { panes.contains($0.key) }
        for view in subviews where !(view is DividerView) && !wanted.values.contains(view) {
            view.removeFromSuperview()
        }
        for view in wanted.values where view.superview !== self {
            view.removeFromSuperview()
            addSubview(view, positioned: .below, relativeTo: draggableDividers.first)
        }
        self.root = root
        self.zoomed = zoomed
        self.views = wanted
        needsLayout = true
    }

    override func layout() {
        super.layout()
        guard let root, let zoomed else { return }
        let scale = window?.backingScaleFactor ?? 2
        func align(_ v: CGFloat) -> CGFloat { (v * scale).rounded() / scale }
        let laid = root.zoomedLayout(in: bounds, gap: PaneSplitView.thickness,
                                     strip: PaneView.barHeight, zoomed: zoomed)
        for placed in laid.panes {
            let x0 = align(placed.rect.minX), y0 = align(placed.rect.minY)
            let x1 = align(placed.rect.maxX), y1 = align(placed.rect.maxY)
            views[placed.pane]?.frame = CGRect(x: x0, y: y0, width: max(0, x1 - x0), height: max(0, y1 - y0))
        }
        staticDividers = laid.dividers.filter { !$0.draggable }.map { d in
            let x0 = align(d.rect.minX), y0 = align(d.rect.minY)
            let x1 = align(d.rect.maxX), y1 = align(d.rect.maxY)
            return CGRect(x: x0, y: y0, width: max(PaneSplitView.thickness, x1 - x0),
                          height: max(PaneSplitView.thickness, y1 - y0))
        }
        let active = laid.dividers.filter(\.draggable)
        while draggableDividers.count < active.count {
            let divider = DividerView()
            divider.lineColor = dividerColor
            addSubview(divider)
            draggableDividers.append(divider)
        }
        while draggableDividers.count > active.count { draggableDividers.removeLast().removeFromSuperview() }
        let s = PaneSplitView.grabSlop, t = PaneSplitView.thickness
        for (view, d) in zip(draggableDividers, active) {
            view.axis = d.axis
            if d.axis == .horizontal {
                let x = align(d.rect.minX), y0 = align(d.rect.minY), y1 = align(d.rect.maxY)
                view.frame = CGRect(x: x - s, y: y0, width: t + 2 * s, height: max(0, y1 - y0))
            } else {
                let y = align(d.rect.minY), x0 = align(d.rect.minX), x1 = align(d.rect.maxX)
                view.frame = CGRect(x: x0, y: y - s, width: max(0, x1 - x0), height: t + 2 * s)
            }
            let split = d.split, axis = d.axis, splitRect = d.splitRect
            view.onDrag = { [weak self] point in
                guard let self else { return }
                let p = self.convert(point, from: nil)
                let r = axis == .horizontal
                    ? (p.x - splitRect.minX) / max(1, splitRect.width)
                    : (p.y - splitRect.minY) / max(1, splitRect.height)
                self.onRatioChange?(split, min(max(r, 0.05), 0.95))
            }
            view.onDoubleClick = { [weak self] in self?.onRatioChange?(split, 0.5) }
            view.needsDisplay = true
            view.window?.invalidateCursorRects(for: view)
        }
        needsDisplay = true
    }

    override func resizeSubviews(withOldSize oldSize: NSSize) {
        needsLayout = true
    }

    override func draw(_ dirtyRect: NSRect) {
        (dividerColor ?? .separatorColor).setFill()
        for line in staticDividers { line.fill() }
    }
}

/// A tmux tab: every pane's view placed on its tmux cells (`TmuxGrid`), the dividers in
/// tmux's border cells. Divider drags still go to the core as split ratios (tmux resizes).
final class TmuxTabView: NSView {
    var onRatioChange: ((SplitID, Double) -> Void)?
    var dividerColor: NSColor? {
        didSet {
            guard oldValue != dividerColor else { return }
            dividers.forEach { $0.lineColor = dividerColor }
        }
    }
    private var root: PaneNode?
    private var grid: TmuxGrid?
    private var metrics: CellMetrics?
    private var views: [PaneID: NSView] = [:]
    private var dividers: [DividerView] = []

    override var isFlipped: Bool { true }

    func show(_ root: PaneNode, views: [PaneID: NSView], grid: TmuxGrid, metrics: CellMetrics) {
        let panes = Set(root.panes)
        let wanted = views.filter { panes.contains($0.key) }
        for view in subviews where !(view is DividerView) && !wanted.values.contains(view) { view.removeFromSuperview() }
        for view in wanted.values where view.superview !== self {
            view.removeFromSuperview()
            addSubview(view, positioned: .below, relativeTo: dividers.first)
        }
        self.root = root
        self.grid = grid
        self.metrics = metrics
        self.views = wanted
        needsLayout = true
    }

    override func layout() {
        super.layout()
        guard let root, let grid, let metrics else { return }
        for (pane, frame) in grid.frames(in: bounds, metrics: metrics) { views[pane]?.frame = frame }
        let lines = grid.dividers(of: root, in: bounds, metrics: metrics)
        while dividers.count < lines.count {
            let divider = DividerView()
            divider.lineColor = dividerColor
            addSubview(divider)
            dividers.append(divider)
        }
        while dividers.count > lines.count { dividers.removeLast().removeFromSuperview() }
        let s = PaneSplitView.grabSlop
        for (view, line) in zip(dividers, lines) {
            view.axis = line.axis
            view.frame = line.axis == .horizontal
                ? CGRect(x: line.line.minX - s, y: line.line.minY, width: line.line.width + 2 * s, height: line.line.height)
                : CGRect(x: line.line.minX, y: line.line.minY - s, width: line.line.width, height: line.line.height + 2 * s)
            view.onDrag = { [weak self] point in
                guard let self else { return }
                let p = self.convert(point, from: nil)
                let r = line.axis == .horizontal
                    ? (p.x - line.area.minX) / max(1, line.area.width)
                    : (p.y - line.area.minY) / max(1, line.area.height)
                self.onRatioChange?(line.split, min(max(r, 0.05), 0.95))
            }
            view.onDoubleClick = { [weak self] in self?.onRatioChange?(line.split, 0.5) }
            view.needsDisplay = true
            view.window?.invalidateCursorRects(for: view)
        }
    }

    override func resizeSubviews(withOldSize oldSize: NSSize) {
        needsLayout = true
    }
}

/// Two panes and a native-looking divider: hairline in the separator colour, wider hit area,
/// resize cursor. Lays out by ratio so the model, not AppKit autoresizing, owns the sizes.
final class PaneSplitView: NSView {
    let axis: SplitAxis
    private(set) var ratio: Double
    let first: NSView
    let second: NSView
    private let divider = DividerView()
    var onRatioChange: ((Double) -> Void)?
    var dividerColor: NSColor? {
        didSet {
            divider.lineColor = dividerColor
            (first as? PaneSplitView)?.dividerColor = dividerColor
            (second as? PaneSplitView)?.dividerColor = dividerColor
        }
    }

    static let thickness: CGFloat = 1
    /// Extra grab area on each side of the hairline.
    static let grabSlop: CGFloat = 3

    init(axis: SplitAxis, ratio: Double, first: NSView, second: NSView) {
        self.axis = axis
        self.ratio = ratio
        self.first = first
        self.second = second
        super.init(frame: .zero)
        divider.axis = axis
        divider.onDrag = { [weak self] point in self?.drag(to: point) }
        divider.onDoubleClick = { [weak self] in self?.setRatio(0.5) }
        addSubview(first)
        addSubview(second)
        addSubview(divider)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    override var isFlipped: Bool { true }

    override func layout() {
        super.layout()
        let (a, b) = PaneNode.divide(bounds, axis: axis, ratio: ratio)
        let t = Self.thickness, s = Self.grabSlop
        // Pixel-align the split so text in both panes stays crisp.
        let scale = window?.backingScaleFactor ?? 2
        func align(_ v: CGFloat) -> CGFloat { (v * scale).rounded() / scale }
        switch axis {
        case .horizontal:
            let x = align(a.maxX - t / 2)
            first.frame = CGRect(x: bounds.minX, y: bounds.minY, width: x - bounds.minX, height: bounds.height)
            second.frame = CGRect(x: x + t, y: bounds.minY, width: max(0, b.maxX - x - t), height: bounds.height)
            divider.frame = CGRect(x: x - s, y: bounds.minY, width: t + 2 * s, height: bounds.height)
        case .vertical:
            let y = align(a.maxY - t / 2)
            first.frame = CGRect(x: bounds.minX, y: bounds.minY, width: bounds.width, height: y - bounds.minY)
            second.frame = CGRect(x: bounds.minX, y: y + t, width: bounds.width, height: max(0, b.maxY - y - t))
            divider.frame = CGRect(x: bounds.minX, y: y - s, width: bounds.width, height: t + 2 * s)
        }
    }

    override func resizeSubviews(withOldSize oldSize: NSSize) {
        needsLayout = true
    }

    private func drag(to pointInWindow: NSPoint) {
        let p = convert(pointInWindow, from: nil)
        let r = axis == .horizontal ? p.x / max(1, bounds.width) : p.y / max(1, bounds.height)
        // Same clamp as the core, so the divider never runs ahead of the model.
        setRatio(min(max(r, 0.05), 0.95))
    }

    private func setRatio(_ r: Double) {
        ratio = r
        needsLayout = true
        onRatioChange?(r)
    }

    func setRatioFromModel(_ r: Double) {
        guard r != ratio else { return }
        ratio = r
        needsLayout = true
    }
}

final class DividerView: NSView {
    var axis: SplitAxis = .horizontal
    var lineColor: NSColor? {
        didSet { if oldValue != lineColor { needsDisplay = true } }
    }
    var onDrag: ((NSPoint) -> Void)?
    var onDoubleClick: (() -> Void)?

    override var isFlipped: Bool { true }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    override func draw(_ dirtyRect: NSRect) {
        (lineColor ?? .separatorColor).setFill()
        let s = PaneSplitView.grabSlop, t = PaneSplitView.thickness
        let line = axis == .horizontal
            ? NSRect(x: s, y: 0, width: t, height: bounds.height)
            : NSRect(x: 0, y: s, width: bounds.width, height: t)
        line.fill()
    }

    override func resetCursorRects() {
        addCursorRect(bounds, cursor: axis == .horizontal ? .resizeLeftRight : .resizeUpDown)
    }

    override func mouseDown(with event: NSEvent) {
        if event.clickCount == 2 { onDoubleClick?() }
    }

    override func mouseDragged(with event: NSEvent) {
        onDrag?(event.locationInWindow)
    }
}
