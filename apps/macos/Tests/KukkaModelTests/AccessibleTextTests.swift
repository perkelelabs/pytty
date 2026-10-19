import Foundation
import Testing
@testable import KukkaModel

private let screen = AccessibleText("$ ls\nfoo 你好\n\nlast")

@Test func linesAndRanges() {
    #expect(screen.lineStarts == [0, 5, 12, 13])
    #expect(screen.line(for: 0) == 0)
    #expect(screen.line(for: 6) == 1)
    #expect(screen.line(for: 99) == 3)
    #expect(screen.range(forLine: 1) == NSRange(location: 5, length: 6))
    #expect(screen.range(forLine: 2) == NSRange(location: 12, length: 0))
    #expect(screen.range(forLine: 3) == NSRange(location: 13, length: 4))
}

@Test func positionsRoundTrip() {
    let offset = screen.offset(row: 1, column: 5)
    #expect(offset == 10)
    #expect(screen.position(of: offset) == (1, 5))
    #expect(screen.offset(row: 0, column: 99) == 4)
}

@Test func selectionIsFoundOnScreen() {
    #expect(screen.range(of: "你好") == NSRange(location: 9, length: 2))
    #expect(screen.range(of: "missing") == nil)
}
