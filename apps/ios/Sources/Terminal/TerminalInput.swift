import PyTTYCore
import UIKit

/// What the keyboard of iOS sees of a terminal: a text without a start, with what the user typed
/// last at its end and the cursor behind it. Without text before the cursor a held delete key
/// deletes one character, and dictation cannot correct what it wrote.
struct TypedText {
    /// Letters that are not known, before `typed`.
    private(set) var before = Self.full
    private(set) var typed = ""

    private static let full = 20_000
    /// iOS deletes whole words after a while: so many characters at a time.
    private static let word = 5

    var end: Int { before + typed.utf16.count }

    func text(_ range: Range<Int>) -> String {
        let range = range.clamped(to: 0..<end)
        let filler = (range.lowerBound..<max(range.lowerBound, min(range.upperBound, before))).map { ($0 + 1) % Self.word == 0 ? " " : "x" }.joined()
        guard range.upperBound > before else { return filler }
        let units = Array(typed.utf16)
        return filler + String(decoding: units[max(0, range.lowerBound - before)..<(range.upperBound - before)], as: UTF16.self)
    }

    /// Another key: nobody knows the text before the cursor now.
    mutating func forget() { self = TypedText() }

    /// Puts `text` in the place of `range`. Returns how many characters the terminal has to
    /// delete at the end, and what it has to type then.
    mutating func replace(_ range: Range<Int>, with text: String) -> (deletes: Int, types: String) {
        let range = range.clamped(to: 0..<end)
        let unknown = max(0, before - range.lowerBound)
        let units = Array(typed.utf16)
        let head = String(decoding: units[..<max(0, range.lowerBound - before)], as: UTF16.self)
        let tail = String(decoding: units[max(0, range.upperBound - before)...], as: UTF16.self)
        let new = head + text + tail
        // Dictation sends all of its words again and again.
        let same = unknown > 0 ? "" : new.commonPrefix(with: typed, options: .literal)
        let deletes = unknown + typed.count - same.count
        let types = String(new.dropFirst(same.count))
        before -= unknown
        // A long hold comes here often, and must not come to the start.
        if before < Self.full / 2, unknown == 0 { before = Self.full }
        typed = new
        return (deletes, types)
    }
}

final class TextPosition: UITextPosition {
    let place: Int
    init(_ place: Int) { self.place = place }
}

final class TextRange: UITextRange {
    let range: Range<Int>
    init(_ range: Range<Int>) { self.range = range }
    override var start: UITextPosition { TextPosition(range.lowerBound) }
    override var end: UITextPosition { TextPosition(range.upperBound) }
    override var isEmpty: Bool { range.isEmpty }
}

private extension UITextPosition {
    var offset: Int { (self as? TextPosition)?.place ?? 0 }
}

private extension UITextRange {
    var offsets: Range<Int> { start.offset..<max(start.offset, end.offset) }
}

extension TerminalView: UITextInput {
    /// Changes the text of the user in the terminal.
    fileprivate func edit(_ range: Range<Int>, _ text: String) {
        selection = nil
        let change = input.replace(range, with: text)
        for _ in 0..<change.deletes { tap(Key.backspace) }
        if !change.types.isEmpty { type(change.types) }
    }

    func insertText(_ text: String) {
        if text == "\n" || text == "\t" || isLatched {
            input.forget()
            return typeKey(text)
        }
        let range = marked ?? selection ?? input.end..<input.end
        endMarked()
        edit(range, text)
    }

    func deleteBackward() {
        if marked != nil { return setMarkedText(nil, selectedRange: NSRange()) }
        if isLatched {
            input.forget()
            return tap(Key.backspace)
        }
        if let selection, !selection.isEmpty { return edit(selection, "") }
        // The last character can be more than one unit.
        let last = input.typed.last.map { String($0).utf16.count } ?? 1
        edit(max(0, input.end - last)..<input.end, "")
    }

    /// Another key goes to the program: what iOS knows of the text is over.
    func forgetText() {
        guard !input.typed.isEmpty || marked != nil else { return }
        inputDelegate?.textWillChange(self)
        endMarked()
        selection = nil
        input.forget()
        inputDelegate?.textDidChange(self)
    }

    // MARK: Text that is not finished: dead keys, dictation, Japanese

    private var marked: Range<Int>? { markedText.isEmpty ? nil : input.end..<input.end + markedText.utf16.count }

    private func endMarked() {
        guard !markedText.isEmpty else { return }
        markedText = ""
        showPreedit("")
    }

