import Foundation
import PyTTYCore

// The lists of triggers, link rules and rules of Open Links ("entries"), the shortcuts and the
// tables of strings (environment variables) of the core, copied out of the C callbacks.

/// A list of entries in the config.
enum EntryKind: UInt32, CaseIterable {
    case trigger = 0
    case linkRule = 1
    case linkOpen = 2
    case machine = 3

    private func text(_ which: UInt32) -> String {
        guard let raw = pytty_entry_text(rawValue, which) else { return "" }
        defer { pytty_string_free(raw) }
        return String(cString: raw)
    }

    var title: String { text(0) }
    var description: String { text(1) }
    var addLabel: String { text(2) }
    /// What an entry is called in a sentence ("trigger").
    var noun: String { text(3) }
    var emptyText: String { text(4) }
}

struct EntryField: Identifiable {
    var key: String
    var title: String
    var help: String
    var kind: PyTTYEntryFieldKind
    var choices: [(value: String, label: String)]
    var defaultValue: String?
    /// Shown only while the field `onlyWhenField` has one of `onlyWhenValues`.
    var onlyWhenField: String?
    var onlyWhenValues: [String]
    /// What a profile field says for "no profile": "All profiles".
    var emptyLabel: String

    var id: String { key }
}

struct EntryInfo {
    /// One value for each field; nil is not set.
    var values: [String?]
    var title: String
    var subtitle: String
    var problem: String?
}

/// A rule of the `when` list of a profile; an empty field is not set.
struct ProfileRuleInfo: Equatable {
    var host = ""
    var user = ""
    var cwd = ""
    var command = ""

    var isBlank: Bool { host.isEmpty && user.isEmpty && cwd.isEmpty && command.isEmpty }
}

struct EntryProblem {
    var field: String
    var message: String
}

/// A program for a rule of Open Links.
struct LinkProgram {
    /// nil for a chosen program that is not known.
    var name: String?
    /// The `program` of the rule.
    var command: String
    /// The `open` of the rule; nil: keep the current value.
    var open: String?

    init(_ p: PyTTYLinkProgram) {
        name = optional(p.name)
        command = String(cString: p.command)
        open = optional(p.open)
    }
}

/// An action and the shortcuts it has.
struct ShortcutInfo: Identifiable {
    var action: String
    var title: String
    /// In the config's syntax (`super+t`), the one that menus show first.
    var chords: [String]
    var defaults: [String]
    var overridden: Bool
    /// Key sequences in the config's syntax (`prefix+c`, `ctrl+g a`), the last one added first.
    var sequences: [String]

    var id: String { action }
}

private func strings(_ pointer: UnsafePointer<UnsafePointer<CChar>?>?, _ count: Int) -> [String] {
    guard let pointer else { return [] }
    return (0..<count).compactMap { pointer[$0].map { String(cString: $0) } }
}

private func optional(_ pointer: UnsafePointer<CChar>?) -> String? { pointer.map { String(cString: $0) } }

/// Calls `body` with `values` as C strings (NULL for nil), valid during the call.
private func withCValues<R>(_ values: [String?], _ body: (UnsafePointer<UnsafePointer<CChar>?>?, Int) -> R) -> R {
    var copies: [UnsafeMutablePointer<CChar>?] = []
    for value in values { copies.append(value.flatMap { strdup($0) }) }
    defer { for copy in copies { free(copy) } }
    let pointers: [UnsafePointer<CChar>?] = copies.map { $0.map { UnsafePointer($0) } }
    return pointers.withUnsafeBufferPointer { body($0.baseAddress, pointers.count) }
}

struct ShortcutOverlayItem: Identifiable, Equatable, Sendable {
    let id: String
    let title: String
    let chords: [String]
    let sequences: [String]
}

struct ShortcutOverlayGroup: Identifiable, Equatable, Sendable {
    let title: String
    let items: [ShortcutOverlayItem]
    var id: String { title }
}

struct ShortcutOverlayColumn: Identifiable, Equatable, Sendable {
    let id: Int
    let groups: [ShortcutOverlayGroup]
}

/// What a send-to-terminal keybinding sends (`PyTTYSendKind`).
enum SendKind: Int, CaseIterable, Identifiable {
    case escape = 0
    case text = 1
    case hex = 2

    var id: Int { rawValue }

    var title: String {
        switch self {
        case .escape: "Send Escape Sequence"
        case .text: "Send Text"
        case .hex: "Send Hex Code"
        }
    }

