import UIKit
import XCTest

/// The app as the user has it: programs on another machine, touches, and the keyboard of iOS.
/// Needs a tailnet with the machine `PYTTY_UI_MACHINE`, where the simulator is logged in (docs/ios.md).
@MainActor
final class UseTests: XCTestCase {
    let driver = Driver("com.perkelelabs.PyTTY.ios")
    var app: XCUIApplication { driver.app }
    var machine: String { Driver.setting("PYTTY_UI_MACHINE") ?? "desk" }

    var terminal: XCUIElement {
        app.descendants(matching: .any).matching(NSPredicate(format: "label == 'Terminal' AND value != nil AND elementType != %d", XCUIElement.ElementType.button.rawValue)).firstMatch
    }
    var text: String { terminal.value as? String ?? "" }

    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
        // Steps turn off the question about notifications.
        app.launchEnvironment["PYTTY_STEPS"] = "wait:5\nmachine:\(machine)\nwait:1\nnew-tab"
        if let server = Driver.setting("PYTTY_TAILNET_SERVER") { app.launchEnvironment["PYTTY_TAILNET_SERVER"] = server }
        driver.note("== \(name)")
        app.launch()
        driver.wait(9)
        run("cd ~/work; clear; echo ready-$((40+2))")
        XCTAssert(shows("ready-42"), "no shell on \(machine): \(text)")
    }

    override func tearDown() async throws {
        XCUIDevice.shared.orientation = .portrait
        app.terminate()
    }

    func run(_ command: String) { app.typeText(command + "\n") }

    func shows(_ part: String, within seconds: Double = 8) -> Bool {
        let end = Date().addingTimeInterval(seconds)
        while !text.contains(part) {
            guard Date() < end else { return false }
            driver.wait(0.3)
        }
        return true
    }

    func count(_ part: String) -> Int { text.replacingOccurrences(of: "\n", with: "").components(separatedBy: part).count - 1 }

    // MARK: Keys

    func testHeldDelete() {
        run("stty raw -echo; cat -v")
        driver.wait(1)
        let key = driver.key("delete")
        XCTAssert(key.exists)
        key.press(forDuration: 2)
        driver.wait(1)
        driver.shot("delete-2s")
        let first = count("^?")
        driver.note("2 s: \(first)")
        XCTAssertGreaterThan(first, 8, "a held key repeats")
        // iOS goes from characters to words after a while.
        key.press(forDuration: 7)
        driver.wait(1)
        driver.shot("delete-7s")
        driver.note("7 s more: \(count("^?") - first)")
        XCTAssertGreaterThan(count("^?") - first, 40, "a key held long goes on")
        app.buttons["Left"].firstMatch.press(forDuration: 2)
        driver.wait(1)
        driver.shot("left-2s")
        XCTAssertGreaterThan(count("^[[D") + count("^[OD"), 8, "a held arrow of the row repeats")
    }

    // MARK: Paste

    var pasteKey: XCUIElement { app.descendants(matching: .any).matching(NSPredicate(format: "label == 'Paste'")).firstMatch }

    func testPaste() {
        UIPasteboard.general.string = "echo from-key"
        driver.wait(1)
        XCTAssert(pasteKey.waitForExistence(timeout: 3))
        pasteKey.tap()
        XCTAssertFalse(driver.allowPaste(), "the key needs no question")
        XCTAssert(shows("echo from-key"))
        driver.shot("paste-key")

        run("")
        UIPasteboard.general.string = "echo one\necho two\n"
        driver.wait(1)
        pasteKey.tap()
        if app.alerts.buttons["Paste"].waitForExistence(timeout: 3) {
            driver.shot("paste-question")
            app.alerts.buttons["Paste"].tap()
        }
        XCTAssert(shows("echo two"))
        driver.wait(1)
        driver.shot("paste-lines")
        run("clear")

        UIPasteboard.general.url = URL(string: "https://example.com/a?b=c")
        driver.wait(1)
        pasteKey.tap()
        XCTAssert(shows("https://example.com/a?b=c"), "a copied link")
        driver.shot("paste-link")

        run("; clear")
        UIPasteboard.general.string = "echo from-menu"
        terminal.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).press(forDuration: 0.8)
        driver.wait(1)
        driver.shot("menu")
        let item = app.menuItems["Paste"].firstMatch
        XCTAssert(item.exists, "Paste in the menu")
        if item.exists { item.tap() }
        XCTAssertFalse(driver.allowPaste(), "the menu needs no question")
        XCTAssert(shows("echo from-menu"))
        driver.shot("paste-menu")

        run("; clear")
        UIPasteboard.general.string = "echo from-command-v"
        driver.wait(1)
        // The simulator loses the first key of a hardware keyboard that it just got.
        app.typeKey(.leftArrow, modifierFlags: [])
        driver.wait(2)
        app.typeKey("v", modifierFlags: .command)
        driver.allowPaste()
        XCTAssert(shows("echo from-command-v"), "Command V")
        driver.shot("paste-command-v")
    }

    func testPasteImage() {
        let image = UIGraphicsImageRenderer(size: CGSize(width: 300, height: 200)).image {
            UIColor.red.setFill()
            $0.fill(CGRect(x: 0, y: 0, width: 300, height: 200))
        }
        UIPasteboard.general.image = image
        app.typeText("file ")
        driver.wait(1)
        pasteKey.tap()
        driver.allowPaste()
        XCTAssert(shows("pasted", within: 15), "the path of the image")
        app.typeText("\n")
        XCTAssert(shows("image data", within: 5))
        driver.shot("paste-image")
    }

    // MARK: Pages

    func newTab(_ item: String = "New Tab") {
        app.buttons["New"].firstMatch.tap()
        app.buttons[item].firstMatch.tap()
        driver.wait(3)
    }

    let left = CGVector(dx: 0.1, dy: 0.5), right = CGVector(dx: 0.9, dy: 0.5)

    /// The two tabs show LEFT and RIGHT, and RIGHT is on the screen.
    private func twoTabs() {
        run("seq 1 9 | sed 's/^/LEFT /'")
        newTab()
        run("cd ~/work; seq 1 9 | sed 's/^/RIGHT /'")
        XCTAssert(shows("RIGHT 9"))
    }

    func testPages() {
        twoTabs()
        // `scripts/ui-test.sh` takes pictures while the last note says "drag".
        driver.note("slow drag past the middle, held")
        driver.drag(terminal, from: left, to: CGVector(dx: 0.75, dy: 0.5), speed: 200, hold: 2)
        driver.wait(1.5)
        driver.shot("after-long-drag")
        XCTAssert(shows("LEFT 9"), "a drag past the middle completes")
        driver.note("short drag, held")
        driver.drag(terminal, from: right, to: CGVector(dx: 0.65, dy: 0.5), speed: 100, hold: 1)
        driver.wait(1.5)
        driver.shot("after-short-drag")
        XCTAssert(shows("LEFT 9"), "a short drag goes back")
        driver.note("flick")
        driver.drag(terminal, from: right, to: CGVector(dx: 0.55, dy: 0.5), speed: .fast)
        driver.wait(1.5)
        driver.shot("after-flick")
        XCTAssert(shows("RIGHT 9"), "a flick completes")
        app.typeText("echo typed-after-swipe\n")
        XCTAssert(shows("typed-after-swipe"), "the keyboard is with the new page")
        driver.note("drag at the last tab, held")
        driver.drag(terminal, from: right, to: left, speed: 400, hold: 1)
        driver.wait(1.5)
        XCTAssert(shows("RIGHT 9"), "nothing after the last tab")

        // One after the other, without a wait.
        for _ in 0..<3 {
            driver.drag(terminal, from: left, to: right, speed: .fast)
            driver.drag(terminal, from: right, to: left, speed: .fast)
        }
        driver.wait(2)
        driver.shot("after-many-flicks")
        XCTAssert(shows("RIGHT 9"))

        app.buttons["Hide Keyboard"].firstMatch.tap()
        driver.wait(1)
        driver.drag(terminal, from: left, to: right, speed: .fast)
        driver.wait(1.5)
        driver.shot("pages-without-keyboard")
        XCTAssert(shows("LEFT 9"))
        XCTAssertFalse(app.keyboards.firstMatch.exists, "a swipe does not open the keyboard")
        terminal.tap()
        XCTAssert(app.keyboards.firstMatch.waitForExistence(timeout: 3))
    }

    // MARK: Programs

    func testPromptOfAnAgent() {
        run("claude")
        XCTAssert(toTerminal.waitForExistence(timeout: 10), "a new conversation")
        driver.wait(6)
        driver.shot("agent-conversation")
        toTerminal.tap()
        driver.wait(2)
        driver.shot("agent")
        app.typeText("Tämä on pitkä kehote, jossa on ääkkösiä ja öljyä. Korjaa se vielä, äläkä lähetä sitä")
        XCTAssert(shows("ääkkösiä ja öljyä"))
        driver.shot("agent-typed")
        driver.key("delete").press(forDuration: 1.5)
        driver.wait(1)
        driver.shot("agent-deleted")
        XCTAssertFalse(text.contains("lähetä sitä"), "held delete")
        // The space bar as a trackpad, then a word in the middle.
        let space = driver.key("space")
        space.coordinate(withNormalizedOffset: CGVector(dx: 0.7, dy: 0.5))
            .press(forDuration: 0.8, thenDragTo: space.coordinate(withNormalizedOffset: CGVector(dx: 0.3, dy: 0.5)), withVelocity: 100, thenHoldForDuration: 0.3)
        driver.wait(1)
        app.typeText("<TÄSSÄ>")
        driver.wait(1)
        driver.shot("agent-space-bar")
        XCTAssert(text.contains("<TÄSSÄ>"))
        XCTAssertFalse(text.replacingOccurrences(of: " ", with: "").contains("<TÄSSÄ>\n"), "the space bar moves the cursor")
        UIPasteboard.general.string = "liitetty teksti"
        driver.wait(1)
        pasteKey.tap()
        XCTAssert(shows("liitetty teksti"))
        driver.drag(terminal, from: left, to: right, speed: .fast)
        driver.wait(1.5)
        driver.drag(terminal, from: right, to: left, speed: .fast)
        driver.wait(1.5)
        driver.shot("agent-after-swipes")
        XCTAssert(shows("liitetty teksti"))
    }

    func testVimLessAndHtop() {
        run("vim note.txt")
        driver.wait(2)
        // Each pytty of a shared session answers the questions of vim, and vim takes the second
        // answers for keys that wait for one more.
        app.buttons["Escape"].firstMatch.tap()
        app.typeText("ihello äö world")
        app.buttons["Escape"].firstMatch.tap()
        driver.wait(1)
        driver.shot("vim")
        app.typeText(":wq\n")
        run("cat note.txt")
        XCTAssert(shows("hello äö world"))
        run("less long.txt")
        driver.wait(1)
        app.typeText(" ")
        driver.wait(1)
        driver.shot("less")
        driver.drag(terminal, from: CGVector(dx: 0.5, dy: 0.8), to: CGVector(dx: 0.5, dy: 0.2))
        driver.wait(1)
        driver.shot("less-scrolled")
        app.typeText("q")
        run("htop")
        driver.wait(3)
        driver.shot("htop")
        XCTAssert(text.contains("Load average") || text.contains("Tasks"))
        app.typeText("q")
        run("echo back-$((1+1))")
        XCTAssert(shows("back-2"))
    }

    /// As an agent does it: the tap that opened the keyboard was below the end of the terminal now.
    func testScrollInAProgramAboveTheKeyboard() {
        app.buttons["Hide Keyboard"].firstMatch.tap()
        driver.wait(1)
        terminal.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.95)).tap()
        driver.wait(1)
        run("printf '\\033[?1000h\\033[?1006h'; cat -v")
        driver.wait(1)
        driver.drag(terminal, from: CGVector(dx: 0.5, dy: 0.2), to: CGVector(dx: 0.5, dy: 0.8), speed: .fast)
        XCTAssert(shows("[<64;"), "the program hears of the scroll")
        driver.shot("scroll-above-keyboard")
    }

    func testScrollSelectAndLinks() {
        run("cat long.txt")
        XCTAssert(shows("line 400"))
        for _ in 0..<3 { driver.drag(terminal, from: CGVector(dx: 0.5, dy: 0.2), to: CGVector(dx: 0.5, dy: 0.9), speed: .fast) }
        driver.wait(2)
        driver.shot("scrolled-back")
        XCTAssertFalse(text.contains("line 400"))
        app.typeText("echo down-$((1+1))\n")
        XCTAssert(shows("down-2"), "typing goes to the end")

        run("printf '\\033[2J\\033[Hselectme here\\n'")
        driver.wait(1)
        UIPasteboard.general.string = "old"
        terminal.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: 8, dy: 12))
            .press(forDuration: 0.8, thenDragTo: terminal.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: 75, dy: 12)))
        driver.wait(1)
        driver.shot("selected")
        app.menuItems["Copy"].firstMatch.tap()
        driver.wait(1)
        // Not read here: iOS would ask, and the test would wait for ever.
        app.typeText("echo ")
        pasteKey.tap()
        XCTAssert(shows("echo selectme"), "the copy of the selection")
        driver.shot("copied")

        // A server of the machine, by a link on its own loopback.
        run("printf '\\033[2J\\033[H'; echo '<title>Of the machine</title><h1>It works</h1>' > index.html; (python3 -m http.server 8123 --bind 127.0.0.1 >/dev/null 2>&1 &); echo; echo 'http://127.0.0.1:8123/index.html?a=b'")
        driver.wait(2)
        driver.shot("link")
        tapLine(containing: "http://127.0.0.1:8123")
        XCTAssert(app.staticTexts["It works"].waitForExistence(timeout: 10), "the page of the machine")
        driver.shot("page")
        app.buttons["Done"].firstMatch.tap()
        driver.wait(1)
        run("pkill -f 'http.server 8123'; echo 'https://example.com/docs'")
        driver.wait(1)
        app.buttons["Hide Keyboard"].firstMatch.tap()
        driver.wait(1)
        tapLine(containing: "https://example.com/docs")
        let safari = XCUIApplication(bundleIdentifier: "com.apple.mobilesafari")
        XCTAssert(safari.wait(for: .runningForeground, timeout: 10), "a normal link opens in Safari")
        driver.shot("safari")
        app.activate()
        driver.wait(3)
        driver.shot("back-from-safari")
    }

    /// The last line on the screen that starts with `part`.
    func tapLine(containing part: String) {
        let lines = text.components(separatedBy: "\n")
        guard let index = lines.lastIndex(where: { $0.hasPrefix(part) }) else { return XCTFail("no line \(part): \(text)") }
        // The height of a line: 7 points of padding, and 14 lines and more in the page.
        let height = Double(terminal.frame.height) / Double(lines.count)
        terminal.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: 60, dy: 4 + height * (Double(index) + 0.5))).tap()
    }

    // MARK: The phone

    func testTurnBackgroundAndClose() {
        twoTabs()
        XCUIDevice.shared.orientation = .landscapeLeft
        driver.wait(2)
        driver.shot("landscape")
        driver.drag(terminal, from: left, to: right, speed: .fast)
        driver.wait(1.5)
        driver.shot("landscape-other-tab")
        XCTAssert(shows("LEFT 9"))
        XCUIDevice.shared.orientation = .portrait
        driver.wait(2)
        driver.shot("portrait")
        XCUIDevice.shared.press(.home)
        driver.wait(Double(Driver.setting("PYTTY_UI_SLEEP") ?? "") ?? 90)
        app.activate()
        let back = Date()
        run("echo awake-$((1+1))")
        XCTAssert(shows("awake-2", within: 20))
        driver.note("answered \(Date().timeIntervalSince(back)) s after the background")
        driver.shot("back")
        driver.drag(terminal, from: right, to: left, speed: .fast)
        driver.wait(1.5)
        XCTAssert(shows("RIGHT 9"))
        driver.shot("back-swiped")
        // Close the tab by its menu.
        app.buttons.matching(NSPredicate(format: "isSelected == true")).firstMatch.press(forDuration: 1)
        driver.wait(1)
        app.buttons["Close Tab"].firstMatch.tap()
        driver.wait(1)
        driver.shot("close-question")
        app.buttons["Close Tab"].firstMatch.tap()
        driver.wait(2)
        driver.shot("closed")
        XCTAssert(shows("LEFT 9"), "the tab before it is on the screen")
    }

    /// Runs `script` on the machine after this shell has lost its connection.
    private func later(_ script: String) {
        run("printf '%s' \"\(script)\" > later.sh; (setsid sh later.sh >/dev/null 2>&1 &); clear")
    }

    func testMachineRefusesAndComesBack() {
        run("p=$(pgrep -of '^tyttyy listen'); c=$(tr '\\0' ' ' < /proc/$p/cmdline)")
        later("sleep 3; kill $p; pkill -f 'tyttyy serve --socket'; sleep 25; exec $c")
        let note = app.staticTexts["\(machine) refused the connection"]
        XCTAssert(note.waitForExistence(timeout: 20), "the reason is on the screen")
        driver.shot("refused")
        app.typeText("echo kept-$((1+1))\n")
        XCTAssert(note.waitForNonExistence(timeout: 45))
        XCTAssert(shows("kept-2"), "what was typed meanwhile arrives")
        driver.shot("accepted-again")
    }

    func testNetworkGoesAndComesBack() {
        later("sleep 3; pkill -STOP tailscaled; sleep 60; pkill -CONT tailscaled")
        driver.wait(5)
        app.typeText("echo kept-$((1+1))\n")
        let note = app.staticTexts["\(machine) is offline"]
        driver.note("offline is shown: \(note.waitForExistence(timeout: 50))")
        driver.shot("offline")
        XCTAssert(shows("kept-2", within: 60), "what was typed meanwhile arrives")
        driver.shot("online-again")
        run("echo again-$((1+1))")
        XCTAssert(shows("again-2"))
    }

    func testKeysOfTheKeyboard() {
        run("stty raw -echo; cat -v")
        driver.wait(1)
        for key in ["t", "e", "h", "space", "space", "x"] { driver.key(key).tap() }
        driver.wait(1)
        driver.shot("typed-by-touch")
        XCTAssert(shows("teh  x", within: 3), "no correction and no full stop: \(text)")
        for _ in 0..<2 where !driver.key("ä").exists {
            app.buttons["Next keyboard"].firstMatch.tap()
            driver.wait(1)
        }
        driver.shot("next-keyboard")
        if driver.key("ä").exists {
            driver.key("ä").tap()
            XCTAssert(shows("M-CM-$"))
        } else {
            driver.note("no Finnish keyboard")
        }
    }

    func testLargeText() {
        app.terminate()
        app.launchArguments += ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"]
        app.launch()
        driver.wait(9)
        driver.shot("large-text")
        app.buttons["New"].firstMatch.tap()
        driver.wait(1)
        driver.shot("large-text-menu")
        app.buttons["New Tab"].firstMatch.tap()
        driver.wait(3)
        app.buttons["Machines and Spaces"].firstMatch.tap()
        driver.wait(1)
        driver.shot("large-text-machines")
    }

    func testMachinesAndSpaces() {
        app.buttons["Machines and Spaces"].firstMatch.tap()
        driver.wait(1)
        driver.shot("machines")
        app.buttons["Done"].firstMatch.exists ? app.buttons["Done"].firstMatch.tap() : app.swipeDown()
        driver.wait(1)
        newTab("New Space")
        run("echo space-$((1+1))")
        XCTAssert(shows("space-2"))
        driver.shot("new-space")
        newTab("New Agent")
        driver.wait(5)
        driver.shot("new-agent")
    }
}
