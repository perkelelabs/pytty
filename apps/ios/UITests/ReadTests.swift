import UIKit
import XCTest

/// The conversations of agents. The machine has the false agents of `apps/web/test/agents.py` as
/// `~/agents/claude`, `~/agents/codex` and `~/agents/agy`.
extension UseTests {
    private var web: XCUIElement { app.webViews.firstMatch }
    var toTerminal: XCUIElement { app.buttons["Show the Terminal"].firstMatch }
    private var toConversation: XCUIElement { app.buttons["Show the Conversation"].firstMatch }

    private func field(_ name: String) -> XCUIElement { app.textViews["Message to \(name)"].firstMatch }

    private func part(_ text: String) -> XCUIElement {
        web.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", text)).firstMatch
    }

    /// Starts the agent and waits for its conversation.
    private func start(_ command: String, _ name: String) {
        run("clear; ~/agents/\(command)")
        // The choice of an earlier test is for all agents.
        for _ in 0..<15 where !toTerminal.exists && !toConversation.exists { driver.wait(1) }
        if toConversation.exists { toConversation.tap() }
        XCTAssert(toTerminal.waitForExistence(timeout: 5), "the conversation shows")
        XCTAssert(part("two litres").waitForExistence(timeout: 10), "the answers are there")
        XCTAssert(app.keyboards.firstMatch.waitForExistence(timeout: 3), "the keyboard is open for a message")
    }

    private func say(_ text: String, to name: String) {
        if !app.keyboards.firstMatch.exists { field(name).tap() }
        XCTAssert(app.keyboards.firstMatch.waitForExistence(timeout: 3))
        app.typeText(text)
        app.buttons["Send"].firstMatch.tap()
    }

    private func useAgent(_ command: String, _ name: String) {
        start(command, name)
        driver.shot("\(command)-conversation")
        say("How are the beans?", to: name)
        XCTAssert(part("You said: How are the beans?").waitForExistence(timeout: 15), "the answer to a message")
        driver.shot("\(command)-answered")
        app.buttons["Hide Keyboard"].firstMatch.tap()
        say("ask", to: name)
        let no = web.buttons.matching(NSPredicate(format: "label CONTAINS 'No'")).firstMatch
        XCTAssert(no.waitForExistence(timeout: 10), "the question has buttons")
        driver.wait(1)
        driver.shot("\(command)-question")
        no.tap()
        XCTAssert(part("You chose: No").waitForExistence(timeout: 15), "the button answers")
        driver.shot("\(command)-chosen")

        toTerminal.tap()
        XCTAssert(toConversation.waitForExistence(timeout: 3))
        XCTAssert(shows("You said: How are the beans?"), "one tap shows the terminal")
        app.typeText("typed in the terminal")
        XCTAssert(shows("typed in the terminal"))
        driver.shot("\(command)-terminal")
        driver.key("delete").press(forDuration: 3)
        toConversation.tap()
        XCTAssert(part("You chose: No").waitForExistence(timeout: 10), "and one the conversation")
        XCTAssert(app.keyboards.firstMatch.exists, "with its keyboard")
        app.buttons["Hide Keyboard"].firstMatch.tap()
        toTerminal.tap()
        XCTAssert(toConversation.waitForExistence(timeout: 3))
        toConversation.tap()
        XCTAssert(app.keyboards.firstMatch.waitForExistence(timeout: 3), "the button opens the keyboard again")
        driver.shot("\(command)-back")
    }

    func testConversationOfClaude() { useAgent("claude", "Claude") }
    func testConversationOfCodex() { useAgent("codex", "Codex") }
    func testConversationOfAntigravity() { useAgent("agy", "Antigravity") }

    func testConversationThatIsNotCertain() {
        run("clear; ~/agents/codex --hidden")
        XCTAssert(toConversation.waitForExistence(timeout: 15), "the terminal shows")
        XCTAssert(shows("Tomatoes"))
        driver.wait(2)
        driver.shot("not-certain")
        toConversation.tap()
        XCTAssert(app.alerts.firstMatch.waitForExistence(timeout: 3), "the reason")
        driver.shot("not-certain-why")
        app.alerts.buttons["OK"].tap()
        app.typeText("still-typing")
        XCTAssert(shows("still-typing"), "the keyboard is with the terminal")
    }

