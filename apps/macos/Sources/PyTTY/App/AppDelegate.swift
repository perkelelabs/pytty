import AppKit
import PyTTYCore

final class AppDelegate: NSObject, NSApplicationDelegate {
    static var shared: AppDelegate { NSApp.delegate as! AppDelegate }

    let core: Core
    let windows: TerminalWindows
    private lazy var hotkeyWindow = HotkeyWindowController(windows: windows)
    /// The core window of the hotkey panel (0 before it opened).
    var hotkeyCoreWindow: UInt64 { hotkeyWindow.coreWindowID }
    private var settingsController: SettingsWindowController?
    private var settings: SettingsWindowController {
        if let settingsController { return settingsController }
        let model = SettingsModel(core: self.core)
        model.hotkeyProblem = self.hotKeyProblem
        let controller = SettingsWindowController(model: model)
        settingsController = controller
        return controller
    }
    var settingsWindow: SettingsWindowController { settings }
    private var hotKey: GlobalHotKey?
    private var hotKeyShortcut: String?
    /// Why `hotkey.shortcut` is not registered; Settings shows it under the recorder.
    private var hotKeyProblem: String?

    /// Made before AppKit starts (main.swift): the core, its scripting socket and the shells of
    /// the first windows start while NSApplication sets up (40 to 75 ms), so a shell's prompt
    /// is ready sooner. Nothing here touches AppKit, the window server or the GPU; the
    /// windows appear once the app has finished launching (`TerminalWindows.start`).
    override init() {
        // Smoke runs keep the saved session (and everything else in the state directory)
        // private: `PYTTY_STATE_DIR` to test restore across runs, else a temp directory.
        if FocusPolicy.isSmokeTest {
            let env = ProcessInfo.processInfo.environment
            let dir = env["PYTTY_STATE_DIR"] ?? NSTemporaryDirectory() + "pytty-smoke-state-\(ProcessInfo.processInfo.processIdentifier)"
            setenv("XDG_STATE_HOME", dir, 1)
        }
        Log.installCoreSink()
        StallWatchdog.shared.start()
        core = Core()
        LaunchTrace.mark("core")
        // Before the first window, so every session gets PYTTY_SOCKET. Smoke runs use a
        // private socket and never take over the real one.
        core.startIPC(socketPath: FocusPolicy.isSmokeTest
            ? NSTemporaryDirectory() + "pytty-smoke-\(ProcessInfo.processInfo.processIdentifier).sock" : nil)
        // Smoke runs never read the user's iTerm2 settings: smoke.sh points this at the
        // test fixture, and without it there are none.
        if FocusPolicy.isSmokeTest, ProcessInfo.processInfo.environment["PYTTY_ITERM2_DIR"] == nil {
            setenv("PYTTY_ITERM2_DIR", "/nonexistent", 1)
        }
        windows = TerminalWindows(core: core)
        super.init()
        windows.onShowHotkeyWindow = { [weak self] in self?.hotkeyWindow.show() }
        windows.onHotkeyWindowClosed = { [weak self] in self?.hotkeyWindow.windowDidClose() }
        windows.onToggleHotkeyWindow = { [weak self] in self?.hotkeyWindow.toggle() }
        windows.onHotkeyFrameInputsChanged = { [weak self] window in self?.hotkeyWindow.frameInputsChanged(window: window) }
        windows.onShowUi = { [weak self] ui in self?.show(ui) }
        windows.onActivityChanged = { [weak self] in self?.paletteController?.activityChanged() }
        windows.onConfigChanged = { [weak self] in self?.configChanged() }
        windows.onUpdateNoticeChanged = { [weak self] in self?.updateNoticeChanged() }
        // The colour scheme follows the system appearance from the first frame.
        core.setAppearance(dark: systemIsDark)
        // The app shows spaces (ADR 0030): before the restore, which then keeps them.
        core.setShowsSpaces(true)
        // And the machines above them (ADR 0037).
        core.setShowsMachines(true)
        // The last session comes back with `[restore] enabled` (or after a relaunch);
        // otherwise a fresh window unless only a waiting hotkey window was restored.
        if core.restoreOnLaunch() == 0 && core.waitingHotkeyWindow == 0 { newWindow() }
        core.watchInstalledBuild()
        LaunchTrace.mark("shell_spawned")
    }

