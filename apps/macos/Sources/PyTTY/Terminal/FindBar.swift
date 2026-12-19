import AppKit
import PyTTYModel

/// The find bar floating at the top right of a pane, laid out like the system find bars:
/// search field, case and regex toggles, "3 of 17", previous / next, Done. It only reports
/// what the user does; the pane runs the search in the core.
final class FindBar: NSVisualEffectView, NSSearchFieldDelegate {
    var onChange: ((_ pattern: String, _ regex: Bool, _ caseSensitive: Bool?) -> Void)?
    var onNext: (() -> Void)?
    var onPrevious: (() -> Void)?
    var onClose: (() -> Void)?

    let field = NSSearchField()
    private let caseButton = FindBar.toggle("Aa", tip: "Match Case")
    private let regexButton = FindBar.toggle(".*", tip: "Regular Expression")
    private let count = NSTextField(labelWithString: "")
    private let navigation = NSSegmentedControl()
    private let done = NSButton(title: "Done", target: nil, action: nil)

    init() {
        super.init(frame: NSRect(x: 0, y: 0, width: 420, height: 36))
        material = .popover
        blendingMode = .withinWindow
        state = .active
        wantsLayer = true
        layer?.cornerRadius = 8
        layer?.borderWidth = 0.5
        layer?.borderColor = NSColor.separatorColor.cgColor

        field.placeholderString = "Find"
        field.delegate = self
        field.sendsSearchStringImmediately = true
        field.target = self
        field.action = #selector(fieldChanged)
        caseButton.target = self
        caseButton.action = #selector(fieldChanged)
        regexButton.target = self
        regexButton.action = #selector(fieldChanged)
        count.textColor = .secondaryLabelColor
        count.font = .monospacedDigitSystemFont(ofSize: NSFont.smallSystemFontSize, weight: .regular)
        count.alignment = .right

        navigation.segmentCount = 2
        navigation.trackingMode = .momentary
        navigation.segmentStyle = .separated
        navigation.setImage(NSImage(systemSymbolName: "chevron.up", accessibilityDescription: "Previous"), forSegment: 0)
        navigation.setImage(NSImage(systemSymbolName: "chevron.down", accessibilityDescription: "Next"), forSegment: 1)
        navigation.setToolTip("Previous match (newer output)", forSegment: 0)
        navigation.setToolTip("Next match (older output)", forSegment: 1)
        navigation.target = self
        navigation.action = #selector(navigate)
        done.bezelStyle = .push
        done.controlSize = .small
        done.target = self
        done.action = #selector(close)

        let stack = NSStackView(views: [field, caseButton, regexButton, count, navigation, done])
        stack.orientation = .horizontal
        stack.spacing = FindBarLayout.spacing
        let inset = FindBarLayout.inset
        stack.edgeInsets = NSEdgeInsets(top: 6, left: inset, bottom: 6, right: inset)
        stack.translatesAutoresizingMaskIntoConstraints = false
        addSubview(stack)
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: trailingAnchor),
            stack.topAnchor.constraint(equalTo: topAnchor),
            stack.bottomAnchor.constraint(equalTo: bottomAnchor),
        ])
        // Fixed widths: `FindBarLayout` decides which controls fit from them.
        for (view, control) in controls {
            view.widthAnchor.constraint(equalToConstant: FindBarLayout.width(of: control)).isActive = true
        }
        let fieldMin = field.widthAnchor.constraint(greaterThanOrEqualToConstant: FindBarLayout.fieldMin)
        fieldMin.priority = .defaultHigh
        fieldMin.isActive = true
        setAccessibilityRole(.group)
        setAccessibilityLabel("Find")
    }

    /// The text of the count, "3 of 17" (debug scripts).
    var countText: String { count.stringValue }

    var controls: [(NSView, FindBarLayout.Control)] {
        [(caseButton, .matchCase), (regexButton, .regex), (count, .count), (navigation, .navigation), (done, .close)]
    }

    /// Hides the controls that do not fit a bar of the width that `FindBarLayout` gave.
    func show(controls shown: Set<FindBarLayout.Control>) {
        for (view, control) in controls { view.isHidden = !shown.contains(control) }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    private static func toggle(_ title: String, tip: String) -> NSButton {
        let b = NSButton(title: title, target: nil, action: nil)
        b.setButtonType(.pushOnPushOff)
        b.bezelStyle = .accessoryBarAction
        b.font = .monospacedSystemFont(ofSize: NSFont.smallSystemFontSize, weight: .medium)
        b.toolTip = tip
        b.setAccessibilityLabel(tip)
        return b
    }

    var pattern: String {
        get { field.stringValue }
        set {
            field.stringValue = newValue
            fieldChanged()
        }
    }

    var isRegex: Bool { regexButton.state == .on }

    /// Sets the toggles (scripts); the search reruns.
    func setOptions(regex: Bool, caseSensitive: Bool) {
        regexButton.state = regex ? .on : .off
        caseButton.state = caseSensitive ? .on : .off
        fieldChanged()
    }
    /// nil: smart case (sensitive only with an uppercase letter).
    var caseSensitive: Bool? { caseButton.state == .on ? true : nil }

    /// The pattern is invalid: counts of the previous search must not show until it is fixed.
    private(set) var hasError = false

    /// "3 of 17", "No matches", or an error (the field turns red).
    func show(status: SearchStatus?, error: String? = nil) {
        hasError = error != nil
        field.textColor = error == nil ? .controlTextColor : .systemRed
        count.toolTip = error
        guard error == nil else {
            count.stringValue = "Invalid"
            return
        }
        guard let status, !pattern.isEmpty else {
            count.stringValue = ""
            return
        }
        let more = status.truncated ? "+" : ""
        count.stringValue = status.total == 0 ? "No matches"
            : status.selected.map { "\($0 + 1) of \(status.total)\(more)" } ?? "\(status.total)\(more) matches"
    }

    @objc private func fieldChanged() {
        onChange?(field.stringValue, isRegex, caseSensitive)
    }

    @objc private func navigate() {
        navigation.selectedSegment == 0 ? onPrevious?() : onNext?()
    }

    @objc private func close() { onClose?() }

    // Return: next match, Shift-Return: previous, Escape: close.
    func control(_ control: NSControl, textView: NSTextView, doCommandBy selector: Selector) -> Bool {
        switch selector {
        case #selector(NSResponder.insertNewline(_:)):
            if NSApp.currentEvent?.modifierFlags.contains(.shift) == true { onPrevious?() } else { onNext?() }
            return true
        case #selector(NSResponder.cancelOperation(_:)):
            onClose?()
            return true
        default:
            return false
        }
    }
}
