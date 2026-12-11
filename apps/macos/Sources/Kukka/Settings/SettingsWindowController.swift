import AppKit
import Carbon.HIToolbox
import KukkaModel
import SwiftUI

/// The Settings window, laid out like System Settings: a sidebar that lists every page with its
/// icon (the Problems page first while the config has problems, each section of the schema,
/// Profiles after Terminal, then Triggers, Link Rules, Open Links and Keyboard Shortcuts), and
/// the selected page, a SwiftUI form, on the right. The toolbar tabs it replaced hid six pages
/// behind the overflow chevron at the default width; a sidebar shows them all. A search field
/// over the sidebar lists the results of a search in place of the pages.
final class SettingsWindowController: NSWindowController {
    let model: SettingsModel
    private let split = SettingsSplitController()

    /// The identifier of the Profiles page, which has no section of the schema.
    private static let profilesPage = "profiles"
    /// The pages of the lists and the shortcuts, after the sections of the schema.
    static let triggersPage = "triggers"
    static let linkRulesPage = "link-rules"
    static let openLinksPage = "open-links"
    static let shortcutsPage = "shortcuts"
    /// The Problems page: first, only while the config has problems.
    static let problemsPage = "problems"
    /// The accessibility identifier of the window, by which the checks' driver finds it.
    static let accessibilityID = "kukka-settings"

    private static let icons: [String: String] = [
        "font": "textformat", "window": "macwindow", "terminal": "terminal", "theme": "circle.lefthalf.filled",
        "hotkey": "keyboard", "notifications": "bell", "clipboard": "doc.on.clipboard", "links": "link.circle",
        "badge": "app.badge", "background": "photo", "startup": "power", "restore": "clock.arrow.circlepath",
        "sidebar": "sidebar.left",
        "shell_integration": "chevron.left.forwardslash.chevron.right", "images": "photo.on.rectangle",
        SettingsWindowController.profilesPage: "person.2",
        SettingsWindowController.triggersPage: "bolt",
        SettingsWindowController.linkRulesPage: "link",
        SettingsWindowController.openLinksPage: "arrow.up.forward.app",
        SettingsWindowController.shortcutsPage: "command",
        SettingsWindowController.problemsPage: "exclamationmark.triangle",
    ]

