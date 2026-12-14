import AppKit
import KukkaCore
import KukkaModel

/// The sidebar of a window (ADR 0030, ADR 0031): the list of its spaces above and the
/// agents list below, each in its own scroll view with its heading fixed above it and a
/// draggable horizontal divider between them. Styled from the terminal's colours and font
/// (`SidebarLook`). One per `WindowGroup`; the tab window on screen hosts it
/// (`TabWindowController.hostSidebar`). It never takes keyboard focus.
final class SidebarView: NSView {
    /// A press (a click, or VoiceOver's press) on space row `index`.
    var onPress: ((Int) -> Void)?
    /// A press on row `index` of the agents list (an agent pane or a space heading).
    var onPressAgent: ((Int) -> Void)?
    /// A space row was dragged onto another space row: from, to (indices).
    var onMove: ((Int, Int) -> Void)?
    /// The context menu of space row `index`, built at the click.
    var menuOfRow: ((Int) -> NSMenu?)?
    /// A click on the sort label at the right of the `agents` heading.
    var onToggleSort: (() -> Void)?
    /// The divider grip was dragged to a share in parts of 1000.
    var onDragDivider: ((UInt32) -> Void)?
    /// A double click on the divider grip resets it to the default place.
    var onResetDivider: (() -> Void)?

    private let spacesHeading = SidebarView.makeHeading("spaces")
    private let spacesScroll = SidebarView.makeScrollView()
    private let spacesDoc = SidebarListDocument(label: "Spaces")

    private let dividerLine = NSView()
    let dividerGrip = SidebarDividerGrip()

    let agentsHeader = FlippedView()
    let agentsHeading = SidebarView.makeHeading("agents")
    let sortButton = SidebarSortButton()
    private let agentsScroll = SidebarView.makeScrollView()
    private let agentsDoc = SidebarListDocument(label: "Agents")
    private let noAgents = NSTextField(labelWithString: "no agents")

    private(set) var rows: [SidebarListRow] = []
    private(set) var agentRows: [SidebarListRow] = []
    /// True while the agents list shows the `no agents` placeholder (debug runs).
    var showsNoAgents: Bool { !noAgents.isHidden }

    /// The resolved colours and fonts of the sidebar.
    var look: SidebarLook? {
        didSet {
            guard look != oldValue, let look else { return }
            applyLook(look)
        }
    }
    /// The share of the spaces list in parts of 1000 (`kukka_app_sidebar_split`), or nil for
    /// the default place (5 empty space rows below the last space row).
    var dividerShare: UInt32? {
        didSet { if oldValue != dividerShare { needsLayout = true } }
    }
    /// Last laid-out Y position of the horizontal divider (debug runs).
    private(set) var dividerY: CGFloat = 0

    /// The selection of navigation mode that was scrolled into view.
    private var scrolledTo: SidebarListRow.Item?
    /// The row a press started on, the item it showed then and where the pointer went down
    /// (window coordinates).
    private var press: (row: SidebarListRow, item: SidebarListRow.Item?, at: NSPoint)?
    private var dragging = false
    /// Under 4 pt of motion a press is a click.
    static let dragDistance: CGFloat = 4
    private static let headingTop: CGFloat = 6
    private static let headingBottom: CGFloat = 2
    private static let horizontalInset: CGFloat = 6