    func testConversationTouches() {
        run("seq 1 9 | sed 's/^/LEFT /'")
        newTab()
        run("cd ~/work")
        start("claude --mb 0.3", "Claude")
        newTab()
        run("seq 1 9 | sed 's/^/RIGHT /'")
        // The pages have more room for the finger without it.
        app.buttons["Hide Keyboard"].firstMatch.tap()
        driver.drag(terminal, from: left, to: right, speed: .fast)
        XCTAssert(toTerminal.waitForExistence(timeout: 5))
        driver.wait(1)
        driver.shot("reading-between")

        driver.note("up and down")
        for _ in 0..<3 { driver.drag(web, from: CGVector(dx: 0.5, dy: 0.3), to: CGVector(dx: 0.55, dy: 0.8), speed: .fast) }
        driver.wait(2)
        driver.shot("reading-scrolled")
        XCTAssert(toTerminal.exists, "scrolling does not turn the page")

        // Code that is wider than the screen goes to the side itself.
        let code = web.staticTexts.matching(NSPredicate(format: "label CONTAINS 'fn litres'")).allElementsBoundByIndex
        if let code = code.last(where: { web.frame.insetBy(dx: 0, dy: 60).contains(CGPoint(x: 200, y: $0.frame.midY)) }) {
            let start = code.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: 250, dy: 8))
            start.press(forDuration: 0, thenDragTo: start.withOffset(CGVector(dx: -200, dy: 0)))
            driver.wait(1)
            driver.shot("reading-code")
            XCTAssert(toTerminal.exists, "wide code pans, not the page")
        } else {
            XCTFail("no code on the screen")
        }

        let edge = CGVector(dx: 0.9, dy: 0.12)
        driver.note("slow drag of the conversation, held")
        driver.drag(web, from: edge, to: CGVector(dx: 0.3, dy: 0.12), speed: 200, hold: 1)
        driver.wait(1.5)
        driver.shot("reading-swiped")
        XCTAssert(shows("RIGHT 9"), "a swipe on the text turns the page")
        driver.drag(terminal, from: left, to: right, speed: .fast)
        driver.wait(1.5)
        XCTAssert(toTerminal.exists)
        driver.shot("reading-again")
        driver.drag(web, from: CGVector(dx: 0.1, dy: 0.12), to: CGVector(dx: 0.8, dy: 0.12), speed: .fast)
        driver.wait(1.5)
        XCTAssert(shows("LEFT 9"))
        driver.drag(terminal, from: right, to: left, speed: .fast)
        driver.wait(1.5)

        web.buttons["Previous Message of Mine"].firstMatch.tap()
        driver.wait(1)
        driver.shot("reading-jump")

        // The choice stays while the terminal is far away.
        toTerminal.tap()
        driver.wait(1)
        newTab()
        newTab()
        driver.wait(1)
        // Those of earlier tests are before it.
        app.buttons.matching(NSPredicate(format: "label CONTAINS 'claude in the garden'")).allElementsBoundByIndex.last?.tap()
        driver.wait(2)
        driver.shot("remembered")
        XCTAssert(toConversation.exists, "the choice stays")
    }

    func testConversationLinks() {
        run("mkdir -p plan; echo '<h1>It works</h1>' > plan/index.html; (python3 -m http.server 9090 --bind 127.0.0.1 >/dev/null 2>&1 &)")
        start("claude", "Claude")
        driver.wait(1)
        web.buttons.matching(NSPredicate(format: "label CONTAINS 'watering-of-the-tomatoes'")).allElementsBoundByIndex.last?.tap()
        XCTAssert(app.buttons["Add to the Message"].waitForExistence(timeout: 3), "the menu of a path")
        driver.shot("path")
        app.buttons["Add to the Message"].firstMatch.tap()
        driver.wait(1)
        XCTAssert((field("Claude").value as? String ?? "").contains("watering-of-the-tomatoes.md"))
        UIPasteboard.general.string = "from-the-clipboard"
        driver.wait(1)
        pasteKey.tap()
        driver.wait(1)
        driver.shot("path-added")
        XCTAssert((field("Claude").value as? String ?? "").contains("from-the-clipboard"), "the paste key fills the field")
        web.links.matching(NSPredicate(format: "label CONTAINS '127.0.0.1:9090'")).allElementsBoundByIndex.last?.tap()
        XCTAssert(app.staticTexts["It works"].waitForExistence(timeout: 10), "a server of the machine")
        driver.shot("server")
        app.buttons["Done"].firstMatch.tap()
        driver.wait(1)
        web.links.matching(NSPredicate(format: "label CONTAINS 'the guide'")).allElementsBoundByIndex.last?.tap()
        XCTAssert(XCUIApplication(bundleIdentifier: "com.apple.mobilesafari").wait(for: .runningForeground, timeout: 10), "a link opens in Safari")
        app.activate()
        driver.wait(2)
        driver.shot("back-in-the-conversation")
    }

    func testConversationLooks() {
        start("claude", "Claude")
        driver.shot("looks")
        say("ask", to: "Claude")
        driver.wait(3)
        driver.shot("looks-question")
        XCUIDevice.shared.orientation = .landscapeLeft
        driver.wait(2)
        driver.shot("looks-landscape")
        XCUIDevice.shared.orientation = .portrait
        driver.wait(2)
        app.terminate()
        app.launchArguments += ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]
        app.launch()
        driver.wait(9)
        start("claude", "Claude")
        driver.shot("large-text-conversation")
        say("ask", to: "Claude")
        driver.wait(3)
        driver.shot("large-text-question")
    }

    func testKeyboardAfterClose() {
        run("seq 1 9 | sed 's/^/LEFT /'")
        newTab()
        app.buttons.matching(NSPredicate(format: "isSelected == true")).firstMatch.press(forDuration: 1)
        app.buttons["Close Tab"].firstMatch.tap()
        XCTAssert(app.keyboards.firstMatch.waitForExistence(timeout: 5))
        driver.wait(2)
        driver.shot("keyboard-after-close")
        XCTAssert(app.keyboards.firstMatch.exists, "the keyboard stays open after a tab closed")
        run("echo typed-$((1+1))")
        XCTAssert(shows("typed-2"))
    }
}
