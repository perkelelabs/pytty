import AppKit
import KukkaModel

/// Hands out pane ids until the core's layout model does.
enum PaneIDs {
    private static var last: UInt64 = 0
    static func next() -> PaneID {
        last += 1
        return PaneID(last)
    }
}

/// One native tab: an NSWindow (AppKit groups them into tab bars) holding a split tree of
/// terminal panes. The `PaneTree` is the single source of truth; views follow it.
final class TerminalWindowController: NSWindowController, NSWindowDelegate {
    static let tabbingIdentifier = "dev.kukka.terminal"

    private(set) var tree: PaneTree
    private var views: [PaneID: TerminalView] = [:]
    private let container = PaneContainerView()
    private let factory: any SurfaceFactory
    private let config: SurfaceConfig
    var onClose: ((TerminalWindowController) -> Void)?

    init(window: NSWindow, factory: any SurfaceFactory, config: SurfaceConfig) {
        self.factory = factory
        self.config = config
        let pane = PaneIDs.next()
        tree = PaneTree(pane: pane)
        super.init(window: window)
        window.delegate = self
        window.contentView = container
        window.isReleasedWhenClosed = false
        container.onRatioChange = { [weak self] path, ratio in self?.tree.setRatio(at: path, ratio) }
        addView(for: pane)
        rebuild()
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
        window.backgroundColor = NSColor(white: 0.08, alpha: 1)
        // Session restore will come from the core's state file, not AppKit's.
        window.isRestorable = false
        window.title = "kukka"
        return window
    }

    var focusedView: TerminalView? { views[tree.focused] }

    private func addView(for pane: PaneID) {
        let view = TerminalView(surface: factory.makeSurface(pane: pane, config: config))
        view.delegate = self
        views[pane] = view
    }

    private func rebuild() {
        container.show(tree.visibleRoot, views: views)
        if let view = focusedView { window?.makeFirstResponder(view) }
        updateTitle()
    }

    private func updateTitle() {
        guard let title = focusedView?.surface.title else { return }
        window?.title = title
    }

    func paneTitleDidChange(_ pane: PaneID) {
        if pane == tree.focused { updateTitle() }
    }

    // MARK: Splits

    private func split(_ direction: Direction) {
        let pane = PaneIDs.next()
        addView(for: pane)
        tree.split(tree.focused, direction: direction, newPane: pane)
        rebuild()
    }

    @IBAction func splitRight(_ sender: Any?) { split(.right) }
    @IBAction func splitLeft(_ sender: Any?) { split(.left) }
    @IBAction func splitDown(_ sender: Any?) { split(.down) }
    @IBAction func splitUp(_ sender: Any?) { split(.up) }

    @IBAction func closeFocusedPane(_ sender: Any?) { closePane(tree.focused) }

    func closePane(_ pane: PaneID) {
        guard let view = views[pane] else { return }
        guard tree.remove(pane) else {
            // Last pane: closing it closes the tab.
            window?.performClose(nil)
            return
        }
        view.surface.close()
        view.removeFromSuperview()
        views[pane] = nil
        rebuild()
    }

    private func focus(_ pane: PaneID?) {
        guard let pane else { return }
        let structural = tree.zoomed != nil && tree.zoomed != pane
        tree.focus(pane)
        if structural { rebuild() } else if let view = views[pane] { window?.makeFirstResponder(view) }
        updateTitle()
    }

    @IBAction func selectPaneLeft(_ sender: Any?) { focus(tree.neighbor(of: tree.focused, .left)) }
    @IBAction func selectPaneRight(_ sender: Any?) { focus(tree.neighbor(of: tree.focused, .right)) }
    @IBAction func selectPaneAbove(_ sender: Any?) { focus(tree.neighbor(of: tree.focused, .up)) }
    @IBAction func selectPaneBelow(_ sender: Any?) { focus(tree.neighbor(of: tree.focused, .down)) }
    @IBAction func selectNextPane(_ sender: Any?) { focus(tree.cycle(from: tree.focused, forward: true)) }
    @IBAction func selectPreviousPane(_ sender: Any?) { focus(tree.cycle(from: tree.focused, forward: false)) }

    @IBAction func toggleZoomPane(_ sender: Any?) {
        tree.toggleZoom()
        rebuild()
    }

    @IBAction func equalizePanes(_ sender: Any?) {
        tree.equalize()
        rebuild()
    }

    // MARK: Tabs and windows

    /// Makes AppKit show the "+" button in the native tab bar.
    @IBAction override func newWindowForTab(_ sender: Any?) {
        AppDelegate.shared.newTab(sender)
    }

    /// Closes every tab of this window.
    @IBAction func closeWindow(_ sender: Any?) {
        for w in window?.tabbedWindows ?? [window].compactMap(\.self) { w.performClose(nil) }
    }

    func windowWillClose(_ notification: Notification) {
        for view in views.values { view.surface.close() }
        views.removeAll()
        onClose?(self)
    }
}

extension TerminalWindowController: TerminalViewDelegate {
    func terminalViewDidBecomeFocused(_ view: TerminalView) {
        guard view.paneID != tree.focused else { return }
        tree.focus(view.paneID)
        updateTitle()
    }
}

extension TerminalWindowController: NSMenuItemValidation {
    func validateMenuItem(_ item: NSMenuItem) -> Bool {
        let multiple = tree.panes.count > 1
        switch item.action {
        case #selector(toggleZoomPane(_:)):
            item.state = tree.zoomed != nil ? .on : .off
            return multiple
        case #selector(equalizePanes(_:)), #selector(selectNextPane(_:)), #selector(selectPreviousPane(_:)):
            return multiple
        case #selector(selectPaneLeft(_:)):
            return tree.neighbor(of: tree.focused, .left) != nil
        case #selector(selectPaneRight(_:)):
            return tree.neighbor(of: tree.focused, .right) != nil
        case #selector(selectPaneAbove(_:)):
            return tree.neighbor(of: tree.focused, .up) != nil
        case #selector(selectPaneBelow(_:)):
            return tree.neighbor(of: tree.focused, .down) != nil
        default:
            return true
        }
    }
}
