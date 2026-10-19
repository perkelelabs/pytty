import AppKit
import KukkaModel
import Metal
import QuartzCore

/// Stand-in surface until `kukka-ffi` is linked: clears the Metal layer on vsync and shows
/// an echo of the input it receives, so the whole AppKit -> surface -> vsync path can be
/// exercised and screenshotted.
final class PlaceholderSurface: TerminalSurface {
    let paneID: PaneID
    weak var delegate: (any TerminalSurfaceDelegate)?
    private(set) var title: String

    private static let device = MTLCreateSystemDefaultDevice()
    private static let queue = device?.makeCommandQueue()
    /// Nominal cell size in points used to report a grid size.
    private static let cell = CGSize(width: 8, height: 17)
    private static let inset: CGFloat = 12

    private var layer: CAMetalLayer?
    private let label = CATextLayer()
    private var size = SurfaceSize.zero
    private var focused = false
    private var typed = ""
    private var preedit: String?
    private var lastEvent = "none"
    private var fontDelta = 0
    private(set) var needsDraw = true

    init(paneID: PaneID, config: SurfaceConfig) {
        self.paneID = paneID
        title = config.workingDirectory.map { ($0 as NSString).lastPathComponent } ?? "kukka"
        label.font = NSFont.monospacedSystemFont(ofSize: 13, weight: .regular)
        label.fontSize = 13
        label.foregroundColor = NSColor(white: 0.85, alpha: 1).cgColor
        label.isWrapped = true
        label.alignmentMode = .left
    }

    func attach(layer: CAMetalLayer) {
        self.layer = layer
        layer.device = Self.device
        layer.pixelFormat = .bgra8Unorm
        layer.addSublayer(label)
        invalidate()
    }

    func setSize(_ size: SurfaceSize) {
        guard size != self.size else { return }
        self.size = size
        guard let layer else { return }
        layer.drawableSize = CGSize(width: Double(size.widthPx), height: Double(size.heightPx))
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        label.contentsScale = size.scale
        label.frame = layer.bounds.insetBy(dx: Self.inset, dy: Self.inset)
        CATransaction.commit()
        invalidate()
    }

    func setFocused(_ focused: Bool) {
        self.focused = focused
        invalidate()
    }

    func draw() {
        needsDraw = false
        updateLabel()
        guard let layer, let queue = Self.queue, let drawable = layer.nextDrawable(),
              let buffer = queue.makeCommandBuffer() else { return }
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = drawable.texture
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].storeAction = .store
        let shade = focused ? 0.11 : 0.08
        pass.colorAttachments[0].clearColor = MTLClearColor(red: shade, green: shade, blue: shade + 0.02, alpha: 1)
        buffer.makeRenderCommandEncoder(descriptor: pass)?.endEncoding()
        buffer.present(drawable)
        buffer.commit()
    }

    private func updateLabel() {
        let cols = Int(Double(size.widthPx) / size.scale / Self.cell.width)
        let rows = Int(Double(size.heightPx) / size.scale / Self.cell.height)
        let marked = preedit.map { "[\($0)]" } ?? ""
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        label.string = """
            kukka \(paneID) \(cols)x\(rows) @\(size.scale)x \(focused ? "focused" : "")
            core not linked yet (placeholder surface)
            font size step: \(fontDelta)
            last event: \(lastEvent)

            $ \(typed)\(marked)
            """
        label.opacity = focused ? 1 : 0.6
        CATransaction.commit()
    }

    private func invalidate() {
        needsDraw = true
        delegate?.surfaceNeedsDisplay(self)
    }

    private func record(_ event: String) {
        lastEvent = event
        invalidate()
    }

    func translationMods(_ mods: Modifiers) -> Modifiers { mods }

    func key(_ event: KeyEvent) -> Bool {
        if event.action != .release {
            if let text = event.text, !event.composing, event.mods.isDisjoint(with: [.ctrl, .super]) {
                typed += text
            } else if event.key == .backspace, !typed.isEmpty {
                typed.removeLast()
            } else if event.key == .enter {
                typed = ""
            }
        }
        record("key \(event.action) \(event.key.rawValue) mods=\(event.mods.rawValue) text=\(event.text.debugDescription)")
        return true
    }

    func commitText(_ text: String) {
        typed += text
        record("commit \(text.debugDescription)")
    }

    func paste(_ text: String) {
        typed += text
        record("paste \(text.count) chars")
    }

    func setPreedit(_ text: String?) {
        preedit = text
        record("preedit \(text.debugDescription)")
    }

    func mouseButton(_ event: MouseButtonEvent) -> Bool {
        record("mouse \(event.action) \(event.button) x\(event.clickCount) at \(Int(event.position.x)),\(Int(event.position.y))")
        return false
    }

    func mouseMoved(to position: CGPoint, mods: Modifiers) {}

    func scroll(_ event: ScrollEvent) {
        record("scroll dy=\(String(format: "%.1f", event.dy)) precise=\(event.precise) \(event.momentum)")
    }

    var hasSelection: Bool { !typed.isEmpty }
    func selectionText() -> String? { typed.isEmpty ? nil : typed }
    func selectAll() { record("select all") }

    func clearScrollback() {
        typed = ""
        record("clear scrollback")
    }

    func adjustFontSize(_ delta: Int?) {
        fontDelta = delta.map { fontDelta + $0 } ?? 0
        invalidate()
    }

    func imeCursorRect() -> CGRect {
        // Prompt line is the sixth line of the label.
        let x = Self.inset + CGFloat(typed.count + 2) * Self.cell.width
        let y = Self.inset + 5 * label.fontSize * 1.2
        return CGRect(x: x, y: y, width: Self.cell.width, height: Self.cell.height)
    }

    func close() {
        label.removeFromSuperlayer()
        layer = nil
    }
}

final class PlaceholderSurfaceFactory: SurfaceFactory {
    func makeSurface(pane: PaneID, config: SurfaceConfig) -> any TerminalSurface {
        PlaceholderSurface(paneID: pane, config: config)
    }
}
