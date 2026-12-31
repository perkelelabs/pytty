import AppKit
import PyTTYCore
import PyTTYModel

/// The native side of one core window: its tabs as NSWindows in one native tab group (or
/// the hotkey panel showing the active tab). Rebuilt from the core's snapshot on every
/// layout change; it never decides layout itself. Tab windows and pane views live in
/// `TerminalWindows`, because tabs and panes can move between core windows.
final class WindowGroup {
    enum Presentation {
        case tabs
        /// The hotkey window: one panel showing the active tab.
        case panel(NSWindow)
    }

    let id: UInt64
    let presentation: Presentation
    private unowned let windows: TerminalWindows
    private(set) var layout: WindowLayout?
    /// The hotkey panel's controller (tab windows are in `TerminalWindows.tabs`).
    private(set) var panelController: TabWindowController?
    /// In full screen, or on the way in or out of it (`setFullScreen`).
    private var fullScreen = false
    private var applyingLayout = false

    /// One live split tree travels between native tab windows, including its dividers.
    private var pinnedContent: PaneContainerView?

    /// All spaces of the window (`refreshSpaces`); `layout` has the tabs of the one on screen.
    private(set) var spaces: WindowSpaces?
    /// The rows of the machines list; empty when there is only this computer.
    private var machines: [MachineInfo] = []
    /// The panes of the spaces that do not show: their views stay (ADR 0035).
    private(set) var hiddenPanes: Set<PaneID> = []
    /// The space on screen at the last `apply`.
    private var shownSpace: UInt64?
    /// The list of the spaces and the agents list; the tab window on screen hosts it
    /// (`hostShared`).
    private(set) lazy var sidebar: SidebarView = {
        let view = SidebarView()
        view.look = windows.sidebarLook
        view.onPressMachine = { [weak self] index in self?.pressMachine(index) }
        view.onPress = { [weak self] index in self?.pressSpace(index) }
        view.onPressAgent = { [weak self] index in self?.pressAgent(index) }
        view.onMove = { [weak self] from, to in self?.moveSpace(from, to: to) }
        view.menuOfRow = { [weak self] index in self?.spaceMenu(index) }
        view.menuOfAgent = { [weak self] pane in self?.agentMenu(pane) }
        view.canMoveAgent = { [weak self] pane, space in
            guard let self, let row = self.agentRow(pane) else { return false }
            return self.core.moveTabToSpaceUnavailable(row.tab, space: space) == nil
        }
        view.onMoveAgent = { [weak self] pane, space in self?.moveAgent(pane, to: space) }
        view.onNewSpace = { [weak self] in self?.perform("new_space") }
        view.onToggleSort = { [weak self] in self?.perform("toggle_agents_sort") }
        view.onDragDivider = { [weak self] share in self?.dividerDragged(to: share) }
        view.onResetDivider = { [weak self] in self?.dividerReset() }
        madeSidebar = true
        return view
    }()
    private var madeSidebar = false
    /// The window with one tab whose tab bar `keepTabBar` shows.
    private weak var keptTabBar: NSWindow?
    /// The width of the sidebar that the core keeps, nil while it is hidden
    /// (`refreshSidebar`).
    private(set) var sidebarWidth: CGFloat?
    /// The rows of the agents list, and the `agentPanesRevision` they were read at (nil: read
    /// them when the sidebar shows; a hidden sidebar does not read them).
    private(set) var agentRows: [AgentPaneInfo] = []
    private var agentRowsRevision: UInt64?
    /// The row of navigation mode that VoiceOver heard last, nil while the mode is off.
    private var announcer = SidebarAnnouncer<SidebarNavigationKey>()

    var core: Core { windows.core }

    init(id: UInt64, windows: TerminalWindows, presentation: Presentation) {
        self.id = id
        self.windows = windows
        self.presentation = presentation
    }

    /// Native windows of this group's tabs, in core order.
    var tabWindows: [NSWindow] {
        if let panelController { return [panelController.window].compactMap(\.self) }
        return (layout?.tabs ?? []).compactMap { windows.tabs[$0.id]?.window }
    }

    /// A tab of this window is key, or a closing tab still in its native tab bar is.
    var hasKeyWindow: Bool {
        tabWindows.contains { $0.isKeyWindow || $0.tabbedWindows?.contains(where: \.isKeyWindow) == true }
    }

    var activeTab: TabLayout? { layout?.active }

    /// The window showing the active tab.
    var activeWindow: NSWindow? {
        if let panelController { return panelController.window }
        return activeTab.flatMap { windows.tabs[$0.id]?.window }
    }

    var focusedPane: PaneID? { activeTab?.focused }

    /// The view of the pane keystrokes go to.
    var focusedView: TerminalView? { focusedPane.flatMap(windows.view(for:)) }

    func perform(_ action: String) {
        guard let pane = focusedPane else { return }
        core.perform(action, pane: pane)
    }

    /// The tab's close button (the core asks first when programs run in it).
    func closeTab(_ tab: UInt64) {
        guard let pane = layout?.tabs.first(where: { $0.id == tab })?.focused else { return }
        core.perform("close_tab", pane: pane)
    }

