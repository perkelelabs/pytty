import Foundation

/// The visible screen as one string, with the line math NSAccessibility needs. Offsets and
/// ranges are UTF-16 based like NSString's. One line per terminal row.
public struct AccessibleText: Sendable, Equatable {
    public let text: String
    /// UTF-16 offset where each line starts.
    public let lineStarts: [Int]
    public var length: Int { (text as NSString).length }

    public init(_ text: String) {
        self.text = text
        var starts = [0]
        let ns = text as NSString
        for i in 0..<ns.length where ns.character(at: i) == 0x0A {
            starts.append(i + 1)
        }
        lineStarts = starts
    }

    /// The line holding `offset` (the last line for offsets past the end).
    public func line(for offset: Int) -> Int {
        var lo = 0, hi = lineStarts.count - 1
        while lo < hi {
            let mid = (lo + hi + 1) / 2
            if lineStarts[mid] <= offset { lo = mid } else { hi = mid - 1 }
        }
        return lo
    }

    /// The line's text range without its newline.
    public func range(forLine line: Int) -> NSRange {
        guard lineStarts.indices.contains(line) else { return NSRange(location: NSNotFound, length: 0) }
        let start = lineStarts[line]
        let end = line + 1 < lineStarts.count ? lineStarts[line + 1] - 1 : length
        return NSRange(location: start, length: end - start)
    }

    /// The UTF-16 offset of a cell position (row, column in characters), clamped to the line.
    public func offset(row: Int, column: Int) -> Int {
        let range = self.range(forLine: min(max(row, 0), lineStarts.count - 1))
        let line = (text as NSString).substring(with: range)
        let prefix = line.prefix(max(column, 0))
        return range.location + (String(prefix) as NSString).length
    }

    /// Row and column (in characters) of an offset, for placing frames on screen.
    public func position(of offset: Int) -> (row: Int, column: Int) {
        let row = line(for: offset)
        let start = lineStarts[row]
        let ns = text as NSString
        let end = min(max(offset, start), ns.length)
        let column = ns.substring(with: NSRange(location: start, length: end - start)).count
        return (row, column)
    }

    /// Where `selection` appears on screen (the last occurrence: selections usually end
    /// near the newest output), or nil when it is not visible.
    public func range(of selection: String) -> NSRange? {
        guard !selection.isEmpty else { return nil }
        let found = (text as NSString).range(of: selection, options: .backwards)
        return found.location == NSNotFound ? nil : found
    }
}
