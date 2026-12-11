import AppKit
import KukkaCore

/// The sidebar of a window (ADR 0030): the list of its spaces at the left edge. One for
/// each `WindowGroup`; the tab window on screen hosts it (`TabWindowController.hostSidebar`).
/// It never takes the keyboard: the terminal keeps it. A press on a row selects, a drag of a
/// row onto another row moves it there, a right click opens the menu of the row.
final class SidebarView: NSView {
    /// A press (a click, or VoiceOver's press) on row `index`.
    var onPress: ((Int) -> Void)?
    /// A row was dragged onto another row: from, to (indices).
    var onMove: ((Int, Int) -> Void)?
    /// The menu of row `index`, built at the click.
    var menuOfRow: ((Int) -> NSMenu?)?

    private let scroll = NSScrollView()
    private let stack = NSStackView()
    private(set) var rows: [SidebarListRow] = []
    /// The row a drag started on and where the pointer went down (window coordinates).
    private var press: (row: Int, at: NSPoint)?
    private var dragging = false
    /// Under 4 pt of motion a press is a click.
    private static let dragDistance: CGFloat = 4

    override init(frame: NSRect) {
        super.init(frame: frame)
        scroll.drawsBackground = false
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.frame = bounds
        scroll.autoresizingMask = [.width, .height]
        let document = FlippedView()
        document.translatesAutoresizingMaskIntoConstraints = false
        scroll.documentView = document
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 2
        stack.translatesAutoresizingMaskIntoConstraints = false
        stack.setAccessibilityElement(true)
        stack.setAccessibilityRole(.list)
        stack.setAccessibilityLabel("Spaces")
        document.addSubview(stack)
        NSLayoutConstraint.activate([
            document.topAnchor.constraint(equalTo: scroll.contentView.topAnchor),
            document.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor),
            document.trailingAnchor.constraint(equalTo: scroll.contentView.trailingAnchor),
            stack.topAnchor.constraint(equalTo: document.topAnchor, constant: 8),
            stack.leadingAnchor.constraint(equalTo: document.leadingAnchor, constant: 8),
            stack.trailingAnchor.constraint(equalTo: document.trailingAnchor, constant: -8),
            stack.bottomAnchor.constraint(equalTo: document.bottomAnchor, constant: -8),
        ])
        addSubview(scroll)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    override var acceptsFirstResponder: Bool { false }

    /// Shows these rows; a row whose data did not change is not touched (the revision that
    /// calls this changes at each title change).
    func show(_ data: [SidebarListRow.Data]) {
        while rows.count > data.count { rows.removeLast().removeFromSuperview() }
        while rows.count < data.count {
            let row = SidebarListRow()
            row.list = self
            stack.addArrangedSubview(row)
            row.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
            rows.append(row)
        }
        for (row, data) in zip(rows, data) { row.set(data) }
    }

    // MARK: Mouse (from the rows, which get the events)

    func pressed(_ row: SidebarListRow, at point: NSPoint) {
        guard let index = rows.firstIndex(of: row) else { return }
        press = (index, point)
        dragging = false
    }

    func dragged(_ row: SidebarListRow, to point: NSPoint) {
        guard let press else { return }
        if !dragging, hypot(point.x - press.at.x, point.y - press.at.y) < Self.dragDistance { return }
        dragging = true
        let target = index(at: point)
        for (index, row) in rows.enumerated() { row.isDropTarget = index == target && index != press.row }
    }

    func released(_ row: SidebarListRow, at point: NSPoint) {
        defer {
            press = nil
            dragging = false
            rows.forEach { $0.isDropTarget = false }
        }
        guard let press else { return }
        guard dragging else { return onPress?(press.row) ?? () }
        // A release beside the rows changes nothing.
        if let target = index(at: point), target != press.row { onMove?(press.row, target) }
    }

    func rowMenu(of row: SidebarListRow) -> NSMenu? {
        rows.firstIndex(of: row).flatMap { menuOfRow?($0) }
    }

    /// The row under a point in window coordinates.
    private func index(at point: NSPoint) -> Int? {
        rows.firstIndex { $0.bounds.contains($0.convert(point, from: nil)) }
    }
}

/// A row of the sidebar: a status icon, a number and a title. Not specific to spaces (the
/// agents list will use it too). It never takes the keyboard; VoiceOver reads it as a button
/// with `label`, and its press is a click.
final class SidebarListRow: NSView {
    struct Data: Equatable {
        var number: String
        var title: String
        var state: KukkaProgramState
        /// The accessible label ("Space 2, logs, Working").
        var label: String
        var toolTip: String
        /// The space on screen.
        var isCurrent: Bool
        /// The selection of navigation mode: a 2 pt frame.
        var isSelected: Bool
    }

    weak var list: SidebarView?
    private(set) var data: Data?
    /// Under the pointer of a row drag.
    var isDropTarget = false {
        didSet { if oldValue != isDropTarget { needsDisplay = true } }
    }
    private let icon = NSImageView()
    private let spinner = NSProgressIndicator()
    private let number = NSTextField(labelWithString: "")
    private let title = NSTextField(labelWithString: "")