    init(model: SettingsModel) {
        self.model = model
        let window = NSWindow(contentViewController: split)
        window.styleMask = [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView]
        // The title over the page, right of a full-height sidebar, as in System Settings.
        window.toolbar = split.toolbar
        window.toolbarStyle = .unified
        window.isRestorable = false
        window.setAccessibilityIdentifier(Self.accessibilityID)
        super.init(window: window)
        model.window = window
        model.showProfiles = { [weak self] in self?.select(section: Self.profilesPage) }
        model.showSection = { [weak self] in self?.select(section: $0) }
        model.onReload = { [weak self] in self?.syncProblemsPage() }
        split.search = { [weak self] in self?.searchRows($0) ?? [] }
        split.reveal = { [weak self] in self?.model.reveal($0) }
        buildPages()
        syncProblemsPage()
        // Every page's row in the sidebar without scrolling (with room for the Problems row),
        // as far as the screen allows, and the widest page (520 pt) beside it.
        let fitting = split.fittingHeight(rows: split.pages.count + (model.problems.isEmpty ? 1 : 0))
        let screen = NSScreen.main?.visibleFrame.height ?? fitting
        window.setContentSize(NSSize(width: 760, height: min(max(fitting, 560), screen - 40)))
        window.contentMinSize = NSSize(width: 720, height: 420)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    /// The pages' names in the sidebar's order, and the identifier of the selected one (debug
    /// steps).
    var pageTitles: [String] { split.pages.map(\.title) }
    var selectedPage: String? { split.selected?.id }
    /// The rows that the sidebar shows (the results while the search field has text), and a
    /// click on one (debug steps).
    var sidebarRows: [SidebarRow] { split.sidebarRows }
    func chooseSidebarRow(_ index: Int) { split.chooseSidebarRow(index) }
    #if DEBUG || KUKKA_AUTOMATION
    func pressSidebarKey(_ keyCode: Int) { split.pressSidebarKey(keyCode) }
    #endif

    /// The rows of a search: the options that the core finds, in its order (the order of Linux
    /// and Windows) without those that no page has, then the pages whose title has each word
    /// of the query, in the sidebar's order. As on Linux, the pages of an option (Link Rules,
    /// Open Links: the core finds them) and the Problems page, which is not always there, are
    /// no page rows.
    private func searchRows(_ query: String) -> [SidebarRow] {
        let options = model.searchOptions(query).map { match in
            SidebarRow(target: .option(match.key), title: match.title,
                       symbol: Self.icons[SettingsModel.optionTabs[match.key] ?? match.section] ?? "gearshape",
                       subtitle: match.sectionTitle, matched: match.matched)
        }
        let skipped = Set(SettingsModel.optionTabs.values).union([Self.problemsPage])
        let pages = split.pages.filter { !skipped.contains($0.id) && SettingsSearch.pageMatches($0.title, query: query) }
        return options + pages.map { SidebarRow(target: .page($0.id), title: $0.title, symbol: $0.symbol) }
    }

    /// One page per section, in schema order, Profiles after Terminal, then the lists.
    private func buildPages() {
        var pages: [SettingsPage] = []
        for section in model.sections {
            pages.append(page(SettingsSectionView(model: model, sectionID: section.id), id: section.id, title: section.title))
            if section.id == "terminal" {
                pages.append(page(ProfilesView(model: model), id: Self.profilesPage, title: "Profiles"))
            }
        }
        pages.append(page(EntriesView(model: model, kind: .trigger), id: Self.triggersPage, title: EntryKind.trigger.title))
        pages.append(page(EntriesView(model: model, kind: .linkRule), id: Self.linkRulesPage, title: EntryKind.linkRule.title))
        pages.append(page(EntriesView(model: model, kind: .linkOpen), id: Self.openLinksPage, title: EntryKind.linkOpen.title))
        pages.append(page(ShortcutsEditorView(model: model), id: Self.shortcutsPage, title: "Keyboard Shortcuts"))
        split.setPages(pages)
    }

    /// Adds, updates or removes the Problems page, first, with the number of problems.
    private func syncProblemsPage() {
        let count = model.problems.count
        let present = split.pages.first?.id == Self.problemsPage
        let title = "Problems (\(count))"
        switch (present, count) {
        case (false, 0): break
        case (true, 0): split.setPages(Array(split.pages.dropFirst()))
        case (true, _):
            var pages = split.pages
            pages[0].title = title
            split.setPages(pages)
        case (false, _):
            split.setPages([page(ProblemsView(model: model), id: Self.problemsPage, title: title)] + split.pages)
        }
    }

    private func page(_ view: some View, id: String, title: String) -> SettingsPage {
        SettingsPage(id: id, title: title, symbol: Self.icons[id] ?? "gearshape", controller: NSHostingController(rootView: view))
    }

    func show() {
        model.reload()
        split.endSearch()
        guard let window else { return }
        if !window.isVisible { window.center() }
        FocusPolicy.show(window)
    }

    /// Selects a section's page, or the Profiles page with "profiles" (scripts, deep links).
    /// A page chosen from outside the sidebar (the Problems page, a deep link) ends the search.
    func select(section: String) {
        split.open(id: section)
    }
}

/// A page of the Settings: its sidebar row and its view controller (kept while the window
/// lives, so a page keeps its state when another one is shown).
struct SettingsPage {
    let id: String
    var title: String
    let symbol: String
    let controller: NSViewController
}

/// A row of the sidebar: a page, or while the search field has text, a result of the search.
struct SidebarRow {
    enum Target { case page(String), option(String) }
    /// What a click shows: the page, or the row of the option on its page.
    var target: Target
    var title: String
    var symbol: String
    /// The section of an option, under the title.
    var subtitle: String?
    /// The characters of `title` that the query matched, drawn bold.
    var matched: [Int] = []
}

/// The sidebar and the selected page. The window title is the selected page's name, as in
/// System Settings: the window follows the title of its content view controller, this one, so
/// the controller carries it too (with only `window.title` set, a change of page left the
/// window titled "Untitled", issue 25).
private final class SettingsSplitController: NSSplitViewController, NSToolbarDelegate {
    private let sidebar = SettingsSidebar()
    private let detail = NSViewController()
    private(set) var pages: [SettingsPage] = []
    private(set) var selected: SettingsPage?
    let toolbar = NSToolbar(identifier: "kukka-settings")
    /// The rows of the results of a query, and what leads to the row of an option (the window
    /// sets them).
    var search: (String) -> [SidebarRow] = { _ in [] }
    var reveal: (String) -> Void = { _ in }
    /// Set while a row of the sidebar shows its page: the results stay.
    private var choosing = false

