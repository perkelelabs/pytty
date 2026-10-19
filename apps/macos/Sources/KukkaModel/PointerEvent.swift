import CoreGraphics

/// Platform-neutral mouse events. Positions are in physical pixels relative to the
/// surface's top-left corner, which is what the core's cell math uses.
public enum MouseButton: Sendable, Equatable {
    case left, right, middle
    /// Extra buttons (4 = back, 5 = forward, ...), numbered like X11.
    case other(Int)
}

public struct MouseButtonEvent: Sendable, Equatable {
    public enum Action: Sendable, Equatable { case press, release }
    public var action: Action
    public var button: MouseButton
    public var position: CGPoint
    public var mods: Modifiers
    /// 1 for a single click, 2 for double, 3 for triple (drives word / line selection).
    public var clickCount: Int

    public init(action: Action, button: MouseButton, position: CGPoint, mods: Modifiers, clickCount: Int) {
        self.action = action
        self.button = button
        self.position = position
        self.mods = mods
        self.clickCount = clickCount
    }
}

public struct ScrollEvent: Sendable, Equatable {
    public enum Momentum: Sendable, Equatable { case none, began, changed, ended }
    /// Deltas in points (precise) or lines (wheel); positive y scrolls content up (towards history).
    public var dx: Double
    public var dy: Double
    /// Trackpad / Magic Mouse pixel-precise deltas rather than wheel lines.
    public var precise: Bool
    public var momentum: Momentum
    public var position: CGPoint
    public var mods: Modifiers

    public init(dx: Double, dy: Double, precise: Bool, momentum: Momentum, position: CGPoint, mods: Modifiers) {
        self.dx = dx
        self.dy = dy
        self.precise = precise
        self.momentum = momentum
        self.position = position
        self.mods = mods
    }
}

/// Pixel size of a surface plus the scale used to get there from points.
public struct SurfaceSize: Sendable, Equatable {
    public var widthPx: UInt32
    public var heightPx: UInt32
    public var scale: Double

    public init(widthPx: UInt32, heightPx: UInt32, scale: Double) {
        self.widthPx = widthPx
        self.heightPx = heightPx
        self.scale = scale
    }

    public static let zero = SurfaceSize(widthPx: 0, heightPx: 0, scale: 1)
}
