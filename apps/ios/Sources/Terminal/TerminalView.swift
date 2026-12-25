import PyTTYCore
import UIKit

/// One terminal: a view whose `CAMetalLayer` the renderer of the core draws into. Touches and
/// keys go to the core, which owns all terminal behaviour.
final class TerminalView: UIView, UIKeyInput, UIGestureRecognizerDelegate, UIEditMenuInteractionDelegate {
    let pane: UInt64
    private let core: Core
    private var surface: OpaquePointer?
    private let renderer: PaneRenderer
    private var hasLink = false
    private var blinkTimer: Timer?
    private var blinkOn = true
    private let bar = KeyBar()
    /// Control and Option of the key bar, for the next key.
    private var latched: UInt16 = 0
    private lazy var editMenu = UIEditMenuInteraction(delegate: self)
    private var scrollGlide: CADisplayLink?
    private var glideSpeed = 0.0
    private var autoscroll: Timer?
    private var pinchStep = 1.0
    /// Text that needs a question before it is pasted.
    var onUnsafePaste: ((String) -> Void)?
    /// A finger moves sideways, to another tab: how far, how fast, and whether it left.
    var onSwipe: ((_ distance: CGFloat, _ speed: CGFloat, _ ended: Bool) -> Void)?
    private var isSwiping = false

    override class var layerClass: AnyClass { CAMetalLayer.self }
    private var metalLayer: CAMetalLayer { layer as! CAMetalLayer }
    private var scale: Double { Double(traitCollection.displayScale) }

