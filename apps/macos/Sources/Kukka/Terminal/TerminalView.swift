import AppKit
import KukkaModel
import QuartzCore

protocol TerminalViewDelegate: AnyObject {
    func terminalViewDidBecomeFocused(_ view: TerminalView)
}

/// One terminal pane: a layer-backed view whose backing layer is a `CAMetalLayer` the
/// renderer draws into on vsync. All terminal behaviour lives in the `TerminalSurface`;
/// this view only translates AppKit events and manages the layer and display link.
final class TerminalView: NSView {
    let surface: any TerminalSurface
    weak var delegate: (any TerminalViewDelegate)?

    var paneID: PaneID { surface.paneID }

    // Keyboard / IME state, see TerminalView+Keyboard.swift.
    var markedText = NSMutableAttributedString()
    /// Non-nil only while `keyDown` runs `interpretKeyEvents`: collects committed text.
    var keyTextAccumulator: [String]?

    private var displayLink: CADisplayLink?
    private var trackingArea: NSTrackingArea?
    private var windowObservers: [NSObjectProtocol] = []

    init(surface: any TerminalSurface) {
        self.surface = surface
        super.init(frame: NSRect(x: 0, y: 0, width: 800, height: 600))
        wantsLayer = true
        // The renderer owns the pixels; AppKit must never redraw or stretch the layer.
        layerContentsRedrawPolicy = .never
        surface.delegate = self
        surface.attach(layer: metalLayer)
        registerForDraggedTypes(Self.dropTypes)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    var metalLayer: CAMetalLayer { layer as! CAMetalLayer }

    override func makeBackingLayer() -> CALayer {
        let layer = CAMetalLayer()
        layer.framebufferOnly = true
        layer.isOpaque = false
        layer.needsDisplayOnBoundsChange = false
        // During live resize show the old frame anchored top-left instead of stretched.
        layer.contentsGravity = .topLeft
        layer.contentsScale = window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2
        return layer
    }

    override var isFlipped: Bool { true }
    override var isOpaque: Bool { false }
    override var acceptsFirstResponder: Bool { true }
    override var wantsUpdateLayer: Bool { true }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    // MARK: Size and scale

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        updateSurfaceSize()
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
        updateSurfaceSize()
    }

    private func updateSurfaceSize() {
        let scale = window?.backingScaleFactor ?? metalLayer.contentsScale
        let px = convertToBacking(bounds).size
        surface.setSize(SurfaceSize(
            widthPx: UInt32(max(0, px.width.rounded())),
            heightPx: UInt32(max(0, px.height.rounded())),
            scale: scale))
    }

    // MARK: Window, focus, vsync

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        windowObservers.forEach(NotificationCenter.default.removeObserver)
        windowObservers.removeAll()
        displayLink?.invalidate()
        displayLink = nil
        guard let window else { return }

        // NSView.displayLink (macOS 14+) follows whichever screen the view is on.
        let link = displayLink(target: DisplayLinkTarget(self), selector: #selector(DisplayLinkTarget.tick(_:)))
        link.add(to: .main, forMode: .common)
        displayLink = link

        for name in [NSWindow.didBecomeKeyNotification, NSWindow.didResignKeyNotification] {
            windowObservers.append(NotificationCenter.default.addObserver(
                forName: name, object: window, queue: .main
            ) { [weak self] _ in
                MainActor.assumeIsolated { self?.focusDidChange() }
            })
        }
        viewDidChangeBackingProperties()
        focusDidChange()
    }

    fileprivate func displayLinkTick(_ link: CADisplayLink) {
        if surface.needsDraw {
            surface.draw()
        } else {
            // Idle: stop vsync callbacks until the surface reports new content.
            link.isPaused = true
        }
    }

    /// True when keystrokes go to this pane.
    var isFocused: Bool {
        window?.isKeyWindow == true && window?.firstResponder === self
    }

    private func focusDidChange() {
        surface.setFocused(isFocused)
        if isFocused {
            // Re-assert secure input scoping etc. once those exist; for now just tell the controller.
            delegate?.terminalViewDidBecomeFocused(self)
        }
    }

    override func becomeFirstResponder() -> Bool {
        let ok = super.becomeFirstResponder()
        if ok { DispatchQueue.main.async { [weak self] in self?.focusDidChange() } }
        return ok
    }

    override func resignFirstResponder() -> Bool {
        let ok = super.resignFirstResponder()
        if ok { DispatchQueue.main.async { [weak self] in self?.focusDidChange() } }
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

    // MARK: Menu actions handled per pane

    @IBAction func clearBuffer(_ sender: Any?) { surface.clearScrollback() }
    @IBAction func increaseFontSize(_ sender: Any?) { surface.adjustFontSize(1) }
    @IBAction func decreaseFontSize(_ sender: Any?) { surface.adjustFontSize(-1) }
    @IBAction func resetFontSize(_ sender: Any?) { surface.adjustFontSize(nil) }
    @IBAction override func selectAll(_ sender: Any?) { surface.selectAll() }
}

extension TerminalView: TerminalSurfaceDelegate {
    func surfaceNeedsDisplay(_ surface: any TerminalSurface) {
        displayLink?.isPaused = false
    }

    func surfaceTitleDidChange(_ surface: any TerminalSurface) {
        (window?.windowController as? TerminalWindowController)?.paneTitleDidChange(paneID)
    }

    func surfaceDidExit(_ surface: any TerminalSurface) {
        (window?.windowController as? TerminalWindowController)?.closePane(paneID)
    }
}

/// CADisplayLink retains its target; this breaks the cycle with the view.
private final class DisplayLinkTarget: NSObject {
    weak var view: TerminalView?
    init(_ view: TerminalView) { self.view = view }

    @objc func tick(_ link: CADisplayLink) {
        guard let view else {
            link.invalidate()
            return
        }
        view.displayLinkTick(link)
    }
}
