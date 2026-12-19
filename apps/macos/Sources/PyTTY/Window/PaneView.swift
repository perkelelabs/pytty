import AppKit
import PyTTYModel

extension NSPasteboard.PasteboardType {
    /// A pane dragged by its title bar: its core id. Private to the app.
    static let pyttyPane = NSPasteboard.PasteboardType("com.perkelelabs.pytty.pane")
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
/// (`PyTTYTabSnapshot.title_bars`), a title bar above it. The bar is inside the pane's
/// frame, so the terminal view is exactly the terminal's area: the grid, the find bar, the
/// dimming veil and the accessibility frames need to know nothing about it.
///
/// Also the drop target of panes dragged by their title bars.
final class PaneView: NSView {
    static let barHeight: CGFloat = 22

    let terminal: TerminalView
    private var titleBar: PaneTitleBar?
    private var composer: ComposerView?
    private var dropHighlight: NSView?
    private(set) var title = ""
    private(set) var pin = PinState.unavailable
    private(set) var collapsed: SplitAxis?
    private var isFocused = true

    init(terminal: TerminalView) {
        self.terminal = terminal
        super.init(frame: terminal.frame)
        addSubview(terminal)
        registerForDraggedTypes([.pyttyPane])
        tile()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    override var isFlipped: Bool { true }

    var showsTitleBar: Bool { titleBar != nil }
    var pinButton: NSButton? { titleBar?.pinButton }
    /// Thickness of the title bar (height for horizontal bars, width for vertical strips).
    var barDisplayHeight: CGFloat {
        guard let titleBar else { return 0 }
        return collapsed == .horizontal ? titleBar.frame.width : titleBar.frame.height
    }

    /// What the core says about the pane: whether it has a title bar, whether zoom collapsed
    /// it to a thin strip, its title, its pin state.
    func update(titleBar shows: Bool, collapsed: SplitAxis? = nil, title: String, pin: PinState) {
        self.title = title
        self.pin = pin
        let changedCollapse = self.collapsed != collapsed
        self.collapsed = collapsed
        let wantBar = shows || collapsed != nil
        if wantBar, titleBar == nil {
            let bar = PaneTitleBar(terminal: terminal)
            addSubview(bar)
            titleBar = bar
            tile()
        } else if !wantBar, let bar = titleBar {
            bar.removeFromSuperview()
            titleBar = nil
            tile()
        } else if changedCollapse {
            tile()
        }
        terminal.isHidden = collapsed != nil
        syncComposer(core: terminal.core)
        show()
    }

    func toggleComposer(core: Core) {
        let pane = terminal.pane
        let open = core.composerOpen(pane: pane)
        let composerFocused = composer.map { window?.firstResponder === $0.textView } ?? false
        if !open {
            core.setComposerOpen(true, pane: pane)
            syncComposer(core: core)
            composer?.focusEditor()
        } else if !composerFocused && window?.firstResponder is TerminalView {
            syncComposer(core: core)
            composer?.focusEditor()
        } else {
            core.setComposerOpen(false, pane: pane)
            syncComposer(core: core)
            window?.makeFirstResponder(terminal)
        }
    }

    func syncComposer(core: Core) {
        let pane = terminal.pane
        let open = collapsed == nil && core.composerOpen(pane: pane)
        if open {
            let view = composer ?? {
                let comp = ComposerView()
                comp.onChange = { [weak core] text in
                    core?.setComposerDraft(text, pane: pane)
                }
                comp.onSend = { [weak self, weak core] submit in
                    guard let self, let core else { return }
                    let text = self.composer?.text ?? ""
                    guard !text.isEmpty else { return }
                    core.sendComposer(text, pane: pane, submit: submit)
                    self.syncComposer(core: core)
                    self.window?.makeFirstResponder(self.terminal)
                }
                comp.onClose = { [weak self, weak core] in
                    guard let self, let core else { return }
                    core.setComposerOpen(false, pane: pane)
                    self.syncComposer(core: core)
                    self.window?.makeFirstResponder(self.terminal)
                }
                comp.onHeightChange = { [weak self] _ in
                    self?.tile()
                }
                addSubview(comp)
                composer = comp
                return comp
            }()
            let draft = core.composerDraft(pane: pane)
            if view.text != draft { view.text = draft }
            if view.isHidden {
                view.isHidden = false
                tile()
            }
        } else if let view = composer, !view.isHidden {
            view.isHidden = true
            tile()
        }
    }

    /// The pane has its tab's focus (the bar of any other pane is dimmed).
    func setFocused(_ focused: Bool) {
        guard focused != isFocused else { return }
        isFocused = focused
        show()
    }

    /// The terminal's colours may have changed (theme, appearance, a program's OSC 11).
    func refreshColors(background: UInt32? = nil) {
        show(background: background)
    }

    private func show(background: UInt32? = nil) {
        titleBar?.show(title: title, pin: pin, focused: isFocused, collapsed: collapsed,
                       background: background ?? terminal.backgroundRGB, opacity: min(terminal.core.windowOpacity, 1))
    }

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        tile()
    }

