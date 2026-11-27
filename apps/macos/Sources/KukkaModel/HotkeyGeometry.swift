import CoreGraphics

/// Rectangles of the hotkey window. The size comes from the core (`kukka_app_hotkey_frame`,
/// ADR 0001), which has the rule for all platforms; what is left for the frontend is the
/// change of coordinates and the frame the panel slides from. Rectangles use AppKit screen
/// coordinates (origin bottom-left) unless a function says otherwise.
public enum HotkeyGeometry {
    /// A rectangle between AppKit's coordinates and the core's (origin at the top left of
    /// the primary screen, y grows down). The same function turns it back.
    public static func flip(_ rect: CGRect, primaryHeight: CGFloat) -> CGRect {
        CGRect(x: rect.minX, y: primaryHeight - rect.maxY, width: rect.width, height: rect.height)
    }

    /// The frame the panel slides in from and back to: its shown frame moved out of the
    /// edge of `position`. Equal to `shown` when the panel does not slide: at the centre
    /// or full screen, and when the moved frame would show on another screen (`others`, the
    /// frames of the other screens), which touches that edge.
    public static func hidden(of shown: CGRect, position: String, others: [CGRect] = []) -> CGRect {
        let hidden: CGRect
        switch position {
        case "bottom": hidden = shown.offsetBy(dx: 0, dy: -shown.height)
        case "left": hidden = shown.offsetBy(dx: -shown.width, dy: 0)
        case "right": hidden = shown.offsetBy(dx: shown.width, dy: 0)
        case "center", "fullscreen": return shown
        default: hidden = shown.offsetBy(dx: 0, dy: shown.height) // top
        }
        let overlaps = others.contains {
            let common = $0.intersection(hidden)
            return !common.isNull && common.width > 0 && common.height > 0
        }
        return overlaps ? shown : hidden
    }
}
