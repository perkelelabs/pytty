import CoreGraphics

// Swift mirror of the core's window snapshot (pytty-core owns the layout model; this is
// only its shape, decoded from the flat C arrays of `pytty_app_snapshot`).

public struct PaneID: Hashable, Sendable, CustomStringConvertible {
    public let raw: UInt64
    public init(_ raw: UInt64) { self.raw = raw }
    public var description: String { "pane\(raw)" }
}

public struct SplitID: Hashable, Sendable, CustomStringConvertible {
    public let raw: UInt64
    public init(_ raw: UInt64) { self.raw = raw }
    public var description: String { "split\(raw)" }
}

/// The node of a tab's split tree that fills most of the area while zoomed: a single pane
/// or a split subtree (whose internal layout and draggable dividers stay active).
public enum ZoomRoot: Hashable, Sendable, CustomStringConvertible {
    case pane(PaneID)
    case split(SplitID)

    public var description: String {
        switch self {
        case .pane(let id): "\(id)"
        case .split(let id): "\(id)"
        }
    }
}

public enum SplitAxis: Sendable, Equatable {
    /// Side by side, the divider is vertical.
    case horizontal
    /// Stacked, the divider is horizontal.
    case vertical
}

public indirect enum PaneNode: Equatable, Sendable {
    case leaf(PaneID)
    case split(id: SplitID, axis: SplitAxis, ratio: Double, first: PaneNode, second: PaneNode)

    public var panes: [PaneID] {
        switch self {
        case .leaf(let id): [id]
        case .split(_, _, _, let first, let second): first.panes + second.panes
        }
    }

    public func contains(_ pane: PaneID) -> Bool {
        switch self {
        case .leaf(let id): id == pane
        case .split(_, _, _, let first, let second): first.contains(pane) || second.contains(pane)
        }
    }

    public func hasSplit(_ target: SplitID) -> Bool {
        switch self {
        case .leaf: false
        case .split(let id, _, _, let first, let second):
            id == target || first.hasSplit(target) || second.hasSplit(target)
        }
    }

    public func isZoomRoot(_ zoom: ZoomRoot) -> Bool {
        switch (self, zoom) {
        case (.leaf(let a), .pane(let b)): a == b
        case (.split(let a, _, _, _, _), .split(let b)): a == b
        default: false
        }
    }

    public func contains(_ zoom: ZoomRoot) -> Bool {
        switch zoom {
        case .pane(let pane): contains(pane)
        case .split(let split): hasSplit(split)
        }
    }

    /// The subtree that is `zoom`, or nil when `zoom` is not in this tree.
    public func zoomNode(_ zoom: ZoomRoot) -> PaneNode? {
        if isZoomRoot(zoom) { return self }
        switch self {
        case .leaf: return nil
        case .split(_, _, _, let first, let second):
            return first.zoomNode(zoom) ?? second.zoomNode(zoom)
        }
    }

    /// Panes this node spans along `axis` when stacked/divided along it (mirrors `Node::weight`).
    public func weight(along axis: SplitAxis) -> CGFloat {
        switch self {
        case .leaf: 1
        case .split(_, let splitAxis, _, let first, let second) where splitAxis == axis:
            first.weight(along: axis) + second.weight(along: axis)
        case .split(_, _, _, let first, let second):
            max(first.weight(along: axis), second.weight(along: axis))
        }
    }

    /// The axis along which `target` is collapsed when `zoomed` is the zoom root in this tree
    /// (`.vertical` = horizontal bar, `.horizontal` = vertical strip), or nil for panes inside
    /// `zoomed` or when nothing is zoomed. Mirrors `Node::collapsed_axis`.
    public func collapsedAxis(of target: PaneID, zoomed: ZoomRoot?) -> SplitAxis? {
        guard let zoomed, !isZoomRoot(zoomed),
              case .split(_, let axis, _, let first, let second) = self else { return nil }
        if first.contains(zoomed) {
            return second.contains(target) ? axis : first.collapsedAxis(of: target, zoomed: zoomed)
        }
        if second.contains(zoomed) {
            return first.contains(target) ? axis : second.collapsedAxis(of: target, zoomed: zoomed)
        }
        return nil
    }

    /// How many collapsed pane layers sit outside `zoomed` along `axis`.
    public func collapsedWeight(zoomed: ZoomRoot, along axis: SplitAxis) -> CGFloat {
        guard !isZoomRoot(zoomed),
              case .split(_, let splitAxis, _, let first, let second) = self else { return 0 }
        if first.contains(zoomed) {
            let own: CGFloat = splitAxis == axis ? second.weight(along: axis) : 0
            return own + first.collapsedWeight(zoomed: zoomed, along: axis)
        }
        if second.contains(zoomed) {
            let own: CGFloat = splitAxis == axis ? first.weight(along: axis) : 0
            return own + second.collapsedWeight(zoomed: zoomed, along: axis)
        }
        return 0
    }

    /// Splits `rect` at `ratio`; the first part is the left / top one (top-left origin).
    public static func divide(_ rect: CGRect, axis: SplitAxis, ratio: Double) -> (CGRect, CGRect) {
        switch axis {
        case .horizontal:
            let w = rect.width * ratio
            return (CGRect(x: rect.minX, y: rect.minY, width: w, height: rect.height),
                    CGRect(x: rect.minX + w, y: rect.minY, width: rect.width - w, height: rect.height))
        case .vertical:
            let h = rect.height * ratio
            return (CGRect(x: rect.minX, y: rect.minY, width: rect.width, height: h),
                    CGRect(x: rect.minX, y: rect.minY + h, width: rect.width, height: rect.height - h))
        }
    }

    /// One pane placed by `zoomedLayout`.
    public struct PlacedPane: Equatable, Sendable {
        public let pane: PaneID
        public let rect: CGRect
        public let collapsed: SplitAxis?

        public init(pane: PaneID, rect: CGRect, collapsed: SplitAxis?) {
            self.pane = pane
            self.rect = rect
            self.collapsed = collapsed
        }
    }

    /// One divider placed by `zoomedLayout` (mirrors `DividerRect` in `pytty-core`).
    public struct PlacedDivider: Equatable, Sendable {
        public let split: SplitID
        public let axis: SplitAxis
        public let rect: CGRect
        public let splitRect: CGRect
        public let draggable: Bool

        public init(split: SplitID, axis: SplitAxis, rect: CGRect, splitRect: CGRect, draggable: Bool) {
            self.split = split
            self.axis = axis
            self.rect = rect
            self.splitRect = splitRect
            self.draggable = draggable
        }
    }

    /// Lay out this split tree with the `zoomed` root laid out normally (with draggable
    /// dividers inside it) and sibling subtrees collapsed to thin strips of `strip` points
    /// (capped so the zoom root keeps at least 55% of each dimension). With `strip <= 0`,
    /// only the zoom root subtree is laid out over `area`. Mirrors `Tab::rects` in `pytty-core`.
    public func zoomedLayout(in area: CGRect, gap: CGFloat, strip: CGFloat,
                             zoomed: ZoomRoot) -> (panes: [PlacedPane], dividers: [PlacedDivider]) {
        func effectiveStrip(total: CGFloat, layers: CGFloat) -> CGFloat {
            guard layers > 0, strip > 0 else { return 0 }
            let budget = max(0, total * 0.45 - layers * gap)
            return max(0, min(strip, budget / layers))
        }
        func splitAt(_ rect: CGRect, axis: SplitAxis, firstLen: CGFloat) -> (CGRect, CGRect, CGRect) {
            switch axis {
            case .horizontal:
                let usable = max(0, rect.width - gap)
                let a = min(max(0, firstLen), usable)
                let b = max(0, usable - a)
                return (CGRect(x: rect.minX, y: rect.minY, width: a, height: rect.height),
                        CGRect(x: rect.maxX - b, y: rect.minY, width: b, height: rect.height),
                        CGRect(x: rect.minX + a, y: rect.minY, width: gap, height: rect.height))
            case .vertical:
                let usable = max(0, rect.height - gap)
                let a = min(max(0, firstLen), usable)
                let b = max(0, usable - a)
                return (CGRect(x: rect.minX, y: rect.minY, width: rect.width, height: a),
                        CGRect(x: rect.minX, y: rect.maxY - b, width: rect.width, height: b),
                        CGRect(x: rect.minX, y: rect.minY + a, width: rect.width, height: gap))
            }
        }
        var panes: [PlacedPane] = []
        var dividers: [PlacedDivider] = []

        func placeNormal(_ node: PaneNode, in rect: CGRect) {
            switch node {
            case .leaf(let id):
                panes.append(PlacedPane(pane: id, rect: rect, collapsed: nil))
            case .split(let id, let axis, let ratio, let first, let second):
                let len = axis == .horizontal ? rect.width : rect.height
                let firstLen = max(0, (len - gap) * ratio)
                let (a, b, div) = splitAt(rect, axis: axis, firstLen: firstLen)
                dividers.append(PlacedDivider(split: id, axis: axis, rect: div, splitRect: rect, draggable: true))
                placeNormal(first, in: a)
                placeNormal(second, in: b)
            }
        }

        if strip <= 0 {
            if let node = zoomNode(zoomed) { placeNormal(node, in: area) }
            return (panes, dividers)
        }

        let stripH = effectiveStrip(total: area.width, layers: collapsedWeight(zoomed: zoomed, along: .horizontal))
        let stripV = effectiveStrip(total: area.height, layers: collapsedWeight(zoomed: zoomed, along: .vertical))

        func placeCollapsed(_ node: PaneNode, in rect: CGRect, axis collapsedAxis: SplitAxis) {
            switch node {
            case .leaf(let id):
                panes.append(PlacedPane(pane: id, rect: rect, collapsed: collapsedAxis))
            case .split(let id, let axis, let ratio, let first, let second):
                let len = axis == .horizontal ? rect.width : rect.height
                let firstLen: CGFloat
                if axis == collapsedAxis {
                    let wf = first.weight(along: axis)
                    let ws = second.weight(along: axis)
                    let totalGaps = max(0, wf + ws - 1) * gap
                    let perLayer = max(0, len - totalGaps) / (wf + ws)
                    firstLen = wf * perLayer + max(0, wf - 1) * gap
                } else {
                    firstLen = max(0, (len - gap) * ratio)
                }
                let (a, b, div) = splitAt(rect, axis: axis, firstLen: firstLen)
                dividers.append(PlacedDivider(split: id, axis: axis, rect: div, splitRect: rect, draggable: false))
                placeCollapsed(first, in: a, axis: collapsedAxis)
                placeCollapsed(second, in: b, axis: collapsedAxis)
            }
        }

        func placeZoomed(_ node: PaneNode, in rect: CGRect) {
            if node.isZoomRoot(zoomed) {
                placeNormal(node, in: rect)
                return
            }
            switch node {
            case .leaf(let id):
                panes.append(PlacedPane(pane: id, rect: rect, collapsed: nil))
            case .split(let id, let axis, _, let first, let second):
                let s = axis == .horizontal ? stripH : stripV
                let len = axis == .horizontal ? rect.width : rect.height
                let usable = max(0, len - gap)
                let firstHas = first.contains(zoomed)
                let collapsedNode = firstHas ? second : first
                let layers = collapsedNode.weight(along: axis)
                let collapsedLen = min(usable, max(0, layers * s + max(0, layers - 1) * gap))
                let firstLen = firstHas ? max(0, usable - collapsedLen) : collapsedLen
                let (a, b, div) = splitAt(rect, axis: axis, firstLen: firstLen)
                dividers.append(PlacedDivider(split: id, axis: axis, rect: div, splitRect: rect, draggable: false))
                if firstHas {
                    placeZoomed(first, in: a)
                    placeCollapsed(second, in: b, axis: axis)
                } else {
                    placeCollapsed(first, in: a, axis: axis)
                    placeZoomed(second, in: b)
                }
            }
        }

        placeZoomed(self, in: area)
        return (panes, dividers)
    }
}

