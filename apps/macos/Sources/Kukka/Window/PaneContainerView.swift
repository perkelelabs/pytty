import AppKit
import KukkaModel

/// Displays a `PaneNode` tree. Rebuilt from the model on every structural change; the
/// terminal views themselves are reused so their layers and sessions survive.
final class PaneContainerView: NSView {
    /// Divider drags report back here; the owner writes the ratio into the model.
    var onRatioChange: ((NodePath, Double) -> Void)?

    override var isFlipped: Bool { true }

    func show(_ root: PaneNode, views: [PaneID: NSView]) {
        subviews.forEach { $0.removeFromSuperview() }
        let content = build(root, path: [], views: views)
        content.frame = bounds
        content.autoresizingMask = [.width, .height]
        addSubview(content)
    }

    private func build(_ node: PaneNode, path: NodePath, views: [PaneID: NSView]) -> NSView {
        switch node {
        case .leaf(let id):
            let view = views[id] ?? NSView()
            view.removeFromSuperview()
            return view
        case .split(let axis, let ratio, let first, let second):
            let split = PaneSplitView(axis: axis, ratio: ratio,
                                      first: build(first, path: path + [.first], views: views),
                                      second: build(second, path: path + [.second], views: views))
            split.onRatioChange = { [weak self] ratio in self?.onRatioChange?(path, ratio) }
            return split
        }
    }
}

/// Two panes and a native-looking divider: hairline in the separator colour, wider hit area,
/// resize cursor. Lays out by ratio so the model, not AppKit autoresizing, owns the sizes.
final class PaneSplitView: NSView {
    let axis: SplitAxis
    private(set) var ratio: Double
    private let first: NSView
    private let second: NSView
    private let divider = DividerView()
    var onRatioChange: ((Double) -> Void)?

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
        setRatio(min(max(r, PaneTree.minRatio), 1 - PaneTree.minRatio))
    }

    private func setRatio(_ r: Double) {
        ratio = r
        needsLayout = true
        onRatioChange?(r)
    }
}

private final class DividerView: NSView {
    var axis: SplitAxis = .horizontal
    var onDrag: ((NSPoint) -> Void)?
    var onDoubleClick: (() -> Void)?

    override var isFlipped: Bool { true }

    override func draw(_ dirtyRect: NSRect) {
        NSColor.separatorColor.setFill()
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
