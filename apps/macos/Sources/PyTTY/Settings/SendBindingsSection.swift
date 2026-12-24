import AppKit
import PyTTYCore
import SwiftUI

/// Reusable "Send to Terminal" section for both the global Keyboard Shortcuts page and
/// each profile's page.
struct SendBindingsSection: View {
    let model: SettingsModel
    /// nil for global `[keybindings]`, or the profile name for `[profiles.<name>.keybindings]`.
    let profile: String?
    @Binding var error: String?

    @State private var editorItem: EditorTarget?
    @State private var confirmReset = false

    private enum EditorTarget: Identifiable {
        case add
        case edit(SendBindingInfo)

        var id: String {
            switch self {
            case .add: "add"
            case .edit(let info): info.shortcut
            }
        }
    }

    private var bindings: [SendBindingInfo] {
        profile == nil ? model.sendBindings : model.profileSendBindings
    }

    private var canReset: Bool {
        if profile == nil {
            return bindings.contains(where: \.overridden)
        }
        return !bindings.isEmpty
    }

    var body: some View {
        Section {
            if bindings.isEmpty {
                Text("No profile keybindings yet. Add a binding to send bytes or unbind a global binding in this profile.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            } else {
                ForEach(bindings) { info in
                    row(info)
                }
            }
        } header: {
            HStack {
                Text("Send to Terminal")
                Spacer()
                if canReset {
                    Button(profile == nil ? "Reset Send Bindings" : "Reset") {
                        confirmReset = true
                    }
                    .controlSize(.small)
                }
                Button("Add\u{2026}") {
                    editorItem = .add
                }
                .controlSize(.small)
            }
        } footer: {
            if profile == nil {
                Text("Send escape sequences, text, or raw hex bytes to the terminal. Bindings marked “Primary screen” pass through to full-screen programs and programs using the kitty keyboard protocol.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            } else {
                Text("Override or unbind global send-to-terminal bindings for panes using this profile (single key combinations only).")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .sheet(item: $editorItem) { target in
            let editing: SendBindingInfo? = switch target {
            case .add: nil
            case .edit(let info): info
            }
            SendBindingEditorSheet(model: model, profile: profile, editing: editing) { err in
                error = err
            }
        }
        .alert(
            profile == nil ? "Reset Send Bindings?" : "Reset Profile Keybindings?",
            isPresented: $confirmReset
        ) {
            Button("Reset", role: .destructive) {
                if let profile {
                    error = model.resetProfileSendBindings(profile)
                } else {
                    error = model.resetSendBindings()
                }
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            if let profile {
                Text("All send-to-terminal keybindings in profile \u{201C}\(profile)\u{201D} will be removed.")
            } else {
                Text("All custom send-to-terminal bindings will be removed and the default Ctrl+Left and Ctrl+Right word movement bindings will be restored. Other custom keyboard shortcuts will be kept.")
            }
        }
    }

    private func row(_ info: SendBindingInfo) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                if info.unbound {
                    Text(profile == nil ? "\(info.kind.title) (Unbound)" : "Unbound (uses terminal default)")
                        .foregroundStyle(.secondary)
                } else {
                    Text("\(info.kind.title) \"\(info.value)\"")
                }
                HStack(spacing: 6) {
                    if !info.unbound && !info.hexPreview.isEmpty {
                        Text("Bytes: \(info.hexPreview)")
                            .font(.caption)
                            .monospaced()
                            .foregroundStyle(.secondary)
                    }
                    if !info.unbound && info.primaryOnly {
                        Text("Primary screen")
                            .font(.caption2)
                            .padding(.horizontal, 5)
                            .padding(.vertical, 1)
                            .background(.quaternary, in: Capsule())
                    }
                }
            }
            Spacer()
            Text(shortcutDisplay(info.shortcut))
                .monospaced()
                .foregroundStyle(info.unbound ? .secondary : .primary)
            Button("Edit") { editorItem = .edit(info) }
                .controlSize(.small)
            if info.isDefault && info.overridden {
                Button("Revert") { error = model.revertSendBinding(info.shortcut) }
                    .controlSize(.small)
            }
            if !info.unbound || profile != nil {
                Button {
                    if let profile {
                        error = model.removeProfileSendBinding(profile, chord: info.shortcut)
                    } else {
                        error = model.removeSendBinding(info.shortcut)
                    }
                } label: {
                    Image(systemName: "trash")
                }
                .buttonStyle(.borderless)
                .help("Remove")
                .accessibilityLabel("Remove \(info.shortcut)")
            }
        }
    }

    private func shortcutDisplay(_ shortcut: String) -> String {
        if shortcut.contains(" ") || shortcut.hasPrefix("prefix+") {
            return model.sequenceLabel(shortcut)
        }
        return ShortcutRecorder.RecorderButton.display(shortcut)
    }
}

private struct SendBindingEditorSheet: View {
    let model: SettingsModel
    let profile: String?
    let editing: SendBindingInfo?
    let done: (String?) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var shortcut = ""
    @State private var kind: SendKind = .escape
    @State private var unbind = false
    @State private var value = ""
    @State private var primaryOnly = false

    private var isProfile: Bool { profile != nil }

    private var preview: (hex: String?, error: String?) {
        if unbind { return (nil, nil) }
        return model.sendBindingPreview(kind: kind, value: value)
    }

    private var conflictWarning: String? {
        guard !shortcut.isEmpty, !shortcut.contains(" "), !shortcut.hasPrefix("prefix+") else {
            return nil
        }
        let label = ShortcutRecorder.RecorderButton.display(shortcut)
        switch model.chordUse(shortcut) {
        case PY_TTY_CHORD_USE_ACTION:
            let title = model.shortcutOwner(shortcut)?.title ?? "a global action"
            if isProfile {
                return "Warning: \(label) is bound to global app action \u{201C}\(title)\u{201D}, which takes priority over profile send bindings."
            }
            return "\(label) is currently bound to \u{201C}\(title)\u{201D}. Saving will replace it."
        case PY_TTY_CHORD_USE_PREFIX:
            return "\(label) is the prefix key. Saving will disable the prefix key."
        case PY_TTY_CHORD_USE_SEQUENCE_START:
            return "\(label) starts a key sequence. Saving will disable those sequences."
        case PY_TTY_CHORD_USE_SEND:
            if editing?.shortcut != shortcut && !isProfile, let summary = model.chordSendSummary(shortcut) {
                return "\(label) is currently bound to \(summary). Saving will replace it."
            }
            return nil
        default:
            return nil
        }
    }

    private var canSave: Bool {
        guard !shortcut.isEmpty else { return false }
        if unbind { return true }
        return preview.hex != nil
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(editing == nil ? "Add Send Binding" : "Edit Send Binding")
                .font(.headline)

            LabeledContent("Shortcut") {
                ShortcutRecorder(shortcut: shortcut, placeholder: "Click to record") { recorded in
                    shortcut = recorded
                }
                .frame(width: 180, height: 24)
            }

            if let conflictWarning {
                Text(conflictWarning)
                    .font(.caption)
                    .foregroundStyle(.orange)
                    .fixedSize(horizontal: false, vertical: true)
            }

            Picker("Action", selection: Binding(
                get: { unbind ? -1 : kind.rawValue },
                set: { tag in
                    if tag == -1 {
                        unbind = true
                    } else {
                        unbind = false
                        kind = SendKind(rawValue: tag) ?? .escape
                    }
                }
            )) {
                ForEach(SendKind.allCases) { k in
                    Text(k.title).tag(k.rawValue)
                }
                if isProfile {
                    Text("Unbind global/default").tag(-1)
                }
            }

            if !unbind {
                LabeledContent("Value") {
                    TextField(kind.placeholder, text: $value)
                        .textFieldStyle(.roundedBorder)
                }
                Toggle("Only on primary screen", isOn: $primaryOnly)
                if let hex = preview.hex {
                    Text("Bytes: \(hex)")
                        .font(.caption)
                        .monospaced()
                        .foregroundStyle(.secondary)
                } else if !value.isEmpty, let err = preview.error {
                    Text(err)
                        .font(.caption)
                        .foregroundStyle(.red)
                        .fixedSize(horizontal: false, vertical: true)
                }
            } else {
                Text("Disables the global or built-in send binding for this key in this profile.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }

            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Save", action: save)
                    .keyboardShortcut(.defaultAction)
                    .disabled(!canSave)
            }
        }
        .padding(20)
        .frame(width: 420)
        .onAppear {
            if let editing {
                shortcut = editing.shortcut
                kind = editing.kind
                value = editing.value
                primaryOnly = editing.primaryOnly
                unbind = isProfile && editing.unbound
            }
        }
    }

    private func save() {
        guard canSave else { return }
        let err: String?
        if let profile {
            if let old = editing?.shortcut, old != shortcut {
                _ = model.removeProfileSendBinding(profile, chord: old)
            }
            err = model.setProfileSendBinding(
                profile,
                chord: shortcut,
                kind: kind,
                value: value,
                primaryOnly: primaryOnly,
                unbind: unbind
            )
        } else {
            if let old = editing?.shortcut, old != shortcut {
                _ = model.removeSendBinding(old)
            }
            err = model.setSendBinding(shortcut, kind: kind, value: value, primaryOnly: primaryOnly)
        }
        done(err)
        dismiss()
    }
}