/// One entry of the core's pre-order node array.
public struct FlatLayoutNode: Sendable, Equatable {
    /// Non-zero for a leaf.
    public var pane: UInt64
    /// Non-zero for a split.
    public var split: UInt64
    public var axis: SplitAxis
    public var ratio: Double
    public var first: Int
    public var second: Int

    public init(pane: UInt64 = 0, split: UInt64 = 0, axis: SplitAxis = .horizontal,
                ratio: Double = 0.5, first: Int = 0, second: Int = 0) {
        self.pane = pane
        self.split = split
        self.axis = axis
        self.ratio = ratio
        self.first = first
        self.second = second
    }
}

extension PaneNode {
    /// Rebuilds the tree from the core's pre-order array (root at index 0). Nil when the
    /// array is malformed (empty, index out of range, or a cycle).
    public init?(flat nodes: [FlatLayoutNode]) {
        func build(_ i: Int, depth: Int) -> PaneNode? {
            guard nodes.indices.contains(i), depth <= nodes.count else { return nil }
            let n = nodes[i]
            if n.pane != 0 { return .leaf(PaneID(n.pane)) }
            guard let first = build(n.first, depth: depth + 1),
                  let second = build(n.second, depth: depth + 1) else { return nil }
            return .split(id: SplitID(n.split), axis: n.axis, ratio: n.ratio, first: first, second: second)
        }
        guard let root = build(0, depth: 0) else { return nil }
        self = root
    }
}

