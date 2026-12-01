import AppKit
import SwiftUI

/// The Settings window: a native toolbar-style tab per config section, each a SwiftUI form
/// built from the core's schema, the Profiles page after Terminal, and the Triggers, Link Rules,
/// Open Links and Keyboard Shortcuts pages last.
final class SettingsWindowController: NSWindowController {
    let model: SettingsModel
    private let tabs = SettingsTabs()

    /// The identifier of the Profiles tab, which has no section of the schema.
    private static let profilesTab = "profiles"
    /// The pages of the lists and the shortcuts, after the sections of the schema.
    static let triggersTab = "triggers"
    static let linkRulesTab = "link-rules"
    static let openLinksTab = "open-links"
    static let shortcutsTab = "shortcuts"
    /// The Problems page: first, only while the config has problems.
    static let problemsTab = "problems"

    private static let icons: [String: String] = [
        "font": "textformat", "window": "macwindow", "terminal": "terminal", "theme": "circle.lefthalf.filled",
        "hotkey": "keyboard", "notifications": "bell", "clipboard": "doc.on.clipboard",
        SettingsWindowController.profilesTab: "person.2",
        SettingsWindowController.triggersTab: "bolt",
        SettingsWindowController.linkRulesTab: "link",
        SettingsWindowController.openLinksTab: "arrow.up.forward.app",
        SettingsWindowController.shortcutsTab: "command",
        SettingsWindowController.problemsTab: "exclamationmark.triangle",
    ]

    init(model: SettingsModel) {
        self.model = model
        tabs.tabStyle = .toolbar
        let window = NSWindow(contentViewController: tabs)
        window.styleMask = [.titled, .closable, .miniaturizable, .resizable]
        window.toolbarStyle = .preference
        window.isRestorable = false
        super.init(window: window)
        model.window = window
        model.showProfiles = { [weak self] in self?.select(section: Self.profilesTab) }
        model.showSection = { [weak self] in self?.select(section: $0) }
        model.onReload = { [weak self] in self?.syncProblemsTab() }
        rebuildTabs()
        syncProblemsTab()
        window.setContentSize(NSSize(width: 600, height: 520))
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    /// One tab per section, in schema order, and Profiles after Terminal.
    private func rebuildTabs() {
        for section in model.sections {
            addTab(NSHostingController(rootView: SettingsSectionView(model: model, sectionID: section.id)),
                   id: section.id, title: section.title)
            if section.id == "terminal" {
                addTab(NSHostingController(rootView: ProfilesView(model: model)), id: Self.profilesTab, title: "Profiles")
            }
        }
        addTab(NSHostingController(rootView: EntriesView(model: model, kind: .trigger)),
               id: Self.triggersTab, title: EntryKind.trigger.title)
        addTab(NSHostingController(rootView: EntriesView(model: model, kind: .linkRule)),
               id: Self.linkRulesTab, title: EntryKind.linkRule.title)
        addTab(NSHostingController(rootView: EntriesView(model: model, kind: .linkOpen)),
               id: Self.openLinksTab, title: EntryKind.linkOpen.title)
        addTab(NSHostingController(rootView: ShortcutsEditorView(model: model)),
               id: Self.shortcutsTab, title: "Keyboard Shortcuts")
        tabs.syncTitle()
    }

    /// Adds, updates or removes the Problems page, first, with the number of problems.
    private func syncProblemsTab() {
        let index = tabs.tabViewItems.firstIndex { $0.identifier as? String == Self.problemsTab }
        let count = model.problems.count
        let title = "Problems (\(count))"
        switch (index, count) {
        case (nil, 0): break
        case (let index?, 0): tabs.removeTabViewItem(tabs.tabViewItems[index])
        case (let index?, _): Self.setTitle(title, of: tabs.tabViewItems[index])
        case (nil, _):
            addTab(NSHostingController(rootView: ProblemsView(model: model)), id: Self.problemsTab, title: title, at: 0)
        }
        tabs.syncTitle()
    }

    /// The tab's label and its page's title, which the window shows while the tab is selected.
    private static func setTitle(_ title: String, of item: NSTabViewItem) {
        item.label = title
        item.viewController?.title = title
    }

    private func addTab(_ controller: NSViewController, id: String, title: String, at index: Int? = nil) {
        let item = NSTabViewItem(viewController: controller)
        item.identifier = id
        Self.setTitle(title, of: item)
        item.image = NSImage(systemSymbolName: Self.icons[id] ?? "gearshape", accessibilityDescription: title)
        if let index { tabs.insertTabViewItem(item, at: index) } else { tabs.addTabViewItem(item) }
    }

    func show() {
        model.reload()
        guard let window else { return }
        if !window.isVisible { window.center() }
        FocusPolicy.show(window)
    }

    /// Selects a section's tab, or the Profiles tab with "profiles" (scripts, deep links).
    func select(section: String) {
        if let index = tabs.tabViewItems.firstIndex(where: { $0.identifier as? String == section }) {
            tabs.selectedTabViewItemIndex = index
        }
    }
}

/// Keeps the window title on the selected pane's name, as System Settings panes do.
private final class SettingsTabs: NSTabViewController {
    override func tabView(_ tabView: NSTabView, didSelect item: NSTabViewItem?) {
        super.tabView(tabView, didSelect: item)
        syncTitle()
    }

    /// The window follows the title of its content view controller, this one. With only
    /// `window.title` set, a tab change left the window titled "Untitled" (issue 25), so the
    /// controller and each page carry the tab's name too.
    func syncTitle() {
        let label = tabViewItems.indices.contains(selectedTabViewItemIndex)
            ? tabViewItems[selectedTabViewItemIndex].label : "Settings"
        title = label
        view.window?.title = label
    }
}
