import AppKit
import KukkaCore
import SwiftUI

/// The Triggers page and the Link Rules page: the entries of the list as rows (title and
/// subtitle from the core) with Move Up, Move Down, Edit and Remove, and a button that adds
/// one. A form (`EntryForm`) edits an entry in a sheet. Everything about the entries (their
/// fields, the texts, the checks, the writes that keep the comments of the file) is the
/// core's; this view only shows it.
struct EntriesView: View {
    let model: SettingsModel
    let kind: EntryKind
    @State private var editing: EntryEditing?
    @State private var error: String?

    var body: some View {
        let entries = model.entries[kind] ?? []
        Form {
            Section {
                Text(kind.description)
                    .font(.callout).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                if entries.isEmpty {
                    Text(kind.emptyText).font(.callout).fixedSize(horizontal: false, vertical: true)
                }
                ForEach(Array(entries.enumerated()), id: \.offset) { index, entry in
                    row(index, entry, last: entries.count - 1)
                }
                HStack {
                    Button(kind.addLabel) { editing = .new }
                    Spacer()
                }
                if let error {
                    Text(error).font(.caption).foregroundStyle(.red)
                }
            }
        }
        .formStyle(.grouped)
        .frame(minWidth: 520, idealWidth: 560, minHeight: 360)
        .sheet(item: $editing) { editing in
            EntryForm(model: model, kind: kind, editing: editing)
        }
    }

    private func row(_ index: Int, _ entry: EntryInfo, last: Int) -> some View {
        HStack {
            VStack(alignment: .leading, spacing: 2) {
                Text(entry.title.isEmpty ? "(empty)" : entry.title).lineLimit(2)
                if !entry.subtitle.isEmpty {
                    Text(entry.subtitle).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                }
                if let problem = entry.problem {
                    Text(problem).font(.caption).foregroundStyle(.red)
                }
            }
            Spacer()
            icon("chevron.up", "Move Up") { error = model.moveEntry(kind, from: index, to: index - 1) }
                .disabled(index == 0)
            icon("chevron.down", "Move Down") { error = model.moveEntry(kind, from: index, to: index + 1) }
                .disabled(index == last)
            icon("pencil", "Edit") { editing = .edit(index) }
            icon("trash", "Remove") { remove(index, entry) }
        }
    }

    private func icon(_ name: String, _ label: String, action: @escaping () -> Void) -> some View {
        Button(action: action) { Image(systemName: name) }
            .buttonStyle(.borderless)
            .help(label)
            .accessibilityLabel(label)
    }

    private func remove(_ index: Int, _ entry: EntryInfo) {
        let alert = NSAlert()
        alert.messageText = "Remove this \(kind.noun)?"
        alert.informativeText = entry.title.isEmpty ? "" : "\u{201C}\(entry.title)\u{201D} is removed from the config file."
        alert.alertStyle = .warning
        alert.addButton(withTitle: "Remove")
        alert.addButton(withTitle: "Cancel")
        let confirmed = { (response: NSApplication.ModalResponse) in
            if response == .alertFirstButtonReturn { error = model.deleteEntry(kind, index) }
        }
        if let window = model.window {
            alert.beginSheetModal(for: window, completionHandler: confirmed)
        } else {
            confirmed(alert.runModal())
        }
    }
}

private enum EntryEditing: Identifiable {
    case new
    case edit(Int)

    var id: String {
        switch self {
        case .new: return "new"
        case .edit(let index): return "edit-\(index)"
        }
    }
}

/// The form of one entry: a control for each field, the problem of the core under a field
/// the user has changed, and "Save" only while the draft has no problem and differs from the
/// saved entry. A field that its `only_when` hides is passed as unset, as the core asks.
private struct EntryForm: View {
    let model: SettingsModel
    let kind: EntryKind
    let editing: EntryEditing
    @Environment(\.dismiss) private var dismiss
    @State private var values: [String?] = []
    @State private var saved: [String?] = []
    @State private var touched = false
    @State private var error: String?
    private let fields: [EntryField]