    var placeholder: String {
        switch self {
        case .escape: "e.g. b or [1;5D"
        case .text: #"e.g. git status\r"#
        case .hex: "e.g. 1b 7f or 0x1b 0x62"
        }
    }

    var cValue: PyTTYSendKind {
        switch self {
        case .escape: PYTTY_SEND_KIND_ESCAPE
        case .text: PYTTY_SEND_KIND_TEXT
        case .hex: PYTTY_SEND_KIND_HEX
        }
    }

    init(_ c: PyTTYSendKind) {
        switch c {
        case PYTTY_SEND_KIND_TEXT: self = .text
        case PYTTY_SEND_KIND_HEX: self = .hex
        default: self = .escape
        }
    }
}

/// One send-to-terminal binding (global or per-profile), copied out of `PyTTYSendBindingInfo`.
struct SendBindingInfo: Identifiable, Equatable {
    var shortcut: String
    var kind: SendKind
    var value: String
    var hexPreview: String
    var primaryOnly: Bool
    var isDefault: Bool
    var overridden: Bool
    var unbound: Bool

    var id: String { shortcut }
}

extension Core {
    static func entryFields(_ kind: EntryKind) -> [EntryField] {
        var result: [EntryField] = []
        withUnsafeMutablePointer(to: &result) { sink in
            pytty_entry_fields(kind.rawValue, { userdata, field in
                guard let userdata, let f = field?.pointee else { return }
                let choices = UnsafeBufferPointer(start: f.choices, count: f.choice_count).map {
                    (value: String(cString: $0.value), label: String(cString: $0.label))
                }
                userdata.assumingMemoryBound(to: [EntryField].self).pointee.append(
                    EntryField(
                        key: String(cString: f.key), title: String(cString: f.title), help: String(cString: f.help),
                        kind: f.kind, choices: choices, defaultValue: optional(f.default_value),
                        onlyWhenField: optional(f.only_when_field),
                        onlyWhenValues: strings(f.only_when_values, f.only_when_count),
                        emptyLabel: String(cString: f.empty_label)))
            }, sink)
        }
        return result
    }

    func entries(_ kind: EntryKind) -> [EntryInfo] {
        var result: [EntryInfo] = []
        withUnsafeMutablePointer(to: &result) { sink in
            pytty_app_entries(handle, kind.rawValue, { userdata, entry in
                guard let userdata, let e = entry?.pointee else { return }
                let values = UnsafeBufferPointer(start: e.values, count: e.value_count).map { optional($0) }
                userdata.assumingMemoryBound(to: [EntryInfo].self).pointee.append(
                    EntryInfo(
                        values: values, title: String(cString: e.title), subtitle: String(cString: e.subtitle),
                        problem: optional(e.problem)))
            }, sink)
        }
        return result
    }

    /// What a list shows for a draft: its title and subtitle.
    func entrySummary(_ kind: EntryKind, _ values: [String?]) -> (title: String, subtitle: String) {
        var result = ("", "")
        withUnsafeMutablePointer(to: &result) { sink in
            withCValues(values) { pointer, count in
                pytty_app_entry_summary(handle, kind.rawValue, pointer, count, { userdata, title, subtitle in
                    guard let userdata, let title, let subtitle else { return }
                    userdata.assumingMemoryBound(to: (String, String).self).pointee =
                        (String(cString: title), String(cString: subtitle))
                }, sink)
            }
        }
        return result
    }

    /// What a write of the draft would refuse, a message for each field.
    func checkEntry(_ kind: EntryKind, _ values: [String?]) -> [EntryProblem] {
        var result: [EntryProblem] = []
        withUnsafeMutablePointer(to: &result) { sink in
            _ = withCValues(values) { pointer, count in
                pytty_app_check_entry(handle, kind.rawValue, pointer, count, { userdata, field, message in
                    guard let userdata, let field, let message else { return }
                    userdata.assumingMemoryBound(to: [EntryProblem].self).pointee.append(
                        EntryProblem(field: String(cString: field), message: String(cString: message)))
                }, sink)
            }
        }
        return result
    }

    /// The writes return the error message on failure.
    func addEntry(_ kind: EntryKind, _ values: [String?]) -> String? {
        write { error in withCValues(values) { pytty_app_add_entry(handle, kind.rawValue, $0, $1, error) } }
    }

    func setEntry(_ kind: EntryKind, _ index: Int, _ values: [String?]) -> String? {
        write { error in withCValues(values) { pytty_app_set_entry(handle, kind.rawValue, index, $0, $1, error) } }
    }

