import AppKit
import KukkaModel

extension NSPasteboard.PasteboardType {
    /// A pane dragged by its title bar: its core id. Private to the app.
    static let kukkaPane = NSPasteboard.PasteboardType("dev.kukka.pane")
}

/// What a pane's pin button shows (the core's `pin_pane` action state).
enum PinState: Equatable {
    /// The action is disabled for the pane (a tmux pane): no button, and it does not move.
    case unavailable
    case off
    /// This pane is the window's pinned one.
    case on
}

/// One pane as the layout places it: the terminal and, when the core says so
/// (`KukkaTabSnapshot.title_bars`), a title bar above it. The bar is inside the pane's
/// frame, so the terminal view is exactly the terminal's area: the grid, the find bar, the
/// dimming veil and the accessibility frames need to know nothing about it.
///
/// Also the drop target of panes dragged by their title bars.
final class PaneView: NSView {
    static let barHeight: CGFloat = 22

    let terminal: TerminalView
    private var titleBar: PaneTitleBar?
    private var dropHighlight: NSView?
    private(set) var title = ""
    private(set) var pin = PinState.unavailable
    private var isFocused = true

    init(terminal: TerminalView) {
        self.terminal = terminal
        super.init(frame: terminal.frame)
        addSubview(terminal)
        registerForDraggedTypes([.kukkaPane])
        tile()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    override var isFlipped: Bool { true }

    var showsTitleBar: Bool { titleBar != nil }
    var pinButton: NSButton? { titleBar?.pinButton }

    /// What the core says about the pane: whether it has a title bar, its title, its pin
    /// state.
    func update(titleBar shows: Bool, title: String, pin: PinState) {
        self.title = title
        self.pin = pin
        if shows, titleBar == nil {
            let bar = PaneTitleBar(terminal: terminal)
            addSubview(bar)
            titleBar = bar
            tile()
        } else if !shows, let bar = titleBar {
            bar.removeFromSuperview()
            titleBar = nil
            tile()
        }
        show()
    }

    /// The pane has its tab's focus (the bar of any other pane is dimmed).
    func setFocused(_ focused: Bool) {
        guard focused != isFocused else { return }
        isFocused = focused
        show()
    }

    /// The terminal's colours may have changed (theme, appearance, a program's OSC 11).
    func refreshColors() {
        show()
    }

    private func show() {
        titleBar?.show(title: title, pin: pin, focused: isFocused, background: terminal.backgroundRGB,
                       opacity: min(terminal.core.windowOpacity, 1))
    }

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        tile()
    }

    /// The layout is `tile`, not autoresizing.
    override func resizeSubviews(withOldSize oldSize: NSSize) {}

    private func tile() {
        let bar = titleBar == nil ? 0 : min(Self.barHeight, bounds.height)
        titleBar?.frame = NSRect(x: 0, y: 0, width: bounds.width, height: bar)
        terminal.frame = NSRect(x: 0, y: bar, width: bounds.width, height: bounds.height - bar)
    }

    // MARK: Dropping a dragged pane

    /// The side of this pane `source` would take if dropped at `point` (own coordinates), as
    /// the core decides it; nil when it cannot be dropped here: on itself, on the pinned
    /// pane, on a pane that does not move (tmux).
    func dropSide(for source: PaneID, at point: NSPoint) -> PaneSide? {
        guard source != terminal.pane, pin == .off else { return nil }
        return PaneSide.nearest(to: point, in: bounds.size)
    }

    /// Highlights the half `source` would take when dropped at `point`; nothing when it
    /// cannot be dropped here.
    @discardableResult
    func proposeDrop(of source: PaneID, at point: NSPoint) -> PaneSide? {
        guard let side = dropSide(for: source, at: point) else {
            endDrop()
            return nil
        }
        let highlight = dropHighlight ?? {
            let view = DropHighlightView()
            addSubview(view, positioned: .above, relativeTo: nil)
            dropHighlight = view
            return view
        }()
        highlight.frame = side.half(of: bounds).insetBy(dx: 2, dy: 2)
        return side
    }

