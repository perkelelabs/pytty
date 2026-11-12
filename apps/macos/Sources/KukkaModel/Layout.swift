import CoreGraphics

// Swift mirror of the core's window snapshot (kukka-core owns the layout model; this is
// only its shape, decoded from the flat C arrays of `kukka_app_snapshot`).

public struct PaneID: Hashable, Sendable, CustomStringConvertible {
    public let raw: UInt64
    public init(_ raw: UInt64) { self.raw = raw }
    public var description: String { "pane\(raw)" }
}

public struct SplitID: Hashable, Sendable {
    public let raw: UInt64
    public init(_ raw: UInt64) { self.raw = raw }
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
    public var pane: PaneID
    /// The divider between the pinned pane and the tabs.
    public var split: SplitID
    public var axis: SplitAxis
    public var ratio: Double
    /// The pinned pane is the first part (left / top); otherwise the tab is.
    public var isFirst: Bool

    public init(pane: PaneID, split: SplitID, axis: SplitAxis, ratio: Double, isFirst: Bool) {
        self.pane = pane
        self.split = split
        self.axis = axis
        self.ratio = ratio
        self.isFirst = isFirst
    }
}

extension PaneNode {
    /// Takes the window's pinned pane off a tab's tree: the tab's own part and how the pane
    /// is docked. Nil when `pane` is not one side of the outermost split.
    public func undocking(_ pane: PaneID) -> (own: PaneNode, dock: PinnedDock)? {
        guard case .split(let id, let axis, let ratio, let first, let second) = self else { return nil }
        for (side, other, isFirst) in [(first, second, true), (second, first, false)] where side == .leaf(pane) {
            return (other, PinnedDock(pane: pane, split: id, axis: axis, ratio: ratio, isFirst: isFirst))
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
    /// The pane filling the tab's part while zoomed. Not always `focused`: the focus can be
    /// in the pinned pane.
    public var zoomedPane: PaneID?
    /// Each pane of the tab shows a title bar (the core decides, `window.pane_title_bars`).
    public var titleBars: Bool
    /// The split tree, the window's pinned pane included.
    public var root: PaneNode

    public init(id: UInt64, title: String, focused: PaneID, zoomedPane: PaneID? = nil, titleBars: Bool = false,
                root: PaneNode) {
        self.titleBars = titleBars
        self.id = id
        self.title = title
        self.focused = focused
        self.zoomedPane = zoomedPane
        self.root = root
    }

    public var zoomed: Bool { zoomedPane != nil }

    /// What is on screen: the tab's own panes (only the zoomed one while zoomed) and how the
    /// window's pinned pane is docked next to them. Zoom never hides the pinned pane.
    public func visible(pinned: PaneID?) -> (own: PaneNode, dock: PinnedDock?) {
        let parts = pinned.flatMap(root.undocking)
        return (zoomedPane.map(PaneNode.leaf) ?? parts?.own ?? root, parts?.dock)
    }
}

public struct WindowLayout: Sendable, Equatable {
    public var id: UInt64
    public var activeTab: Int
    public var fontSize: Double
    /// The pane shown in every tab (`pin_pane`): part of every tab's tree, on screen in the
    /// active one.
    public var pinned: PaneID?
    public var tabs: [TabLayout]

    public init(id: UInt64, activeTab: Int, fontSize: Double, pinned: PaneID? = nil, tabs: [TabLayout]) {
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
        pane == pinned ? active : tabs.first { $0.root.panes.contains(pane) }
    }

    /// The panes a tab stands for (its indicator, its title): its own, and the pinned pane
    /// only in the active tab, so one pane never marks every tab.
    public func panes(of tab: TabLayout) -> [PaneID] {
        tab.root.panes.filter { $0 != pinned || tab.id == active?.id }
    }

    /// Panes shown next to the pane their tab's focus is in (`window.dim_inactive_panes`).
    /// A pane alone on screen is never one: a tab with one pane, or a zoomed one, unless
    /// the pinned pane is next to it.
    public var unfocusedPanes: Set<PaneID> {
        var result = Set<PaneID>()
        for tab in tabs {
            let (own, dock) = tab.visible(pinned: pinned)
            var shown = own.panes
            guard shown.count + (dock == nil ? 0 : 1) > 1 else { continue }
            if let dock, tab.id == active?.id { shown.append(dock.pane) }
            result.formUnion(shown.filter { $0 != tab.focused })
        }
        return result
    }
}