    override init(frame: NSRect) {
        super.init(frame: frame)
        spacesScroll.documentView = spacesDoc
        agentsScroll.documentView = agentsDoc

        dividerLine.wantsLayer = true
        dividerLine.layer?.backgroundColor = NSColor.separatorColor.cgColor

        noAgents.lineBreakMode = .byClipping
        noAgents.usesSingleLineMode = true
        noAgents.setAccessibilityElement(true)
        noAgents.setAccessibilityRole(.staticText)
        agentsDoc.addSubview(noAgents)

        sortButton.onPress = { [weak self] in self?.onToggleSort?() }
        agentsHeader.addSubview(agentsHeading)
        agentsHeader.addSubview(sortButton)

        dividerGrip.onDrag = { [weak self] pointInWindow in
            guard let self else { return }
            let y = self.convert(pointInWindow, from: nil).y
            let (top, bottom) = self.sectionExtents(width: self.bounds.width)
            let share = SidebarSplitLayout.share(at: Double(y), height: Double(self.bounds.height),
                                                 top: top, bottom: bottom)
            self.onDragDivider?(share)
        }
        dividerGrip.onDoubleClick = { [weak self] in self?.onResetDivider?() }

        for view in [spacesHeading, spacesScroll, dividerLine, agentsHeader, agentsScroll, dividerGrip] {
            addSubview(view)
        }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { false }

    private static func makeHeading(_ title: String) -> NSTextField {
        let label = NSTextField(labelWithString: title)
        label.lineBreakMode = .byTruncatingTail
        label.usesSingleLineMode = true
        label.setAccessibilityElement(false)
        return label
    }

    private static func makeScrollView() -> NSScrollView {
        let scroll = NSScrollView()
        scroll.drawsBackground = false
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.borderType = .noBorder
        return scroll
    }

    private func applyLook(_ look: SidebarLook) {
        spacesHeading.font = look.boldFont
        spacesHeading.textColor = look.dim
        agentsHeading.font = look.boldFont
        agentsHeading.textColor = look.dim
        noAgents.font = look.font
        noAgents.textColor = look.dim
        sortButton.applyLook(look)
        rows.forEach { $0.applyLook(look) }
        agentRows.forEach { $0.applyLook(look) }
        needsLayout = true
    }

    /// Updates the sort label next to the `agents` heading (`grouped` or `priority`).
    func setSortLabel(_ label: String) {
        guard sortButton.label != label else { return }
        sortButton.label = label
        needsLayout = true
    }

    /// Minimum width of the sidebar: at least `SidebarWidth.minimum`, and wide enough so
    /// `"no agents"` never truncates with an ellipsis at large font sizes.
    var minimumWidth: CGFloat {
        let noAgentsWidth = ceil(noAgents.intrinsicContentSize.width) + Self.horizontalInset * 2
        return max(CGFloat(SidebarWidth.minimum), noAgentsWidth)
    }

    /// Minimum height of the sidebar: the two headings and the separator line.
    var minimumHeight: CGFloat {
        headingHeight * 2 + CGFloat(SidebarSplitLayout.separator)
    }

    private var headingHeight: CGFloat {
        let lineH = look?.lineHeight ?? 16
        return Self.headingTop + lineH + Self.headingBottom
    }

    /// Shows these space rows and agent rows (`no agents` for none). Rows whose data did not
    /// change are untouched: `agentPanesRevision` changes on every pane title change.
    func show(_ spaces: [SidebarListRow.Data], agents: [SidebarListRow.Data]) {
        fill(&rows, in: spacesDoc, spaces)
        fill(&agentRows, in: agentsDoc, agents)
        noAgents.isHidden = !agents.isEmpty
        needsLayout = true
        layoutSubtreeIfNeeded()
        scrollToSelection()
    }

    private func fill(_ list: inout [SidebarListRow], in doc: SidebarListDocument, _ data: [SidebarListRow.Data]) {
        var changed = list.count != data.count
        while list.count > data.count { list.removeLast().removeFromSuperview() }
        while list.count < data.count {
            let row = SidebarListRow()
            row.list = self
            if let look { row.applyLook(look) }
            doc.addSubview(row)
            list.append(row)
        }
        for (row, item) in zip(list, data) {
            if row.data != item {
                row.set(item)
                changed = true
            }
        }
        if changed { needsLayout = true }
    }

    private func sectionExtents(width: CGFloat) -> (SidebarSectionExtent, SidebarSectionExtent) {
        let headingH = Double(headingHeight)
        let rowW = max(1, width)
        let spaceHeights = rows.map { Double($0.fittingHeight(forWidth: rowW)) }
        let topLeast = spaceHeights.prefix(SidebarSplitLayout.leastRows).reduce(0, +)
        let topNatural = spaceHeights.reduce(0, +)
        let top = SidebarSectionExtent(row: spaceHeights.first ?? 0, heading: headingH,
                                       least: headingH + topLeast, natural: headingH + topNatural)

        let agentHeights = agentRows.map { Double($0.fittingHeight(forWidth: rowW)) }
        let placeholderH = Double(look?.lineHeight ?? 16)
        let bottomLeast = agentHeights.isEmpty
            ? placeholderH
            : agentHeights.prefix(SidebarSplitLayout.leastRows).reduce(0, +)
        let bottomNatural = agentHeights.isEmpty ? placeholderH : agentHeights.reduce(0, +)
        let bottom = SidebarSectionExtent(row: agentHeights.first ?? 0, heading: headingH,
                                          least: headingH + bottomLeast, natural: headingH + bottomNatural)
        return (top, bottom)
    }

    override func resizeSubviews(withOldSize oldSize: NSSize) {
        needsLayout = true
    }

    override func layout() {
        super.layout()
        let w = bounds.width, h = bounds.height
        let headingH = headingHeight
        let lineH = look?.lineHeight ?? 16
        let inset = Self.horizontalInset

        let (topExtent, bottomExtent) = sectionExtents(width: w)
        let sep = CGFloat(SidebarSplitLayout.separator)
        let divY = CGFloat(SidebarSplitLayout.divide(height: Double(h), share: dividerShare,
                                                     top: topExtent, bottom: bottomExtent)).rounded()
        dividerY = divY

        let topHeadingH = min(headingH, max(0, divY))
        spacesHeading.frame = NSRect(x: inset, y: Self.headingTop, width: max(0, w - inset * 2),
                                     height: max(0, topHeadingH - Self.headingTop - Self.headingBottom))
        spacesScroll.frame = NSRect(x: 0, y: topHeadingH, width: w, height: max(0, divY - topHeadingH))
        layoutDocument(spacesDoc, rows: rows, width: w, placeholder: nil)

        dividerLine.frame = NSRect(x: 0, y: divY, width: w, height: sep)
        dividerLine.layer?.backgroundColor = NSColor.separatorColor.cgColor

        let below = divY + sep
        let bottomH = max(0, h - below)
        let bottomHeadingH = min(headingH, bottomH)
        agentsHeader.frame = NSRect(x: 0, y: below, width: w, height: bottomHeadingH)
        let agentsTitleW = ceil(agentsHeading.intrinsicContentSize.width)
        let sortNatW = ceil(sortButton.naturalWidth)
        let gap: CGFloat = 6
        let sortMaxW = max(0, w - inset * 2 - agentsTitleW - gap)
        let sortW = min(sortNatW, sortMaxW)
        agentsHeading.frame = NSRect(x: inset, y: Self.headingTop, width: min(agentsTitleW, max(0, w - inset * 2)),
                                     height: lineH)
        sortButton.frame = NSRect(x: max(inset + agentsTitleW + gap, w - inset - sortW),
                                  y: Self.headingTop, width: sortW, height: lineH)

        agentsScroll.frame = NSRect(x: 0, y: below + bottomHeadingH, width: w,
                                    height: max(0, bottomH - bottomHeadingH))
        layoutDocument(agentsDoc, rows: agentRows, width: w, placeholder: noAgents.isHidden ? nil : noAgents)

        // The grip covers the 1 pt line and the 6 pt top margin of the agents heading, never
        // anything above the line.
        dividerGrip.frame = NSRect(x: 0, y: divY, width: w, height: sep + CGFloat(SidebarSplitLayout.grip))
        window?.invalidateCursorRects(for: dividerGrip)
    }

    private func layoutDocument(_ doc: SidebarListDocument, rows: [SidebarListRow], width: CGFloat,
                                placeholder: NSTextField?) {
        var y: CGFloat = 0
        for row in rows {
            let rh = row.fittingHeight(forWidth: width)
            row.frame = NSRect(x: 0, y: y, width: width, height: rh)
            y += rh
        }
        if let placeholder {
            let ph = look?.lineHeight ?? 16
            placeholder.frame = NSRect(x: Self.horizontalInset, y: 0, width: max(0, width - Self.horizontalInset * 2),
                                       height: ph)
            y = ph
        }
        doc.frame = NSRect(x: 0, y: 0, width: width, height: y)
    }

    /// Number of completely visible rows and total rows in the spaces and agents scroll views (debug runs).
    var spacesRowsInView: (visible: Int, total: Int) { visibleCount(of: rows, in: spacesScroll) }
    var agentsRowsInView: (visible: Int, total: Int) { visibleCount(of: agentRows, in: agentsScroll) }

    private func visibleCount(of rows: [SidebarListRow], in scroll: NSScrollView) -> (Int, Int) {
        let clip = scroll.contentView.bounds
        let visible = rows.filter { row in
            let rect = row.convert(row.bounds, to: scroll.contentView)
            return rect.minY >= clip.minY - 0.5 && rect.maxY <= clip.maxY + 0.5 && rect.height > 0
        }.count
        return (visible, rows.count)
    }

    /// Scrolls a newly selected row of navigation mode into view in its own scroll view
    /// (only a new one: the user can scroll away from it).
    private func scrollToSelection() {
        let selected = (rows + agentRows).first { $0.data?.isSelected == true }
        guard selected?.data?.item != scrolledTo else { return }
        scrolledTo = selected?.data?.item
        guard let selected else { return }
        selected.scrollToVisible(selected.bounds)
    }

    /// The press of a row: a space row selects its space, an agent/heading row goes to its target.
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
        // A release beside the rows (or over the agents section) changes nothing.
        if let target = index(at: point), target != from { onMove?(from, target) }
    }

