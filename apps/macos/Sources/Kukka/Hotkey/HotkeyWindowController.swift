import AppKit

/// Dropdown ("quake") terminal toggled by a global shortcut: slides down from the top of
/// the screen with the pointer, floats over full-screen apps and every Space, and slides
/// away when it loses focus, handing focus back to the previous app.
final class HotkeyWindowController {
    private let windows: TerminalWindows
    private let panel: NSWindow = HotkeyPanel()
    /// The core window shown in the panel; reopened if its shell exited.
    private var coreWindow: UInt64 = 0
    private var previousApp: NSRunningApplication?
    private var animating = false
    private var resignObserver: NSObjectProtocol?

    /// Fraction of the screen height the window covers.
    var heightFraction: CGFloat = 0.4

    init(windows: TerminalWindows) {
        self.windows = windows
        resignObserver = NotificationCenter.default.addObserver(
            forName: NSWindow.didResignKeyNotification, object: panel, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.hide() }
        }
    }

    isolated deinit {
        if let resignObserver { NotificationCenter.default.removeObserver(resignObserver) }
    }

    var isVisible: Bool { panel.isVisible }

    func toggle() {
        if panel.isVisible, panel.isKeyWindow { hide() } else { show() }
    }

    func show() {
        guard !animating else { return }
        let screen = NSScreen.screens.first { NSMouseInRect(NSEvent.mouseLocation, $0.frame, false) } ?? NSScreen.main
        guard let screen else { return }
        if !NSApp.isActive { previousApp = NSWorkspace.shared.frontmostApplication }
        if windows.groups[coreWindow] == nil {
            windows.pendingPanel = panel
            coreWindow = windows.core.openWindow()
        }

        let visible = screen.visibleFrame
        let height = (screen.frame.height * heightFraction).rounded()
        let target = NSRect(x: visible.minX, y: visible.maxY - height, width: visible.width, height: height)
        if !panel.isVisible {
            panel.setFrame(target.offsetBy(dx: 0, dy: height), display: false)
        }
        FocusPolicy.show(panel)
        FocusPolicy.activate()
        animate(to: target) { [weak self] in
            guard let self, let group = self.windows.groups[self.coreWindow],
                  let pane = group.focusedPane, let view = self.windows.view(for: pane) else { return }
            self.panel.makeFirstResponder(view)
        }
    }

    func hide() {
        guard panel.isVisible, !animating else { return }
        let frame = panel.frame
        animate(to: frame.offsetBy(dx: 0, dy: frame.height)) { [weak self] in
            guard let self else { return }
            self.panel.orderOut(nil)
            if let app = self.previousApp, app != NSRunningApplication.current {
                FocusPolicy.activate(app)
            }
            self.previousApp = nil
        }
    }

    private func animate(to frame: NSRect, completion: @escaping @MainActor () -> Void) {
        animating = true
        NSAnimationContext.runAnimationGroup { context in
            context.duration = 0.18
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
}
