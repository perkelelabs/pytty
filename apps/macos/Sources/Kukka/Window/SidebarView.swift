import AppKit
import KukkaCore
import KukkaModel

/// The sidebar of a window (ADR 0030, ADR 0031): the list of its spaces at the left edge, and
/// below it the agents list. One for each `WindowGroup`; the tab window on screen hosts it
/// (`TabWindowController.hostSidebar`). It never takes the keyboard: the terminal keeps it. A
/// press on a row selects, a drag of a space row onto another row moves it there, a right
/// click on a space row opens its menu.
final class SidebarView: NSView {
    /// A press (a click, or VoiceOver's press) on space row `index`.
    var onPress: ((Int) -> Void)?
    /// A press on agent row `index`.
    var onPressAgent: ((Int) -> Void)?
    /// A row was dragged onto another row: from, to (indices).
    var onMove: ((Int, Int) -> Void)?
    /// The menu of row `index`, built at the click.
    var menuOfRow: ((Int) -> NSMenu?)?

    private let scroll = NSScrollView()
    private let stack = NSStackView()
    private let agentStack = NSStackView()
    private let noAgents = NSTextField(labelWithString: "No agents")
    private(set) var rows: [SidebarListRow] = []
    private(set) var agentRows: [SidebarListRow] = []
    /// It shows "No agents" (debug runs).
    var showsNoAgents: Bool { !noAgents.isHidden }
    /// The selection of navigation mode that was scrolled into view.
    private var scrolledTo: SidebarListRow.Item?
    /// The row a press started on, the item it showed then and where the pointer went down
    /// (window coordinates).
    private var press: (row: SidebarListRow, item: SidebarListRow.Item?, at: NSPoint)?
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
        for (list, title) in [(stack, "Spaces"), (agentStack, "Agents")] {
            list.orientation = .vertical
            list.alignment = .leading
            list.spacing = 2
            list.setAccessibilityElement(true)
            list.setAccessibilityRole(.list)
            list.setAccessibilityLabel(title)
        }
        noAgents.textColor = .secondaryLabelColor
        let content = NSStackView(views: [Self.heading("Spaces"), stack, Self.heading("Agents"), agentStack, noAgents])
        content.orientation = .vertical
        content.alignment = .leading
        content.spacing = 4
        content.setCustomSpacing(12, after: stack)
        content.translatesAutoresizingMaskIntoConstraints = false
        document.addSubview(content)
        NSLayoutConstraint.activate([
            document.topAnchor.constraint(equalTo: scroll.contentView.topAnchor),
            document.leadingAnchor.constraint(equalTo: scroll.contentView.leadingAnchor),
            document.trailingAnchor.constraint(equalTo: scroll.contentView.trailingAnchor),
            content.topAnchor.constraint(equalTo: document.topAnchor, constant: 8),
            content.leadingAnchor.constraint(equalTo: document.leadingAnchor, constant: 8),
            content.trailingAnchor.constraint(equalTo: document.trailingAnchor, constant: -8),
            content.bottomAnchor.constraint(equalTo: document.bottomAnchor, constant: -8),
            stack.widthAnchor.constraint(equalTo: content.widthAnchor),
            agentStack.widthAnchor.constraint(equalTo: content.widthAnchor),
        ])
        addSubview(scroll)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    override var acceptsFirstResponder: Bool { false }

    /// The title over a list, as a source list has it.
    private static func heading(_ title: String) -> NSTextField {
        let label = NSTextField(labelWithString: title)
        label.font = .boldSystemFont(ofSize: NSFont.smallSystemFontSize)
        label.textColor = .secondaryLabelColor
        return label
    }

    /// Shows these space rows and agent rows ("No agents" for none). A row whose data did not
    /// change is not touched: the revision that calls this changes at each title change, and
    /// Claude Code changes its title all the time while it works.
    func show(_ spaces: [SidebarListRow.Data], agents: [SidebarListRow.Data]) {
        fill(&rows, in: stack, spaces, twoLines: false)
        fill(&agentRows, in: agentStack, agents, twoLines: true)
        noAgents.isHidden = !agents.isEmpty
        scrollToSelection()
    }

