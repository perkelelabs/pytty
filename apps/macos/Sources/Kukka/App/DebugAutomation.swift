#if DEBUG
import AppKit
import KukkaCore

/// Scripted smoke test for debug builds, driven by the KUKKA_DEBUG_SCRIPT environment
/// variable: one step per line, run in order once the app has launched.
///
///   core:<id>           perform a core action on the focused pane (core:split:right)
///   action:<selector>   send an action through the responder chain (action:toggleTabBar:)
///   type:<text>         key events for each character, typed literally
///   enter               press Return
///   ime:<text>          set IME marked text (preedit), as an input method would
///   commit:<text>       commit IME text (insertText), ending the composition
///   drag:<x1>,<y1>,<x2>,<y2>  left-drag in the focused pane (view points, top-left)
///   native:<what>       a native tab bar gesture on the focused tab's window: tabout (Move
///                       Tab to New Window), merge (Merge All Windows), tofront (drag the
///                       focused tab to the first position)
///   wheel:<lines>       a mouse wheel event over the focused pane (positive: up / history)
///   clip:<text>         put text on the clipboard
///   pbdump:<path>       write the clipboard's text to a file
///   resize:<w>x<h>      set the key window's content size in points
///   wait:<seconds>      pause (for shell output)
///   snapshot:<path>     PNG of the key window (the app captures its own windows, so no
///                       Screen Recording permission is needed)
///   layout:<path>       append the core's windows and tabs (with native tab bar order)
///   menu:<path>         the menu bar (titles, shortcuts, enabled state) as text
///   hotkey              toggle the hotkey window
///   quit
enum DebugAutomation {
    static func runIfRequested() {
        guard let script = ProcessInfo.processInfo.environment["KUKKA_DEBUG_SCRIPT"] else { return }
        // Leading indentation is ignored; trailing spaces are kept (they may be typed).
        let steps = script.split(separator: "\n").map { String($0.drop(while: \.isWhitespace)) }.filter { !$0.isEmpty }
        // Let the first window and its shell come up.
        run(steps[...], after: 1.0)
    }