    func rowMenu(of row: SidebarListRow) -> NSMenu? {
        rows.firstIndex(of: row).flatMap { menuOfRow?($0) }
    }

    /// The space row under a point in window coordinates, counting only rows inside the
    /// visible part of the spaces scroll view (never a scrolled-out row under the agents heading).
    private func index(at point: NSPoint) -> Int? {
        let inClip = spacesScroll.contentView.convert(point, from: nil)
        guard spacesScroll.contentView.bounds.contains(inClip) else { return nil }
        return rows.firstIndex { $0.bounds.contains($0.convert(point, from: nil)) }
    }

    /// The space id of the visible space row under `point` in screen coordinates, nil outside
    /// the scroll view or beside the rows (used while dragging a native tab over the sidebar).
    func space(atScreenPoint point: NSPoint) -> UInt64? {
        guard let window, window.isVisible, !isHiddenOrHasHiddenAncestor else { return nil }
        let inWindow = window.convertPoint(fromScreen: point)
        guard let i = index(at: inWindow),
              case .space(let id) = rows[i].data?.item else { return nil }
        return id
    }

    /// Highlights the space row that accepts a dragged native tab (nil clears the highlight).
    func setTabDropTarget(_ space: UInt64?) {
        let target = space.map(SidebarListRow.Item.space)
        for row in rows { row.isDropTarget = target != nil && row.data?.item == target }
    }
}

