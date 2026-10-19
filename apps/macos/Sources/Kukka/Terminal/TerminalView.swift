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

    /// Re-reads the font config at `fontSize` (zoom, config reload).
    func reloadFont() {
        guard let surface else { return }
        kukka_surface_set_font_size(surface, core.handle, Float(fontSize))
        setNeedsDraw()
    }

    private(set) var surface: OpaquePointer?

    // Keyboard / IME state, see TerminalView+Keyboard.swift.
    var markedText = NSMutableAttributedString()
    /// Non-nil only while `keyDown` runs `interpretKeyEvents`: collects committed text.
    var keyTextAccumulator: [String]?
    /// Shows IME marked text at the cursor until it is committed.
    var preeditLabel: NSTextField?
    var lastAccessibilityAnnouncement: TimeInterval = 0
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
        } else {
            let layerPtr = Unmanaged.passUnretained(metalLayer).toOpaque()
            surface = kukka_surface_new(core.handle, pane.raw, layerPtr, w, h, Float(scale), Float(fontSize))
            renderer.setSurface(surface)
        }
        setNeedsDraw()
    }

    /// Cell and cursor geometry as of the last frame; nil before the first one.
    var metrics: KukkaSurfaceMetrics? {
        surface.map { kukka_surface_metrics($0) }.flatMap { $0.cell_height > 0 ? $0 : nil }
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
        updateBlinkTimer()
        announceOutputChanged()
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
        NSCursor.iBeam.set()
    }

    // MARK: Core actions (menus, context menu, key equivalents)

    @IBAction func performCoreAction(_ sender: Any?) {
        guard let id = (sender as? NSMenuItem)?.representedObject as? String else { return }
        core.perform(id, pane: pane)
    }
}
