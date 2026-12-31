import AppKit
import PyTTYCore
import PyTTYModel

/// The sidebar of a window (ADR 0030, ADR 0031): the machines list (ADR 0037; hidden when there
/// is only this computer), the list of the spaces of the machine on screen and the
/// agents list below, each in its own scroll view with its heading fixed above it and a
/// draggable horizontal divider between them. Styled from the terminal's colours and font
/// (`SidebarLook`). One per `WindowGroup`; the tab window on screen hosts it
/// (`TabWindowController.hostSidebar`). It never takes keyboard focus.
final class SidebarView: NSView {
    /// A press on row `index` of the machines list.
    var onPressMachine: ((Int) -> Void)?
    /// A press (a click, or VoiceOver's press) on space row `index`.
    var onPress: ((Int) -> Void)?
    /// A press on row `index` of the agents list (an agent pane or a space heading).
    var onPressAgent: ((Int) -> Void)?
    /// A space row was dragged onto another space row: from, to (indices).
    var onMove: ((Int, Int) -> Void)?
    /// The context menu of space row `index`, built at the click.
    var menuOfRow: ((Int) -> NSMenu?)?
    /// A click on the `+` at the right of the `spaces` heading.
    var onNewSpace: (() -> Void)?
    /// A click on the sort label at the right of the `agents` heading.
    var onToggleSort: (() -> Void)?
    /// The menu of the row of this pane in the agents list.
    var menuOfAgent: ((PaneID) -> NSMenu?)?
    /// Whether the tab of an agent row can move to a space, and a drop of the row on it.
    var canMoveAgent: ((PaneID, UInt64) -> Bool)?
    var onMoveAgent: ((PaneID, UInt64) -> Void)?
    /// The divider grip was dragged to a share in parts of 1000.
    var onDragDivider: ((UInt32) -> Void)?
    /// A double click on the divider grip resets it to the default place.
    var onResetDivider: (() -> Void)?

    private let machinesHeading = SidebarView.makeHeading("machines")
    private let machinesScroll = SidebarView.makeScrollView()
    private let machinesDoc = SidebarListDocument(label: "Machines")

    private let spacesHeading = SidebarView.makeHeading("spaces")
    let newSpaceButton = SidebarHeadingButton(text: "+", name: "New Space", toolTip: "New Space")
    private let spacesScroll = SidebarView.makeScrollView()
    private let spacesDoc = SidebarListDocument(label: "Spaces")

    private let dividerLine = NSView()
    let dividerGrip = SidebarDividerGrip()

    let agentsHeader = FlippedView()
    let agentsHeading = SidebarView.makeHeading("agents")
    let sortButton = SidebarSortButton(
        text: "grouped", name: "Order of agents", toolTip: "Order of agents: grouped")
    private let agentsScroll = SidebarView.makeScrollView()
    private let agentsDoc = SidebarListDocument(label: "Agents")
    private let tierDivider = NonInteractiveView()
    private let noAgents = NSTextField(labelWithString: "no agents")

    private(set) var machineRows: [SidebarListRow] = []
    /// The rows of the spaces list.
    private(set) var rows: [SidebarListRow] = []
    private(set) var agentRows: [SidebarListRow] = []
    /// Whether the agents list currently lays out in `priority` order.
    private(set) var agentsIsPriority = false
    /// 0-based index of the first non-attention agent row with a tier divider above it, or nil.
    private(set) var tierDividerIndex: Int?
    /// Last laid-out frame of the tier divider inside `agentsDoc` (`.zero` while hidden).
    var tierDividerFrame: NSRect { tierDivider.isHidden ? .zero : tierDivider.frame }
    /// Whether the tier divider is currently visible (debug runs).
    var showsTierDivider: Bool { !tierDivider.isHidden }
    /// True while the agents list shows the `no agents` placeholder (debug runs).
    var showsNoAgents: Bool { !noAgents.isHidden }

    /// The resolved colours and fonts of the sidebar.
    var look: SidebarLook? {
        didSet {
            guard look != oldValue, let look else { return }
            applyLook(look)
        }
    }
    /// The share of the spaces list in parts of 1000 (`pytty_app_sidebar_split`), or nil for
    /// the default place (5 empty space rows below the last space row).
    var dividerShare: UInt32? {
        didSet { if oldValue != dividerShare { needsLayout = true } }
    }
    /// Last laid-out Y position of the horizontal divider (debug runs).
    private(set) var dividerY: CGFloat = 0
    /// Current background colour of the horizontal Spaces/Agents divider (debug runs).
    var dividerLineColor: NSColor? { dividerLine.layer?.backgroundColor.flatMap(NSColor.init(cgColor:)) }

    /// The selection of navigation mode that was scrolled into view.
    private var scrolledTo: SidebarListRow.Item?
    /// The row a press started on, the item it showed then and where the pointer went down
    /// (window coordinates).
    private var press: (row: SidebarListRow, item: SidebarListRow.Item?, at: NSPoint)?
    private var dragging = false
    /// The picture of a dragged agent row at the pointer, over the lists.
    private var dragImage: SidebarDragImage?
    /// Under 4 pt of motion a press is a click.
    static let dragDistance: CGFloat = 4
    private static let headingTop: CGFloat = 6
    private static let headingBottom: CGFloat = 2
    private static let horizontalInset: CGFloat = 6
    /// Vertical gap between consecutive agent rows in `priority` order.
    private static let priorityRowSpacing: CGFloat = 2
    /// Margins around the 1 pt priority tier divider (3 pt top + 2 pt row spacing = 5 pt above,
    /// 5 pt below, 6 pt left/right inset; matches `margin: 3px 6px 5px 6px` on Linux).
    private static let tierDividerTopMargin: CGFloat = 3
    private static let tierDividerHeight: CGFloat = 1
    private static let tierDividerBottomMargin: CGFloat = 5
    private static let tierDividerExtraHeight: CGFloat = tierDividerTopMargin + tierDividerHeight + tierDividerBottomMargin