/// One row of the spaces list or the agents list. Compact (0 pt vertical padding, 6 pt side
/// padding, square corners) using the sidebar's colours and font (`SidebarLook`).
final class SidebarListRow: NSView {
    /// What a row shows: a space, an agent pane, or a space heading in the grouped agents list.
    enum Item: Equatable {
        case space(UInt64)
        case agent(PaneID)
        case heading(space: UInt64, title: String)
    }

    struct Data: Equatable {
        var item: Item
        var number: String
        /// Primary text: space name, agent heading, or heading row title.
        var title: String
        /// Optional wrapped agent/tab title line below line 1 (`KukkaAgentPaneRow.title`).
        var agentTitle: String? = nil
        var state: KukkaProgramState
        /// The accessible label ("Space 2, logs, Working" or "<name>, <state>, <place>").
        var label: String
        var toolTip: String?
        /// The space on screen, or the focused agent pane of the window.
        var isCurrent: Bool
        /// The selection of navigation mode: a 2 pt square frame.
        var isSelected: Bool
        /// Bold line 1 for an agent row that needs the user (Blocked, Error, Done).
        var attention: Bool = false
        /// Agent program suffix (`<name>` or `<name> · <label>`), appended on line 1 in dim text.
        var subtitle = ""

        var isHeading: Bool {
            if case .heading = item { true } else { false }
        }
    }

