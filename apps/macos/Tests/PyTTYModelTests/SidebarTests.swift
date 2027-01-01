import Testing
@testable import PyTTYModel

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

@Test func theSidebarDividerKeepsFixedDefaultAndLeastRows() {
    let top = SidebarSectionExtent(row: 18, heading: 24, least: 24 + 36, natural: 24 + 36)
    let manySpaces = SidebarSectionExtent(row: 18, heading: 24, least: 24 + 36, natural: 24 + 180)
    let bottom = SidebarSectionExtent(row: 36, heading: 24, least: 24 + 72, natural: 24 + 108)
    // Default (nil share): fixed 30% share (499 * 300 / 1000 = 150), unchanged by space count.
    #expect(SidebarSplitLayout.divide(height: 500, share: nil, top: top, bottom: bottom) == 150)
    #expect(SidebarSplitLayout.divide(height: 500, share: nil, top: manySpaces, bottom: bottom) == 150)
    // Short window keeps at least top.least (60 pt) and leaves room for bottom.least (96 pt).
    #expect(SidebarSplitLayout.divide(height: 200, share: nil, top: top, bottom: bottom) == 60)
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

@Test func theMachinesSectionLeavesTheListsTheirRows() {
    let top = SidebarSectionExtent(row: 18, heading: 24, least: 60, natural: 60)
    let bottom = SidebarSectionExtent(row: 36, heading: 24, least: 96, natural: 132)
    func height(_ total: Double, _ rows: [Double]) -> Double {
        SidebarSplitLayout.machines(height: total, heading: 24, rows: rows, top: top, bottom: bottom)
    }
    // Only this computer: no section.
    #expect(height(500, []) == 0)
    #expect(height(500, [18, 18, 18]) == 78)
    // A short window: the lists below keep their least heights (157 with the line).
    #expect(height(200, [18, 18, 18]) == 43)
    #expect(height(120, [18, 18, 18]) == 0)
}

@Test func aSelectedRowThatArrivesInALaterRefreshIsAnnounced() {
    var announcer = SidebarAnnouncer<String>()
    // Initial selection is not in the rows yet (label nil): nothing spoken and not marked told.
    #expect(announcer.next(selection: "agent:7", label: nil) == nil)
    // Later refresh brings its row and label: now it is announced with the start hint.
    #expect(announcer.next(selection: "agent:7", label: "claude, Working, 1 sh")
        == "Navigate the sidebar: claude, Working, 1 sh. Enter goes there, Escape goes back")
    // A title change on the same selected row is not announced again.
    #expect(announcer.next(selection: "agent:7", label: "claude, Working, 1 build") == nil)
    // Moving to another row whose label is missing in one refresh announces it once it arrives.
    #expect(announcer.next(selection: "space:2", label: nil) == nil)
    #expect(announcer.next(selection: "space:2", label: "Space 2, logs") == "Space 2, logs")
    // Leaving navigation mode resets the start hint for the next entry.
    #expect(announcer.next(selection: nil, label: nil) == nil)
    #expect(announcer.next(selection: "space:1", label: "Space 1, dev")
        == "Navigate the sidebar: Space 1, dev. Enter goes there, Escape goes back")
}

@Test func tierDividerSeparatesAttentionRowsInPriorityOnly() {
    // Mixed: Blocked, Error, Done (true), then Working, Idle, Unknown (false).
    let mixed: [Bool?] = [true, true, true, false, false, false]
    #expect(sidebarTierDividerIndex(isPriority: true, attention: mixed) == 3)
    // Never in grouped order.
    #expect(sidebarTierDividerIndex(isPriority: false, attention: mixed) == nil)
    // All attention or all non-attention: no divider.
    #expect(sidebarTierDividerIndex(isPriority: true, attention: [true, true, true]) == nil)
    #expect(sidebarTierDividerIndex(isPriority: true, attention: [false, false, false]) == nil)
    // Empty or single row: no divider.
    #expect(sidebarTierDividerIndex(isPriority: true, attention: []) == nil)
    #expect(sidebarTierDividerIndex(isPriority: true, attention: [true]) == nil)
    #expect(sidebarTierDividerIndex(isPriority: true, attention: [false]) == nil)
    // Heading rows (`nil`) never trigger a divider.
    #expect(sidebarTierDividerIndex(isPriority: true, attention: [true, nil, false]) == nil)
    // A held Idle row between Blocked and Done keeps one divider after the last attention row.
    #expect(sidebarTierDividerIndex(isPriority: true, attention: [true, false, true, false]) == 3)
}

@Test func compactRowWidthsYieldAndEllipsizeInNarrowSidebar() {
    // Both fit with room to spare.
    let fits = sidebarCompactRowWidths(available: 180, leadingNatural: 50, trailingNatural: 40, gap: 8)
    #expect(fits.leading == 132)
    #expect(fits.trailing == 40)
    // Leading overflows, short trailing fits completely.
    let longLeading = sidebarCompactRowWidths(available: 108, leadingNatural: 140, trailingNatural: 40, gap: 8)
    #expect(longLeading.leading == 60)
    #expect(longLeading.trailing == 40)
    // Trailing overflows, short leading fits completely.
    let longTrailing = sidebarCompactRowWidths(available: 108, leadingNatural: 40, trailingNatural: 90, gap: 8)
    #expect(longTrailing.leading == 40)
    #expect(longTrailing.trailing == 60)
    // Both overflow: both yield width and keep positive room.
    let bothLong = sidebarCompactRowWidths(available: 108, leadingNatural: 120, trailingNatural: 100, gap: 8)
    #expect(bothLong.leading == 55)
    #expect(bothLong.trailing == 45)
    #expect(bothLong.leading + 8 + bothLong.trailing == 108)
    // Empty trailing gives all width to leading.
    let noTrailing = sidebarCompactRowWidths(available: 108, leadingNatural: 80, trailingNatural: 0, gap: 8)
    #expect(noTrailing.leading == 108)
    #expect(noTrailing.trailing == 0)
    // Too narrow even for gap: never negative.
    let tiny = sidebarCompactRowWidths(available: 6, leadingNatural: 50, trailingNatural: 40, gap: 8)
    #expect(tiny.leading == 0)
    #expect(tiny.trailing == 0)
}