    /// The layout is `tile`, not autoresizing.
    override func resizeSubviews(withOldSize oldSize: NSSize) {}

    private func tile() {
        if collapsed != nil {
            // Keep the terminal hidden at its pre-collapse frame so its PTY is not resized
            // down to a 1-row / 1-column sliver while collapsed.
            titleBar?.frame = bounds
            return
        }
        let bar = titleBar == nil ? 0 : min(Self.barHeight, bounds.height)
        titleBar?.frame = NSRect(x: 0, y: 0, width: bounds.width, height: bar)
        let comp = (composer != nil && composer?.isHidden == false)
            ? min(composer!.currentHeight, max(0, bounds.height - bar - 40)) : 0
        let termH = max(0, bounds.height - bar - comp)
        terminal.frame = NSRect(x: 0, y: bar, width: bounds.width, height: termH)
        composer?.frame = NSRect(x: 0, y: bar + termH, width: bounds.width, height: comp)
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
              let raw = info.draggingPasteboard.string(forType: .pyttyPane).flatMap(UInt64.init) else { return nil }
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
    private var pin = PinState.unavailable
    private var isFocused = true
    private var collapsed: SplitAxis?
    private var background: UInt32 = 0
    private var opacity = 1.0
    private var mouseDownAt: NSPoint?
    private var pressedCollapsed = false
    private var ignoreNextDoubleClick = false
    private var hovered = false
    private var hoverArea: NSTrackingArea?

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

    func show(title: String, pin: PinState, focused: Bool, collapsed: SplitAxis? = nil,
              background: UInt32, opacity: Double) {
        self.title = title
        self.pin = pin
        self.isFocused = focused
        self.collapsed = collapsed
        self.background = background
        self.opacity = opacity
        appearance = NSAppearance(named: Self.isDark(background) ? .darkAqua : .aqua)
        updatePinVisibility()
        let symbol = NSImage(systemSymbolName: pin == .on ? "pin.fill" : "pin", accessibilityDescription: nil)?
            .withSymbolConfiguration(NSImage.SymbolConfiguration(pointSize: 10, weight: .regular))
        pinButton.image = symbol
        pinButton.contentTintColor = pin == .on ? .controlAccentColor : (focused ? .secondaryLabelColor : .tertiaryLabelColor)
        pinButton.setAccessibilityValue(pin == .on ? "on" : "off")
        toolTip = collapsed != nil && !title.isEmpty ? title : nil
        needsDisplay = true
    }

    private func updatePinVisibility() {
        let side = min(bounds.height, PaneView.barHeight)
        pinButton.isHidden = pin == .unavailable || collapsed == .horizontal || bounds.width < side + 24
    }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let hoverArea { removeTrackingArea(hoverArea) }
        let area = NSTrackingArea(rect: bounds, options: [.mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect],
                                  owner: self, userInfo: nil)
        addTrackingArea(area)
        hoverArea = area
    }

    override func mouseEntered(with event: NSEvent) {
        hovered = true
        if collapsed != nil { needsDisplay = true }
    }

    override func mouseExited(with event: NSEvent) {
        hovered = false
        if collapsed != nil { needsDisplay = true }
    }

    private static func isDark(_ rgb: UInt32) -> Bool {
        let (r, g, b) = (Double(rgb >> 16 & 0xff), Double(rgb >> 8 & 0xff), Double(rgb & 0xff))
        return 0.299 * r + 0.587 * g + 0.114 * b < 128
    }

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        let side = min(bounds.height, PaneView.barHeight)
        pinButton.frame = NSRect(x: bounds.maxX - side - 2, y: ((bounds.height - side) / 2).rounded(),
                                 width: side, height: side)
        updatePinVisibility()
    }

