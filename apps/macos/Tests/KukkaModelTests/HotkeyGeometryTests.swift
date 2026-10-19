import CoreGraphics
import Testing
@testable import KukkaModel

private let full = CGRect(x: 0, y: 0, width: 1000, height: 800)
private let visible = CGRect(x: 0, y: 50, width: 1000, height: 725)

@Test func topSlidesDownFromAbove() {
    let (shown, hidden) = HotkeyGeometry.frames(position: "top", percent: 40, visible: visible, full: full)
    #expect(shown == CGRect(x: 0, y: 455, width: 1000, height: 320))
    #expect(hidden.minY == shown.maxY)
}

@Test func sidesAndCenter() {
    let right = HotkeyGeometry.frames(position: "right", percent: 30, visible: visible, full: full)
    #expect(right.shown == CGRect(x: 700, y: 50, width: 300, height: 725))
    #expect(right.hidden.minX == 1000)
    let center = HotkeyGeometry.frames(position: "center", percent: 50, visible: visible, full: full)
    #expect(center.shown.midX == visible.midX && center.shown == center.hidden)
    #expect(HotkeyGeometry.frames(position: "fullscreen", percent: 40, visible: visible, full: full).shown == full)
}

@Test func sizeIsClampedToTheVisibleArea() {
    let (shown, _) = HotkeyGeometry.frames(position: "bottom", percent: 100, visible: visible, full: full)
    #expect(shown.height == visible.height)
}
