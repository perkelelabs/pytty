import XCTest

/// The list of the machines and the moves of tabs, with the test machines of
/// `machines_for_a_phone` and no tailnet (docs/ios.md).
@MainActor
final class MachinesTests: XCTestCase {
    let driver = Driver(Driver.setting("PYTTY_UI_BUNDLE") ?? "com.perkelelabs.PyTTY.ios")
    var app: XCUIApplication { driver.app }

    /// A long press on a row that can also be dragged leaves an animation of iOS that stops at its
    /// start, and XCTest waits a minute for its end before each step. The tests wait by themselves.
    private static let ignoresAnimations: Void = {
        let name = Selector(("waitForQuiescenceIncludingAnimationsIdle:isPreEvent:"))
        guard let type = NSClassFromString("XCUIApplicationProcess"), let method = class_getInstanceMethod(type, name) else { return }
        typealias Wait = @convention(c) (AnyObject, Selector, Bool, Bool) -> Void
        let wait = unsafeBitCast(method_getImplementation(method), to: Wait.self)
        let block: @convention(block) (AnyObject, Bool, Bool) -> Void = { wait($0, name, false, $2) }
        method_setImplementation(method, imp_implementationWithBlock(block))
    }()

    override func setUp() async throws {
        _ = Self.ignoresAnimations
        continueAfterFailure = true
        // Steps turn off the question about notifications. The app opens with the tab of the test before.
        app.launchEnvironment["PYTTY_STEPS"] = "wait:5\nmachine:x\ntab:0"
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
        let field = app.textFields["Search All Tabs"].firstMatch
        field.tap()
        driver.wait(1)
        driver.shot("tab-list-field")
        XCTAssert(works.exists, "the tabs stay until there is text")
        field.typeText("upload")
        driver.wait(1)
        driver.shot("tab-list-search")
        let found = app.buttons.matching(NSPredicate(format: "label CONTAINS 'Upload the build'")).firstMatch
        XCTAssert(found.exists)
        XCTAssertFalse(asks.exists, "only what matches")
        app.buttons["Clear"].firstMatch.tap()
        field.typeText("t")
        driver.wait(1)
        driver.shot("tab-list-many")
        app.buttons["Clear"].firstMatch.tap()
        field.typeText("new sp")
        driver.wait(1)
        driver.shot("tab-list-command")
        XCTAssert(app.buttons.matching(NSPredicate(format: "label CONTAINS 'New Space'")).firstMatch.exists, "commands too")
        app.buttons["Clear"].firstMatch.tap()
        field.typeText("zzzz")
        driver.wait(1)
        driver.shot("tab-list-nothing")
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.93, dy: 0.5)).tap()
        driver.wait(2)
        driver.shot("tab-list-left")
        XCTAssertFalse(field.exists)
        XCTAssert(app.keyboards.firstMatch.exists, "the terminal has its keyboard again")
        open()
        field.tap()
        field.typeText("upload\n")
        driver.wait(2)
        driver.shot("tab-list-found")
        XCTAssertFalse(field.exists, "Return goes to the first one")
        XCTAssert(app.buttons.matching(NSPredicate(format: "isSelected == true AND label CONTAINS 'Upload'")).firstMatch.exists)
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

    /// Drags a tab between other tabs, between those of another space, and onto a closed space.
    /// The tests after it need new test machines: their tabs are elsewhere.
    func testDragATab() {
        func drag(_ from: XCUIElement, to: XCUIElement, dy: CGFloat, hold: TimeInterval, _ name: String) {
            // `scripts/ui-test.sh` takes pictures while the last note says "drag".
            driver.note("drag \(name)")
            from.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
                .press(forDuration: 0.5, thenDragTo: to.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: dy)),
                       withVelocity: 200, thenHoldForDuration: hold)
            driver.note("dropped")
            driver.wait(2)
            driver.shot(name)
        }
        let list = app.collectionViews.firstMatch
        app.buttons["Machines and Spaces"].firstMatch.tap()
        driver.wait(1)
        // An earlier run can leave the other order.
        app.buttons["Order of Tabs"].firstMatch.tap()
        driver.wait(1)
        app.buttons["Priority"].firstMatch.tap()
        driver.wait(1)
        let build = row("Upload the build"), works = row("Fix the sidebar"), asks = row("Release the next version")
        XCTAssertLessThan(build.frame.minY, works.frame.minY, "by priority")
        drag(works, to: build, dy: 0.1, hold: 1, "between")
        XCTAssertLessThan(works.frame.minY, build.frame.minY)
        XCTAssertGreaterThan(works.frame.minY, asks.frame.minY, "the order of the tabs")
        XCTAssert(app.navigationBars["Machines"].exists, "the list stays")

        // The name of a space without one of its own comes from its tabs: it changes with them.
        let all = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Space ' AND label ENDSWITH ' tabs'"))
        func last() -> XCUIElement { all.allElementsBoundByIndex.last! }
        all.firstMatch.press(forDuration: 1.2)
        driver.wait(1)
        app.buttons["New Space"].firstMatch.tap()
        driver.wait(3)
        app.buttons["Machines and Spaces"].firstMatch.tap()
        driver.wait(1)
        XCTAssertEqual(all.count, 2)
        all.firstMatch.tap()
        driver.wait(1)
        list.swipeUp()
        driver.wait(1)
        drag(row("Write the tests of the cluster"), to: last(), dy: 0.5, hold: 1, "to-the-start-of-a-space")
        XCTAssert(last().label.hasSuffix(" 2 tabs"), last().label)
        drag(row("Release the next version"), to: last(), dy: 2.6, hold: 1, "to-the-end-of-a-space")
        XCTAssert(last().label.hasSuffix(" 3 tabs"), last().label)
        last().tap()
        driver.wait(1)
        drag(build, to: last(), dy: 0.9, hold: 1, "into-a-closed-space")
        XCTAssert(last().label.hasSuffix(" 4 tabs"), last().label)

        list.swipeDown()
        driver.wait(1)
        if all.firstMatch.value as? String == "Open" { all.firstMatch.tap() }
        driver.wait(1)
        drag(last(), to: all.firstMatch, dy: 0.1, hold: 1, "a-space")
        XCTAssert(all.firstMatch.label.hasSuffix(" 4 tabs"), "the order of the spaces")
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

    /// iOS ends the app without a word: it opens with the same terminal, and the same side of it.
    func testReturnsToTheTerminal() {
        launchConversation()
        func again(_ button: String, _ name: String) {
            driver.wait(1)
            app.terminate()
            app.launchEnvironment["PYTTY_STEPS"] = "wait:1"
            app.launch()
            // The titles and the agents come from the other machine.
            XCTAssert(app.buttons[button].firstMatch.waitForExistence(timeout: 25), button)
            driver.wait(1)
            driver.shot(name)
            let shown = app.buttons.matching(NSPredicate(format: "isSelected == true")).firstMatch
            XCTAssert(shown.exists && shown.label.contains("garden"), "the same tab")
        }
        again("Show the Terminal", "again-conversation")
        app.buttons["Show the Terminal"].firstMatch.tap()
        again("Show the Conversation", "again-terminal")
        app.buttons["Show the Conversation"].firstMatch.tap()
        again("Show the Terminal", "again-conversation-2")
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
