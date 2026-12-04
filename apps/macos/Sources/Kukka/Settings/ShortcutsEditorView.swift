import AppKit
import SwiftUI

/// The Keyboard Shortcuts page: every action with all its shortcuts, searchable (the core's
/// search, so the order is that of Linux and Windows). Each
/// shortcut has a Remove button, "Add Shortcut" records one more (an action can have several;
/// the last one added is the one that menus show) and "Revert" gives the action its default
/// shortcuts again. A shortcut that another action has moves to this one after a question.
struct ShortcutsEditorView: View {
    let model: SettingsModel
    @State private var filter = ""
    @State private var error: String?

    var body: some View {
        let shortcuts = model.shortcuts(matching: filter)
        VStack(spacing: 0) {
            TextField("Search", text: $filter)
                .textFieldStyle(.roundedBorder)
                .accessibilityLabel("Search shortcuts")
                .padding([.horizontal, .top], 12)
            if let error {
                Text(error).font(.caption).foregroundStyle(.red).padding(.horizontal, 12).padding(.top, 6)
            }
            List(shortcuts) { info in
                row(info)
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
            if info.chords.isEmpty {
                Text("None").foregroundStyle(.secondary)
            }
            ShortcutRecorder(shortcut: "", placeholder: "Add Shortcut") { add(info, $0) }
                .frame(width: 120, height: 24)
                .accessibilityLabel("Add Shortcut to \(info.title)")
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
        if let owner = model.shortcutOwner(chord), owner.action != info.action {
            let alert = NSAlert()
            alert.messageText = "\(label) is used by \u{201C}\(owner.title)\u{201D}."
            alert.informativeText = "\u{201C}\(owner.title)\u{201D} loses \(label); other shortcuts of it stay."
            alert.addButton(withTitle: "Move Here")
            alert.addButton(withTitle: "Cancel")
            let proceed = { (response: NSApplication.ModalResponse) in
                if response == .alertFirstButtonReturn { error = model.addShortcut(info.action, chord) }
            }
            if let window = model.window {
                alert.beginSheetModal(for: window, completionHandler: proceed)
            } else {
                proceed(alert.runModal())
            }
        } else {
            error = model.addShortcut(info.action, chord)
        }
    }
}
