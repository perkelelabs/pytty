import AppKit
import Carbon.HIToolbox
import PyTTYCore

// Keyboard input and IME. Flow (as in Ghostty and iTerm2): keyDown runs the event through
// interpretKeyEvents so input methods see it; insertText / setMarkedText report back what
// the IME produced; then one key event per committed string goes to the core, which owns
// shortcuts and all encoding (legacy, modifyOtherKeys, kitty, option-as-alt).

extension NSEvent.ModifierFlags {
    /// `PYTTY_MODS_*` bits, including which side is held (IOLLEvent.h device bits).
    var pyttyMods: UInt16 {
        var m: UInt16 = 0
        if contains(.shift) { m |= UInt16(PYTTY_MODS_SHIFT) }
        if contains(.control) { m |= UInt16(PYTTY_MODS_CTRL) }
        if contains(.option) { m |= UInt16(PYTTY_MODS_ALT) }
        if contains(.command) { m |= UInt16(PYTTY_MODS_SUPER) }
        if contains(.capsLock) { m |= UInt16(PYTTY_MODS_CAPS_LOCK) }
        let raw = rawValue
        if raw & UInt(NX_DEVICERSHIFTKEYMASK) != 0 { m |= UInt16(PYTTY_MODS_SHIFT_RIGHT) }
        if raw & UInt(NX_DEVICERCTLKEYMASK) != 0 { m |= UInt16(PYTTY_MODS_CTRL_RIGHT) }
        if raw & UInt(NX_DEVICERALTKEYMASK) != 0 { m |= UInt16(PYTTY_MODS_ALT_RIGHT) }
        if raw & UInt(NX_DEVICERCMDKEYMASK) != 0 { m |= UInt16(PYTTY_MODS_SUPER_RIGHT) }
        return m
    }
}

enum KeyboardLayout {
    /// Identifier of the active input source; changes when a key switches layouts.
    static var id: String? {
        guard let source = TISCopyCurrentKeyboardInputSource()?.takeRetainedValue(),
              let ptr = TISGetInputSourceProperty(source, kTISPropertyInputSourceID) else { return nil }
        return Unmanaged<CFString>.fromOpaque(ptr).takeUnretainedValue() as String
    }
}

/// Text worth sending: no C0 controls, DEL, or macOS private-use function-key characters
/// (the core encodes those keys from the physical key and modifiers).
private func keyText(_ s: String?) -> String? {
    guard let s, !s.isEmpty else { return nil }
    if s.unicodeScalars.count == 1, let c = s.unicodeScalars.first {
        if c.value < 0x20 || c.value == 0x7F || (0xF700...0xF8FF).contains(c.value) { return nil }
    }
    return s
}

/// The modifier a modifier key toggles, for flagsChanged.
private func modifierBit(keyCode: UInt16) -> UInt16? {
    switch Int(keyCode) {
    case kVK_Shift, kVK_RightShift: UInt16(PYTTY_MODS_SHIFT)
    case kVK_Control, kVK_RightControl: UInt16(PYTTY_MODS_CTRL)
    case kVK_Option, kVK_RightOption: UInt16(PYTTY_MODS_ALT)
    case kVK_Command, kVK_RightCommand: UInt16(PYTTY_MODS_SUPER)
    case kVK_CapsLock: UInt16(PYTTY_MODS_CAPS_LOCK)
    default: nil
    }
}

