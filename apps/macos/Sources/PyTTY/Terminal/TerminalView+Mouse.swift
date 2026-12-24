import AppKit
import PyTTYCore

extension TerminalView {
    /// Surface pixels from the top-left corner of the event's position.
    func pixelPosition(_ event: NSEvent) -> CGPoint {
        pixelPosition(of: convert(event.locationInWindow, from: nil))
    }

    /// Surface pixels from the top-left corner. Not `convertToBacking`: backing
    /// coordinates are never flipped, the view is.
    func pixelPosition(of point: NSPoint) -> CGPoint {
        let scale = window?.backingScaleFactor ?? layer?.contentsScale ?? 1
        return CGPoint(x: point.x * scale, y: point.y * scale)
    }

    @discardableResult
    private func sendMouse(_ event: NSEvent, _ action: PyTTYMouseAction, _ button: PyTTYMouseButton) -> PyTTYMouseOutcome {
        let p = pixelPosition(event)
        var e = PyTTYMouseEvent(action: action, button: button, mods: event.modifierFlags.pyttyMods,
                                x: Float(p.x), y: Float(p.y))
        let outcome = pytty_app_mouse(core.handle, pane.raw, &e)
        if outcome == PY_TTY_MOUSE_OUTCOME_SELECTION { startSelectionAutoscroll() }
        return outcome
    }

    /// A selection drag left the pointer above or below the pane: the core scrolls on a
    /// timer, as the pointer standing still there sends no events. The timer stops when a
    /// tick says so (button up, pointer back inside), at the release and at teardown.
    private func startSelectionAutoscroll() {
        guard autoscrollTimer == nil, pytty_app_selection_autoscrolling(core.handle, pane.raw) else { return }
        let interval = Double(PYTTY_SELECTION_AUTOSCROLL_INTERVAL_MS) / 1000
        let timer = Timer(timeInterval: interval, repeats: true) { [weak self] timer in
            let keep = MainActor.assumeIsolated { self?.selectionAutoscrollTick() ?? false }
            if !keep { timer.invalidate() }
        }
        // Common modes: keeps ticking while AppKit tracks the mouse in a modal loop.
        RunLoop.main.add(timer, forMode: .common)
        autoscrollTimer = timer
    }

    private func selectionAutoscrollTick() -> Bool {
        let keep = pytty_app_selection_autoscroll_tick(core.handle, pane.raw)
        if !keep { autoscrollTimer = nil }
        return keep
    }

    func stopSelectionAutoscroll() {
        autoscrollTimer?.invalidate()
        autoscrollTimer = nil
    }

    override func mouseDown(with event: NSEvent) {
        AppDelegate.shared.windows.insertPath?.closeNote()
        takeFocus()
        // Cmd-click opens the link under the pointer instead of starting a selection.
        if event.modifierFlags.contains(.command), core.openLink(pane, at: pixelPosition(event)) { return }
        sendMouse(event, PY_TTY_MOUSE_ACTION_PRESS, PY_TTY_MOUSE_BUTTON_LEFT)
    }

    override func mouseUp(with event: NSEvent) {
        stopSelectionAutoscroll()
        sendMouse(event, PY_TTY_MOUSE_ACTION_RELEASE, PY_TTY_MOUSE_BUTTON_LEFT)
    }

    override func rightMouseDown(with event: NSEvent) {
        // With mouse reporting on, the program gets the click; otherwise the context menu.
        if sendMouse(event, PY_TTY_MOUSE_ACTION_PRESS, PY_TTY_MOUSE_BUTTON_RIGHT) == PY_TTY_MOUSE_OUTCOME_IGNORED {
            super.rightMouseDown(with: event)
        }
    }

    override func rightMouseUp(with event: NSEvent) { sendMouse(event, PY_TTY_MOUSE_ACTION_RELEASE, PY_TTY_MOUSE_BUTTON_RIGHT) }
    override func otherMouseDown(with event: NSEvent) { sendMouse(event, PY_TTY_MOUSE_ACTION_PRESS, Self.button(event)) }
    override func otherMouseUp(with event: NSEvent) { sendMouse(event, PY_TTY_MOUSE_ACTION_RELEASE, Self.button(event)) }

    private static func button(_ event: NSEvent) -> PyTTYMouseButton {
        switch event.buttonNumber {
        case 3: PY_TTY_MOUSE_BUTTON_BACK
        case 4: PY_TTY_MOUSE_BUTTON_FORWARD
        default: PY_TTY_MOUSE_BUTTON_MIDDLE
        }
    }

    override func mouseMoved(with event: NSEvent) {
        lastPointer = pixelPosition(event)
        updateHover(commandHeld: event.modifierFlags.contains(.command))
        sendMouse(event, PY_TTY_MOUSE_ACTION_MOTION, PY_TTY_MOUSE_BUTTON_NONE)
    }