    override init(nibName: NSNib.Name?, bundle: Bundle?) {
        super.init(nibName: nibName, bundle: bundle)
        detail.view = NSView()
        let side = NSSplitViewItem(sidebarWithViewController: sidebar)
        side.canCollapse = false
        side.minimumThickness = 190
        side.maximumThickness = 260
        addSplitViewItem(side)
        let content = NSSplitViewItem(viewController: detail)
        content.minimumThickness = 520
        addSplitViewItem(content)
        sidebar.onChoose = { [weak self] row in
            guard let self else { return }
            choosing = true
            defer { choosing = false }
            switch row.target {
            case let .page(id): select(id: id)
            case let .option(key): reveal(key)
            }
        }
        sidebar.onSearch = { [weak self] in self?.searched($0) }
        toolbar.delegate = self
        toolbar.displayMode = .iconOnly
        toolbar.allowsUserCustomization = false
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    /// Replaces the list of pages and keeps the selected page when it is still there (else the
    /// first page).
    func setPages(_ new: [SettingsPage]) {
        pages = new
        sidebar.rows = new.map { SidebarRow(target: .page($0.id), title: $0.title, symbol: $0.symbol) }
        let index = selected.flatMap { current in new.firstIndex { $0.id == current.id } } ?? 0
        if !new.isEmpty { show(index: index) }
    }

    /// The content height at which `rows` sidebar rows show without scrolling.
    func fittingHeight(rows: Int) -> CGFloat { sidebar.fittingHeight(rows: rows) }

    func select(id: String) {
        if let index = pages.firstIndex(where: { $0.id == id }) { show(index: index) }
    }

    /// Selects a page from outside the sidebar: the search ends, unless a result led here.
    func open(id: String) {
        if !choosing { endSearch() }
        select(id: id)
    }

    /// Empties the search field: the sidebar shows the pages again.
    func endSearch() {
        // Also a query of only spaces, which shows no results.
        sidebar.clearField()
        guard sidebar.results != nil else { return }
        searched("")
    }

    var sidebarRows: [SidebarRow] { sidebar.shown }
    func chooseSidebarRow(_ index: Int) { sidebar.choose(row: index) }
    #if DEBUG || KUKKA_AUTOMATION
    func pressSidebarKey(_ keyCode: Int) { sidebar.press(keyCode) }
    #endif

    /// A query shows its results in the sidebar; an empty one (or only spaces, as on Linux and
    /// Windows) the pages again, the shown one selected.
    private func searched(_ query: String) {
        let query = query.trimmingCharacters(in: .whitespacesAndNewlines)
        sidebar.results = query.isEmpty ? nil : search(query)
        if query.isEmpty, let index = pages.firstIndex(where: { $0.id == selected?.id }) { sidebar.select(row: index) }
    }

    private func show(index: Int) {
        let page = pages[index]
        sidebar.select(row: index)
        if selected?.controller !== page.controller {
            selected?.controller.view.removeFromSuperview()
            selected?.controller.removeFromParent()
            detail.addChild(page.controller)
            let view = page.controller.view
            view.translatesAutoresizingMaskIntoConstraints = false
            detail.view.addSubview(view)
            NSLayoutConstraint.activate([
                view.leadingAnchor.constraint(equalTo: detail.view.leadingAnchor),
                view.trailingAnchor.constraint(equalTo: detail.view.trailingAnchor),
                view.topAnchor.constraint(equalTo: detail.view.topAnchor),
                view.bottomAnchor.constraint(equalTo: detail.view.bottomAnchor),
            ])
        }
        selected = page
        page.controller.title = page.title
        title = page.title
        view.window?.title = page.title
    }

    // The title sits right of the sidebar, over the page.
    func toolbarDefaultItemIdentifiers(_ toolbar: NSToolbar) -> [NSToolbarItem.Identifier] { [.sidebarTrackingSeparator] }
    func toolbarAllowedItemIdentifiers(_ toolbar: NSToolbar) -> [NSToolbarItem.Identifier] { [.sidebarTrackingSeparator] }
    func toolbar(_ toolbar: NSToolbar, itemForItemIdentifier id: NSToolbarItem.Identifier,
                 willBeInsertedIntoToolbar flag: Bool) -> NSToolbarItem? { nil }
}

/// The list of pages: a source list with an icon and the name of each page, under a search
/// field. While the field has text, the list shows the results instead: each option with its
/// section under it, then the matching pages. A click on a result shows its page and leaves the
/// results, also a second click on the same one; the field's Down arrow and Return go to the
/// first one, Up on the first one goes back to the field, Escape in either clears the field.
private final class SettingsSidebar: NSViewController, NSTableViewDataSource, NSTableViewDelegate,
    NSSearchFieldDelegate {
    /// The pages.
    var rows: [SidebarRow] = [] {
        didSet { if results == nil { reload() } }
    }
    /// The results of the query in the field; nil while it is empty.
    var results: [SidebarRow]? {
        didSet { reload() }
    }
    var shown: [SidebarRow] { results ?? rows }
    var onChoose: (SidebarRow) -> Void = { _ in }
    var onSearch: (String) -> Void = { _ in }
    private let table = SidebarTable()
    private let searchField = NSSearchField()
    /// Set while the window changes the selection itself, so it is not reported back.
    private var selecting = false

    override func loadView() {
        let column = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("page"))
        table.addTableColumn(column)
        table.headerView = nil
        column.resizingMask = .autoresizingMask
        table.columnAutoresizingStyle = .firstColumnOnlyAutoresizingStyle
        table.style = .sourceList
        table.rowSizeStyle = .custom
        table.rowHeight = Self.rowHeight
        table.allowsEmptySelection = false
        table.dataSource = self
        table.delegate = self
        table.setAccessibilityIdentifier("settings-sidebar")
        table.setAccessibilityLabel("Settings pages")
        table.onReclick = { [weak self] in self?.choose(row: $0) }
        table.onKey = { [weak self] in self?.key($0) ?? false }
        let scroll = NSScrollView(frame: NSRect(x: 0, y: 0, width: 210, height: 400))
        scroll.documentView = table
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.drawsBackground = false
        searchField.placeholderString = "Search"
        searchField.setAccessibilityLabel("Search settings")
        searchField.sendsSearchStringImmediately = true
        searchField.target = self
        searchField.action = #selector(searchChanged)
        searchField.delegate = self
        // ui-ax counts the controls of a page without it, as without the sidebar's rows.
        searchField.setAccessibilityIdentifier("settings-search")
        let container = NSView()
        for view in [searchField, scroll] as [NSView] {
            view.translatesAutoresizingMaskIntoConstraints = false
            container.addSubview(view)
        }
        NSLayoutConstraint.activate([
            searchField.topAnchor.constraint(equalTo: container.safeAreaLayoutGuide.topAnchor, constant: Self.fieldGap),
            searchField.leadingAnchor.constraint(equalTo: container.leadingAnchor, constant: 10),
            searchField.trailingAnchor.constraint(equalTo: container.trailingAnchor, constant: -10),
            scroll.topAnchor.constraint(equalTo: searchField.bottomAnchor, constant: Self.fieldGap),
            scroll.leadingAnchor.constraint(equalTo: container.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: container.trailingAnchor),
            scroll.bottomAnchor.constraint(equalTo: container.bottomAnchor),
        ])
        view = container
    }

