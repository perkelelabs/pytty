import AppKit

/// The menu bar, built in code. Actions travel the responder chain:
/// TerminalView (copy, paste, font size) -> TerminalWindowController (splits, panes)
/// -> NSWindow (tabs, full screen) -> NSApplication -> AppDelegate (windows, hotkey, secure input).
/// Shortcuts follow macOS and iTerm2 conventions; they will be driven by the core's
/// keybinding config once it lands.
enum MainMenu {
    static func build() -> NSMenu {
        let main = NSMenu()
        let appName = ProcessInfo.processInfo.processName

        let services = NSMenu(title: "Services")
        NSApp.servicesMenu = services
        main.addItem(submenu(appName, [
            item("About \(appName)", #selector(NSApplication.orderFrontStandardAboutPanel(_:)), ""),
            .separator(),
            item("Settings\u{2026}", #selector(AppDelegate.openSettings(_:)), ","),
            item("Secure Keyboard Entry", #selector(AppDelegate.toggleSecureKeyboardEntry(_:)), ""),
            .separator(),
            submenuItem("Services", services),
            .separator(),
            item("Hide \(appName)", #selector(NSApplication.hide(_:)), "h"),
            item("Hide Others", #selector(NSApplication.hideOtherApplications(_:)), "h", [.command, .option]),
            item("Show All", #selector(NSApplication.unhideAllApplications(_:)), ""),
            .separator(),
            item("Quit \(appName)", #selector(NSApplication.terminate(_:)), "q"),
        ]))

        main.addItem(submenu("Shell", [
            item("New Window", #selector(AppDelegate.newWindow(_:)), "n"),
            item("New Tab", #selector(AppDelegate.newTab(_:)), "t"),
            .separator(),
            item("Split Right", #selector(TerminalWindowController.splitRight(_:)), "d"),
            item("Split Down", #selector(TerminalWindowController.splitDown(_:)), "d", [.command, .shift]),
            item("Split Left", #selector(TerminalWindowController.splitLeft(_:)), ""),
            item("Split Up", #selector(TerminalWindowController.splitUp(_:)), ""),
            .separator(),
            item("Close", #selector(TerminalWindowController.closeFocusedPane(_:)), "w"),
            item("Close Window", #selector(TerminalWindowController.closeWindow(_:)), "w", [.command, .shift]),
        ]))

        let edit = submenu("Edit", [
            item("Undo", Selector(("undo:")), "z"),
            item("Redo", Selector(("redo:")), "z", [.command, .shift]),
            .separator(),
            item("Cut", #selector(NSText.cut(_:)), "x"),
            item("Copy", #selector(TerminalView.copy(_:)), "c"),
            item("Paste", #selector(TerminalView.paste(_:)), "v"),
            item("Select All", #selector(TerminalView.selectAll(_:)), "a"),
            .separator(),
            submenuItem("Find", NSMenu(title: "Find").with([
                item("Find\u{2026}", Selector(("find:")), "f"),
                item("Find Next", Selector(("findNext:")), "g"),
                item("Find Previous", Selector(("findPrevious:")), "g", [.command, .shift]),
                item("Use Selection for Find", Selector(("useSelectionForFind:")), "e"),
            ])),
            .separator(),
            item("Clear Buffer", #selector(TerminalView.clearBuffer(_:)), "k"),
        ])
        main.addItem(edit)

        main.addItem(submenu("View", [
            item("Show Tab Bar", #selector(NSWindow.toggleTabBar(_:)), ""),
            item("Show All Tabs", #selector(NSWindow.toggleTabOverview(_:)), "\\", [.command, .shift]),
            .separator(),
            item("Zoom Pane", #selector(TerminalWindowController.toggleZoomPane(_:)), "\r", [.command, .shift]),
            item("Equalize Panes", #selector(TerminalWindowController.equalizePanes(_:)), ""),
            .separator(),
            item("Make Text Bigger", #selector(TerminalView.increaseFontSize(_:)), "+"),
            item("Make Text Smaller", #selector(TerminalView.decreaseFontSize(_:)), "-"),
            item("Actual Size", #selector(TerminalView.resetFontSize(_:)), "0"),
            .separator(),
            // Globe/fn-F is the system-wide full screen shortcut since macOS 15.
            item("Enter Full Screen", #selector(NSWindow.toggleFullScreen(_:)), "f", .function),
        ]))

        let selectTab = NSMenu(title: "Select Tab")
        for n in 1...9 {
            selectTab.addItem(item("Tab \(n)", #selector(AppDelegate.selectTab(_:)), "\(n)", tag: n))
        }
        let window = submenu("Window", [
            item("Minimize", #selector(NSWindow.performMiniaturize(_:)), "m"),
            item("Zoom", #selector(NSWindow.performZoom(_:)), ""),
            .separator(),
            item("Show Previous Tab", #selector(NSWindow.selectPreviousTab(_:)), "{"),
            item("Show Next Tab", #selector(NSWindow.selectNextTab(_:)), "}"),
            submenuItem("Select Tab", selectTab),
            item("Move Tab to New Window", #selector(NSWindow.moveTabToNewWindow(_:)), ""),
            item("Merge All Windows", #selector(NSWindow.mergeAllWindows(_:)), ""),
            .separator(),
            item("Select Previous Pane", #selector(TerminalWindowController.selectPreviousPane(_:)), "["),
            item("Select Next Pane", #selector(TerminalWindowController.selectNextPane(_:)), "]"),
            item("Select Pane Above", #selector(TerminalWindowController.selectPaneAbove(_:)), arrow(NSUpArrowFunctionKey), [.command, .option]),
            item("Select Pane Below", #selector(TerminalWindowController.selectPaneBelow(_:)), arrow(NSDownArrowFunctionKey), [.command, .option]),
            item("Select Pane Left", #selector(TerminalWindowController.selectPaneLeft(_:)), arrow(NSLeftArrowFunctionKey), [.command, .option]),
            item("Select Pane Right", #selector(TerminalWindowController.selectPaneRight(_:)), arrow(NSRightArrowFunctionKey), [.command, .option]),
            .separator(),
            item("Toggle Hotkey Window", #selector(AppDelegate.toggleHotkeyWindow(_:)), ""),
            .separator(),
            item("Bring All to Front", #selector(NSApplication.arrangeInFront(_:)), ""),
        ])
        main.addItem(window)
        NSApp.windowsMenu = window.submenu

        let help = submenu("Help", [])
        main.addItem(help)
        NSApp.helpMenu = help.submenu
        return main
    }

    private static func arrow(_ key: Int) -> String {
        String(Character(UnicodeScalar(UInt16(key))!))
    }

    private static func item(_ title: String, _ action: Selector?, _ key: String,
                             _ mods: NSEvent.ModifierFlags = .command, tag: Int = 0) -> NSMenuItem {
        let item = NSMenuItem(title: title, action: action, keyEquivalent: key)
        item.keyEquivalentModifierMask = key.isEmpty ? [] : mods
        item.tag = tag
        return item
    }

    private static func submenu(_ title: String, _ items: [NSMenuItem]) -> NSMenuItem {
        submenuItem(title, NSMenu(title: title).with(items))
    }

    private static func submenuItem(_ title: String, _ menu: NSMenu) -> NSMenuItem {
        let item = NSMenuItem(title: title, action: nil, keyEquivalent: "")
        item.submenu = menu
        return item
    }
}

private extension NSMenu {
    func with(_ items: [NSMenuItem]) -> NSMenu {
        items.forEach(addItem)
        return self
    }
}
