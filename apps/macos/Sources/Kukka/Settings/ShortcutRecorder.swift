import AppKit
import Carbon.HIToolbox
import SwiftUI

/// A shortcut field: click, press the keys, and it reports the shortcut in the config's
/// syntax (`ctrl+grave`, `cmd+shift+t`). Escape cancels, Delete clears.
struct ShortcutRecorder: NSViewRepresentable {
    var shortcut: String
    var placeholder = "None"
    var onChange: (String) -> Void

    func makeNSView(context: Context) -> RecorderButton {
        let button = RecorderButton()
        button.onChange = onChange
        return button
    }

    func updateNSView(_ button: RecorderButton, context: Context) {
        button.onChange = onChange
        button.placeholder = placeholder
        button.shortcut = shortcut
    }

    final class RecorderButton: NSButton {
        var onChange: ((String) -> Void)?
        var shortcut = "" { didSet { updateTitle() } }
        /// The title while there is no shortcut.
        var placeholder = "None" { didSet { updateTitle() } }
        private var monitor: Any?

        init() {
            super.init(frame: .zero)
            bezelStyle = .push
            target = self
            action = #selector(startRecording)
            updateTitle()
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) { fatalError("not supported") }

        private var recording: Bool { monitor != nil }

        private func updateTitle() {
            title = recording ? "Type Shortcut…" : (shortcut.isEmpty ? placeholder : Self.display(shortcut))
        }

        @objc private func startRecording() {
            guard monitor == nil else { return }
            monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
                // Local monitors run on the main thread; the event never leaves it.
                nonisolated(unsafe) let event = event
                let handled = MainActor.assumeIsolated { () -> Bool in
                    guard let self else { return false }
                    self.record(event)
                    return true
                }
                return handled ? nil : event
            }
            updateTitle()
        }

        private func stop() {
            if let monitor { NSEvent.removeMonitor(monitor) }
            monitor = nil
            updateTitle()
        }

        private func record(_ event: NSEvent) {
            let mods = event.modifierFlags.intersection([.control, .option, .shift, .command])
            switch Int(event.keyCode) {
            case kVK_Escape where mods.isEmpty:
                stop()
                return
            case kVK_Delete where mods.isEmpty, kVK_ForwardDelete where mods.isEmpty:
                stop()
                onChange?("")
                return
            default:
                break
            }
            guard let key = Self.keyName(event) else { return }
            var parts: [String] = []
            if mods.contains(.control) { parts.append("ctrl") }
            if mods.contains(.option) { parts.append("alt") }
            if mods.contains(.shift) { parts.append("shift") }
            if mods.contains(.command) { parts.append("cmd") }
            parts.append(key)
            stop()
            onChange?(parts.joined(separator: "+"))
        }

        /// The key in the config syntax: named keys by name, others as typed without Shift.
        private static func keyName(_ event: NSEvent) -> String? {
            let named: [Int: String] = [
                kVK_Return: "enter", kVK_Tab: "tab", kVK_Space: "space", kVK_Delete: "backspace",
                kVK_ForwardDelete: "delete", kVK_Escape: "escape", kVK_Home: "home", kVK_End: "end",
                kVK_PageUp: "page_up", kVK_PageDown: "page_down", kVK_UpArrow: "up", kVK_DownArrow: "down",
                kVK_LeftArrow: "left", kVK_RightArrow: "right", kVK_ANSI_Grave: "grave",
                kVK_F1: "f1", kVK_F2: "f2", kVK_F3: "f3", kVK_F4: "f4", kVK_F5: "f5", kVK_F6: "f6",
                kVK_F7: "f7", kVK_F8: "f8", kVK_F9: "f9", kVK_F10: "f10", kVK_F11: "f11", kVK_F12: "f12",
            ]
            if let name = named[Int(event.keyCode)] { return name }
            guard let c = event.charactersIgnoringModifiers?.lowercased(), c.count == 1 else { return nil }
            let words: [String: String] = ["+": "plus", "-": "minus", "=": "equal", ",": "comma", ".": "period",
                                           "/": "slash", "\\": "backslash", "[": "bracket_left", "]": "bracket_right"]
            return words[c] ?? c
        }

        /// `ctrl+shift+t` as macOS writes it: ⌃⇧T.
        static func display(_ shortcut: String) -> String {
            let symbols: [String: String] = ["ctrl": "\u{2303}", "alt": "\u{2325}", "shift": "\u{21e7}", "cmd": "\u{2318}",
                                       "super": "\u{2318}"]
            let parts = shortcut.split(separator: "+").map(String.init)
            guard let key = parts.last else { return shortcut }
            let mods = parts.dropLast().map { symbols[$0] ?? $0 }.joined()
            let keys: [String: String] = ["grave": "`", "space": "Space", "enter": "\u{21a9}", "tab": "\u{21e5}",
                                          "escape": "\u{238b}", "up": "\u{2191}", "down": "\u{2193}",
                                          "left": "\u{2190}", "right": "\u{2192}"]
            return mods + (keys[key] ?? key.uppercased())
        }
    }
}