    /// The one column spans the sidebar, or the names are cut at the column's first width.
    override func viewDidLayout() {
        super.viewDidLayout()
        table.sizeLastColumnToFit()
    }

    /// Rows a little lower than the source list's default (32 pt on macOS 26), so that every
    /// page fits a laptop screen; the text keeps the system size. A result with a section
    /// under its title is higher.
    private static let rowHeight: CGFloat = 26
    private static let resultHeight: CGFloat = 40
    /// The space above and below the search field.
    private static let fieldGap: CGFloat = 6
    /// The toolbar above the search field, and the source list's insets.
    private static let chrome: CGFloat = 52 + 10 + 10

    func fittingHeight(rows: Int) -> CGFloat {
        Self.chrome + 2 * Self.fieldGap + searchField.fittingSize.height
            + CGFloat(rows) * (Self.rowHeight + table.intercellSpacing.height)
    }

    func select(row: Int) {
        guard results == nil, table.selectedRow != row else { return }
        selecting = true
        table.selectRowIndexes([row], byExtendingSelection: false)
        table.scrollRowToVisible(row)
        selecting = false
    }

    /// A click on row `row`; on the selected row it shows its page again (a second click on a
    /// result scrolls to the option again).
    func choose(row: Int) {
        guard shown.indices.contains(row) else { return }
        if table.selectedRow == row {
            onChoose(shown[row])
        } else {
            table.selectRowIndexes([row], byExtendingSelection: false)
        }
    }

