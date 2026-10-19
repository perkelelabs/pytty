import AppKit
import KukkaCore
import KukkaModel

// VoiceOver: the pane is a read-only text area whose value is the visible screen. Lines are
// terminal rows; the insertion point is the cursor; the selection is the core's selection
// located on screen.

extension TerminalView {
    /// The visible screen as of the last frame.
    var accessibleText: AccessibleText {
        guard let surface, let raw = kukka_surface_text(surface) else { return AccessibleText("") }
        defer { kukka_string_free(raw) }
        return AccessibleText(String(cString: raw))
    }

    /// The cursor cell from the surface metrics.
    private var cursorCell: (row: Int, column: Int)? {
        guard let m = metrics, m.cell_width > 0 else { return nil }
        return (Int((m.cursor_y - m.padding) / m.cell_height), Int((m.cursor_x - m.padding) / m.cell_width))
    }

    override func isAccessibilityElement() -> Bool { true }
    override func accessibilityRole() -> NSAccessibility.Role? { .textArea }
    override func accessibilityRoleDescription() -> String? { "terminal" }
    override func accessibilityLabel() -> String? { "terminal" }
    override func isAccessibilityEnabled() -> Bool { true }
    override func accessibilityValue() -> Any? { accessibleText.text }
    override func accessibilityNumberOfCharacters() -> Int { accessibleText.length }

    override func accessibilityVisibleCharacterRange() -> NSRange {
        NSRange(location: 0, length: accessibleText.length)
    }

    override func accessibilitySelectedText() -> String? { core.selectionText(pane) ?? "" }

    override func accessibilitySelectedTextRange() -> NSRange {
        let text = accessibleText
        if let selection = core.selectionText(pane), let range = text.range(of: selection) { return range }
        // No selection: an empty range at the cursor (the insertion point).
        guard let cursor = cursorCell else { return NSRange(location: 0, length: 0) }
        return NSRange(location: text.offset(row: cursor.row, column: cursor.column), length: 0)
    }

    override func accessibilityInsertionPointLineNumber() -> Int {
        cursorCell?.row ?? 0
    }

    override func accessibilityLine(for index: Int) -> Int { accessibleText.line(for: index) }
    override func accessibilityRange(forLine line: Int) -> NSRange { accessibleText.range(forLine: line) }

    override func accessibilityString(for range: NSRange) -> String? {
        let text = accessibleText.text as NSString
        guard range.location != NSNotFound, NSMaxRange(range) <= text.length else { return nil }
        return text.substring(with: range)
    }

    override func accessibilityAttributedString(for range: NSRange) -> NSAttributedString? {
        accessibilityString(for: range).map { NSAttributedString(string: $0) }
    }

    /// Screen rectangle of a range: from its first character's cell to the end of the line
    /// (or its last character's cell when it ends on the same line).
    override func accessibilityFrame(for range: NSRange) -> NSRect {
        guard let m = metrics else { return NSAccessibility.screenRect(fromView: self, rect: bounds) }
        let text = accessibleText
        let start = text.position(of: range.location)
        let end = text.position(of: NSMaxRange(range))
        let s = scale
        let cw = Double(m.cell_width) / s, ch = Double(m.cell_height) / s, pad = Double(m.padding) / s
        let x = pad + Double(start.column) * cw
        let width = end.row == start.row ? max(cw, Double(end.column - start.column) * cw) : bounds.width - x
        let height = Double(end.row - start.row + 1) * ch
        let rect = NSRect(x: x, y: pad + Double(start.row) * ch, width: width, height: height)
        return NSAccessibility.screenRect(fromView: self, rect: rect)
    }

    override func accessibilityRange(for point: NSPoint) -> NSRange {
        guard let m = metrics, let window else { return NSRange(location: 0, length: 0) }
        let local = convert(window.convertPoint(fromScreen: point), from: nil)
        let s = scale
        let row = Int((local.y - Double(m.padding) / s) / (Double(m.cell_height) / s))
        let column = Int((local.x - Double(m.padding) / s) / (Double(m.cell_width) / s))
        return NSRange(location: accessibleText.offset(row: row, column: column), length: 1)
    }

    /// New output: let VoiceOver know (at most a few times a second). The time check comes
    /// first; asking whether VoiceOver runs is not free.
    func announceOutputChanged() {
        let now = ProcessInfo.processInfo.systemUptime
        guard now - lastAccessibilityAnnouncement > 0.25 else { return }
        lastAccessibilityAnnouncement = now
        guard NSWorkspace.shared.isVoiceOverEnabled else { return }
        NSAccessibility.post(element: self, notification: .valueChanged)
    }
}