    override init(frame: NSRect) {
        super.init(frame: frame)
        machinesScroll.documentView = machinesDoc
        spacesScroll.documentView = spacesDoc
        agentsScroll.documentView = agentsDoc

        dividerLine.wantsLayer = true
        dividerLine.layer?.backgroundColor = NSColor.separatorColor.cgColor

        tierDivider.wantsLayer = true
        tierDivider.isHidden = true
        agentsDoc.addSubview(tierDivider)

        noAgents.lineBreakMode = .byClipping
        noAgents.usesSingleLineMode = true
        noAgents.setAccessibilityElement(true)
        noAgents.setAccessibilityRole(.staticText)
        agentsDoc.addSubview(noAgents)

        newSpaceButton.onPress = { [weak self] in self?.onNewSpace?() }
        sortButton.onPress = { [weak self] in self?.onToggleSort?() }
        agentsHeader.addSubview(agentsHeading)
        agentsHeader.addSubview(sortButton)

        dividerGrip.onDrag = { [weak self] pointInWindow in
            guard let self else { return }
            let (top, bottom) = self.sectionExtents(width: self.bounds.width)
            let machines = self.machinesHeight(top: top, bottom: bottom)
            let y = self.convert(pointInWindow, from: nil).y - machines
            let share = SidebarSplitLayout.share(at: Double(y), height: Double(self.bounds.height - machines),
                                                 top: top, bottom: bottom)
            self.onDragDivider?(share)
        }
        dividerGrip.onDoubleClick = { [weak self] in self?.onResetDivider?() }

        for view in [machinesHeading, machinesScroll, spacesHeading, newSpaceButton, spacesScroll, dividerLine,
                     agentsHeader, agentsScroll, dividerGrip] {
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
        appearance = NSAppearance(named: look.isDark ? .darkAqua : .aqua)
        machinesHeading.font = look.boldFont
        machinesHeading.textColor = look.dim
        spacesHeading.font = look.boldFont
        spacesHeading.textColor = look.dim
        agentsHeading.font = look.boldFont
        agentsHeading.textColor = look.dim
        noAgents.font = look.font
        noAgents.textColor = look.dim
        newSpaceButton.applyLook(look)
        sortButton.applyLook(look)
        dividerLine.layer?.backgroundColor = look.divider.cgColor
        tierDivider.layer?.backgroundColor = look.tierDivider.cgColor
        machineRows.forEach { $0.applyLook(look) }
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
        let noAgentsWidth = SidebarListRow.singleLineWidth(of: noAgents) + Self.horizontalInset * 2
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

    /// Shows these machine rows (no list for none), space rows and agent rows (`no agents` for
    /// none). Rows whose data did not
    /// change are untouched: `agentPanesRevision` changes on every pane title change.
    func show(_ spaces: [SidebarListRow.Data], agents: [SidebarListRow.Data],
              machines: [SidebarListRow.Data] = [], isPriority: Bool = false) {
        if agentsIsPriority != isPriority {
            agentsIsPriority = isPriority
            needsLayout = true
        }
        let nextTierDivider = sidebarTierDividerIndex(
            isPriority: isPriority,
            attention: agents.map { $0.isHeading ? nil : $0.attention })
        if tierDividerIndex != nextTierDivider {
            tierDividerIndex = nextTierDivider
            needsLayout = true
        }
        fill(&machineRows, in: machinesDoc, machines)
        machinesHeading.isHidden = machines.isEmpty
        machinesScroll.isHidden = machines.isEmpty
        fill(&rows, in: spacesDoc, spaces)
        fill(&agentRows, in: agentsDoc, agents)
        dimDraggedAgent()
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

    /// The height of the machines section, 0 with no rows: that of all its rows, at most what
    /// the two lists below do not need. The divider shares the height below it.
    private func machinesHeight(top: SidebarSectionExtent, bottom: SidebarSectionExtent) -> CGFloat {
        let rows = machineRows.map { Double($0.fittingHeight(forWidth: max(1, bounds.width))) }
        return CGFloat(SidebarSplitLayout.machines(
            height: Double(bounds.height), heading: Double(headingHeight), rows: rows, top: top, bottom: bottom))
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
        let rowSpacing = agentsIsPriority ? Double(Self.priorityRowSpacing) : 0
        let dividerExtra = Double(Self.tierDividerExtraHeight)
        let leastCount = min(agentHeights.count, SidebarSplitLayout.leastRows)
        let bottomLeast: Double = if agentHeights.isEmpty {
            placeholderH
        } else {
            agentHeights.prefix(leastCount).reduce(0, +)
                + Double(max(0, leastCount - 1)) * rowSpacing
                + ((tierDividerIndex.map { $0 < leastCount } ?? false) ? dividerExtra : 0)
        }
        let bottomNatural: Double = if agentHeights.isEmpty {
            placeholderH
        } else {
            agentHeights.reduce(0, +)
                + Double(max(0, agentHeights.count - 1)) * rowSpacing
                + (tierDividerIndex != nil ? dividerExtra : 0)
        }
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
        let machinesH = machinesHeight(top: topExtent, bottom: bottomExtent)
        let machinesHeadingH = min(headingH, machinesH)
        machinesHeading.frame = NSRect(x: inset, y: Self.headingTop, width: max(0, w - inset * 2),
                                       height: max(0, machinesHeadingH - Self.headingTop - Self.headingBottom))
        machinesScroll.frame = NSRect(x: 0, y: machinesHeadingH, width: w, height: machinesH - machinesHeadingH)
        layoutDocument(machinesDoc, rows: machineRows, width: w, placeholder: nil, isPriority: false, tierDivider: nil)

        let divY = machinesH + CGFloat(SidebarSplitLayout.divide(
            height: Double(h - machinesH), share: dividerShare, top: topExtent, bottom: bottomExtent)).rounded()
        dividerY = divY

        let topHeadingH = min(headingH, max(0, divY - machinesH))
        let spacesTextH = max(0, topHeadingH - Self.headingTop - Self.headingBottom)
        // Wider than the "+", which stays at the right edge like the sort label.
        let newSpaceW = min(max(ceil(newSpaceButton.naturalWidth), lineH * 1.5), max(0, w - inset * 2))
        spacesHeading.frame = NSRect(x: inset, y: machinesH + Self.headingTop,
                                     width: max(0, w - inset * 2 - newSpaceW), height: spacesTextH)
        newSpaceButton.frame = NSRect(x: w - inset - newSpaceW, y: machinesH + Self.headingTop,
                                      width: newSpaceW, height: spacesTextH)
        spacesScroll.frame = NSRect(x: 0, y: machinesH + topHeadingH, width: w,
                                    height: max(0, divY - machinesH - topHeadingH))
        layoutDocument(spacesDoc, rows: rows, width: w, placeholder: nil, isPriority: false, tierDivider: nil)

        dividerLine.frame = NSRect(x: 0, y: divY, width: w, height: sep)
        dividerLine.layer?.backgroundColor = (look?.divider ?? NSColor.separatorColor).cgColor

        let below = divY + sep
        let bottomH = max(0, h - below)
        let bottomHeadingH = min(headingH, bottomH)
        agentsHeader.frame = NSRect(x: 0, y: below, width: w, height: bottomHeadingH)
        let agentsTitleW = SidebarListRow.singleLineWidth(of: agentsHeading)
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
        layoutDocument(agentsDoc, rows: agentRows, width: w,
                       placeholder: noAgents.isHidden ? nil : noAgents,
                       isPriority: agentsIsPriority,
                       tierDivider: (tierDivider, tierDividerIndex))

        // The grip covers the 1 pt line and the 6 pt top margin of the agents heading, never
        // anything above the line.
        dividerGrip.frame = NSRect(x: 0, y: divY, width: w, height: sep + CGFloat(SidebarSplitLayout.grip))
        window?.invalidateCursorRects(for: dividerGrip)
    }

    private func layoutDocument(
        _ doc: SidebarListDocument,
        rows: [SidebarListRow],
        width: CGFloat,
        placeholder: NSTextField?,
        isPriority: Bool,
        tierDivider: (view: NSView, index: Int?)?
    ) {
        var y: CGFloat = 0
        var placedDivider = false
        for (i, row) in rows.enumerated() {
            if i > 0, isPriority {
                y += Self.priorityRowSpacing
            }
            if let tierDivider, tierDivider.index == i {
                y += Self.tierDividerTopMargin
                tierDivider.view.isHidden = false
                tierDivider.view.frame = NSRect(
                    x: Self.horizontalInset, y: y,
                    width: max(0, width - Self.horizontalInset * 2),
                    height: Self.tierDividerHeight)
                tierDivider.view.layer?.backgroundColor = (look?.tierDivider ?? NSColor.separatorColor).cgColor
                y += Self.tierDividerHeight + Self.tierDividerBottomMargin
                placedDivider = true
            }
            let rh = row.fittingHeight(forWidth: width)
            row.frame = NSRect(x: 0, y: y, width: width, height: rh)
            y += rh
        }
        if let tierDivider, !placedDivider {
            tierDivider.view.isHidden = true
            tierDivider.view.frame = .zero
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
        let selected = (machineRows + rows + agentRows).first { $0.data?.isSelected == true }
        guard selected?.data?.item != scrolledTo else { return }
        scrolledTo = selected?.data?.item
        guard let selected else { return }
        selected.scrollToVisible(selected.bounds)
    }

    /// The press of a row: a machine or space row shows its machine or space, an agent/heading row goes to its target.
    func activate(_ row: SidebarListRow) {
        if let index = rows.firstIndex(of: row) { onPress?(index) }
        else if let index = agentRows.firstIndex(of: row) { onPressAgent?(index) }
        else if let index = machineRows.firstIndex(of: row) { onPressMachine?(index) }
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
        if case .agent(let pane)? = press.item {
            let target = agentDropSpace(pane, at: point)
            // The space at the pointer stands out, and those that do not take the tab dim.
            for row in rows {
                guard case .space(let id)? = row.data?.item else { continue }
                row.drop = id == target ? .target : canMoveAgent?(pane, id) == true ? .takes : .refuses
            }
            showAgentDrag(of: press.row, at: point)
            // A space that does not take the tab says so, too.
            (target == nil && space(at: point) != nil ? NSCursor.operationNotAllowed : .closedHand).set()
            return
        }
        // Of the other rows, only a space row moves.
        guard let from = rows.firstIndex(of: press.row) else { return }
        let target = index(at: point)
        for (index, row) in rows.enumerated() { row.drop = index == target && index != from ? .target : nil }
    }

    func released(_ row: SidebarListRow, at point: NSPoint) {
        defer {
            press = nil
            dragging = false
            rows.forEach { $0.drop = nil }
            endAgentDrag()
        }
        // By the pane: an agent can change its state, and so the order of the rows, in the drag.
        if dragging, case .agent(let pane)? = press?.item, let space = agentDropSpace(pane, at: point) {
            onMoveAgent?(pane, space)
            return
        }
        // The list can change its order between the press and the release (`agents_sort`):
        // the row then shows another item, which the click does not take.
        guard let press, press.row.data?.item == press.item else { return }
        guard dragging, let from = rows.firstIndex(of: press.row) else {
            // A click; an agent row also takes a release in it after a slip.
            if !dragging || press.row.bounds.contains(press.row.convert(point, from: nil)) { activate(press.row) }
            return
        }
        // A release beside the rows (or over the agents section) changes nothing.
        if let target = index(at: point), target != from { onMove?(from, target) }
    }

    /// Shows the picture of the dragged agent row at a point in window coordinates.
    private func showAgentDrag(of row: SidebarListRow, at point: NSPoint) {
        if dragImage == nil {
            // The picture is of the row before it dims.
            guard let look, let image = SidebarDragImage(of: row, look: look) else { return }
            addSubview(image)
            dragImage = image
            dimDraggedAgent()
        }
        guard let dragImage else { return }
        // Below the pointer: the space row under it, and its highlight, stay in view.
        let at = convert(point, from: nil)
        dragImage.setFrameOrigin(NSPoint(x: min(max(0, at.x + 8), bounds.width / 3), y: at.y + 14))
    }

    private func endAgentDrag() {
        guard let image = dragImage else { return }
        image.removeFromSuperview()
        dragImage = nil
        dimDraggedAgent()
        NSCursor.arrow.set()
    }

    /// Dims the row of the dragged agent, also after the rows changed their order.
    private func dimDraggedAgent() {
        let dragged = dragImage == nil ? nil : press?.item
        for row in agentRows { row.alphaValue = dragged != nil && row.data?.item == dragged ? 0.4 : 1 }
    }

    /// What a drag of an agent row shows (debug runs).
    var agentDragInfo: String {
        let dimmed = agentRows.indices.filter { agentRows[$0].alphaValue < 1 }.map { $0 + 1 }
        func spaces(_ drop: SidebarListRow.Drop) -> [Int] { rows.indices.filter { rows[$0].drop == drop }.map { $0 + 1 } }
        return "image \(dragImage != nil) dimmed \(dimmed) target \(spaces(.target)) takes \(spaces(.takes)) refuses \(spaces(.refuses))"
    }

    func rowMenu(of row: SidebarListRow) -> NSMenu? {
        if case .agent(let pane)? = row.data?.item { return menuOfAgent?(pane) }
        return rows.firstIndex(of: row).flatMap { menuOfRow?($0) }
    }

    /// The space row under a point in window coordinates that takes the tab of `pane`.
    private func agentDropSpace(_ pane: PaneID, at point: NSPoint) -> UInt64? {
        space(at: point).flatMap { canMoveAgent?(pane, $0) == true ? $0 : nil }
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
        return space(at: window.convertPoint(fromScreen: point))
    }

    /// The same for a point in window coordinates.
    private func space(at point: NSPoint) -> UInt64? {
        guard let i = index(at: point),
              case .space(let id) = rows[i].data?.item else { return nil }
        return id
    }

    /// Highlights the space row that accepts a dragged tab or agent row (nil clears the highlight).
    func setTabDropTarget(_ space: UInt64?) {
        let target = space.map(SidebarListRow.Item.space)
        for row in rows { row.drop = target != nil && row.data?.item == target ? .target : nil }
    }
}

/// One row of the machines, spaces or agents list. Machine rows, space rows, heading rows and single-line
/// grouped agent rows are compact (0 pt vertical padding, 6 pt side padding, square corners);
/// multi-line grouped agent rows add 2 pt top/bottom padding; priority agent rows add 4 pt
/// top/bottom padding and use the Option B layout (2-line task title + dim metadata, or 1-line
/// compact location + right-aligned dim program). Styled from `SidebarLook`.
final class SidebarListRow: NSView {
    /// What a row shows: a machine (nil: this computer), a space, an agent pane, or a space
    /// heading in the grouped agents list.
    enum Item: Equatable {
        case machine(String?)
        case space(UInt64)
        case agent(PaneID)
        case heading(space: UInt64, title: String)
    }

    struct Data: Equatable {
        var item: Item
        var number: String
        /// Primary text: space name, agent heading (location), or heading row title.
        var title: String
        /// Optional task/tab title (`PyTTYAgentPaneRow.title`).
        var agentTitle: String? = nil
        var state: PyTTYProgramState
        /// The accessible label ("Space 2, logs, Working" or "<name>, <state>, <place>").
        var label: String
        var toolTip: String?
        /// The space on screen, or the focused agent pane of the window.
        var isCurrent: Bool
        /// The selection of navigation mode: a 2 pt square frame.
        var isSelected: Bool
        /// Bold primary text for an agent row that needs the user (Blocked, Error, Done).
        var attention: Bool = false
        /// Agent program suffix (`<name>` or `<name> · <label>`); for a machine that is not
        /// connected, the state of the connection (`offline`), and its name is dim.
        var subtitle = ""
        /// True while the agents list shows in `priority` order (Option B layout).
        var isPriority: Bool = false
        /// Agent program icon for `.agent` rows.
        var agentIcon: PyTTYAgentIcon? = nil
        /// Project favicon for `.space` rows.
        var projectIcon: ProjectIconInfo? = nil
        /// True when at least one space in the list has an icon, so space names align.
        var hasIconColumn: Bool = false

        var isHeading: Bool {
            if case .heading = item { true } else { false }
        }
    }

    /// Rendered layout inspection snapshot for debug automation.
    struct DebugLayoutInfo {
        let mode: String
        let primaryText: String
        let primaryMaxLines: Int
        let primaryWraps: Bool
        let primaryBold: Bool
        let primaryFontSize: CGFloat
        let primaryColor: NSColor?
        let primaryFrame: NSRect
        let programVisible: Bool
        let programText: String
        let programFontSize: CGFloat
        let programColor: NSColor?
        let programFrame: NSRect
        let secondaryVisible: Bool
        let secondaryText: String
        let secondaryMaxLines: Int
        let secondaryWraps: Bool
        let secondaryFontSize: CGFloat
        let secondaryColor: NSColor?
        let secondaryFrame: NSRect
        let symbolFrame: NSRect
    }

    weak var list: SidebarView?
    private(set) var data: Data?
    private var look: SidebarLook?
    /// What a space row is in a drag.
    enum Drop {
        /// The drop goes here.
        case target
        /// Takes the dragged agent row, which is not over it: looks as always.
        case takes
        /// Does not take it: its own space, a space of another machine.
        case refuses
    }

    var drop: Drop? {
        didSet {
            guard oldValue != drop else { return }
            alphaValue = drop == .refuses ? 0.4 : 1
            if let data { applyContent(data, old: data) }
            needsDisplay = true
        }
    }

    /// The space on screen does not stand out in a drag that it does not take.
    private var showsCurrent: Bool { data?.isCurrent == true && (drop == nil || drop == .takes) }

    private let symbolLabel = NSTextField(labelWithString: "")
    private let numberLabel = NSTextField(labelWithString: "")
    /// Agent program icon (`.agent`) or project favicon (`.space`).
    private let iconView = NSImageView()
    private let primaryLabel = NSTextField(labelWithString: "")
    /// Right-aligned dim program label on a 1-line `priority` agent row; hidden otherwise.
    private let programLabel = NSTextField(labelWithString: "")
    /// Secondary line: wrapped task title in `grouped`, or single-line dim metadata in `priority`.
    private let secondaryLabel = NSTextField(labelWithString: "")

    private static let horizontalInset: CGFloat = 6
    private static let groupedMultilinePadding: CGFloat = 2
    private static let priorityVerticalPadding: CGFloat = 4
    private static let priorityMetaTopSpacing: CGFloat = 2
    private static let priorityProgramGap: CGFloat = 8

    override init(frame: NSRect) {
        super.init(frame: frame)
        for label in [symbolLabel, numberLabel, primaryLabel, programLabel, secondaryLabel] {
            Self.configureLabel(label, multiline: false)
            label.setAccessibilityElement(false)
            addSubview(label)
        }
        symbolLabel.lineBreakMode = .byClipping
        numberLabel.lineBreakMode = .byClipping
        iconView.imageScaling = .scaleProportionallyUpOrDown
        iconView.imageAlignment = .alignCenter
        iconView.setAccessibilityElement(false)
        iconView.isHidden = true
        addSubview(iconView)
        programLabel.alignment = .right
        programLabel.isHidden = true
        secondaryLabel.isHidden = true
    }

    private static func configureLabel(_ label: NSTextField, multiline: Bool) {
        label.usesSingleLineMode = !multiline
        label.maximumNumberOfLines = multiline ? 2 : 1
        label.lineBreakMode = multiline ? .byWordWrapping : .byTruncatingTail
        label.cell?.wraps = multiline
        label.cell?.isScrollable = false
        label.cell?.truncatesLastVisibleLine = multiline
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    override var isFlipped: Bool { true }

    func applyLook(_ look: SidebarLook) {
        self.look = look
        symbolLabel.font = look.font
        numberLabel.font = look.font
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
        if old?.item != data.item || old?.isPriority != data.isPriority
            || old?.agentTitle != data.agentTitle || old?.title != data.title
            || old?.subtitle != data.subtitle || old?.attention != data.attention
            || old?.hasIconColumn != data.hasIconColumn || old?.agentIcon != data.agentIcon {
            needsLayout = true
        }
        if old?.isCurrent != data.isCurrent || old?.isSelected != data.isSelected {
            needsDisplay = true
        }
    }

    private func applyContent(_ data: Data, old: Data?) {
        let onFill: NSColor? = drop == .target ? .alternateSelectedControlTextColor
            : showsCurrent ? look?.selectedForeground : nil
        let fg = onFill ?? look?.foreground ?? .labelColor
        let dim = onFill ?? look?.dim ?? .secondaryLabelColor
        let font = look?.font ?? .monospacedSystemFont(ofSize: 13, weight: .regular)
        let boldFont = look?.boldFont ?? .monospacedSystemFont(ofSize: 13, weight: .bold)
        let secFont = look?.secondaryFont
            ?? .monospacedSystemFont(ofSize: max(1, 13 * SidebarLook.secondaryFontScale), weight: .regular)

        if old?.toolTip != data.toolTip { toolTip = data.toolTip }

        let hadTitle = old?.agentTitle?.isEmpty == false
        let hasTitle = data.agentTitle?.isEmpty == false
        let modeChanged = old == nil || old?.item != data.item
            || old?.isPriority != data.isPriority || hadTitle != hasTitle

        switch data.item {
        case .machine:
            symbolLabel.isHidden = false
            numberLabel.isHidden = true
            iconView.isHidden = true
            iconView.image = nil
            secondaryLabel.isHidden = true
            if !secondaryLabel.stringValue.isEmpty { secondaryLabel.stringValue = "" }
            if old == nil || old?.state != data.state {
                symbolLabel.stringValue = Core.symbol(of: data.state) ?? ""
                symbolLabel.textColor = look?.color(for: data.state) ?? fg
            }
            if modeChanged { Self.configureLabel(primaryLabel, multiline: false) }
            primaryLabel.font = font
            primaryLabel.textColor = data.subtitle.isEmpty ? fg : dim
            if modeChanged || old?.title != data.title {
                primaryLabel.stringValue = data.title
            }
            programLabel.isHidden = data.subtitle.isEmpty
            programLabel.font = secFont
            programLabel.textColor = dim
            if modeChanged || old?.subtitle != data.subtitle {
                programLabel.stringValue = data.subtitle
            }

        case .space:
            symbolLabel.isHidden = false
            numberLabel.isHidden = false
            iconView.isHidden = !data.hasIconColumn
            iconView.contentTintColor = nil
            if old == nil || old?.item != data.item || old?.projectIcon != data.projectIcon {
                iconView.image = data.projectIcon.flatMap { SidebarIcons.projectImage($0) }
            }
            programLabel.isHidden = true
            if !programLabel.stringValue.isEmpty { programLabel.stringValue = "" }
            secondaryLabel.isHidden = true
            if !secondaryLabel.stringValue.isEmpty { secondaryLabel.stringValue = "" }
            if old == nil || old?.state != data.state {
                symbolLabel.stringValue = Core.symbol(of: data.state) ?? ""
                symbolLabel.textColor = look?.color(for: data.state) ?? fg
            }
            if old == nil || old?.number != data.number { numberLabel.stringValue = data.number }
            numberLabel.textColor = dim
            if modeChanged { Self.configureLabel(primaryLabel, multiline: false) }
            primaryLabel.font = font
            primaryLabel.textColor = fg
            if modeChanged || old?.title != data.title {
                primaryLabel.stringValue = data.title
            }

        case .heading:
            symbolLabel.isHidden = true
            numberLabel.isHidden = true
            iconView.isHidden = true
            iconView.image = nil
            programLabel.isHidden = true
            if !programLabel.stringValue.isEmpty { programLabel.stringValue = "" }
            secondaryLabel.isHidden = true
            if !secondaryLabel.stringValue.isEmpty { secondaryLabel.stringValue = "" }
            if modeChanged { Self.configureLabel(primaryLabel, multiline: false) }
            primaryLabel.font = font
            primaryLabel.textColor = dim
            if modeChanged || old?.title != data.title {
                primaryLabel.stringValue = data.title
            }

        case .agent:
            symbolLabel.isHidden = false
            numberLabel.isHidden = true
            if let agentIcon = data.agentIcon {
                iconView.isHidden = false
                if old == nil || old?.item != data.item || old?.agentIcon != data.agentIcon {
                    iconView.image = SidebarIcons.agentImage(agentIcon)
                }
                iconView.contentTintColor = onFill ?? look?.agentIconColor(for: agentIcon) ?? fg
            } else {
                iconView.isHidden = true
                iconView.image = nil
            }
            if old == nil || old?.state != data.state {
                symbolLabel.stringValue = Core.symbol(of: data.state) ?? ""
                symbolLabel.textColor = look?.color(for: data.state) ?? fg
            }

            if data.isPriority {
                if let agentTitle = data.agentTitle, !agentTitle.isEmpty {
                    // Priority 2-line row: wrapped task title on top, dim `<heading> · <subtitle>` below.
                    if modeChanged {
                        Self.configureLabel(primaryLabel, multiline: true)
                        Self.configureLabel(secondaryLabel, multiline: false)
                    }
                    primaryLabel.font = data.attention ? boldFont : font
                    primaryLabel.textColor = fg
                    if modeChanged || old?.agentTitle != data.agentTitle {
                        primaryLabel.stringValue = agentTitle
                    }

                    programLabel.isHidden = true
                    if !programLabel.stringValue.isEmpty { programLabel.stringValue = "" }

                    let meta = data.subtitle.isEmpty ? data.title : "\(data.title) \u{b7} \(data.subtitle)"
                    secondaryLabel.isHidden = false
                    secondaryLabel.font = secFont
                    secondaryLabel.textColor = dim
                    if modeChanged || old?.title != data.title || old?.subtitle != data.subtitle {
                        secondaryLabel.stringValue = meta
                    }
                } else {
                    // Priority 1-line compact row: `<heading>` on the left, `<subtitle>` right-aligned dim.
                    if modeChanged {
                        Self.configureLabel(primaryLabel, multiline: false)
                    }
                    primaryLabel.font = data.attention ? boldFont : font
                    primaryLabel.textColor = fg
                    if modeChanged || old?.title != data.title {
                        primaryLabel.stringValue = data.title
                    }

                    programLabel.isHidden = false
                    programLabel.font = secFont
                    programLabel.textColor = dim
                    if modeChanged || old?.subtitle != data.subtitle {
                        programLabel.stringValue = data.subtitle
                    }

                    secondaryLabel.isHidden = true
                    if !secondaryLabel.stringValue.isEmpty { secondaryLabel.stringValue = "" }
                }
            } else {
                // Grouped row: `<heading> · <subtitle>` on line 1, optional wrapped `agentTitle` below.
                if modeChanged {
                    Self.configureLabel(primaryLabel, multiline: false)
                }
                let attr = NSMutableAttributedString(
                    string: data.title,
                    attributes: [.font: data.attention ? boldFont : font, .foregroundColor: fg])
                if !data.subtitle.isEmpty {
                    attr.append(NSAttributedString(
                        string: " \u{b7} \(data.subtitle)",
                        attributes: [.font: font, .foregroundColor: fg.withAlphaComponent(SidebarLook.suffixAlpha)]))
                }
                let para = NSMutableParagraphStyle()
                para.lineBreakMode = .byTruncatingTail
                attr.addAttribute(.paragraphStyle, value: para, range: NSRange(location: 0, length: attr.length))
                primaryLabel.attributedStringValue = attr

                programLabel.isHidden = true
                if !programLabel.stringValue.isEmpty { programLabel.stringValue = "" }

                if let agentTitle = data.agentTitle, !agentTitle.isEmpty {
                    if modeChanged {
                        Self.configureLabel(secondaryLabel, multiline: true)
                    }
                    secondaryLabel.isHidden = false
                    secondaryLabel.font = font
                    secondaryLabel.textColor = fg
                    if modeChanged || old?.agentTitle != data.agentTitle {
                        secondaryLabel.stringValue = agentTitle
                    }
                } else {
                    secondaryLabel.isHidden = true
                    if !secondaryLabel.stringValue.isEmpty { secondaryLabel.stringValue = "" }
                }
            }
        }
    }

    private var symbolColumnWidth: CGFloat {
        ceil((look?.cellWidth ?? 7.8) * 2)
    }

    private var numberColumnWidth: CGFloat {
        ceil((look?.cellWidth ?? 7.8) * 2)
    }

    private var iconSide: CGFloat {
        max(12, ((look?.font.pointSize ?? 13) * 1.1).rounded())
    }

    private var iconColumnWidth: CGFloat {
        iconSide + max(4, (look?.cellWidth ?? 7.8).rounded())
    }

    private var lineHeight: CGFloat {
        look?.lineHeight ?? 16
    }

    private var secondaryLineHeight: CGFloat {
        look?.secondaryLineHeight ?? 14
    }

    private static func wrappedHeight(of label: NSTextField, width: CGFloat, lineHeight: CGFloat) -> CGFloat {
        let measured = ceil(label.sizeThatFits(NSSize(width: width, height: .greatestFiniteMagnitude)).height)
        return max(lineHeight, min(measured, lineHeight * 2))
    }

    /// Width needed for a single-line `NSTextField` label to draw without tail truncation
    /// (`NSTextFieldCell` reserves 2 pt horizontal padding on each side when drawing).
    static func singleLineWidth(of label: NSTextField) -> CGFloat {
        let textW = label.attributedStringValue.size().width
        return ceil(max(label.intrinsicContentSize.width, textW) + 4)
    }

    /// Exact height of this row at `width` points.
    func fittingHeight(forWidth width: CGFloat) -> CGFloat {
        let base = lineHeight
        guard let data, case .agent = data.item else { return base }
        let iconW = data.agentIcon != nil ? iconColumnWidth : 0
        if data.isPriority {
            let pad = Self.priorityVerticalPadding * 2
            guard !secondaryLabel.isHidden else { return pad + base }
            let textW = max(1, width - Self.horizontalInset * 2 - symbolColumnWidth - iconW)
            let primaryH = Self.wrappedHeight(of: primaryLabel, width: textW, lineHeight: base)
            return pad + primaryH + Self.priorityMetaTopSpacing + secondaryLineHeight
        }
        guard !secondaryLabel.isHidden else { return base }
        let textW = max(1, width - Self.horizontalInset * 2 - symbolColumnWidth - iconW)
        let titleH = Self.wrappedHeight(of: secondaryLabel, width: textW, lineHeight: base)
        return Self.groupedMultilinePadding * 2 + base + titleH
    }

    override func layout() {
        super.layout()
        guard let data else { return }
        let w = bounds.width
        let inset = Self.horizontalInset
        let lineH = lineHeight
        let symW = symbolColumnWidth

        switch data.item {
        case .machine:
            symbolLabel.frame = NSRect(x: inset, y: 0, width: symW, height: lineH)
            layoutCompact(x: inset + symW, y: 0, width: max(0, w - inset * 2 - symW))

        case .space:
            let numW = numberColumnWidth
            symbolLabel.frame = NSRect(x: inset, y: 0, width: symW, height: lineH)
            numberLabel.frame = NSRect(x: inset + symW, y: 0, width: numW, height: lineH)
            var x = inset + symW + numW
            if data.hasIconColumn {
                let side = iconSide
                let iconY = max(0, ((lineH - side) / 2).rounded())
                iconView.frame = NSRect(x: x, y: iconY, width: side, height: side)
                x += iconColumnWidth
            }
            primaryLabel.frame = NSRect(x: x, y: 0, width: max(0, w - x - inset), height: lineH)

        case .heading:
            primaryLabel.frame = NSRect(x: inset, y: 0, width: max(0, w - inset * 2), height: lineH)

        case .agent:
            let iconW = data.agentIcon != nil ? iconColumnWidth : 0
            let side = iconSide
            let iconOffsetY = max(0, ((lineH - side) / 2).rounded())
            let x = inset + symW + iconW
            let textW = max(0, w - x - inset)
            if data.isPriority {
                let pad = Self.priorityVerticalPadding
                symbolLabel.frame = NSRect(x: inset, y: pad, width: symW, height: lineH)
                if data.agentIcon != nil {
                    iconView.frame = NSRect(x: inset + symW, y: pad + iconOffsetY, width: side, height: side)
                }
                if !secondaryLabel.isHidden {
                    // Priority 2-line row.
                    let primaryH = Self.wrappedHeight(of: primaryLabel, width: max(1, textW), lineHeight: lineH)
                    primaryLabel.frame = NSRect(x: x, y: pad, width: textW, height: primaryH)
                    let metaY = pad + primaryH + Self.priorityMetaTopSpacing
                    secondaryLabel.frame = NSRect(
                        x: x, y: metaY, width: textW,
                        height: max(0, bounds.height - metaY - pad))
                } else {
                    // Priority 1-line compact row.
                    layoutCompact(x: x, y: pad, width: textW)
                }
            } else if !secondaryLabel.isHidden {
                // Grouped multi-line row.
                let pad = Self.groupedMultilinePadding
                symbolLabel.frame = NSRect(x: inset, y: pad, width: symW, height: lineH)
                if data.agentIcon != nil {
                    iconView.frame = NSRect(x: inset + symW, y: pad + iconOffsetY, width: side, height: side)
                }
                primaryLabel.frame = NSRect(x: x, y: pad, width: textW, height: lineH)
                secondaryLabel.frame = NSRect(
                    x: x, y: pad + lineH, width: textW,
                    height: max(0, bounds.height - pad * 2 - lineH))
            } else {
                // Grouped single-line compact row.
                symbolLabel.frame = NSRect(x: inset, y: 0, width: symW, height: lineH)
                if data.agentIcon != nil {
                    iconView.frame = NSRect(x: inset + symW, y: iconOffsetY, width: side, height: side)
                }
                primaryLabel.frame = NSRect(x: x, y: 0, width: textW, height: lineH)
            }
        }
    }

    /// One line: the primary label at the left, the dim program label at the right.
    private func layoutCompact(x: CGFloat, y: CGFloat, width: CGFloat) {
        let lineH = lineHeight
        let leadingNat = Self.singleLineWidth(of: primaryLabel)
        let trailingNat = programLabel.stringValue.isEmpty
            ? 0 : Self.singleLineWidth(of: programLabel)
        let widths = sidebarCompactRowWidths(
            available: Double(width),
            leadingNatural: Double(leadingNat),
            trailingNatural: Double(trailingNat),
            gap: Double(Self.priorityProgramGap))
        let leadingW = CGFloat(widths.leading)
        let trailingW = CGFloat(widths.trailing)
        primaryLabel.frame = NSRect(x: x, y: y, width: leadingW, height: lineH)
        let secH = secondaryLineHeight
        let primaryFont = primaryLabel.font ?? look?.font
        let secFont = programLabel.font ?? look?.secondaryFont
        let baselineShift: CGFloat = if let primaryFont, let secFont {
            min(max(0, (primaryFont.ascender - secFont.ascender).rounded()), max(0, lineH - secH))
        } else {
            max(0, ((lineH - secH) / 2).rounded())
        }
        programLabel.frame = NSRect(
            x: x + width - trailingW, y: y + baselineShift,
            width: trailingW, height: secH)
    }

    /// Snapshot of the actual rendered AppKit subviews (for debug automation).
    func debugLayoutInfo() -> DebugLayoutInfo {
        let mode: String
        switch data?.item {
        case .machine: mode = "machine"
        case .space: mode = "space"
        case .heading: mode = "heading"
        case .agent:
            if data?.isPriority == true {
                mode = secondaryLabel.isHidden ? "priority-1" : "priority-2"
            } else {
                mode = secondaryLabel.isHidden ? "grouped-1" : "grouped-2"
            }
        case nil: mode = "empty"
        }
        let attr = primaryLabel.attributedStringValue
        let primaryFont = (attr.length > 0 ? attr.attribute(.font, at: 0, effectiveRange: nil) as? NSFont : nil)
            ?? primaryLabel.font
        let primaryBold = primaryFont.map { NSFontManager.shared.traits(of: $0).contains(.boldFontMask) } ?? false
        let primaryColor = (attr.length > 0 ? attr.attribute(.foregroundColor, at: 0, effectiveRange: nil) as? NSColor : nil)
            ?? primaryLabel.textColor
        return DebugLayoutInfo(
            mode: mode,
            primaryText: primaryLabel.stringValue,
            primaryMaxLines: primaryLabel.maximumNumberOfLines,
            primaryWraps: primaryLabel.cell?.wraps ?? false,
            primaryBold: primaryBold,
            primaryFontSize: primaryFont?.pointSize ?? 0,
            primaryColor: primaryColor,
            primaryFrame: primaryLabel.frame,
            programVisible: !programLabel.isHidden,
            programText: programLabel.stringValue,
            programFontSize: programLabel.font?.pointSize ?? 0,
            programColor: programLabel.textColor,
            programFrame: programLabel.frame,
            secondaryVisible: !secondaryLabel.isHidden,
            secondaryText: secondaryLabel.stringValue,
            secondaryMaxLines: secondaryLabel.maximumNumberOfLines,
            secondaryWraps: secondaryLabel.cell?.wraps ?? false,
            secondaryFontSize: secondaryLabel.font?.pointSize ?? 0,
            secondaryColor: secondaryLabel.textColor,
            secondaryFrame: secondaryLabel.frame,
            symbolFrame: symbolLabel.frame)
    }

    override func draw(_ dirtyRect: NSRect) {
        if showsCurrent {
            (look?.selected ?? .unemphasizedSelectedContentBackgroundColor).setFill()
            bounds.fill()
        }
        if drop == .target {
            NSColor.controlAccentColor.setFill()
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

/// The picture of an agent row that follows the pointer in a drag. It takes no events.
private final class SidebarDragImage: NSView {
    init?(of row: SidebarListRow, look: SidebarLook) {
        guard let picture = row.bitmapImageRepForCachingDisplay(in: row.bounds) else { return nil }
        row.cacheDisplay(in: row.bounds, to: picture)
        let image = NSImage(size: row.bounds.size)
        image.addRepresentation(picture)
        super.init(frame: NSRect(origin: .zero, size: row.bounds.size))
        wantsLayer = true
        layer?.backgroundColor = look.background.withAlphaComponent(0.9).cgColor
        layer?.borderColor = NSColor.controlAccentColor.cgColor
        layer?.borderWidth = 1
        layer?.cornerRadius = 4
        layer?.masksToBounds = true
        let view = NSImageView(image: image)
        view.frame = bounds
        addSubview(view)
        setAccessibilityElement(false)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    override func hitTest(_ point: NSPoint) -> NSView? { nil }
}

/// A text at the right of a heading of the sidebar that is a button.
class SidebarHeadingButton: NSView {
    var onPress: (() -> Void)?
    fileprivate let textField: NSTextField
    private let name: String

    /// `name` is the accessibility label.
    init(text: String, name: String, toolTip: String) {
        self.name = name
        textField = NSTextField(labelWithString: text)
        super.init(frame: .zero)
        self.toolTip = toolTip
        textField.usesSingleLineMode = true
        textField.lineBreakMode = .byTruncatingTail
        textField.alignment = .right
        textField.setAccessibilityElement(false)
        addSubview(textField)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { false }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    var naturalWidth: CGFloat { SidebarListRow.singleLineWidth(of: textField) }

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
    override func accessibilityLabel() -> String? { name }
    override func accessibilityHelp() -> String? { toolTip }

    override func accessibilityPerformPress() -> Bool {
        onPress?()
        return true
    }
}

/// Flat borderless button showing the agents sort order (`grouped` or `priority`) on the
/// right of the `agents` heading. Fixed accessibility name `"Order of agents"`, value set to
/// the order label, tooltip `"Order of agents: <label>"`. Never takes keyboard focus.
final class SidebarSortButton: SidebarHeadingButton {
    var label: String {
        get { textField.stringValue }
        set {
            textField.stringValue = newValue
            toolTip = "Order of agents: \(newValue)"
            needsLayout = true
        }
    }

    override func accessibilityValue() -> Any? { label }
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

/// Decorative view (such as the priority tier divider) that ignores mouse events and is hidden
/// from the accessibility tree.
private final class NonInteractiveView: NSView {
    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { false }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }
    override func isAccessibilityElement() -> Bool { false }
    override func accessibilityRole() -> NSAccessibility.Role? { nil }
}