    func applicationWillFinishLaunching(_ notification: Notification) {
        LaunchTrace.mark("will_finish_launching")
        NSApp.mainMenu = MainMenu.build(core)
        LaunchTrace.mark("menu")
        NSWindow.allowsAutomaticWindowTabbing = true
        // Our View menu has the core's full screen item; stop AppKit from adding another.
        UserDefaults.standard.set(false, forKey: "NSFullScreenMenuItemEverywhere")
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        LaunchTrace.mark("did_finish_launching")
        NSApp.registerServicesMenuSendTypes([.string], returnTypes: [.string])
        _ = SecureInput.shared
        keepHeldKeyFromFields()
        followAppearance()
        registerHotKey()
        // The windows of the sessions started in init.
        LaunchTrace.mark("windows_start")
        windows.start()
        core.finishStartup()
        if core.hotkeyWasShown { hotkeyWindow.show() }
        NSWorkspace.shared.notificationCenter.addObserver(
            self, selector: #selector(activeSpaceDidChange),
            name: NSWorkspace.activeSpaceDidChangeNotification, object: nil)
        offerITerm2Import()
        #if DEBUG || PYTTY_AUTOMATION
        DebugAutomation.runIfRequested()
        #endif
    }

    /// The action of a key sequence can open a text field (the palette, Find, Settings) while
    /// its second key is still down. The core holds that key until its release, and its
    /// repeats must not type in the field: they stop here, and the release (or a new press,
    /// when the release went elsewhere) ends the hold. A terminal gives its keys to the core,
    /// which does the same there.
    private func keepHeldKeyFromFields() {
        NSEvent.addLocalMonitorForEvents(matching: [.keyDown, .keyUp]) { [core] event in
            // Local monitors run on the main thread; the event never leaves it.
            nonisolated(unsafe) let event = event
            let swallowed = MainActor.assumeIsolated { () -> Bool in
                guard !(event.window?.firstResponder is TerminalView),
                      pytty_app_held_key(core.handle, event.keyCode) else { return false }
                guard event.type == .keyDown, event.isARepeat else {
                    pytty_app_held_key_released(core.handle, event.keyCode)
                    return false
                }
                return true
            }
            return swallowed ? nil : event
        }
    }

    func applicationDidBecomeActive(_ notification: Notification) {
        core.checkInstalledBuild()
    }

    @objc private func activeSpaceDidChange() {
        windows.recordWindowSpaces()
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows: Bool) -> Bool {
        if !hasVisibleWindows { newWindow() }
        return true
    }

