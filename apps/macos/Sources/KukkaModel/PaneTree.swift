import CoreGraphics

/// Identifies one terminal pane. Stable for the pane's lifetime; mirrors the core's pane id.
public struct PaneID: Hashable, Sendable, CustomStringConvertible {
    public let raw: UInt64
    public init(_ raw: UInt64) { self.raw = raw }
    public var description: String { "pane\(raw)" }
}

/// How the two children of a split are arranged.
public enum SplitAxis: Sendable, Equatable {
    /// Side by side, the divider is vertical.
    case horizontal
    /// Stacked, the divider is horizontal.
    case vertical
}

public enum Direction: Sendable, CaseIterable {
    case left, right, up, down

    var axis: SplitAxis { self == .left || self == .right ? .horizontal : .vertical }
    /// The new or neighbouring pane comes after the current one (right / below).
    var isForward: Bool { self == .right || self == .down }
}

public enum Side: Sendable, Equatable {
    case first, second
}

/// Address of a node: the sides taken from the root.
public typealias NodePath = [Side]

public indirect enum PaneNode: Equatable, Sendable {
    case leaf(PaneID)
    case split(axis: SplitAxis, ratio: Double, first: PaneNode, second: PaneNode)

    public var panes: [PaneID] {
        switch self {
        case .leaf(let id): [id]
        case .split(_, _, let first, let second): first.panes + second.panes
        }
    }

    func contains(_ pane: PaneID) -> Bool { path(to: pane) != nil }

    func path(to pane: PaneID) -> NodePath? {
        switch self {
        case .leaf(let id):
            return id == pane ? [] : nil
        case .split(_, _, let first, let second):
            if let p = first.path(to: pane) { return [.first] + p }
            if let p = second.path(to: pane) { return [.second] + p }
            return nil
        }
    }

    subscript(path: NodePath) -> PaneNode? {
        guard let side = path.first else { return self }
        guard case .split(_, _, let first, let second) = self else { return nil }
        return (side == .first ? first : second)[Array(path.dropFirst())]
    }

    /// Returns a copy with the node at `path` replaced by `transform(node)`.
    func replacing(_ path: NodePath, with transform: (PaneNode) -> PaneNode) -> PaneNode {
        guard let side = path.first else { return transform(self) }
        guard case .split(let axis, let ratio, let first, let second) = self else { return self }
        let rest = Array(path.dropFirst())
        return side == .first
            ? .split(axis: axis, ratio: ratio, first: first.replacing(rest, with: transform), second: second)
            : .split(axis: axis, ratio: ratio, first: first, second: second.replacing(rest, with: transform))
    }

    func layout(in rect: CGRect, into frames: inout [PaneID: CGRect]) {
        switch self {
        case .leaf(let id):
            frames[id] = rect
        case .split(let axis, let ratio, let first, let second):
            let (a, b) = Self.divide(rect, axis: axis, ratio: ratio)
            first.layout(in: a, into: &frames)
            second.layout(in: b, into: &frames)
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

/// The split layout of one tab: a binary tree of panes plus focus and zoom state.
///
/// This is the view-side shape of the core's layout model. Views are rebuilt from it;
/// they never own layout decisions themselves.
public struct PaneTree: Equatable, Sendable {
    public private(set) var root: PaneNode
    public private(set) var focused: PaneID
    /// When set, only this pane is shown, filling the whole tab.
    public private(set) var zoomed: PaneID?

    public static let minRatio = 0.05

    public init(pane: PaneID) {
        root = .leaf(pane)
        focused = pane
    }

    public var panes: [PaneID] { root.panes }

    public mutating func focus(_ pane: PaneID) {
        guard root.contains(pane) else { return }
        focused = pane
        if zoomed != nil, zoomed != pane { zoomed = nil }
    }

    /// Splits `pane`, placing `newPane` in `direction` from it, and focuses the new pane.
    public mutating func split(_ pane: PaneID, direction: Direction, newPane: PaneID) {
        guard let path = root.path(to: pane), !root.contains(newPane) else { return }
        root = root.replacing(path) { old in
            let new = PaneNode.leaf(newPane)
            return direction.isForward
                ? .split(axis: direction.axis, ratio: 0.5, first: old, second: new)
                : .split(axis: direction.axis, ratio: 0.5, first: new, second: old)
        }
        zoomed = nil
        focused = newPane
    }

    /// Removes `pane`, collapsing its parent split. Returns false when it is the last pane
    /// (the caller then closes the tab).
    @discardableResult
    public mutating func remove(_ pane: PaneID) -> Bool {
        guard let path = root.path(to: pane), let side = path.last else { return false }
        let parentPath = Array(path.dropLast())
        guard case .split(_, _, let first, let second)? = root[parentPath] else { return false }
        let sibling = side == .first ? second : first
        let wasFocused = focused == pane
        root = root.replacing(parentPath) { _ in sibling }
        if zoomed == pane { zoomed = nil }
        if wasFocused {
            // Focus the sibling pane that was closest to the removed one.
            let candidates = sibling.panes
            focused = side == .first ? candidates.first! : candidates.last!
        }
        return true
    }

    /// Sets the ratio of the split at `path`, clamped so no pane collapses.
    public mutating func setRatio(at path: NodePath, _ ratio: Double) {
        guard case .split? = root[path] else { return }
        let clamped = min(max(ratio, Self.minRatio), 1 - Self.minRatio)
        root = root.replacing(path) { node in
            guard case .split(let axis, _, let first, let second) = node else { return node }
            return .split(axis: axis, ratio: clamped, first: first, second: second)
        }
    }

    /// Resets every split to an even ratio.
    public mutating func equalize() {
        func eq(_ node: PaneNode) -> PaneNode {
            guard case .split(let axis, _, let first, let second) = node else { return node }
            return .split(axis: axis, ratio: 0.5, first: eq(first), second: eq(second))
        }
        root = eq(root)
    }

    public mutating func toggleZoom() {
        zoomed = zoomed == nil && panes.count > 1 ? focused : nil
    }

    /// The node actually displayed: the zoomed pane alone, or the whole tree.
    public var visibleRoot: PaneNode {
        if let zoomed { return .leaf(zoomed) }
        return root
    }

    /// Pane frames in `rect` using a top-left origin.
    public func frames(in rect: CGRect) -> [PaneID: CGRect] {
        var frames: [PaneID: CGRect] = [:]
        root.layout(in: rect, into: &frames)
        return frames
    }

    /// The pane adjacent to `pane` in `direction`, chosen geometrically: among panes whose
    /// edge touches ours and that overlap on the other axis, the one with the most overlap;
    /// ties go to the top-most, then left-most pane so the result is deterministic.
    public func neighbor(of pane: PaneID, _ direction: Direction) -> PaneID? {
        let frames = frames(in: CGRect(x: 0, y: 0, width: 1, height: 1))
        guard let from = frames[pane] else { return nil }
        let eps = 1e-9
        var best: (id: PaneID, overlap: Double, rect: CGRect)?
        for (id, r) in frames where id != pane {
            let touches: Bool
            let overlap: Double
            switch direction {
            case .left:
                touches = abs(r.maxX - from.minX) < eps
                overlap = min(r.maxY, from.maxY) - max(r.minY, from.minY)
            case .right:
                touches = abs(r.minX - from.maxX) < eps
                overlap = min(r.maxY, from.maxY) - max(r.minY, from.minY)
            case .up:
                touches = abs(r.maxY - from.minY) < eps
                overlap = min(r.maxX, from.maxX) - max(r.minX, from.minX)
            case .down:
                touches = abs(r.minY - from.maxY) < eps
                overlap = min(r.maxX, from.maxX) - max(r.minX, from.minX)
            }
            guard touches, overlap > eps else { continue }
            if let b = best {
                let better = overlap > b.overlap + eps
                    || (abs(overlap - b.overlap) <= eps && (r.minY, r.minX) < (b.rect.minY, b.rect.minX))
                if !better { continue }
            }
            best = (id, overlap, r)
        }
        return best?.id
    }

    /// The next (or previous) pane in reading order, wrapping around.
    public func cycle(from pane: PaneID, forward: Bool) -> PaneID {
        let all = panes
        guard let i = all.firstIndex(of: pane) else { return pane }
        return all[(i + (forward ? 1 : all.count - 1)) % all.count]
    }
}