    init(pane: UInt64, core: Core) {
        self.pane = pane
        self.core = core
        renderer = PaneRenderer(name: "pytty-render-\(pane)")
        super.init(frame: CGRect(x: 0, y: 0, width: 390, height: 600))
        metalLayer.framebufferOnly = true
        metalLayer.isOpaque = false
        metalLayer.contentsGravity = .topLeft
        metalLayer.contentsScale = scale
        clipsToBounds = true
        bar.terminal = self
        let center = NotificationCenter.default
        center.addObserver(self, selector: #selector(stopDrawing), name: UIApplication.didEnterBackgroundNotification, object: nil)
        center.addObserver(self, selector: #selector(startDrawing), name: UIApplication.willEnterForegroundNotification, object: nil)
        isAccessibilityElement = true
        accessibilityLabel = "Terminal"
        accessibilityTraits = .allowsDirectInteraction

        addInteraction(editMenu)
        addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(tapped)))
        let pan = UIPanGestureRecognizer(target: self, action: #selector(panned))
        pan.maximumNumberOfTouches = 1
        pan.allowedScrollTypesMask = .all
        addGestureRecognizer(pan)
        let hold = UILongPressGestureRecognizer(target: self, action: #selector(held))
        hold.minimumPressDuration = 0.35
        addGestureRecognizer(hold)
        addGestureRecognizer(UIPinchGestureRecognizer(target: self, action: #selector(pinched)))
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    /// The pane closed: frees the renderer.
    func teardown() {
        NotifyRouter.shared.unregister(pane: pane)
        renderer.detach(freeing: surface, layer: layer)
        surface = nil
        blinkTimer?.invalidate()
        autoscroll?.invalidate()
        scrollGlide?.invalidate()
        removeFromSuperview()
    }

    // MARK: Surface

    override func didMoveToWindow() {
        super.didMoveToWindow()
        guard window != nil else { return }
        if !hasLink {
            hasLink = true
            renderer.attach(CADisplayLink(target: renderer, selector: #selector(PaneRenderer.tick(_:))))
            NotifyRouter.shared.register(renderer, pane: pane)
        }
        setNeedsLayout()
        redraw()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard window != nil, bounds.width >= 1, bounds.height >= 1 else { return }
        metalLayer.contentsScale = scale
        let width = UInt32((bounds.width * scale).rounded()), height = UInt32((bounds.height * scale).rounded())
        if let surface {
            pytty_surface_resize(surface, width, height, Float(scale))
        } else {
            surface = pytty_surface_new(core.handle, pane, Unmanaged.passUnretained(metalLayer).toOpaque(),
                                        width, height, Float(scale))
            if UIApplication.shared.applicationState != .background { renderer.setSurface(surface) }
        }
        renderer.wake()
    }

    /// iOS lets no app use the GPU in the background, where the machine runs on.
    @objc private func stopDrawing() { renderer.setSurface(nil) }

    @objc private func startDrawing() {
        guard let surface else { return }
        renderer.setSurface(surface)
        redraw()
    }

    func reloadFont() {
        guard let surface else { return }
        pytty_surface_reload_font(surface, core.handle, pane)
        renderer.wake()
    }

    /// The view was not on the screen: its last frame can be old.
    func redraw() {
        guard let surface else { return }
        pytty_surface_redraw(surface)
        renderer.wake()
    }

    func outputDidChange() { updateBlink() }

    private var metrics: PyTTYSurfaceMetrics? {
        surface.map { pytty_surface_metrics($0) }.flatMap { $0.cell_height > 0 ? $0 : nil }
    }

    private func updateBlink() {
        guard pytty_app_cursor_blinking(core.handle, pane), isFirstResponder else {
            blinkTimer?.invalidate()
            blinkTimer = nil
            if !blinkOn { setBlink(true) }
            return
        }
        guard blinkTimer == nil else { return }
        blinkTimer = Timer.scheduledTimer(withTimeInterval: 0.6, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.setBlink(!self.blinkOn)
            }
        }
    }

    private func setBlink(_ on: Bool) {
        blinkOn = on
        pytty_app_set_cursor_blink_on(core.handle, pane, on)
        renderer.wake()
    }

    // MARK: Keyboard

    /// Not under the settings: the keyboard would cover them.
    override var canBecomeFirstResponder: Bool { window?.rootViewController?.presentedViewController == nil }
    override var inputAccessoryView: UIView? { bar }

    override func becomeFirstResponder() -> Bool {
        let ok = super.becomeFirstResponder()
        if ok {
            pytty_app_focus_pane(core.handle, pane)
            updateBlink()
        }
        return ok
    }

    override func resignFirstResponder() -> Bool {
        let ok = super.resignFirstResponder()
        updateBlink()
        return ok
    }

    var hasText: Bool { true }
    var autocorrectionType: UITextAutocorrectionType { get { .no } set {} }
    var autocapitalizationType: UITextAutocapitalizationType { get { .none } set {} }
    var spellCheckingType: UITextSpellCheckingType { get { .no } set {} }
    var smartQuotesType: UITextSmartQuotesType { get { .no } set {} }
    var smartDashesType: UITextSmartDashesType { get { .no } set {} }
    var smartInsertDeleteType: UITextSmartInsertDeleteType { get { .no } set {} }
    var inlinePredictionType: UITextInlinePredictionType { get { .no } set {} }
    var keyboardType: UIKeyboardType { get { .default } set {} }

    func insertText(_ text: String) {
        if text == "\n" { return press(Key.enter) }
        if text == "\t" { return press(Key.tab) }
        guard latched != 0, text.count == 1, let character = text.first else {
            send(Key.none, text: text)
            return
        }
        // Control and a letter: the core needs the physical key.
        press(Key.code(of: character), text: text, unshifted: character)
    }

    func deleteBackward() { press(Key.backspace) }

    func toggle(_ modifier: Int32) {
        latched ^= UInt16(modifier)
        bar.show(mods: latched)
    }

    /// A key of the key bar or the phone keyboard, with the modifiers that wait for it.
    func press(_ code: UInt16, mods: UInt16 = 0, text: String? = nil, unshifted: Character? = nil) {
        let mods = mods | latched
        if latched != 0 {
            latched = 0
            bar.show(mods: 0)
        }
        send(code, mods: mods, text: text, unshifted: unshifted)
        send(code, mods: mods, action: PY_TTY_KEY_ACTION_RELEASE)
    }

    /// Control C.
    func interrupt() { press(Key.code(of: "c"), mods: UInt16(PYTTY_MODS_CTRL), unshifted: "c") }

    /// Scrolls to the previous (-1) or next (1) message of the user, or command of a shell.
    func jumpToPrompt(_ step: Int) {
        core.perform("scroll_to_prompt:\(step)", pane: pane)
        renderer.wake()
    }

    @discardableResult
    private func send(_ code: UInt16, mods: UInt16 = 0, text: String? = nil, unshifted: Character? = nil,
                      action: PyTTYKeyAction = PY_TTY_KEY_ACTION_PRESS) -> Bool {
        var event = PyTTYKeyEvent()
        event.action = action
        event.keycode = code
        event.mods = mods
        event.unshifted = unshifted.flatMap { $0.lowercased().unicodeScalars.first?.value } ?? 0
        guard let text else { return pytty_app_key(core.handle, pane, &event) }
        return text.withCString {
            event.text = $0
            return pytty_app_key(core.handle, pane, &event)
        }
    }

    // Hardware keyboards: keys without text, and keys with Control, Option or Command. The rest
    // goes to the input system, which knows the layout and the dead keys.
    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        let rest = presses.filter { !handle($0, PY_TTY_KEY_ACTION_PRESS) }
        if !rest.isEmpty { super.pressesBegan(rest, with: event) }
    }

    override func pressesEnded(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        let rest = presses.filter { !handle($0, PY_TTY_KEY_ACTION_RELEASE) }
        if !rest.isEmpty { super.pressesEnded(rest, with: event) }
    }

    private func handle(_ press: UIPress, _ action: PyTTYKeyAction) -> Bool {
        guard let key = press.key else { return false }
        let mods = Key.modifiers(key.modifierFlags)
        if let code = Key.code(of: key.keyCode) {
            send(code, mods: mods, action: action)
            return true
        }
        guard !key.modifierFlags.isDisjoint(with: [.control, .command]),
              let character = key.charactersIgnoringModifiers.first else { return false }
        let code = Key.code(of: character)
        guard code != Key.none else { return false }
        // The system keeps the Command shortcuts that the core does not know.
        return send(code, mods: mods, text: nil, unshifted: character, action: action)
    }

    // MARK: Touch

    private func point(_ location: CGPoint) -> (x: Float, y: Float) {
        (Float(location.x * scale), Float(location.y * scale))
    }

    @discardableResult
    private func mouse(_ action: PyTTYMouseAction, at location: CGPoint) -> PyTTYMouseOutcome {
        let p = point(location)
        var event = PyTTYMouseEvent(action: action, button: PY_TTY_MOUSE_BUTTON_LEFT, mods: 0, x: p.x, y: p.y)
        let outcome = pytty_app_mouse(core.handle, pane, &event)
        renderer.wake()
        return outcome
    }

    @objc private func tapped(_ tap: UITapGestureRecognizer) {
        stopGlide()
        let location = tap.location(in: self)
        let p = point(location)
        if pytty_app_open_link(core.handle, pane, p.x, p.y) { return core.poll() }
        if !isFirstResponder { _ = becomeFirstResponder() }
        mouse(PY_TTY_MOUSE_ACTION_PRESS, at: location)
        mouse(PY_TTY_MOUSE_ACTION_RELEASE, at: location)
    }

    @objc private func panned(_ pan: UIPanGestureRecognizer) {
        if pan.state == .began {
            stopGlide()
            let speed = pan.velocity(in: superview)
            isSwiping = abs(speed.x) > 2 * abs(speed.y)
        }
        if isSwiping {
            let ended = pan.state == .ended || pan.state == .cancelled || pan.state == .failed
            onSwipe?(pan.translation(in: superview).x, pan.state == .ended ? pan.velocity(in: superview).x : 0, ended)
            if ended { isSwiping = false }
            return
        }
        guard let cell = metrics.map({ Double($0.cell_height) / scale }) else { return }
        switch pan.state {
        case .changed:
            scroll(lines: -pan.translation(in: self).y / cell)
            pan.setTranslation(.zero, in: self)
        case .ended:
            glideSpeed = -pan.velocity(in: self).y / cell
            guard abs(glideSpeed) > 8 else { return }
            scrollGlide = CADisplayLink(target: GlideTarget(self), selector: #selector(GlideTarget.tick(_:)))
            scrollGlide?.add(to: .main, forMode: .common)
        default: break
        }
    }

    private func scroll(lines: Double) {
        _ = pytty_app_scroll(core.handle, pane, lines)
        renderer.wake()
    }

    fileprivate func glide(_ link: CADisplayLink) {
        let time = link.targetTimestamp - link.timestamp
        scroll(lines: glideSpeed * time)
        glideSpeed *= pow(0.02, time)
        if abs(glideSpeed) < 2 { stopGlide() }
    }

    private func stopGlide() {
        scrollGlide?.invalidate()
        scrollGlide = nil
    }

    /// Hold and drag selects text; the menu offers to copy it.
    @objc private func held(_ hold: UILongPressGestureRecognizer) {
        let location = hold.location(in: self)
        switch hold.state {
        case .began:
            stopGlide()
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
            mouse(PY_TTY_MOUSE_ACTION_PRESS, at: location)
        case .changed:
            mouse(PY_TTY_MOUSE_ACTION_MOTION, at: location)
            startAutoscroll()
        case .ended, .cancelled:
            autoscroll?.invalidate()
            autoscroll = nil
            mouse(PY_TTY_MOUSE_ACTION_RELEASE, at: location)
            editMenu.presentEditMenu(with: UIEditMenuConfiguration(identifier: nil, sourcePoint: location))
        default: break
        }
    }

    private func startAutoscroll() {
        guard autoscroll == nil, pytty_app_selection_autoscrolling(core.handle, pane) else { return }
        let interval = Double(PYTTY_SELECTION_AUTOSCROLL_INTERVAL_MS) / 1000
        autoscroll = Timer.scheduledTimer(withTimeInterval: interval, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                if !pytty_app_selection_autoscroll_tick(self.core.handle, self.pane) {
                    self.autoscroll?.invalidate()
                    self.autoscroll = nil
                }
                self.renderer.wake()
            }
        }
    }

    @objc private func pinched(_ pinch: UIPinchGestureRecognizer) {
        if pinch.state == .began { pinchStep = 1 }
        while pinch.scale > pinchStep * 1.12 {
            pinchStep *= 1.12
            core.perform("increase_font_size", pane: pane)
        }
        while pinch.scale < pinchStep / 1.12 {
            pinchStep /= 1.12
            core.perform("decrease_font_size", pane: pane)
        }
        core.poll()
    }

    func editMenuInteraction(_ interaction: UIEditMenuInteraction, menuFor configuration: UIEditMenuConfiguration,
                             suggestedActions: [UIMenuElement]) -> UIMenu? {
        var items: [UIAction] = []
        if pytty_app_has_selection(core.handle, pane) {
            items.append(UIAction(title: "Copy") { [weak self] _ in self?.copy(nil) })
        }
        items.append(UIAction(title: "Paste") { [weak self] _ in self?.pasteFromClipboard() })
        items.append(UIAction(title: "Select All") { [weak self] _ in
            guard let self else { return }
            self.core.perform("select_all", pane: self.pane)
        })
        return UIMenu(children: items)
    }

    // MARK: Clipboard

    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        switch action {
        case #selector(copy(_:)): pytty_app_has_selection(core.handle, pane)
        case #selector(paste(_:)): UIPasteboard.general.hasStrings
        default: false
        }
    }

    override func copy(_ sender: Any?) {
        guard let text = pytty_app_selection_text(core.handle, pane) else { return }
        UIPasteboard.general.string = String(cString: text)
        pytty_string_free(text)
    }

    override func paste(_ sender: Any?) { pasteFromClipboard() }

    func pasteFromClipboard() {
        guard let text = UIPasteboard.general.string, !text.isEmpty else { return }
        if !core.paste(text, pane: pane) { onUnsafePaste?(text) }
    }
}

/// A display link keeps its target alive: this one keeps the view only weakly.
private final class GlideTarget: NSObject {
    private weak var view: TerminalView?
    init(_ view: TerminalView) { self.view = view }
    @objc func tick(_ link: CADisplayLink) {
        guard let view else { return link.invalidate() }
        view.glide(link)
    }
}