    /// Remembers where the window is for session restore; not in full screen, which is a
    /// state over the normal frame.
    func windowDidMoveOrResize(_ window: NSWindow) {
        guard !fullScreen else { return }
        core.setWindowFrame(id, window.frame)
        recordSpace()
    }

    /// The window enters (before the transition) or left (after it) full screen.
    /// Ignores a tab window entering full screen because AppKit merged or dragged it into
    /// another group's full-screen tab bar (issue 62), and a detached tab leaving full screen
    /// while the rest of this group stays in full screen.
    func setFullScreen(_ on: Bool, _ window: NSWindow) {
        if on, let native = window.tabbedWindows,
           native.contains(where: { ($0.windowController as? TabWindowController)?.group.map { $0 !== self } == true }) {
            return
        }
        if !on, tabWindows.contains(where: { $0 !== window && $0.styleMask.contains(.fullScreen) }) {
            return
        }
        fullScreen = on
        core.setWindowFullScreen(id, on)
        windowDidMoveOrResize(window)
    }

    /// Remembers whether the window is minimized in the Dock for session restore.
    func setMinimized(_ minimized: Bool) {
        guard case .tabs = presentation else { return }
        core.setWindowMinimized(id, minimized)
    }

    /// Records which macOS Space this window belongs to for relaunch restore (ADR 0028).
    /// Skipped for the hotkey panel and while in full screen (which lives in its own Space).
    func recordSpace() {
        guard case .tabs = presentation, !fullScreen, let window = activeWindow else { return }
        core.setWindowWorkspace(id, Spaces.spaceID(of: window))
    }

    func tabDidBecomeKey(_ controller: TabWindowController) {
        guard !applyingLayout else { return }
        core.setWindowFocused(id, true)
        recordSpace()
        if let active = activeTab, active.id != controller.tabID,
           layout?.tabs.contains(where: { $0.id == controller.tabID }) == true {
            // A click on a native tab. AppKit shows it before the core hears of it, so the
            // pinned pane and the sidebar move there now: their place is never empty on screen.
            hostShared(in: controller, by: "native tab")
            core.selectTab(window: id, tab: controller.tabID)
        }
    }

    func tabDidResignKey(_ controller: TabWindowController) {
        // Switching tabs resigns one and keys another; only report real focus loss.
        DispatchQueue.main.async { [weak self] in
            guard let self, !self.hasKeyWindow else { return }
            self.core.setWindowFocused(self.id, false)
        }
    }

    // MARK: Core -> native

    /// Reads the spaces of the window again: at each layout, and when they changed with no
    /// layout event (`TerminalWindows.coreDidHandleEvents`).
    func refreshSpaces() {
        spaces = core.spaces(id)
        let hidden = spaces.map { spaces in spaces.spaces.filter { $0.id != spaces.active } } ?? []
        hiddenPanes = Set(hidden.flatMap { core.panes(ofSpace: $0.id) })
    }

    func apply(_ layout: WindowLayout) {
        let isFirst = self.layout == nil
        let previous = self.layout
        applyingLayout = true
        defer { applyingLayout = false }
        self.layout = layout
        refreshSpaces()
        let views = windows.views(for: layout)
        if let dock = layout.active?.visible(pinned: layout.pinned).dock {
            let content = pinnedContent ?? PaneContainerView()
            content.onRatioChange = { [weak self] split, ratio in self?.core.setRatio(split, ratio) }
            content.show(dock.root, views: views.compactMapValues(\.paneView))
            pinnedContent = content
        } else {
            pinnedContent?.removeFromSuperview()
            pinnedContent = nil
        }
        refreshSidebar()
        switch presentation {
        case .tabs: syncTabs(layout, previous: previous, views: views, isFirst: isFirst)
        case .panel(let panel): syncPanel(layout, panel, views: views)
        }
        shownSpace = spaces?.active
        core.setWindowFocused(id, hasKeyWindow)
    }

    /// The core closed the window (its views and tab windows are collected by
    /// `TerminalWindows` unless another window adopted them).
    func close() {
        if case .panel(let panel) = presentation { panel.orderOut(nil) }
        layout = nil
    }

