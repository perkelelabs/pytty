import XCTest

/// Safari on the page, with a finger and the keyboard of iOS.
class Driver: XCTestCase {
    let app = XCUIApplication(bundleIdentifier: "com.apple.mobilesafari")
    let board = XCUIApplication(bundleIdentifier: "com.apple.springboard")
    static let out = URL(fileURLWithPath: "/tmp/pytty-safari")
    static var pictures = 0

    var page: XCUIElement { app.webViews.firstMatch }
    var field: XCUIElement { page.textViews["Text for the terminal"].firstMatch }

    override func setUp() {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    func open() {
        let url = ProcessInfo.processInfo.environment["PYTTY_URL"] ?? "http://127.0.0.1:18474/"
        app.launch()
        // Another address each time: Safari would show an old tab again, with an old page.
        XCUIDevice.shared.system.open(URL(string: "\(url)?\(Int(Date().timeIntervalSince1970))")!)
        XCTAssert(field.waitForExistence(timeout: 30), "the page is there")
        sleep(2)
    }

    func shot(_ name: String) {
        Self.pictures += 1
        let file = String(format: "%03d-%@.png", Self.pictures, name)
        do { try XCUIScreen.main.screenshot().pngRepresentation.write(to: Self.out.appendingPathComponent(file)) }
        catch { XCTFail("no picture: \(error)") }
    }

    func note(_ text: String) {
        let file = Self.out.appendingPathComponent("notes.txt")
        let old = (try? String(contentsOf: file, encoding: .utf8)) ?? ""
        try? (old + text + "\n").write(to: file, atomically: true, encoding: .utf8)
    }

    /// The small "Paste" of iOS over the page, or its question.
    func allowPaste() {
        for each in [app.menuItems["Paste"], app.buttons["Allow Paste"], board.buttons["Allow Paste"]] where each.firstMatch.waitForExistence(timeout: 1.5) {
            note("  iOS asked: \(each.firstMatch.label)")
            // By its place: a tap on the element first waits a minute for the page, which waits for it.
            each.firstMatch.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
            return
        }
        note("  iOS did not ask")
    }

    func button(_ name: String) -> XCUIElement { page.buttons[name].firstMatch }

    func at(_ x: Double, _ y: Double) -> XCUICoordinate {
        page.coordinate(withNormalizedOffset: CGVector(dx: x, dy: y))
    }

    func focus() {
        if !app.keyboards.firstMatch.exists { field.tap(); sleep(1) }
    }

    func submit(_ text: String) {
        focus()
        app.typeText(text)
        button("Send").tap()
        sleep(1)
    }

    var delete: XCUIElement { app.keyboards.keys["delete"].firstMatch }
}
