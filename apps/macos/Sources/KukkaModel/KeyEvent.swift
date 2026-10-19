/// Platform-neutral keyboard event, the shape the core's key encoder consumes.
///
/// `key` is the physical key (W3C UI Events `code`), independent of keyboard layout;
/// `text` is what the layout and IME produced. The core combines both for legacy, xterm
/// modifyOtherKeys and kitty keyboard protocol encodings.
public struct KeyEvent: Sendable, Equatable {
    public enum Action: Sendable, Equatable { case press, `repeat`, release }

    public var action: Action
    public var key: Key
    public var mods: Modifiers
    /// Modifiers the layout used to produce `text` (e.g. shift for "A", option for "ø").
    public var consumedMods: Modifiers
    /// UTF-8 text produced by this key, without control characters. Nil for none.
    public var text: String?
    /// The character this key produces with no modifiers, for kitty "unshifted" reporting.
    public var unshiftedCodepoint: UInt32
    /// An IME composition is in progress; the core should not encode the key.
    public var composing: Bool

    public init(action: Action, key: Key, mods: Modifiers, consumedMods: Modifiers = [],
                text: String? = nil, unshiftedCodepoint: UInt32 = 0, composing: Bool = false) {
        self.action = action
        self.key = key
        self.mods = mods
        self.consumedMods = consumedMods
        self.text = text
        self.unshiftedCodepoint = unshiftedCodepoint
        self.composing = composing
    }
}

public struct Modifiers: OptionSet, Sendable, Hashable {
    public let rawValue: UInt16
    public init(rawValue: UInt16) { self.rawValue = rawValue }

    public static let shift = Modifiers(rawValue: 1 << 0)
    public static let ctrl = Modifiers(rawValue: 1 << 1)
    public static let alt = Modifiers(rawValue: 1 << 2)
    /// Command on macOS, Windows/Super elsewhere.
    public static let `super` = Modifiers(rawValue: 1 << 3)
    public static let capsLock = Modifiers(rawValue: 1 << 4)
    public static let numLock = Modifiers(rawValue: 1 << 5)
    /// Set together with the plain flag when the right-hand key is the one held.
    public static let rightShift = Modifiers(rawValue: 1 << 6)
    public static let rightCtrl = Modifiers(rawValue: 1 << 7)
    public static let rightAlt = Modifiers(rawValue: 1 << 8)
    public static let rightSuper = Modifiers(rawValue: 1 << 9)
}

/// Physical keys, named after W3C UI Events `KeyboardEvent.code`.
public enum Key: String, Sendable, CaseIterable {
    case unidentified = "Unidentified"
    case keyA = "KeyA", keyB = "KeyB", keyC = "KeyC", keyD = "KeyD", keyE = "KeyE", keyF = "KeyF"
    case keyG = "KeyG", keyH = "KeyH", keyI = "KeyI", keyJ = "KeyJ", keyK = "KeyK", keyL = "KeyL"
    case keyM = "KeyM", keyN = "KeyN", keyO = "KeyO", keyP = "KeyP", keyQ = "KeyQ", keyR = "KeyR"
    case keyS = "KeyS", keyT = "KeyT", keyU = "KeyU", keyV = "KeyV", keyW = "KeyW", keyX = "KeyX"
    case keyY = "KeyY", keyZ = "KeyZ"
    case digit0 = "Digit0", digit1 = "Digit1", digit2 = "Digit2", digit3 = "Digit3", digit4 = "Digit4"
    case digit5 = "Digit5", digit6 = "Digit6", digit7 = "Digit7", digit8 = "Digit8", digit9 = "Digit9"
    case backquote = "Backquote", minus = "Minus", equal = "Equal"
    case bracketLeft = "BracketLeft", bracketRight = "BracketRight", backslash = "Backslash"
    case semicolon = "Semicolon", quote = "Quote", comma = "Comma", period = "Period", slash = "Slash"
    case intlBackslash = "IntlBackslash", intlYen = "IntlYen", intlRo = "IntlRo"
    case enter = "Enter", tab = "Tab", space = "Space", backspace = "Backspace", escape = "Escape"
    case shiftLeft = "ShiftLeft", shiftRight = "ShiftRight"
    case controlLeft = "ControlLeft", controlRight = "ControlRight"
    case altLeft = "AltLeft", altRight = "AltRight"
    case metaLeft = "MetaLeft", metaRight = "MetaRight"
    case capsLock = "CapsLock", fn = "Fn", contextMenu = "ContextMenu"
    case lang1 = "Lang1", lang2 = "Lang2"
    case f1 = "F1", f2 = "F2", f3 = "F3", f4 = "F4", f5 = "F5", f6 = "F6", f7 = "F7", f8 = "F8"
    case f9 = "F9", f10 = "F10", f11 = "F11", f12 = "F12", f13 = "F13", f14 = "F14", f15 = "F15"
    case f16 = "F16", f17 = "F17", f18 = "F18", f19 = "F19", f20 = "F20"
    case insert = "Insert", delete = "Delete", home = "Home", end = "End"
    case pageUp = "PageUp", pageDown = "PageDown"
    case arrowLeft = "ArrowLeft", arrowRight = "ArrowRight", arrowUp = "ArrowUp", arrowDown = "ArrowDown"
    case numLock = "NumLock"
    case numpad0 = "Numpad0", numpad1 = "Numpad1", numpad2 = "Numpad2", numpad3 = "Numpad3"
    case numpad4 = "Numpad4", numpad5 = "Numpad5", numpad6 = "Numpad6", numpad7 = "Numpad7"
    case numpad8 = "Numpad8", numpad9 = "Numpad9"
    case numpadDecimal = "NumpadDecimal", numpadMultiply = "NumpadMultiply", numpadAdd = "NumpadAdd"
    case numpadSubtract = "NumpadSubtract", numpadDivide = "NumpadDivide", numpadEnter = "NumpadEnter"
    case numpadEqual = "NumpadEqual", numpadComma = "NumpadComma"
    case audioVolumeUp = "AudioVolumeUp", audioVolumeDown = "AudioVolumeDown", audioVolumeMute = "AudioVolumeMute"

