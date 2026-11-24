import CoreGraphics
import Testing
@testable import KukkaModel

private let full = CGRect(x: 0, y: 0, width: 1000, height: 800)
private let visible = CGRect(x: 0, y: 50, width: 1000, height: 725)

@Test func topSlidesDownFromAbove() {
    let (shown, hidden) = HotkeyGeometry.frames(position: "top", percent: 40, visible: visible, full: full)
    #expect(shown == CGRect(x: 0, y: 485, width: 1000, height: 290))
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

/// Cases of the core's table (crates/kukka-core/src/hotkey_frame/cases.json), turned from
/// top-left coordinates into AppKit's: the same frames on every platform.
@Test func sameFramesAsTheCore() {
    // [x, y, width, height] with the origin at the top left of a screen at (0, 0).
    func appKit(_ r: [CGFloat], screenHeight: CGFloat) -> CGRect {
        CGRect(x: r[0], y: screenHeight - r[1] - r[3], width: r[2], height: r[3])
    }
    let cases: [(String, Double, [CGFloat], [CGFloat], [CGFloat])] = [
        ("top", 40, [0, 0, 1920, 1040], [0, 0, 1920, 1080], [0, 0, 1920, 416]),
        ("bottom", 50, [0, 0, 1920, 1040], [0, 0, 1920, 1080], [0, 520, 1920, 520]),
        ("right", 25, [0, 0, 1920, 1040], [0, 0, 1920, 1080], [1440, 0, 480, 1040]),
        ("left", 40, [0, 0, 1920, 1040], [0, 0, 1920, 1080], [0, 0, 768, 1040]),
        ("center", 50, [0, 0, 1920, 1040], [0, 0, 1920, 1080], [480, 260, 960, 520]),
        ("center", 40, [0, 32, 1600, 968], [0, 0, 1600, 1000], [480, 323, 640, 387]),
        ("bottom", 40, [0, 32, 1600, 968], [0, 0, 1600, 1000], [0, 613, 1600, 387]),
        ("center", 45, [0, 0, 1001, 1001], [0, 0, 1001, 1001], [276, 276, 450, 450]),
    ]
    for (position, size, work, screen, frame) in cases {
        let height = screen[3]
        let shown = HotkeyGeometry.frames(
            position: position, percent: size,
            visible: appKit(work, screenHeight: height), full: appKit(screen, screenHeight: height)
        ).shown
        #expect(shown == appKit(frame, screenHeight: height), "\(position) \(size)%")
    }
}