    private func syncTabs(_ layout: WindowLayout, previous: WindowLayout?, views: [PaneID: TerminalView], isFirst: Bool) {
        let adopted = shownSpace.map { $0 != spaces?.active } == true
            ? takeTabWindowsOfHiddenSpace(layout, previous: previous) : []
        let members = Set(layout.tabs.map(\.id))
        // A closed tab's window stays in the native tab bar until the batch ends
        // (`TerminalWindows.collectGarbage`); it must not count as out of order.
        let live = windows.liveTabs
        func nativeTabs(_ window: NSWindow) -> [NSWindow]? {
            window.tabbedWindows?.filter { windows.tabID(of: $0).map(live.contains) ?? true }
        }
        // Reorder an existing group in place. Background windows keep their stacking
        // order and the selected window keeps its first responder.
        let desired = tabWindows
        let nativeGroup = desired.first?.tabGroup
        let sameGroup = desired.count == layout.tabs.count && nativeGroup.map { Set($0.windows) == Set(desired) } == true
        if sameGroup, let nativeGroup, windows.trackingTabWindow != id {
            for (index, window) in desired.enumerated() where nativeGroup.windows[index] !== window {
                nativeGroup.insertWindow(window, at: index)
            }
        }
        var previous: NSWindow?
        var placedBehind: NSWindow?
        for tab in layout.tabs {
            let controller = windows.tabs[tab.id] ?? {
                let controller = TabWindowController(tabID: tab.id, window: TabWindowController.makeWindow())
                LaunchTrace.mark("window_created")
                controller.showConfigBanner(windows.configBanner)
                controller.showUpdateBanner(
                    windows.updateNotice,
                    onRelaunch: { [weak self] in self?.windows.relaunchToUpdate(from: self) },
                    onDismiss: { [weak self] neverAgain in self?.windows.dismissUpdateNotice(neverAgain: neverAgain) })
                windows.tabs[tab.id] = controller
                return controller
            }()
            controller.group = self
            controller.applySidebarLook(windows.sidebarLook)
            controller.setSidebar(width: sidebarWidth,
                                  minWidth: madeSidebar ? sidebar.minimumWidth : CGFloat(SidebarWidth.minimum),
                                  minHeight: madeSidebar ? sidebar.minimumHeight : 100)
            controller.setShowSpacesPressed(core.actionState("toggle_sidebar", pane: focusedPane).checked)
            controller.show(tab, pinned: layout.pinned, views: views,
                            tmux: tmuxLayout(tab, views: views, window: controller.window))
            LaunchTrace.mark("views_shown")
            // Views back from a hidden space: what changed meanwhile never reached the screen.
            if adopted.contains(tab.id) { tab.root.panes.forEach { views[$0]?.redraw() } }
            controller.applyWindowConfig(core)
            guard !sameGroup, let window = controller.window else { continue }
            if let previous {
                // Keep the native tab order equal to the core's.
                let native = nativeTabs(previous) ?? [previous]
                let next = native.firstIndex(of: previous).map { $0 + 1 }
                if next.map({ native.indices.contains($0) && native[$0] === window }) != true {
                    // A tab already on screen being moved: what closing a tab must never cause.
                    if window.isVisible { windows.smokeLog("retab \(tab.id)") }
                    if window.tabbedWindows != nil { window.tabGroup?.removeWindow(window) }
                    if previous.styleMask.contains(.fullScreen) {
                        previous.addTabbedWindow(window, ordered: .above)
                    } else {
                        withoutAutoFullScreen(window) { previous.addTabbedWindow(window, ordered: .above) }
                    }
                }
            } else if let native = nativeTabs(window),
                      native.contains(where: { windows.tabID(of: $0).map { !members.contains($0) } ?? false }) {
                // The core moved this tab out of another window's tab bar.
                window.tabGroup?.removeWindow(window)
                windows.smokeLog("untab \(tab.id)")
                withoutAutoTab(window) { FocusPolicy.show(window) }
            } else if !window.isVisible, let next = layout.tabs.dropFirst().lazy
                        .compactMap({ self.windows.tabs[$0.id]?.window }).first(where: \.isVisible) {
                // A new first tab (`new_tab_at_start`): in front of the tabs already shown. A
                // hidden tab that is already right before `next` stays: AppKit throws when a
                // window is added to the tab bar that has it (seen once after a tab closed).
                let native = nativeTabs(next) ?? [next]
                let before = native.firstIndex(of: next).flatMap { $0 > 0 ? native[$0 - 1] : nil }
                if before !== window {
                    if window.tabbedWindows != nil { window.tabGroup?.removeWindow(window) }
                    if next.styleMask.contains(.fullScreen) {
                        next.addTabbedWindow(window, ordered: .below)
                    } else {
                        withoutAutoFullScreen(window) { next.addTabbedWindow(window, ordered: .below) }
                    }
                }
            } else if !window.isVisible {
                // In place of the tab window that went to the window with the keyboard (a tab
                // drag, Merge All Windows; the space it left closed): behind that window,
                // which keeps the keyboard. Not behind the hotkey panel, whose controller is
                // a TabWindowController too. `withoutAutoTab` keeps AppKit from pulling the
                // new window into full screen when `key` is in full screen (issue 62).
                let key = isFirst ? nil : NSApp.keyWindow.flatMap {
                    $0.windowController is TabWindowController && !($0 is NSPanel)
                        && !tabWindows.contains($0) ? $0 : nil
                }
                placedBehind = key
                placeNewWindow(window, firstPane: tab.focused, fontSize: layout.fontSize, behind: key)
            }
            previous = window
        }
        guard let active = activeTab, let controller = windows.tabs[active.id],
              let window = controller.window else { return }
        hostShared(in: controller, by: "core")
        // Placed behind the key window: the active tab, not the first one, is only selected,
        // and AppKit brings it to the front, so it goes behind again.
        let shouldMinimize = isFirst && core.windowWasMinimized(id)
        if !sameGroup && placedBehind == nil && !shouldMinimize && (isFirst || hasKeyWindow || !window.isVisible) {
            withoutAutoTab(window) { FocusPolicy.show(window) }
        } else if window.tabGroup?.selectedWindow !== window {
            if let placedBehind {
                withoutAutoFullScreen(window) { window.tabGroup?.selectedWindow = window }
                orderBehind(window, placedBehind)
            } else {
                window.tabGroup?.selectedWindow = window
            }
        }
        if isFirst, let space = core.windowWorkspace(id) {
            for tabWindow in tabWindows { Spaces.move(tabWindow, toSpace: space) }
        }
        if shouldMinimize {
            window.miniaturize(nil)
        } else if let view = views[active.focused] {
            controller.focus(view)
        }
    }