    func deleteEntry(_ kind: EntryKind, _ index: Int) -> String? {
        write { pytty_app_delete_entry(handle, kind.rawValue, index, $0) }
    }

    func moveEntry(_ kind: EntryKind, from: Int, to: Int) -> String? {
        write { pytty_app_move_entry(handle, kind.rawValue, from, to, $0) }
    }

    private func write(_ call: (UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>) -> Bool) -> String? {
        var error: UnsafeMutablePointer<CChar>?
        if call(&error) { return nil }
        defer { pytty_string_free(error) }
        return error.map { String(cString: $0) } ?? "the change could not be written"
    }

    // MARK: Programs of Open Links

    /// The known programs for links of `kind` (a value of the field) that are installed, in the
    /// order of the menu.
    static func installedLinkPrograms(_ kind: String) -> [LinkProgram] {
        var result: [LinkProgram] = []
        withUnsafeMutablePointer(to: &result) { sink in
            pytty_installed_link_programs(kind, { userdata, program in
                guard let userdata, let program else { return }
                userdata.assumingMemoryBound(to: [LinkProgram].self).pointee.append(LinkProgram(program.pointee))
            }, sink)
        }
        return result
    }

    /// The values of a rule for a program or an app that the user chose.
    static func linkProgram(forPath path: String, kind: String) -> LinkProgram? {
        var result: LinkProgram?
        withUnsafeMutablePointer(to: &result) { sink in
            pytty_link_program_for_path(kind, path, { userdata, program in
                guard let userdata, let program else { return }
                userdata.assumingMemoryBound(to: LinkProgram?.self).pointee = LinkProgram(program.pointee)
            }, sink)
        }
        return result
    }

    // MARK: Shortcuts

    func shortcuts() -> [ShortcutInfo] { shortcutInfos { pytty_app_shortcuts(handle, $0, $1) } }

    /// The active keybindings grouped by menu and partitioned into balanced columns for an
    /// overlay `width` logical pixels wide (`PYTTY_UI_SHORTCUTS_OVERLAY`), optionally filtered
    /// by `query` and `prefixOnly`.
    func shortcutsOverlay(width: Int, query: String = "", prefixOnly: Bool = false) -> [ShortcutOverlayColumn] {
        struct RawItem {
            let column: Int
            let columnCount: Int
            let group: String
            let item: ShortcutOverlayItem
        }
        var raw: [RawItem] = []
        withUnsafeMutablePointer(to: &raw) { sink in
            pytty_app_shortcuts_overlay(handle, UInt32(max(1, width)), query, prefixOnly, { userdata, ptr in
                guard let userdata, let i = ptr?.pointee else { return }
                let item = ShortcutOverlayItem(
                    id: String(cString: i.action),
                    title: String(cString: i.title),
                    chords: strings(i.chords, i.chord_count),
                    sequences: strings(i.sequences, i.sequence_count))
                userdata.assumingMemoryBound(to: [RawItem].self).pointee.append(
                    RawItem(column: Int(i.column), columnCount: Int(i.column_count),
                            group: String(cString: i.group), item: item))
            }, sink)
        }
        guard let count = raw.first?.columnCount, count > 0 else { return [] }
        var byColumn = Array(repeating: [(String, [ShortcutOverlayItem])](), count: count)
        for entry in raw where entry.column < count {
            if let last = byColumn[entry.column].last, last.0 == entry.group {
                byColumn[entry.column][byColumn[entry.column].count - 1].1.append(entry.item)
            } else {
                byColumn[entry.column].append((entry.group, [entry.item]))
            }
        }
        return byColumn.enumerated().map { idx, groups in
            ShortcutOverlayColumn(id: idx, groups: groups.map { ShortcutOverlayGroup(title: $0.0, items: $0.1) })
        }
    }

    /// The prefix key in effect formatted for macOS (`⌃F`), or nil while the prefix is off.
    var prefixLabel: String? {
        guard let raw = pytty_app_prefix_label(handle) else { return nil }
        defer { pytty_string_free(raw) }
        return String(cString: raw)
    }

    /// The actions that the search of the Keyboard Shortcuts page finds for `query`, best
    /// first: the same actions in the same order as the core gives Linux and Windows.
    func searchShortcuts(_ query: String) -> [ShortcutInfo] {
        shortcutInfos { pytty_app_search_shortcuts(handle, query, $0, $1) }
    }

