import AppKit

/// "Config problem" banner over a terminal window: the message, "Open Config File",
/// "Settings…" and a close button. Non-modal; it goes away after a clean reload.
final class ConfigBanner: NSVisualEffectView {
    private let label = NSTextField(wrappingLabelWithString: "")

    var message: String {
        get { label.stringValue }
        set {
            label.stringValue = newValue
            label.toolTip = newValue
            isHidden = false
        }
    }

    init() {
        super.init(frame: .zero)
        material = .popover
        blendingMode = .withinWindow
        state = .active
        wantsLayer = true
        layer?.cornerRadius = 8
        layer?.borderWidth = 0.5
        layer?.borderColor = NSColor.separatorColor.cgColor

        let icon = NSImageView(image: NSImage(systemSymbolName: "exclamationmark.triangle.fill",
                                              accessibilityDescription: "Config problem")!)
        icon.contentTintColor = .systemYellow
        label.maximumNumberOfLines = 3
        label.lineBreakMode = .byTruncatingTail
        label.font = .systemFont(ofSize: NSFont.smallSystemFontSize)
        label.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let open = NSButton(title: "Open Config File", target: nil, action: nil)
        open.controlSize = .small
        open.target = self
        open.action = #selector(openConfig)
        let close = NSButton(image: NSImage(systemSymbolName: "xmark", accessibilityDescription: "Dismiss")!,
                             target: nil, action: nil)
        close.isBordered = false
        close.target = self
        close.action = #selector(dismiss)

        let stack = NSStackView(views: [icon, label, open, close])
        stack.spacing = 8
        stack.alignment = .centerY
        stack.edgeInsets = NSEdgeInsets(top: 6, left: 10, bottom: 6, right: 8)
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: trailingAnchor),
            stack.topAnchor.constraint(equalTo: topAnchor),
            stack.bottomAnchor.constraint(equalTo: bottomAnchor),
        ])
        setAccessibilityRole(.group)
        setAccessibilityLabel("Config problem")
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    @objc private func openConfig() { AppDelegate.shared.openConfigFile() }
    @objc private func dismiss() { isHidden = true }
}