    override func mouseExited(with event: NSEvent) {
        lastPointer = nil
        core.setHover(pane, at: .zero, held: false)
    }

    /// Links are underlined (and the pointer becomes a hand) only while Cmd is held.
    func updateHover(commandHeld: Bool) {
        guard let p = lastPointer else { return }
        core.setHover(pane, at: p, held: commandHeld)
        pointerShape().set()
    }

    /// The pointer the core asks for: hand over a link, the program's (OSC 22), the arrow
    /// while the program has mouse reporting on, else I-beam.
    func pointerShape() -> NSCursor {
        switch core.mouseShape(pane) {
        case PY_TTY_MOUSE_SHAPE_POINTER: .pointingHand
        case PY_TTY_MOUSE_SHAPE_DEFAULT, PY_TTY_MOUSE_SHAPE_WAIT, PY_TTY_MOUSE_SHAPE_PROGRESS, PY_TTY_MOUSE_SHAPE_HELP: .arrow
        case PY_TTY_MOUSE_SHAPE_CROSSHAIR: .crosshair
        case PY_TTY_MOUSE_SHAPE_NOT_ALLOWED: .operationNotAllowed
        case PY_TTY_MOUSE_SHAPE_GRAB: .openHand
        case PY_TTY_MOUSE_SHAPE_GRABBING, PY_TTY_MOUSE_SHAPE_MOVE: .closedHand
        case PY_TTY_MOUSE_SHAPE_COL_RESIZE: .resizeLeftRight
        case PY_TTY_MOUSE_SHAPE_ROW_RESIZE: .resizeUpDown
        default: .iBeam
        }
    }
    override func mouseDragged(with event: NSEvent) { sendMouse(event, PY_TTY_MOUSE_ACTION_MOTION, PY_TTY_MOUSE_BUTTON_LEFT) }
    override func rightMouseDragged(with event: NSEvent) { sendMouse(event, PY_TTY_MOUSE_ACTION_MOTION, PY_TTY_MOUSE_BUTTON_RIGHT) }
    override func otherMouseDragged(with event: NSEvent) { sendMouse(event, PY_TTY_MOUSE_ACTION_MOTION, Self.button(event)) }

    override func scrollWheel(with event: NSEvent) {
        // The core takes lines (negative: up into history) and keeps the fractions.
        // Trackpads report points, wheel mice report lines.
        let dy = event.scrollingDeltaY
        guard dy != 0 else { return }
        let lines = event.hasPreciseScrollingDeltas ? dy / (Double(metrics?.cell_height ?? 34) / scale) : dy
        pytty_app_scroll(core.handle, pane.raw, -lines)
    }

    override func menu(for event: NSEvent) -> NSMenu? { contextMenu() }

    /// The pane's context menu (right click on the terminal or on its title bar): core
    /// actions on this pane, enabled and checked as the core says (`validateMenuItem`).
    func contextMenu() -> NSMenu {
        let menu = NSMenu()
        for (title, id) in [("Copy", "copy"), ("Copy Last Command and Output", "copy_last_command"),
                            ("Paste", "paste"), ("", ""), ("Split Right", "split:right"),
                            ("Split Down", "split:down"), ("Zoom Pane", "toggle_zoom"),
                            ("Zoom Pane Group", "zoom_pane_group"),
                            ("Show Pane in All Tabs", "pin_pane"), ("", ""), ("Clear Scrollback", "clear_scrollback"),
                            ("Close Pane", "close_pane")] {
            guard !id.isEmpty else {
                menu.addItem(.separator())
                continue
            }
            let item = NSMenuItem(title: title, action: #selector(performCoreAction(_:)), keyEquivalent: "")
            item.representedObject = id
            // This pane, whichever has the keyboard.
            item.target = self
            menu.addItem(item)
        }
        return menu
    }

    /// The broadcast chooser (the broadcast shortcut held down, `PY_TTY_UI_BROADCAST_CHOOSER`):
    /// which rows, their titles, check marks and enabled state are the core's; picking one
    /// performs it on this pane.
    func broadcastChooser() -> NSMenu {
        let menu = NSMenu()
        menu.autoenablesItems = false
        for choice in core.broadcastChoices(pane) {
            guard let choice else {
                menu.addItem(.separator())
                continue
            }
            let item = NSMenuItem(title: choice.title, action: #selector(performCoreAction(_:)), keyEquivalent: "")
            item.representedObject = choice.id
            item.target = self
            item.state = choice.checked ? .on : .off
            item.isEnabled = choice.enabled
            menu.addItem(item)
        }
        return menu
    }

    /// Where the chooser opens: under the text cursor, or mid-pane before the first frame.
    var chooserOrigin: NSPoint {
        guard let m = metrics else { return NSPoint(x: bounds.midX, y: bounds.midY) }
        return NSPoint(x: Double(m.cursor_x) / scale, y: Double(m.cursor_y + m.cell_height) / scale)
    }
}