    /// The infos that `call` passes to the callback, in order.
    private func shortcutInfos(_ call: (PyTTYShortcutInfoCallback, UnsafeMutableRawPointer) -> Void) -> [ShortcutInfo] {
        var result: [ShortcutInfo] = []
        withUnsafeMutablePointer(to: &result) { sink in
            call({ userdata, info in
                guard let userdata, let i = info?.pointee else { return }
                userdata.assumingMemoryBound(to: [ShortcutInfo].self).pointee.append(
                    ShortcutInfo(
                        action: String(cString: i.action), title: String(cString: i.title),
                        chords: strings(i.chords, i.chord_count), defaults: strings(i.defaults, i.default_count),
                        overridden: i.overridden, sequences: strings(i.sequences, i.sequence_count)))
            }, sink)
        }
        return result
    }

    /// The action that has `chord` now, as `ShortcutInfo.action`; nil when none.
    func shortcutOwner(_ chord: String) -> String? {
        guard let raw = pytty_app_shortcut_owner(handle, chord) else { return nil }
        defer { pytty_string_free(raw) }
        return String(cString: raw)
    }

    func addShortcut(_ action: String, _ chord: String) -> String? {
        write { pytty_app_add_shortcut(handle, action, chord, $0) }
    }

    func removeShortcut(_ action: String, _ chord: String) -> String? {
        write { pytty_app_remove_shortcut(handle, action, chord, $0) }
    }

    func revertShortcut(_ action: String) -> String? {
        write { pytty_app_revert_shortcut(handle, action, $0) }
    }

    /// What `chord` does now: a shortcut, the prefix, the first key of a key sequence.
    func chordUse(_ chord: String) -> PyTTYChordUse { pytty_app_chord_use(handle, chord) }

    /// The action that has key sequence `sequence` now, as `ShortcutInfo.action`; nil when none.
    func sequenceOwner(_ sequence: String) -> String? { Core.owned(pytty_app_sequence_owner(handle, sequence)) }

    /// `prefix+c` as a list shows it: `⌃F, C` (`Prefix, C` while the prefix is off).
    func sequenceLabel(_ sequence: String) -> String {
        Core.owned(pytty_app_sequence_label(handle, sequence)) ?? sequence
    }

    func addSequence(_ action: String, _ sequence: String) -> String? {
        write { pytty_app_add_sequence(handle, action, sequence, $0) }
    }

    func removeSequence(_ action: String, _ sequence: String) -> String? {
        write { pytty_app_remove_sequence(handle, action, sequence, $0) }
    }

    // MARK: Send-to-terminal keybindings and resets

    func sendBindings() -> [SendBindingInfo] {
        collectSendBindings { pytty_app_send_bindings(handle, $0, $1) }
    }

    func profileSendBindings(_ profile: String) -> [SendBindingInfo] {
        collectSendBindings { pytty_app_profile_send_bindings(handle, profile, $0, $1) }
    }

    private func collectSendBindings(_ call: (PyTTYSendBindingInfoCallback, UnsafeMutableRawPointer) -> Void) -> [SendBindingInfo] {
        var result: [SendBindingInfo] = []
        withUnsafeMutablePointer(to: &result) { sink in
            call({ userdata, info in
                guard let userdata, let i = info?.pointee else { return }
                userdata.assumingMemoryBound(to: [SendBindingInfo].self).pointee.append(
                    SendBindingInfo(
                        shortcut: String(cString: i.shortcut),
                        kind: SendKind(i.kind),
                        value: String(cString: i.value),
                        hexPreview: String(cString: i.hex_preview),
                        primaryOnly: i.primary_only,
                        isDefault: i.is_default,
                        overridden: i.overridden,
                        unbound: i.unbound))
            }, sink)
        }
        return result
    }

    func sendBindingPreview(kind: SendKind, value: String) -> (hex: String?, error: String?) {
        var err: UnsafeMutablePointer<CChar>?
        if let raw = pytty_send_binding_preview(kind.cValue, value, &err) {
            defer { pytty_string_free(raw) }
            return (String(cString: raw), nil)
        }
        defer { pytty_string_free(err) }
        return (nil, err.map { String(cString: $0) } ?? "invalid value")
    }

    func chordSendSummary(_ chord: String) -> String? {
        Core.owned(pytty_app_chord_send_summary(handle, chord))
    }

    func setSendBinding(_ shortcut: String, kind: SendKind, value: String, primaryOnly: Bool) -> String? {
        write { pytty_app_set_send_binding(handle, shortcut, kind.cValue, value, primaryOnly, $0) }
    }

    func removeSendBinding(_ shortcut: String) -> String? {
        write { pytty_app_remove_send_binding(handle, shortcut, $0) }
    }

