import AppKit
import KukkaCore
import KukkaModel

/// "New Window with Profile" and "New Tab with Profile" in the Shell menu: an item per
/// profile of the config, listed again each time the menu opens, then "Manage Profiles…"
/// (alone when there is no profile). The items call the core's `open_with_profile`, as the
/// command palette's profile items do.
final class ProfileMenu: NSMenu, NSMenuDelegate {
    /// The longest profile name that the menu shows in full.
    private static let labelChars = 40

    private let core: Core
    /// The core action of the items: "new_tab" or "new_window".
    private let coreAction: String

    /// The menu, filled and set as its own delegate. (NSMenu's initializers are nonisolated,
    /// so the setup that needs the main actor is here and not in `init`.)
    static func make(_ title: String, core: Core, action: String) -> ProfileMenu {
        let menu = ProfileMenu(title, core: core, action: action)
        menu.delegate = menu
        menu.menuNeedsUpdate(menu)
        return menu
    }

    private nonisolated init(_ title: String, core: Core, action: String) {
        self.core = core
        coreAction = action
        super.init(title: title)
    }

    @available(*, unavailable)
    nonisolated override init(title: String) { fatalError("not supported") }

    @available(*, unavailable)
    nonisolated required init(coder: NSCoder) { fatalError("not supported") }

    func menuNeedsUpdate(_ menu: NSMenu) {
        removeAllItems()
        let names = core.profileNames()
        for name in names {
            let item = NSMenuItem(title: Self.label(name), action: #selector(open(_:)), keyEquivalent: "")
            item.target = self
            // Not a String: MainMenu.refresh reads String objects as core action ids.
            item.representedObject = Profile(name: name)
            addItem(item)
        }
        if !names.isEmpty { addItem(.separator()) }
        let manage = NSMenuItem(title: "Manage Profiles\u{2026}", action: #selector(manage(_:)), keyEquivalent: "")
        manage.target = self
        addItem(manage)
    }

    @objc private func open(_ sender: NSMenuItem) {
        guard let profile = sender.representedObject as? Profile else { return }
        let pane = AppDelegate.shared.windows.keyPane
        if !core.open(coreAction, pane: pane, profile: profile.name) { NSSound.beep() }
    }

    @objc private func manage(_ sender: NSMenuItem) {
        let settings = AppDelegate.shared.settingsWindow
        settings.show()
        settings.select(section: "profiles")
    }

    /// A long name cut short; AppKit shows `&` and `_` as they are.
    private static func label(_ name: String) -> String {
        guard name.count > labelChars else { return name }
        return name.prefix(labelChars - 1).trimmingCharacters(in: .whitespaces) + "\u{2026}"
    }

    private struct Profile {
        let name: String
    }
}

extension Core {
    /// The names of the profiles of the config, sorted.
    func profileNames() -> [String] {
        var names: [String] = []
        withUnsafeMutablePointer(to: &names) { sink in
            kukka_app_profiles(handle, { userdata, profile in
                guard let userdata, let p = profile?.pointee else { return }
                userdata.assumingMemoryBound(to: [String].self).pointee.append(String(cString: p.name))
            }, sink)
        }
        return names
    }

    /// Opens a tab after `pane` ("new_tab") or a window ("new_window") with profile `name`;
    /// no pane opens a window. False for a profile that the config does not have.
    func open(_ action: String, pane: PaneID?, profile name: String) -> Bool {
        kukka_app_open_with_profile(handle, action, pane?.raw ?? 0, name)
    }
}
