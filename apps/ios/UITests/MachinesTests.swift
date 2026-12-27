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

    func testTapTheTabForSearch() {
        launchConversation()
        let active = app.buttons.matching(NSPredicate(format: "selected == true")).firstMatch
        active.press(forDuration: 1.2)
        driver.wait(1)
        driver.shot("tab-long-press")
        XCTAssert(app.buttons["Rename Tab"].exists, "a long press still has the menu")
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.9)).tap()
        driver.wait(1)
        active.tap()
        driver.wait(1.5)
        driver.shot("tab-search")
        XCTAssert(app.searchFields.firstMatch.exists || app.textFields.firstMatch.exists, "one tap opens the search")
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
