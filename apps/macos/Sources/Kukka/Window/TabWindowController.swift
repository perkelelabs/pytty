import AppKit
import KukkaModel

/// One core tab = one NSWindow; AppKit groups a core window's tabs into a native tab bar.
/// Shows the tab's split tree and forwards native tab and window gestures to the core.
final class TabWindowController: NSWindowController, NSWindowDelegate {
    static let tabbingIdentifier = "dev.kukka.terminal"

    /// The core tab shown (changes in the hotkey panel, which shows the active tab).
    var tabID: UInt64
    /// The core window the tab is in; tabs can move between windows.
    weak var group: WindowGroup?
    private let container = PaneContainerView()
    private var closingFromCore = false

    init(tabID: UInt64, window: NSWindow) {
        self.tabID = tabID
        super.init(window: window)
        window.delegate = self
        window.contentView = container
        window.isReleasedWhenClosed = false
        container.onRatioChange = { [weak self] split, ratio in self?.group?.core.setRatio(split, ratio) }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    /// A standard titled, tabbable terminal window.
    static func makeWindow() -> NSWindow {
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 740, height: 460),
            styleMask: [.titled, .closable, .miniaturizable, .resizable],
            backing: .buffered,
            defer: false)
        window.tabbingIdentifier = tabbingIdentifier
        window.tabbingMode = .automatic
        window.collectionBehavior.insert(.fullScreenPrimary)
        window.contentMinSize = NSSize(width: 200, height: 100)
        // Session restore will come from the core's state file, not AppKit's.
        window.isRestorable = false
        return window
    }

    func show(_ tab: TabLayout, views: [PaneID: TerminalView]) {
        tabID = tab.id
        container.show(tab.visibleRoot, views: views)
        window?.title = tab.title
    }

    /// Puts keyboard focus on `pane`'s view.
    func focus(_ view: TerminalView) {
        guard let window, window.firstResponder !== view else { return }
        window.makeFirstResponder(view)
    }

    /// The core closed this tab: close the window without asking the core again.
    func closeFromCore() {
        closingFromCore = true
        window?.close()
    }

    // MARK: Native gestures -> core

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        if closingFromCore { return true }
        // Tab close button, red close button, Close Tab in the tab's context menu.
        group?.closeTab(tabID)
        return false
    }

    func windowDidBecomeKey(_ notification: Notification) {
        group?.tabDidBecomeKey(self)
    }

    func windowDidResignKey(_ notification: Notification) {
        group?.tabDidResignKey(self)
    }

    /// Shows the "+" button in the native tab bar.
    @IBAction override func newWindowForTab(_ sender: Any?) {
        group?.perform("new_tab")
    }
}