    /// The frame of the drop highlight, if one is shown.
    var dropHighlightFrame: NSRect? { dropHighlight?.frame }

    func endDrop() {
        dropHighlight?.removeFromSuperview()
        dropHighlight = nil
    }

    /// Drops `source` at `point`: the core moves it to that side of this pane.
    @discardableResult
    func drop(_ source: PaneID, at point: NSPoint) -> Bool {
        defer { endDrop() }
        guard let side = dropSide(for: source, at: point) else { return false }
        return terminal.core.movePane(source, onto: terminal.pane, side: side)
    }

    private func draggedPane(_ info: NSDraggingInfo) -> PaneID? {
        guard info.draggingSource is PaneTitleBar,
              let raw = info.draggingPasteboard.string(forType: .kukkaPane).flatMap(UInt64.init) else { return nil }
        return PaneID(raw)
    }

    private func propose(_ info: NSDraggingInfo) -> NSDragOperation {
        guard let source = draggedPane(info),
              proposeDrop(of: source, at: convert(info.draggingLocation, from: nil)) != nil else { return [] }
        return .move
    }

    override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation { propose(sender) }
    override func draggingUpdated(_ sender: NSDraggingInfo) -> NSDragOperation { propose(sender) }
    override func draggingExited(_ sender: NSDraggingInfo?) { endDrop() }
    override func draggingEnded(_ sender: NSDraggingInfo) { endDrop() }

    override func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
        guard let source = draggedPane(sender) else { return false }
        return drop(source, at: convert(sender.draggingLocation, from: nil))
    }
}

/// The half of a pane a dragged pane would take.
private final class DropHighlightView: NSView {
    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        layer?.cornerRadius = 5
        layer?.borderWidth = 2
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    override var wantsUpdateLayer: Bool { true }

    override func updateLayer() {
        layer?.backgroundColor = NSColor.controlAccentColor.withAlphaComponent(0.25).cgColor
        layer?.borderColor = NSColor.controlAccentColor.withAlphaComponent(0.8).cgColor
    }

    /// Never in the way of the drag or of clicks.
    override func hitTest(_ point: NSPoint) -> NSView? { nil }
}

/// A pane's title bar: its title, a pin button (`pin_pane`) at the trailing end, and the
/// handle to drag the pane by. System font and colours on a shade of the terminal's own
/// background, in the appearance that background calls for (a dark theme under a light
/// system still gets light text).
final class PaneTitleBar: NSView, NSDraggingSource {
    private unowned let terminal: TerminalView
    let pinButton = NSButton()
    private var title = ""
    private var isFocused = true
    private var background: UInt32 = 0
    private var opacity = 1.0
    private var mouseDownAt: NSPoint?

    init(terminal: TerminalView) {
        self.terminal = terminal
        super.init(frame: .zero)
        pinButton.isBordered = false
        pinButton.imagePosition = .imageOnly
        pinButton.refusesFirstResponder = true
        pinButton.target = self
        pinButton.action = #selector(togglePin)
        pinButton.toolTip = "Show Pane in All Tabs"
        pinButton.setAccessibilityLabel("Show Pane in All Tabs")
        addSubview(pinButton)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    override var isFlipped: Bool { true }
    override var mouseDownCanMoveWindow: Bool { false }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    func show(title: String, pin: PinState, focused: Bool, background: UInt32, opacity: Double) {
        self.title = title
        self.isFocused = focused
        self.background = background
        self.opacity = opacity
        appearance = NSAppearance(named: Self.isDark(background) ? .darkAqua : .aqua)
        pinButton.isHidden = pin == .unavailable
        let symbol = NSImage(systemSymbolName: pin == .on ? "pin.fill" : "pin", accessibilityDescription: nil)?
            .withSymbolConfiguration(NSImage.SymbolConfiguration(pointSize: 10, weight: .regular))
        pinButton.image = symbol
        pinButton.contentTintColor = pin == .on ? .controlAccentColor : (focused ? .secondaryLabelColor : .tertiaryLabelColor)
        pinButton.setAccessibilityValue(pin == .on ? "on" : "off")
        needsDisplay = true
    }

    private static func isDark(_ rgb: UInt32) -> Bool {
        let (r, g, b) = (Double(rgb >> 16 & 0xff), Double(rgb >> 8 & 0xff), Double(rgb & 0xff))
        return 0.299 * r + 0.587 * g + 0.114 * b < 128
    }

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        let side = bounds.height
        pinButton.frame = NSRect(x: bounds.maxX - side - 2, y: 0, width: side, height: side)
    }

