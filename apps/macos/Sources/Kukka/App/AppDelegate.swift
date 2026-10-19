import AppKit

final class AppDelegate: NSObject, NSApplicationDelegate {
    static var shared: AppDelegate { NSApp.delegate as! AppDelegate }

    private(set) var core: Core!
    private(set) var windows: TerminalWindows!
    private lazy var hotkeyWindow = HotkeyWindowController(windows: windows)
    private var hotKey: GlobalHotKey?
    private var appearanceObservation: NSKeyValueObservation?

    func applicationWillFinishLaunching(_ notification: Notification) {
        core = Core()
        windows = TerminalWindows(core: core)
        NSApp.mainMenu = MainMenu.build(core)
        windows.onConfigReloaded = { [weak self] in
            guard let self, let menu = NSApp.mainMenu else { return }
            MainMenu.refresh(menu, self.core)
        }
        NSWindow.allowsAutomaticWindowTabbing = true
        // Our View menu has the core's full screen item; stop AppKit from adding another.
        UserDefaults.standard.set(false, forKey: "NSFullScreenMenuItemEverywhere")
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.registerServicesMenuSendTypes([.string], returnTypes: [.string])
        _ = SecureInput.shared
        followAppearance()
        registerHotKey()
        newWindow()
        #if DEBUG || KUKKA_AUTOMATION
        DebugAutomation.runIfRequested()
        #endif
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows: Bool) -> Bool {
        if !hasVisibleWindows { newWindow() }
        return true
    }

    func applicationWillTerminate(_ notification: Notification) {
        // Renderers reference the views' layers: free them before the sessions go.
        windows.closeAll()
        core.shutdown()
    }

    func applicationSupportsSecureRestorableState(_ app: NSApplication) -> Bool { true }

    private func newWindow() {
        if core.openWindow() == 0 { NSLog("kukka: could not start a shell") }
    }

    /// The core's light/dark themes follow the system appearance.
    private func followAppearance() {
        applyAppearance()
        appearanceObservation = NSApp.observe(\.effectiveAppearance) { [weak self] _, _ in
            MainActor.assumeIsolated { self?.applyAppearance() }
        }
    }

    private func applyAppearance() {
        core.setAppearance(dark: NSApp.effectiveAppearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua)
    }

    // MARK: Actions when no terminal is focused

    /// Reached when no TerminalView is in the responder chain (no window open).
    @IBAction func performCoreAction(_ sender: Any?) {
        switch (sender as? NSMenuItem)?.representedObject as? String {
        case "new_window", "new_tab": newWindow()
        case "quit": NSApp.terminate(nil)
        default: break
        }
    }

    // MARK: Hotkey window

    /// Default ctrl+` until the core config provides the shortcut.
    private func registerHotKey() {
        hotKey = GlobalHotKey(keyCode: 0x32, modifiers: .control) { [weak self] in
            self?.hotkeyWindow.toggle()
        }
        if hotKey == nil { NSLog("kukka: could not register the hotkey window shortcut") }
    }

    @IBAction func toggleHotkeyWindow(_ sender: Any?) { hotkeyWindow.toggle() }

    @IBAction func toggleSecureKeyboardEntry(_ sender: Any?) {
        SecureInput.shared.isRequested.toggle()
    }
}

extension AppDelegate: NSMenuItemValidation {
    func validateMenuItem(_ item: NSMenuItem) -> Bool {
        switch item.action {
        case #selector(toggleSecureKeyboardEntry(_:)):
            item.state = SecureInput.shared.isRequested ? .on : .off
            return true
        case #selector(performCoreAction(_:)):
            return ["new_window", "new_tab", "quit"].contains(item.representedObject as? String ?? "")
        default:
            return true
        }
    }
}
