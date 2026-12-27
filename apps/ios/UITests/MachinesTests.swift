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
        XCTAssert(row("Moved here").waitForExistence(timeout: 20), "the tab on the other machine")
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
}
