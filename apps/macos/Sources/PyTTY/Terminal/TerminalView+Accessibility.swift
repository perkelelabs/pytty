import AppKit
import PyTTYCore
import PyTTYModel

// VoiceOver: the pane is a read-only text area whose value is the visible screen
// (`accessibility_text` from the core: text, row starts, cursor and selection in UTF-16).

extension TerminalView {
    /// The visible screen now, with the core's cursor and selection.
    private var screen: (text: AccessibleText, cursor: Int?, selection: NSRange?) {
        let a = core.accessibilityText(pane)
        return (AccessibleText(a.text), a.cursor, a.selection)
    }

    var accessibleText: AccessibleText { screen.text }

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
        let s = screen
        // No selection: an empty range at the cursor (the insertion point).
        return s.selection ?? NSRange(location: s.cursor ?? 0, length: 0)
    }

    override func accessibilityInsertionPointLineNumber() -> Int {
        let s = screen
        return s.text.line(for: s.cursor ?? 0)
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

    /// New output: let VoiceOver know when the visible text changed (the core's content
    /// generation), at most a few times a second; the time check comes first because asking
    /// whether VoiceOver runs is not free.
    func announceOutputChanged() {
        let now = ProcessInfo.processInfo.systemUptime
        guard now - lastAccessibilityAnnouncement > 0.25 else { return }
        lastAccessibilityAnnouncement = now
        guard NSWorkspace.shared.isVoiceOverEnabled else { return }
        let generation = core.contentGeneration(pane)
        guard generation != lastContentGeneration else { return }
        lastContentGeneration = generation
        NSAccessibility.post(element: self, notification: .valueChanged)
    }
}
