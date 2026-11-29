import CoreGraphics
import Testing
@testable import KukkaModel

@Test func aWidePaneGetsTheWholeBar() {
    let (width, shown) = FindBarLayout.compute(paneWidth: 1000)
    #expect(shown == Set(FindBarLayout.Control.allCases))
    #expect(width == 446)
}

@Test func theBarIsNeverWiderThanThePaneLessTheMargins() {
    for pane in stride(from: 20.0, through: 900, by: 7) {
        let (width, _) = FindBarLayout.compute(paneWidth: pane)
        #expect(width <= max(1, pane - 16))
    }
}

@Test func aNarrowPaneDropsControlsInOrder() {
    // 390 pt: Match Case goes.
    var (_, shown) = FindBarLayout.compute(paneWidth: 390)
    #expect(!shown.contains(.matchCase) && shown.contains(.regex))
    // 300 pt: Match Case, Regular Expression and the count go.
    (_, shown) = FindBarLayout.compute(paneWidth: 300)
    #expect(shown == [.navigation, .close])
    // 220 pt: only close stays.
    (_, shown) = FindBarLayout.compute(paneWidth: 220)
    #expect(shown == [.close])
    // 100 pt: the field alone.
    (_, shown) = FindBarLayout.compute(paneWidth: 100)
    #expect(shown.isEmpty)
}

@Test func theFieldKeepsAtLeast100WhereThereIsRoom() {
    for pane in stride(from: 150.0, through: 900, by: 5) {
        let (width, shown) = FindBarLayout.compute(paneWidth: pane)
        let others = shown.reduce(0) { $0 + FindBarLayout.width(of: $1) }
        let field = width - 16 - others - 6 * Double(shown.count)
        #expect(field >= 100)
    }
}

@Test func theCoverIsInDevicePixelsFromTheTopLeft() {
    let bar = CGRect(x: 548, y: 8, width: 446, height: 36)
    let cover = FindBarLayout.cover(bar: bar, scale: 2)
    #expect(cover.left == 1096 && cover.bottom == 88)
}