    override func draw(_ dirtyRect: NSRect) {
        // A shade off the terminal's background, so the bar reads as part of the pane.
        let dark = Self.isDark(background)
        let base = NSColor(srgbRed: CGFloat(background >> 16 & 0xff) / 255, green: CGFloat(background >> 8 & 0xff) / 255,
                           blue: CGFloat(background & 0xff) / 255, alpha: 1)
        (base.blended(withFraction: 0.07, of: dark ? .white : .black) ?? base).withAlphaComponent(opacity).setFill()
        bounds.fill()
        NSColor.separatorColor.setFill()
        NSRect(x: 0, y: bounds.maxY - 1, width: bounds.width, height: 1).fill()

        let style = NSMutableParagraphStyle()
        style.alignment = .center
        style.lineBreakMode = .byTruncatingTail
        let text = NSAttributedString(string: title, attributes: [
            .font: NSFont.systemFont(ofSize: NSFont.smallSystemFontSize),
            .foregroundColor: isFocused ? NSColor.labelColor : NSColor.tertiaryLabelColor,
            .paragraphStyle: style,
        ])
        // Centred in the bar, clear of the pin button on both sides.
        let inset = bounds.height + 6
        let height = text.size().height
        text.draw(with: NSRect(x: inset, y: ((bounds.height - 1 - height) / 2).rounded(), width: max(0, bounds.width - 2 * inset), height: height),
                  options: [.usesLineFragmentOrigin, .truncatesLastVisibleLine])
    }

    @objc private func togglePin() {
        terminal.core.perform("pin_pane", pane: terminal.pane)
    }

    /// The pane's context menu, as on the terminal.
    override func menu(for event: NSEvent) -> NSMenu? { terminal.contextMenu() }

    // MARK: Dragging the pane

    override func mouseDown(with event: NSEvent) {
        if window?.firstResponder !== terminal { window?.makeFirstResponder(terminal) }
        mouseDownAt = event.locationInWindow
    }

    override func mouseUp(with event: NSEvent) {
        mouseDownAt = nil
    }

    override func mouseDragged(with event: NSEvent) {
        // A pane that cannot be pinned cannot be moved either (tmux lays out its own).
        guard let from = mouseDownAt, !pinButton.isHidden,
              hypot(event.locationInWindow.x - from.x, event.locationInWindow.y - from.y) > 3 else { return }
        mouseDownAt = nil
        let item = NSPasteboardItem()
        item.setString("\(terminal.pane.raw)", forType: .kukkaPane)
        let dragged = NSDraggingItem(pasteboardWriter: item)
        dragged.setDraggingFrame(bounds, contents: dragImage())
        // Escape cancels the session (AppKit), and nothing is dropped.
        beginDraggingSession(with: [dragged], event: event, source: self)
    }

    private func dragImage() -> NSImage {
        let image = NSImage(size: bounds.size)
        if let rep = bitmapImageRepForCachingDisplay(in: bounds) {
            cacheDisplay(in: bounds, to: rep)
            image.addRepresentation(rep)
        }
        return image
    }

    func draggingSession(_ session: NSDraggingSession, sourceOperationMaskFor context: NSDraggingContext) -> NSDragOperation {
        // Panes go to other panes of this app only.
        context == .withinApplication ? .move : []
    }
}
