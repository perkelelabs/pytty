import XCTest

/// The list of the machines and the moves of tabs, with the test machines of
/// `machines_for_a_phone` and no tailnet (docs/ios.md).
@MainActor
final class MachinesTests: XCTestCase {
    let driver = Driver(Driver.setting("PYTTY_UI_BUNDLE") ?? "com.perkelelabs.PyTTY.ios")
    var app: XCUIApplication { driver.app }

    override func setUp() async throws {
        continueAfterFailure = true
        // Steps turn off the question about notifications.
        app.launchEnvironment["PYTTY_STEPS"] = "wait:5\nmachine:x"
        app.launchEnvironment["PYTTY_PEERS"] = "127.0.0.1:9091"
        driver.note("== \(name)")
        app.launch()
        driver.wait(8)
    }

    private func label(_ part: String) -> XCUIElement {
        app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", part)).firstMatch
    }

    /// A row of an agent in the list, not the tab under the sheet.
    private func row(_ title: String) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "label CONTAINS %@ AND label ENDSWITH 'claude'", title)).firstMatch
    }

    func testPriorityAndMove() {
        driver.shot("start")
        app.buttons["Machines and Spaces"].firstMatch.tap()
        driver.wait(1)
        driver.shot("machines-priority")
        let asks = row("Release the next version"), works = row("Fix the sidebar")
        XCTAssert(asks.exists && works.exists)
        XCTAssertLessThan(asks.frame.minY, works.frame.minY, "what needs the user comes first")

        app.buttons["Order of Tabs"].firstMatch.tap()
        driver.wait(1)
        driver.shot("machines-order-menu")
        app.buttons["Tab Order"].firstMatch.tap()
        driver.wait(2)
        driver.shot("machines-tab-order")
        XCTAssertGreaterThan(asks.frame.minY, works.frame.minY, "the order of the tabs")
        app.buttons["Order of Tabs"].firstMatch.tap()
        driver.wait(1)
        app.buttons["Priority"].firstMatch.tap()
        driver.wait(2)

        works.press(forDuration: 1.2)
        driver.wait(1)
        driver.shot("tab-menu")
        app.buttons["Move to Machine"].firstMatch.tap()
        driver.wait(1)
        driver.shot("tab-menu-machine")
        let target = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'New Space'")).firstMatch
        XCTAssert(target.exists, "the space on the other machine")
        target.tap()
        driver.wait(1.5)
        driver.shot("move-asks-or-goes")
        let yes = app.alerts.buttons["Move"].firstMatch
        if yes.exists { yes.tap() }
        driver.wait(1)
        driver.shot("moving")
        let space = app.buttons.matching(NSPredicate(format: "label CONTAINS 'Space 1'")).firstMatch
        XCTAssert(space.waitForExistence(timeout: 20), "the new space")
        space.tap()
        XCTAssert(label("Moved here").waitForExistence(timeout: 20), "the tab on the other machine")
        driver.wait(1)
        driver.shot("moved")
    }

    func testListOfTabs() {
        // A tap on the tab that shows, in the bar at the top.
        func open() {
            app.buttons.matching(NSPredicate(format: "isSelected == true")).firstMatch.tap()
            driver.wait(1.5)
        }
        let asks = row("Release the next version"), works = row("Fix the sidebar")
        XCTAssertFalse(works.exists)
        open()
        driver.shot("tab-list")
        XCTAssert(asks.exists && works.exists, "the tabs of the space")
        works.tap()
        driver.wait(1.5)
        driver.shot("tab-list-chosen")
        XCTAssertFalse(works.exists, "a choice closes the list")
        open()
        driver.shot("tab-list-again")
        XCTAssert(works.isSelected, "the tab that shows is marked")
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.93, dy: 0.5)).tap()
        driver.wait(1.5)
        XCTAssertFalse(works.exists, "a tap outside closes the list")
        // A long press has the menu of the tab, as before.
        app.buttons.matching(NSPredicate(format: "isSelected == true")).firstMatch.press(forDuration: 1.2)
        driver.wait(1)
        driver.shot("tab-list-menu")
        XCTAssert(app.buttons["Close Tab"].firstMatch.exists)
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.93, dy: 0.5)).tap()
        driver.wait(1.5)
        open()
        app.buttons["Search All Tabs"].firstMatch.tap()
        driver.wait(1.5)
        driver.shot("tab-list-search")
        XCTAssert(app.searchFields.firstMatch.exists || app.textFields.firstMatch.exists, "the list opens the search")
    }

    /// Each pane of a split tab has its page, and a close leaves the other one.
    func testPanesOfASplitTab() {
        let pin = row("Pin a tab for all spaces"), beside = row("Pane beside the pin")
        func open() {
            app.buttons.matching(NSPredicate(format: "isSelected == true")).firstMatch.tap()
            driver.wait(1.5)
        }
        open()
        driver.shot("split-list")
        XCTAssert(pin.exists && beside.exists, "both panes are in the list")
        pin.tap()
        driver.wait(2)
        driver.shot("split-first")
        XCTAssert(label("Terminal").exists)
        // The other pane is the next page.
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.3))
            .press(forDuration: 0, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.1, dy: 0.3)))
        driver.wait(2)
        driver.shot("split-swiped")
        open()
        XCTAssert(beside.isSelected, "a swipe goes to the other pane")
        beside.tap()
        driver.wait(1.5)
        app.buttons.matching(NSPredicate(format: "isSelected == true")).firstMatch.press(forDuration: 1.2)
        driver.wait(1)
        driver.shot("split-menu")
        app.buttons["Close Pane"].firstMatch.tap()
        driver.wait(3)
        open()
        driver.shot("split-closed")
        XCTAssertFalse(beside.exists, "the pane is closed")
        XCTAssert(pin.exists, "the other pane of the tab stays")
    }

    /// A tap anywhere on the row of a space shows or hides its tabs, and the list stays.
    func testTapASpace() {
        app.buttons["Machines and Spaces"].firstMatch.tap()
        driver.wait(1)
        let space = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Space ' AND label ENDSWITH ' tabs' AND value == 'Open'")).firstMatch
        XCTAssert(space.exists)
        let name = space.label
        XCTAssert(row("Fix the sidebar").exists)
        app.buttons[name].firstMatch.tap()
        driver.wait(1)
        driver.shot("space-closed")
        XCTAssert(app.navigationBars["Machines"].exists, "the list stays")
        XCTAssertFalse(row("Fix the sidebar").exists)
        app.buttons[name].firstMatch.tap()
        driver.wait(1)
        driver.shot("space-open")
        XCTAssert(app.navigationBars["Machines"].exists, "the list stays")
        XCTAssert(row("Fix the sidebar").exists)
    }

    func testPullTheKeyboardDown() {
        let keyboard = app.keyboards.firstMatch
        let terminal = label("Terminal")
        if !keyboard.exists { terminal.tap() }
        XCTAssert(keyboard.waitForExistence(timeout: 5))
        driver.wait(1)
        driver.shot("keyboard")
        // From the row of keys.
        app.buttons["Escape"].firstMatch.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
            .press(forDuration: 0, thenDragTo: keyboard.coordinate(withNormalizedOffset: CGVector(dx: 0.2, dy: 0.5)), withVelocity: .default, thenHoldForDuration: 0)
        driver.wait(1)
        driver.shot("pulled-keys")
        XCTAssertFalse(keyboard.exists, "the row of keys pulls the keyboard down")

        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.3)).tap()
        XCTAssert(keyboard.waitForExistence(timeout: 5))
        driver.wait(1)
        // A short scroll in the terminal does not.
        let from = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.2))
        from.press(forDuration: 0, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.35)))
        driver.wait(1)
        XCTAssert(keyboard.exists, "a scroll leaves the keyboard")
        from.press(forDuration: 0, thenDragTo: keyboard.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.6)))
        driver.wait(1)
        driver.shot("pulled-terminal")
        XCTAssertFalse(keyboard.exists, "a finger from the terminal pulls the keyboard down")
    }

    private var field: XCUIElement { app.textViews["Message to Claude"].firstMatch }

    private func part(_ text: String) -> XCUIElement {
        app.webViews.firstMatch.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", text)).firstMatch
    }

    /// Starts again with `steps` in the space of the other machine, on its last tab: the false agent.
    private func launchConversation(_ steps: String = "") {
        app.terminate()
        app.launchEnvironment["PYTTY_STEPS"] = "wait:5\nmachine:x\ntab:last\n" + steps
        app.launch()
        driver.wait(7)
        XCTAssert(part("two litres").waitForExistence(timeout: 20), "the conversation")
    }

    func testFavorites() {
        app.buttons["Machines and Spaces"].firstMatch.tap()
        driver.wait(1)
        row("Fix the sidebar").press(forDuration: 1.2)
        driver.wait(1)
        driver.shot("favorite-menu")
        app.buttons["Add to Favorites"].firstMatch.tap()
        driver.wait(1)
        app.buttons["Done"].firstMatch.tap()
        driver.wait(1)
        app.buttons["Machines and Spaces"].firstMatch.tap()
        XCTAssert(app.staticTexts["Favorites"].waitForExistence(timeout: 5))
        driver.wait(1)
        driver.shot("favorites")
        row("Fix the sidebar").tap()
        driver.wait(1)
        driver.shot("favorite-tab-bar")
        app.buttons["Machines and Spaces"].firstMatch.tap()
        driver.wait(1)
        row("Fix the sidebar").swipeRight()
        driver.wait(1)
        driver.shot("favorite-swipe")
        if app.buttons["Remove"].firstMatch.exists { app.buttons["Remove"].firstMatch.tap() }
        driver.wait(2)
        XCTAssertFalse(app.staticTexts["Favorites"].exists, "no favorites, no section")
    }

    /// The conversation stays while the machine does not answer after the background. What runs the
    /// test ends the tunnel to the machines at the first note and starts it again at the second.
    func testConversationAfterTheBackground() {
        launchConversation()
        // Only the conversation has it, not the text of the terminal.
        XCTAssert(part("centimetres deep").exists)
        XCUIDevice.shared.press(.home)
        driver.note("break the tunnel")
        driver.wait(18)
        app.activate()
        for number in 1...6 {
            driver.wait(1)
            driver.shot("back-\(number)")
            XCTAssert(part("centimetres deep").exists, "the conversation \(number) s after the background")
        }
        driver.note("mend the tunnel")
        driver.wait(12)
        driver.shot("back-again")
        XCTAssert(part("centimetres deep").exists)
    }

    func testReplyAndTalk() {
        launchConversation()
        driver.shot("conversation")
        part("two litres").press(forDuration: 1.2)
        driver.wait(1.5)
        driver.shot("selection-menu")
        let reply = app.menuItems["Reply"].firstMatch.exists ? app.menuItems["Reply"].firstMatch : app.buttons["Reply"].firstMatch
        XCTAssert(reply.exists, "the selection has Reply")
        if reply.exists { reply.tap() }
        driver.wait(1.5)
        driver.shot("quoted")
        XCTAssert((field.value as? String ?? "").hasPrefix("> "), "the quote is in the message")

        launchConversation("wait:6\ntalk\nwait:4\nheard:How are the beans\nwait:14\nheard:ask\nwait:9\nheard:three\nwait:60")
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let allow = springboard.buttons["Allow"].firstMatch
        if allow.waitForExistence(timeout: 8) { driver.shot("microphone"); allow.tap() }
        XCTAssert(part("You said: How are the beans").waitForExistence(timeout: 20), "a silence sends what the user said")
        for number in 1...9 {
            driver.wait(3)
            driver.shot("talk-\(number)")
        }
        XCTAssert(part("You chose: No").exists, "the number of an answer chooses it")
    }

    /// The page beside that of the user has its conversation before the swipe.
    func testNextConversationIsReady() {
        launchConversation()
        app.webViews.firstMatch.swipeRight()
        driver.wait(1.5)
        driver.shot("beside")
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.95, dy: 0.3))
            .press(forDuration: 0, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.05, dy: 0.3)))
        driver.shot("swiped")
        XCTAssert(part("two litres").waitForExistence(timeout: 2))
    }
}
