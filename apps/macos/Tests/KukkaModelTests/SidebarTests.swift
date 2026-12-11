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
