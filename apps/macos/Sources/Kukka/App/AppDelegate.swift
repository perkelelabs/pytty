import AppKit

final class AppDelegate: NSObject, NSApplicationDelegate {
    static var shared: AppDelegate { NSApp.delegate as! AppDelegate }

    private let factory: any SurfaceFactory = PlaceholderSurfaceFactory()
    private var controllers: [TerminalWindowController] = []
    private lazy var hotkeyWindow = HotkeyWindowController(factory: factory)
    private var hotKey: GlobalHotKey?
    private let services = ServiceProvider()

    func applicationWillFinishLaunching(_ notification: Notification) {
        Core.checkABI()
        NSApp.mainMenu = MainMenu.build()
        NSWindow.allowsAutomaticWindowTabbing = true
        // Our View menu has the full screen item; stop AppKit from adding another.
        UserDefaults.standard.set(false, forKey: "NSFullScreenMenuItemEverywhere")
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.servicesProvider = services
        NSApp.registerServicesMenuSendTypes([.string], returnTypes: [.string])
        _ = SecureInput.shared
        registerHotKey()
        if controllers.isEmpty { newWindow(nil) }
        #if DEBUG
        DebugAutomation.runIfRequested()
        #endif
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows: Bool) -> Bool {
        if !hasVisibleWindows { newWindow(nil) }
        return true
    }

    func applicationSupportsSecureRestorableState(_ app: NSApplication) -> Bool { true }

    /// Folders dropped on the Dock icon or opened with `open -a Kukka <dir>`.
    func application(_ application: NSApplication, open urls: [URL]) {
        for url in urls { openTerminal(at: url, asTab: false) }
    }

    // MARK: Windows and tabs

    @discardableResult
    private func makeController(config: SurfaceConfig = SurfaceConfig()) -> TerminalWindowController {
        let controller = TerminalWindowController(
            window: TerminalWindowController.makeWindow(), factory: factory, config: config)
        controller.onClose = { [weak self] closed in
            self?.controllers.removeAll { $0 === closed }
        }
        controllers.append(controller)
        return controller
    }

    private var keyTerminalWindow: NSWindow? {
        let key = NSApp.keyWindow ?? NSApp.mainWindow
        return key?.windowController is TerminalWindowController && key?.tabbingMode != .disallowed ? key : nil
    }

    func openTerminal(at url: URL, asTab: Bool) {
        var isDir: ObjCBool = false
        let exists = FileManager.default.fileExists(atPath: url.path, isDirectory: &isDir)
        let dir = exists && isDir.boolValue ? url : url.deletingLastPathComponent()
        let config = SurfaceConfig(workingDirectory: dir.path)
        asTab ? openTab(config: config) : openWindow(config: config)
        NSApp.activate()
    }

    private func openWindow(config: SurfaceConfig) {
        let controller = makeController(config: config)
        guard let window = controller.window else { return }
        if let last = keyTerminalWindow {
            window.setFrameTopLeftPoint(last.cascadeTopLeft(from: NSPoint(x: last.frame.minX, y: last.frame.maxY)))
        } else {
            window.center()
        }
        controller.showWindow(nil)
    }

    private func openTab(config: SurfaceConfig) {
        guard let current = keyTerminalWindow else { return openWindow(config: config) }
        let controller = makeController(config: config)
        guard let window = controller.window else { return }
        current.addTabbedWindow(window, ordered: .above)
        window.makeKeyAndOrderFront(nil)
    }

    @IBAction func newWindow(_ sender: Any?) { openWindow(config: SurfaceConfig()) }
    @IBAction func newTab(_ sender: Any?) { openTab(config: SurfaceConfig()) }

    @IBAction func selectTab(_ sender: Any?) {
        guard let item = sender as? NSMenuItem,
              let tabs = keyTerminalWindow?.tabbedWindows, item.tag <= tabs.count else { return }
        tabs[item.tag - 1].makeKeyAndOrderFront(nil)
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

    // MARK: Settings and security

    @IBAction func openSettings(_ sender: Any?) {
        // The native settings UI edits the core's TOML config; until then open the file.
        let url = FileManager.default.homeDirectoryForCurrentUser
            .appending(path: ".config/kukka/config.toml")
        if FileManager.default.fileExists(atPath: url.path) {
            NSWorkspace.shared.open(url)
        } else {
            NSWorkspace.shared.activateFileViewerSelecting([url.deletingLastPathComponent()])
        }
    }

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
        case #selector(selectTab(_:)):
            return item.tag <= (keyTerminalWindow?.tabbedWindows?.count ?? 0)
        default:
            return true
        }
    }
}
