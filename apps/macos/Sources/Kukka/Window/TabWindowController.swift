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
    private let root = TabRootView()
    private var container: PaneContainerView { root.container }
    private var banner: ConfigBanner?
    private var bannerTop: NSLayoutConstraint?
    private var updateBanner: UpdateBanner?
    private var sequenceIndicator: NSView?
    private var sequenceTop: NSLayoutConstraint?
    private var closingFromCore = false
    /// Leading titlebar accessory holding Show Spaces, New Space and New Tab (nil in the hotkey panel).
    private var leadingAccessory: NSTitlebarAccessoryViewController?
    /// Buttons at the leading end of the title bar (nil in the hotkey panel).
    private(set) var showSpacesButton: NSButton?
    private(set) var newSpaceButton: NSButton?
    private(set) var newTabButton: NSButton?

    init(tabID: UInt64, window: NSWindow) {
        self.tabID = tabID
        super.init(window: window)
        window.delegate = self
        window.contentView = root
        window.isReleasedWhenClosed = false
        if !(window is NSPanel) {
            let leading = Self.leadingTabBarButtons(target: self)
            window.addTitlebarAccessoryViewController(leading.accessory)
            leadingAccessory = leading.accessory
            showSpacesButton = leading.showSpaces
            newSpaceButton = leading.newSpace
            newTabButton = leading.newTab
        }
        container.onRatioChange = { [weak self] split, ratio in self?.group?.core.setRatio(split, ratio) }
        root.grip.onDrag = { [weak self] point in
            guard let self, let group = self.group else { return }
            group.sidebarDragged(to: self.root.convert(point, from: nil).x, in: self.root.bounds.width)
        }
        root.onTopBarHeightChange = { [weak self] height in
            self?.bannerTop?.constant = height + 8
            self?.sequenceTop?.constant = height + 8
        }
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

    private struct LeadingButtons {
        let accessory: NSTitlebarAccessoryViewController
        let showSpaces: NSButton
        let newSpace: NSButton
        let newTab: NSButton
    }

    /// Show Spaces, New Space and New Tab at the leading end of the title bar, after the window
    /// controls (not in the hotkey panel, which has one space). All three share the same bezel
    /// style and sit vertically centered in the title bar so they line up with each other and
    /// with the window controls. The native "+" of the tab bar stays at the trailing end.
    private static func leadingTabBarButtons(target: TabWindowController) -> LeadingButtons {
        let toggle = NSButton(image: NSImage(systemSymbolName: "sidebar.left", accessibilityDescription: "Show Spaces")!,
                              target: target, action: #selector(toggleSidebar(_:)))
        toggle.setButtonType(.pushOnPushOff)
        toggle.bezelStyle = .accessoryBarAction
        toggle.showsBorderOnlyWhileMouseInside = true
        toggle.toolTip = "Show Spaces"
        toggle.setAccessibilityLabel("Show Spaces")
        toggle.refusesFirstResponder = true

        let addSpace = NSButton(image: NSImage(systemSymbolName: "folder.badge.plus", accessibilityDescription: "New Space")!,
                                target: target, action: #selector(newSpace(_:)))
        addSpace.setButtonType(.momentaryPushIn)
        addSpace.bezelStyle = .accessoryBarAction
        addSpace.showsBorderOnlyWhileMouseInside = true
        addSpace.toolTip = "New Space"
        addSpace.setAccessibilityLabel("New Space")
        addSpace.refusesFirstResponder = true

        let addTab = NSButton(image: NSImage(systemSymbolName: "plus", accessibilityDescription: "New Tab")!,
                              target: target, action: #selector(newTab(_:)))
        addTab.setButtonType(.momentaryPushIn)
        addTab.bezelStyle = .accessoryBarAction
        addTab.showsBorderOnlyWhileMouseInside = true
        addTab.toolTip = "New Tab"
        addTab.setAccessibilityLabel("New Tab")
        addTab.refusesFirstResponder = true

        let buttons = [toggle, addSpace, addTab]
        for button in buttons {
            button.translatesAutoresizingMaskIntoConstraints = false
            NSLayoutConstraint.activate([
                button.widthAnchor.constraint(equalToConstant: 28),
                button.heightAnchor.constraint(equalToConstant: 22),
            ])
        }

        let stack = NSStackView(views: buttons)
        stack.orientation = .horizontal
        stack.alignment = .centerY
        stack.spacing = 2
        stack.translatesAutoresizingMaskIntoConstraints = false

        // 4 leading + 3 * 28 buttons + 2 * 2 spacing + 4 trailing = 96.
        let box = NSView(frame: NSRect(x: 0, y: 0, width: 96, height: 22))
        box.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: 4),
            stack.trailingAnchor.constraint(equalTo: box.trailingAnchor, constant: -4),
            stack.centerYAnchor.constraint(equalTo: box.centerYAnchor),
        ])

        let accessory = NSTitlebarAccessoryViewController()
        accessory.layoutAttribute = .leading
        accessory.view = box
        return LeadingButtons(accessory: accessory, showSpaces: toggle, newSpace: addSpace, newTab: addTab)
    }

    /// Shows or hides the leading titlebar buttons (`window.tab_bar_buttons`). Removing the
    /// accessory collapses its space completely; re-adding restores the buttons with their state.
    func setTabBarButtonsVisible(_ visible: Bool) {
        guard let window, let accessory = leadingAccessory else { return }
        let index = window.titlebarAccessoryViewControllers.firstIndex(of: accessory)
        if visible, index == nil {
            window.addTitlebarAccessoryViewController(accessory)
        } else if !visible, let index {
            window.removeTitlebarAccessoryViewController(at: index)
        }
    }

    /// Syncs the Show Spaces toggle button with `toggle_sidebar`'s checked state from the core.
    /// Its accessible label stays `"Show Spaces"`; the tooltip follows the state.
    func setShowSpacesPressed(_ pressed: Bool) {
        guard let button = showSpacesButton else { return }
        let state: NSControl.StateValue = pressed ? .on : .off
        if button.state != state { button.state = state }
        if button.showsBorderOnlyWhileMouseInside != !pressed {
            button.showsBorderOnlyWhileMouseInside = !pressed
        }
        let tip = pressed ? "Hide Spaces" : "Show Spaces"
        if button.toolTip != tip { button.toolTip = tip }
    }

    /// Shows the tab's panes and a slot for the window's `pinned` pane; the view of that pane
    /// comes with `hostPinned`, to the tab on screen only.
    func show(_ tab: TabLayout, pinned: [PaneID], views: [PaneID: TerminalView], tmux: (TmuxGrid, CellMetrics)? = nil) {
        tabID = tab.id
        let (own, dock) = tab.visible(pinned: pinned)
        // tmux tabs show only tmux's own zoomed cell grid; native tabs keep collapsed sibling strips.
        let shownOwn = tmux != nil ? (tab.zoomedPane.map(PaneNode.leaf) ?? own) : own
        container.show(shownOwn, zoomed: tmux == nil ? tab.zoomRoot : nil, dock: dock,
                       views: views.compactMapValues(\.paneView), tmux: tmux)
        container.pinnedBackground = pinned.first.flatMap { views[$0]?.layer?.backgroundColor }
        window?.title = tab.title
    }

    /// This tab is the one on screen: the pinned pane's view moves here. False when it was
    /// here already.
    func hostPinned(_ content: PaneContainerView) -> Bool {
        container.hostPinned(content)
    }

    /// Shows the sidebar slot at the left edge with the width that the core keeps (narrower
    /// in a narrow window), or hides it with nil. Each tab of the window has the slot, so
    /// that a tab change does not resize the panes; the tab on screen hosts the sidebar. A
    /// window narrower than the minimum with the sidebar grows to it (when it shows, if it
    /// is minimized or the app hidden; AppKit does it after full screen), so the panes keep
    /// 240 pt.
    func setSidebar(width: CGFloat?, minWidth: CGFloat = CGFloat(SidebarWidth.minimum), minHeight: CGFloat = 100) {
        let changed = root.sidebarWidth != width || root.sidebarMinWidth != minWidth
        root.sidebarMinWidth = minWidth
        root.sidebarWidth = width
        guard let window else { return }
        let minimumW: CGFloat = width == nil ? 200 : minWidth + CGFloat(SidebarWidth.separator + SidebarWidth.panes)
        let minimumH: CGFloat = width == nil ? 100 : max(100, minHeight)
        window.contentMinSize = NSSize(width: minimumW, height: minimumH)
        if changed, window.isVisible { growToMinimumWidth() }
    }

    /// Sets the sidebar slot background and theme-aware divider colours (`SidebarLook`).
    func applySidebarLook(_ look: SidebarLook) {
        root.sidebarBackground = look.background
        root.dividerColor = look.dividerSurface
    }

    /// Current colour of the vertical Spaces/Terminal divider (debug runs).
    var sidebarDividerColor: NSColor? { root.grip.lineColor }

    /// A window narrower than its minimum width (the sidebar opened, a saved frame) grows to
    /// it, to the left where its screen ends, and the core keeps the new frame (a frame
    /// set in code sends no move or live resize). Not in full screen.
    func growToMinimumWidth() {
        guard let window, !window.styleMask.contains(.fullScreen) else { return }
        let content = window.contentRect(forFrameRect: window.frame)
        guard content.width < window.contentMinSize.width else { return }
        var frame = window.frame
        frame.size.width += window.contentMinSize.width - content.width
        if let visible = (window.screen ?? NSScreen.main)?.visibleFrame, frame.maxX > visible.maxX {
            frame.origin.x = max(visible.minX, visible.maxX - frame.width)
        }
        window.setFrame(frame, display: window.isVisible)
        group?.windowDidMoveOrResize(window)
    }

    /// This tab is the one on screen: the sidebar moves here. False when it was here already.
    @discardableResult
    func hostSidebar(_ sidebar: SidebarView) -> Bool {
        guard sidebar.superview !== root.sidebarSlot else { return false }
        // The sidebar of the window this tab came from (a tab dragged to another window).
        root.sidebarSlot.subviews.forEach { $0.removeFromSuperview() }
        sidebar.frame = root.sidebarSlot.bounds
        sidebar.autoresizingMask = [.width, .height]
        root.sidebarSlot.addSubview(sidebar)
        return true
    }

    /// The width of the sidebar on screen (0: hidden), for debug runs.
    var shownSidebarWidth: CGFloat { root.sidebarWidth == nil ? 0 : root.sidebarSlot.frame.width }

    /// `[window] opacity` below 1: a non-opaque window (the renderer draws the background
    /// colour at that opacity), with vibrancy behind the terminal when `window.blur` is on.
    /// Also applies `[window] tab_bar_buttons`.
    func applyWindowConfig(_ core: Core) {
        guard let window else { return }
        let translucent = core.windowOpacity < 1
        window.isOpaque = !translucent
        window.backgroundColor = translucent ? .clear : .windowBackgroundColor
        root.blur.isHidden = !(translucent && core.windowBlur)
        setTabBarButtonsVisible(core.tabBarButtons)
    }

    /// The non-modal config problem banner at the top of the window; nil hides it.
    func showConfigBanner(_ info: ConfigBannerInfo?) {
        guard let root = window?.contentView else { return }
        guard let info else {
            banner?.removeFromSuperview()
            banner = nil
            bannerTop = nil
            return
        }
        let view = banner ?? ConfigBanner()
        view.show(info)
        if banner == nil {
            view.translatesAutoresizingMaskIntoConstraints = false
            root.addSubview(view)
            let top = view.topAnchor.constraint(
                equalTo: root.safeAreaLayoutGuide.topAnchor,
                constant: self.root.topBarHeight + 8
            )
            NSLayoutConstraint.activate([
                top,
                view.centerXAnchor.constraint(equalTo: root.centerXAnchor),
                view.widthAnchor.constraint(lessThanOrEqualTo: root.widthAnchor, constant: -32),
            ])
            banner = view
            bannerTop = top
        }
    }

    /// The full-width "Relaunch to Update" top bar above the sidebar and panes; nil hides it.
    func showUpdateBanner(
        _ info: UpdateNoticeInfo?,
        onRelaunch: @escaping () -> Void,
        onDismiss: @escaping (Bool) -> Void
    ) {
        guard let info else {
            root.updateBanner = nil
            updateBanner = nil
            return
        }
        let view = updateBanner ?? UpdateBanner()
        view.onRelaunch = onRelaunch
        view.onDismiss = onDismiss
        view.show(info)
        updateBanner = view
        root.updateBanner = view
        root.place()
    }

    /// The first key of a key sequence that waits for its second key (`⌃F …`), at the top
    /// right of the terminal area: also with no tab bar, in full screen and in the hotkey
    /// panel. A click on it goes to the pane below, which ends the wait. Nil hides it.
    func showWaitingSequence(_ label: String?) {
        guard let label, let root = window?.contentView else {
            sequenceIndicator?.removeFromSuperview()
            sequenceIndicator = nil
            sequenceTop = nil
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
            let top = box.topAnchor.constraint(
                equalTo: root.safeAreaLayoutGuide.topAnchor,
                constant: self.root.topBarHeight + 8
            )
            NSLayoutConstraint.activate([
                text.leadingAnchor.constraint(equalTo: box.leadingAnchor, constant: 10),
                text.trailingAnchor.constraint(equalTo: box.trailingAnchor, constant: -10),
                text.topAnchor.constraint(equalTo: box.topAnchor, constant: 4),
                text.bottomAnchor.constraint(equalTo: box.bottomAnchor, constant: -4),
                top,
                box.trailingAnchor.constraint(equalTo: root.trailingAnchor, constant: -8),
            ])
            sequenceIndicator = box
            sequenceTop = top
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

    /// Puts keyboard focus on `pane`'s view, unless the docked composer is focused.
    func focus(_ view: TerminalView) {
        guard let window else { return }
        if window.firstResponder === root.composer.textView { return }
        guard window.firstResponder !== view else { return }
        window.makeFirstResponder(view)
    }

    func toggleComposer(pane: PaneID, core: Core, focusAfter: TerminalView?) {
        let open = core.composerOpen(pane: pane)
        let composerFocused = window?.firstResponder === root.composer.textView
        if !open {
            core.setComposerOpen(true, pane: pane)
            syncComposer(pane: pane, core: core)
            root.composer.focusEditor()
        } else if !composerFocused && window?.firstResponder is TerminalView {
            syncComposer(pane: pane, core: core)
            root.composer.focusEditor()
        } else {
            core.setComposerOpen(false, pane: pane)
            syncComposer(pane: pane, core: core)
            if let focusAfter { window?.makeFirstResponder(focusAfter) }
        }
    }

    func syncComposer(pane: PaneID, core: Core) {
        let open = core.composerOpen(pane: pane)
        root.composerPane = open ? pane : nil
        root.composer.onChange = { [weak core] text in
            core?.setComposerDraft(text, pane: pane)
        }
        root.composer.onSend = { [weak self, weak core] submit in
            guard let self, let core else { return }
            let text = self.root.composer.text
            guard !text.isEmpty else { return }
            core.sendComposer(text, pane: pane, submit: submit)
            self.syncComposer(pane: pane, core: core)
            if let view = self.group?.focusedView {
                self.window?.makeFirstResponder(view)
            }
        }
        root.composer.onClose = { [weak self, weak core] in
            guard let self, let core else { return }
            core.setComposerOpen(false, pane: pane)
            self.syncComposer(pane: pane, core: core)
            if let view = self.group?.focusedView {
                self.window?.makeFirstResponder(view)
            }
        }
        root.composer.onHeightChange = { [weak self] next in
            self?.root.composerHeight = next
        }
        if open {
            let draft = core.composerDraft(pane: pane)
            if root.composer.text != draft {
                root.composer.text = draft
            }
            root.composerHeight = root.composer.currentHeight
        } else {
            root.composerHeight = 0
        }
    }

    /// The core closed this tab: close the window without asking the core again.
    func closeFromCore() {
        closingFromCore = true
        // A question on it (a sheet) gets its "no" first: the program of a pane in a space that
        // does not show would wait for the answer.
        for _ in 0..<4 {
            guard let window, let sheet = window.attachedSheet else { break }
            window.endSheet(sheet, returnCode: .cancel)
        }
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

    func windowDidMiniaturize(_ notification: Notification) {
        group?.setMinimized(true)
    }

    func windowDidDeminiaturize(_ notification: Notification) {
        group?.setMinimized(false)
    }

    func windowDidBecomeKey(_ notification: Notification) {
        group?.tabDidBecomeKey(self)
    }

    /// Frames are not presented while the window is hidden (another tab selected, covered
    /// by other windows, minimized): when it shows again, its panes draw what changed. The
    /// sidebar may have opened while it was minimized or the app hidden.
    func windowDidChangeOcclusionState(_ notification: Notification) {
        guard let window, window.occlusionState.contains(.visible) else { return }
        LaunchTrace.mark("window_visible")
        growToMinimumWidth()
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

    /// The Show Spaces toggle button at the leading end of the title bar.
    @objc func toggleSidebar(_ sender: Any?) {
        group?.perform("toggle_sidebar")
        group?.refreshShowSpacesButton()
    }

    /// The New Space button at the leading end of the title bar.
    @objc func newSpace(_ sender: Any?) {
        group?.perform("new_space")
    }

    /// The New Tab button at the leading end of the title bar.
    @objc func newTab(_ sender: Any?) {
        group?.perform("new_tab")
    }
}

/// The content view of a tab window: the slot of the sidebar at the left edge while it
/// shows, the panes right of it and the grip over the line between them, and the blur
/// behind everything (translucent windows).
final class TabRootView: NSView {
    /// Blurs what is behind the window when the background is translucent.
    let blur = NSVisualEffectView()
    let sidebarSlot = NSView()
    let container = PaneContainerView()
    let composer = ComposerView()
    /// Takes no keyboard focus and is no accessibility element, as a split divider.
    let grip = DividerView()
    /// Full-width top bar above the sidebar and panes while an update waits.
    var updateBanner: UpdateBanner? {
        didSet {
            if oldValue !== updateBanner {
                oldValue?.removeFromSuperview()
                if let updateBanner {
                    addSubview(updateBanner, positioned: .above, relativeTo: grip)
                }
            }
            place()
        }
    }
    /// Height currently taken at the top of the window by `updateBanner`.
    private(set) var topBarHeight: CGFloat = 0
    var onTopBarHeightChange: ((CGFloat) -> Void)?
    /// The width that the core keeps; nil hides the sidebar.
    var sidebarWidth: CGFloat? {
        didSet { if oldValue != sidebarWidth { place() } }
    }
    var sidebarMinWidth: CGFloat = CGFloat(SidebarWidth.minimum) {
        didSet { if oldValue != sidebarMinWidth { place() } }
    }
    var sidebarBackground: NSColor? {
        didSet { sidebarSlot.layer?.backgroundColor = sidebarBackground?.cgColor }
    }
    var dividerColor: NSColor? {
        didSet {
            grip.lineColor = dividerColor
            container.dividerColor = dividerColor
        }
    }

    init() {
        super.init(frame: NSRect(x: 0, y: 0, width: 740, height: 460))
        blur.blendingMode = .behindWindow
        blur.material = .underWindowBackground
        blur.state = .followsWindowActiveState
        blur.isHidden = true
        sidebarSlot.wantsLayer = true
        grip.axis = .horizontal
        composer.isHidden = true
        for view in [blur, sidebarSlot, container, composer, grip] { addSubview(view) }
        place()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    override func resizeSubviews(withOldSize oldSize: NSSize) {
        super.resizeSubviews(withOldSize: oldSize)
        place()
    }

    /// The saved width comes back when the window is wide again (`SidebarWidth.shown`).
    func place() {
        blur.frame = bounds
        let barHeight: CGFloat
        if let bar = updateBanner, !bar.isHidden {
            let h = min(bounds.height, bar.height(forWidth: bounds.width))
            bar.frame = NSRect(x: 0, y: bounds.height - h, width: bounds.width, height: h)
            barHeight = h
        } else {
            barHeight = 0
        }
        if barHeight != topBarHeight {
            topBarHeight = barHeight
            onTopBarHeightChange?(barHeight)
        }
        let bodyHeight = max(0, bounds.height - barHeight)
        sidebarSlot.isHidden = sidebarWidth == nil
        grip.isHidden = sidebarWidth == nil
        guard let saved = sidebarWidth else {
            container.frame = NSRect(x: 0, y: 0, width: bounds.width, height: bodyHeight)
            return
        }
        let width = max(sidebarMinWidth, CGFloat(SidebarWidth.shown(saved: Double(saved), rootWidth: Double(bounds.width)))).rounded()
        let line = CGFloat(SidebarWidth.separator)
        sidebarSlot.frame = NSRect(x: 0, y: 0, width: width, height: bodyHeight)
        // The grip's line (`DividerView`) is the separator.
        grip.frame = NSRect(x: width - PaneSplitView.grabSlop, y: 0,
                            width: 2 * PaneSplitView.grabSlop + line, height: bodyHeight)
        container.frame = NSRect(x: width + line, y: 0, width: max(0, bounds.width - width - line), height: bodyHeight)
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