    init(model: SettingsModel, kind: EntryKind, editing: EntryEditing) {
        self.model = model
        self.kind = kind
        self.editing = editing
        fields = Core.entryFields(kind)
    }

    private var effective: [String?] {
        zip(fields, values).map { shown($0) ? $1 : nil }
    }

    private func shown(_ field: EntryField) -> Bool {
        guard let name = field.onlyWhenField, let at = fields.firstIndex(where: { $0.key == name }), at < values.count
        else { return true }
        return field.onlyWhenValues.contains(values[at] ?? fields[at].defaultValue ?? "")
    }

    var body: some View {
        let problems = values.count == fields.count ? model.checkEntry(kind, effective) : []
        VStack(alignment: .leading, spacing: 12) {
            Text(editing.isNew ? kind.addLabel : "Edit \(kind.noun)").font(.headline)
            Form {
                ForEach(Array(fields.enumerated()), id: \.element.key) { index, field in
                    if index < values.count, shown(field) {
                        VStack(alignment: .leading, spacing: 2) {
                            control(index, field)
                            if !field.help.isEmpty {
                                Text(LocalizedStringKey(field.help)).font(.caption).foregroundStyle(.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                            if touched, let problem = problems.first(where: { $0.field == field.key }) {
                                Text(problem.message).font(.caption).foregroundStyle(.red)
                            }
                        }
                    }
                }
            }
            .formStyle(.grouped)
            if let error {
                Text(error).font(.caption).foregroundStyle(.red)
            }
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Save") { save() }
                    .keyboardShortcut(.defaultAction)
                    .disabled(!problems.isEmpty || effective == saved)
            }
        }
        .padding(20)
        .frame(width: 480, height: 460)
        .onAppear(perform: load)
        .onChange(of: values) { touched = touched || values != saved }
    }

    private func load() {
        guard values.isEmpty else { return }
        switch editing {
        case .new: saved = Array(repeating: nil, count: fields.count)
        case .edit(let index): saved = model.entries[kind]?[index].values ?? Array(repeating: nil, count: fields.count)
        }
        values = saved
    }

    private func save() {
        let result: String? = switch editing {
        case .new: model.addEntry(kind, effective)
        case .edit(let index): model.setEntry(kind, index, effective)
        }
        if let result { error = result } else { dismiss() }
    }

    @ViewBuilder private func control(_ index: Int, _ field: EntryField) -> some View {
        switch field.kind {
        case KUKKA_ENTRY_FIELD_KIND_CHOICE:
            Picker(field.title, selection: Binding(
                get: { values[index] ?? field.defaultValue ?? "" },
                set: { values[index] = $0 == field.defaultValue ? nil : $0 })) {
                ForEach(field.choices, id: \.value) { Text($0.label).tag($0.value) }
            }
        case KUKKA_ENTRY_FIELD_KIND_BOOL:
            Toggle(field.title, isOn: Binding(
                get: { values[index] == "true" }, set: { values[index] = $0 ? "true" : nil }))
        case KUKKA_ENTRY_FIELD_KIND_PROFILE:
            Picker(field.title, selection: Binding(get: { values[index] ?? "" }, set: { values[index] = $0.isEmpty ? nil : $0 })) {
                Text(field.emptyLabel).tag("")
                // A profile that the config no longer has stays selectable, as the entry names it.
                ForEach(profileNames(values[index]), id: \.self) { Text($0).tag($0) }
            }
        default:
            TextField(field.title, text: Binding(
                get: { values[index] ?? "" }, set: { values[index] = $0.isEmpty ? nil : $0 }))
                .font(field.kind == KUKKA_ENTRY_FIELD_KIND_REGEX ? .body.monospaced() : .body)
                .textFieldStyle(.roundedBorder)
        }
    }

    private func profileNames(_ current: String?) -> [String] {
        let names = model.profileNames
        return current.map { names.contains($0) ? names : names + [$0] } ?? names
    }
}

extension EntryEditing {
    fileprivate var isNew: Bool { if case .new = self { return true } else { return false } }
}
