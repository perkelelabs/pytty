import AppKit

/// Non-modal "Relaunch to Update" banner over a terminal window (the hotkey panel too).
/// The core decides the words (`UpdateNoticeInfo`). Dismiss hides it across every window;
/// ticking the check box saves the build as declined so its notice does not return.
final class UpdateBanner: NSVisualEffectView {
    private let label = NSTextField(wrappingLabelWithString: "")
    private let decline = NSButton(checkboxWithTitle: "", target: nil, action: nil)
    private let relaunch = NSButton(title: "", target: nil, action: nil)
    private let dismissButton = NSButton(title: "", target: nil, action: nil)

    var onRelaunch: (() -> Void)?
    var onDismiss: ((Bool) -> Void)?

    private(set) var info: UpdateNoticeInfo?

    func show(_ info: UpdateNoticeInfo) {
        self.info = info
        label.stringValue = info.text
        label.toolTip = info.text
        decline.title = info.declineLabel
        decline.state = .off
        relaunch.title = info.relaunchLabel
        dismissButton.title = info.dismissLabel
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

        let icon = NSImageView(image: NSImage(systemSymbolName: "arrow.down.circle.fill",
                                              accessibilityDescription: "Update available")!)
        icon.contentTintColor = .controlAccentColor

        label.maximumNumberOfLines = 3
        label.lineBreakMode = .byTruncatingTail
        label.font = .systemFont(ofSize: NSFont.smallSystemFontSize)
        label.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)

        decline.controlSize = .small
        decline.font = .systemFont(ofSize: NSFont.smallSystemFontSize)

        relaunch.controlSize = .small
        relaunch.bezelColor = .controlAccentColor
        relaunch.target = self
        relaunch.action = #selector(relaunchPressed)

        dismissButton.controlSize = .small
        dismissButton.target = self
        dismissButton.action = #selector(dismissPressed)

        let buttons = NSStackView(views: [decline, relaunch, dismissButton])
        buttons.spacing = 8
        buttons.alignment = .centerY

        let textColumn = NSStackView(views: [label, buttons])
        textColumn.orientation = .vertical
        textColumn.alignment = .leading
        textColumn.spacing = 4

        let row = NSStackView(views: [icon, textColumn])
        row.spacing = 8
        row.alignment = .top
        row.edgeInsets = NSEdgeInsets(top: 6, left: 10, bottom: 6, right: 10)
        row.translatesAutoresizingMaskIntoConstraints = false
        addSubview(row)
        NSLayoutConstraint.activate([
            row.leadingAnchor.constraint(equalTo: leadingAnchor),
            row.trailingAnchor.constraint(equalTo: trailingAnchor),
            row.topAnchor.constraint(equalTo: topAnchor),
            row.bottomAnchor.constraint(equalTo: bottomAnchor),
        ])

        setAccessibilityRole(.group)
        setAccessibilityLabel("Update available")
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    /// Automation helpers (DebugAutomation).
    func pressRelaunch() { relaunch.performClick(nil) }
    func pressDismiss(neverAgain: Bool = false) {
        decline.state = neverAgain ? .on : .off
        dismissButton.performClick(nil)
    }

    @objc private func relaunchPressed() { onRelaunch?() }
    @objc private func dismissPressed() { onDismiss?(decline.state == .on) }
}
