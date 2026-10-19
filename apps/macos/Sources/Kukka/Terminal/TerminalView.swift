import AppKit
import KukkaCore
import KukkaModel
import QuartzCore

/// One terminal pane: a layer-backed view whose backing `CAMetalLayer` the core's renderer
/// (`KukkaSurface`) draws into on vsync. Terminal behaviour lives in the core; this view
/// translates AppKit events and manages the layer, the surface and the display link.
final class TerminalView: NSView {
    let pane: PaneID
    let core: Core
    /// Font size of the window this pane is in, in points.
    var fontSize: Double {
        didSet { if fontSize != oldValue { reloadFont() } }
    }

    /// Re-reads the pane's font (window font size, config reload, profile switch).
    func reloadFont() {
        guard let surface else { return }
        kukka_surface_reload_font(surface, core.handle, pane.raw)
        setNeedsDraw()
    }

    private(set) var surface: OpaquePointer?

    // Keyboard / IME state, see TerminalView+Keyboard.swift.
    var markedText = NSMutableAttributedString()
    /// Non-nil only while `keyDown` runs `interpretKeyEvents`: collects committed text.
    var keyTextAccumulator: [String]?
    var badgeLabel: PassthroughLabel?
    private var veil: CALayer?
    /// The find bar, created on first use.
    var findBar: FindBar?
    /// The pointer over this pane in surface pixels (nil outside), for Cmd hover.
    var lastPointer: CGPoint?
    /// Caret within the marked text (UTF-16), as the input method placed it.
    var markedCaret = 0
    var lastAccessibilityAnnouncement: TimeInterval = 0
    var lastContentGeneration: UInt64 = 0
    /// Display link and rendering on the render thread.
    private let renderer: PaneRenderer
    private var trackingArea: NSTrackingArea?
    private var blinkTimer: Timer?

    init(pane: PaneID, core: Core, fontSize: Double) {
        self.pane = pane
        self.core = core
        self.fontSize = fontSize
        renderer = PaneRenderer(name: "kukka-render-\(pane.raw)")
        super.init(frame: NSRect(x: 0, y: 0, width: 800, height: 600))
        wantsLayer = true
        // The renderer owns the pixels; AppKit must never redraw or stretch the layer.
        layerContentsRedrawPolicy = .never
        registerForDraggedTypes(Self.dropTypes)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    /// Frees the renderer; the view is going away for good (its pane closed).
    func teardown() {
        NotifyRouter.shared.unregister(pane: pane.raw)
        renderer.detach()
        blinkTimer?.invalidate()
        if let surface { kukka_surface_free(surface) }
        surface = nil
    }

    var metalLayer: CAMetalLayer { layer as! CAMetalLayer }

    override func makeBackingLayer() -> CALayer {
        let layer = CAMetalLayer()
        layer.framebufferOnly = true
        layer.isOpaque = false
        layer.needsDisplayOnBoundsChange = false
        // During live resize show the last frame anchored top-left instead of stretched.
        layer.contentsGravity = .topLeft
        layer.contentsScale = window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2
        return layer
    }

    override var isFlipped: Bool { true }
    override var isOpaque: Bool { false }
    override var acceptsFirstResponder: Bool { true }
    override var wantsUpdateLayer: Bool { true }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    var scale: Double { Double(window?.backingScaleFactor ?? metalLayer.contentsScale) }

    // MARK: Size, scale, surface

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        updateSurface()
        if let veil, let layer {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            veil.frame = layer.bounds
            CATransaction.commit()
        }
    }

    override func viewDidChangeBackingProperties() {
        super.viewDidChangeBackingProperties()
        // Core Animation needs contentsScale to composite the layer at the right density;
        // the renderer separately sizes its drawable in pixels from the same factor.
        if let window {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            metalLayer.contentsScale = window.backingScaleFactor
            CATransaction.commit()
        }
        updateSurface()
    }

