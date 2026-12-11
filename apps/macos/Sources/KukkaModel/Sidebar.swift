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
