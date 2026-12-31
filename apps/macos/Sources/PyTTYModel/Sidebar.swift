/// The tab windows of the space that hid that the tabs of the space that shows take (ADR
/// 0035): the first `count` of `free` (in native tab order). The selected window, the one on
/// screen, is always taken: it replaces the last one taken when it is not among them, so a
/// space change never takes the window on screen away.
public func adoptTabWindows<ID: Equatable>(free: [ID], selected: ID?, count: Int) -> [ID] {
    var taken = Array(free.prefix(max(0, count)))
    if let selected, free.contains(selected), !taken.contains(selected), !taken.isEmpty {
        taken[taken.count - 1] = selected
    }
    return taken
}

/// The width of the sidebar of a window, in points (as on Linux, `docs/linux.md`).
public enum SidebarWidth {
    /// The narrowest the sidebar shows.
    public static let minimum = 140.0
    /// The panes keep at least this width next to it.
    public static let panes = 240.0
    /// The line between the sidebar and the panes.
    public static let separator = 1.0

    /// The width that shows in a window `rootWidth` wide: the saved width, at most what
    /// leaves the panes their width, at least the minimum. The saved width stays, so it comes
    /// back when the window is wide again.
    public static func shown(saved: Double, rootWidth: Double) -> Double {
        max(minimum, min(saved, rootWidth - separator - panes))
    }
}

/// The heights of one list section (heading + rows) of the sidebar, in points.
/// Mirrors `Extent` in `apps/linux/src/ui/sidebar_lists.rs`.
public struct SidebarSectionExtent: Equatable, Sendable {
    /// Height of the first row; 0 with no rows.
    public var row: Double
    /// Height of the section heading.
    public var heading: Double
    /// Height of the heading and the first `SidebarSplitLayout.leastRows` rows (or placeholder).
    public var least: Double
    /// Height of the heading and all rows (or placeholder).
    public var natural: Double

    public init(row: Double, heading: Double, least: Double, natural: Double) {
        self.row = row
        self.heading = heading
        self.least = least
        self.natural = natural
    }
}

/// Vertical split between the spaces list (top) and the agents list (bottom) of the sidebar.
/// Mirrors `apps/linux/src/ui/sidebar_lists.rs`.
public enum SidebarSplitLayout {
    /// Height of the separator line between the two lists.
    public static let separator = 1.0
    /// Grab area below the line (the top margin of the `agents` heading).
    public static let grip = 6.0
    /// Minimum number of rows each list keeps visible when room allows.
    public static let leastRows = 2
    /// Empty space rows between the last space row and the divider when no share is saved.
    public static let gapRows = 5

    /// Height of the spaces section with no saved share: natural height plus the 5-row gap.
    public static func defaultTop(_ top: SidebarSectionExtent) -> Double {
        top.natural + Double(gapRows) * top.row
    }

    /// Clamps `wanted` so both lists keep at least their `least` heights.
    public static func keepLeast(height: Double, wanted: Double,
                                 top: SidebarSectionExtent, bottom: SidebarSectionExtent) -> Double {
        max(top.least, min(wanted, height - separator - bottom.least))
    }

    /// Height of the top section (divider Y coordinate) in a sidebar `height` points tall.
    public static func divide(height: Double, share: UInt32?,
                              top: SidebarSectionExtent, bottom: SidebarSectionExtent) -> Double {
        let room = height - separator
        if room < top.least + bottom.least {
            // Too short for two rows in each list: spaces keeps its rows as far as agents
            // keeps its heading.
            return max(0, min(top.least, room - bottom.heading))
        }
        let wanted = share.map { (room * Double($0) / 1000.0).rounded() } ?? defaultTop(top)
        return keepLeast(height: height, wanted: wanted, top: top, bottom: bottom)
    }

    /// Height of the machines section above the other two (ADR 0037): its heading and `rows`,
    /// but never what the two lists need for their `least` heights. 0 with no rows.
    public static func machines(height: Double, heading: Double, rows: [Double],
                                top: SidebarSectionExtent, bottom: SidebarSectionExtent) -> Double {
        guard !rows.isEmpty else { return 0 }
        let room = height - separator - top.least - bottom.least
        return max(0, min(heading + rows.reduce(0, +), room)).rounded(.down)
    }

    /// Share in parts of 1000 for a divider dragged to `y`, clamped to the allowed range.
    public static func share(at y: Double, height: Double,
                             top: SidebarSectionExtent, bottom: SidebarSectionExtent) -> UInt32 {
        let clamped = keepLeast(height: height, wanted: y, top: top, bottom: bottom)
        let room = max(1.0, height - separator)
        return UInt32(max(0, ((clamped * 1000.0 + room / 2.0) / room).rounded(.down)))
    }
}

/// Tracks which selection of sidebar navigation mode was announced to VoiceOver (ADR 0032):
/// the first row gets the mode hint, each newly selected row gets its label, a label change
/// on the same row is not repeated, and a selected row whose label is not in the rows yet
/// (`label == nil`) is announced once its label arrives in a later refresh.
public struct SidebarAnnouncer<Selection: Equatable> {
    private var announced: Selection?

    public init() {}

    /// Returns the announcement to post, or nil when nothing should be spoken.
    public mutating func next(selection: Selection?, label: String?) -> String? {
        guard let selection else {
            announced = nil
            return nil
        }
        guard let label else { return nil }
        let before = announced
        announced = selection
        if before == selection { return nil }
        return before == nil ? "Navigate the sidebar: \(label). Enter goes there, Escape goes back" : label
    }
}

/// Returns the 0-based index of the first non-attention agent row that should have a
/// horizontal tier divider above it, or nil when no divider should show.
///
/// Only in `priority` order, between the last attention row (`Blocked`, `Error`, `Done`)
/// and the first non-attention row (`Working`, `Idle`, `Unknown`). Never before row 0,
/// never after the last row, never when all rows belong to one tier, never in `grouped`
/// order, and never adjacent to a heading row (`nil`).
public func sidebarTierDividerIndex(isPriority: Bool, attention: [Bool?]) -> Int? {
    guard isPriority, attention.count >= 2 else { return nil }
    guard let last = attention.lastIndex(of: true) else { return nil }
    let next = last + 1
    return next < attention.count && attention[next] == false ? next : nil
}

/// Splits `available` points between a leading label (`leadingNatural`) and a trailing label
/// (`trailingNatural`) separated by `gap`. When `trailingNatural <= 0`, leading gets all
/// available width. When both fit with `gap`, trailing gets its natural width and leading gets
/// the rest. When they overflow, the shorter label keeps its natural width if it fits within
/// its share (55% leading, 45% trailing); otherwise both yield width and ellipsize.
public func sidebarCompactRowWidths(
    available: Double,
    leadingNatural: Double,
    trailingNatural: Double,
    gap: Double
) -> (leading: Double, trailing: Double) {
    let avail = max(0, available)
    if trailingNatural <= 0 {
        return (avail, 0)
    }
    let usable = max(0, avail - gap)
    if usable <= 0 {
        return (0, 0)
    }
    if leadingNatural + trailingNatural <= usable {
        return (usable - trailingNatural, trailingNatural)
    }
    let leadingShare = (usable * 0.55).rounded(.down)
    let trailingShare = usable - leadingShare
    if leadingNatural <= leadingShare {
        return (leadingNatural, usable - leadingNatural)
    }
    if trailingNatural <= trailingShare {
        return (usable - trailingNatural, trailingNatural)
    }
    return (leadingShare, trailingShare)
}
