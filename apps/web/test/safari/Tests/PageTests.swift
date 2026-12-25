import UIKit
import XCTest

final class PageTests: Driver {
    func testPaste() {
        open()
        shot("start")
        UIPasteboard.general.string = "echo from-the-key"
        button("Paste").tap(); shot("paste-bubble"); allowPaste(); sleep(1); shot("paste-key")
        button("Enter").tap()
        UIPasteboard.general.string = "echo one\necho two\n"
        sleep(1); button("Paste").tap(); allowPaste(); sleep(1); shot("paste-lines")
        button("Control C").tap()
        // A program that does not know a paste gets the question of the page first.
        submit("cat")
        button("Paste").tap(); allowPaste(); sleep(1); shot("paste-lines-question")
        page.buttons.matching(identifier: "Paste").allElementsBoundByIndex.last?.tap(); sleep(1); shot("paste-lines-sure")
        button("Control C").tap()
        UIPasteboard.general.url = URL(string: "https://example.com/a?b=c")
        sleep(1); button("Paste").tap(); allowPaste(); sleep(1); shot("paste-link")
        button("Control C").tap()
        let size = CGSize(width: 300, height: 200)
        UIPasteboard.general.image = UIGraphicsImageRenderer(size: size).image { context in
            UIColor.red.setFill()
            context.fill(CGRect(origin: .zero, size: size))
        }
        sleep(1); button("Paste").tap(); allowPaste(); sleep(4); shot("paste-image")
        button("Control C").tap()
        focus(); field.press(forDuration: 1.2); sleep(1); shot("field-menu")
        if app.menuItems["Paste"].firstMatch.exists { app.menuItems["Paste"].firstMatch.tap(); sleep(4); shot("field-image") }
        button("Control C").tap()
        UIPasteboard.general.string = "echo by-long-press"
        sleep(1); at(0.6, 0.35).press(forDuration: 0.9); sleep(1); shot("long-press")
        button("Paste").tap(); allowPaste(); sleep(1); shot("long-press-paste")
        button("Control C").tap()
        sleep(1); button("Paste").tap(); sleep(1); at(0.5, 0.5).tap(); sleep(1); shot("paste-refused")
    }

    func testBackspace() {
        open()
        UIPasteboard.general.string = "echo " + String(repeating: "word ", count: 40)
        button("Paste").tap(); allowPaste(); sleep(1); shot("long-line")
        focus(); shot("keyboard")
        delete.tap(); delete.tap(); sleep(1); shot("backspace-twice")
        for i in 1...3 { delete.press(forDuration: 1.5); sleep(1); shot("backspace-held-short-\(i)") }
        delete.press(forDuration: 6); sleep(1); shot("backspace-held")
        button("Control C").tap()
        app.typeText("Hyvää yötä, åäö and more words here"); sleep(1); shot("draft")
        delete.press(forDuration: 2.5); sleep(1); shot("draft-backspace")
        delete.press(forDuration: 5); sleep(1); shot("draft-gone")
        button("Paste").tap(); allowPaste(); sleep(1)
        button("Backspace").press(forDuration: 3); sleep(1); shot("key-row-backspace")
        button("Control C").tap()
        submit("echo ääkköset"); shot("submitted")
    }

    /// Slow drags whose end is seen, flicks, and the edge that is for Safari.
    func testSwipe() {
        open()
        // Whole lines: the part of a neighbour that shows first is its other side.
        submit("clear; for i in $(seq 60); do printf '%040d\\n' $i; done")
        button("New Terminal").tap(); sleep(2)
        submit("clear; echo the second terminal")
        button("New Terminal").tap(); sleep(2)
        submit("clear; echo the third terminal")
        shot("third-with-keyboard")
        drag(0.3, 0.75, hold: 0); sleep(1); shot("second-with-keyboard")
        app.buttons["Done"].firstMatch.tap(); sleep(1); shot("no-keyboard")
        // The picture is taken by another thread while the finger is down.
        let half = expectation(description: "half")
        DispatchQueue.global().asyncAfter(deadline: .now() + 2.5) { self.shot("under-the-finger"); half.fulfill() }
        at(0.25, 0.4).press(forDuration: 0.01, thenDragTo: at(0.65, 0.4), withVelocity: 150, thenHoldForDuration: 3)
        wait(for: [half], timeout: 20)
        sleep(1); shot("after-a-long-drag")
        drag(0.3, 0.5, hold: 0.5); sleep(1); shot("short-goes-back")
        at(0.8, 0.4).press(forDuration: 0.01, thenDragTo: at(0.5, 0.4), withVelocity: 1500, thenHoldForDuration: 0)
        at(0.8, 0.4).press(forDuration: 0.01, thenDragTo: at(0.5, 0.4), withVelocity: 1500, thenHoldForDuration: 0)
        sleep(1); shot("two-flicks")
        at(0.8, 0.4).press(forDuration: 0.01, thenDragTo: at(0.2, 0.4), withVelocity: 1500, thenHoldForDuration: 0)
        sleep(1); shot("at-the-end")
        at(0.5, 0.3).press(forDuration: 0.01, thenDragTo: at(0.45, 0.6), withVelocity: 800, thenHoldForDuration: 0)
        sleep(1); shot("vertical")
    }

