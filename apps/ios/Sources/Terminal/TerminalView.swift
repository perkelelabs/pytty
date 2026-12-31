import PyTTYCore
import UIKit
import UniformTypeIdentifiers

/// One terminal: a view whose `CAMetalLayer` the renderer of the core draws into. Touches and
/// keys go to the core, which owns all terminal behaviour.
final class TerminalView: UIView, UIGestureRecognizerDelegate, UIEditMenuInteractionDelegate {
    let pane: UInt64
    private let core: Core
    private var surface: OpaquePointer?
    private let renderer: PaneRenderer
    private var hasLink = false
    private var isRegistered = false
    private var wasReading = false
    private var surfaceTrimmed = false
    private var blinkTimer: Timer?
    private var blinkOn = true
    /// Control and Option of the key bar, for the next key.
    private var latched: UInt16 = 0
    /// For `UITextInput` (TerminalInput.swift).
    var input = TypedText()
    var markedText = ""
    var selection: Range<Int>?
    var floating: CGPoint?
    weak var inputDelegate: UITextInputDelegate?
    lazy var tokenizer: UITextInputTokenizer = UITextInputStringTokenizer(textInput: self)
    private lazy var editMenu = UIEditMenuInteraction(delegate: self)
    private var scrollGlide: CADisplayLink?
    private var glideSpeed = 0.0
    private var autoscroll: Timer?
    private var pinchStep = 1.0
    /// A finger that went down at the lower edge, without a keyboard: up opens it.
    private enum Pull { case none, waits, done }
    private var pull = Pull.none
    private var sentPreview: Bool?
    /// Shows the terminal and changes nothing for the program: it is next to the page of the user.
    var isPreview = false {
        didSet { readingShows() }
    }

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
        let center = NotificationCenter.default
        center.addObserver(self, selector: #selector(stopDrawing), name: UIApplication.didEnterBackgroundNotification, object: nil)
        center.addObserver(self, selector: #selector(startDrawing), name: UIApplication.willEnterForegroundNotification, object: nil)
        isAccessibilityElement = true
        accessibilityLabel = "Terminal"
        accessibilityTraits = .allowsDirectInteraction

        pasteConfiguration = UIPasteConfiguration(acceptableTypeIdentifiers: [UTType.item.identifier, UTType.url.identifier, UTType.text.identifier])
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

    /// The text on the screen.
    override var accessibilityValue: String? {
        get {
            guard let text = pytty_app_accessibility_text(core.handle, pane) else { return nil }
            defer { pytty_accessibility_text_free(text) }
            return text.pointee.text.map { String(cString: $0) }
        }
        set {}
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    /// The pane closed: frees the renderer.
    func teardown() {
        NotifyRouter.shared.unregister(pane: pane)
        isRegistered = false
        reading?.close()
        reading = nil
        isClosed = true
        renderer.detach(freeing: surface, layer: layer)
        surface = nil
        sentPreview = nil
        surfaceTrimmed = false
        blinkTimer?.invalidate()
        autoscroll?.invalidate()
        scrollGlide?.invalidate()
        removeFromSuperview()
    }

    // MARK: The conversation of the agent

    /// Over the terminal, also while it is hidden because it is not certain. Not inside: for iOS a
    /// view with text input has no parts.
    private(set) var reading: ReadView?
    /// The conversation shows, and not the terminal.
    var isReading: Bool { reading?.isHidden == false }
    private(set) var isClosed = false
    /// For a conversation that can still turn out not to be certain.
    private var tookKeyboardAway = false

    /// Shows the conversation of the agent `name`; nil: the terminal.
    func read(_ name: String?) {
        guard reading?.name != name else { return }
        let hadKeyboard = hasKeyboard
        reading?.close()
        reading = nil
        if let name {
            let view = ReadView(name: name, pane: pane, core: core, terminal: self)
            reading = view
            placeReading()
        }
        readingShows()
        // The way to a conversation is for reading: its keyboard opens with a tap on the field.
        if hadKeyboard, isReading {
            tookKeyboardAway = true
            _ = super.resignFirstResponder()
        }
    }

    override var frame: CGRect { didSet { placeReading() } }

    override func didMoveToSuperview() {
        super.didMoveToSuperview()
        placeReading()
    }

    private func placeReading() {
        guard let reading, let superview else { return }
        reading.frame = frame
        if reading.superview !== superview { superview.insertSubview(reading, aboveSubview: self) }
    }

    /// The view of the conversation knows (no longer) whether it has the right one.
    func readingChanged() {
        let hadKeyboard = hasKeyboard || (tookKeyboardAway && reading?.isSure == false)
        tookKeyboardAway = false
        readingShows()
        if hadKeyboard, !hasKeyboard || (isReading && isFirstResponder) { _ = becomeFirstResponder() }
        AppModel.shared.readingChanged()
    }

    private func readingShows() {
        reading?.isHidden = reading?.isSure == false
        // Also the pages next to that of the user: a swipe shows them at once.
        reading?.isLive = true
        reading?.isInFront = !isPreview
        reading?.accessibilityElementsHidden = isPreview
        let nowReading = isReading
        isAccessibilityElement = !isPreview && !nowReading
        accessibilityElementsHidden = !isAccessibilityElement
        if nowReading != wasReading {
            wasReading = nowReading
            if nowReading {
                if isRegistered {
                    NotifyRouter.shared.unregister(pane: pane)
                    isRegistered = false
                }
                if let surface, !surfaceTrimmed {
                    surfaceTrimmed = true
                    renderer.setSurface(nil)
                    pytty_surface_trim(surface)
                }
            } else {
                if hasLink, !isRegistered, !isClosed {
                    NotifyRouter.shared.register(renderer, pane: pane)
                    isRegistered = true
                }
                setNeedsLayout()
                if let surface, UIApplication.shared.applicationState != .background {
                    surfaceTrimmed = false
                    renderer.setSurface(surface)
                    redraw()
                }
            }
        }
        syncPreview()
    }

    /// Conversation mode covers the terminal, so keep the remote PTY at the desktop size.
    private func syncPreview() {
        let preview = isPreview || isReading
        guard let surface, sentPreview != preview else { return }
        sentPreview = preview
        pytty_surface_set_preview(surface, preview)
        renderer.wake()
    }

    // MARK: Surface

    override func didMoveToWindow() {
        super.didMoveToWindow()
        guard window != nil else { return }
        if !hasLink {
            hasLink = true
            renderer.attach(CADisplayLink(target: renderer, selector: #selector(PaneRenderer.tick(_:))))
        }
        if !isReading, !isRegistered, !isClosed {
            NotifyRouter.shared.register(renderer, pane: pane)
            isRegistered = true
        }
        setNeedsLayout()
        redraw()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard window != nil, bounds.width >= 1, bounds.height >= 1 else { return }
        if isReading {
            if let surface, !surfaceTrimmed {
                surfaceTrimmed = true
                renderer.setSurface(nil)
                pytty_surface_trim(surface)
            }
            return
        }
        metalLayer.contentsScale = scale
        let width = UInt32((bounds.width * scale).rounded()), height = UInt32((bounds.height * scale).rounded())
        if let surface {
            pytty_surface_resize(surface, width, height, Float(scale))
        } else {
            surface = pytty_surface_new(core.handle, pane, Unmanaged.passUnretained(metalLayer).toOpaque(),
                                        width, height, Float(scale))
            sentPreview = nil
            surfaceTrimmed = false
            syncPreview()
            if UIApplication.shared.applicationState != .background { renderer.setSurface(surface) }
        }
        renderer.wake()
    }

    /// iOS lets no app use the GPU in the background, where the machine runs on.
    @objc private func stopDrawing() {
        renderer.setSurface(nil)
        if let surface {
            surfaceTrimmed = true
            pytty_surface_trim(surface)
        }
    }

    @objc private func startDrawing() {
        guard !isReading, let surface else { return }
        surfaceTrimmed = false
        renderer.setSurface(surface)
        redraw()
    }

    /// Frees spare GPU buffers and cached render state under memory pressure.
    func trimMemory() {
        renderer.setSurface(nil)
        if let surface {
            surfaceTrimmed = true
            pytty_surface_trim(surface)
            if !isReading, !isPreview, window != nil, UIApplication.shared.applicationState != .background {
                surfaceTrimmed = false
                renderer.setSurface(surface)
                redraw()
            }
        }
    }

    func reloadFont() {
        guard let surface else { return }
        pytty_surface_reload_font(surface, core.handle, pane)
        if !isReading { renderer.wake() }
    }

    /// The view was not on the screen: its last frame can be old.
    func redraw() {
        guard !isReading, let surface else { return }
        pytty_surface_redraw(surface)
        renderer.wake()
    }

    /// Refreshes the visible terminal or conversation after returning from background.
    func resumedFromBackground(reopen: Bool) {
        if isReading {
            reading?.resumedFromBackground(reopen: reopen)
        } else {
            redraw()
        }
    }

    func outputDidChange() {
        updateBlink()
        reading?.screenChanged()
    }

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
    override var inputAccessoryView: UIView? { KeyBar.sharedIfReady }

    /// The user closed the keyboard: other terminals do not open it.
    private static var isKeyboardClosed = false
    static var wantsKeyboard: Bool { !isKeyboardClosed }
    var hasKeyboard: Bool { isFirstResponder || reading?.field.isFirstResponder == true }

    override func becomeFirstResponder() -> Bool {
        if isReading { return reading?.field.becomeFirstResponder() ?? false }
        let ok = super.becomeFirstResponder()
        if ok {
            tookKeyboard()
            updateBlink()
        }
        return ok
    }

    func tookKeyboard() {
        Self.isKeyboardClosed = false
        let created = !KeyBar.isReady
        KeyBar.shared.terminal = self
        KeyBar.shared.show(mods: latched)
        // iOS gives the keyboard back to this view when a popover closes, also after the choice of
        // another tab in it.
        if AppModel.shared.activeTab?.pane == pane { focus() }
        if created {
            // Re-attach once after iOS 27's first UIInputView.init re-entry skipped it.
            DispatchQueue.main.async { [weak self] in self?.reloadInputViews() }
        }
    }

    func focus() { pytty_app_focus_pane(core.handle, pane) }

    func hideKeyboard(byUser: Bool = false) {
        if byUser { Self.isKeyboardClosed = true }
        _ = reading?.field.resignFirstResponder()
        _ = resignFirstResponder()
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

    var isLatched: Bool { latched != 0 }

    func type(_ text: String) { send(Key.none, text: text) }

    /// Text that is a key: Return, Tab, and a letter after Control or Option of the row.
    func typeKey(_ text: String) {
        if text == "\n" { return tap(Key.enter) }
        if text == "\t" { return tap(Key.tab) }
        guard isLatched, text.count == 1, let character = text.first else { return type(text) }
        // The core needs the physical key.
        tap(Key.code(of: character), text: text, unshifted: character)
    }

    func showPreedit(_ text: String) {
        pytty_app_set_preedit(core.handle, pane, text, text.utf8.count)
        renderer.wake()
    }

    var cursorFrame: CGRect {
        guard let metrics else { return .zero }
        return CGRect(x: Double(metrics.cursor_x) / scale, y: Double(metrics.cursor_y) / scale,
                      width: Double(metrics.cell_width) / scale, height: Double(metrics.cell_height) / scale)
    }

    private func showMods() {
        KeyBar.shared.show(mods: latched)
    }

    func toggle(_ modifier: Int32) {
        latched ^= UInt16(modifier)
        showMods()
    }

    /// Text of the row.
    func insert(_ text: String) { isReading ? reading?.insert(text) : insertText(text) }

    /// A key of the row.
    func press(_ code: UInt16, mods: UInt16 = 0) {
        forgetText()
        tap(code, mods: mods)
    }

    /// A key with the modifiers that wait for it.
    func tap(_ code: UInt16, mods: UInt16 = 0, text: String? = nil, unshifted: Character? = nil) {
        let mods = mods | latched
        // Option Return is a new line in the prompt of an agent, which goes on.
        if code == Key.enter, mods == 0, Preferences.closesKeyboard {
            // Later: iOS is in the middle of its own key.
            DispatchQueue.main.async { [weak self] in _ = self?.resignFirstResponder() }
        }
        if latched != 0 {
            latched = 0
            showMods()
        }
        send(code, mods: mods, text: text, unshifted: unshifted)
        send(code, mods: mods, action: PY_TTY_KEY_ACTION_RELEASE)
    }

    @discardableResult
    private func send(_ code: UInt16, mods: UInt16 = 0, text: String? = nil, unshifted: Character? = nil,
                      action: PyTTYKeyAction = PY_TTY_KEY_ACTION_PRESS) -> Bool {
        // The user sees the new terminal already.
        if AppModel.shared.typeAhead({ $0.send(code, mods: mods, text: text, unshifted: unshifted, action: action) }) { return true }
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

    /// UIKit has no Command V of its own for a text input like this.
    override var keyCommands: [UIKeyCommand]? {
        let paste = UIKeyCommand(title: "Paste", action: #selector(paste(_:)), input: "v", modifierFlags: .command)
        paste.wantsPriorityOverSystemBehavior = true
        return [paste]
    }

    private var keyRepeat: Task<Void, Never>?
    private var heldKey: UIKeyboardHIDUsage?

    // Hardware keyboards: keys without text, and keys with Control, Option or Command. The rest
    // goes to the input system, which knows the layout and the dead keys.
    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        let rest = presses.filter { !handle($0, PY_TTY_KEY_ACTION_PRESS) }
        if !rest.isEmpty { super.pressesBegan(rest, with: event) }
    }

    override func pressesCancelled(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        stopRepeat()
        super.pressesCancelled(presses, with: event)
    }

    override func pressesEnded(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        let rest = presses.filter { !handle($0, PY_TTY_KEY_ACTION_RELEASE) }
        if !rest.isEmpty { super.pressesEnded(rest, with: event) }
    }

    /// iOS repeats only the keys that it handles itself.
    private func startRepeat(of key: UIKeyboardHIDUsage, _ send: @escaping @MainActor () -> Void) {
        heldKey = key
        keyRepeat = Task { [weak self] in
            var wait = Duration.milliseconds(400)
            while (try? await Task.sleep(for: wait)) != nil, self?.isFirstResponder == true {
                send()
                wait = .milliseconds(40)
            }
        }
    }

    private func stopRepeat() {
        keyRepeat?.cancel()
        (keyRepeat, heldKey) = (nil, nil)
    }

    private func handle(_ press: UIPress, _ action: PyTTYKeyAction) -> Bool {
        guard let key = press.key else { return false }
        if action == PY_TTY_KEY_ACTION_PRESS || key.keyCode == heldKey { stopRepeat() }
        let mods = Key.modifiers(key.modifierFlags)
        if let code = Key.code(of: key.keyCode) {
            if action == PY_TTY_KEY_ACTION_PRESS { forgetText() }
            send(code, mods: mods, action: action)
            if action == PY_TTY_KEY_ACTION_PRESS {
                startRepeat(of: key.keyCode) { [weak self] in self?.send(code, mods: mods, action: PY_TTY_KEY_ACTION_REPEAT) }
            }
            return true
        }
        guard !key.modifierFlags.isDisjoint(with: [.control, .command]),
              let character = key.charactersIgnoringModifiers.first else { return false }
        // The Paste of the system needs no permission.
        if character == "v", key.modifierFlags.intersection([.control, .command, .alternate, .shift]) == .command { return false }
        let code = Key.code(of: character)
        guard code != Key.none else { return false }
        if action == PY_TTY_KEY_ACTION_PRESS { forgetText() }
        // The system keeps the Command shortcuts that the core does not know.
        let isTaken = send(code, mods: mods, text: nil, unshifted: character, action: action)
        if isTaken, action == PY_TTY_KEY_ACTION_PRESS, !key.modifierFlags.contains(.command) {
            startRepeat(of: key.keyCode) { [weak self] in
                self?.send(code, mods: mods, text: nil, unshifted: character, action: PY_TTY_KEY_ACTION_REPEAT)
            }
        }
        return isTaken
    }

    // MARK: Touch

    private func point(_ location: CGPoint) -> (x: Float, y: Float) {
        (Float(location.x * scale), Float(location.y * scale))
    }

    @discardableResult
    private func mouse(_ action: PyTTYMouseAction, button: PyTTYMouseButton = PY_TTY_MOUSE_BUTTON_LEFT, at location: CGPoint) -> PyTTYMouseOutcome {
        let p = point(location)
        var event = PyTTYMouseEvent(action: action, button: button, mods: 0, x: p.x, y: p.y)
        let outcome = pytty_app_mouse(core.handle, pane, &event)
        renderer.wake()
        return outcome
    }

    /// A finger is larger than a letter: also half a cell around it.
    private func around(_ p: (x: Float, y: Float)) -> [(x: Float, y: Float)] {
        guard let metrics else { return [p] }
        let x = Float(metrics.cell_width) / 2, y = Float(metrics.cell_height) / 2
        return [p, (p.x, p.y - y), (p.x, p.y + y), (p.x - x, p.y), (p.x + x, p.y)]
    }

    private func link(at location: CGPoint) -> String? {
        for p in around(point(location)) {
            guard let link = pytty_app_link_at(core.handle, pane, p.x, p.y) else { continue }
            defer { pytty_string_free(link) }
            return String(cString: link)
        }
        return nil
    }

    @objc private func tapped(_ tap: UITapGestureRecognizer) {
        stopGlide()
        let location = tap.location(in: self)
        let p = point(location)
        for p in around(p) where pytty_app_open_link(core.handle, pane, p.x, p.y) { return core.poll() }
        if !isReading { focus() }
        if !isFirstResponder { _ = becomeFirstResponder() }
        mouse(PY_TTY_MOUSE_ACTION_PRESS, at: location)
        mouse(PY_TTY_MOUSE_ACTION_RELEASE, at: location)
    }

    /// Sideways is for the pages.
    override func gestureRecognizerShouldBegin(_ gesture: UIGestureRecognizer) -> Bool {
        guard let pan = gesture as? UIPanGestureRecognizer, pan.view === self else { return super.gestureRecognizerShouldBegin(gesture) }
        let speed = pan.velocity(in: self)
        return abs(speed.y) >= abs(speed.x)
    }

    @objc private func panned(_ pan: UIPanGestureRecognizer) {
        // The finger pulls the keyboard down with it.
        if hasKeyboard, pan.state == .changed, pan.location(in: self).y > bounds.height + 12, pan.velocity(in: self).y > 0 {
            hideKeyboard(byUser: true)
        }
        if pan.state == .began {
            stopGlide()
            // A program that scrolls itself wants to know where.
            mouse(PY_TTY_MOUSE_ACTION_MOTION, button: PY_TTY_MOUSE_BUTTON_NONE, at: pan.location(in: self))
        }
        if pullsKeyboard(pan) { return }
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

    /// Whether the finger pulls the keyboard up from the lower edge, and does not scroll.
    private func pullsKeyboard(_ pan: UIPanGestureRecognizer) -> Bool {
        let way = -pan.translation(in: self).y
        switch pan.state {
        case .began:
            // Not the wheel of a mouse, which has no touch.
            let isAtEdge = pan.location(in: self).y + way > bounds.height - 48
            pull = isAtEdge && !hasKeyboard && pan.numberOfTouches == 1 && pan.velocity(in: self).y < 0 ? .waits : .none
        case .changed where pull == .waits:
            if way < 0 { pull = .none } else if way > 24 { pullUp() }
        case .ended where pull == .waits:
            if -pan.velocity(in: self).y > 200 { pullUp() }
        default: break
        }
        return pull != .none
    }

    private func pullUp() {
        pull = .done
        UIImpactFeedbackGenerator(style: .light).impactOccurred()
        if !isReading { focus() }
        _ = becomeFirstResponder()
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
            editMenu.presentEditMenu(with: UIEditMenuConfiguration(identifier: link(at: location) as NSString?, sourcePoint: location))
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
        // The Copy, Paste and Select All of the system: its Paste needs no permission.
        guard let link = configuration.identifier as? String else { return UIMenu(children: suggestedActions) }
        let point = configuration.sourcePoint
        return UIMenu(children: [
            UIAction(title: "Open Link") { [weak self] _ in
                guard let self else { return }
                for p in around(self.point(point)) where pytty_app_open_link(core.handle, pane, p.x, p.y) { return core.poll() }
            },
            UIAction(title: "Copy Link") { _ in UIPasteboard.general.string = link },
            UIAction(title: "Share") { [weak self] _ in
                guard let self else { return }
                let sheet = UIActivityViewController(activityItems: [URL(string: link) ?? link], applicationActivities: nil)
                sheet.popoverPresentationController?.sourceView = self
                sheet.popoverPresentationController?.sourceRect = CGRect(origin: point, size: .zero)
                window?.rootViewController?.present(sheet, animated: true)
            },
        ] + suggestedActions)
    }

    // MARK: Clipboard

    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        switch action {
        case #selector(copy(_:)): pytty_app_has_selection(core.handle, pane)
        // The number asks nobody, as opposed to the content.
        case #selector(paste(_:)): UIPasteboard.general.numberOfItems > 0
        case #selector(selectAll(_:)): true
        default: false
        }
    }

    override func selectAll(_ sender: Any?) { core.perform("select_all", pane: pane) }

    override func copy(_ sender: Any?) {
        guard let text = pytty_app_selection_text(core.handle, pane) else { return }
        UIPasteboard.general.string = String(cString: text)
        pytty_string_free(text)
    }

    /// From the edit menu, the iOS keyboard and Command V: iOS knows that the user wants it.
    override func paste(_ sender: Any?) {
        if AppModel.shared.opening == nil { pasteFromClipboard() }
    }

    /// From the key of the row.
    override func paste(itemProviders: [NSItemProvider]) {
        if AppModel.shared.opening == nil { AppModel.shared.paste(itemProviders, pane: pane) }
    }

    override func canPaste(_ itemProviders: [NSItemProvider]) -> Bool { !itemProviders.isEmpty }

    /// iOS can ask the user first. After a no there is no item, or it does not load.
    func pasteFromClipboard() {
        let clipboard = UIPasteboard.general
        let isEmpty = clipboard.numberOfItems == 0
        let items = clipboard.itemProviders
        guard items.isEmpty else { return AppModel.shared.paste(items, pane: pane) }
        AppModel.shared.problem = isEmpty ? "The clipboard is empty."
            : "iOS did not let PyTTY read the clipboard. Allow it in the iOS settings of PyTTY, at Paste from Other Apps."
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