    weak var list: SidebarView?
    private(set) var data: Data?
    private var look: SidebarLook?
    /// Under the pointer of a space row drag.
    var isDropTarget = false {
        didSet { if oldValue != isDropTarget { needsDisplay = true } }
    }

    private let symbolLabel = NSTextField(labelWithString: "")
    private let numberLabel = NSTextField(labelWithString: "")
    private let primaryLabel = NSTextField(labelWithString: "")
    private let wrappedTitleLabel = NSTextField(labelWithString: "")

    private static let horizontalInset: CGFloat = 6

    override init(frame: NSRect) {
        super.init(frame: frame)
        for label in [symbolLabel, numberLabel, primaryLabel] {
            label.usesSingleLineMode = true
            label.lineBreakMode = .byTruncatingTail
            label.maximumNumberOfLines = 1
            label.setAccessibilityElement(false)
            addSubview(label)
        }
        symbolLabel.lineBreakMode = .byClipping
        numberLabel.lineBreakMode = .byClipping

        wrappedTitleLabel.usesSingleLineMode = false
        wrappedTitleLabel.maximumNumberOfLines = 2
        wrappedTitleLabel.lineBreakMode = .byWordWrapping
        wrappedTitleLabel.cell?.wraps = true
        wrappedTitleLabel.cell?.truncatesLastVisibleLine = true
        wrappedTitleLabel.setAccessibilityElement(false)
        wrappedTitleLabel.isHidden = true
        addSubview(wrappedTitleLabel)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    override var isFlipped: Bool { true }

    func applyLook(_ look: SidebarLook) {
        self.look = look
        symbolLabel.font = look.font
        numberLabel.font = look.font
        wrappedTitleLabel.font = look.font
        if let data {
            applyContent(data, old: nil)
        }
        needsLayout = true
        needsDisplay = true
    }

    /// Sets only what changed: a label that gets the same text draws again all the same.
    func set(_ data: Data) {
        guard data != self.data else { return }
        let old = self.data
        self.data = data
        applyContent(data, old: old)
        if old?.item != data.item || old?.agentTitle != data.agentTitle || old?.title != data.title
            || old?.subtitle != data.subtitle || old?.attention != data.attention {
            needsLayout = true
        }
        if old?.isCurrent != data.isCurrent || old?.isSelected != data.isSelected {
            needsDisplay = true
        }
    }

    private func applyContent(_ data: Data, old: Data?) {
        let fg = data.isCurrent ? (look?.selectedForeground ?? .labelColor) : (look?.foreground ?? .labelColor)
        let dim = data.isCurrent ? (look?.selectedForeground ?? .secondaryLabelColor) : (look?.dim ?? .secondaryLabelColor)
        let font = look?.font ?? .monospacedSystemFont(ofSize: 13, weight: .regular)
        let boldFont = look?.boldFont ?? .monospacedSystemFont(ofSize: 13, weight: .bold)

        if old?.toolTip != data.toolTip { toolTip = data.toolTip }

        switch data.item {
        case .space:
            symbolLabel.isHidden = false
            numberLabel.isHidden = false
            wrappedTitleLabel.isHidden = true
            if old == nil || old?.state != data.state {
                symbolLabel.stringValue = Core.symbol(of: data.state) ?? ""
                symbolLabel.textColor = look?.color(for: data.state) ?? fg
            }
            if old == nil || old?.number != data.number { numberLabel.stringValue = data.number }
            numberLabel.textColor = dim
            primaryLabel.font = font
            primaryLabel.textColor = fg
            if old == nil || old?.title != data.title || old?.item != data.item {
                primaryLabel.stringValue = data.title
            }

        case .heading:
            symbolLabel.isHidden = true
            numberLabel.isHidden = true
            wrappedTitleLabel.isHidden = true
            primaryLabel.font = font
            primaryLabel.textColor = dim
            if old == nil || old?.title != data.title || old?.item != data.item {
                primaryLabel.stringValue = data.title
            }

        case .agent:
            symbolLabel.isHidden = false
            numberLabel.isHidden = true
            if old == nil || old?.state != data.state {
                symbolLabel.stringValue = Core.symbol(of: data.state) ?? ""
                symbolLabel.textColor = look?.color(for: data.state) ?? fg
            }
            let suffix = " \u{b7} \(data.subtitle)"
            let attr = NSMutableAttributedString(
                string: data.title,
                attributes: [.font: data.attention ? boldFont : font, .foregroundColor: fg])
            attr.append(NSAttributedString(
                string: suffix,
                attributes: [.font: font, .foregroundColor: fg.withAlphaComponent(SidebarLook.suffixAlpha)]))
            let para = NSMutableParagraphStyle()
            para.lineBreakMode = .byTruncatingTail
            attr.addAttribute(.paragraphStyle, value: para, range: NSRange(location: 0, length: attr.length))
            primaryLabel.attributedStringValue = attr

            if let agentTitle = data.agentTitle, !agentTitle.isEmpty {
                wrappedTitleLabel.isHidden = false
                if old == nil || old?.agentTitle != data.agentTitle {
                    wrappedTitleLabel.stringValue = agentTitle
                }
                wrappedTitleLabel.font = font
                wrappedTitleLabel.textColor = fg
            } else {
                wrappedTitleLabel.isHidden = true
                if !wrappedTitleLabel.stringValue.isEmpty { wrappedTitleLabel.stringValue = "" }
            }
        }
    }

    private var symbolColumnWidth: CGFloat {
        ceil((look?.cellWidth ?? 7.8) * 2)
    }

    private var numberColumnWidth: CGFloat {
        ceil((look?.cellWidth ?? 7.8) * 2)
    }

    private var lineHeight: CGFloat {
        look?.lineHeight ?? 16
    }

    /// Exact height of this row at `width` points (1 line for spaces and headings, 1 to 3 lines
    /// for agents depending on whether `agentTitle` wraps to 1 or 2 lines).
    func fittingHeight(forWidth width: CGFloat) -> CGFloat {
        let base = lineHeight
        guard let data, case .agent = data.item, !wrappedTitleLabel.isHidden else { return base }
        let textW = max(1, width - Self.horizontalInset * 2 - symbolColumnWidth)
        let measured = ceil(wrappedTitleLabel.sizeThatFits(NSSize(width: textW, height: .greatestFiniteMagnitude)).height)
        return base + max(base, min(measured, base * 2))
    }

    override func layout() {
        super.layout()
        guard let data else { return }
        let w = bounds.width
        let inset = Self.horizontalInset
        let lineH = lineHeight
        let symW = symbolColumnWidth

        switch data.item {
        case .space:
            let numW = numberColumnWidth
            symbolLabel.frame = NSRect(x: inset, y: 0, width: symW, height: lineH)
            numberLabel.frame = NSRect(x: inset + symW, y: 0, width: numW, height: lineH)
            let x = inset + symW + numW
            primaryLabel.frame = NSRect(x: x, y: 0, width: max(0, w - x - inset), height: lineH)

        case .heading:
            primaryLabel.frame = NSRect(x: inset, y: 0, width: max(0, w - inset * 2), height: lineH)

        case .agent:
            symbolLabel.frame = NSRect(x: inset, y: 0, width: symW, height: lineH)
            let x = inset + symW
            let textW = max(0, w - x - inset)
            primaryLabel.frame = NSRect(x: x, y: 0, width: textW, height: lineH)
            if !wrappedTitleLabel.isHidden {
                wrappedTitleLabel.frame = NSRect(x: x, y: lineH, width: textW, height: max(0, bounds.height - lineH))
            }
        }
    }

    override func draw(_ dirtyRect: NSRect) {
        if data?.isCurrent == true {
            (look?.selected ?? .unemphasizedSelectedContentBackgroundColor).setFill()
            bounds.fill()
        }
        if isDropTarget {
            NSColor.controlAccentColor.withAlphaComponent(0.3).setFill()
            bounds.fill()
        }
        if data?.isSelected == true {
            // The selection of navigation mode: 2 pt square frame over the row.
            let frame = NSBezierPath(rect: bounds.insetBy(dx: 1, dy: 1))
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

/// Flat borderless button showing the agents sort order (`grouped` or `priority`) on the
/// right of the `agents` heading. Fixed accessibility name `"Order of agents"`, value set to
/// the order label, tooltip `"Order of agents: <label>"`. Never takes keyboard focus.
final class SidebarSortButton: NSView {
    var onPress: (() -> Void)?
    var label: String = "grouped" {
        didSet {
            textField.stringValue = label
            toolTip = "Order of agents: \(label)"
            needsLayout = true
        }
    }

    private let textField = NSTextField(labelWithString: "grouped")

    override init(frame: NSRect) {
        super.init(frame: frame)
        textField.usesSingleLineMode = true
        textField.lineBreakMode = .byTruncatingTail
        textField.alignment = .right
        textField.setAccessibilityElement(false)
        addSubview(textField)
        toolTip = "Order of agents: grouped"
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { false }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    var naturalWidth: CGFloat { ceil(textField.intrinsicContentSize.width) }

    func applyLook(_ look: SidebarLook) {
        textField.font = look.font
        textField.textColor = look.dim
    }

    override func layout() {
        super.layout()
        textField.frame = bounds
    }

    override func hitTest(_ point: NSPoint) -> NSView? {
        frame.contains(point) ? self : nil
    }

    override func mouseDown(with event: NSEvent) {}

    override func mouseUp(with event: NSEvent) {
        let p = convert(event.locationInWindow, from: nil)
        if bounds.contains(p) { onPress?() }
    }

    // MARK: Accessibility

    override func isAccessibilityElement() -> Bool { true }
    override func accessibilityRole() -> NSAccessibility.Role? { .button }
    override func accessibilityLabel() -> String? { "Order of agents" }
    override func accessibilityValue() -> Any? { label }
    override func accessibilityHelp() -> String? { toolTip }

    override func accessibilityPerformPress() -> Bool {
        onPress?()
        return true
    }
}

/// Grab area over the horizontal divider between the spaces and agents lists (the 1 pt line
/// and 6 pt below it). Moves only after a 4 pt drag threshold; double-click resets to 0.
/// Takes no keyboard focus and is hidden from the accessibility tree.
final class SidebarDividerGrip: NSView {
    var onDrag: ((NSPoint) -> Void)?
    var onDoubleClick: (() -> Void)?

    private var pressAt: NSPoint?
    private var dragging = false

    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { false }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    override func isAccessibilityElement() -> Bool { false }
    override func accessibilityRole() -> NSAccessibility.Role? { nil }

    override func resetCursorRects() {
        addCursorRect(bounds, cursor: .resizeUpDown)
    }

    override func mouseDown(with event: NSEvent) {
        if event.clickCount == 2 {
            pressAt = nil
            dragging = false
            onDoubleClick?()
            return
        }
        pressAt = event.locationInWindow
        dragging = false
    }

    override func mouseDragged(with event: NSEvent) {
        guard let pressAt else { return }
        let p = event.locationInWindow
        if !dragging, hypot(p.x - pressAt.x, p.y - pressAt.y) < SidebarView.dragDistance { return }
        dragging = true
        onDrag?(p)
    }

    override func mouseUp(with event: NSEvent) {
        pressAt = nil
        dragging = false
    }
}

/// Document view of a sidebar scroll view: exposes `.list` accessibility role and label.
private final class SidebarListDocument: NSView {
    init(label: String) {
        super.init(frame: .zero)
        setAccessibilityElement(true)
        setAccessibilityRole(.list)
        setAccessibilityLabel(label)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    override var isFlipped: Bool { true }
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

final class FlippedView: NSView {
    override var isFlipped: Bool { true }
}
