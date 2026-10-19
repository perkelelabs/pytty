import CoreGraphics

/// Where the hotkey window sits on a screen and where it slides in from (`[hotkey]`
/// `position` and `size`). Rectangles use AppKit screen coordinates (origin bottom-left).
public enum HotkeyGeometry {
    /// - Parameters:
    ///   - position: `top`, `bottom`, `left`, `right`, `center` or `fullscreen`.
    ///   - percent: share of the screen it covers (height for top and bottom, width for left
    ///     and right, both for center).
    ///   - visible: the screen's visible frame (without menu bar and Dock).
    ///   - full: the screen's whole frame.
    /// - Returns: the frame when shown, and the frame it slides from (equal when it does not
    ///   slide).
    public static func frames(position: String, percent: Double, visible: CGRect, full: CGRect)
        -> (shown: CGRect, hidden: CGRect) {
        let p = min(max(percent, 10), 100) / 100
        switch position {
        case "bottom":
            let h = (full.height * p).rounded()
            let shown = CGRect(x: visible.minX, y: visible.minY, width: visible.width, height: min(h, visible.height))
            return (shown, shown.offsetBy(dx: 0, dy: -shown.height))
        case "left":
            let w = (full.width * p).rounded()
            let shown = CGRect(x: visible.minX, y: visible.minY, width: min(w, visible.width), height: visible.height)
            return (shown, shown.offsetBy(dx: -shown.width, dy: 0))
        case "right":
            let w = (full.width * p).rounded()
            let shown = CGRect(x: visible.maxX - min(w, visible.width), y: visible.minY,
                               width: min(w, visible.width), height: visible.height)
            return (shown, shown.offsetBy(dx: shown.width, dy: 0))
        case "center":
            let w = (visible.width * p).rounded(), h = (visible.height * p).rounded()
            let shown = CGRect(x: visible.midX - w / 2, y: visible.midY - h / 2, width: w, height: h)
            return (shown, shown)
        case "fullscreen":
            return (full, full)
        default: // top
            let h = (full.height * p).rounded()
            let shown = CGRect(x: visible.minX, y: visible.maxY - min(h, visible.height),
                               width: visible.width, height: min(h, visible.height))
            return (shown, shown.offsetBy(dx: 0, dy: shown.height))
        }
    }
}