/// How a window's pinned pane (`pin_pane`) sits next to a tab: the core sends it as the
/// outermost split of every tab's tree.
public struct PinnedDock: Sendable, Equatable {
    public var root: PaneNode
    /// The divider between the pinned pane and the tabs.
    public var split: SplitID
    public var axis: SplitAxis
    public var ratio: Double
    /// The pinned pane is the first part (left / top); otherwise the tab is.
    public var isFirst: Bool

    public init(root: PaneNode, split: SplitID, axis: SplitAxis, ratio: Double, isFirst: Bool) {
        self.root = root
        self.split = split
        self.axis = axis
        self.ratio = ratio
        self.isFirst = isFirst
    }
}

extension PaneNode {
    /// Separates the pinned subtree from a tab by the visual order of its leaves.
    public func undocking(_ pinned: [PaneID]) -> (own: PaneNode, dock: PinnedDock)? {
        guard case .split(let id, let axis, let ratio, let first, let second) = self else { return nil }
        for (side, other, isFirst) in [(first, second, true), (second, first, false)] where side.panes == pinned {
            return (other, PinnedDock(root: side, split: id, axis: axis, ratio: ratio, isFirst: isFirst))
        }
        return nil
    }
}

public struct TabLayout: Sendable, Equatable {
    public var id: UInt64
    public var title: String
    /// The pane with the focus: the window's pinned pane when the focus is there (in the
    /// active tab only).
    public var focused: PaneID
    /// The zoom root filling the tab's part while zoomed: a single pane or a split group.
    public var zoomRoot: ZoomRoot?
    /// The zoomed pane when the zoom root is a single pane (used by tmux tabs).
    public var zoomedPane: PaneID? {
        if case .pane(let id) = zoomRoot { id } else { nil }
    }
    /// Each pane of the tab shows a title bar (the core decides, `window.pane_title_bars`).
    public var titleBars: Bool
    /// The split tree, the window's pinned pane included.
    public var root: PaneNode

