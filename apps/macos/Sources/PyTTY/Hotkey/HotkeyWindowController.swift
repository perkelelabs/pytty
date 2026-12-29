import AppKit
import PyTTYModel

/// Dropdown ("quake") terminal toggled by a global shortcut, configured by `[hotkey]`:
/// slides in from a screen edge (or appears centred / full screen) on the chosen screen,
/// can float over full-screen apps on every Space, and hides when it loses focus, handing
/// focus back to the previous app.
final class HotkeyWindowController {
    private let windows: TerminalWindows
    private let panel: NSWindow = HotkeyPanel()
    /// The core window shown in the panel; reopened if its shell exited.
    private var coreWindow: UInt64 = 0
    private var previousApp: NSRunningApplication?
    private var animating = false
    private var resignObserver: NSObjectProtocol?
    private var screensObserver: NSObjectProtocol?
    /// Where it slides back to when hidden.
    private var hiddenFrame = NSRect.zero

    init(windows: TerminalWindows) {
        self.windows = windows
        // Also when the Insert Path list, a child panel that takes the keyboard from it, loses it.
        resignObserver = NotificationCenter.default.addObserver(
            forName: NSWindow.didResignKeyNotification, object: nil, queue: .main
        ) { [weak self] note in
            nonisolated(unsafe) let window = note.object
            MainActor.assumeIsolated {
                guard let self, window as? NSWindow === self.panel || window is InsertPathPanel else { return }
                // Once AppKit gave the keyboard to the next window: the panel stays while it or
                // its list has it.
                DispatchQueue.main.async { [weak self] in
                    guard let self, self.core.configBool("hotkey.hide_on_focus_loss") != false,
                          NSApp.keyWindow.map({ $0 !== self.panel && $0.parent !== self.panel }) ?? true else { return }
                    self.hide()
                }
            }
        }
        // Another screen layout, resolution or Dock: the frame changes with the work area.
        screensObserver = NotificationCenter.default.addObserver(
            forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.refreshFrame() }
        }
    }

    isolated deinit {
        if let resignObserver { NotificationCenter.default.removeObserver(resignObserver) }
        if let screensObserver { NotificationCenter.default.removeObserver(screensObserver) }
    }

    var isVisible: Bool { panel.isVisible }
    /// The core window of the panel (0 before it opened); debug steps aim at it.
    var coreWindowID: UInt64 { coreWindow }
    private var core: Core { windows.core }

    /// `hotkey.screen`: the screen with the pointer, with the focused window, or the primary.
    private var targetScreen: NSScreen? {
        switch core.configString("hotkey.screen") {
        case "focused": NSApp.keyWindow?.screen ?? NSScreen.main
        case "primary": NSScreen.screens.first
        default: NSScreen.screens.first { NSMouseInRect(NSEvent.mouseLocation, $0.frame, false) } ?? NSScreen.main
        }
    }

    /// Hides a panel that has the keyboard, or whose Insert Path list (a child) has it.
    func toggle() {
        if panel.isVisible, panel.isKeyWindow || NSApp.keyWindow?.parent === panel { hide() } else { show() }
    }

    func show() {
        guard !animating else { return }
        guard let screen = targetScreen else { return }
        if !NSApp.isActive { previousApp = NSWorkspace.shared.frontmostApplication }
        if windows.groups[coreWindow] == nil {
            windows.pendingPanel = panel
            coreWindow = core.openHotkeyWindow()
            guard coreWindow != 0 else {
                windows.pendingPanel = nil
                return
            }
        }

        panel.collectionBehavior = core.configBool("hotkey.all_workspaces") != false
            ? [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle] : [.moveToActiveSpace, .ignoresCycle]
        let (target, hidden) = placement(on: screen)
        hiddenFrame = hidden
        // A panel that is visible (but not key) on another screen jumps to this one: it
        // never slides from its old screen to the new one.
        let jumps = panel.isVisible && !screen.frame.contains(NSPoint(x: panel.frame.midX, y: panel.frame.midY))
        if !panel.isVisible || jumps {
            panel.setFrame(jumps ? target : hidden, display: false)
        }
        FocusPolicy.show(panel)
        FocusPolicy.activate()
        core.setHotkeyWindowShown(true)
        animate(to: target) { [weak self] in
            guard let self else { return }
            // The zoom or the config may have changed while it slid.
            self.refreshFrame()
            guard let group = self.windows.groups[self.coreWindow],
                  let pane = group.focusedPane, let view = self.windows.view(for: pane) else { return }
            self.panel.makeFirstResponder(view)
        }
    }

    /// The frame when shown on `screen` by the core's rule (ADR 0001), and the frame it
    /// slides from. The core wants the rectangles with the origin at the top left of the
    /// primary screen; AppKit has them at the bottom left.
    private func placement(on screen: NSScreen) -> (shown: NSRect, hidden: NSRect) {
        let primaryHeight = NSScreen.screens.first?.frame.height ?? screen.frame.height
        func flip(_ r: NSRect) -> NSRect { HotkeyGeometry.flip(r, primaryHeight: primaryHeight) }
        let shown = flip(core.hotkeyFrame(
            window: coreWindow, work: flip(screen.visibleFrame), screen: flip(screen.frame),
            scale: screen.backingScaleFactor))
        let hidden = HotkeyGeometry.hidden(
            of: shown, position: core.configString("hotkey.position") ?? "top",
            others: NSScreen.screens.filter { $0 != screen }.map(\.frame))
        return (shown, hidden)
    }

    /// Places the panel again while it shows: after a config reload, a zoom of the panel
    /// or another screen layout. A panel that is hidden gets its frame at the next show.
    func refreshFrame() {
        guard panel.isVisible, !animating, windows.groups[coreWindow] != nil,
              let screen = panel.screen ?? targetScreen else { return }
        let (target, hidden) = placement(on: screen)
        hiddenFrame = hidden
        if panel.frame != target { panel.setFrame(target, display: true) }
    }

    /// The core closed the hotkey window (its last shell exited).
    func windowDidClose() {
        coreWindow = 0
        core.setHotkeyWindowShown(false)
    }

    /// The core window `window` (0: any) changed what the frame depends on.
    func frameInputsChanged(window: UInt64) {
        if window == 0 || window == coreWindow { refreshFrame() }
    }

    func hide() {
        guard panel.isVisible, !animating else { return }
        core.setHotkeyWindowShown(false)
        animate(to: hiddenFrame == .zero ? panel.frame : hiddenFrame) { [weak self] in
            guard let self else { return }
            self.panel.orderOut(nil)
            if let app = self.previousApp, app != NSRunningApplication.current {
                FocusPolicy.activate(app)
            }
            self.previousApp = nil
        }
    }

    private func animate(to frame: NSRect, completion: @escaping @MainActor () -> Void) {
        // No slide where there is nothing to slide (centre, full screen, a shared edge).
        guard frame != panel.frame else { return completion() }
        animating = true
        NSAnimationContext.runAnimationGroup { context in
            context.duration = (core.configNumber("hotkey.animation_ms") ?? 150) / 1000
            context.timingFunction = CAMediaTimingFunction(name: .easeOut)
            panel.animator().setFrame(frame, display: true)
        } completionHandler: { [weak self] in
            MainActor.assumeIsolated {
                self?.animating = false
                completion()
            }
        }
    }
}

/// Borderless, non-activating panel that can still take keyboard focus.
private final class HotkeyPanel: NSPanel {
    init() {
        super.init(
            contentRect: NSRect(x: 0, y: 0, width: 800, height: 400),
            styleMask: [.borderless, .nonactivatingPanel, .resizable],
            backing: .buffered,
            defer: false)
        level = .floating
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
        tabbingMode = .disallowed
        isMovable = false
        hidesOnDeactivate = false
        backgroundColor = NSColor(white: 0.08, alpha: 1)
        hasShadow = true
        isRestorable = false
        isExcludedFromWindowsMenu = true
    }

    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { true }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        swallowsHeldShortcut(event) || sendsSequenceKey(event) || sendsControlKey(event)
            || super.performKeyEquivalent(with: event)
    }
}
