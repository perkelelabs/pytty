import Testing
@testable import KukkaModel

@Test func theTabsOfTheNewSpaceTakeTheWindowsInOrder() {
    #expect(adoptTabWindows(free: [1, 2, 3], selected: 1, count: 3) == [1, 2, 3])
    #expect(adoptTabWindows(free: [1, 2, 3], selected: 2, count: 2) == [1, 2])
    #expect(adoptTabWindows(free: [1], selected: 1, count: 3) == [1])
    #expect(adoptTabWindows(free: [1, 2], selected: nil, count: 1) == [1])
    #expect(adoptTabWindows(free: [Int](), selected: nil, count: 2) == [])
    #expect(adoptTabWindows(free: [1, 2], selected: 1, count: 0) == [])
}

@Test func theWindowOnScreenIsAlwaysTaken() {
    // Three tabs, the third selected, to a space of one tab: the window stays.
    #expect(adoptTabWindows(free: [1, 2, 3], selected: 3, count: 1) == [3])
    #expect(adoptTabWindows(free: [1, 2, 3], selected: 3, count: 2) == [1, 3])
    // A selected window that is not free (a tab of the new space) changes nothing.
    #expect(adoptTabWindows(free: [1, 2], selected: 9, count: 1) == [1])
}

@Test func theSidebarLeavesThePanes240Points() {
    #expect(SidebarWidth.shown(saved: 200, rootWidth: 1000) == 200)
    // 600 - 1 - 240 = 359 is room for the saved 480.
    #expect(SidebarWidth.shown(saved: 480, rootWidth: 600) == 359)
    // Never below the minimum, also in a window narrower than both.
    #expect(SidebarWidth.shown(saved: 200, rootWidth: 300) == 140)
    #expect(SidebarWidth.shown(saved: 140, rootWidth: 2000) == 140)
}

@Test func theSidebarDividerKeepsGapAndLeastRows() {
    let top = SidebarSectionExtent(row: 18, heading: 24, least: 24 + 36, natural: 24 + 36)
    let bottom = SidebarSectionExtent(row: 36, heading: 24, least: 24 + 72, natural: 24 + 108)
    // Default (nil share): natural + 5 empty space rows = 60 + 90 = 150.
    #expect(SidebarSplitLayout.divide(height: 500, share: nil, top: top, bottom: bottom) == 150)
    // Short window shrinks the gap so the bottom list keeps its heading and 2 rows (96 pt).
    #expect(SidebarSplitLayout.divide(height: 200, share: nil, top: top, bottom: bottom) == 103)
    // Saved share scales with height and respects least heights.
    #expect(SidebarSplitLayout.divide(height: 501, share: 500, top: top, bottom: bottom) == 250)
    #expect(SidebarSplitLayout.divide(height: 501, share: 50, top: top, bottom: bottom) == 60)
    #expect(SidebarSplitLayout.divide(height: 501, share: 950, top: top, bottom: bottom) == 404)
    // Window too short for both leasts: spaces keeps its rows as far as agents keeps its heading.
    #expect(SidebarSplitLayout.divide(height: 100, share: nil, top: top, bottom: bottom) == 60)
    #expect(SidebarSplitLayout.divide(height: 70, share: nil, top: top, bottom: bottom) == 45)
    // Share calculation clamps to allowed range.
    #expect(SidebarSplitLayout.share(at: 250, height: 501, top: top, bottom: bottom) == 500)
    #expect(SidebarSplitLayout.share(at: 10, height: 501, top: top, bottom: bottom) == 120)
}