    private func fill(_ rows: inout [SidebarListRow], in stack: NSStackView, _ data: [SidebarListRow.Data], twoLines: Bool) {
        while rows.count > data.count { rows.removeLast().removeFromSuperview() }
        while rows.count < data.count {
            let row = SidebarListRow(twoLines: twoLines)
            row.list = self
            stack.addArrangedSubview(row)
            row.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
            rows.append(row)
        }
        for (row, data) in zip(rows, data) { row.set(data) }
    }

    /// Scrolls a newly selected row of navigation mode into view (only a new one: the user
    /// can scroll away from it).
    private func scrollToSelection() {
        let selected = (rows + agentRows).first { $0.data?.isSelected == true }
        guard selected?.data?.item != scrolledTo else { return }
        scrolledTo = selected?.data?.item
        guard let selected else { return }
        scroll.documentView?.layoutSubtreeIfNeeded()
        selected.scrollToVisible(selected.bounds)
    }

    /// The press of a row: a space row selects its space, an agent row goes to its pane.
    func activate(_ row: SidebarListRow) {
        if let index = rows.firstIndex(of: row) { onPress?(index) }
        else if let index = agentRows.firstIndex(of: row) { onPressAgent?(index) }
    }

    // MARK: Mouse (from the rows, which get the events)

    func pressed(_ row: SidebarListRow, at point: NSPoint) {
        press = (row, row.data?.item, point)
        dragging = false
    }

    func dragged(_ row: SidebarListRow, to point: NSPoint) {
        guard let press else { return }
        if !dragging, hypot(point.x - press.at.x, point.y - press.at.y) < Self.dragDistance { return }
        dragging = true
        // Only a space row moves.
        guard let from = rows.firstIndex(of: press.row) else { return }
        let target = index(at: point)
        for (index, row) in rows.enumerated() { row.isDropTarget = index == target && index != from }
    }

    func released(_ row: SidebarListRow, at point: NSPoint) {
        defer {
            press = nil
            dragging = false
            rows.forEach { $0.isDropTarget = false }
        }
        // The list can change its order between the press and the release (`agents_sort`):
        // the row then shows another item, which the click does not take.
        guard let press, press.row.data?.item == press.item else { return }
        guard dragging, let from = rows.firstIndex(of: press.row) else {
            // A click; an agent row, which does not move, also takes a release in it after a slip.
            if !dragging || press.row.bounds.contains(press.row.convert(point, from: nil)) { activate(press.row) }
            return
        }
        // A release beside the rows changes nothing.
        if let target = index(at: point), target != from { onMove?(from, target) }
    }

    func rowMenu(of row: SidebarListRow) -> NSMenu? {
        rows.firstIndex(of: row).flatMap { menuOfRow?($0) }
    }

    /// The row under a point in window coordinates.
    private func index(at point: NSPoint) -> Int? {
        rows.firstIndex { $0.bounds.contains($0.convert(point, from: nil)) }
    }
}

/// A row of the sidebar: a status icon, then a number and a title (a space), or a title of at
/// most two lines over a subtitle (an agent pane). It never takes the keyboard; VoiceOver
/// reads it as a button with `label`, and its press is a click.
final class SidebarListRow: NSView {
    /// What a row shows: the id of a space or an agent pane.
    enum Item: Equatable {
        case space(UInt64)
        case agent(PaneID)
    }

    struct Data: Equatable {
        var item: Item
        var number: String
        var title: String
        var state: KukkaProgramState
        /// The accessible label ("Space 2, logs, Working").
        var label: String
        var toolTip: String
        /// The space on screen, or the focused agent pane of the window.
        var isCurrent: Bool
        /// The selection of navigation mode: a 2 pt frame.
        var isSelected: Bool
        /// The second line of an agent row.
        var subtitle = ""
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
    private let subtitle = NSTextField(labelWithString: "")

