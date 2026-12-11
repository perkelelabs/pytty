import AppKit
import KukkaCore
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
    /// Blurs what is behind the window when the background is translucent.
    private let blur = NSVisualEffectView()
    private var banner: ConfigBanner?
    private var sequenceIndicator: NSView?
    private var closingFromCore = false

    init(tabID: UInt64, window: NSWindow) {
        self.tabID = tabID
        super.init(window: window)
        window.delegate = self
        let root = NSView()
        blur.blendingMode = .behindWindow
        blur.material = .underWindowBackground
        blur.state = .followsWindowActiveState
        blur.isHidden = true
        for view in [blur, container] {
            view.frame = root.bounds
            view.autoresizingMask = [.width, .height]
            root.addSubview(view)
        }
        window.contentView = root
        window.isReleasedWhenClosed = false
        container.onRatioChange = { [weak self] split, ratio in self?.group?.core.setRatio(split, ratio) }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    /// A standard titled, tabbable terminal window.
    static func makeWindow() -> NSWindow {
        let window = TerminalWindow(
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
        // Tabs that are only ever selected, never shown on their own, too.
        FocusPolicy.shield(window)
        return window
    }

    /// Shows the tab's panes and a slot for the window's `pinned` pane; the view of that pane
    /// comes with `hostPinned`, to the tab on screen only.
    func show(_ tab: TabLayout, pinned: [PaneID], views: [PaneID: TerminalView], tmux: (TmuxGrid, CellMetrics)? = nil) {
        tabID = tab.id
        let (own, dock) = tab.visible(pinned: pinned)
        // tmux tabs show only tmux's own zoomed cell grid; native tabs keep collapsed sibling strips.
        let shownOwn = tmux != nil ? (tab.zoomedPane.map(PaneNode.leaf) ?? own) : own
        container.show(shownOwn, zoomed: tmux == nil ? tab.zoomedPane : nil, dock: dock,
                       views: views.compactMapValues(\.paneView), tmux: tmux)
        container.pinnedBackground = pinned.first.flatMap { views[$0]?.layer?.backgroundColor }
        window?.title = tab.title
    }

    /// This tab is the one on screen: the pinned pane's view moves here. False when it was
    /// here already.
    func hostPinned(_ content: PaneContainerView) -> Bool {
        container.hostPinned(content)
    }

    /// `[window] opacity` below 1: a non-opaque window (the renderer draws the background
    /// colour at that opacity), with vibrancy behind the terminal when `window.blur` is on.
    func applyWindowConfig(_ core: Core) {
        guard let window else { return }
        let translucent = core.windowOpacity < 1
        window.isOpaque = !translucent
        window.backgroundColor = translucent ? .clear : .windowBackgroundColor
        blur.isHidden = !(translucent && core.windowBlur)
    }

    /// The non-modal config problem banner at the top of the window; nil hides it.
    func showConfigBanner(_ info: ConfigBannerInfo?) {
        guard let root = window?.contentView else { return }
        guard let info else {
            banner?.removeFromSuperview()
            banner = nil
            return
        }
        let view = banner ?? ConfigBanner()
        view.show(info)
        if banner == nil {
            view.translatesAutoresizingMaskIntoConstraints = false
            root.addSubview(view)
            NSLayoutConstraint.activate([
                view.topAnchor.constraint(equalTo: root.safeAreaLayoutGuide.topAnchor, constant: 8),
                view.centerXAnchor.constraint(equalTo: root.centerXAnchor),
                view.widthAnchor.constraint(lessThanOrEqualTo: root.widthAnchor, constant: -32),
            ])
            banner = view
        }
    }

    /// The first key of a key sequence that waits for its second key (`⌃F …`), at the top
    /// right of the terminal area: also with no tab bar, in full screen and in the hotkey
    /// panel. A click on it goes to the pane below, which ends the wait. Nil hides it.
    func showWaitingSequence(_ label: String?) {
        guard let label, let root = window?.contentView else {
            sequenceIndicator?.removeFromSuperview()
            sequenceIndicator = nil
            return
        }
        let view = sequenceIndicator ?? {
            let text = NSTextField(labelWithString: "")
            text.font = .monospacedSystemFont(ofSize: NSFont.systemFontSize, weight: .medium)
            let box = ClickThroughEffectView()
            box.material = .popover
            box.blendingMode = .withinWindow
            box.state = .active
            box.wantsLayer = true
            box.layer?.cornerRadius = 6
            box.translatesAutoresizingMaskIntoConstraints = false
            text.translatesAutoresizingMaskIntoConstraints = false
            box.addSubview(text)
            root.addSubview(box)
            NSLayoutConstraint.activate([
                text.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: 10),
                text.trailingAnchor.constraint(equalTo: box.trailingAnchor, constant: -10),
                text.topAnchor.constraint(equalTo: box.topAnchor, constant: 4),
                text.bottomAnchor.constraint(equalTo: box.bottomAnchor, constant: -4),
                box.topAnchor.constraint(equalTo: root.safeAreaLayoutGuide.topAnchor, constant: 8),
                box.trailingAnchor.constraint(equalTo: root.trailingAnchor, constant: -8),
            ])
            sequenceIndicator = box
            return box
        }()
        (view.subviews.first as? NSTextField)?.stringValue = "\(label) \u{2026}"
    }

    /// The tab's indicator (`accessoryView` of the native tab): what a program reports
    /// (blocked, error, done, working) or OSC 9;4 progress; nothing otherwise.
    func showIndicator(_ indicator: TabIndicator?) {
        guard let tab = window?.tab else { return }
        guard let indicator else {
            tab.accessoryView = nil
            tab.toolTip = nil
            return
        }
        tab.toolTip = indicator.tooltip
        switch indicator.look {
        case .symbol(let name, let color):
            let view = tab.accessoryView as? NSImageView ?? NSImageView()
            view.image = NSImage(systemSymbolName: name, accessibilityDescription: indicator.tooltip)
            view.contentTintColor = color
            tab.accessoryView = view
        case .progress(let percent):
            let p = tab.accessoryView as? NSProgressIndicator ?? {
                let p = NSProgressIndicator()
                p.style = .spinning
                p.controlSize = .small
                p.minValue = 0
                p.maxValue = 100
                return p
            }()
            p.isIndeterminate = percent == nil
            if let percent {
                p.doubleValue = Double(percent)
                p.stopAnimation(nil)
            } else {
                p.startAnimation(nil)
            }
            tab.accessoryView = p
        }
    }

    /// Puts keyboard focus on `pane`'s view.
    func focus(_ view: TerminalView) {
        guard let window, window.firstResponder !== view else { return }
        window.makeFirstResponder(view)
    }

    /// The core closed this tab: close the window without asking the core again.
    func closeFromCore() {
        closingFromCore = true
        if ProcessInfo.processInfo.environment["KUKKA_TEST_UNTAB"] != nil, let window, window.tabbedWindows != nil {
            window.tabGroup?.removeWindow(window)
        }
        window?.close()
    }

    // MARK: Native gestures -> core

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        if closingFromCore { return true }
        // Tab close button, red close button, Close Tab in the tab's context menu.
        group?.closeTab(tabID)
        return false
    }

    func windowDidMove(_ notification: Notification) {
        if let window { group?.windowDidMoveOrResize(window) }
    }

    func windowDidEndLiveResize(_ notification: Notification) {
        if let window { group?.windowDidMoveOrResize(window) }
    }

    func windowWillEnterFullScreen(_ notification: Notification) {
        if let window { group?.setFullScreen(true, window) }
    }

    func windowDidExitFullScreen(_ notification: Notification) {
        if let window { group?.setFullScreen(false, window) }
    }

    func windowDidBecomeKey(_ notification: Notification) {
        group?.tabDidBecomeKey(self)
    }

    /// Frames are not presented while the window is hidden (another tab selected, covered
    /// by other windows, minimized): when it shows again, its panes draw what changed.
    func windowDidChangeOcclusionState(_ notification: Notification) {
        guard let window, window.occlusionState.contains(.visible) else { return }
        LaunchTrace.mark("window_visible")
        func redraw(_ view: NSView) {
            if let view = view as? TerminalView { return view.redraw() }
            view.subviews.forEach(redraw)
        }
        redraw(container)
    }

    func windowDidResignKey(_ notification: Notification) {
        group?.tabDidResignKey(self)
    }

    /// Shows the "+" button in the native tab bar.
    @IBAction override func newWindowForTab(_ sender: Any?) {
        group?.perform("new_tab")
    }
}