    init() {
        super.init(frame: .zero)
        spinner.style = .spinning
        spinner.controlSize = .small
        spinner.isIndeterminate = true
        spinner.isDisplayedWhenStopped = false
        number.textColor = .secondaryLabelColor
        number.font = .monospacedDigitSystemFont(ofSize: NSFont.systemFontSize, weight: .regular)
        title.lineBreakMode = .byTruncatingTail
        title.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        for view in [icon, spinner, number, title] {
            view.translatesAutoresizingMaskIntoConstraints = false
            view.setAccessibilityElement(false)
            addSubview(view)
        }
        NSLayoutConstraint.activate([
            heightAnchor.constraint(equalToConstant: 26),
            icon.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 6),
            icon.centerYAnchor.constraint(equalTo: centerYAnchor),
            icon.widthAnchor.constraint(equalToConstant: 16),
            icon.heightAnchor.constraint(equalToConstant: 16),
            spinner.centerXAnchor.constraint(equalTo: icon.centerXAnchor),
            spinner.centerYAnchor.constraint(equalTo: icon.centerYAnchor),
            spinner.widthAnchor.constraint(equalToConstant: 16),
            spinner.heightAnchor.constraint(equalToConstant: 16),
            number.leadingAnchor.constraint(equalTo: icon.trailingAnchor, constant: 6),
            number.centerYAnchor.constraint(equalTo: centerYAnchor),
            number.widthAnchor.constraint(equalToConstant: 12),
            title.leadingAnchor.constraint(equalTo: number.trailingAnchor, constant: 6),
            title.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor, constant: -6),
            title.centerYAnchor.constraint(equalTo: centerYAnchor),
        ])
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    func set(_ data: Data) {
        guard data != self.data else { return }
        let old = self.data
        self.data = data
        number.stringValue = data.number
        title.stringValue = data.title
        toolTip = data.toolTip
        if old?.state != data.state {
            let symbol = TabIndicator.symbol(for: data.state)
            icon.image = symbol.flatMap { NSImage(systemSymbolName: $0.name, accessibilityDescription: nil) }
            icon.contentTintColor = symbol?.color
            if data.state == KUKKA_PROGRAM_STATE_WORKING { spinner.startAnimation(nil) } else { spinner.stopAnimation(nil) }
        }
        title.font = data.isCurrent ? .boldSystemFont(ofSize: NSFont.systemFontSize) : .systemFont(ofSize: NSFont.systemFontSize)
        needsDisplay = true
    }

    override func draw(_ dirtyRect: NSRect) {
        let shape = NSBezierPath(roundedRect: bounds.insetBy(dx: 1, dy: 1), xRadius: 5, yRadius: 5)
        if data?.isCurrent == true {
            NSColor.unemphasizedSelectedContentBackgroundColor.setFill()
            shape.fill()
        }
        if isDropTarget {
            NSColor.controlAccentColor.withAlphaComponent(0.3).setFill()
            shape.fill()
        }
        if data?.isSelected == true {
            // The selection of navigation mode, over the colour of the space on screen.
            let frame = NSBezierPath(roundedRect: bounds.insetBy(dx: 1, dy: 1), xRadius: 5, yRadius: 5)
            frame.lineWidth = 2
            NSColor.controlAccentColor.setStroke()
            frame.stroke()
        }
    }

    override var acceptsFirstResponder: Bool { false }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    /// The row takes the clicks on its labels too.
    override func hitTest(_ point: NSPoint) -> NSView? {
        frame.contains(point) ? self : nil
    }

    override func mouseDown(with event: NSEvent) { list?.pressed(self, at: event.locationInWindow) }
    override func mouseDragged(with event: NSEvent) { list?.dragged(self, to: event.locationInWindow) }
    override func mouseUp(with event: NSEvent) { list?.released(self, at: event.locationInWindow) }
    override func menu(for event: NSEvent) -> NSMenu? { list?.rowMenu(of: self) }

    // MARK: Accessibility

    override func isAccessibilityElement() -> Bool { true }
    override func accessibilityRole() -> NSAccessibility.Role? { .button }
    override func accessibilityLabel() -> String? { data?.label }

    override func accessibilityPerformPress() -> Bool {
        guard let list, let index = list.rows.firstIndex(of: self) else { return false }
        list.onPress?(index)
        return true
    }
}

/// A menu item that runs a closure (the menu of a sidebar row).
func closureMenuItem(_ title: String, enabled: Bool = true, _ run: @escaping () -> Void) -> NSMenuItem {
    let action = MenuAction(run)
    let item = NSMenuItem(title: title, action: #selector(MenuAction.run(_:)), keyEquivalent: "")
    item.target = action
    // The item keeps its target, which a menu item does not retain.
    item.representedObject = action
    item.isEnabled = enabled
    return item
}

private final class MenuAction: NSObject {
    private let body: () -> Void
    init(_ body: @escaping () -> Void) { self.body = body }
    @objc func run(_ sender: Any?) { body() }
}

private final class FlippedView: NSView {
    override var isFlipped: Bool { true }
}
