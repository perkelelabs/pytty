#if DEBUG || KUKKA_AUTOMATION
import AppKit
import KukkaCore

/// Scripted smoke test for debug builds, driven by the KUKKA_DEBUG_SCRIPT environment
/// variable: one step per line, run in order once the app has launched.
///
///   core:<id>           perform a core action on the focused pane (core:split:right)
///   action:<selector>   send an action through the responder chain (action:toggleTabBar:)
///   type:<text>         key events for each character, typed literally
///   enter               press Return
///   ctrl:<letter>       a control key through the real key path (ctrl:c interrupts)
///   ime:<text>          set IME marked text (preedit), as an input method would
///   commit:<text>       commit IME text (insertText), ending the composition
///   drag:<x1>,<y1>,<x2>,<y2>  left-drag in the focused pane (view points, top-left)
///   hover:<x>,<y>       move the pointer there with Cmd held (link hover, view points)
///   cmdclick:<x>,<y>    Cmd-click there (opens the link; smoke runs log it)
///   native:<what>       a native tab bar gesture on the focused tab's window: tabout (Move
///                       Tab to New Window), merge (Merge All Windows), tofront (drag the
///                       focused tab to the first position)
///   wheel:<lines>       a mouse wheel event over the focused pane (positive: up / history)
///   find:<pattern>      open the focused pane's find bar and search for the pattern
///   findall:<pattern>   Find in All Panes
///   palette:<query>     the command palette with a query (snapshots capture it)
///   findregex:<pattern> the same as a regular expression
///   settings:<section> open the Settings window at a section; snapshots then capture it
///                       (settings:close closes it and snapshots go back to the terminal)
///   window:<title>      snapshots capture the visible window with that title (window: resets)
///   setconfig:<key>=<literal>  edit a config option as the Settings window does
///   clip:<text>         put text on the clipboard
///   pbdump:<path>       write the clipboard's text to a file
///   resize:<w>x<h>      set the key window's content size in points
///   wait:<seconds>      pause (for shell output)
///   snapshot:<path>     PNG of the key window (the app captures its own windows, so no
///                       Screen Recording permission is needed)
///   layout:<path>       append the core's windows and tabs (with native tab bar order)
///   notifications:<path> notifications posted so far (smoke runs log instead of posting)
///   ax:<path>           the focused pane's accessibility attributes (what VoiceOver reads)
///   waitfile:<path>     pause until the file exists (e.g. a shell command finished), 300 s max
///   corefocus           tell the core every window has focus (cursor blink, focus reports)
///                       without making any window key
///   mark:<path>         create the file (lets an outside script time things)
///   mem:<path>          append "<label> footprint_mb resident_mb" (label after a space)
///   latency:<n>:<path> input latency on the focused pane (scripts/latency.sh): n times type
///                       "x" after a random 40-140 ms, wait for the frame showing its echo to
///                       reach the display, erase it with DEL; appends "built_ms shown_ms"
///                       lines (key event to frame built, to frame on screen) to the file
///   stats:<path>        append and reset the render thread's per-tick draw cost
///   menu:<path>         the menu bar (titles, shortcuts, enabled state) as text
///   import:iterm2       the Import from iTerm2 window (snapshots capture it; reads
///                       KUKKA_ITERM2_DIR, which smoke.sh sets to the test fixture)
///   import:offer        the first-launch offer as a sheet on the terminal window
///   import:details      open "Show details" (import:skipped: the Not Imported table)
///   import:apply        click Import (writes into KUKKA_CONFIG)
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

    private static func run(_ steps: ArraySlice<String>, after delay: Double, deadline: Date? = nil) {
        guard let step = steps.first else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + delay) {
            if step.hasPrefix("latency:") {
                // Runs on its own timers; the script continues when it is done.
                let parts = step.dropFirst("latency:".count).split(separator: ":", maxSplits: 1)
                guard parts.count == 2, let count = Int(parts[0]), let view = focusedView else {
                    NSLog("kukka debug: bad step \(step)")
                    run(steps.dropFirst(), after: 0)
                    return
                }
                measureLatency(view, remaining: count, path: String(parts[1])) { run(steps.dropFirst(), after: 0) }
                return
            }
            if step.hasPrefix("waitfile:") {
                // Re-check every 50 ms without advancing until the file exists.
                let path = String(step.dropFirst("waitfile:".count))
                let limit = deadline ?? Date().addingTimeInterval(300)
                if !FileManager.default.fileExists(atPath: path), Date() < limit {
                    run(steps, after: 0.05, deadline: limit)
                } else {
                    run(steps.dropFirst(), after: 0)
                }
                return
            }
            run(steps.dropFirst(), after: perform(step))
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
        case "ctrl":
            ctrl(arg)
        case "ime":
            focusedView?.setMarkedText(arg, selectedRange: NSRange(location: arg.utf16.count, length: 0),
                                       replacementRange: NSRange(location: NSNotFound, length: 0))
        case "commit":
            focusedView?.insertText(arg, replacementRange: NSRange(location: NSNotFound, length: 0))
        case "drag":
            let v = arg.split(separator: ",").compactMap { Double($0) }
            if v.count == 4, let view = focusedView { drag(view, from: NSPoint(x: v[0], y: v[1]), to: NSPoint(x: v[2], y: v[3])) }
        case "hover":
            let v = arg.split(separator: ",").compactMap { Double($0) }
            guard v.count == 2, let view = focusedView else { break }
            let p = view.pixelPosition(of: NSPoint(x: v[0], y: v[1]))
            view.lastPointer = p
            view.updateHover(commandHeld: true)
            let link = AppDelegate.shared.core.setHover(view.pane, at: p, held: true)
            windows.attention.smokeLog.append("hover \(p) link \(link) pointer \(view.pointerShape() == .pointingHand ? "hand" : "other")")
        case "cmdclick":
            let v = arg.split(separator: ",").compactMap { Double($0) }
            guard v.count == 2, let view = focusedView, let window = view.window else { break }
            for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
                guard let event = NSEvent.mouseEvent(
                    with: type, location: view.convert(NSPoint(x: v[0], y: v[1]), to: nil), modifierFlags: .command,
                    timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                    context: nil, eventNumber: 0, clickCount: 1, pressure: 1) else { continue }
                window.sendEvent(event)
            }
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
        case "palette":
            let palette = AppDelegate.shared.palette
            palette.show(over: targetWindow)
            palette.model.query = arg
            palette.model.items = AppDelegate.shared.core.paletteItems(arg)
            snapshotOverride = palette.window
        case "findall":
            let find = windows.globalFind
            find.show()
            find.model.pattern = arg
            find.search()
        case "find", "findregex":
            guard let view = focusedView else { break }
            view.showFindBar()
            view.findBar?.setOptions(regex: verb == "findregex", caseSensitive: false)
            view.findBar?.pattern = arg
        case "settings":
            let settings = AppDelegate.shared.settingsWindow
            if arg == "close" {
                settings.window?.close()
                snapshotOverride = nil
            } else {
                settings.show()
                settings.select(section: arg)
                snapshotOverride = settings.window
            }
        case "window":
            snapshotOverride = arg.isEmpty ? nil : NSApp.windows.first { $0.isVisible && $0.title == arg }
        case "setconfig":
            guard let eq = arg.firstIndex(of: "=") else { break }
            AppDelegate.shared.settingsWindow.model.set(String(arg[..<eq]), String(arg[arg.index(after: eq)...]))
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
        case "notifications":
            try? windows.attention.smokeLog.joined(separator: "\n").write(toFile: arg, atomically: true, encoding: .utf8)
        case "ax":
            guard let view = focusedView else { break }
            let selected = view.accessibilitySelectedTextRange()
            let line = view.accessibilityInsertionPointLineNumber()
            let out = """
                role: \(view.accessibilityRole()?.rawValue ?? "-") / \(view.accessibilityRoleDescription() ?? "-")
                characters: \(view.accessibilityNumberOfCharacters())
                selected range: \(selected) text: \((view.accessibilitySelectedText() ?? "").debugDescription)
                insertion line: \(line) range: \(view.accessibilityRange(forLine: line))
                line 0: \((view.accessibilityString(for: view.accessibilityRange(forLine: 0)) ?? "").debugDescription)
                frame of selection: \(view.accessibilityFrame(for: selected))
                value:
                \(view.accessibilityValue() as? String ?? "")
                """
            try? out.write(toFile: arg, atomically: true, encoding: .utf8)
        case "corefocus":
            for group in windows.groups.values { group.core.setWindowFocused(group.id, true) }
        case "mark":
            FileManager.default.createFile(atPath: arg, contents: nil)
        case "mem":
            let (path, label) = arg.firstIndex(of: " ").map { (String(arg[..<$0]), String(arg[arg.index(after: $0)...])) } ?? (arg, "")
            append(memoryLine(label), to: path)
        case "stats":
            append(RenderStats.shared.takeSummary(), to: arg)
        case "problem":
            let banners = windows.tabs.values.compactMap { $0.window?.contentView?.subviews.contains { $0 is ConfigBanner } }
            try? "problem: \(windows.configProblem ?? "nil")\nbanners: \(banners)\n".write(toFile: arg, atomically: true, encoding: .utf8)
        case "menu":
            try? describe(NSApp.mainMenu, depth: 0).write(toFile: arg, atomically: true, encoding: .utf8)
        case "import":
            let controller = AppDelegate.shared.iTerm2Import
            switch arg {
            case "apply": controller.importNow()
            case "offer": if let window = targetWindow { controller.offer(on: window) }
            case "details": controller.disclosure.expanded = true
            case "skipped": controller.disclosure.tab = 1
            default: controller.show()
            }
            snapshotOverride = controller.window
        case "hotkey":
            AppDelegate.shared.toggleHotkeyWindow(nil)
        case "quit":
            // AppKit refuses to terminate while a sheet is open.
            for window in NSApp.windows { if let sheet = window.attachedSheet { window.endSheet(sheet) } }
            NSApp.terminate(nil)
        default:
            NSLog("kukka debug: unknown step \(step)")
        }
        return 0.3
    }

    private static func append(_ line: String, to path: String) {
        let data = Data((line + "\n").utf8)
        if let handle = FileHandle(forWritingAtPath: path) {
            handle.seekToEndOfFile()
            handle.write(data)
            try? handle.close()
        } else {
            FileManager.default.createFile(atPath: path, contents: data)
        }
    }

    /// Physical footprint (what Activity Monitor shows as Memory) and resident size.
    private static func memoryLine(_ label: String) -> String {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<natural_t>.size)
        let kr = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
            }
        }
        guard kr == KERN_SUCCESS else { return "\(label) unavailable" }
        let mb = { (b: UInt64) in String(format: "%.1f", Double(b) / 1_048_576) }
        return "\(label) footprint_mb \(mb(info.phys_footprint)) resident_mb \(mb(info.resident_size))"
    }

    private static func type(_ text: String) {
        guard let window = targetWindow else { return }
        for ch in text {
            let isReturn = ch == "\n"
            let s = isReturn ? "\r" : String(ch)
            // Return and Delete (DEL) as their keys; anything else as text.
            let keyCode: UInt16 = isReturn ? 0x24 : ch == "\u{7f}" ? 0x33 : 0xFFFF
            for type in [NSEvent.EventType.keyDown, .keyUp] {
                guard let event = NSEvent.keyEvent(
                    with: type, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                    windowNumber: window.windowNumber, context: nil, characters: s,
                    charactersIgnoringModifiers: s, isARepeat: false,
                    keyCode: keyCode) else { continue }
                window.sendEvent(event)
            }
        }
    }

    /// One latency sample per call: after a random pause (so samples do not lock to vsync)
    /// types "x" with the probe armed just before the key event, then erases it.
    private static func measureLatency(_ view: TerminalView, remaining: Int, path: String, done: @escaping () -> Void) {
        guard remaining > 0, let surface = view.surface else {
            if let surface = view.surface, let raw = kukka_surface_debug_latency_take(surface) {
                append(String(cString: raw).trimmingCharacters(in: .newlines), to: path)
                kukka_string_free(raw)
            }
            return done()
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(Int.random(in: 40...140))) {
            kukka_surface_debug_latency_arm(surface, UInt32(("x" as Unicode.Scalar).value), clock_gettime_nsec_np(CLOCK_UPTIME_RAW))
            type("x")
            DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(150)) {
                type("\u{7f}")
                measureLatency(view, remaining: remaining - 1, path: path, done: done)
            }
        }
    }

    /// Control plus a letter, with the letter's US-layout keycode as a keyboard sends it.
    private static func ctrl(_ letter: String) {
        let codes: [Character: UInt16] = ["a": 0, "s": 1, "d": 2, "f": 3, "h": 4, "g": 5, "z": 6, "x": 7, "c": 8,
                                          "v": 9, "b": 11, "q": 12, "w": 13, "e": 14, "r": 15, "y": 16, "t": 17,
                                          "o": 31, "u": 32, "i": 34, "p": 35, "l": 37, "j": 38, "k": 40, "n": 45, "m": 46]
        guard let window = targetWindow, let ch = letter.lowercased().first, let code = codes[ch],
              let ascii = ch.asciiValue else { return }
        let control = String(UnicodeScalar(ascii - 96))
        for type in [NSEvent.EventType.keyDown, .keyUp] {
            guard let event = NSEvent.keyEvent(
                with: type, location: .zero, modifierFlags: .control, timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: window.windowNumber, context: nil, characters: control,
                charactersIgnoringModifiers: String(ch), isARepeat: false, keyCode: code) else { continue }
            window.sendEvent(event)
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
            // No window is key in smoke runs: validate terminal items against the focused
            // pane, as AppKit would with its window key.
            let enabled = item.action == #selector(TerminalView.performCoreAction(_:))
                ? focusedView?.validateMenuItem(item) ?? false : item.isEnabled
            let state = (enabled ? "" : " (disabled)") + (item.state == .on ? " (on)" : "")
                + (item.isHidden ? " (hidden)" : "")
            return String(repeating: "  ", count: depth) + item.title + key + state + "\n"
                + describe(item.submenu, depth: depth + 1)
        }.joined()
    }

    /// A window snapshots capture instead of the terminal (the Settings window).
    private static var snapshotOverride: NSWindow?

    private static func snapshot(to path: String) {
        guard let window = snapshotOverride ?? targetWindow else { return }
        if ProcessInfo.processInfo.environment["KUKKA_TRACE_EVENTS"] != nil { NSLog("kukka debug: snapshot \(path)") }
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
