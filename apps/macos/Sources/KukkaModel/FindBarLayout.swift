import CoreGraphics

/// The find bar over the top right corner of its pane (ADR 0003): how wide it is and which
/// of its controls fit. The same rule as `apps/windows/src/find_layout.rs`, in points.
public enum FindBarLayout {
    /// The controls after the search field, left to right.
    public enum Control: CaseIterable, Sendable {
        case matchCase, regex, count, navigation, close
    }

    /// Gap between the bar and the top and right edges of the pane.
    public static let margin: Double = 8
    public static let height: Double = 36
    /// The text field keeps at least this width before controls go.
    public static let fieldMin: Double = 100
    /// Space before the first control and after the last one, and between two controls.
    public static let inset: Double = 8
    public static let spacing: Double = 6
    /// The width of the field in the full bar.
    static let fieldPreferred: Double = 160

    public static func width(of control: Control) -> Double {
        switch control {
        case .matchCase, .regex: 30
        case .count: 64
        case .navigation: 60
        case .close: 56
        }
    }

    /// Hidden first to last when the field would get less than `fieldMin`.
    static let dropOrder: [Control] = [.matchCase, .regex, .count, .navigation, .close]

    /// - Returns: the bar width, never more than the pane less the margin on each side, and
    ///   the controls that show.
    public static func compute(paneWidth: Double) -> (width: Double, shown: Set<Control>) {
        func field(_ shown: Set<Control>, in room: Double) -> Double {
            let controls = shown.reduce(0) { $0 + width(of: $1) }
            return room - 2 * inset - controls - spacing * Double(shown.count)
        }
        let full = Set(Control.allCases)
        let preferred = 2 * inset + fieldPreferred + Control.allCases.reduce(0) { $0 + width(of: $1) }
            + spacing * Double(full.count)
        let room = max(1, min(preferred, paneWidth - 2 * margin))
        var shown = full
        for dropped in dropOrder where field(shown, in: room) < fieldMin {
            shown.remove(dropped)
        }
        return (room, shown)
    }

    /// What the bar covers of its pane, in device pixels from the pane's top left corner:
    /// everything right of `left` and above `bottom` (`kukka_app_set_search_cover`).
    public static func cover(bar: CGRect, scale: Double) -> (left: UInt32, bottom: UInt32) {
        (UInt32(max(0, bar.minX * scale).rounded(.down)), UInt32(max(0, bar.maxY * scale).rounded(.up)))
    }
}
