import AppKit
import KukkaCore

/// Native docked multi-line composer at the bottom of the terminal area.
/// Pushing the pane container upward keeps all terminal rows visible above it.
final class ComposerView: NSView {
    static let defaultHeight: CGFloat = 112
    private static let minHeight: CGFloat = 72
    private static let gripHeight: CGFloat = 6
    private static let footerHeight: CGFloat = 34

    let textView: ComposerTextView
    private let border = NSBox()
    private let grip = NSView()
    private let scrollView = NSScrollView()
    private let placeholder = NSTextField(labelWithString: "Compose message...")
    private let hintLabel = NSTextField(labelWithString: "Return: newline   Cmd+Return: send   Option+Return: paste   Esc: close")
    private let pasteButton: NSButton
    private let sendButton: NSButton
    private let closeButton: NSButton
    private var syncing = false
    private(set) var currentHeight: CGFloat = defaultHeight

    var onChange: ((String) -> Void)?
    var onSend: ((Bool) -> Void)?
    var onClose: (() -> Void)?
    var onHeightChange: ((CGFloat) -> Void)?

    var text: String {
        get { textView.string }
        set {
            guard textView.string != newValue else { return }
            syncing = true
            textView.string = newValue
            syncing = false
            syncEmptyState()
        }
    }

