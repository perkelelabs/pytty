import AppKit
import PyTTYCore
import PyTTYModel
import QuartzCore

/// One terminal pane: a layer-backed view whose backing `CAMetalLayer` the core's renderer
/// (`PyTTYSurface`) draws into on vsync. Terminal behaviour lives in the core; this view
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
        pytty_surface_reload_font(surface, core.handle, pane.raw)
        setNeedsDraw()
    }

    /// Re-applies theme-dependent view chrome (layer background, dimming veil, pane title bar)
    /// from the core's current pane background after a config, profile or appearance change.
    func refreshThemeColors() {
        let rgb = pytty_app_pane_background(core.handle, pane.raw)
        let color = Self.color(rgb: rgb)
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        metalLayer.backgroundColor = color.withAlphaComponent(min(core.windowOpacity, 1)).cgColor
        if let veil, veil.opacity > 0 { veil.backgroundColor = color.cgColor }
        CATransaction.commit()
        lastBackground = rgb
        paneView?.refreshColors(background: rgb)
    }

    private(set) var surface: OpaquePointer?

    /// The view the layout places: this terminal and its title bar (`PaneView`).
    var paneView: PaneView? { superview as? PaneView }
    private var lastBackground: UInt32?

    // Keyboard / IME state, see TerminalView+Keyboard.swift.
    var markedText = NSMutableAttributedString()
    /// Non-nil only while `keyDown` runs `interpretKeyEvents`: collects committed text.
    var keyTextAccumulator: [String]?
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
    private static let blinkInterval: TimeInterval = 0.6
    private var trackingArea: NSTrackingArea?
    private var blinkTimer: Timer?
    private var blinkOn = true
    private var lastBlinkEpoch: UInt64 = 0
    /// Selection autoscroll while a drag holds the pointer above or below the pane.
    var autoscrollTimer: Timer?

    init(pane: PaneID, core: Core, fontSize: Double) {
        self.pane = pane
        self.core = core
        self.fontSize = fontSize
        renderer = PaneRenderer(name: "pytty-render-\(pane.raw)")
        super.init(frame: NSRect(x: 0, y: 0, width: 800, height: 600))
        #if DEBUG || PYTTY_AUTOMATION
        Self.live.add(self)
        #endif
        wantsLayer = true
        // The renderer owns the pixels; AppKit must never redraw or stretch the layer. AppKit
        // sets the layer's gravity from the placement, so the gravity alone would not hold:
        // a frame of an older size stays at its own scale, anchored top-left.
        layerContentsRedrawPolicy = .never
        layerContentsPlacement = .topLeft
        registerForDraggedTypes(Self.dropTypes)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    #if DEBUG || PYTTY_AUTOMATION
    /// Views alive (the `mem:` step: a closed pane's view must go away with its window).
    static let live = NSHashTable<TerminalView>.weakObjects()
    #endif

    /// Frees the renderer; the view is going away for good (its pane closed).
    func teardown() {
        NotifyRouter.shared.unregister(pane: pane.raw)
        renderer.detach(freeing: surface, layer: layer)
        blinkTimer?.invalidate()
        stopSelectionAutoscroll()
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
        positionFindBar()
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
        positionFindBar()
    }

    /// The view's size in device pixels: the size of the frames it asks for.
    var pixelSize: (UInt32, UInt32) {
        let px = convertToBacking(bounds).size
        return (UInt32(max(1, px.width.rounded())), UInt32(max(1, px.height.rounded())))
    }

    /// Creates the renderer once the view is in a window, else keeps it sized.
    private func updateSurface() {
        guard window != nil, bounds.width >= 1, bounds.height >= 1 else { return }
        let (w, h) = pixelSize
        if let surface {
            pytty_surface_resize(surface, w, h, Float(scale))
            if inLiveResize {
                // Draw the new size now, inside this Core Animation transaction, so the
                // content never lags the window edge (docs/rendering.md, live resize).
                // The surface's lock keeps the render thread out meanwhile.
                pytty_surface_draw(surface)
                return
            }
        } else {
            let layerPtr = Unmanaged.passUnretained(metalLayer).toOpaque()
            surface = pytty_surface_new(core.handle, pane.raw, layerPtr, w, h, Float(scale))
            renderer.setSurface(surface)
            // Until the first frame the layer shows the terminal's background (the renderer
            // keeps it the frame's afterwards), so a new pane never flashes the window's grey.
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            metalLayer.backgroundColor = backgroundColor.withAlphaComponent(min(core.windowOpacity, 1)).cgColor
            CATransaction.commit()
        }
        setNeedsDraw()
    }

    /// Cell and cursor geometry as of the last frame; nil before the first one.
    var metrics: PyTTYSurfaceMetrics? {
        surface.map { pytty_surface_metrics($0) }.flatMap { $0.cell_height > 0 ? $0 : nil }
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
        renderer.setShown(window != nil)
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

    /// Renders the current frame again even if nothing changed: the window was hidden, so
    /// what changed meanwhile never reached the screen.
    func redraw() {
        guard let surface else { return }
        pytty_surface_redraw(surface)
        renderer.wake()
    }

    /// New output (the renderer was already woken off the main thread).
    func outputDidChange() {
        // The theme may have changed (appearance switch): keep the veil the background's colour.
        if let veil, veil.opacity > 0 { setDimmed(Double(veil.opacity)) }
        if lastBackground != backgroundRGB {
            lastBackground = backgroundRGB
            paneView?.refreshColors()
        }
        updateBlinkTimer()
        announceOutputChanged()
        refreshFindStatus()
        updateFindTranslucency()
    }

    /// Runs a blink timer only while the cursor actually blinks, and restarts the cycle
    /// whenever typing, focus or cursor movement keeps the cursor visible.
    func updateBlinkTimer() {
        let blinking = core.cursorBlinking(pane)
        let epoch = core.cursorBlinkEpoch(pane)
        let reset = epoch != lastBlinkEpoch
        lastBlinkEpoch = epoch
        if blinking {
            if let timer = blinkTimer {
                if reset {
                    let wasOff = !blinkOn
                    blinkOn = true
                    timer.fireDate = Date(timeIntervalSinceNow: Self.blinkInterval)
                    if wasOff {
                        core.setCursorBlink(pane, on: true)
                        renderer.wake()
                    }
                }
            } else {
                blinkOn = true
                let timer = Timer.scheduledTimer(withTimeInterval: Self.blinkInterval, repeats: true) { [weak self] _ in
                    MainActor.assumeIsolated {
                        guard let self else { return }
                        let epoch = self.core.cursorBlinkEpoch(self.pane)
                        if epoch != self.lastBlinkEpoch {
                            self.lastBlinkEpoch = epoch
                            self.blinkOn = true
                            self.core.setCursorBlink(self.pane, on: true)
                            self.blinkTimer?.fireDate = Date(timeIntervalSinceNow: Self.blinkInterval)
                            self.setNeedsDraw()
                            return
                        }
                        self.blinkOn.toggle()
                        self.core.setCursorBlink(self.pane, on: self.blinkOn)
                        self.setNeedsDraw()
                    }
                }
                // Lets the system wake for every pane's blink (and other timers) at once.
                timer.tolerance = 0.05
                blinkTimer = timer
            }
        } else if let timer = blinkTimer {
            timer.invalidate()
            blinkTimer = nil
            blinkOn = true
            core.setCursorBlink(pane, on: true)
        }
    }

    /// Focuses this pane for the user (a click, a drop): the core moves its focus here and
    /// the keyboard follows.
    func takeFocus() {
        core.focus(pane)
        if window?.firstResponder !== self { window?.makeFirstResponder(self) }
    }

    /// Only the core decides which pane has the focus. AppKit also makes views first
    /// responder on its own (the first key view of a window being shown, a pane view moving
    /// between tab windows when pinning): then the core's focused pane gets the keyboard back.
    override func becomeFirstResponder() -> Bool {
        let ok = super.becomeFirstResponder()
        if ok, core.focusedPane(core.window(of: pane)) != pane {
            DispatchQueue.main.async { [weak self] in self?.returnFocus() }
        }
        return ok
    }

    /// The keyboard goes to another view of the window (a click in the find field): a key
    /// sequence that waits ends, as it ends at a click in a pane.
    override func resignFirstResponder() -> Bool {
        let ok = super.resignFirstResponder()
        if ok { pytty_app_end_key_sequence(core.handle) }
        return ok
    }

    private func returnFocus() {
        guard let window, window.firstResponder === self,
              let focused = core.focusedPane(core.window(of: pane)), focused != pane,
              let view = window.contentView?.terminalView(showing: focused) else { return }
        window.makeFirstResponder(view)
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

    /// The terminal's background (0xRRGGBB) as of the last frame, else its colour scheme's.
    var backgroundRGB: UInt32 { metrics?.background ?? pytty_app_pane_background(core.handle, pane.raw) }

    private var backgroundColor: NSColor { Self.color(rgb: backgroundRGB) }

    private static func color(rgb: UInt32) -> NSColor {
        NSColor(srgbRed: CGFloat(rgb >> 16 & 0xff) / 255, green: CGFloat(rgb >> 8 & 0xff) / 255,
                blue: CGFloat(rgb & 0xff) / 255, alpha: 1)
    }

    // MARK: Core actions (menus, context menu, key equivalents)

    @IBAction func performCoreAction(_ sender: Any?) {
        guard let id = (sender as? NSMenuItem)?.representedObject as? String else { return }
        // Closing running programs asks first: the core sends PYTTY_UI_CONFIRM_CLOSE.
        core.perform(id, pane: pane)
    }
}

private extension NSView {
    /// The terminal view of `pane` in this view's tree.
    func terminalView(showing pane: PaneID) -> TerminalView? {
        if let view = self as? TerminalView, view.pane == pane { return view }
        return subviews.lazy.compactMap { $0.terminalView(showing: pane) }.first
    }
}