    /// The space on screen changed: the tab windows of the space that hid take the tabs of
    /// this one, in native order, the window on screen always (ADR 0035). With as many tabs
    /// as before, the native tab bar does not change. A tab with no window left gets a new
    /// one; `TerminalWindows.collectGarbage` closes the windows that are left over. The
    /// tabs that took a window.
    private func takeTabWindowsOfHiddenSpace(_ layout: WindowLayout, previous: WindowLayout?) -> Set<UInt64> {
        let live = windows.liveTabs
        // A tab that went to another window (Merge All Windows) is in no snapshot yet: the
        // core sends the layout of its new window after this one. Its window is not free.
        func movedAway(_ tab: UInt64) -> Bool {
            guard let pane = previous?.tabs.first(where: { $0.id == tab })?.root.panes.first else { return false }
            let window = core.window(of: pane)
            return window != 0 && window != id
        }
        let free = windows.tabs.filter { $0.value.group === self && !live.contains($0.key) && !movedAway($0.key) }
        guard !free.isEmpty else { return [] }
        func tab(of window: NSWindow?) -> UInt64? {
            window.flatMap { window in free.first { $0.value.window === window }?.key }
        }
        let tabGroup = free.values.lazy.compactMap { $0.window?.tabGroup }.first
        let inNative = (tabGroup?.windows ?? []).compactMap(tab(of:))
        let ordered = inNative + free.keys.filter { !inNative.contains($0) }.sorted()
        let selected = tab(of: tabGroup?.selectedWindow) ?? free.first { $0.value.window?.isVisible == true }?.key
        let wanted = layout.tabs.map(\.id).filter { windows.tabs[$0] == nil }
        var adopted = Set<UInt64>()
        for (old, new) in zip(adoptTabWindows(free: ordered, selected: selected, count: wanted.count), wanted) {
            guard let controller = windows.tabs.removeValue(forKey: old) else { continue }
            // Now, so that the native order below counts it as the new tab.
            controller.tabID = new
            windows.tabs[new] = controller
            adopted.insert(new)
            windows.smokeLog("tab window of \(old) to tab \(new)")
        }
        return adopted
    }

    /// Keeps the native tab bar on screen for a space with one tab while another space of the
    /// window has two or more: the panes and the sidebar do not move at a space change. AppKit
    /// shows the bar by itself for two tabs. Called after `collectGarbage`, when only the tab
    /// windows of the space on screen are left. A tab bar that the user shows with Show Tab Bar
    /// stays.
    func keepTabBar() {
        guard case .tabs = presentation, windows.trackingTabWindow == nil,
              tabWindows.count == 1, let window = activeWindow, let tabGroup = window.tabGroup,
              tabGroup.windows.count == 1 else { return }
        let wanted = spaces?.spaces.contains { $0.tabs.count > 1 } == true
        if wanted != tabGroup.isTabBarVisible, wanted || keptTabBar === window {
            Self.toggleTabBar(window)
            windows.smokeLog("tab bar \(wanted ? "kept" : "hidden")")
            keptTabBar = wanted ? window : nil
        } else if !wanted {
            keptTabBar = nil
        }
    }

    /// Shows or hides the tab bar of `window` only: AppKit saves each change as the choice of the
    /// user for all new windows, so the saved choice is put back.
    private static func toggleTabBar(_ window: NSWindow) {
        let defaults = UserDefaults.standard
        // The spelling of AppKit.
        func saved() -> [String: Any] {
            defaults.dictionaryRepresentation().filter { $0.key.hasPrefix("NSWindowTabbingShoudShowTabBarKey") }
        }
        let before = saved()
        window.toggleTabBar(nil)
        for key in saved().keys where before[key] == nil { defaults.removeObject(forKey: key) }
        for (key, value) in before { defaults.set(value, forKey: key) }
    }