    init() {
        let storage = NSTextStorage()
        let layoutManager = NSLayoutManager()
        let textContainer = NSTextContainer(size: NSSize(width: 400, height: CGFloat.greatestFiniteMagnitude))
        textContainer.widthTracksTextView = true
        layoutManager.addTextContainer(textContainer)
        storage.addLayoutManager(layoutManager)
        textView = ComposerTextView(frame: .zero, textContainer: textContainer)
        pasteButton = NSButton(title: "Paste", target: nil, action: nil)
        sendButton = NSButton(title: "Send", target: nil, action: nil)
        closeButton = NSButton(image: NSImage(systemSymbolName: "xmark", accessibilityDescription: "Close composer")!,
                               target: nil, action: nil)
        super.init(frame: .zero)

        wantsLayer = true
        layer?.backgroundColor = NSColor.windowBackgroundColor.cgColor

        border.boxType = .separator

        grip.wantsLayer = true
        let pan = NSPanGestureRecognizer(target: self, action: #selector(handleGripPan(_:)))
        grip.addGestureRecognizer(pan)

        textView.isRichText = false
        textView.isAutomaticQuoteSubstitutionEnabled = false
        textView.isAutomaticDashSubstitutionEnabled = false
        textView.isAutomaticTextReplacementEnabled = false
        textView.allowsUndo = true
        textView.font = .monospacedSystemFont(ofSize: NSFont.systemFontSize, weight: .regular)
        textView.textColor = .textColor
        textView.backgroundColor = .textBackgroundColor
        textView.textContainerInset = NSSize(width: 8, height: 8)
        textView.isVerticallyResizable = true
        textView.isHorizontallyResizable = false
        textView.autoresizingMask = [.width]
        textView.onTextChanged = { [weak self] text in
            guard let self else { return }
            self.syncEmptyState()
            if !self.syncing { self.onChange?(text) }
        }
        textView.onSubmit = { [weak self] submit in
            guard let self, !self.text.isEmpty else { return }
            self.onSend?(submit)
        }
        textView.onCancel = { [weak self] in
            self?.onClose?()
        }

        scrollView.borderType = .bezelBorder
        scrollView.hasVerticalScroller = true
        scrollView.hasHorizontalScroller = false
        scrollView.autohidesScrollers = true
        scrollView.documentView = textView

        placeholder.textColor = .placeholderTextColor
        placeholder.font = textView.font

        hintLabel.textColor = .secondaryLabelColor
        hintLabel.font = .systemFont(ofSize: NSFont.smallSystemFontSize)
        hintLabel.lineBreakMode = .byTruncatingTail

        pasteButton.bezelStyle = .rounded
        pasteButton.controlSize = .small
        pasteButton.target = self
        pasteButton.action = #selector(pastePressed)
        pasteButton.refusesFirstResponder = true

        sendButton.bezelStyle = .rounded
        sendButton.controlSize = .small
        sendButton.target = self
        sendButton.action = #selector(sendPressed)
        sendButton.refusesFirstResponder = true

        closeButton.bezelStyle = .accessoryBarAction
        closeButton.isBordered = false
        closeButton.toolTip = "Close composer (Esc; keeps draft)"
        closeButton.target = self
        closeButton.action = #selector(closePressed)
        closeButton.refusesFirstResponder = true

        for view: NSView in [border, scrollView, placeholder, grip, hintLabel, pasteButton, sendButton, closeButton] {
            addSubview(view)
        }
        syncEmptyState()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    override func resetCursorRects() {
        addCursorRect(grip.frame, cursor: .resizeUpDown)
    }

    override func layout() {
        super.layout()
        let w = bounds.width
        let h = bounds.height
        border.frame = NSRect(x: 0, y: h - 1, width: w, height: 1)
        grip.frame = NSRect(x: 0, y: h - Self.gripHeight, width: w, height: Self.gripHeight)
        let closeW: CGFloat = 24
        let sendSize = sendButton.intrinsicContentSize
        let pasteSize = pasteButton.intrinsicContentSize
        let padX: CGFloat = 10
        let footerY: CGFloat = 6
        closeButton.frame = NSRect(x: w - padX - closeW, y: footerY, width: closeW, height: 22)
        sendButton.frame = NSRect(x: closeButton.frame.minX - 6 - sendSize.width, y: footerY, width: sendSize.width, height: 22)
        pasteButton.frame = NSRect(x: sendButton.frame.minX - 6 - pasteSize.width, y: footerY, width: pasteSize.width, height: 22)
        let hintW = max(0, pasteButton.frame.minX - padX - 8)
        hintLabel.frame = NSRect(x: padX, y: footerY + 3, width: hintW, height: 16)

        let scrollY = Self.footerHeight
        let scrollH = max(0, h - scrollY - Self.gripHeight)
        scrollView.frame = NSRect(x: padX, y: scrollY, width: max(0, w - 2 * padX), height: scrollH)
        placeholder.frame = NSRect(x: padX + 13, y: scrollY + max(0, scrollH - 26), width: max(0, w - 2 * padX - 26), height: 18)
    }

    func focusEditor() {
        window?.makeFirstResponder(textView)
    }

    private func syncEmptyState() {
        let hasText = !textView.string.isEmpty
        placeholder.isHidden = hasText
        pasteButton.isEnabled = hasText
        sendButton.isEnabled = hasText
    }

    @objc private func pastePressed() {
        guard !text.isEmpty else { return }
        onSend?(false)
    }

    @objc private func sendPressed() {
        guard !text.isEmpty else { return }
        onSend?(true)
    }

    @objc private func closePressed() {
        onClose?()
    }

    private var dragStartHeight: CGFloat = defaultHeight

    @objc private func handleGripPan(_ recognizer: NSPanGestureRecognizer) {
        switch recognizer.state {
        case .began:
            dragStartHeight = currentHeight
        case .changed:
            let dy = recognizer.translation(in: self).y
            let maxH = max(160, (superview?.bounds.height ?? 600) * 0.5)
            let next = min(max(dragStartHeight + dy, Self.minHeight), maxH).rounded()
            if next != currentHeight {
                currentHeight = next
                onHeightChange?(next)
            }
        default:
            break
        }
    }
}

final class ComposerTextView: NSTextView {
    var onTextChanged: ((String) -> Void)?
    var onSubmit: ((Bool) -> Void)?
    var onCancel: (() -> Void)?

    override func didChangeText() {
        super.didChangeText()
        onTextChanged?(string)
    }

    override func keyDown(with event: NSEvent) {
        let mods = event.modifierFlags.intersection([.command, .control, .option, .shift])
        let isReturn = event.keyCode == 36 || event.keyCode == 76
        if event.keyCode == 53 && mods.isEmpty {
            onCancel?()
            return
        }
        if isReturn && (mods == .command || mods == .control) {
            onSubmit?(true)
            return
        }
        if isReturn && mods == .option {
            onSubmit?(false)
            return
        }
        super.keyDown(with: event)
    }
}
