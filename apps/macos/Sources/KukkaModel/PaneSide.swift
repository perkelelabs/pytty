import CoreGraphics

/// A side of a pane: where a pane dragged by its title bar goes when dropped on another
/// (`kukka_app_move_pane`).
public enum PaneSide: Sendable, Equatable, CaseIterable {
    case left, right, up, down

    /// The side of a pane of `size` that `point` (top-left origin) is nearest to, relative
    /// to the pane's size. The core's rule (`PaneRect::drop_side`), ties included: left,
    /// right, up, down.
    public static func nearest(to point: CGPoint, in size: CGSize) -> PaneSide {
        let fx = size.width > 0 ? point.x / size.width : 0.5
        let fy = size.height > 0 ? point.y / size.height : 0.5
        var best = (distance: fx, side: PaneSide.left)
        for candidate in [(1 - fx, PaneSide.right), (fy, .up), (1 - fy, .down)] where candidate.0 < best.distance {
            best = candidate
        }
        return best.side
    }

    /// The half of `rect` (top-left origin) a pane dropped on this side takes.
    public func half(of rect: CGRect) -> CGRect {
        switch self {
        case .left: PaneNode.divide(rect, axis: .horizontal, ratio: 0.5).0
        case .right: PaneNode.divide(rect, axis: .horizontal, ratio: 0.5).1
        case .up: PaneNode.divide(rect, axis: .vertical, ratio: 0.5).0
        case .down: PaneNode.divide(rect, axis: .vertical, ratio: 0.5).1
        }
    }
}
