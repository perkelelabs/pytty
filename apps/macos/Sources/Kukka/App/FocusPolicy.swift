import AppKit

/// Who may take keyboard focus. A scripted smoke run (debug builds with KUKKA_DEBUG_SCRIPT)
/// shares the machine with someone typing: it must never activate the app or make a window
/// key, or their keystrokes land in the test shell. Every place that shows a window or
/// activates goes through here.
enum FocusPolicy {
    static let isSmokeTest: Bool = {
        #if DEBUG || KUKKA_AUTOMATION
        ProcessInfo.processInfo.environment["KUKKA_DEBUG_SCRIPT"] != nil
        #else
        false
        #endif
    }()

    /// `.accessory` for smoke runs: no Dock icon, no menu bar, never activated by launch.
    static var activationPolicy: NSApplication.ActivationPolicy {
        isSmokeTest ? .accessory : .regular
    }

    /// Shows a window; makes it key only outside smoke runs. There the app is never
    /// active, so panels must not hide on deactivation or they would never be seen.
    static func show(_ window: NSWindow) {
        LaunchTrace.mark("window_shown")
        guard isSmokeTest else { return window.makeKeyAndOrderFront(nil) }
        (window as? NSPanel)?.hidesOnDeactivate = false
        shield(window)
        window.orderFrontRegardless()
    }

    /// In smoke runs the window floats above the app the user is in (an inactive app's
    /// windows are ordered below the active app's, and the renderer presents nothing while
    /// a window is covered) and lets clicks through to it: a click on a test window that
    /// popped up over the user's work would activate the app. (Scripted events are sent to
    /// the window directly.)
    static func shield(_ window: NSWindow) {
        guard isSmokeTest else { return }
        window.level = .floating
        window.ignoresMouseEvents = true
    }

    static func activate(_ app: NSRunningApplication? = nil) {
        guard !isSmokeTest else { return }
        if let app { app.activate() } else { NSApp.activate() }
    }

    /// Smoke runs abort (exit 3) the moment the app becomes active, so a focus leak fails
    /// the run instead of going unnoticed.
    static func guardSmokeTest() {
        guard isSmokeTest else { return }
        NotificationCenter.default.addObserver(
            forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main
        ) { _ in
            FileHandle.standardError.write(Data("kukka smoke: FOCUS STOLEN, the app became active\n".utf8))
            exit(3)
        }
    }
}
