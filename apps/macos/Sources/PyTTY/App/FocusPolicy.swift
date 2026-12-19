import AppKit

/// Who may take keyboard focus. A scripted smoke run (debug builds with PYTTY_DEBUG_SCRIPT)
/// shares the machine with someone typing: it must never activate the app or make a window
/// key, or their keystrokes land in the test shell. Every place that shows a window or
/// activates goes through here.
enum FocusPolicy {
    static let isSmokeTest: Bool = {
        #if DEBUG || PYTTY_AUTOMATION
        ProcessInfo.processInfo.environment["PYTTY_DEBUG_SCRIPT"] != nil
        #else
        false
        #endif
    }()

    /// A keyboard run (`PYTTY_SMOKE_KEYBOARD=1`, the check `insert-path-keyboard`): a smoke run
    /// whose app activates and whose windows take the keyboard as outside smoke runs, so that
    /// keys go the way the window server sends them. macOS turns down the activation of an app
    /// started in the background; smoke.sh activates it with `open`. Only in a virtual machine
    /// (`kern.hv_vmm_present`, as host-gui-guard.sh), where nobody types; elsewhere the
    /// variable does nothing.
    static let keyboard: Bool = {
        guard isSmokeTest, ProcessInfo.processInfo.environment["PYTTY_SMOKE_KEYBOARD"] == "1" else { return false }
        var present: Int32 = 0
        var size = MemoryLayout<Int32>.size
        return sysctlbyname("kern.hv_vmm_present", &present, &size, nil, 0) == 0 && present == 1
    }()

    /// Whether the app activates and its windows take the keyboard: outside smoke runs, and
    /// in a keyboard run.
    static var takesFocus: Bool { !isSmokeTest || keyboard }

    /// `.accessory` for smoke runs other than keyboard runs: no Dock icon, no menu bar, never
    /// activated by launch.
    static var activationPolicy: NSApplication.ActivationPolicy {
        takesFocus ? .regular : .accessory
    }

    /// Shows a window; makes it key only outside smoke runs. There the app is never
    /// active, so panels must not hide on deactivation or they would never be seen.
    static func show(_ window: NSWindow) {
        LaunchTrace.mark("window_shown")
        guard !takesFocus else { return window.makeKeyAndOrderFront(nil) }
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
        guard !takesFocus else { return }
        window.level = .floating
        window.ignoresMouseEvents = true
    }

    static func activate(_ app: NSRunningApplication? = nil) {
        guard takesFocus else { return }
        if let app { app.activate() } else { NSApp.activate() }
    }

    /// Smoke runs abort (exit 3) the moment the app becomes active or a window of it becomes
    /// key, so a focus leak fails the run instead of going unnoticed. A non-activating panel
    /// that becomes key takes the keyboard (and `NSApp.isActive` turns true) without any
    /// activation notification, so the state is also looked at ten times a second.
    static func guardSmokeTest() {
        guard !takesFocus else { return }
        let center = NotificationCenter.default
        center.addObserver(forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main) { _ in
            stolen("the app became active")
        }
        center.addObserver(forName: NSWindow.didBecomeKeyNotification, object: nil, queue: .main) { note in
            stolen("a window became key (\(note.object.map { "\(type(of: $0))" } ?? "?"))")
        }
        let timer = Timer(timeInterval: 0.1, repeats: true) { _ in
            MainActor.assumeIsolated {
                if NSApp.isActive { stolen("the app is active") }
                if let key = NSApp.keyWindow { stolen("a window is key (\(type(of: key)))") }
            }
        }
        RunLoop.main.add(timer, forMode: .common)
    }

    /// Ends the smoke run. Nonisolated: the observers' and the timer's closures are `@Sendable`.
    private nonisolated static func stolen(_ what: String) -> Never {
        FileHandle.standardError.write(Data("pytty smoke: FOCUS STOLEN, \(what)\n".utf8))
        exit(3)
    }
}
