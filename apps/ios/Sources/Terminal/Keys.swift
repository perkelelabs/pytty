import PyTTYCore
import UIKit

/// The core takes the virtual key codes of a Mac, on the iPhone too.
enum Key {
    static let enter: UInt16 = 36, tab: UInt16 = 48, space: UInt16 = 49, backspace: UInt16 = 51
    static let escape: UInt16 = 53, left: UInt16 = 123, right: UInt16 = 124, down: UInt16 = 125, up: UInt16 = 126
    /// No physical key: only text.
    static let none: UInt16 = 0xFFFF

    private static let characters: [Character: UInt16] = [
        "a": 0, "s": 1, "d": 2, "f": 3, "h": 4, "g": 5, "z": 6, "x": 7, "c": 8, "v": 9, "b": 11, "q": 12,
        "w": 13, "e": 14, "r": 15, "y": 16, "t": 17, "1": 18, "2": 19, "3": 20, "4": 21, "6": 22, "5": 23,
        "=": 24, "9": 25, "7": 26, "-": 27, "8": 28, "0": 29, "]": 30, "o": 31, "u": 32, "[": 33, "i": 34,
        "p": 35, "l": 37, "j": 38, "'": 39, "k": 40, ";": 41, "\\": 42, ",": 43, "/": 44, "n": 45, "m": 46,
        ".": 47, "`": 50, " ": 49,
    ]

    static func code(of character: Character) -> UInt16 {
        characters[Character(character.lowercased())] ?? none
    }

    /// The keys of a hardware keyboard that type no text.
    static func code(of usage: UIKeyboardHIDUsage) -> UInt16? {
        switch usage {
        case .keyboardReturnOrEnter: enter
        case .keypadEnter: 76
        case .keyboardTab: tab
        case .keyboardEscape: escape
        case .keyboardDeleteOrBackspace: backspace
        case .keyboardDeleteForward: 117
        case .keyboardLeftArrow: left
        case .keyboardRightArrow: right
        case .keyboardDownArrow: down
        case .keyboardUpArrow: up
        case .keyboardHome: 115
        case .keyboardEnd: 119
        case .keyboardPageUp: 116
        case .keyboardPageDown: 121
        case .keyboardF1: 122
        case .keyboardF2: 120
        case .keyboardF3: 99
        case .keyboardF4: 118
        case .keyboardF5: 96
        case .keyboardF6: 97
        case .keyboardF7: 98
        case .keyboardF8: 100
        case .keyboardF9: 101
        case .keyboardF10: 109
        case .keyboardF11: 103
        case .keyboardF12: 111
        default: nil
        }
    }

    static func modifiers(_ flags: UIKeyModifierFlags) -> UInt16 {
        var mods = 0
        if flags.contains(.shift) { mods |= Int(PYTTY_MODS_SHIFT) }
        if flags.contains(.control) { mods |= Int(PYTTY_MODS_CTRL) }
        if flags.contains(.alternate) { mods |= Int(PYTTY_MODS_ALT) }
        if flags.contains(.command) { mods |= Int(PYTTY_MODS_SUPER) }
        return UInt16(mods)
    }
}