    public init(id: UInt64, title: String, focused: PaneID, zoomRoot: ZoomRoot? = nil, titleBars: Bool = false,
                root: PaneNode) {
        self.titleBars = titleBars
        self.id = id
        self.title = title
        self.focused = focused
        self.zoomRoot = zoomRoot
        self.root = root
    }

    public var zoomed: Bool { zoomRoot != nil }

    /// What is on screen: the tab's own panes (sibling panes stay visible as thin strips
    /// while zoomed) and how the window's pinned pane is docked next to them. Zoom never
    /// hides the pinned pane.
    public func visible(pinned: [PaneID]) -> (own: PaneNode, dock: PinnedDock?) {
        let parts = pinned.isEmpty ? nil : root.undocking(pinned)
        return (parts?.own ?? root, parts?.dock)
    }
}

public struct WindowLayout: Sendable, Equatable {
    public var id: UInt64
    public var activeTab: Int
    public var fontSize: Double
    /// The pane shown in every tab (`pin_pane`): part of every tab's tree, on screen in the
    /// active one.
    public var pinned: [PaneID]
    public var tabs: [TabLayout]

    public init(id: UInt64, activeTab: Int, fontSize: Double, pinned: [PaneID] = [], tabs: [TabLayout]) {
        self.id = id
        self.activeTab = activeTab
        self.fontSize = fontSize
        self.pinned = pinned
        self.tabs = tabs
    }

    public var panes: Set<PaneID> { Set(tabs.flatMap(\.root.panes)) }

    public var active: TabLayout? { tabs.indices.contains(activeTab) ? tabs[activeTab] : nil }

    /// The tab a pane is seen in: its own, or the active one for the pinned pane.
    public func tab(of pane: PaneID) -> TabLayout? {
        pinned.contains(pane) ? active : tabs.first { $0.root.panes.contains(pane) }
    }

    /// The panes a tab stands for (its indicator, its title): its own, and the pinned pane
    /// only in the active tab, so one pane never marks every tab.
    public func panes(of tab: TabLayout) -> [PaneID] {
        tab.root.panes.filter { !pinned.contains($0) || tab.id == active?.id }
    }

    /// Panes shown next to the pane their tab's focus is in (`window.dim_inactive_panes`).
    /// A single-pane tab never dims unless a pinned pane is next to it; zoomed split tabs
    /// keep their collapsed siblings visible, so the unfocused ones dim.
    public var unfocusedPanes: Set<PaneID> {
        var result = Set<PaneID>()
        for tab in tabs {
            let (own, dock) = tab.visible(pinned: pinned)
            var shown = own.panes
            guard shown.count + (dock == nil ? 0 : 1) > 1 else { continue }
            if let dock, tab.id == active?.id { shown.append(contentsOf: dock.root.panes) }
            result.formUnion(shown.filter { $0 != tab.focused })
        }
        return result
    }
}
