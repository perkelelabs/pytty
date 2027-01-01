import AppKit
import PyTTYCore
import PyTTYModel

/// Carries out the core's events: creates and closes native windows, applies layout
/// snapshots, does the platform work actions ask for (clipboard, full screen, ...), and
/// reports native tab drags back to the core.
final class TerminalWindows: CoreDelegate {
    let core: Core
    private(set) var groups: [UInt64: WindowGroup] = [:]
    /// Tab windows and pane views by core id. They outlive a single group because tabs move
    /// between windows; anything no group shows any more is freed after each event batch.
    var tabs: [UInt64: TabWindowController] = [:]
    private var paneViews: [PaneID: TerminalView] = [:]
    /// What the layout places for each pane: its terminal view under its title bar.
    private var paneFrames: [PaneID: PaneView] = [:]
    /// Pane titles as `TITLE_CHANGED` reported them (title bars).
    private var paneTitles: [PaneID: String] = [:]
    /// The next window the core opens is shown in this panel (the hotkey window).
    var pendingPanel: NSWindow?
    /// `pytty toggle-hotkey-window`, the `toggle_hotkey_window` action.
    var onToggleHotkeyWindow: (() -> Void)?
    /// What the frame of the hotkey window depends on changed in a core window (0: all
    /// windows: the config).
    var onHotkeyFrameInputsChanged: ((UInt64) -> Void)?
    /// A notification of a pane in the hotkey window was clicked: slide the panel in.
    var onShowHotkeyWindow: (() -> Void)?
    /// The core closed the hotkey window (its last shell exited).
    var onHotkeyWindowClosed: (() -> Void)?
    /// The update notice or menu availability changed (`PYTTY_EVENT_KIND_UPDATE_INSTALLED`).
    var onUpdateNoticeChanged: (() -> Void)?
    /// Find in All Panes, created on first use.
    private(set) lazy var globalFind = GlobalFindController(windows: self)
    /// The Insert Path list, created on first use.
    private(set) var insertPath: InsertPathController?
    private var globalFindNeedsRefresh = false
    /// App UI the core asks for (Settings, the shortcut list).
    var onShowUi: ((PyTTYUi) -> Void)?
    /// The activity list can have changed: `Core.activityRevision` is different after a batch
    /// of events.
    var onActivityChanged: (() -> Void)?
    private var activityRevision: UInt64 = 0
    /// `Core.agentPanesRevision` after the last batch: the spaces (and the agent panes) to
    /// read again when it changes.
    private var agentPanesRevision: UInt64 = 0
    /// The core said quit (after asking about running programs, if any).
    private(set) var quitting = false
    /// The config was reloaded or edited (menus, hotkey, appearance, Settings follow).
    var onConfigChanged: (() -> Void)?
    /// What the config banner shows (the core decides): the file failed to load, or entries
    /// were skipped. Nil without problems.
    private(set) var configBanner: ConfigBannerInfo?
    /// What the "Relaunch to Update" banner shows; nil when no notice is active.
    private(set) var updateNotice: UpdateNoticeInfo?
    /// `PYTTY_EVENT_KIND_UPDATE_INSTALLED` arrived in this batch.
    private var updateEvents = false
    /// The config was reloaded or failed to load in this batch of events.
    private var configEvents = false
    /// ... and it was `CONFIG_RELOADED`: fonts and window options are read again.
    private var configReloaded = false

    /// The resolved sidebar look (colours, opacity, font); reloaded at config and appearance changes.
    private(set) var sidebarLook: SidebarLook
    /// The broadcast chooser a smoke run would have opened (`chooser:` and `choose:` steps).
    var smokeChooser: NSMenu?

    private(set) lazy var attention = Attention(windows: self)
    /// OSC 9;4 progress and program status per pane, for tab indicators.
    private var progress: [PaneID: PaneProgress] = [:]
    private var status: [PaneID: PaneStatus] = [:]
    private var tabGroupObservations: [NSKeyValueObservation] = []
    private var reconcileScheduled = false
    private(set) var trackingTabWindow: UInt64?
    private var tabMouseMonitor: Any?
    private var releaseCheck: Timer?
    private var tabDragInitialWindows: [NSWindow] = []
    private var tabDragOrigin: NSPoint = .zero
    private var tabDragInitialFrame: NSRect = .zero
    private var tabDragSawMouseDown = false
    private var tabDragWindow: NSWindow?
    private var tabDragTab: UInt64?
    /// The grabbed tab is known: AppKit selects a neighbour as the tab leaves the bar, so the
    /// selected tab says nothing after that.
    private var tabDragLocked = false
    private var tabDragTarget: (group: WindowGroup, space: UInt64)?