    func revertSendBinding(_ shortcut: String) -> String? {
        write { pytty_app_revert_send_binding(handle, shortcut, $0) }
    }

    func resetSendBindings() -> String? {
        write { pytty_app_reset_send_bindings(handle, $0) }
    }

    func setProfileSendBinding(
        _ profile: String,
        chord: String,
        kind: SendKind,
        value: String,
        primaryOnly: Bool,
        unbind: Bool
    ) -> String? {
        write { pytty_app_set_profile_send_binding(handle, profile, chord, kind.cValue, value, primaryOnly, unbind, $0) }
    }

    func removeProfileSendBinding(_ profile: String, chord: String) -> String? {
        write { pytty_app_remove_profile_send_binding(handle, profile, chord, $0) }
    }

    func resetProfileSendBindings(_ profile: String) -> String? {
        write { pytty_app_reset_profile_send_bindings(handle, profile, $0) }
    }

    var hasCustomShortcuts: Bool { pytty_app_has_custom_shortcuts(handle) }
    var hasProfileKeybindings: Bool { pytty_app_has_profile_keybindings(handle) }
    var profilesWithKeybindingsCount: Int { Int(pytty_app_profiles_with_keybindings_count(handle)) }

    func resetKeybindings(includeProfiles: Bool) -> String? {
        write { pytty_app_reset_keybindings(handle, includeProfiles, $0) }
    }

    // MARK: Automatic switching rules of a profile

    func profileRules(_ name: String) -> [ProfileRuleInfo] {
        var result: [ProfileRuleInfo] = []
        withUnsafeMutablePointer(to: &result) { sink in
            pytty_app_profile_rules(handle, name, { userdata, rule in
                guard let userdata, let r = rule?.pointee else { return }
                userdata.assumingMemoryBound(to: [ProfileRuleInfo].self).pointee.append(
                    ProfileRuleInfo(
                        host: optional(r.host) ?? "", user: optional(r.user) ?? "", cwd: optional(r.cwd) ?? "",
                        command: optional(r.command) ?? ""))
            }, sink)
        }
        return result
    }

    /// Replaces the rules; an empty field is not set. The error message on failure.
    func setProfileRules(_ name: String, _ rules: [ProfileRuleInfo]) -> String? {
        var fields: [UnsafeMutablePointer<CChar>?] = []
        for rule in rules {
            for text in [rule.host, rule.user, rule.cwd, rule.command] {
                fields.append(text.isEmpty ? nil : strdup(text))
            }
        }
        defer { for field in fields { free(field) } }
        var c: [PyTTYProfileRule] = []
        for i in 0..<rules.count {
            let at = i * 4
            c.append(PyTTYProfileRule(
                host: fields[at].map { UnsafePointer($0) }, user: fields[at + 1].map { UnsafePointer($0) },
                cwd: fields[at + 2].map { UnsafePointer($0) }, command: fields[at + 3].map { UnsafePointer($0) }))
        }
        return write { error in
            c.withUnsafeBufferPointer { pytty_app_set_profile_rules(handle, name, $0.baseAddress, c.count, error) }
        }
    }

    // MARK: Tables of strings

    /// The variables of a table literal (`{ EDITOR = "vim" }`), in the order of the file.
    static func tableItems(_ literal: String) -> [(name: String, value: String)] {
        var result: [(name: String, value: String)] = []
        withUnsafeMutablePointer(to: &result) { sink in
            pytty_table_items(literal, { userdata, name, value in
                guard let userdata, let name, let value else { return }
                userdata.assumingMemoryBound(to: [(name: String, value: String)].self).pointee.append(
                    (String(cString: name), String(cString: value)))
            }, sink)
        }
        return result
    }

    /// The literal of a table that `setConfig` writes; empty for no variable.
    static func tableLiteral(_ items: [(name: String, value: String)]) -> String {
        let names = items.map { strdup($0.name) }
        let values = items.map { strdup($0.value) }
        defer {
            for pointer in names + values { free(pointer) }
        }
        let n: [UnsafePointer<CChar>?] = names.map { UnsafePointer($0) }
        let v: [UnsafePointer<CChar>?] = values.map { UnsafePointer($0) }
        let raw = n.withUnsafeBufferPointer { n in
            v.withUnsafeBufferPointer { v in pytty_table_literal(n.baseAddress, v.baseAddress, items.count) }
        }
        guard let raw else { return "" }
        defer { pytty_string_free(raw) }
        return String(cString: raw)
    }
}