    private var pixelSize: (UInt32, UInt32) {
        let px = convertToBacking(bounds).size
        return (UInt32(max(1, px.width.rounded())), UInt32(max(1, px.height.rounded())))
    }

    /// Creates the renderer once the view is in a window, else keeps it sized.
    private func updateSurface() {
        guard window != nil, bounds.width >= 1, bounds.height >= 1 else { return }
        let (w, h) = pixelSize
        if let surface {
            kukka_surface_resize(surface, w, h, Float(scale))
            if inLiveResize {
                // Draw the new size now, inside this Core Animation transaction, so the
                // content never lags the window edge (docs/rendering.md, live resize).
                // The surface's lock keeps the render thread out meanwhile.
                kukka_surface_draw(surface)
                return
            }
        } else {
            let layerPtr = Unmanaged.passUnretained(metalLayer).toOpaque()
            surface = kukka_surface_new(core.handle, pane.raw, layerPtr, w, h, Float(scale))
            renderer.setSurface(surface)
        }
        setNeedsDraw()
    }

    /// Cell and cursor geometry as of the last frame; nil before the first one.
    var metrics: KukkaSurfaceMetrics? {
        surface.map { kukka_surface_metrics($0) }.flatMap { $0.cell_height > 0 ? $0 : nil }
    }

    override func viewWillStartLiveResize() {
        super.viewWillStartLiveResize()
        metalLayer.presentsWithTransaction = true
    }

    override func viewDidEndLiveResize() {
        super.viewDidEndLiveResize()
        metalLayer.presentsWithTransaction = false
        // Commit the flag before the render thread presents again, or its frames are dropped.
        CATransaction.flush()
        setNeedsDraw()
    }