    /// Maps a macOS virtual key code (`kVK_*` from Carbon's Events.h) to a physical key.
    public init(macKeyCode code: UInt16) {
        self = Self.macKeyCodes[code] ?? .unidentified
    }

    private static let macKeyCodes: [UInt16: Key] = [
        0x00: .keyA, 0x01: .keyS, 0x02: .keyD, 0x03: .keyF, 0x04: .keyH, 0x05: .keyG,
        0x06: .keyZ, 0x07: .keyX, 0x08: .keyC, 0x09: .keyV, 0x0A: .intlBackslash, 0x0B: .keyB,
        0x0C: .keyQ, 0x0D: .keyW, 0x0E: .keyE, 0x0F: .keyR, 0x10: .keyY, 0x11: .keyT,
        0x12: .digit1, 0x13: .digit2, 0x14: .digit3, 0x15: .digit4, 0x16: .digit6, 0x17: .digit5,
        0x18: .equal, 0x19: .digit9, 0x1A: .digit7, 0x1B: .minus, 0x1C: .digit8, 0x1D: .digit0,
        0x1E: .bracketRight, 0x1F: .keyO, 0x20: .keyU, 0x21: .bracketLeft, 0x22: .keyI, 0x23: .keyP,
        0x24: .enter, 0x25: .keyL, 0x26: .keyJ, 0x27: .quote, 0x28: .keyK, 0x29: .semicolon,
        0x2A: .backslash, 0x2B: .comma, 0x2C: .slash, 0x2D: .keyN, 0x2E: .keyM, 0x2F: .period,
        0x30: .tab, 0x31: .space, 0x32: .backquote, 0x33: .backspace, 0x35: .escape,
        0x36: .metaRight, 0x37: .metaLeft, 0x38: .shiftLeft, 0x39: .capsLock, 0x3A: .altLeft,
        0x3B: .controlLeft, 0x3C: .shiftRight, 0x3D: .altRight, 0x3E: .controlRight, 0x3F: .fn,
        0x40: .f17, 0x41: .numpadDecimal, 0x43: .numpadMultiply, 0x45: .numpadAdd, 0x47: .numLock,
        0x48: .audioVolumeUp, 0x49: .audioVolumeDown, 0x4A: .audioVolumeMute, 0x4B: .numpadDivide,
        0x4C: .numpadEnter, 0x4E: .numpadSubtract, 0x4F: .f18, 0x50: .f19, 0x51: .numpadEqual,
        0x52: .numpad0, 0x53: .numpad1, 0x54: .numpad2, 0x55: .numpad3, 0x56: .numpad4,
        0x57: .numpad5, 0x58: .numpad6, 0x59: .numpad7, 0x5A: .f20, 0x5B: .numpad8, 0x5C: .numpad9,
        0x5D: .intlYen, 0x5E: .intlRo, 0x5F: .numpadComma,
        0x60: .f5, 0x61: .f6, 0x62: .f7, 0x63: .f3, 0x64: .f8, 0x65: .f9, 0x66: .lang2, 0x67: .f11,
        0x68: .lang1, 0x69: .f13, 0x6A: .f16, 0x6B: .f14, 0x6D: .f10, 0x6E: .contextMenu, 0x6F: .f12,
        0x71: .f15, 0x72: .insert, 0x73: .home, 0x74: .pageUp, 0x75: .delete, 0x76: .f4, 0x77: .end,
        0x78: .f2, 0x79: .pageDown, 0x7A: .f1, 0x7B: .arrowLeft, 0x7C: .arrowRight,
        0x7D: .arrowDown, 0x7E: .arrowUp,
    ]

    /// The modifier this key toggles, for `flagsChanged` handling.
    public var modifier: Modifiers? {
        switch self {
        case .shiftLeft: .shift
        case .shiftRight: [.shift, .rightShift]
        case .controlLeft: .ctrl
        case .controlRight: [.ctrl, .rightCtrl]
        case .altLeft: .alt
        case .altRight: [.alt, .rightAlt]
        case .metaLeft: .super
        case .metaRight: [.super, .rightSuper]
        case .capsLock: .capsLock
        default: nil
        }
    }
}

extension KeyEvent {
    /// Text worth sending: drops C0 controls and DEL (the core encodes those from `key`
    /// and `mods`) and the macOS private-use function-key range (U+F700..U+F8FF).
    public static func filteredText(_ s: String?) -> String? {
        guard let s, !s.isEmpty else { return nil }
        if s.unicodeScalars.count == 1, let c = s.unicodeScalars.first {
            if c.value < 0x20 || c.value == 0x7F { return nil }
            if (0xF700...0xF8FF).contains(c.value) { return nil }
        }
        return s
    }
}