    func setMarkedText(_ text: String?, selectedRange: NSRange) {
        if markedText.isEmpty, let selection, !selection.isEmpty { edit(selection, "") }
        selection = nil
        markedText = text ?? ""
        showPreedit(markedText)
    }

    func unmarkText() {
        let text = markedText
        endMarked()
        if !text.isEmpty { edit(input.end..<input.end, text) }
    }

    var markedTextRange: UITextRange? { marked.map(TextRange.init) }
    var markedTextStyle: [NSAttributedString.Key: Any]? { get { nil } set {} }

    // MARK: The text as iOS reads it

    private var all: Int { input.end + markedText.utf16.count }

    func text(in range: UITextRange) -> String? {
        let range = range.offsets
        let known = input.text(range)
        guard range.upperBound > input.end, !markedText.isEmpty else { return known }
        let units = Array(markedText.utf16)
        let part = max(0, range.lowerBound - input.end)..<min(units.count, range.upperBound - input.end)
        return part.isEmpty ? known : known + String(decoding: units[part], as: UTF16.self)
    }

    func replace(_ range: UITextRange, withText text: String) {
        if marked != nil { return insertText(text) }
        // iOS makes a full stop of the space after a word when a second one comes.
        if text == ".", input.text(range.offsets) == " " { return }
        edit(range.offsets, text)
    }

    var selectedTextRange: UITextRange? {
        get { TextRange(selection ?? all..<all) }
        set {
            // Only a range that a deletion follows: the cursor of the program is where it is.
            selection = newValue.map(\.offsets).flatMap { $0.isEmpty ? nil : $0 }
        }
    }

    var beginningOfDocument: UITextPosition { TextPosition(0) }
    var endOfDocument: UITextPosition { TextPosition(all) }

    func textRange(from: UITextPosition, to: UITextPosition) -> UITextRange? {
        TextRange(min(from.offset, to.offset)..<max(from.offset, to.offset))
    }

    func position(from position: UITextPosition, offset: Int) -> UITextPosition? {
        let new = position.offset + offset
        return (0...all).contains(new) ? TextPosition(new) : nil
    }

    func position(from position: UITextPosition, in direction: UITextLayoutDirection, offset: Int) -> UITextPosition? {
        self.position(from: position, offset: direction == .left || direction == .up ? -offset : offset)
    }

    func compare(_ position: UITextPosition, to other: UITextPosition) -> ComparisonResult {
        position.offset < other.offset ? .orderedAscending : position.offset > other.offset ? .orderedDescending : .orderedSame
    }

    func offset(from: UITextPosition, to: UITextPosition) -> Int { to.offset - from.offset }

    func position(within range: UITextRange, farthestIn direction: UITextLayoutDirection) -> UITextPosition? {
        direction == .left || direction == .up ? range.start : range.end
    }

    func characterRange(byExtending position: UITextPosition, in direction: UITextLayoutDirection) -> UITextRange? {
        direction == .left || direction == .up ? TextRange(0..<position.offset) : TextRange(position.offset..<max(position.offset, all))
    }

    func baseWritingDirection(for position: UITextPosition, in direction: UITextStorageDirection) -> NSWritingDirection { .leftToRight }
    func setBaseWritingDirection(_ writingDirection: NSWritingDirection, for range: UITextRange) {}

    // All at the cursor: iOS puts its own windows there.
    func firstRect(for range: UITextRange) -> CGRect { cursorFrame }
    func caretRect(for position: UITextPosition) -> CGRect { cursorFrame }
    func selectionRects(for range: UITextRange) -> [UITextSelectionRect] { [] }
    func closestPosition(to point: CGPoint) -> UITextPosition? { endOfDocument }
    func closestPosition(to point: CGPoint, within range: UITextRange) -> UITextPosition? { range.end }
    func characterRange(at point: CGPoint) -> UITextRange? { nil }

    // MARK: The space bar as a trackpad

    func beginFloatingCursor(at point: CGPoint) { floating = point }

    func updateFloatingCursor(at point: CGPoint) {
        guard let from = floating else { return }
        let cell = cursorFrame.size
        guard cell.width > 0, cell.height > 0 else { return }
        let columns = Int((point.x - from.x) / cell.width), rows = Int((point.y - from.y) / cell.height)
        guard columns != 0 || rows != 0 else { return }
        for _ in 0..<abs(columns) { tap(columns < 0 ? Key.left : Key.right) }
        for _ in 0..<abs(rows) { tap(rows < 0 ? Key.up : Key.down) }
        floating = CGPoint(x: from.x + CGFloat(columns) * cell.width, y: from.y + CGFloat(rows) * cell.height)
        forgetText()
    }

    func endFloatingCursor() { floating = nil }
}