    func testAgent() {
        open()
        button("New Agent").tap(); sleep(2); shot("agent")
        focus(); shot("agent-keyboard")
        app.typeText("hyvää yötä, åäö. This is a long prompt that needs more than one row in the field, and it goes on")
        shot("agent-draft")
        // The space bar moves the caret.
        let space = app.keyboards.keys["space"].firstMatch
        let from = space.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
        from.press(forDuration: 1.2, thenDragTo: from.withOffset(CGVector(dx: -90, dy: 0)), withVelocity: 200, thenHoldForDuration: 0.2)
        app.typeText("[here]"); sleep(1); shot("agent-caret")
        app.keyboards.buttons["Return"].firstMatch.tap(); sleep(1); shot("agent-return")
        button("Send").tap(); sleep(2); shot("agent-answer")
        submit("and again"); sleep(1)
        button("Previous message of mine").tap(); sleep(1); shot("agent-previous")
        button("Next message of mine, or the end").tap(); sleep(1); shot("agent-next")
        up(3); shot("agent-scrolled-back")
        button("To the Newest").tap(); sleep(1); shot("agent-end")
    }

    func testPrograms() {
        open()
        submit("clear; seq 1 300 > numbers; echo 'one two three' > note; vim note"); sleep(1); shot("vim")
        app.typeText("ihei ääkköset \nxyz"); delete.tap(); delete.tap(); sleep(1); shot("vim-typed")
        button("Escape").tap()
        app.typeText(":wq\n"); sleep(1); shot("vim-closed")
        submit("cat note; less numbers"); sleep(1); shot("less")
        up(-2); shot("less-scrolled")
        app.typeText("q"); sleep(1); shot("less-closed")
        submit("clear; cat numbers"); up(3); shot("scrolled-back")
        submit("echo https://example.com/some/page"); sleep(1); shot("typing-goes-to-the-end")
    }

    func testSelection() {
        open()
        submit("clear; echo alpha beta gamma delta; echo https://example.com/page")
        shot("lines")
        app.buttons["Done"].firstMatch.tap(); sleep(1)
        at(0.35, 0.138).press(forDuration: 0.8, thenDragTo: at(0.5, 0.138), withVelocity: 200, thenHoldForDuration: 0.2)
        sleep(1); shot("selected")
        button("Copy").tap(); sleep(1); shot("copied")
        XCTAssertFalse(page.staticTexts["The program copied text"].exists, "one tap copies")
        at(0.5, 0.5).tap(); sleep(1); shot("selection-gone")
        button("Paste").tap(); allowPaste(); sleep(1); shot("copied-text-pasted")
        button("Control C").tap(); submit("clear; echo; echo https://example.com/page")
        app.buttons["Done"].firstMatch.tap(); sleep(1)
        at(0.2, 0.159).press(forDuration: 0.8); sleep(1); shot("link-menu")
        at(0.9, 0.95).tap(); sleep(1)
        at(0.2, 0.159).tap(); sleep(4); shot("link-opened")
    }

