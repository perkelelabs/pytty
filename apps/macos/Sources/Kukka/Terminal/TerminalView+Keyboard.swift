import AppKit
import Carbon.HIToolbox
import KukkaModel

// Keyboard input and IME. Flow (same as Ghostty and iTerm2): keyDown runs the event through
// interpretKeyEvents so input methods see it; insertText / setMarkedText report back what the
// IME produced; then one neutral KeyEvent per committed string goes to the surface, which owns
// all encoding (legacy, modifyOtherKeys, kitty) and keybinding decisions.

extension Modifiers {
    init(_ flags: NSEvent.ModifierFlags) {
        var m: Modifiers = []
        if flags.contains(.shift) { m.insert(.shift) }
        if flags.contains(.control) { m.insert(.ctrl) }
        if flags.contains(.option) { m.insert(.alt) }
        if flags.contains(.command) { m.insert(.super) }
        if flags.contains(.capsLock) { m.insert(.capsLock) }
        // Device-dependent bits from IOLLEvent.h tell which side is held.
        let raw = flags.rawValue
        if raw & UInt(NX_DEVICERSHIFTKEYMASK) != 0 { m.insert(.rightShift) }
        if raw & UInt(NX_DEVICERCTLKEYMASK) != 0 { m.insert(.rightCtrl) }
        if raw & UInt(NX_DEVICERALTKEYMASK) != 0 { m.insert(.rightAlt) }
        if raw & UInt(NX_DEVICERCMDKEYMASK) != 0 { m.insert(.rightSuper) }
        self = m
    }

    var eventFlags: NSEvent.ModifierFlags {
        var f: NSEvent.ModifierFlags = []
        if contains(.shift) { f.insert(.shift) }
        if contains(.ctrl) { f.insert(.control) }
        if contains(.alt) { f.insert(.option) }
        if contains(.super) { f.insert(.command) }
        if contains(.capsLock) { f.insert(.capsLock) }
        return f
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

extension TerminalView {
    override func keyDown(with event: NSEvent) {
        // Let the surface decide option-as-alt: when it strips .alt we ask AppKit for the
        // characters without option so the core can encode ESC-prefixed meta keys.
        let mods = Modifiers(event.modifierFlags)
        let wanted = surface.translationMods(mods).eventFlags
        var translationFlags = event.modifierFlags
        for flag: NSEvent.ModifierFlags in [.shift, .control, .option, .command] {
            if wanted.contains(flag) { translationFlags.insert(flag) } else { translationFlags.remove(flag) }
        }
        // Reuse the original event when nothing changed: Korean IMEs rely on its identity.
        let translationEvent = translationFlags == event.modifierFlags ? event : NSEvent.keyEvent(
            with: event.type,
            location: event.locationInWindow,
            modifierFlags: translationFlags,
            timestamp: event.timestamp,
            windowNumber: event.windowNumber,
            context: nil,
            characters: event.characters(byApplyingModifiers: translationFlags) ?? "",
            charactersIgnoringModifiers: event.charactersIgnoringModifiers ?? "",
            isARepeat: event.isARepeat,
            keyCode: event.keyCode) ?? event

        let action: KeyEvent.Action = event.isARepeat ? .repeat : .press
        let markedBefore = hasMarkedText()
        let layoutBefore = markedBefore ? nil : KeyboardLayout.id

        keyTextAccumulator = []
        defer { keyTextAccumulator = nil }
        interpretKeyEvents([translationEvent])

        // A key that switched the input source (e.g. ctrl+space) belongs to the system.
        if !markedBefore, layoutBefore != KeyboardLayout.id { return }

        syncPreedit()
        let composing = hasMarkedText() || markedBefore
        let committed = keyTextAccumulator ?? []

        if markedBefore, !committed.isEmpty {
            // The IME committed its composition with this key (e.g. Return in Japanese
            // input); the key itself must not reach the terminal.
            committed.forEach(surface.commitText)
            return
        }
        if !committed.isEmpty {
            for text in committed {
                surface.key(keyEvent(event, action: action, translationFlags: translationFlags, text: text))
            }
            return
        }
        surface.key(keyEvent(event, action: action, translationFlags: translationFlags,
                             text: translationEvent.characters, composing: composing))
    }

    override func keyUp(with event: NSEvent) {
        surface.key(keyEvent(event, action: .release, translationFlags: event.modifierFlags, text: nil))
    }

    override func flagsChanged(with event: NSEvent) {
        let key = Key(macKeyCode: event.keyCode)
        guard let modifier = key.modifier, !hasMarkedText() else { return }
        let held = Modifiers(event.modifierFlags)
        let action: KeyEvent.Action = held.isSuperset(of: modifier) ? .press : .release
        surface.key(KeyEvent(action: action, key: key, mods: held))
    }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        guard event.type == .keyDown, isFocused else { return false }
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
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
            // Command shortcuts go to the menu first. Anything the menu does not claim comes
            // back through keyDown, where the surface encodes it or applies a keybinding.
            return false
        }
    }

    private func keyEvent(_ event: NSEvent, action: KeyEvent.Action, translationFlags: NSEvent.ModifierFlags,
                          text: String?, composing: Bool = false) -> KeyEvent {
        let text = KeyEvent.filteredText(text)
        // Only shift and option can be consumed by the layout to produce text.
        let consumed = text == nil ? [] : Modifiers(translationFlags).intersection([.shift, .alt])
        let unshifted = event.characters(byApplyingModifiers: [])?.unicodeScalars.first?.value ?? 0
        return KeyEvent(
            action: action,
            key: Key(macKeyCode: event.keyCode),
            mods: Modifiers(event.modifierFlags),
            consumedMods: consumed,
            text: text,
            unshiftedCodepoint: unshifted,
            composing: composing)
    }

    private func syncPreedit() {
        surface.setPreedit(markedText.length > 0 ? markedText.string : nil)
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
        // Outside keyDown (e.g. layout switched mid-composition) update immediately.
        if keyTextAccumulator == nil { syncPreedit() }
    }

    func unmarkText() {
        guard markedText.length > 0 else { return }
        markedText = NSMutableAttributedString()
        syncPreedit()
    }

    func validAttributesForMarkedText() -> [NSAttributedString.Key] { [] }

    func attributedSubstring(forProposedRange range: NSRange, actualRange: NSRangePointer?) -> NSAttributedString? {
        guard range.length > 0, let text = surface.selectionText() else { return nil }
        return NSAttributedString(string: text)
    }

    func characterIndex(for point: NSPoint) -> Int { NSNotFound }

    func firstRect(forCharacterRange range: NSRange, actualRange: NSRangePointer?) -> NSRect {
        var rect = surface.imeCursorRect()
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
        } else if !text.isEmpty {
            // Dictation, emoji picker, Services "insert": typed input, never a paste.
            surface.commitText(text)
        }
    }
}
