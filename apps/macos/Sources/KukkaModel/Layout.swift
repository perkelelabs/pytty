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

public struct TabLayout: Sendable, Equatable {
    public var id: UInt64
    public var title: String
    public var focused: PaneID
    public var zoomed: Bool
    public var root: PaneNode

    public init(id: UInt64, title: String, focused: PaneID, zoomed: Bool, root: PaneNode) {
        self.id = id
        self.title = title
        self.focused = focused
        self.zoomed = zoomed
        self.root = root
    }

    /// What is on screen: only the focused pane while zoomed.
    public var visibleRoot: PaneNode { zoomed ? .leaf(focused) : root }
}

public struct WindowLayout: Sendable, Equatable {
    public var id: UInt64
    public var activeTab: Int
    public var fontSize: Double
    public var tabs: [TabLayout]

    public init(id: UInt64, activeTab: Int, fontSize: Double, tabs: [TabLayout]) {
        self.id = id
        self.activeTab = activeTab
        self.fontSize = fontSize
        self.tabs = tabs
    }

    public var panes: Set<PaneID> { Set(tabs.flatMap(\.root.panes)) }
}