    /// Quitting goes through the core's `quit`, which asks first when programs still run
    /// and then sends QUIT (Dock menu, logout and the menu all end up here).
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard !windows.quitting else { return .terminateNow }
        let pane = windows.anyPane
        guard pane != nil || core.waitingHotkeyWindow != 0 else { return .terminateNow }
        core.perform(endProgramsOnQuit ? "quit_and_end_programs" : "quit", pane: pane)
        endProgramsOnQuit = false
        return .terminateCancel
    }

    /// The next quit ends the programs in the panes even with `[restore] processes`
    /// (Quit and End Programs without a terminal in the responder chain; automation's `quit`).
    var endProgramsOnQuit = false

    func applicationWillTerminate(_ notification: Notification) {
        windows.recordWindowSpaces()
        core.saveOnQuit()
        let shouldRelaunch = core.restarting
        // No notification stays in Notification Center for a pane that is gone (ADR 0002).
        windows.attention.withdraw(core.takeNotifications(), wait: true)
        // Renderers reference the views' layers: free them before the sessions go.
        windows.closeAll()
        core.shutdown()
        if shouldRelaunch { Relauncher.spawnWaiter() }
    }

    func applicationSupportsSecureRestorableState(_ app: NSApplication) -> Bool { true }

    private func newWindow() {
        if core.openWindow() == 0 { NSLog("pytty: could not start a shell") }
    }

    /// The config was (re)loaded or edited: menus, hotkey, appearance, Settings.
    private func configChanged() {
        if let menu = NSApp.mainMenu { MainMenu.refresh(menu, core) }
        registerHotKey()
        applyAppearance()
        settings.model.hotkeyProblem = hotKeyProblem
        settings.model.reload()
    }

    private func updateNoticeChanged() {
        if let menu = NSApp.mainMenu { MainMenu.refresh(menu, core) }
    }

    // MARK: Appearance

    /// The system appearance, even while `theme.appearance` forces the app's.
    private var systemIsDark: Bool {
        UserDefaults.standard.string(forKey: "AppleInterfaceStyle") == "Dark"
    }

    /// The core picks dark / light colour schemes from the system appearance it is told about;
    /// `theme.appearance` can force one for the window chrome too.
    private func followAppearance() {
        applyAppearance()
        DistributedNotificationCenter.default().addObserver(
            self, selector: #selector(systemAppearanceChanged),
            name: NSNotification.Name("AppleInterfaceThemeChangedNotification"), object: nil)
    }

    @objc private func systemAppearanceChanged() {
        // The defaults value updates just after the notification.
        DispatchQueue.main.async { [weak self] in self?.applyAppearance() }
    }

    private func applyAppearance() {
        core.setAppearance(dark: systemIsDark)
        let forced: NSAppearance? = switch core.configString("theme.appearance") {
        case "dark": NSAppearance(named: .darkAqua)
        case "light": NSAppearance(named: .aqua)
        default: nil
        }
        if NSApp.appearance?.name != forced?.name { NSApp.appearance = forced }
        windows.reloadSidebarLook()
        windows.refreshThemeColors()
        settingsController?.model.updateAppearance(dark: core.chromeIsDark(systemDark: systemIsDark))
    }

    // MARK: Settings and config

    @IBAction func showSettings(_ sender: Any?) { settings.show() }

    private var paletteController: CommandPaletteController?
    /// The command palette and the activity list, made on first use.
    var palette: CommandPaletteController {
        if let paletteController { return paletteController }
        let palette = CommandPaletteController(core: core)
        paletteController = palette
        return palette
    }
    private var shortcutsOverlayController: ShortcutsOverlayController?
    /// The multi-column keybindings reference overlay (`prefix+?`), made on first use.
    var shortcutsOverlay: ShortcutsOverlayController {
        if let shortcutsOverlayController { return shortcutsOverlayController }
        let overlay = ShortcutsOverlayController(core: core)
        shortcutsOverlayController = overlay
        return overlay
    }
    private(set) lazy var iTerm2Import = ITerm2ImportWindowController(core: core)

    /// App UI the core's actions ask for.
    private func show(_ ui: PyTTYUi) {
        switch ui {
        case PYTTY_UI_PREFERENCES: settings.show()
        case PYTTY_UI_SHORTCUTS:
            settings.show()
            settings.select(section: SettingsWindowController.shortcutsPage)
        case PYTTY_UI_SHORTCUTS_OVERLAY: shortcutsOverlay.show(over: paletteParent)
        case PYTTY_UI_FIND_GLOBALLY: windows.globalFind.show()
        case PYTTY_UI_IMPORT_SETTINGS: iTerm2Import.show()
        case PYTTY_UI_COMMAND_PALETTE: palette.show(over: paletteParent)
        case PYTTY_UI_ACTIVITY: palette.show(over: paletteParent, activity: true)
        default:
            NSSound.beep()
        }
    }

    /// The window the palette or overlay opens over: not an open popup itself, or each open
    /// would move it down.
    private var paletteParent: NSWindow? {
        [NSApp.keyWindow, NSApp.mainWindow].lazy.compactMap { $0 }.first {
            $0 !== self.paletteController?.window && $0 !== self.shortcutsOverlayController?.window
        }
    }

    /// Opens the config file in the user's editor, creating it from the template if needed.
    func openConfigFile() {
        if let pane = windows.keyPane ?? windows.anyPane {
            core.perform("open_config", pane: pane)
        } else if let path = core.configPath {
            NSWorkspace.shared.open(URL(filePath: path))
        }
    }

    /// "Show Problems" of the config banner: the Settings on the Problems page.
    func showProblems() {
        settings.show()
        settings.select(section: SettingsWindowController.problemsPage)
    }

    // MARK: Actions when no terminal is focused

    /// Reached when no TerminalView is in the responder chain (no window open).
    @IBAction func performCoreAction(_ sender: Any?) {
        let id = (sender as? NSMenuItem)?.representedObject as? String
        switch id {
        case "new_window", "new_tab": newWindow()
        // Settings in front: from the pane of the terminal window behind it.
        case "first_agent", "next_agent", "previous_agent":
            if let id, let pane = windows.keyPane ?? windows.frontPane { core.perform(id, pane: pane) }
        case "undo_close": core.perform("undo_close", pane: nil)
        case "open_config": openConfigFile()
        case "preferences": settings.show()
        case "show_shortcuts": show(PYTTY_UI_SHORTCUTS)
        case "show_shortcuts_overlay": show(PYTTY_UI_SHORTCUTS_OVERLAY)
        case "show_activity": show(PYTTY_UI_ACTIVITY)
        case "import_settings": iTerm2Import.show()
        case "quit": NSApp.terminate(nil)
        case "quit_and_end_programs":
            endProgramsOnQuit = true
            NSApp.terminate(nil)
        case "relaunch_to_update":
            core.perform("relaunch_to_update", pane: windows.keyPane ?? windows.anyPane)
        default: break
        }
    }

    // MARK: Hotkey window

    /// Registers `hotkey.shortcut` (empty turns it off); re-registers when it changes.
    private func registerHotKey() {
        let shortcut = core.configString("hotkey.shortcut") ?? ""
        guard shortcut != hotKeyShortcut else { return }
        hotKeyShortcut = shortcut
        hotKey = nil
        hotKeyProblem = nil
        let parsed = pytty_parse_shortcut(shortcut)
        guard parsed.valid else {
            if !shortcut.isEmpty {
                NSLog("pytty: invalid hotkey.shortcut \(shortcut)")
                hotKeyProblem = "\(shortcut) is not a key that macOS can register. Record another one."
            }
            return
        }
        var flags: NSEvent.ModifierFlags = []
        if parsed.mods & UInt16(PYTTY_MODS_CTRL) != 0 { flags.insert(.control) }
        if parsed.mods & UInt16(PYTTY_MODS_ALT) != 0 { flags.insert(.option) }
        if parsed.mods & UInt16(PYTTY_MODS_SHIFT) != 0 { flags.insert(.shift) }
        if parsed.mods & UInt16(PYTTY_MODS_SUPER) != 0 { flags.insert(.command) }
        hotKey = GlobalHotKey(keyCode: parsed.keycode, modifiers: flags) { [weak self] in
            self?.hotkeyWindow.toggle()
        }
        if hotKey == nil {
            NSLog("pytty: could not register the hotkey window shortcut \(shortcut)")
            let keys = ShortcutRecorder.RecorderButton.display(shortcut)
            hotKeyProblem = "\(keys) does not work: another app uses it, or macOS does not allow it "
                + "(add Control or Command). Record another one."
        }
    }

    @IBAction func toggleHotkeyWindow(_ sender: Any?) { hotkeyWindow.toggle() }
    func hideHotkeyWindow() { hotkeyWindow.hide() }

    // MARK: Command line tool

    @IBAction func importFromITerm2(_ sender: Any?) { iTerm2Import.show() }

    /// First launch (no config file yet) with iTerm2's settings on the Mac: offer to bring
    /// them over, as a sheet on the first window, until imported or declined with Never.
    /// Never in smoke runs (the `import:offer` step shows it).
    private func offerITerm2Import() {
        let configMissing = core.configPath.map { !FileManager.default.fileExists(atPath: $0) } ?? false
        guard !FocusPolicy.isSmokeTest, configMissing,
              !UserDefaults.standard.bool(forKey: ITerm2ImportWindowController.declinedKey),
              Core.iTerm2Available else { return }
        whenWindowExists { [weak self] window in self?.iTerm2Import.offer(on: window) }
    }

    /// Runs `body` with the first terminal window once the core's first window is shown
    /// (it appears with the next event batch).
    private func whenWindowExists(tries: Int = 50, _ body: @escaping (NSWindow) -> Void) {
        if let window = windows.anyPane.flatMap({ windows.view(for: $0)?.window }) { return body(window) }
        guard tries > 0 else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { [weak self] in
            self?.whenWindowExists(tries: tries - 1, body)
        }
    }

    /// Opens the third-party licences bundled as `Resources/licenses.md`.
    @IBAction func showAcknowledgements(_ sender: Any?) {
        guard let url = Bundle.main.url(forResource: "licenses", withExtension: "md") else {
            NSSound.beep()
            return
        }
        if FocusPolicy.isSmokeTest {
            NSLog("pytty: would open \(url.path)")
            return
        }
        NSWorkspace.shared.open(url)
    }

    /// Links `PyTTY.app/Contents/Resources/bin/pytty` into /usr/local/bin, asking for an
    /// administrator password when that directory is not writable.
    @IBAction func installCommandLineTool(_ sender: Any?) {
        let source = Bundle.main.bundleURL.appending(path: "Contents/Resources/bin/pytty").path
        let target = "/usr/local/bin/pytty"
        let command = "mkdir -p /usr/local/bin && ln -sf '\(source)' \(target)"
        let fm = FileManager.default
        try? fm.removeItem(atPath: target)
        if (try? fm.createSymbolicLink(atPath: target, withDestinationPath: source)) != nil {
            return info("The pytty command is installed.", "\(target) now runs the CLI of this app.")
        }
        let alert = NSAlert()
        alert.messageText = "Install the pytty command?"
        alert.informativeText = "This links \(target) to the CLI inside PyTTY.app. /usr/local/bin needs an "
            + "administrator password. You can also run:\n\nsudo \(command)"
        alert.addButton(withTitle: "Install")
        alert.addButton(withTitle: "Copy Command")
        alert.addButton(withTitle: "Cancel")
        switch alert.runModal() {
        case .alertFirstButtonReturn:
            let script = "do shell script \"\(command.replacingOccurrences(of: "\"", with: "\\\""))\" with administrator privileges"
            var error: NSDictionary?
            NSAppleScript(source: script)?.executeAndReturnError(&error)
            if let error { info("The pytty command was not installed.", "\(error[NSAppleScript.errorMessage] ?? error)") }
            else { info("The pytty command is installed.", "\(target) now runs the CLI of this app.") }
        case .alertSecondButtonReturn:
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString("sudo \(command)", forType: .string)
        default:
            break
        }
    }

    private func info(_ message: String, _ detail: String) {
        let alert = NSAlert()
        alert.messageText = message
        alert.informativeText = detail
        alert.runModal()
    }

    /// The standard panel, with the version of `pytty --version` (Info.plist has only numbers).
    /// Without the build number of Info.plist, which the panel adds in parentheses: it is the
    /// count of commits, which the commit in the version already says (issue 32).
    @IBAction func showAbout(_ sender: Any?) {
        NSApp.orderFrontStandardAboutPanel(options: [.applicationVersion: Core.version, .version: ""])
    }

    @IBAction func undo(_ sender: Any?) {
        core.perform("undo_close", pane: nil)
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
        case #selector(undo(_:)):
            return core.actionState("undo_close", pane: nil).enabled
        case #selector(performCoreAction(_:)):
            let id = item.representedObject as? String ?? ""
            if id == "import_settings" { return Core.iTerm2Available }
            if id == "undo_close" { return core.actionState("undo_close", pane: nil).enabled }
            if ["first_agent", "next_agent", "previous_agent"].contains(id) {
                return core.actionState(id, pane: windows.keyPane ?? windows.frontPane).enabled
            }
            if id == "relaunch_to_update" { return core.updateWaits }
            return ["new_window", "new_tab", "open_config", "preferences", "show_shortcuts", "show_shortcuts_overlay",
                    "show_activity", "quit", "quit_and_end_programs"].contains(id)
        default:
            return true
        }
    }
}