    func clearField() { searchField.stringValue = "" }

    #if DEBUG || KUKKA_AUTOMATION
    /// A key pressed in the list (debug steps).
    func press(_ keyCode: Int) {
        if let event = NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: view.window?.windowNumber ?? 0, context: nil, characters: "", charactersIgnoringModifiers: "",
            isARepeat: false, keyCode: UInt16(keyCode)) {
            table.keyDown(with: event)
        }
    }
    #endif

    /// A key in the list of results: Escape ends the search, Up on the first result goes back
    /// to the field (both give the field the focus). False for any other key.
    @discardableResult
    func key(_ keyCode: Int) -> Bool {
        guard results != nil, keyCode == kVK_Escape || (keyCode == kVK_UpArrow && table.selectedRow <= 0) else {
            return false
        }
        if keyCode == kVK_Escape {
            clearField()
            onSearch("")
        }
        view.window?.makeFirstResponder(searchField)
        return true
    }

    /// Shows `shown`; the results with none selected (no page is chosen yet).
    private func reload() {
        selecting = true
        table.allowsEmptySelection = results != nil
        table.setAccessibilityLabel(results == nil ? "Settings pages" : "Search results")
        table.reloadData()
        if results != nil { table.deselectAll(nil) }
        selecting = false
    }

    @objc private func searchChanged() { onSearch(searchField.stringValue) }

    /// Down arrow and Return in the field go to the first result.
    func control(_ control: NSControl, textView: NSTextView, doCommandBy selector: Selector) -> Bool {
        guard results?.isEmpty == false,
              [#selector(NSResponder.moveDown(_:)), #selector(NSResponder.insertNewline(_:))].contains(selector) else {
            return false
        }
        view.window?.makeFirstResponder(table)
        choose(row: 0)
        return true
    }

    func numberOfRows(in tableView: NSTableView) -> Int { shown.count }

    func tableView(_ tableView: NSTableView, heightOfRow row: Int) -> CGFloat {
        shown[row].subtitle == nil ? Self.rowHeight : Self.resultHeight
    }

