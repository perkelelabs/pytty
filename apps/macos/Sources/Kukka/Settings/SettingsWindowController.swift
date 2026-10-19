import AppKit
import SwiftUI

/// The Settings window: a native toolbar-style tab per config section, each a SwiftUI form
/// built from the core's schema.
final class SettingsWindowController: NSWindowController {
    let model: SettingsModel
    private let tabs = SettingsTabs()

    private static let icons: [String: String] = [
        "font": "textformat", "window": "macwindow", "terminal": "terminal", "theme": "circle.lefthalf.filled",
        "colors": "paintpalette", "hotkey": "keyboard", "notifications": "bell", "clipboard": "doc.on.clipboard",
    ]

    init(model: SettingsModel) {
        self.model = model
        tabs.tabStyle = .toolbar
        let window = NSWindow(contentViewController: tabs)
        window.styleMask = [.titled, .closable, .miniaturizable, .resizable]
        window.toolbarStyle = .preference
        window.isRestorable = false
        super.init(window: window)
        rebuildTabs()
        window.setContentSize(NSSize(width: 600, height: 520))
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    /// One tab per section, in schema order.
    private func rebuildTabs() {
        for section in model.sections {
            let item = NSTabViewItem(viewController: NSHostingController(
                rootView: SettingsSectionView(model: model, sectionID: section.id)))
            item.label = section.title
            item.image = NSImage(systemSymbolName: Self.icons[section.id] ?? "gearshape", accessibilityDescription: section.title)
            tabs.addTabViewItem(item)
        }
        window?.title = tabs.tabViewItems.first?.label ?? "Settings"
    }

    func show() {
        model.reload()
        guard let window else { return }
        if !window.isVisible { window.center() }
        FocusPolicy.show(window)
    }

    /// Selects a section's tab (scripts, deep links).
    func select(section: String) {
        if let index = model.sections.firstIndex(where: { $0.id == section }) {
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