    private func syncPanel(_ layout: WindowLayout, _ panel: NSWindow, views: [PaneID: TerminalView]) {
        guard let active = activeTab else { return }
        let controller = panelController ?? {
            let controller = TabWindowController(tabID: active.id, window: panel)
            controller.showConfigBanner(windows.configBanner)
            controller.showUpdateBanner(
                windows.updateNotice,
                onRelaunch: { [weak self] in self?.windows.relaunchToUpdate(from: self) },
                onDismiss: { [weak self] neverAgain in self?.windows.dismissUpdateNotice(neverAgain: neverAgain) })
            return controller
        }()
        panelController = controller
        controller.group = self
        controller.applySidebarLook(windows.sidebarLook)
        controller.show(active, pinned: layout.pinned, views: views, tmux: tmuxLayout(active, views: views, window: panel))
        hostShared(in: controller, by: "core")
        if let view = views[active.focused] { controller.focus(view) }
    }

    /// The pinned pane and the sidebar are in every tab but have one view each: the tab on
    /// screen (the active one) holds them, other tabs keep their place empty.
    private func hostShared(in controller: TabWindowController, by cause: String) {
        if case .tabs = presentation, sidebarWidth != nil { controller.hostSidebar(sidebar) }
        guard let content = pinnedContent, let layout, controller.hostPinned(content) else { return }
        for pane in layout.pinned {
            windows.view(for: pane)?.redraw()
            windows.smokeLog("pinned \(pane) to tab \(controller.tabID) (\(cause))")
        }
    }

    // MARK: Sidebar

    /// Updates the sidebar colours, fonts, slot background and divider colours after a config
    /// reload or appearance change.
    func applySidebarLook(_ look: SidebarLook) {
        if case .panel = presentation {
            panelController?.applySidebarLook(look)
            return
        }
        if madeSidebar { sidebar.look = look }
        let minW = madeSidebar ? sidebar.minimumWidth : CGFloat(SidebarWidth.minimum)
        let minH = madeSidebar ? sidebar.minimumHeight : 100
        for tab in layout?.tabs ?? [] {
            windows.tabs[tab.id]?.applySidebarLook(look)
            windows.tabs[tab.id]?.setSidebar(width: sidebarWidth, minWidth: minW, minHeight: minH)
        }
    }

    /// Syncs the Show Spaces titlebar button on every tab of this window with the core's
    /// `toggle_sidebar` checked state.
    func refreshShowSpacesButton() {
        guard case .tabs = presentation else { return }
        let pressed = core.actionState("toggle_sidebar", pane: focusedPane).checked
        for tab in layout?.tabs ?? [] { windows.tabs[tab.id]?.setShowSpacesPressed(pressed) }
    }

