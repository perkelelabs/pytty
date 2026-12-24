import AppKit
import PyTTYCore
import PyTTYModel
import SwiftUI

/// The Keyboard Shortcuts page: every action with all its shortcuts, searchable (the core's
/// search, so the order is that of Linux and Windows). Each
/// shortcut has a Remove button, "Add Shortcut" records one more (an action can have several;
/// the last one added is the one that menus show) and "Revert" gives the action its default
/// shortcuts again. A shortcut that another action has moves to this one after a question.
/// The key sequences of an action (ADR 0029) follow its shortcuts; "Add Sequence" records
/// one, two keys one after the other.
struct ShortcutsEditorView: View {
    let model: SettingsModel
    @State private var filter = ""
    @State private var error: String?

    var body: some View {
        let shortcuts = model.shortcuts(matching: filter)
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                TextField("Search", text: $filter)
                    .textFieldStyle(.roundedBorder)
                    .accessibilityLabel("Search shortcuts")
                Button("Reset Keybindings to Defaults\u{2026}", role: .destructive) {
                    confirmResetKeybindings()
                }
                .disabled(!(model.hasCustomShortcuts || model.hasProfileKeybindings))
            }
            .padding([.horizontal, .top], 12)
            if let error {
                Text(error).font(.caption).foregroundStyle(.red).padding(.horizontal, 12).padding(.top, 6)
            }
            List {
                if filter.isEmpty {
                    if let prefixOption = model.prefixOption {
                        Section("Key Sequences") {
                            OptionRow(model: model, option: prefixOption).id(prefixOption.key)
                        }
                    }
                    SendBindingsSection(model: model, profile: nil, error: $error)
                }
                Section("Application Shortcuts") {
                    ForEach(shortcuts) { info in
                        row(info)
                    }
                }
            }
        }
        .frame(minWidth: 520, idealWidth: 560, minHeight: 360)
    }

    private func row(_ info: ShortcutInfo) -> some View {
        HStack(alignment: .firstTextBaseline) {
            Text(info.title)
            Spacer()
            ForEach(info.chords, id: \.self) { chord in
                HStack(spacing: 2) {
                    Text(ShortcutRecorder.RecorderButton.display(chord)).monospaced()
                    Button { error = model.removeShortcut(info.action, chord) } label: {
                        Image(systemName: "xmark.circle.fill")
                    }
                    .buttonStyle(.borderless)
                    .help("Remove \(ShortcutRecorder.RecorderButton.display(chord))")
                    .accessibilityLabel("Remove \(ShortcutRecorder.RecorderButton.display(chord))")
                }
            }
            ForEach(info.sequences, id: \.self) { sequence in
                let label = model.sequenceLabel(sequence)
                HStack(spacing: 2) {
                    Text(label).monospaced()
                    Button { error = model.removeSequence(info.action, sequence) } label: {
                        Image(systemName: "xmark.circle.fill")
                    }
                    .buttonStyle(.borderless)
                    .help("Remove \(label)")
                    .accessibilityLabel("Remove \(label)")
                }
            }
            if info.chords.isEmpty && info.sequences.isEmpty {
                Text("None").foregroundStyle(.secondary)
            }
            ShortcutRecorder(shortcut: "", placeholder: "Add Shortcut") { add(info, $0) }
                .frame(width: 120, height: 24)
                .accessibilityLabel("Add Shortcut to \(info.title)")
            ShortcutRecorder(shortcut: "", placeholder: "Add Sequence", sequence: true) { addSequence(info, $0) }
                .frame(width: 120, height: 24)
                .accessibilityLabel("Add Key Sequence to \(info.title)")
                .help("Press two keys, one after the other. Escape cancels.")
            if info.overridden {
                Button("Revert") { error = model.revertShortcut(info.action) }
                    .controlSize(.small)
                    .help("Use the default shortcuts of \(info.title) again")
            }
        }
    }

    private func add(_ info: ShortcutInfo, _ chord: String) {
        guard !chord.isEmpty else { return }
        error = nil
        let label = ShortcutRecorder.RecorderButton.display(chord)
        switch model.chordUse(chord) {
        case PY_TTY_CHORD_USE_PREFIX:
            ask("\(label) is the prefix key.",
                "Turn the prefix and its key sequences off, and give \(label) to \u{201C}\(info.title)\u{201D}?",
                button: "Turn Prefix Off") {
                model.set("keys.prefix", TOML.quote(""))
                error = model.addShortcut(info.action, chord)
            }
        case PY_TTY_CHORD_USE_SEQUENCE_START:
            ask("\(label) starts a key sequence.",
                "With this shortcut, the key sequences that start with \(label) are off.", button: "Set Anyway") {
                error = model.addShortcut(info.action, chord)
            }
        case PY_TTY_CHORD_USE_SEND:
            let summary = model.chordSendSummary(chord) ?? "a send-to-terminal binding"
            ask("\(label) is bound to \(summary).",
                "Replace it with \u{201C}\(info.title)\u{201D}?", button: "Replace") {
                error = model.addShortcut(info.action, chord)
            }
        default:
            guard let owner = model.shortcutOwner(chord), owner.action != info.action else {
                error = model.addShortcut(info.action, chord)
                return
            }
            ask("\(label) is used by \u{201C}\(owner.title)\u{201D}.",
                "\u{201C}\(owner.title)\u{201D} loses \(label); other shortcuts of it stay.", button: "Move Here") {
                error = model.addShortcut(info.action, chord)
            }
        }
    }

    /// `sequence` is two chords (`ctrl+g a`). Its first key must not type text, because the
    /// terminal would lose that key; a shortcut on it and another action with the sequence
    /// are asked about first.
    private func addSequence(_ info: ShortcutInfo, _ sequence: String) {
        let keys = sequence.split(separator: " ").map(String.init)
        guard keys.count == 2 else { return }
        error = nil
        let first = ShortcutRecorder.RecorderButton.display(keys[0])
        if pytty_shortcut_blocks_typing(keys[0]) {
            error = "Programs in the terminal need \(first). Start a key sequence with Control, Option or Command."
            return
        }
        let label = model.sequenceLabel(sequence)
        var problems: [String] = []
        let user = model.chordUse(keys[0]) == PY_TTY_CHORD_USE_ACTION ? model.shortcutOwner(keys[0]) : nil
        if let user {
            problems.append("\(first) is the shortcut of \u{201C}\(user.title)\u{201D}. A key sequence cannot start "
                + "with a shortcut: \u{201C}\(user.title)\u{201D} loses it.")
        }
        if let owner = model.sequenceOwner(sequence), owner.action != info.action {
            problems.append("\(label) is the key sequence of \u{201C}\(owner.title)\u{201D}.")
        }
        let save = {
            if let user { error = model.removeShortcut(user.action, keys[0]) }
            if error == nil { error = model.addSequence(info.action, sequence) }
        }
        guard !problems.isEmpty else { return save() }
        ask("Move \(label) to \u{201C}\(info.title)\u{201D}?", problems.joined(separator: "\n"), button: "Move Here",
            then: save)
    }

    /// A question as a sheet on the Settings window: `then` runs for its first button.
    private func ask(_ message: String, _ detail: String, button: String, then: @escaping () -> Void) {
        let alert = NSAlert()
        alert.messageText = message
        alert.informativeText = detail
        alert.addButton(withTitle: button)
        alert.addButton(withTitle: "Cancel")
        let proceed = { (response: NSApplication.ModalResponse) in
            if response == .alertFirstButtonReturn { then() }
        }
        if let window = model.window {
            alert.beginSheetModal(for: window, completionHandler: proceed)
        } else {
            proceed(alert.runModal())
        }
    }

    private func confirmResetKeybindings() {
        let alert = NSAlert()
        alert.messageText = "Reset Keybindings to Defaults?"
        alert.informativeText = "All entries in [keybindings] will be cleared and the prefix key will be reset to its default."
        alert.alertStyle = .warning
        alert.addButton(withTitle: "Reset Keybindings")
        alert.addButton(withTitle: "Cancel")
        let count = model.profilesWithKeybindingsCount
        if count > 0 {
            let suffix = count == 1 ? "1 profile" : "\(count) profiles"
            alert.showsSuppressionButton = true
            alert.suppressionButton?.title = "Also reset keybindings in all profiles (\(suffix))"
            alert.suppressionButton?.state = .off
        }
        let proceed = { (response: NSApplication.ModalResponse) in
            if response == .alertFirstButtonReturn {
                let includeProfiles = count > 0 && alert.suppressionButton?.state == .on
                error = model.resetKeybindings(includeProfiles: includeProfiles)
            }
        }
        if let window = model.window {
            alert.beginSheetModal(for: window, completionHandler: proceed)
        } else {
            proceed(alert.runModal())
        }
    }
}