extension TerminalView {
    override func keyDown(with event: NSEvent) {
        // The note of Insert Path closes; Escape, Return and Space in its pane only close it.
        if AppDelegate.shared.windows.insertPath?.keyInPane(pane, event) == true, !hasMarkedText() { return }
        let action = event.isARepeat ? PY_TTY_KEY_ACTION_REPEAT : PY_TTY_KEY_ACTION_PRESS
        // Shortcuts and key sequences first, so a bound key never reaches the input method
        // (the second key of a sequence, a held one, the keys of navigation mode). It keeps
        // its text: the core gives it to the program where its shortcut cannot run (a space
        // shortcut in the hotkey window).
        var bound = coreEvent(event, action: action)
        if pytty_app_key_is_bound_in(core.handle, pane.raw, &bound) {
            sendKey(event, action: action, text: event.characters)
            return
        }
        let markedBefore = hasMarkedText()
        let layoutBefore = markedBefore ? nil : KeyboardLayout.id

        keyTextAccumulator = []
        defer { keyTextAccumulator = nil }
        interpretKeyEvents([event])

        // A key that switched the input source (e.g. ctrl+space) belongs to the system.
        if !markedBefore, layoutBefore != KeyboardLayout.id { return }

        let composing = hasMarkedText() || markedBefore
        let committed = keyTextAccumulator ?? []

        if markedBefore, !committed.isEmpty {
            // The IME committed its composition with this key (e.g. Return in Japanese
            // input); the key itself must not reach the terminal.
            committed.forEach(sendCommittedText)
            return
        }
        if !committed.isEmpty {
            for text in committed { sendKey(event, action: action, text: text) }
            return
        }
        sendKey(event, action: action, text: event.characters, composing: composing)
    }

    override func keyUp(with event: NSEvent) {
        sendKey(event, action: PY_TTY_KEY_ACTION_RELEASE, text: nil)
    }

    override func flagsChanged(with event: NSEvent) {
        updateHover(commandHeld: event.modifierFlags.contains(.command))
        guard let bit = modifierBit(keyCode: event.keyCode), !hasMarkedText() else { return }
        let mods = event.modifierFlags.pyttyMods
        var e = PyTTYKeyEvent()
        e.action = mods & bit != 0 ? PY_TTY_KEY_ACTION_PRESS : PY_TTY_KEY_ACTION_RELEASE
        e.keycode = event.keyCode
        e.mods = mods
        pytty_app_key(core.handle, pane.raw, &e)
    }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        guard event.type == .keyDown, window?.firstResponder === self else { return false }
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        // A shortcut closes the note of Insert Path, and runs (keyDown has the other keys).
        if !flags.isDisjoint(with: [.command, .control]) { _ = AppDelegate.shared.windows.insertPath?.keyInPane(pane, event) }
        switch event.charactersIgnoringModifiers {
        case "\r" where flags.contains(.control):
            // AppKit would otherwise turn ctrl+return into a context menu shortcut.
            keyDown(with: event)
            return true
        case "/" where flags == .control:
            // ctrl+/ beeps in AppKit; terminals expect it to send ctrl+_.
            keyDown(with: event)
            return true
        default:
            // The menu gets command shortcuts first (its items carry the core's bindings).
            // Whatever it does not claim comes back through keyDown, where the core runs a
            // binding (e.g. a second chord for the same action) or encodes the key.
            return false
        }
    }

    /// Whether `event` is a repeat of a held shortcut that acts once per press (select a
    /// tab, a toggle). The core says which shortcuts those are, and does what holding one
    /// means for this pane (the broadcast shortcut asks for its chooser). The pane's window
    /// asks before the menu bar gets the key (`NSWindow.swallowsHeldShortcut`).
    func isHeldShortcut(_ event: NSEvent) -> Bool {
        guard event.type == .keyDown, event.isARepeat else { return false }
        var e = coreEvent(event, action: PY_TTY_KEY_ACTION_REPEAT)
        return pytty_app_key_held(core.handle, pane.raw, &e)
    }

    /// The key of `event` for the core, without the text it types.
    private func coreEvent(_ event: NSEvent, action: PyTTYKeyAction) -> PyTTYKeyEvent {
        var e = PyTTYKeyEvent()
        e.action = action
        e.keycode = event.keyCode
        e.mods = event.modifierFlags.pyttyMods
        e.unshifted = event.characters(byApplyingModifiers: [])?.unicodeScalars.first?.value ?? 0
        return e
    }

    private func sendKey(_ event: NSEvent, action: PyTTYKeyAction, text: String?, composing: Bool = false) {
        let text = keyText(text)
        var e = coreEvent(event, action: action)
        // Only shift and option can be used up by the layout to produce text.
        if text != nil {
            e.consumed_mods = event.modifierFlags.intersection([.shift, .option]).pyttyMods
        }
        e.composing = composing
        if let text {
            text.withCString { ptr in
                e.text = ptr
                pytty_app_key(core.handle, pane.raw, &e)
            }
        } else {
            pytty_app_key(core.handle, pane.raw, &e)
        }
        if action != PY_TTY_KEY_ACTION_RELEASE {
            updateBlinkTimer()
        }
    }

    /// Text committed outside a plain key (IME commit, dictation, emoji picker): typed
    /// input, never a paste.
    private func sendCommittedText(_ text: String) {
        guard !text.isEmpty else { return }
        var e = PyTTYKeyEvent()
        e.action = PY_TTY_KEY_ACTION_PRESS
        e.keycode = 0xFFFF
        text.withCString { ptr in
            e.text = ptr
            pytty_app_key(core.handle, pane.raw, &e)
        }
        updateBlinkTimer()
    }

    /// Sends the IME composition to the core; the renderer draws it at the cursor
    /// (underlined, over the cells) with the caret where the input method put it.
    func updatePreedit() {
        let text = markedText.string
        guard !text.isEmpty else {
            core.setPreedit(pane, text: nil, caret: 0)
            return
        }
        let caret16 = min(max(markedCaret, 0), (text as NSString).length)
        let index = String.Index(utf16Offset: caret16, in: text)
        core.setPreedit(pane, text: text, caret: text.utf8.distance(from: text.startIndex, to: index))
        updateBlinkTimer()
    }

    /// Swallows AppKit editing commands (moveLeft:, insertNewline:, ...) from
    /// interpretKeyEvents: the key event itself carries the meaning. Prevents the beep.
    override func doCommand(by selector: Selector) {}
}

