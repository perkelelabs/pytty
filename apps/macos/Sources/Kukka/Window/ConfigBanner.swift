import AppKit

/// "Config problem" banner over a terminal window: the first problem and the number of the
/// others, the button of its fix, "Open Configuration" or "Show Problems", and a close
/// button. The core decides the words. Non-modal; it goes away after a clean reload.
final class ConfigBanner: NSVisualEffectView {
    private let label = NSTextField(wrappingLabelWithString: "")

    private let fix = NSButton(title: "", target: nil, action: nil)
    private let more = NSButton(title: "", target: nil, action: nil)
    private var info: ConfigBannerInfo?

    func show(_ info: ConfigBannerInfo) {
        self.info = info
        label.stringValue = info.text
        label.toolTip = info.text
        fix.title = info.first.fixLabel
        fix.toolTip = info.first.fixDescription
        fix.isHidden = info.first.fixLabel.isEmpty
        more.title = info.moreLabel
        isHidden = false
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
        for button in [fix, more] {
            button.controlSize = .small
            button.target = self
        }
        fix.action = #selector(applyFix)
        more.action = #selector(showMore)
        let close = NSButton(image: NSImage(systemSymbolName: "xmark", accessibilityDescription: "Dismiss")!,
                             target: nil, action: nil)
        close.isBordered = false
        close.target = self
        close.action = #selector(dismiss)

        let stack = NSStackView(views: [icon, label, fix, more, close])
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

    func pressFix() { fix.performClick(nil) }
    func pressMore() { more.performClick(nil) }

    @objc private func applyFix() {
        if let info { ConfigProblemFix.run(info.first, in: window) }
    }

    @objc private func showMore() {
        if info?.showsProblems == true {
            AppDelegate.shared.showProblems()
        } else {
            AppDelegate.shared.openConfigFile()
        }
    }

    @objc private func dismiss() { isHidden = true }
}
