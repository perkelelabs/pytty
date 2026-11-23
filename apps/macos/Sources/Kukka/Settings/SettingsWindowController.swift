import AppKit
import SwiftUI

/// The Settings window: a native toolbar-style tab per config section, each a SwiftUI form
/// built from the core's schema, and the Profiles page after Terminal.
final class SettingsWindowController: NSWindowController {
    let model: SettingsModel
    private let tabs = SettingsTabs()

    /// The identifier of the Profiles tab, which has no section of the schema.
    private static let profilesTab = "profiles"

    private static let icons: [String: String] = [
        "font": "textformat", "window": "macwindow", "terminal": "terminal", "theme": "circle.lefthalf.filled",
        "colors": "paintpalette", "hotkey": "keyboard", "notifications": "bell", "clipboard": "doc.on.clipboard",
        SettingsWindowController.profilesTab: "person.2",
    ]

    init(model: SettingsModel) {
        self.model = model
        tabs.tabStyle = .toolbar
        let window = NSWindow(contentViewController: tabs)
        window.styleMask = [.titled, .closable, .miniaturizable, .resizable]
        window.toolbarStyle = .preference
        window.isRestorable = false
        super.init(window: window)
        model.showProfiles = { [weak self] in self?.select(section: Self.profilesTab) }
        rebuildTabs()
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
        window?.title = tabs.tabViewItems.first?.label ?? "Settings"
    }

    private func addTab(_ controller: NSViewController, id: String, title: String) {
        let item = NSTabViewItem(viewController: controller)
        item.identifier = id
        item.label = title
        item.image = NSImage(systemSymbolName: Self.icons[id] ?? "gearshape", accessibilityDescription: title)
        tabs.addTabViewItem(item)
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
        view.window?.title = item?.label ?? "Settings"
    }
}