extension TerminalView: NSTextInputClient {
    func hasMarkedText() -> Bool { markedText.length > 0 }

    func markedRange() -> NSRange {
        markedText.length > 0 ? NSRange(location: 0, length: markedText.length) : NSRange(location: NSNotFound, length: 0)
    }

    func selectedRange() -> NSRange { NSRange(location: NSNotFound, length: 0) }

    func setMarkedText(_ string: Any, selectedRange: NSRange, replacementRange: NSRange) {
        switch string {
        case let s as NSAttributedString: markedText = NSMutableAttributedString(attributedString: s)
        case let s as String: markedText = NSMutableAttributedString(string: s)
        default: return
        }
        markedCaret = selectedRange.location == NSNotFound ? markedText.length : selectedRange.location
        updatePreedit()
    }

    func unmarkText() {
        guard markedText.length > 0 else { return }
        markedText = NSMutableAttributedString()
        updatePreedit()
    }

    func validAttributesForMarkedText() -> [NSAttributedString.Key] { [] }

    func attributedSubstring(forProposedRange range: NSRange, actualRange: NSRangePointer?) -> NSAttributedString? {
        guard range.length > 0, let text = core.selectionText(pane) else { return nil }
        return NSAttributedString(string: text)
    }

    func characterIndex(for point: NSPoint) -> Int { NSNotFound }

    func firstRect(forCharacterRange range: NSRange, actualRange: NSRangePointer?) -> NSRect {
        guard let m = metrics else { return window?.convertToScreen(convert(bounds, to: nil)) ?? .zero }
        let s = scale
        var rect = NSRect(x: Double(m.cursor_x) / s, y: Double(m.cursor_y) / s,
                          width: Double(m.cursor_width) / s, height: Double(m.cell_height) / s)
        if range.length == 0 { rect.size.width = 0 }
        let inWindow = convert(rect, to: nil)
        return window?.convertToScreen(inWindow) ?? inWindow
    }

    func insertText(_ string: Any, replacementRange: NSRange) {
        let text: String
        switch string {
        case let s as NSAttributedString: text = s.string
        case let s as String: text = s
        default: return
        }
        unmarkText()
        if keyTextAccumulator != nil {
            keyTextAccumulator?.append(text)
        } else {
            sendCommittedText(text)
        }
    }
}