/// A tab's window. Held shortcuts and the second key of a key sequence stop here, before the
/// menu bar.
final class TerminalWindow: NSWindow {
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        swallowsHeldShortcut(event) || sendsSequenceKey(event) || super.performKeyEquivalent(with: event)
    }
}

extension NSMenu {
    /// The item whose key equivalent is the key of `event`, in this menu or a submenu.
    func item(for event: NSEvent) -> NSMenuItem? {
        let mods = event.modifierFlags.intersection([.command, .option, .control, .shift])
        let key = event.charactersIgnoringModifiers?.lowercased()
        for item in items {
            if let found = item.submenu?.item(for: event) { return found }
            if !item.keyEquivalent.isEmpty, item.keyEquivalent.lowercased() == key,
               item.keyEquivalentModifierMask == mods {
                return item
            }
        }
        return nil
    }
}

extension NSWindow {
    /// For `performKeyEquivalent` of a window that shows terminals, which AppKit asks
    /// before the menu bar: true for a key repeat of a held shortcut that acts once per
    /// press. The menu bar would run it again on every repeat and flash its title each
    /// time. Asked here, not in the terminal view, so it holds whatever has the keyboard
    /// focus (the find bar's field too); other keys, and so editing in a text field,
    /// repeat as ever. In a text field the items of the menu bar that are not core actions
    /// (Undo, Redo, Cut: the terminal makes Undo its Undo Close) edit the field, so their
    /// repeats go to the menu bar too.
    func swallowsHeldShortcut(_ event: NSEvent) -> Bool {
        if !(firstResponder is TerminalView), let item = NSApp.mainMenu?.item(for: event),
           item.action != #selector(TerminalView.performCoreAction(_:)) {
            return false
        }
        return (windowController as? TabWindowController)?.group?.focusedView?.isHeldShortcut(event) ?? false
    }

    /// For `performKeyEquivalent` too: while a key sequence waits, the terminal with the
    /// keyboard gives the key to the core, so a menu key equivalent (cmd+t) does not take the
    /// second key (ADR 0029: a key with no sequence ends the wait and does nothing).
    func sendsSequenceKey(_ event: NSEvent) -> Bool {
        guard event.type == .keyDown, let view = firstResponder as? TerminalView,
              kukka_app_prefix_pending(view.core.handle) else { return false }
        view.keyDown(with: event)
        return true
    }
}

/// The box of the waiting key sequence: clicks go through it to the pane.
private final class ClickThroughEffectView: NSVisualEffectView {
    override func hitTest(_ point: NSPoint) -> NSView? { nil }
}