    override func draw(_ dirtyRect: NSRect) {
        // A shade off the terminal's background, so the bar reads as part of the pane.
        let dark = Self.isDark(background)
        let base = NSColor(srgbRed: CGFloat(background >> 16 & 0xff) / 255, green: CGFloat(background >> 8 & 0xff) / 255,
                           blue: CGFloat(background & 0xff) / 255, alpha: 1)
        let fraction: CGFloat = collapsed != nil ? (hovered ? 0.12 : 0.04) : 0.07
        (base.blended(withFraction: fraction, of: dark ? .white : .black) ?? base).withAlphaComponent(opacity).setFill()
        bounds.fill()
        if collapsed == nil {
            NSColor.separatorColor.setFill()
            NSRect(x: 0, y: bounds.maxY - 1, width: bounds.width, height: 1).fill()
        }

        let style = NSMutableParagraphStyle()
        style.alignment = .center
        style.lineBreakMode = .byTruncatingTail
        let text = NSAttributedString(string: title, attributes: [
            .font: NSFont.systemFont(ofSize: NSFont.smallSystemFontSize),
            .foregroundColor: isFocused ? NSColor.labelColor : NSColor.tertiaryLabelColor,
            .paragraphStyle: style,
        ])
        if collapsed == .horizontal {
            // Vertical collapsed strip: draw title rotated -90 deg (reads bottom-to-top).
            let pad: CGFloat = 8
            let avail = max(0, bounds.height - 2 * pad)
            guard avail > 0, let ctx = NSGraphicsContext.current?.cgContext else { return }
            let height = text.size().height
            ctx.saveGState()
            ctx.translateBy(x: ((bounds.width - height) / 2).rounded(), y: bounds.height - pad)
            ctx.rotate(by: -.pi / 2)
            text.draw(with: NSRect(x: 0, y: 0, width: avail, height: height),
                      options: [.usesLineFragmentOrigin, .truncatesLastVisibleLine])
            ctx.restoreGState()
            return
        }
        // Centred in the bar, clear of the pin button on both sides when shown.
        let inset: CGFloat = pinButton.isHidden ? 6 : min(bounds.height, PaneView.barHeight) + 6
        let height = text.size().height
        let barBottom = collapsed == nil ? bounds.height - 1 : bounds.height
        text.draw(with: NSRect(x: inset, y: ((barBottom - height) / 2).rounded(),
                               width: max(0, bounds.width - 2 * inset), height: height),
                  options: [.usesLineFragmentOrigin, .truncatesLastVisibleLine])
    }

    @objc private func togglePin() {
        terminal.core.perform("pin_pane", pane: terminal.pane)
    }

    /// The pane's context menu, as on the terminal.
    override func menu(for event: NSEvent) -> NSMenu? { terminal.contextMenu() }

    // MARK: Clicking, zooming, and dragging the pane

    override func mouseDown(with event: NSEvent) {
        if collapsed != nil {
            // Wait for release so dragging a collapsed strip still works.
            pressedCollapsed = true
            mouseDownAt = event.locationInWindow
            return
        }
        pressedCollapsed = false
        if event.clickCount == 2 {
            mouseDownAt = nil
            if ignoreNextDoubleClick {
                ignoreNextDoubleClick = false
                return
            }
            terminal.core.perform("toggle_zoom", pane: terminal.pane)
            return
        }
        ignoreNextDoubleClick = false
        terminal.takeFocus()
        mouseDownAt = event.locationInWindow
    }

    override func mouseUp(with event: NSEvent) {
        defer {
            mouseDownAt = nil
            pressedCollapsed = false
        }
        if pressedCollapsed, mouseDownAt != nil, bounds.contains(convert(event.locationInWindow, from: nil)) {
            ignoreNextDoubleClick = true
            terminal.takeFocus()
        }
    }

    override func mouseDragged(with event: NSEvent) {
        // A pane that cannot be pinned cannot be moved either (tmux lays out its own).
        guard let from = mouseDownAt, pin != .unavailable,
              hypot(event.locationInWindow.x - from.x, event.locationInWindow.y - from.y) > 3 else { return }
        mouseDownAt = nil
        pressedCollapsed = false
        let item = NSPasteboardItem()
        item.setString("\(terminal.pane.raw)", forType: .pyttyPane)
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