    /// Shows or hides the sidebar as the core says (`sidebar_shown`: navigation mode, the
    /// override of Show Sidebar, or two spaces or more) in each tab window, and fills its
    /// rows. Called at each layout, at `SIDEBAR_NAVIGATION` and when the spaces changed. Not
    /// for the hotkey panel, which has one space. The agent rows are read again only when
    /// `agentPanesRevision` changed.
    func refreshSidebar() {
        guard case .tabs = presentation else { return }
        refreshShowSpacesButton()
        sidebarWidth = core.sidebarShown(id) ? core.sidebarWidth(id) : nil
        // A hidden sidebar leaves its tab window: a window that a native gesture takes to
        // another group must not keep it.
        guard sidebarWidth != nil, let spaces else {
            for tab in layout?.tabs ?? [] { windows.tabs[tab.id]?.setSidebar(width: nil) }
            agentRowsRevision = nil
            announce(nil, label: nil)
            if madeSidebar { sidebar.removeFromSuperview() }
            return
        }
        sidebar.look = windows.sidebarLook
        sidebar.dividerShare = core.sidebarSplit(id)
        let sort = core.agentsSort(id)
        let isPriority = sort == PYTTY_AGENTS_SORT_PRIORITY
        sidebar.setSortLabel(Core.agentsSortLabel(sort))
        let minW = sidebar.minimumWidth
        let minH = sidebar.minimumHeight
        for tab in layout?.tabs ?? [] {
            windows.tabs[tab.id]?.applySidebarLook(windows.sidebarLook)
            windows.tabs[tab.id]?.setSidebar(width: sidebarWidth, minWidth: minW, minHeight: minH)
        }
        if let active = activeTab, let controller = windows.tabs[active.id] { controller.hostSidebar(sidebar) }
        let navigation = core.sidebarNavigation(id)
        let revision = core.agentPanesRevision
        if revision != agentRowsRevision {
            agentRowsRevision = revision
            agentRows = core.agentsList(id)
        }
        machines = core.machines(id)
        let machineRows = machines.enumerated().map { index, machine in
            let (link, words) = switch machine.link {
            case PYTTY_MACHINE_LINK_CONNECTED: ("", "Connected")
            case PYTTY_MACHINE_LINK_CONNECTING: ("...", "Connecting")
            case PYTTY_MACHINE_LINK_OFFLINE: ("offline", "Does not answer")
            case PYTTY_MACHINE_LINK_REFUSED: ("refused", "Refuses the connection")
            default: ("", "This computer")
            }
            let texts = [machine.name, words] + [Core.title(of: machine.state)].compactMap(\.self)
            return SidebarListRow.Data(
                item: .machine(machine.machine),
                number: "",
                title: machine.name,
                state: machine.state,
                label: "Machine " + texts.joined(separator: ", "),
                toolTip: texts.joined(separator: "\n"),
                isCurrent: machine.active,
                isSelected: navigation.map { $0.kind == PYTTY_SIDEBAR_ITEM_KIND_MACHINE && $0.id == UInt64(index) } ?? false,
                subtitle: link)
        }
        let spaceRows = spaces.ofShownMachine.enumerated().map { index, space in
            let state = core.spaceState(window: id, space: space.id)
            let words = Core.title(of: state)
            return SidebarListRow.Data(
                item: .space(space.id),
                // Only Select Space 1 to 9 have a shortcut.
                number: index < 9 ? "\(index + 1)" : "",
                title: space.name,
                state: state,
                label: (["Space \(index + 1)", space.name] + [words].compactMap(\.self)).joined(separator: ", "),
                toolTip: ([space.name] + [words].compactMap(\.self)).joined(separator: "\n"),
                isCurrent: space.id == spaces.active,
                isSelected: navigation.map { $0.kind == PYTTY_SIDEBAR_ITEM_KIND_SPACE && $0.id == space.id } ?? false)
        }
        let focusedPane = core.focusedPane(id)
        let agentData = agentRows.map { row -> SidebarListRow.Data in
            if row.kind == PYTTY_AGENT_ROW_KIND_HEADING {
                return SidebarListRow.Data(
                    item: .heading(space: row.space, title: row.heading),
                    number: "",
                    title: row.heading,
                    state: PYTTY_PROGRAM_STATE_NONE,
                    label: row.accessibleLabel,
                    toolTip: nil,
                    isCurrent: false,
                    isSelected: false)
            }
            let prefix = row.stateText.map { "\(row.name), \($0), " } ?? "\(row.name), "
            let place = row.accessibleLabel.hasPrefix(prefix)
                ? String(row.accessibleLabel.dropFirst(prefix.count)) : row.heading
            return SidebarListRow.Data(
                item: .agent(row.pane),
                number: "",
                title: row.heading,
                agentTitle: row.title,
                state: row.state,
                label: row.accessibleLabel,
                toolTip: ([place, row.name] + [row.stateText].compactMap(\.self)).joined(separator: "\n"),
                isCurrent: row.pane == focusedPane,
                isSelected: navigation.map { $0.kind == PYTTY_SIDEBAR_ITEM_KIND_AGENT_PANE && $0.id == row.pane.raw } ?? false,
                attention: row.attention,
                subtitle: row.subtitle,
                isPriority: isPriority)
        }
        sidebar.show(spaceRows, agents: agentData, machines: machineRows, isPriority: isPriority)
        announce(navigation, label: (machineRows + spaceRows + agentData).first(where: \.isSelected)?.label)
    }

    private func dividerDragged(to share: UInt32) {
        core.setSidebarSplit(id, share: share)
        sidebar.dividerShare = core.sidebarSplit(id)
    }

    private func dividerReset() {
        core.setSidebarSplit(id, share: nil)
        sidebar.dividerShare = core.sidebarSplit(id)
    }

    /// Tells VoiceOver each newly selected row of navigation mode (ADR 0032): it does not
    /// read the selection of a list that has no keyboard focus. The accessible label of the
    /// row, after a hint at the start of the mode; not again when only the label changes (a
    /// title), as on Linux. A selected row that is not in the rows yet is told when it is.
    private func announce(_ navigation: PyTTYSidebarNavigation?, label: String?) {
        let key = navigation.map { SidebarNavigationKey(kind: $0.kind.rawValue, id: $0.id) }
        guard let text = announcer.next(selection: key, label: label) else { return }
        windows.smokeLog("sidebar announces \(text)")
        NSAccessibility.post(element: activeWindow ?? sidebar, notification: .announcementRequested, userInfo: [
            .announcement: text, .priority: NSAccessibilityPriorityLevel.high.rawValue,
        ])
    }

    /// The grip was dragged to `x` (points from the left edge of a tab window `width` wide):
    /// the core keeps the width in its limits; what shows is never more than leaves the
    /// panes their width.
    func sidebarDragged(to x: CGFloat, in width: CGFloat) {
        let widest = width - CGFloat(SidebarWidth.separator + SidebarWidth.panes)
        core.setSidebarWidth(id, min(x, widest))
        refreshSidebar()
    }

    /// A click on a machine ends navigation mode, then shows the space of it that the window
    /// showed last, or a new one.
    private func pressMachine(_ index: Int) {
        guard let machine = machines[safe: index] else { return }
        core.endSidebarNavigation()
        core.selectMachine(id, machine.machine)
    }

    /// A click on a row (or VoiceOver's press) ends navigation mode, then shows the space.
    private func pressSpace(_ index: Int) {
        guard let space = spaces?.ofShownMachine[safe: index] else { return }
        core.endSidebarNavigation()
        core.selectSpace(space.id)
    }

