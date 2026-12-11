import Foundation

/// Shortcut labels as macOS writes them with glyphs (`⌃F`, `⇧⌘↩`, from the core).
public enum KeyLabel {
    private static let words: [Character: String] = [
        "\u{2303}": "Control", "\u{2325}": "Option", "\u{21e7}": "Shift", "\u{2318}": "Command",
        "\u{21a9}": "Return", "\u{21e5}": "Tab", "\u{238b}": "Escape", "\u{232b}": "Delete",
        "\u{2326}": "Forward Delete", "\u{2190}": "Left Arrow", "\u{2192}": "Right Arrow",
        "\u{2191}": "Up Arrow", "\u{2193}": "Down Arrow", "\u{21de}": "Page Up", "\u{21df}": "Page Down",
        "\u{2196}": "Home", "\u{2198}": "End",
    ]

    /// The label as words for a screen reader: `⌃F` is "Control F", `⇧⌘↩` "Shift Command
    /// Return". Other characters stay as they are.
    public static func spoken(_ label: String) -> String {
        label.map { words[$0].map { "\($0) " } ?? String($0) }.joined().trimmingCharacters(in: .whitespaces)
    }
}
