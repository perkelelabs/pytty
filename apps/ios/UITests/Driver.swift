import XCTest

/// Real touches and the keyboard of iOS, for an app that is a parameter. A picture and a line of
/// text after each step go to a folder on the Mac, to be looked at.
@MainActor
struct Driver {
    let app: XCUIApplication
    private let folder: URL
    private static var count = 0
    private let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")

    /// `TEST_RUNNER_<name>` in the environment of xcodebuild.
    static func setting(_ name: String) -> String? { ProcessInfo.processInfo.environment[name] }

    init(_ bundle: String) {
        app = XCUIApplication(bundleIdentifier: bundle)
        folder = URL(filePath: Self.setting("PYTTY_UI_SHOTS") ?? NSTemporaryDirectory())
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    }

    func shot(_ name: String) {
        Self.count += 1
        let file = folder.appending(path: String(format: "%03d-%@.png", Self.count, name))
        try? XCUIScreen.main.screenshot().pngRepresentation.write(to: file)
        note("shot \(file.lastPathComponent)")
    }

    func note(_ text: String) {
        let file = folder.appending(path: "notes.txt")
        if !FileManager.default.fileExists(atPath: file.path) { try? Data().write(to: file) }
        guard let handle = try? FileHandle(forWritingTo: file) else { return }
        handle.seekToEndOfFile()
        handle.write(Data("\(text)\n".utf8))
        try? handle.close()
    }

    func wait(_ seconds: Double) { RunLoop.current.run(until: Date().addingTimeInterval(seconds)) }

    /// Answers the question of iOS before an app reads the clipboard. False when there is none.
    @discardableResult
    func allowPaste(_ allow: Bool = true) -> Bool {
        for owner in [springboard, app] {
            let button = owner.buttons[allow ? "Allow Paste" : "Don’t Allow Paste"].firstMatch
            guard button.waitForExistence(timeout: 1) else { continue }
            note("iOS asked before the paste")
            button.tap()
            return true
        }
        return false
    }

    /// Down at `from`, along the points, and up, as one finger. Points are parts of `element`.
    func drag(_ element: XCUIElement, from: CGVector, to: CGVector, speed: XCUIGestureVelocity = .default, hold: Double = 0) {
        element.coordinate(withNormalizedOffset: from)
            .press(forDuration: 0, thenDragTo: element.coordinate(withNormalizedOffset: to), withVelocity: speed, thenHoldForDuration: hold)
    }

    func key(_ name: String) -> XCUIElement {
        let key = app.keyboards.keys[name].firstMatch
        return key.exists ? key : app.keyboards.buttons[name].firstMatch
    }
}