    /// A click on an agent row ends navigation mode, then shows the pane with the focus in
    /// it; a click on a space heading row shows that space (`Pinned` does nothing).
    private func pressAgent(_ index: Int) {
        guard let row = agentRows[safe: index] else { return }
        if row.kind == PYTTY_AGENT_ROW_KIND_HEADING {
            guard row.space != 0 else { return }
            core.endSidebarNavigation()
            if let pane = core.spacePane(row.space) { core.activatePane(pane) }
            return
        }
        core.endSidebarNavigation()
        core.activatePane(row.pane)
    }

    /// A row dropped on another: the space takes the place of that row.
    private func moveSpace(_ from: Int, to: Int) {
        guard let space = spaces?.ofShownMachine[safe: from] else { return }
        core.moveSpace(space.id, to: to)
    }

    /// The menu of a row, built at the click: the actions on that space.
    func spaceMenu(_ index: Int) -> NSMenu? {
        guard let space = spaces?.ofShownMachine[safe: index] else { return nil }
        let menu = NSMenu()
        menu.autoenablesItems = false
        let perform = { [weak self] (action: String) in
            guard let self, let pane = self.core.spacePane(space.id) else { return }
            self.core.perform(action, pane: pane)
        }
        menu.addItem(closureMenuItem("Rename Space\u{2026}") { perform("rename_space") })
        if let active = activeTab {
            let allowed = core.moveTabToSpaceUnavailable(active.id, space: space.id) == nil
            menu.addItem(closureMenuItem("Move Tab Here", enabled: allowed) { [weak self] in
                _ = self?.core.moveTabToSpace(active.id, space: space.id)
            })
        }
        menu.addItem(closureMenuItem("Move Up", enabled: core.moveSpaceUnavailable(space.id, by: -1) == nil) { [weak self] in
            self?.core.moveSpace(space.id, by: -1)
        })
        menu.addItem(closureMenuItem("Move Down", enabled: core.moveSpaceUnavailable(space.id, by: 1) == nil) { [weak self] in
            self?.core.moveSpace(space.id, by: 1)
        })
        menu.addItem(.separator())
        menu.addItem(closureMenuItem("Close Space") { perform("close_space") })
        return menu
    }

    /// The row of `pane` in the agents list, nil for a pinned pane, which is in no tab.
    private func agentRow(_ pane: PaneID) -> AgentPaneInfo? {
        agentRows.first { $0.kind == PYTTY_AGENT_ROW_KIND_AGENT && $0.pane == pane && $0.tab != 0 }
    }

    /// Moves the tab of an agent row, also a tab of another space or window.
    private func moveAgent(_ pane: PaneID, to space: UInt64) {
        guard let row = agentRow(pane) else { return }
        core.moveTabToSpace(row.tab, space: space)
    }

    /// The menu of an agent row, built at the click: "Move to Space" with the other spaces of
    /// this window on the machine of the tab, or one dimmed item with the reason.
    private func agentMenu(_ pane: PaneID) -> NSMenu? {
        guard let row = agentRow(pane),
              let here = core.spaces(row.window)?.spaces.first(where: { $0.id == row.space }) else { return nil }
        let targets = NSMenu()
        targets.autoenablesItems = false
        // The number of a space counts the spaces of its machine.
        let spaces = (core.spaces(id)?.spaces ?? []).filter { $0.machine == here.machine }
        for (index, space) in spaces.enumerated() where space.id != here.id {
            if let reason = core.moveTabToSpaceUnavailable(row.tab, space: space.id) {
                targets.removeAllItems()
                targets.addItem(closureMenuItem(reason, enabled: false) {})
                break
            }
            targets.addItem(closureMenuItem("\(index + 1) \(space.name)") { [weak self] in
                self?.moveAgent(pane, to: space.id)
            })
        }
        if targets.items.isEmpty {
            targets.addItem(closureMenuItem("Needs 2 or more spaces", enabled: false) {})
        }
        let menu = NSMenu()
        menu.autoenablesItems = false
        let item = NSMenuItem(title: "Move to Space", action: nil, keyEquivalent: "")
        item.submenu = targets
        menu.addItem(item)
        return menu
    }

    /// Rename Space (`PYTTY_UI_RENAME_SPACE`): a sheet with the name that the user gave (the
    /// name of now as the placeholder). An empty name follows the directory again.
    func askSpaceName(_ space: UInt64) {
        guard let info = spaces?.spaces.first(where: { $0.id == space }), let window = activeWindow else { return }
        let alert = NSAlert()
        alert.messageText = "Rename Space"
        alert.informativeText = "Leave empty to follow the directory again."
        let field = NSTextField(frame: NSRect(x: 0, y: 0, width: 260, height: 24))
        field.stringValue = info.customName ?? ""
        field.placeholderString = info.name
        alert.accessoryView = field
        alert.addButton(withTitle: "Rename")
        alert.addButton(withTitle: "Cancel")
        alert.window.initialFirstResponder = field
        alert.beginSheetModal(for: window) { [weak self] response in
            guard response == .alertFirstButtonReturn else { return }
            self?.core.renameSpace(space, field.stringValue.trimmingCharacters(in: .whitespacesAndNewlines))
        }
    }