    func testLife() {
        open()
        submit("clear; echo before the rotation")
        XCUIDevice.shared.orientation = .landscapeLeft; sleep(3); shot("landscape-keyboard")
        app.buttons["Done"].firstMatch.tap(); sleep(1); shot("landscape")
        XCUIDevice.shared.orientation = .portrait; sleep(3); shot("portrait")
        focus(); app.typeText("a draft that stays")
        XCUIDevice.shared.press(.home); sleep(8); app.activate(); sleep(3); shot("back-from-the-home-screen")
        button("Machines, spaces and agents").tap(); sleep(1); shot("drawer")
        button("+ new").tap(); sleep(2); shot("new-space")
        button("Main Menu").tap(); sleep(1); shot("menu")
        page.menuItems["Close Tab"].firstMatch.tap(); sleep(2); shot("closed")
        button("Machines, spaces and agents").tap(); sleep(1)
        page.staticTexts["main"].firstMatch.tap(); sleep(4); shot("other-machine")
        // The drawer stays: the spaces of the machine are in it.
        page.staticTexts["away"].firstMatch.tap(); sleep(2); shot("machine-away")
    }

    /// Whoever runs this pauses the relay when the first note comes, and lets it go on after the second.
    func testNetwork() {
        open()
        submit("clear; echo before the pause"); sleep(1)
        note("pause now")
        let lost = page.staticTexts.containing(NSPredicate(format: "label CONTAINS 'onnecting'")).firstMatch
        XCTAssert(lost.waitForExistence(timeout: 90), "the page says that it has no connection")
        shot("no-network")
        focus(); app.typeText("written without a network"); sleep(1); shot("draft")
        note("go on now")
        XCTAssert(lost.waitForNonExistence(timeout: 60), "the page connects again by itself")
        sleep(2); shot("network-back")
        button("Send").tap(); sleep(2); shot("sent")
    }

    /// The page on the home screen: the keyboard opens and closes, and the field stays at the bottom.
    func testInstalled() {
        open()
        app.buttons["More"].firstMatch.tap(); sleep(1)
        // A new simulator shows a hint first, and the tap only ends that.
        if !app.buttons["Share"].firstMatch.exists { app.buttons["More"].firstMatch.tap(); sleep(1) }
        shot("safari-menu")
        app.buttons["Share"].firstMatch.tap(); sleep(2); shot("share")
        let add = app.cells["Add to Home Screen"].firstMatch
        for _ in 0..<4 where !add.isHittable { app.swipeUp(); sleep(1) }
        shot("share-more"); add.tap(); sleep(2); shot("add")
        app.buttons["Add"].firstMatch.tap(); sleep(3)
        board.icons["pytty"].firstMatch.tap(); sleep(6); shot("installed")
        let own = XCUIApplication(bundleIdentifier: "com.apple.webapp")
        let text = own.webViews.firstMatch.textViews["Text for the terminal"].firstMatch
        XCTAssert(text.waitForExistence(timeout: 10), "the page is there")
        let closed = text.frame.maxY
        let screen = own.windows.firstMatch.frame.maxY
        XCTAssertGreaterThan(closed, screen - 60, "no empty area below the field")
        text.tap(); sleep(2); shot("installed-keyboard"); note("field: closed \(closed), keyboard \(text.frame.maxY)")
        own.typeText("echo one\n"); sleep(1)
        own.webViews.firstMatch.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.2)).tap(); sleep(2)
        shot("installed-after-a-tap"); note("after a tap on the terminal \(text.frame.maxY)")
        if own.keyboards.firstMatch.exists { own.buttons["Done"].firstMatch.tap(); sleep(2) }
        shot("installed-closed"); note("closed again \(text.frame.maxY)")
        XCTAssertEqual(text.frame.maxY, closed, accuracy: 2, "the field is at the bottom again")
        XCUIDevice.shared.press(.home); sleep(3); own.activate(); sleep(3)
        own.webViews.firstMatch.buttons["Machines, spaces and agents"].firstMatch.tap(); sleep(1); shot("installed-drawer")
        shot("installed-back"); note("after the home screen \(text.frame.maxY)")
    }

    /// Scrolls back `times` screens with the finger, or on when it is less than 0.
    private func up(_ times: Int) {
        for _ in 0..<abs(times) {
            let (from, to) = times > 0 ? (0.16, 0.36) : (0.36, 0.16)
            at(0.5, from).press(forDuration: 0.01, thenDragTo: at(0.5, to), withVelocity: 1200, thenHoldForDuration: 0)
        }
        sleep(2)
    }

    private func drag(_ from: Double, _ to: Double, hold: Double) {
        at(from, 0.3).press(forDuration: 0.01, thenDragTo: at(to, 0.3), withVelocity: 600, thenHoldForDuration: hold)
    }
}
