import AppKit
import SwiftUI

/// The Settings window, laid out like System Settings: a sidebar that lists every page with its
/// icon (the Problems page first while the config has problems, each section of the schema,
/// Profiles after Terminal, then Triggers, Link Rules, Open Links and Keyboard Shortcuts), and
/// the selected page, a SwiftUI form, on the right. The toolbar tabs it replaced hid six pages
/// behind the overflow chevron at the default width; a sidebar shows them all.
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
        guard let window else { return }
        if !window.isVisible { window.center() }
        FocusPolicy.show(window)
    }

    /// Selects a section's page, or the Profiles page with "profiles" (scripts, deep links).
    func select(section: String) {
        split.select(id: section)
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
        sidebar.onSelect = { [weak self] in self?.show(index: $0) }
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
        sidebar.rows = new.map { ($0.title, $0.symbol) }
        let index = selected.flatMap { current in new.firstIndex { $0.id == current.id } } ?? 0
        if !new.isEmpty { show(index: index) }
    }

    /// The content height at which `rows` sidebar rows show without scrolling.
    func fittingHeight(rows: Int) -> CGFloat { sidebar.fittingHeight(rows: rows) }

    func select(id: String) {
        if let index = pages.firstIndex(where: { $0.id == id }) { show(index: index) }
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

/// The list of pages: a source list with an icon and the name of each page.
private final class SettingsSidebar: NSViewController, NSTableViewDataSource, NSTableViewDelegate {
    var rows: [(title: String, symbol: String)] = [] {
        didSet {
            selecting = true
            table.reloadData()
            selecting = false
        }
    }
    var onSelect: (Int) -> Void = { _ in }
    private let table = NSTableView()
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
        let scroll = NSScrollView(frame: NSRect(x: 0, y: 0, width: 210, height: 400))
        scroll.documentView = table
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.drawsBackground = false
        view = scroll
    }

    /// The one column spans the sidebar, or the names are cut at the column's first width.
    override func viewDidLayout() {
        super.viewDidLayout()
        table.sizeLastColumnToFit()
    }

    /// Rows a little lower than the source list's default (32 pt on macOS 26), so that every
    /// page fits a laptop screen; the text keeps the system size.
    private static let rowHeight: CGFloat = 26
    /// The toolbar above the first row and the source list's insets.
    private static let chrome: CGFloat = 52 + 10 + 10

    func fittingHeight(rows: Int) -> CGFloat {
        Self.chrome + CGFloat(rows) * (Self.rowHeight + table.intercellSpacing.height)
    }

    func select(row: Int) {
        guard table.selectedRow != row else { return }
        selecting = true
        table.selectRowIndexes([row], byExtendingSelection: false)
        table.scrollRowToVisible(row)
        selecting = false
    }

    func numberOfRows(in tableView: NSTableView) -> Int { rows.count }

    func tableView(_ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int) -> NSView? {
        let id = NSUserInterfaceItemIdentifier("page-cell")
        let cell = tableView.makeView(withIdentifier: id, owner: nil) as? NSTableCellView ?? Self.makeCell(id)
        cell.textField?.stringValue = rows[row].title
        cell.imageView?.image = NSImage(systemSymbolName: rows[row].symbol, accessibilityDescription: nil)
        return cell
    }

    func tableViewSelectionDidChange(_ notification: Notification) {
        if !selecting, table.selectedRow >= 0 { onSelect(table.selectedRow) }
    }

    private static func makeCell(_ id: NSUserInterfaceItemIdentifier) -> NSTableCellView {
        let cell = NSTableCellView()
        cell.identifier = id
        let image = NSImageView()
        let text = NSTextField(labelWithString: "")
        text.lineBreakMode = .byTruncatingTail
        for view in [image, text] as [NSView] {
            view.translatesAutoresizingMaskIntoConstraints = false
            cell.addSubview(view)
        }
        cell.imageView = image
        cell.textField = text
        NSLayoutConstraint.activate([
            image.leadingAnchor.constraint(equalTo: cell.leadingAnchor, constant: 2),
            image.centerYAnchor.constraint(equalTo: cell.centerYAnchor),
            image.widthAnchor.constraint(equalToConstant: 18),
            text.leadingAnchor.constraint(equalTo: image.trailingAnchor, constant: 6),
            text.trailingAnchor.constraint(equalTo: cell.trailingAnchor, constant: -2),
            text.centerYAnchor.constraint(equalTo: cell.centerYAnchor),
        ])
        return cell
    }
}