    func tableView(_ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int) -> NSView? {
        let cell = tableView.makeView(withIdentifier: SidebarCell.id, owner: nil) as? SidebarCell ?? SidebarCell()
        cell.row = shown[row]
        return cell
    }

    func tableViewSelectionDidChange(_ notification: Notification) {
        if !selecting, shown.indices.contains(table.selectedRow) { onChoose(shown[table.selectedRow]) }
    }
}

/// The table of the sidebar. A click on the selected row changes no selection, so it reports
/// it; the search takes some keys first (`SettingsSidebar.key`).
private final class SidebarTable: NSTableView {
    var onReclick: (Int) -> Void = { _ in }
    var onKey: (Int) -> Bool = { _ in false }

    override func mouseDown(with event: NSEvent) {
        let clicked = self.row(at: convert(event.locationInWindow, from: nil))
        let selected = clicked >= 0 && clicked == selectedRow
        super.mouseDown(with: event)
        if selected { onReclick(clicked) }
    }

    override func keyDown(with event: NSEvent) {
        if !onKey(Int(event.keyCode)) { super.keyDown(with: event) }
    }
}

/// A row of the sidebar: the icon, the title with the matched characters in bold, and the
/// section of a result under it.
private final class SidebarCell: NSTableCellView {
    static let id = NSUserInterfaceItemIdentifier("page-cell")
    private let subtitle = NSTextField(labelWithString: "")
    var row: SidebarRow? {
        didSet { show() }
    }

    init() {
        super.init(frame: .zero)
        identifier = Self.id
        let image = NSImageView()
        let title = NSTextField(labelWithString: "")
        for label in [title, subtitle] {
            label.lineBreakMode = .byTruncatingTail
            label.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        }
        // A long title is cut in the narrow sidebar; hovering shows it whole.
        title.allowsExpansionToolTips = true
        subtitle.font = .systemFont(ofSize: NSFont.smallSystemFontSize)
        subtitle.textColor = .secondaryLabelColor
        let text = NSStackView(views: [title, subtitle])
        text.orientation = .vertical
        text.alignment = .leading
        text.spacing = 1
        for view in [image, text] as [NSView] {
            view.translatesAutoresizingMaskIntoConstraints = false
            addSubview(view)
        }
        imageView = image
        textField = title
        NSLayoutConstraint.activate([
            image.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 2),
            image.centerYAnchor.constraint(equalTo: centerYAnchor),
            image.widthAnchor.constraint(equalToConstant: 18),
            text.leadingAnchor.constraint(equalTo: image.trailingAnchor, constant: 6),
            text.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -2),
            text.centerYAnchor.constraint(equalTo: centerYAnchor),
        ])
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    /// The title's colour follows the selection: an attributed string does not.
    override var backgroundStyle: NSView.BackgroundStyle {
        didSet { show() }
    }

    private func show() {
        guard let row else { return }
        imageView?.image = NSImage(systemSymbolName: row.symbol, accessibilityDescription: nil)
        subtitle.stringValue = row.subtitle ?? ""
        subtitle.isHidden = row.subtitle == nil
        let font = NSFont.systemFont(ofSize: NSFont.systemFontSize)
        let bold = NSFont.boldSystemFont(ofSize: NSFont.systemFontSize)
        let color: NSColor = backgroundStyle == .emphasized ? .alternateSelectedControlTextColor : .labelColor
        let truncating = NSMutableParagraphStyle()
        truncating.lineBreakMode = .byTruncatingTail
        let matched = Set(row.matched)
        let title = NSMutableAttributedString()
        for (i, scalar) in row.title.unicodeScalars.enumerated() {
            title.append(NSAttributedString(string: String(scalar), attributes: [
                .font: matched.contains(i) ? bold : font, .foregroundColor: color, .paragraphStyle: truncating,
            ]))
        }
        textField?.attributedStringValue = title
    }
}
