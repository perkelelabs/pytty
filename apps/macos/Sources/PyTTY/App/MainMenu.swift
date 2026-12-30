import AppKit
import PyTTYCore

/// The menu bar. Terminal items are the core's actions: titles, shortcuts and enabled /
/// checked state all come from pytty-core (and so from the user's `[keybindings]`); this
/// file only decides where each action sits. They dispatch `performCoreAction:` through the
/// responder chain to the focused TerminalView (or AppDelegate when no terminal is key).
/// Items that are pure macOS (Services, Hide, Minimize, tab bar) stay native.
enum MainMenu {
    /// Builds the menu bar; call `refresh` when the core's bindings change.
    static func build(_ core: Core) -> NSMenu {
        let main = NSMenu()
        let appName = ProcessInfo.processInfo.processName

        let services = NSMenu(title: "Services")
        NSApp.servicesMenu = services
        main.addItem(submenu(appName, [
            item("About \(appName)", #selector(AppDelegate.showAbout(_:))),
            .separator(),
            action("preferences", title: "Settings\u{2026}"),
            action("open_config", title: "Open Config File"),
            action("show_shortcuts"),
            action("show_shortcuts_overlay"),
            action("command_palette"),
            action("reload_config"),
            item("Secure Keyboard Entry", #selector(AppDelegate.toggleSecureKeyboardEntry(_:))),
            action("import_settings", title: "Import from iTerm2\u{2026}"),
            item("Install Command Line Tool\u{2026}", #selector(AppDelegate.installCommandLineTool(_:))),
            .separator(),
            submenuItem("Services", services),
            .separator(),
            item("Hide \(appName)", #selector(NSApplication.hide(_:)), "h"),
            item("Hide Others", #selector(NSApplication.hideOtherApplications(_:)), "h", [.command, .option]),
            item("Show All", #selector(NSApplication.unhideAllApplications(_:))),
            .separator(),
            action("relaunch_to_update"),
            action("quit", title: "Quit \(appName)"),
            action("quit_and_end_programs"),
        ]))

        main.addItem(submenu("Shell", [
            action("new_window"),
            action("new_tab"),
            action("new_tab_at_start"),
            submenuItem("New Window with Profile",
                        ProfileMenu.make("New Window with Profile", core: core, action: "new_window")),
            submenuItem("New Tab with Profile", ProfileMenu.make("New Tab with Profile", core: core, action: "new_tab")),
            .separator(),
            action("split:right"),
            action("split:down"),
            action("split:left"),
            action("split:up"),
            .separator(),
            action("close_pane"),
            action("close_pane_now"),
            action("close_tab"),
            action("close_window"),
            action("undo_close"),
            .separator(),
            action("reset_terminal"),
        ]))

        main.addItem(submenu("Edit", [
            item("Undo", #selector(TerminalView.undo(_:)), "z"),
            item("Redo", Selector(("redo:")), "z", [.command, .shift]),
            .separator(),
            item("Cut", #selector(NSText.cut(_:)), "x"),
            action("copy"),
            action("copy_last_command"),
            action("paste"),
            action("paste_escaped"),
            action("insert_path"),
            action("toggle_composer"),
            action("select_all"),
            action("open_link"),
            .separator(),
            submenuItem("Find", menu("Find", [
                action("find"), action("find_next"), action("find_previous"),
                action("find_globally"),
                item("Use Selection for Find", #selector(TerminalView.useSelectionForFind(_:)), "e"),
            ])),
            .separator(),
            submenuItem("Broadcast Input", menu("Broadcast Input", [
                // Its shortcut held down opens the core's chooser at the pane instead.
                action("broadcast_toggle", title: "On"),
                .separator(),
                action("broadcast_tab", title: "All Panes in Tab"),
                action("broadcast_other_tabs", title: "Also Other Tabs of Window"),
                action("broadcast_pinned", title: "Also Pinned Panes"),
                action("broadcast_window", title: "All Panes in Window"),
                action("broadcast_all", title: "All Panes in All Windows"),
                .separator(),
                action("broadcast_pane", title: "This Pane"),
                action("broadcast_source", title: "Only From This Pane"),
                .separator(),
                action("broadcast_off", title: "Off"),
            ])),
            .separator(),
            action("send_prefix"),
            action("clear_scrollback"),
        ]))

        main.addItem(submenu("View", [
            item("Show Tab Bar", #selector(NSWindow.toggleTabBar(_:))),
            item("Show All Tabs", #selector(NSWindow.toggleTabOverview(_:))),
            action("toggle_sidebar"),
            action("toggle_agents_sort"),
            action("navigate_sidebar"),
            .separator(),
            action("copy_mode"),
            action("toggle_timestamps", title: "Show Timestamps"),
            .separator(),
            action("toggle_zoom"),
            action("zoom_pane_group"),
            action("pin_pane"),
            action("equalize_panes"),
            submenuItem("Resize Pane", menu("Resize Pane", [
                action("resize_pane:left"), action("resize_pane:right"),
                action("resize_pane:up"), action("resize_pane:down"),
            ])),
            .separator(),
            action("increase_font_size"),
            action("decrease_font_size"),
            action("reset_font_size"),
            .separator(),
            submenuItem("Scroll", menu("Scroll", [
                action("scroll_line_up"), action("scroll_line_down"),
                action("scroll_page_up"), action("scroll_page_down"),
                action("scroll_to_top"), action("scroll_to_bottom"),
                .separator(),
                action("scroll_to_prompt:-1"), action("scroll_to_prompt:1"),
            ])),
            .separator(),
            action("toggle_fullscreen"),
        ]))

        let window = submenu("Window", [
            item("Minimize", #selector(NSWindow.performMiniaturize(_:)), "m"),
            item("Zoom", #selector(NSWindow.performZoom(_:))),
            .separator(),
            action("previous_tab"),
            action("next_tab"),
            action("move_tab:-1"),
            action("move_tab:1"),
            action("move_tab_to_first"),
            action("move_tab_to_last"),
            item("Move Tab to New Window", #selector(NSWindow.moveTabToNewWindow(_:))),
            item("Merge All Windows", #selector(NSWindow.mergeAllWindows(_:))),
            submenuItem("Select Tab", menu("Select Tab", (1...9).map { action("select_tab:\($0)") } + [action("select_tab:0")])),
            action("show_activity"),
            action("previous_agent"),
            action("next_agent"),
            action("first_agent"),
            .separator(),
            action("new_space"),
            action("rename_space", title: "Rename Space\u{2026}"),
            action("close_space"),
            action("previous_space"),
            action("next_space"),
            action("previous_machine"),
            action("next_machine"),
            action("move_space:-1"),
            action("move_space:1"),
            submenuItem("Select Space", menu("Select Space", (1...9).map { action("select_space:\($0)") })),
            submenuItem("Move Tab to Space", menu("Move Tab to Space", (1...9).map { action("move_tab_to_space:\($0)") })),
            .separator(),
            action("focus_previous_pane"),
            action("focus_next_pane"),
            action("focus_last_pane"),
            action("focus_pane:up"),
            action("focus_pane:down"),
            action("focus_pane:left"),
            action("focus_pane:right"),
            .separator(),
            item("Toggle Hotkey Window", #selector(AppDelegate.toggleHotkeyWindow(_:))),
            .separator(),
            item("Bring All to Front", #selector(NSApplication.arrangeInFront(_:))),
        ])
        main.addItem(window)
        NSApp.windowsMenu = window.submenu

        let help = submenu("Help", [
            item("Acknowledgements", #selector(AppDelegate.showAcknowledgements(_:))),
        ])
        main.addItem(help)
        NSApp.helpMenu = help.submenu

        refresh(main, core)
        return main
    }

    /// Applies the core's titles and shortcuts to every action item. Native items keep
    /// their shortcuts (Hide is cmd+h, Minimize cmd+m); a core action bound to the same keys
    /// shows none, so a shortcut always means one thing in the menu bar.
    static func refresh(_ menu: NSMenu, _ core: Core) {
        let actions = core.actions()
        let keepsPrograms = core.keepsPrograms
        let updateWaits = core.updateWaits
        let appName = ProcessInfo.processInfo.processName
        func allItems(_ menu: NSMenu) -> [NSMenuItem] {
            menu.items.flatMap { [$0] + ($0.submenu.map(allItems) ?? []) }
        }
        let items = allItems(menu)
        let native = Set(items.filter { $0.representedObject == nil && !$0.keyEquivalent.isEmpty }
            .map { "\($0.keyEquivalentModifierMask.rawValue):\($0.keyEquivalent)" })
        for item in items {
            guard let id = item.representedObject as? String else { continue }
            // Actions this core does not have yet stay out of the menu.
            let hidden = actions[id] == nil
                || (id == "quit_and_end_programs" && !keepsPrograms)
                || (id == "relaunch_to_update" && !updateWaits)
            item.isHidden = hidden
            guard !hidden, let info = actions[id] else {
                item.keyEquivalent = ""
                item.keyEquivalentModifierMask = []
                continue
            }
            if id == "quit" {
                item.title = keepsPrograms ? "Quit \(appName) (Keep Programs)" : "Quit \(appName)"
            } else if !(item.keepsTitle) {
                item.title = info.title
            }
            let (key, mods) = keyEquivalent(info)
            let taken = native.contains("\(mods.rawValue):\(key)")
            item.keyEquivalent = taken ? "" : key
            item.keyEquivalentModifierMask = taken ? [] : mods
        }
    }

    /// A core shortcut as an NSMenuItem key equivalent.
    private static func keyEquivalent(_ info: CoreActionInfo) -> (String, NSEvent.ModifierFlags) {
        guard let key = info.key else { return ("", []) }
        var mods: NSEvent.ModifierFlags = []
        if info.mods & UInt16(PYTTY_MODS_SHIFT) != 0 { mods.insert(.shift) }
        if info.mods & UInt16(PYTTY_MODS_CTRL) != 0 { mods.insert(.control) }
        if info.mods & UInt16(PYTTY_MODS_ALT) != 0 { mods.insert(.option) }
        if info.mods & UInt16(PYTTY_MODS_SUPER) != 0 { mods.insert(.command) }
        func function(_ k: Int) -> String { String(Character(UnicodeScalar(UInt16(k))!)) }
        let named: [String: String] = [
            "Enter": "\r", "Tab": "\t", "Escape": "\u{1b}", "Backspace": "\u{8}", "Space": " ",
            "Delete": function(NSDeleteFunctionKey), "Insert": function(NSInsertFunctionKey),
            "Home": function(NSHomeFunctionKey), "End": function(NSEndFunctionKey),
            "PageUp": function(NSPageUpFunctionKey), "PageDown": function(NSPageDownFunctionKey),
            "ArrowLeft": function(NSLeftArrowFunctionKey), "ArrowRight": function(NSRightArrowFunctionKey),
            "ArrowUp": function(NSUpArrowFunctionKey), "ArrowDown": function(NSDownArrowFunctionKey),
        ]
        if let k = named[key] { return (k, mods) }
        if key.hasPrefix("F"), let n = Int(key.dropFirst()), (1...24).contains(n) {
            return (function(NSF1FunctionKey + n - 1), mods)
        }
        return (key.count == 1 ? key : "", mods)
    }

    // MARK: Builders

    private static func action(_ id: String, title: String? = nil) -> NSMenuItem {
        let item = NSMenuItem(title: title ?? id, action: #selector(TerminalView.performCoreAction(_:)), keyEquivalent: "")
        item.representedObject = id
        item.keepsTitle = title != nil
        // Show the shortcut exactly as configured; the core matches keys itself (typed
        // character, then physical key), so AppKit must not remap it per layout.
        item.allowsAutomaticKeyEquivalentLocalization = false
        return item
    }

    private static func item(_ title: String, _ action: Selector?, _ key: String = "",
                             _ mods: NSEvent.ModifierFlags = .command) -> NSMenuItem {
        let item = NSMenuItem(title: title, action: action, keyEquivalent: key)
        item.keyEquivalentModifierMask = key.isEmpty ? [] : mods
        return item
    }

    private static func menu(_ title: String, _ items: [NSMenuItem]) -> NSMenu {
        let menu = NSMenu(title: title)
        items.forEach(menu.addItem)
        return menu
    }

    private static func submenu(_ title: String, _ items: [NSMenuItem]) -> NSMenuItem {
        submenuItem(title, menu(title, items))
    }

    private static func submenuItem(_ title: String, _ menu: NSMenu) -> NSMenuItem {
        let item = NSMenuItem(title: title, action: nil, keyEquivalent: "")
        item.submenu = menu
        return item
    }
}

private extension NSMenuItem {
    /// Set on items whose title is macOS-specific ("Settings…", "Quit PyTTY") rather than
    /// the core's generic one; stored in `tag`.
    var keepsTitle: Bool {
        get { tag == 1 }
        set { tag = newValue ? 1 : 0 }
    }
}