    private static func run(_ steps: ArraySlice<String>, after delay: Double) {
        guard let step = steps.first else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + delay) {
            let wait = perform(step)
            run(steps.dropFirst(), after: wait)
        }
    }

    private static var windows: TerminalWindows { AppDelegate.shared.windows }

    /// The focused pane as the core sees it (key window first, else the frontmost core
    /// window), so steps work even when the app was not activated.
    private static var focusedView: TerminalView? {
        let groups = windows.groups.values
        let group = groups.first(where: \.hasKeyWindow)
            ?? NSApp.orderedWindows.lazy.compactMap { w in groups.first { $0.tabWindows.contains(w) } }.first
            ?? groups.first
        return group?.focusedPane.flatMap(windows.view(for:))
    }

    private static var targetWindow: NSWindow? {
        focusedView?.window ?? NSApp.keyWindow ?? NSApp.orderedWindows.first(where: \.isVisible)
    }

    /// Runs one step; returns how long to wait before the next.
    private static func perform(_ step: String) -> Double {
        let (verb, arg) = step.firstIndex(of: ":").map {
            (String(step[..<$0]), String(step[step.index(after: $0)...]))
        } ?? (step, "")
        switch verb {
        case "core":
            guard let view = focusedView else {
                // No terminal: what the menu would do (AppDelegate handles new_window).
                let item = NSMenuItem()
                item.representedObject = arg
                AppDelegate.shared.performCoreAction(item)
                break
            }
            view.core.perform(arg, pane: view.pane)
        case "action":
            if !NSApp.sendAction(NSSelectorFromString(arg), to: nil, from: nil) {
                NSLog("kukka debug: no responder for \(arg)")
            }
        case "type":
            type(arg)
        case "enter":
            type("\n")
        case "ime":
            focusedView?.setMarkedText(arg, selectedRange: NSRange(location: arg.utf16.count, length: 0),
                                       replacementRange: NSRange(location: NSNotFound, length: 0))
        case "commit":
            focusedView?.insertText(arg, replacementRange: NSRange(location: NSNotFound, length: 0))
        case "drag":
            let v = arg.split(separator: ",").compactMap { Double($0) }
            if v.count == 4, let view = focusedView { drag(view, from: NSPoint(x: v[0], y: v[1]), to: NSPoint(x: v[2], y: v[3])) }
        case "wheel":
            guard let view = focusedView, let window = view.window, let lines = Int32(arg),
                  let cg = CGEvent(scrollWheelEvent2Source: nil, units: .line, wheelCount: 1,
                                   wheel1: lines, wheel2: 0, wheel3: 0) else { break }
            cg.location = window.convertPoint(toScreen: view.convert(NSPoint(x: 50, y: 50), to: nil))
            if let event = NSEvent(cgEvent: cg) { view.scrollWheel(with: event) }
        case "native":
            guard let window = targetWindow else { break }
            switch arg {
            case "tabout": window.moveTabToNewWindow(nil)
            case "merge": window.mergeAllWindows(nil)
            case "tofront":
                if let first = window.tabbedWindows?.first, first !== window {
                    window.tabGroup?.removeWindow(window)
                    first.addTabbedWindow(window, ordered: .below)
                }
            default: NSLog("kukka debug: unknown native gesture \(arg)")
            }
        case "clip":
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(arg.replacingOccurrences(of: "\\n", with: "\n"), forType: .string)
        case "pbdump":
            try? (NSPasteboard.general.string(forType: .string) ?? "").write(toFile: arg, atomically: true, encoding: .utf8)
        case "resize":
            let parts = arg.split(separator: "x").compactMap { Double($0) }
            if parts.count == 2 { targetWindow?.setContentSize(NSSize(width: parts[0], height: parts[1])) }
        case "wait":
            return Double(arg) ?? 0.5
        case "snapshot":
            snapshot(to: arg)
        case "layout":
            var out = "---\n"
            for group in windows.groups.values.sorted(by: { $0.id < $1.id }) {
                let titles = group.layout?.tabs.map { tab in
                    tab.root.panes.map { "\($0)" }.joined(separator: "+")
                } ?? []
                let native = group.tabWindows.first?.tabbedWindows?.compactMap(windows.tabID(of:)) ?? []
                out += "window \(group.id): core tabs \(group.layout?.tabs.map(\.id) ?? []) panes \(titles) "
                    + "active \(group.layout?.activeTab ?? -1) native \(native)\n"
            }
            if let handle = FileHandle(forWritingAtPath: arg) {
                handle.seekToEndOfFile()
                handle.write(Data(out.utf8))
                try? handle.close()
            } else {
                try? out.write(toFile: arg, atomically: true, encoding: .utf8)
            }
        case "menu":
            try? describe(NSApp.mainMenu, depth: 0).write(toFile: arg, atomically: true, encoding: .utf8)
        case "hotkey":
            AppDelegate.shared.toggleHotkeyWindow(nil)
        case "quit":
            NSApp.terminate(nil)
        default:
            NSLog("kukka debug: unknown step \(step)")
        }
        return 0.3
    }

    private static func type(_ text: String) {
        guard let window = targetWindow else { return }
        for ch in text {
            let isReturn = ch == "\n"
            let s = isReturn ? "\r" : String(ch)
            for type in [NSEvent.EventType.keyDown, .keyUp] {
                guard let event = NSEvent.keyEvent(
                    with: type, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                    windowNumber: window.windowNumber, context: nil, characters: s,
                    charactersIgnoringModifiers: s, isARepeat: false,
                    keyCode: isReturn ? 0x24 : 0xFFFF) else { continue }
                window.sendEvent(event)
            }
        }
    }

    private static func drag(_ view: TerminalView, from: NSPoint, to: NSPoint) {
        guard let window = view.window else { return }
        let steps = 8
        for i in 0...steps + 1 {
            let t = Double(min(i, steps)) / Double(steps)
            let p = NSPoint(x: from.x + (to.x - from.x) * t, y: from.y + (to.y - from.y) * t)
            let type: NSEvent.EventType = i == 0 ? .leftMouseDown : (i == steps + 1 ? .leftMouseUp : .leftMouseDragged)
            guard let event = NSEvent.mouseEvent(
                with: type, location: view.convert(p, to: nil), modifierFlags: [],
                timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                context: nil, eventNumber: 0, clickCount: 1, pressure: 1) else { continue }
            window.sendEvent(event)
        }
    }

    private static func describe(_ menu: NSMenu?, depth: Int) -> String {
        guard let menu else { return "" }
        menu.update()
        return menu.items.map { item in
            if item.isSeparatorItem { return String(repeating: "  ", count: depth) + "---\n" }
            let key = item.keyEquivalent.isEmpty ? "" : " [\(item.keyEquivalentModifierMask.rawValue >> 16):\(item.keyEquivalent.debugDescription)]"
            let state = (item.isEnabled ? "" : " (disabled)") + (item.state == .on ? " (on)" : "")
            return String(repeating: "  ", count: depth) + item.title + key + state + "\n"
                + describe(item.submenu, depth: depth + 1)
        }.joined()
    }

    private static func snapshot(to path: String) {
        guard let window = targetWindow else { return }
        let id = CGWindowID(window.windowNumber)
        guard let image = CGWindowListCreateImage(.null, .optionIncludingWindow, id, [.boundsIgnoreFraming, .bestResolution])
        else {
            NSLog("kukka debug: snapshot failed")
            return
        }
        let rep = NSBitmapImageRep(cgImage: image)
        try? rep.representation(using: .png, properties: [:])?.write(to: URL(filePath: path))
    }
}
#endif