    /// A tmux tab's cells and its views' cell size, so the views sit exactly on tmux's
    /// panes; nil for other tabs, or when padding is too wide for that (ratio layout then).
    private func tmuxLayout(_ tab: TabLayout, views: [PaneID: TerminalView], window: NSWindow?) -> (TmuxGrid, CellMetrics)? {
        guard let grid = core.tmuxCells(tab.id) else { return nil }
        let scale = window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2
        let drawn = tab.root.panes.lazy.compactMap { views[$0]?.metrics }.first
        let metrics = drawn.map { CellMetrics(cellWidth: Int($0.cell_width), cellHeight: Int($0.cell_height),
                                              padding: Int($0.padding), scale: scale) } ?? {
            // Before the first frame: the cell size the font will have.
            let g = core.initialGrid(pane: tab.focused, fontSize: layout?.fontSize ?? 13, scale: scale)
            return CellMetrics(cellWidth: Int(g.cell_width), cellHeight: Int(g.cell_height), padding: Int(g.padding), scale: scale)
        }()
        return grid.fits(metrics) ? (grid, metrics) : nil
    }

    /// Runs an ordering or tabbing call without AppKit promoting `window` into full screen
    /// when another window of the app is in a full-screen Space (issue 62).
    private func withoutAutoFullScreen(_ window: NSWindow, _ body: () -> Void) {
        let behavior = window.collectionBehavior
        window.collectionBehavior.remove(.fullScreenPrimary)
        body()
        window.collectionBehavior = behavior
    }

    /// Runs an ordering call without AppKit auto-tabbing `window` into the key window (macOS's
    /// "Prefer tabs when opening documents: in full screen" / "always") or promoting it into
    /// full screen when another window is in a full-screen Space (issue 62). Native tabbing and
    /// full-screen capability are restored right after so drags, merges and Toggle Full Screen
    /// keep working.
    private func withoutAutoTab(_ window: NSWindow, _ order: () -> Void) {
        let mode = window.tabbingMode
        window.tabbingMode = .disallowed
        withoutAutoFullScreen(window, order)
        window.tabbingMode = mode
    }

    private func orderBehind(_ window: NSWindow, _ other: NSWindow) {
        if other.styleMask.contains(.fullScreen) {
            withoutAutoTab(window) { window.orderBack(nil) }
            other.orderFront(nil)
        } else {
            withoutAutoTab(window) { window.order(.below, relativeTo: other.windowNumber) }
        }
    }

    /// Sizes a new window to the configured grid and cascades it from the key window; a
    /// restored window goes back where it was. A restored full screen window is full screen
    /// again, also with no saved frame (`restore.window_frame = "default"`, a missing screen).
    /// A frame narrower than the minimum with the sidebar grows to it. `behind`: the window
    /// opens behind that one, which keeps the keyboard.
    private func placeNewWindow(_ window: NSWindow, firstPane: PaneID, fontSize: Double, behind: NSWindow? = nil) {
        // Read before ordering in: only a window the core saved as full screen enters it.
        let wasFullScreen = core.windowWasFullScreen(id)
        defer {
            (window.windowController as? TabWindowController)?.growToMinimumWidth()
            if let behind {
                orderBehind(window, behind)
            } else {
                withoutAutoTab(window) { FocusPolicy.show(window) }
            }
            if wasFullScreen { window.toggleFullScreen(nil) }
        }
        if let frame = core.windowFrame(id), NSScreen.screens.contains(where: { $0.visibleFrame.intersects(frame) }) {
            window.setFrame(frame, display: false)
            return
        }
        let scale = NSScreen.main?.backingScaleFactor ?? 2
        let grid = core.initialGrid(pane: firstPane, fontSize: fontSize, scale: scale)
        LaunchTrace.mark("initial_grid")
        if grid.cols > 0 {
            let w = (Double(grid.cols) * Double(grid.cell_width) + 2 * Double(grid.padding)) / scale
            // The grid is the terminal's: a title bar (`pane_title_bars = "always"`) comes on top.
            let bar = windows.view(for: firstPane)?.paneView?.showsTitleBar == true ? PaneView.barHeight : 0
            let h = (Double(grid.rows) * Double(grid.cell_height) + 2 * Double(grid.padding)) / scale + bar
            window.setContentSize(NSSize(width: w.rounded(.up), height: h.rounded(.up)))
        }
        if let key = NSApp.keyWindow, key.windowController is TabWindowController, !key.styleMask.contains(.fullScreen) {
            window.setFrameTopLeftPoint(key.cascadeTopLeft(from: NSPoint(x: key.frame.minX, y: key.frame.maxY)))
        } else {
            window.center()
        }
    }
}

private struct SidebarNavigationKey: Equatable, Sendable {
    var kind: UInt32
    var id: UInt64
}
