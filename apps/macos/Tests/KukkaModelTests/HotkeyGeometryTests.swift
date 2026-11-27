import CoreGraphics
import Testing
@testable import KukkaModel

/// The size is the core's rule (crates/kukka-core/src/hotkey_frame/cases.json, tested in
/// Rust); here: the change of coordinates and the frame the panel slides from.
@Test func flipTurnsTheOriginAndIsItsOwnInverse() {
    let work = CGRect(x: 0, y: 50, width: 1000, height: 725) // visible frame of a 800 high screen
    let flipped = HotkeyGeometry.flip(work, primaryHeight: 800)
    #expect(flipped == CGRect(x: 0, y: 25, width: 1000, height: 725))
    #expect(HotkeyGeometry.flip(flipped, primaryHeight: 800) == work)
    // A screen above the primary one has a negative top-left y.
    let above = CGRect(x: 0, y: 800, width: 1000, height: 600)
    #expect(HotkeyGeometry.flip(above, primaryHeight: 800) == CGRect(x: 0, y: -600, width: 1000, height: 600))
}

@Test func theHiddenFrameIsTheShownFrameMovedOutOfItsEdge() {
    let shown = CGRect(x: 100, y: 200, width: 300, height: 150)
    #expect(HotkeyGeometry.hidden(of: shown, position: "top") == shown.offsetBy(dx: 0, dy: 150))
    #expect(HotkeyGeometry.hidden(of: shown, position: "bottom") == shown.offsetBy(dx: 0, dy: -150))
    #expect(HotkeyGeometry.hidden(of: shown, position: "left") == shown.offsetBy(dx: -300, dy: 0))
    #expect(HotkeyGeometry.hidden(of: shown, position: "right") == shown.offsetBy(dx: 300, dy: 0))
    #expect(HotkeyGeometry.hidden(of: shown, position: "center") == shown)
    #expect(HotkeyGeometry.hidden(of: shown, position: "fullscreen") == shown)
}

/// Screen "Primary" 0,0 1000x800 with another screen to its right and one above it.
@Test func thePanelDoesNotSlideFromAnEdgeThatAnotherScreenTouches() {
    let shown = CGRect(x: 0, y: 500, width: 1000, height: 300) // at the top of the screen
    let right = CGRect(x: 1000, y: 0, width: 1000, height: 800)
    let above = CGRect(x: 0, y: 800, width: 1000, height: 600)
    // Only a screen on the right: the top edge is free.
    #expect(HotkeyGeometry.hidden(of: shown, position: "top", others: [right]) == shown.offsetBy(dx: 0, dy: 300))
    // A screen above: it would show the sliding panel there.
    #expect(HotkeyGeometry.hidden(of: shown, position: "top", others: [right, above]) == shown)
    // The right edge touches the other screen.
    let side = CGRect(x: 700, y: 0, width: 300, height: 800)
    #expect(HotkeyGeometry.hidden(of: side, position: "right", others: [right]) == side)
    // A screen that only shares a corner is not in the way.
    let corner = CGRect(x: 1000, y: 800, width: 500, height: 500)
    #expect(HotkeyGeometry.hidden(of: shown, position: "top", others: [corner]) == shown.offsetBy(dx: 0, dy: 300))
}