    // MARK: Window, focus, vsync

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        guard window != nil else { return }
        // NSView.displayLink (macOS 14+) follows whichever screen the view is on; it fires
        // on the render thread's run loop.
        if !hasDisplayLink {
            renderer.attach(displayLink(target: renderer, selector: #selector(PaneRenderer.tick(_:))))
            NotifyRouter.shared.register(renderer, pane: pane.raw)
            hasDisplayLink = true
        }
        viewDidChangeBackingProperties()
    }

    private var hasDisplayLink = false

    /// New output, resize or focus change: render on the next refresh.
    func setNeedsDraw() {
        renderer.wake()
        updateBlinkTimer()
    }

    /// New output (the renderer was already woken off the main thread).
    func outputDidChange() {
        // The theme may have changed (appearance switch): keep the veil the background's colour.
        if let veil, veil.opacity > 0 { setDimmed(Double(veil.opacity)) }
        updateBlinkTimer()
        announceOutputChanged()
        refreshFindStatus()
    }

    /// Runs a blink timer only while the cursor actually blinks.
    private func updateBlinkTimer() {
        let blinking = core.cursorBlinking(pane)
        if blinking, blinkTimer == nil {
            var on = true
            blinkTimer = Timer.scheduledTimer(withTimeInterval: 0.6, repeats: true) { [weak self] _ in
                MainActor.assumeIsolated {
                    guard let self else { return }
                    on.toggle()
                    self.core.setCursorBlink(self.pane, on: on)
                    self.setNeedsDraw()
                }
            }
        } else if !blinking, let timer = blinkTimer {
            timer.invalidate()
            blinkTimer = nil
            core.setCursorBlink(pane, on: true)
        }
    }

    override func becomeFirstResponder() -> Bool {
        let ok = super.becomeFirstResponder()
        if ok { core.focus(pane) }
        return ok
    }

    override func updateTrackingAreas() {
        if let trackingArea { removeTrackingArea(trackingArea) }
        let area = NSTrackingArea(
            rect: .zero,
            options: [.mouseEnteredAndExited, .mouseMoved, .inVisibleRect, .activeAlways, .cursorUpdate],
            owner: self)
        addTrackingArea(area)
        trackingArea = area
        super.updateTrackingAreas()
    }

    override func cursorUpdate(with event: NSEvent) {
        pointerShape().set()
    }

    /// The badge (`kukka set-badge`, profile badge): large translucent text at the top right.
    func showBadge(_ text: String?) {
        guard let text, !text.isEmpty else {
            badgeLabel?.removeFromSuperview()
            badgeLabel = nil
            return
        }
        let label = badgeLabel ?? {
            let l = PassthroughLabel(labelWithString: "")
            l.font = .systemFont(ofSize: 36, weight: .bold)
            l.textColor = NSColor.white.withAlphaComponent(0.25)
            l.alignment = .right
            l.autoresizingMask = [.minXMargin, .maxYMargin]
            l.setAccessibilityElement(false)
            addSubview(l)
            badgeLabel = l
            return l
        }()
        label.stringValue = text
        label.sizeToFit()
        label.setFrameOrigin(NSPoint(x: bounds.maxX - label.frame.width - 16, y: 12))
    }

    /// `window.dim_inactive_panes`: a veil of the pane's own background colour over a pane
    /// that is not its tab's focused one (0 removes it). Kept out of the frames, so focus
    /// changes never cause full redraws.
    func setDimmed(_ amount: Double) {
        guard amount > 0, let layer else {
            veil?.removeFromSuperlayer()
            veil = nil
            return
        }
        let v = veil ?? {
            let v = CALayer()
            v.zPosition = 1
            layer.addSublayer(v)
            veil = v
            return v
        }()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        v.frame = layer.bounds
        v.backgroundColor = backgroundColor.cgColor
        v.opacity = Float(min(amount, 1))
        CATransaction.commit()
    }

    /// The terminal's background as of the last frame.
    private var backgroundColor: NSColor {
        guard let m = metrics else { return .black }
        let rgb = m.background
        return NSColor(srgbRed: CGFloat(rgb >> 16 & 0xff) / 255, green: CGFloat(rgb >> 8 & 0xff) / 255,
                       blue: CGFloat(rgb & 0xff) / 255, alpha: 1)
    }

    /// Visual bell: a brief white flash over the pane.
    func flash() {
        guard let layer else { return }
        let flash = CALayer()
        flash.frame = layer.bounds
        flash.backgroundColor = NSColor.white.cgColor
        flash.opacity = 0
        layer.addSublayer(flash)
        CATransaction.begin()
        CATransaction.setCompletionBlock { flash.removeFromSuperlayer() }
        let fade = CABasicAnimation(keyPath: "opacity")
        fade.fromValue = 0.25
        fade.toValue = 0
        fade.duration = 0.2
        flash.add(fade, forKey: "flash")
        CATransaction.commit()
    }

    // MARK: Core actions (menus, context menu, key equivalents)

    @IBAction func performCoreAction(_ sender: Any?) {
        guard let id = (sender as? NSMenuItem)?.representedObject as? String else { return }
        // Closing a running program asks first (quit asks in applicationShouldTerminate).
        let group = AppDelegate.shared.windows.group(of: pane)
        let (busy, what): (Int, String) = switch id {
        case "close_pane": (core.paneBusy(pane) ? 1 : 0, "this pane")
        case "close_tab": (group?.tab(of: pane).map { core.busyPanes(KUKKA_SCOPE_TAB, id: $0.id) } ?? 0, "this tab")
        case "close_window": (group.map { core.busyPanes(KUKKA_SCOPE_WINDOW, id: $0.id) } ?? 0, "this window")
        default: (0, "")
        }
        CloseGuard.confirm(core, busy: busy, what: what, in: window) { [weak self] in
            guard let self else { return }
            self.core.perform(id, pane: self.pane)
        }
    }
}

/// A label that never takes clicks (badge over the terminal).
final class PassthroughLabel: NSTextField {
    override func hitTest(_ point: NSPoint) -> NSView? { nil }
}
