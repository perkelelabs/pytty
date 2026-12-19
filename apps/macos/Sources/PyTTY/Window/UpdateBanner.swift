import AppKit
import PyTTYModel

/// Full-width top "Relaunch to Update" banner bar of a terminal window (the hotkey panel too).
/// The core decides the words (`UpdateNoticeInfo`). Dismiss hides it across every window;
/// ticking the check box saves the build as declined so its notice does not return.
final class UpdateBanner: NSVisualEffectView {
    private let tintView = NSView()
    private let contentView = UpdateBannerContentView()
    private let icon: NSImageView
    private let label = NSTextField(wrappingLabelWithString: "")
    private let decline = NSButton(checkboxWithTitle: "", target: nil, action: nil)
    private let dismissButton = NSButton(title: "", target: nil, action: nil)
    private let relaunch = NSButton(title: "", target: nil, action: nil)
    private let separator = NSView()

    var onRelaunch: (() -> Void)?
    var onDismiss: ((Bool) -> Void)?

    private(set) var info: UpdateNoticeInfo?

    func show(_ info: UpdateNoticeInfo) {
        self.info = info
        label.stringValue = info.text
        label.toolTip = info.text
        decline.title = info.declineLabel
        decline.state = .off
        dismissButton.title = info.dismissLabel
        relaunch.title = info.relaunchLabel
        isHidden = false
        needsLayout = true
    }

    init() {
        let symbol = NSImage(
            systemSymbolName: "arrow.down.circle.fill",
            accessibilityDescription: "Update available"
        )?.withSymbolConfiguration(.init(pointSize: 15, weight: .medium))
        icon = NSImageView(image: symbol ?? NSImage())
        super.init(frame: .zero)

        material = .headerView
        blendingMode = .withinWindow
        state = .active

        tintView.wantsLayer = true
        separator.wantsLayer = true
        contentView.clipsToBounds = true

        icon.contentTintColor = .controlAccentColor

        let font = NSFont.systemFont(ofSize: NSFont.systemFontSize)
        label.maximumNumberOfLines = 3
        label.lineBreakMode = .byTruncatingTail
        label.font = .systemFont(ofSize: NSFont.systemFontSize, weight: .medium)
        label.textColor = .labelColor

        decline.controlSize = .regular
        decline.font = font

        dismissButton.controlSize = .regular
        dismissButton.bezelStyle = .push
        dismissButton.font = font
        dismissButton.target = self
        dismissButton.action = #selector(dismissPressed)

        relaunch.controlSize = .regular
        relaunch.bezelStyle = .push
        relaunch.bezelColor = .controlAccentColor
        relaunch.font = font
        relaunch.target = self
        relaunch.action = #selector(relaunchPressed)

        addSubview(tintView)
        addSubview(contentView)
        for view in [icon, label, decline, dismissButton, relaunch, separator] as [NSView] {
            contentView.addSubview(view)
        }

        updateAppearanceColors()
        setAccessibilityRole(.group)
        setAccessibilityLabel("Update available")
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    /// Required bar height for `width` points (1 row on wide windows, 2–3 rows on narrower ones).
    func height(forWidth width: CGFloat) -> CGFloat {
        computeLayout(forWidth: width).height
    }

    override func layout() {
        super.layout()
        tintView.frame = bounds
        contentView.frame = bounds
        let l = computeLayout(forWidth: bounds.width)
        icon.frame = icon.frame(forAlignmentRect: l.icon)
        label.frame = label.frame(forAlignmentRect: l.label)
        decline.frame = decline.frame(forAlignmentRect: l.decline)
        dismissButton.frame = dismissButton.frame(forAlignmentRect: l.dismiss)
        relaunch.frame = relaunch.frame(forAlignmentRect: l.relaunch)
        separator.frame = l.separator
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        updateAppearanceColors()
    }

    private func updateAppearanceColors() {
        effectiveAppearance.performAsCurrentDrawingAppearance {
            tintView.layer?.backgroundColor = NSColor.controlAccentColor.withAlphaComponent(0.08).cgColor
            separator.layer?.backgroundColor = NSColor.separatorColor.cgColor
        }
    }

    private func computeLayout(forWidth width: CGFloat) -> UpdateBannerLayout.Result {
        let singleLine = measureLabel(maxWidth: 10_000)
        let metrics = UpdateBannerLayout.Metrics(
            icon: visualSize(of: icon),
            singleLineLabel: singleLine,
            decline: visualSize(of: decline),
            dismiss: visualSize(of: dismissButton),
            relaunch: visualSize(of: relaunch)
        )
        return UpdateBannerLayout.compute(width: width, metrics: metrics) { maxWidth in
            self.measureLabel(maxWidth: maxWidth).height
        }
    }

    private func visualSize(of view: NSView) -> CGSize {
        let fitting = view.fittingSize
        let rect = view.alignmentRect(forFrame: NSRect(origin: .zero, size: fitting))
        return CGSize(width: ceil(rect.width), height: ceil(rect.height))
    }

    private func measureLabel(maxWidth: CGFloat) -> CGSize {
        let raw = label.cell?.cellSize(forBounds: NSRect(x: 0, y: 0, width: maxWidth, height: 10_000))
            ?? label.fittingSize
        let rect = label.alignmentRect(forFrame: NSRect(origin: .zero, size: raw))
        return CGSize(width: ceil(rect.width) + 1, height: ceil(rect.height))
    }

    /// Automation helpers (DebugAutomation).
    func pressRelaunch() { relaunch.performClick(nil) }
    func pressDismiss(neverAgain: Bool = false) {
        decline.state = neverAgain ? .on : .off
        dismissButton.performClick(nil)
    }

    @objc private func relaunchPressed() { onRelaunch?() }
    @objc private func dismissPressed() { onDismiss?(decline.state == .on) }
}

private final class UpdateBannerContentView: NSView {
    override var isFlipped: Bool { true }
}
