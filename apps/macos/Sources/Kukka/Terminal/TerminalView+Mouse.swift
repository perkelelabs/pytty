import AppKit
import KukkaModel

extension TerminalView {
    /// Event location in physical pixels from the top-left corner (the view is flipped).
    func pixelPosition(_ event: NSEvent) -> CGPoint {
        convertToBacking(convert(event.locationInWindow, from: nil))
    }

    private func send(_ event: NSEvent, _ action: MouseButtonEvent.Action, _ button: MouseButton) -> Bool {
        surface.mouseButton(MouseButtonEvent(
            action: action,
            button: button,
            position: pixelPosition(event),
            mods: Modifiers(event.modifierFlags),
            clickCount: max(1, event.clickCount)))
    }

    override func mouseDown(with event: NSEvent) {
        if window?.firstResponder !== self { window?.makeFirstResponder(self) }
        _ = send(event, .press, .left)
    }

    override func mouseUp(with event: NSEvent) { _ = send(event, .release, .left) }

    override func rightMouseDown(with event: NSEvent) {
        // With mouse reporting on, the program gets the click; otherwise the context menu.
        if !send(event, .press, .right) { super.rightMouseDown(with: event) }
    }

    override func rightMouseUp(with event: NSEvent) { _ = send(event, .release, .right) }

    override func otherMouseDown(with event: NSEvent) { _ = send(event, .press, Self.button(event)) }
    override func otherMouseUp(with event: NSEvent) { _ = send(event, .release, Self.button(event)) }

    private static func button(_ event: NSEvent) -> MouseButton {
        event.buttonNumber == 2 ? .middle : .other(event.buttonNumber + 1)
    }

    override func mouseMoved(with event: NSEvent) {
        surface.mouseMoved(to: pixelPosition(event), mods: Modifiers(event.modifierFlags))
    }

    override func mouseDragged(with event: NSEvent) { mouseMoved(with: event) }
    override func rightMouseDragged(with event: NSEvent) { mouseMoved(with: event) }
    override func otherMouseDragged(with event: NSEvent) { mouseMoved(with: event) }

    override func scrollWheel(with event: NSEvent) {
        let momentum: ScrollEvent.Momentum = switch event.momentumPhase {
        case .began: .began
        case .changed, .stationary: .changed
        case .ended, .cancelled: .ended
        default: .none
        }
        surface.scroll(ScrollEvent(
            dx: event.scrollingDeltaX,
            dy: event.scrollingDeltaY,
            precise: event.hasPreciseScrollingDeltas,
            momentum: momentum,
            position: pixelPosition(event),
            mods: Modifiers(event.modifierFlags)))
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        let menu = NSMenu()
        menu.addItem(withTitle: "Copy", action: #selector(copy(_:)), keyEquivalent: "")
        menu.addItem(withTitle: "Paste", action: #selector(paste(_:)), keyEquivalent: "")
        menu.addItem(.separator())
        menu.addItem(withTitle: "Split Right", action: #selector(TerminalWindowController.splitRight(_:)), keyEquivalent: "")
        menu.addItem(withTitle: "Split Down", action: #selector(TerminalWindowController.splitDown(_:)), keyEquivalent: "")
        menu.addItem(.separator())
        menu.addItem(withTitle: "Clear Buffer", action: #selector(clearBuffer(_:)), keyEquivalent: "")
        menu.addItem(withTitle: "Close", action: #selector(TerminalWindowController.closeFocusedPane(_:)), keyEquivalent: "")
        return menu
    }
}