    init(core: Core) {
        self.core = core
        self.sidebarLook = SidebarLook(core.sidebarLook())
        // AppKit owns the tab strip and tracks its drag in a nested event loop.
        tabMouseMonitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .leftMouseDragged, .leftMouseUp]) { [weak self] event in
            nonisolated(unsafe) let event = event
            MainActor.assumeIsolated {
                switch event.type {
                case .leftMouseDown: self?.beginTabGesture(event)
                case .leftMouseDragged: self?.updateTabDragTarget()
                case .leftMouseUp: self?.finishTabGesture()
                default: break
                }
            }
            return event
        }
        NotificationCenter.default.addObserver(
            self, selector: #selector(nativeTabsMayHaveChanged), name: NSWindow.didBecomeKeyNotification, object: nil)
    }

    /// Starts carrying out the core's events, the ones that came in so far first (the core
    /// and its first shells start before AppKit; their windows wait for this).
    func start() {
        core.delegate = self
        configBanner = core.configBanner()
        updateNotice = core.updateNotice()
        core.poll()
    }

    /// The pane keystrokes go to, if any terminal window is key.
    var keyPane: PaneID? {
        groups.values.first(where: \.hasKeyWindow)?.focusedPane
    }

    func view(for pane: PaneID) -> TerminalView? { paneViews[pane] }

    var allViews: [TerminalView] { Array(paneViews.values) }

    /// The window of a pane, also of a pane in a space that does not show.
    func group(of pane: PaneID) -> WindowGroup? {
        groups.values.first { $0.layout?.panes.contains(pane) == true || $0.hiddenPanes.contains(pane) }
    }

    /// The window for a question about a pane: its own, or the window of its space when the
    /// pane is in a space that does not show (its view, if it has one, is in no window).
    func questionWindow(for pane: PaneID) -> NSWindow? {
        paneViews[pane]?.window ?? group(of: pane)?.activeWindow
    }

    /// The focused pane of the frontmost visible terminal window, when no terminal window is
    /// key: Settings is in front, or a debug run. Not the hotkey panel: `orderedWindows` has no
    /// panels.
    var frontPane: PaneID? {
        NSApp.orderedWindows.lazy.compactMap { window in
            guard window.isVisible else { return nil }
            return self.groups.values.first { $0.activeWindow === window }?.focusedPane
        }.first
    }

    /// Some pane, for actions that need a target but no particular one (open_config).
    var anyPane: PaneID? { groups.values.lazy.compactMap(\.focusedPane).first }

    /// The layout of the tab `pane` is seen in (the active one for a pinned pane).
    func tab(of pane: PaneID) -> TabLayout? {
        group(of: pane)?.layout?.tab(of: pane)
    }

    /// The title of the tab of `pane`; for a pane of a space that does not show, its place.
    func title(of pane: PaneID) -> String { tab(of: pane)?.title ?? core.panePlace(pane) ?? "pytty" }

    /// Shows a pane (a notification was clicked): selects its tab and window, focuses it.
    func reveal(_ pane: PaneID) {
        core.focus(pane)
        if group(of: pane) == nil {
            let waiting = core.waitingHotkeyWindow
            if waiting != 0 && core.window(of: pane) == waiting {
                smokeLog("show hotkey window")
                onShowHotkeyWindow?()
                return
            }
        }
        guard let group = group(of: pane) else { return }
        core.poll()
        if case .panel = group.presentation {
            // The panel hides to a frame off the screen: only the controller slides it in.
            smokeLog("show hotkey window")
            onShowHotkeyWindow?()
            return
        }
        if let window = group.activeWindow { FocusPolicy.show(window) }
        FocusPolicy.activate()
    }

    /// Tabs some core window still shows.
    var liveTabs: Set<UInt64> {
        Set(groups.values.compactMap(\.layout).flatMap { $0.tabs.map(\.id) })
    }

    /// What a smoke run should see happen (`notifications:` writes it out).
    func smokeLog(_ line: @autoclosure () -> String) {
        if FocusPolicy.isSmokeTest { attention.smokeLog.append(line()) }
    }

    func tabID(of window: NSWindow) -> UInt64? {
        (window.windowController as? TabWindowController)?.tabID
    }

    /// The views for a layout's panes (created on first sight) at the window's font size.
    func views(for layout: WindowLayout) -> [PaneID: TerminalView] {
        var result: [PaneID: TerminalView] = [:]
        for pane in layout.panes {
            let view = paneViews[pane] ?? TerminalView(pane: pane, core: core, fontSize: layout.fontSize)
            view.fontSize = layout.fontSize
            paneViews[pane] = view
            if paneFrames[pane] == nil { paneFrames[pane] = PaneView(terminal: view) }
            result[pane] = view
        }
        showTitleBars(layout)
        return result
    }

    /// Every pane's title bar as the core wants it: shown or not (per tab; the pinned pane
    /// follows the active tab), its title and its pin button.
    private func showTitleBars(_ layout: WindowLayout) {
        for tab in layout.tabs {
            // A tmux tab's views sit exactly on tmux's cells: no room for bars.
            let isTmux = core.tmuxCells(tab.id) != nil
            let bars = tab.titleBars && !isTmux
            let own = tab.visible(pinned: layout.pinned).own
            for pane in layout.panes(of: tab) {
                let state = core.actionState("pin_pane", pane: pane)
                let collapsed = (isTmux || layout.pinned.contains(pane))
                    ? nil
                    : own.collapsedAxis(of: pane, zoomed: tab.zoomRoot)
                paneFrames[pane]?.update(titleBar: bars, collapsed: collapsed, title: title(ofPane: pane),
                                         pin: !state.enabled ? .unavailable : state.checked ? .on : .off)
            }
        }
    }

    /// The pane's own title: what its program set, or `pytty` (as the core's `pane_title`).
    func title(ofPane pane: PaneID) -> String {
        paneTitles[pane].flatMap { $0.isEmpty ? nil : $0 } ?? "pytty"
    }

    /// Frees every renderer before the core goes away.
    func closeAll() {
        if let tabMouseMonitor { NSEvent.removeMonitor(tabMouseMonitor) }
        tabMouseMonitor = nil
        releaseCheck?.invalidate()
        releaseCheck = nil
        trackingTabWindow = nil
        tabDragTarget?.group.sidebar.setTabDropTarget(nil)
        tabDragTarget = nil
        tabDragInitialWindows = []
        tabDragWindow = nil
        tabDragTab = nil
        tabDragLocked = false
        groups.values.forEach { $0.close() }
        groups.removeAll()
        collectGarbage()
    }

    // MARK: CoreDelegate

    func core(_ core: Core, paneDidUpdate pane: PaneID) {
        paneViews[pane]?.outputDidChange()
    }

    func core(_ core: Core, handle event: CoreEvent) {
        if ProcessInfo.processInfo.environment["PYTTY_TRACE_EVENTS"] != nil {
            NSLog("pytty event \(event.kind.rawValue) window \(event.window) pane \(event.pane) \(event.text ?? "")")
        }
        switch event.kind {
        case PYTTY_EVENT_KIND_WINDOW_OPENED:
            let presentation: WindowGroup.Presentation = pendingPanel.map { .panel($0) } ?? .tabs
            pendingPanel = nil
            groups[event.window] = WindowGroup(id: event.window, windows: self, presentation: presentation)
        case PYTTY_EVENT_KIND_WINDOW_CLOSED:
            let wasPanel: Bool
            if let group = groups.removeValue(forKey: event.window) {
                wasPanel = if case .panel = group.presentation { true } else { false }
                group.close()
            } else {
                wasPanel = false
            }
            if wasPanel { onHotkeyWindowClosed?() }
        case PYTTY_EVENT_KIND_LAYOUT_CHANGED, PYTTY_EVENT_KIND_TITLE_CHANGED, PYTTY_EVENT_KIND_CWD_CHANGED:
            if event.kind == PYTTY_EVENT_KIND_TITLE_CHANGED, event.pane.raw != 0 { paneTitles[event.pane] = event.text }
            guard let group = groups[event.window], let layout = core.snapshot(event.window) else { return }
            group.apply(layout)
        case PYTTY_EVENT_KIND_BELL:
            attention.bell(pane: event.pane)
        case PYTTY_EVENT_KIND_NOTIFICATION:
            attention.notify(pane: event.pane, title: event.title, body: event.text ?? "")
        case PYTTY_EVENT_KIND_WITHDRAW_NOTIFICATION:
            attention.withdraw(event.count)
        case PYTTY_EVENT_KIND_PROGRESS:
            let value = PaneProgress(state: PyTTYProgressState(rawValue: UInt32(event.code)),
                                     percent: event.index < 0 ? nil : Int(event.index))
            progress[event.pane] = value.isActive ? value : nil
            showProgress()
        case PYTTY_EVENT_KIND_COPY_TO_CLIPBOARD:
            // The primary selection is an X11/Wayland concept.
            guard !event.primary, let text = event.text else { return }
            let pb = NSPasteboard.general
            pb.clearContents()
            pb.setString(text, forType: .string)
        case PYTTY_EVENT_KIND_PASTE_REQUESTED:
            guard !event.primary else { return }
            _ = paneViews[event.pane]?.insert(NSPasteboard.general)
        case PYTTY_EVENT_KIND_PASTE_ESCAPED_REQUESTED:
            paneViews[event.pane]?.pasteEscaped(NSPasteboard.general)
        case PYTTY_EVENT_KIND_FILES_READY:
            paneViews[event.pane]?.paste(text: event.text ?? "", dropped: event.code != 0)
        case PYTTY_EVENT_KIND_FILES_FAILED:
            showFilesFailed(event.text ?? "", in: questionWindow(for: event.pane))
        case PYTTY_EVENT_KIND_INSERT_PATH_READY:
            insertPath?.ready(event.pane)
        case PYTTY_EVENT_KIND_FONT_SIZE_CHANGED:
            for pane in groups[event.window]?.layout?.panes ?? [] { paneViews[pane]?.fontSize = event.number }
            onHotkeyFrameInputsChanged?(event.window)
        case PYTTY_EVENT_KIND_TOGGLE_FULLSCREEN:
            groups[event.window]?.activeWindow?.toggleFullScreen(nil)
        case PYTTY_EVENT_KIND_OPEN_CONFIG:
            guard let path = event.text else { return }
            openInEditor(URL(filePath: path))
        case PYTTY_EVENT_KIND_CONFIG_RELOADED, PYTTY_EVENT_KIND_CONFIG_WARNING, PYTTY_EVENT_KIND_CONFIG_FAILED:
            // The core has the problems; the banner asks for them after the batch. A failed
            // load keeps the previous config in effect.
            configEvents = true
            if event.kind == PYTTY_EVENT_KIND_CONFIG_RELOADED {
                configReloaded = true
                onHotkeyFrameInputsChanged?(0)
            }
        case PYTTY_EVENT_KIND_SHOW_FIND:
            paneViews[event.pane]?.showFindBar()
        case PYTTY_EVENT_KIND_TOGGLE_COMPOSER:
            paneViews[event.pane]?.paneView?.toggleComposer(core: core)
        case PYTTY_EVENT_KIND_SEARCH_UPDATED:
            paneViews[event.pane]?.findStatusChanged(total: Int(event.count), selected: event.index < 0 ? nil : Int(event.index))
            globalFindNeedsRefresh = true
        case PYTTY_EVENT_KIND_PANE_APPEARANCE_CHANGED:
            paneViews[event.pane]?.reloadFont()
            paneViews[event.pane]?.refreshThemeColors()
            onHotkeyFrameInputsChanged?(0)
        case PYTTY_EVENT_KIND_TOGGLE_HOTKEY_WINDOW:
            onToggleHotkeyWindow?()
        case PYTTY_EVENT_KIND_STATUS_CHANGED:
            let value = PaneStatus(state: PyTTYProgramState(rawValue: UInt32(event.code)), app: event.title,
                                   text: event.text, progress: event.index < 0 ? nil : Int(event.index))
            status[event.pane] = value.urgency < 9 ? value : nil
            showProgress()
        case PYTTY_EVENT_KIND_OPEN_URL:
            if let text = event.text, let url = URL(string: text) { open(url) }
        case PYTTY_EVENT_KIND_OPEN_FILE:
            // The core starts the program of a rule and the editor: this is for the default app.
            if let path = event.text { open(URL(filePath: path)) }
        case PYTTY_EVENT_KIND_SHOW_IN_FILE_MANAGER:
            if let path = event.text { showInFinder(path, isFolder: event.code != 0) }
        case PYTTY_EVENT_KIND_PROGRAM_FAILED:
            showProgramFailed(event.title ?? "", event.text ?? "", in: questionWindow(for: event.pane))
        case PYTTY_EVENT_KIND_CLIPBOARD_READ:
            answerClipboardRead(event.pane, primary: event.primary, confirm: event.code != 0)
        case PYTTY_EVENT_KIND_DOWNLOAD:
            download(event.text ?? "", event.data ?? Data(), from: event.pane)
        case PYTTY_EVENT_KIND_SHOW_UI:
            let ui = PyTTYUi(rawValue: UInt32(event.code))
            switch ui {
            case PYTTY_UI_TOGGLE_HOTKEY_WINDOW: onToggleHotkeyWindow?()
            case PYTTY_UI_BROADCAST_CHOOSER: showBroadcastChooser(at: event.pane)
            case PYTTY_UI_INSERT_PATH:
                guard let view = paneViews[event.pane] else { return }
                if insertPath == nil { insertPath = InsertPathController(core: core) }
                insertPath?.show(at: view)
            case PYTTY_UI_RENAME_SPACE:
                // The space id is in `count`; the event names no window.
                groups.values.first { $0.spaces?.spaces.contains { $0.id == event.count } == true }?
                    .askSpaceName(event.count)
            case PYTTY_UI_CONFIRM_CLOSE:
                let window = core.closeRequest(event.count).flatMap { questionWindow(for: $0.pane) }
                CloseGuard.ask(core, request: event.count, in: window) { attention.smokeLog.append($0) }
            default: onShowUi?(ui)
            }
        case PYTTY_EVENT_KIND_PREFIX_PENDING:
            showWaitingSequence(event.code != 0 ? Core.owned(pytty_app_pending_sequence_label(core.handle)) : nil,
                                in: event.window)
        case PYTTY_EVENT_KIND_APP_NOTIFICATION:
            attention.notifyFromScript(title: event.title, body: event.text ?? "")
        case PYTTY_EVENT_KIND_SIDEBAR_NAVIGATION:
            // Navigation mode started, moved or ended: it shows the sidebar and the selection.
            guard let group = groups[event.window] else { return }
            group.refreshSidebar()
            // The mode needs each key and its release in the terminal, also when the find
            // field had the keyboard as the mode started (docs/core-api.md).
            if core.sidebarNavigation(event.window) != nil, let view = group.focusedView,
               let controller = view.window?.windowController as? TabWindowController {
                controller.focus(view)
            }
        case PYTTY_EVENT_KIND_ACTIVATE_WINDOW:
            if event.window != 0 && event.window == core.waitingHotkeyWindow {
                smokeLog("show hotkey window")
                onShowHotkeyWindow?()
                return
            }
            guard let group = groups[event.window], let window = group.activeWindow else { return }
            if case .panel = group.presentation {
                // The hidden panel waits off the screen: only its controller slides it in.
                smokeLog("show hotkey window")
                onShowHotkeyWindow?()
                return
            }
            smokeLog("activate window \(event.window)")
            FocusPolicy.show(window)
            FocusPolicy.activate()
        case PYTTY_EVENT_KIND_MACHINE_UNREACHABLE:
            let machine = event.text ?? ""
            let error = core.machines(event.window).first { $0.machine == machine || $0.name == machine }?.error
            showMachineUnreachable(machine, error: error, in: groups[event.window]?.activeWindow)
        case PYTTY_EVENT_KIND_UPDATE_INSTALLED:
            updateEvents = true
        case PYTTY_EVENT_KIND_QUIT:
            // The core already asked about running programs. An open sheet would block
            // termination, so it goes first.
            quitting = true
            for window in NSApp.windows { if let sheet = window.attachedSheet { window.endSheet(sheet) } }
            NSApp.terminate(nil)
        default:
            // Cwd, notifications, exits (the core closes exited panes itself), search updates.
            break
        }
    }

    /// A key sequence waits for its second key in core window `window` (`label`: its first
    /// key), or no more (nil). One sequence waits at a time, so its end hides the label in
    /// each window: the pane and the tab of the wait can be gone by then.
    private func showWaitingSequence(_ label: String?, in window: UInt64) {
        guard let label else {
            tabs.values.forEach { $0.showWaitingSequence(nil) }
            groups.values.forEach { $0.panelController?.showWaitingSequence(nil) }
            return smokeLog("sequence ends")
        }
        guard let shown = groups[window]?.activeWindow,
              let controller = shown.windowController as? TabWindowController else { return }
        controller.showWaitingSequence(label)
        // VoiceOver gets the keys as words, not the glyphs of the label (`⌃F`).
        let announcement = "\(KeyLabel.spoken(label)): press the second key, or Escape to cancel"
        smokeLog("sequence waits \(label) in tab \(controller.tabID): \(announcement)")
        NSAccessibility.post(element: shown, notification: .announcementRequested, userInfo: [
            .announcement: announcement, .priority: NSAccessibilityPriorityLevel.high.rawValue,
        ])
    }

    /// The broadcast shortcut is held down: the core's chooser as a menu at the pane's
    /// cursor. Smoke runs keep the menu instead of opening it (a menu tracks the real
    /// pointer and keyboard); `chooser:` reads it and `choose:` picks from it.
    private func showBroadcastChooser(at pane: PaneID) {
        guard let view = paneViews[pane] else { return }
        let menu = view.broadcastChooser()
        if FocusPolicy.isSmokeTest {
            smokeChooser = menu
            smokeLog("broadcast chooser at \(pane)")
            return
        }
        // After this batch of events: an open menu runs its own event loop.
        DispatchQueue.main.async { [weak view] in
            guard let view, view.window != nil else { return }
            menu.popUp(positioning: nil, at: view.chooserOrigin, in: view)
        }
    }

    /// Veils panes that are not their tab's focused pane (`window.dim_inactive_panes`); a
    /// pane alone on screen (a tab with one pane, a zoomed tab) never dims. Independent of
    /// window focus.
    func updateDimming() {
        let amount = core.configNumber("window.dim_inactive_panes") ?? 0
        for layout in groups.values.compactMap(\.layout) {
            let unfocused = layout.unfocusedPanes
            for pane in layout.panes {
                paneViews[pane]?.setDimmed(unfocused.contains(pane) ? amount : 0)
                paneFrames[pane]?.setFocused(!unfocused.contains(pane))
            }
        }
    }

    /// Reads the sidebar look from the core again and applies it to every window immediately.
    func reloadSidebarLook() {
        sidebarLook = SidebarLook(core.sidebarLook())
        groups.values.forEach { $0.applySidebarLook(sidebarLook) }
    }

    /// Re-applies theme-dependent view chrome (layer backgrounds, veils, pane title bars) to every pane.
    func refreshThemeColors() {
        paneViews.values.forEach { $0.refreshThemeColors() }
    }

    func coreDidHandleEvents(_ core: Core) {
        if globalFindNeedsRefresh {
            globalFindNeedsRefresh = false
            globalFind.refresh()
        }
        // After the events: their handling can register notifications, which changes it too.
        let revision = core.activityRevision
        if revision != activityRevision {
            activityRevision = revision
            onActivityChanged?()
        }
        if configEvents {
            configEvents = false
            if configReloaded {
                configReloaded = false
                paneViews.values.forEach {
                    $0.reloadFont()
                    $0.refreshThemeColors()
                }
                tabs.values.forEach { $0.applyWindowConfig(core) }
                reloadSidebarLook()
            }
            setConfigBanner(core.configBanner())
        }
        if updateEvents {
            updateEvents = false
            refreshUpdateNotice()
        }
        insertPath?.paneMayHaveMoved()
        // The spaces changed with no layout event of their window (a tab moved to a hidden
        // space, a pane there closed): read them again before the views of their panes are
        // collected.
        let spacesRevision = core.agentPanesRevision
        if spacesRevision != agentPanesRevision {
            agentPanesRevision = spacesRevision
            groups.values.forEach {
                $0.refreshSpaces()
                $0.refreshSidebar()
            }
        }
        collectGarbage()
        updateDimming()
        observeTabGroups()
        showProgress()
    }

    /// Each tab's indicator (most urgent program status, else progress) and the Dock tile.
    private func showProgress() {
        for layout in groups.values.compactMap(\.layout) {
            for tab in layout.tabs {
                // A pinned pane counts for the tab it is seen in, not for every tab.
                let panes = layout.panes(of: tab)
                tabs[tab.id]?.showIndicator(TabIndicator.pick(
                    statuses: panes.compactMap { status[$0] }, progress: panes.compactMap { progress[$0] }))
            }
        }
        attention.showProgress(Array(progress.values))
    }

    /// Every terminal window shows it, the hotkey panel too.
    private func setConfigBanner(_ banner: ConfigBannerInfo?) {
        configBanner = banner
        tabs.values.forEach { $0.showConfigBanner(banner) }
        groups.values.forEach { $0.panelController?.showConfigBanner(banner) }
        onConfigChanged?()
    }

    /// Reads the current update notice from the core and updates every terminal window
    /// (and the hotkey panel), showing or hiding the row and refreshing menus.
    func refreshUpdateNotice() {
        let notice = core.updateNotice()
        updateNotice = notice
        for controller in tabs.values {
            let group = controller.group
            controller.showUpdateBanner(
                notice,
                onRelaunch: { [weak self, weak group] in self?.relaunchToUpdate(from: group) },
                onDismiss: { [weak self] neverAgain in self?.dismissUpdateNotice(neverAgain: neverAgain) })
        }
        for group in groups.values {
            group.panelController?.showUpdateBanner(
                notice,
                onRelaunch: { [weak self, weak group] in self?.relaunchToUpdate(from: group) },
                onDismiss: { [weak self] neverAgain in self?.dismissUpdateNotice(neverAgain: neverAgain) })
        }
        onUpdateNoticeChanged?()
    }

    func dismissUpdateNotice(neverAgain: Bool) {
        core.dismissUpdateNotice(neverAgain: neverAgain)
        refreshUpdateNotice()
    }

    func relaunchToUpdate(from group: WindowGroup?) {
        core.perform("relaunch_to_update", pane: group?.focusedPane ?? keyPane ?? anyPane)
    }

    /// Captures each window's current macOS Space before saving `session.toml`.
    func recordWindowSpaces() {
        groups.values.forEach { $0.recordSpace() }
    }

    /// Frees pane views and closes tab windows that no core window shows any more. Runs after
    /// a whole event batch, so a tab moving between windows is adopted, not closed. The views
    /// of the panes of hidden spaces stay; their tabs have no windows (ADR 0035).
    private func collectGarbage() {
        let livePanes = Set(groups.values.compactMap(\.layout).flatMap(\.panes))
            .union(groups.values.flatMap(\.hiddenPanes))
        let liveTabs = liveTabs
        // Windows first, so a closing tab never shows its panes being removed.
        for (tab, controller) in tabs where !liveTabs.contains(tab) {
            controller.closeFromCore()
            tabs[tab] = nil
        }
        // Not with the views: a pane of a hidden space can end with no view.
        progress = progress.filter { livePanes.contains($0.key) }
        status = status.filter { livePanes.contains($0.key) }
        for (pane, view) in paneViews where !livePanes.contains(pane) {
            Log.timed("closing pane \(pane.raw)") { view.teardown() }
            paneFrames.removeValue(forKey: pane)?.removeFromSuperview()
            paneTitles[pane] = nil
            paneViews[pane] = nil
        }
    }

    // MARK: Native tab bar -> core

    /// Native tab bars change behind our back: tab drags (reorder, out into a new window,
    /// into another window), "Move Tab to New Window", "Merge All Windows". Watch every tab
    /// group our windows are in.
    private func observeTabGroups() {
        if ProcessInfo.processInfo.environment["PYTTY_TEST_NO_KVO"] != nil { return }
        let tabGroups = tabs.values.compactMap { $0.window?.tabGroup }
        var seen = Set<ObjectIdentifier>()
        tabGroupObservations = tabGroups.compactMap { group in
            guard seen.insert(ObjectIdentifier(group)).inserted else { return nil }
            return group.observe(\.windows) { [weak self] _, _ in
                MainActor.assumeIsolated { self?.nativeTabsMayHaveChanged() }
            }
        }
    }

    private func beginTabGesture(_ event: NSEvent) {
        finishTabGesture()
        guard let window = event.window, let group = (window.windowController as? TabWindowController)?.group,
              let native = window.tabGroup, native.isOverviewVisible ||
                (native.isTabBarVisible && !window.contentLayoutRect.contains(event.locationInWindow)) else { return }
        trackingTabWindow = group.id
        tabDragInitialWindows = native.windows
        tabDragOrigin = NSEvent.mouseLocation
        tabDragInitialFrame = window.frame
        tabDragSawMouseDown = (NSEvent.pressedMouseButtons & 1) != 0
        tabDragWindow = native.selectedWindow ?? window
        tabDragTab = tabDragWindow.flatMap(tabID(of:))
        core.setTabDragging(group.id, true)
        // `.common` mode so the timer runs during AppKit's nested `.eventTracking` tab drag loop.
        let timer = Timer(timeInterval: 0.03, target: self, selector: #selector(checkTabRelease), userInfo: nil, repeats: true)
        RunLoop.main.add(timer, forMode: .common)
        releaseCheck = timer
    }

    @objc private func checkTabRelease() {
        updateTabDragTarget()
        let down = (NSEvent.pressedMouseButtons & 1) != 0
        if down {
            tabDragSawMouseDown = true
        } else if tabDragSawMouseDown {
            finishTabGesture()
        }
    }

    /// Tracks a native tab dragged over a sidebar space row (same window or another window)
    /// and highlights the row when the core accepts the move (`moveTabToSpaceUnavailable`).
    private func updateTabDragTarget() {
        guard let sourceID = trackingTabWindow else { return }
        let mouse = NSEvent.mouseLocation
        let pointerMoved = hypot(mouse.x - tabDragOrigin.x, mouse.y - tabDragOrigin.y) >= 4
        // Before tear-off, all initial tabs share one tabGroup and AppKit selects the grabbed
        // tab: once the pointer moves, that tab is the dragged one until the end. If the tabs
        // split across groups before that was seen, the grabbed tab is the one that moved away
        // from the original window frame (or the previously tracked `tabDragWindow`).
        let allStillGrouped = tabDragInitialWindows.count <= 1
            || tabDragInitialWindows.allSatisfy { $0.tabGroup === tabDragInitialWindows[0].tabGroup }
        let detached: NSWindow?
        if !allStillGrouped {
            if !tabDragLocked {
                tabDragWindow = tabDragInitialWindows.first { $0.frame.origin != tabDragInitialFrame.origin }
                    ?? tabDragWindow
                tabDragLocked = true
            }
            detached = tabDragWindow
        } else {
            detached = nil
            if !tabDragLocked, let native = tabDragInitialWindows.first?.tabGroup, let selected = native.selectedWindow {
                tabDragWindow = selected
                // The tab overview does not select the tab that a drag takes.
                tabDragLocked = pointerMoved && !native.isOverviewVisible
            }
        }
        tabDragTab = tabDragWindow.flatMap(tabID(of:))
        if let detached {
            // Keep the source window's sidebar on screen on a remaining tab while the dragged
            // tab floats under the pointer.
            if let sourceGroup = groups[sourceID], sourceGroup.sidebar.window === detached,
               let remaining = tabDragInitialWindows.first(where: { $0 !== detached && $0.isVisible }),
               let controller = remaining.windowController as? TabWindowController {
                controller.hostSidebar(sourceGroup.sidebar)
            }
        }
        let moved = detached != nil || pointerMoved
        var found: (group: WindowGroup, space: UInt64)?
        if moved, let tab = tabDragTab {
            let draggedWindow = tabs[tab]?.window
            let skipDragged = detached != nil || tabDragInitialWindows.count == 1
            let ordered = NSApp.orderedWindows
            let candidates = groups.values
                .compactMap { group -> (group: WindowGroup, window: NSWindow)? in
                    guard case .tabs = group.presentation, group.sidebarWidth != nil,
                          let w = group.sidebar.window, w.isVisible else { return nil }
                    if skipDragged && w === draggedWindow { return nil }
                    return (group, w)
                }
                .sorted {
                    (ordered.firstIndex(of: $0.window) ?? .max) < (ordered.firstIndex(of: $1.window) ?? .max)
                }
            for candidate in candidates {
                if let space = candidate.group.sidebar.space(atScreenPoint: mouse) {
                    if core.moveTabToSpaceUnavailable(tab, space: space) == nil {
                        found = (candidate.group, space)
                    }
                    break
                }
            }
        }
        if tabDragTarget?.group !== found?.group {
            tabDragTarget?.group.sidebar.setTabDropTarget(nil)
        }
        found?.group.sidebar.setTabDropTarget(found?.space)
        tabDragTarget = found
    }

    private func finishTabGesture() {
        guard let id = trackingTabWindow else { return }
        updateTabDragTarget()
        releaseCheck?.invalidate()
        releaseCheck = nil
        let drop = tabDragTarget
        let tab = tabDragTab
        drop?.group.sidebar.setTabDropTarget(nil)
        tabDragTarget = nil
        tabDragInitialWindows = []
        tabDragSawMouseDown = false
        tabDragWindow = nil
        tabDragTab = nil
        tabDragLocked = false
        trackingTabWindow = nil
        if let drop, let tab, core.moveTabToSpace(tab, space: drop.space) {
            smokeLog("tab \(tab) dropped on space \(drop.space)")
            core.poll()
        } else {
            reconcileNativeTabs()
        }
        core.setTabDragging(id, false)
    }

    @objc private func nativeTabsMayHaveChanged() {
        guard !reconcileScheduled else { return }
        reconcileScheduled = true
        // Let AppKit finish the drag before comparing.
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.reconcileScheduled = false
            self.reconcileNativeTabs()
        }
    }

    /// Finds the first difference between the native tab bars and the core's windows and
    /// asks the core to move that tab. The core's layout change brings the native side in
    /// line, which triggers another (by then empty) pass.
    private func reconcileNativeTabs() {
        guard trackingTabWindow == nil else { return }
        func coreWindow(of window: NSWindow) -> UInt64? {
            tabID(of: window).flatMap { tab in
                groups.values.first { $0.layout?.tabs.contains { $0.id == tab } == true }?.id
            }
        }
        // Visit non-key groups before the key group so Merge All Windows moves other windows'
        // tabs into the key window that invoked it (and deterministically by id).
        let orderedGroups = groups.values.sorted {
            if $0.hasKeyWindow != $1.hasKeyWindow { return !$0.hasKeyWindow }
            return $0.id < $1.id
        }
        for group in orderedGroups {
            guard case .tabs = group.presentation, let layout = group.layout else { continue }
            let coreOrder = layout.tabs.map(\.id)
            for tab in coreOrder {
                guard let window = tabs[tab]?.window, window.isVisible else { continue }
                let native = window.tabbedWindows ?? [window]
                let others = native.filter { $0 !== window }.compactMap(coreWindow(of:))
                if others.isEmpty {
                    if coreOrder.count > 1 {
                        core.moveTab(tab, to: nil, index: 0) // dragged out on its own
                        return
                    }
                } else if !others.contains(group.id), let destination = others.first {
                    core.moveTab(tab, to: destination, index: native.firstIndex(of: window) ?? 0)
                    return
                }
            }
            guard let first = tabs[coreOrder[0]]?.window, let native = first.tabbedWindows else { continue }
            let nativeOrder = native.compactMap(tabID(of:)).filter(coreOrder.contains)
            guard nativeOrder.count == coreOrder.count,
                  let firstDifference = nativeOrder.indices.first(where: { nativeOrder[$0] != coreOrder[$0] }) else { continue }
            // A move in either direction shifts the intervening tabs. Removing the one
            // that moved makes the two orders match. For adjacent tabs prefer the selection.
            let selected = first.tabGroup?.selectedWindow.flatMap(tabID(of:))
            let candidates = [selected, nativeOrder[firstDifference], coreOrder[firstDifference]].compactMap { $0 }
            let moved = candidates.first { tab in
                coreOrder.filter { $0 != tab } == nativeOrder.filter { $0 != tab }
            } ?? nativeOrder[firstDifference]
            if let index = nativeOrder.firstIndex(of: moved) {
                core.moveTab(moved, to: group.id, index: index)
                return
            }
        }
    }

    /// URLs and files from links go to their default app (never in a smoke run).
    private func open(_ url: URL) {
        if FocusPolicy.isSmokeTest {
            attention.smokeLog.append("open \(url.absoluteString)")
            return
        }
        NSWorkspace.shared.open(url)
    }

    /// Finder shows a folder, or the folder of a file with the file selected (never in a smoke run).
    private func showInFinder(_ path: String, isFolder: Bool) {
        let url = URL(filePath: path)
        let folder = url.resolvingSymlinksInPath()
        // An app is a folder too: to open it starts it.
        let opens = isFolder && !NSWorkspace.shared.isFilePackage(atPath: folder.path(percentEncoded: false))
        if FocusPolicy.isSmokeTest {
            attention.smokeLog.append("\(opens ? "open" : "select") in Finder \(path)")
        } else if opens {
            NSWorkspace.shared.open(folder)
        } else {
            NSWorkspace.shared.activateFileViewerSelecting([url])
        }
    }

    /// The program of a link or the editor did not start: a sheet on the window of the pane (a
    /// second one waits for the first). A smoke run also logs it, and shows no modal alert.
    private func showProgramFailed(_ program: String, _ error: String, in window: NSWindow?) {
        showWarning("Cannot start \(program): \(error)", in: window)
    }

    /// Pasted or dropped files did not reach the machine of the pane.
    private func showFilesFailed(_ error: String, in window: NSWindow?) {
        showWarning("Cannot send the file: \(error)", in: window)
    }

    private func showWarning(_ text: String, in window: NSWindow?) {
        let alert = NSAlert()
        alert.messageText = text
        alert.alertStyle = .warning
        if FocusPolicy.isSmokeTest { attention.smokeLog.append(alert.messageText) }
        if let window {
            alert.beginSheetModal(for: window)
        } else if !FocusPolicy.isSmokeTest {
            alert.runModal()
        }
    }

    /// A new terminal could not start on `machine`. One sheet at a time: each press of New Tab
    /// sends the event again.
    private func showMachineUnreachable(_ machine: String, error: String?, in window: NSWindow?) {
        smokeLog("machine unreachable \(machine)")
        guard let window, window.attachedSheet == nil else { return }
        let alert = NSAlert()
        alert.messageText = "\(machine) does not answer"
        let base = "No terminal opened. pytty tries to connect again until the machine answers."
        alert.informativeText = error.map { "\($0)\n\n\(base)" } ?? base
        alert.alertStyle = .warning
        alert.beginSheetModal(for: window)
    }

    /// A program asks to read the clipboard (OSC 52): with `confirm`, ask first, on the window
    /// of the pane, which can be in a space that does not show.
    private func answerClipboardRead(_ pane: PaneID, primary: Bool, confirm: Bool) {
        let text = NSPasteboard.general.string(forType: .string)
        guard confirm else {
            core.answerClipboardRead(pane, primary: primary, text: text)
            return
        }
        let alert = NSAlert()
        alert.messageText = "Allow the program in \(core.panePlace(pane) ?? "this terminal") to read the clipboard?"
        alert.informativeText = "It asked for the clipboard's contents with OSC 52. Only allow programs you trust, "
            + "including over SSH. Set clipboard.osc52_read to always allow or deny."
        alert.addButton(withTitle: "Allow Once")
        alert.addButton(withTitle: "Deny")
        guard let window = questionWindow(for: pane), !FocusPolicy.isSmokeTest else {
            smokeLog("clipboard read: \(alert.messageText)")
            core.answerClipboardRead(pane, primary: primary, text: nil)
            return
        }
        alert.beginSheetModal(for: window) { [weak self] response in
            self?.core.answerClipboardRead(pane, primary: primary, text: response == .alertFirstButtonReturn ? text : nil)
        }
    }

    /// A file a program sent (OSC 1337 File, `inline=0`): a save panel in ~/Downloads, as a
    /// sheet on the pane's window. Nothing is written without the user choosing to.
    private func download(_ name: String, _ data: Data, from pane: PaneID) {
        // Only the last path component: the name comes from the program.
        let suggested = URL(fileURLWithPath: name).lastPathComponent
        // The pane can be in a tab or a space that does not show.
        let place = core.panePlace(pane).map { "in \($0)" } ?? "in the terminal"
        if FocusPolicy.isSmokeTest {
            attention.smokeLog.append("download \(suggested) \(data.count) bytes \(place)")
            return
        }
        let panel = NSSavePanel()
        panel.message = "A program \(place) sent \"\(suggested)\" (\(ByteCountFormatter.string(fromByteCount: Int64(data.count), countStyle: .file)))."
        panel.nameFieldStringValue = suggested.isEmpty ? "download" : suggested
        panel.directoryURL = FileManager.default.urls(for: .downloadsDirectory, in: .userDomainMask).first
        panel.canCreateDirectories = true
        let save = { (response: NSApplication.ModalResponse) in
            guard response == .OK, let url = panel.url else { return }
            do { try data.write(to: url) } catch { NSAlert(error: error).runModal() }
        }
        if let window = questionWindow(for: pane) { panel.beginSheetModal(for: window, completionHandler: save) }
        else { save(panel.runModal()) }
    }

    /// The `.toml` handler if there is one, else TextEdit (never in a smoke run).
    private func openInEditor(_ url: URL) {
        if FocusPolicy.isSmokeTest {
            attention.smokeLog.append("open in editor \(url.path(percentEncoded: false))")
            return
        }
        let workspace = NSWorkspace.shared
        if workspace.urlForApplication(toOpen: url) != nil {
            workspace.open(url)
        } else if let textEdit = workspace.urlForApplication(withBundleIdentifier: "com.apple.TextEdit") {
            workspace.open([url], withApplicationAt: textEdit, configuration: NSWorkspace.OpenConfiguration())
        }
    }
}