    /// `twoLines`: an agent row (no number; the title wraps to two lines, the subtitle under it).
    init(twoLines: Bool = false) {
        super.init(frame: .zero)
        spinner.style = .spinning
        spinner.controlSize = .small
        spinner.isIndeterminate = true
        spinner.isDisplayedWhenStopped = false
        number.textColor = .secondaryLabelColor
        number.font = .monospacedDigitSystemFont(ofSize: NSFont.systemFontSize, weight: .regular)
        title.lineBreakMode = .byTruncatingTail
        title.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        subtitle.textColor = .secondaryLabelColor
        subtitle.font = .systemFont(ofSize: NSFont.smallSystemFontSize)
        subtitle.lineBreakMode = .byTruncatingTail
        subtitle.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        let views = twoLines ? [icon, spinner, title, subtitle] : [icon, spinner, number, title]
        for view in views {
            view.translatesAutoresizingMaskIntoConstraints = false
            view.setAccessibilityElement(false)
            addSubview(view)
        }
        NSLayoutConstraint.activate([
            icon.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 6),
            icon.widthAnchor.constraint(equalToConstant: 16),
            icon.heightAnchor.constraint(equalToConstant: 16),
            spinner.centerXAnchor.constraint(equalTo: icon.centerXAnchor),
            spinner.centerYAnchor.constraint(equalTo: icon.centerYAnchor),
            spinner.widthAnchor.constraint(equalToConstant: 16),
            spinner.heightAnchor.constraint(equalToConstant: 16),
        ])
        guard twoLines else {
            NSLayoutConstraint.activate([
                heightAnchor.constraint(equalToConstant: 26),
                icon.centerYAnchor.constraint(equalTo: centerYAnchor),
                number.leadingAnchor.constraint(equalTo: icon.trailingAnchor, constant: 6),
                number.centerYAnchor.constraint(equalTo: centerYAnchor),
                number.widthAnchor.constraint(equalToConstant: 12),
                title.leadingAnchor.constraint(equalTo: number.trailingAnchor, constant: 6),
                title.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor, constant: -6),
                title.centerYAnchor.constraint(equalTo: centerYAnchor),
            ])
            return
        }
        // Two lines at most: with two windows and two spaces the heading is long.
        title.maximumNumberOfLines = 2
        title.cell?.wraps = true
        title.cell?.truncatesLastVisibleLine = true
        title.lineBreakMode = .byWordWrapping
        title.setContentCompressionResistancePriority(.required, for: .vertical)
        NSLayoutConstraint.activate([
            // The icon at the middle of the first line.
            icon.centerYAnchor.constraint(equalTo: title.firstBaselineAnchor, constant: -4),
            title.topAnchor.constraint(equalTo: topAnchor, constant: 4),
            title.leadingAnchor.constraint(equalTo: icon.trailingAnchor, constant: 6),
            title.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -6),
            subtitle.topAnchor.constraint(equalTo: title.bottomAnchor, constant: 1),
            subtitle.leadingAnchor.constraint(equalTo: title.leadingAnchor),
            subtitle.trailingAnchor.constraint(lessThanOrEqualTo: trailingAnchor, constant: -6),
            subtitle.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -4),
        ])
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    /// Sets only what changed: a label that gets the same text draws again all the same.
    func set(_ data: Data) {
        guard data != self.data else { return }
        let old = self.data
        self.data = data
        if old?.number != data.number { number.stringValue = data.number }
        if old?.title != data.title { title.stringValue = data.title }
        if old?.subtitle != data.subtitle { subtitle.stringValue = data.subtitle }
        if old?.toolTip != data.toolTip { toolTip = data.toolTip }
        if old?.state != data.state {
            let symbol = TabIndicator.symbol(for: data.state)
            icon.image = symbol.flatMap { NSImage(systemSymbolName: $0.name, accessibilityDescription: nil) }
            icon.contentTintColor = symbol?.color
            if data.state == KUKKA_PROGRAM_STATE_WORKING { spinner.startAnimation(nil) } else { spinner.stopAnimation(nil) }
        }
        if old?.isCurrent != data.isCurrent {
            title.font = data.isCurrent ? .boldSystemFont(ofSize: NSFont.systemFontSize) : .systemFont(ofSize: NSFont.systemFontSize)
        }
        if old?.isCurrent != data.isCurrent || old?.isSelected != data.isSelected { needsDisplay = true }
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
        guard let list else { return false }
        list.activate(self)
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
