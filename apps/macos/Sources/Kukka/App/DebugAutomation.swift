#if DEBUG
import AppKit
import KukkaCore

/// Scripted smoke test for debug builds, driven by the KUKKA_DEBUG_SCRIPT environment
/// variable: semicolon-separated steps run in order once the app has launched.
///
///   action:<selector>   send an action through the responder chain, e.g. action:splitRight:
///   type:<text>         synthesize key events for each character into the key window
///   snapshot:<path>     write a PNG of the key window (app captures its own windows,
///                       so no Screen Recording permission is needed)
///   hotkey              toggle the hotkey window
///   menu:<path>         write the menu bar (titles, shortcuts, enabled state) as text
///   ffi-ping            have the core call back from a background thread; logs on arrival
///   quit
///
/// Example: KUKKA_DEBUG_SCRIPT='action:splitRight:;type:hello;snapshot:/tmp/k.png;quit'
enum DebugAutomation {
    private static var pingCallbacks: [MainThreadCallback] = []

    static func runIfRequested() {
        guard let script = ProcessInfo.processInfo.environment["KUKKA_DEBUG_SCRIPT"] else { return }
        let steps = script.split(separator: ";").map(String.init)
        run(steps[...])
    }

    private static func run(_ steps: ArraySlice<String>) {
        guard let step = steps.first else { return }
        // Give layout, the display link and window animations a moment between steps.
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) {
            perform(step)
            run(steps.dropFirst())
        }
    }

    private static func perform(_ step: String) {
        let (verb, arg) = step.firstIndex(of: ":").map {
            (String(step[..<$0]), String(step[step.index(after: $0)...]))
        } ?? (step, "")
        switch verb {
        case "action":
            if !NSApp.sendAction(NSSelectorFromString(arg), to: nil, from: nil) {
                NSLog("kukka debug: no responder for \(arg)")
            }
        case "type":
            type(arg)
        case "snapshot":
            snapshot(to: arg)
        case "menu":
            try? describe(NSApp.mainMenu, depth: 0).write(toFile: arg, atomically: true, encoding: .utf8)
        case "ffi-ping":
            let callback = MainThreadCallback {
                NSLog("kukka debug: ffi callback on main thread=\(Thread.isMainThread), core \(Core.version)")
            }
            pingCallbacks.append(callback)
            kukka_stub_call_from_thread(MainThreadCallback.trampoline, callback.userdata)
        case "hotkey":
            AppDelegate.shared.toggleHotkeyWindow(nil)
        case "quit":
            NSApp.terminate(nil)
        default:
            NSLog("kukka debug: unknown step \(step)")
        }
    }

    /// The key window, or the frontmost one when the app could not activate.
    private static var targetWindow: NSWindow? {
        NSApp.keyWindow ?? NSApp.orderedWindows.first(where: \.isVisible)
    }

    private static func type(_ text: String) {
        guard let window = targetWindow else { return }
        for ch in text {
            let s = String(ch)
            for type in [NSEvent.EventType.keyDown, .keyUp] {
                guard let event = NSEvent.keyEvent(
                    with: type, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                    windowNumber: window.windowNumber, context: nil, characters: s,
                    charactersIgnoringModifiers: s, isARepeat: false, keyCode: 0) else { continue }
                window.sendEvent(event)
            }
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
