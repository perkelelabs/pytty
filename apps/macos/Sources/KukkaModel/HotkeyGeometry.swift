import CoreGraphics

/// Where the hotkey window sits on a screen and where it slides in from (`[hotkey]`
/// `position` and `size`). Rectangles use AppKit screen coordinates (origin bottom-left).
/// The frame is the core's rule (`kukka_core::hotkey_frame`, the cases of
/// `crates/kukka-core/src/hotkey_frame/cases.json`), as on Windows and Linux: the share of
/// the visible frame, with the sizes and the offsets from its top-left corner rounded half
/// away from zero.
public enum HotkeyGeometry {
    /// - Parameters:
    ///   - position: `top`, `bottom`, `left`, `right`, `center` or `fullscreen`.
    ///   - percent: share of the visible frame it covers (height for top and bottom, width
    ///     for left and right, both for center).
    ///   - visible: the screen's visible frame (without menu bar and Dock).
    ///   - full: the screen's whole frame.
    /// - Returns: the frame when shown, and the frame it slides from (equal when it does not
    ///   slide).
    public static func frames(position: String, percent: Double, visible: CGRect, full: CGRect)
        -> (shown: CGRect, hidden: CGRect) {
        let p = min(max(percent, 10), 100) / 100
        let w = (visible.width * p).rounded(), h = (visible.height * p).rounded()
        switch position {
        case "bottom":
            let shown = CGRect(x: visible.minX, y: visible.minY, width: visible.width, height: h)
            return (shown, shown.offsetBy(dx: 0, dy: -h))
        case "left":
            let shown = CGRect(x: visible.minX, y: visible.minY, width: w, height: visible.height)
            return (shown, shown.offsetBy(dx: -w, dy: 0))
        case "right":
            let shown = CGRect(x: visible.maxX - w, y: visible.minY, width: w, height: visible.height)
            return (shown, shown.offsetBy(dx: w, dy: 0))
        case "center":
            // The offsets count from the top-left corner, as in the core.
            let left = ((visible.width - w) / 2).rounded()
            let top = ((visible.height - h) / 2).rounded()
            let shown = CGRect(x: visible.minX + left, y: visible.maxY - top - h, width: w, height: h)
            return (shown, shown)
        case "fullscreen":
            return (full, full)
        default: // top
            let shown = CGRect(x: visible.minX, y: visible.maxY - h, width: visible.width, height: h)
            return (shown, shown.offsetBy(dx: 0, dy: h))
        }
    }
}
