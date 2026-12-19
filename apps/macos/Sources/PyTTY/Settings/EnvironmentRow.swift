import PyTTYCore
import SwiftUI

/// An environment option (`terminal.env`, the `env` of a profile): one field for each
/// variable, written `NAME=value`, a Remove button for each and "Add Variable". The variables
/// are written when a field is submitted and when one is removed, not while the user types,
/// because every write is applied to the terminals at once. The core checks the names and
/// the values; its message shows under the option.
struct EnvironmentRow<Label: View>: View {
    let model: SettingsModel
    let option: ConfigOption
    @ViewBuilder let label: () -> Label
    /// A row has an identity of its own, so a removed row does not give its text to the next.
    private struct Row: Identifiable {
        let id = UUID()
        var text: String
    }

    @State private var rows: [Row] = []

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            label()
            ForEach($rows) { $row in
                HStack {
                    // Its own title for each row, for the accessibility tree.
                    TextField(name(of: row), text: $row.text,
                              prompt: Text("NAME=value"))
                        .textFieldStyle(.roundedBorder)
                        .onSubmit { write() }
                    Button {
                        rows.removeAll { $0.id == row.id }
                        write()
                    } label: {
                        Image(systemName: "trash")
                    }
                    .buttonStyle(.borderless)
                    .help("Remove")
                    .accessibilityLabel("Remove \(name(of: row))")
                }
                if !row.text.isEmpty, Self.parse(row.text) == nil {
                    Text("Write it as NAME=value").font(.caption).foregroundStyle(.red)
                }
            }
            Button("Add Variable") { rows.append(Row(text: "")) }
        }
        .onChange(of: option.effective, initial: true) { _, _ in
            // A half-typed row stays when the file has the variables of the rows.
            let shown = Core.tableItems(option.effective).map { "\($0.name)=\($0.value)" }
            if variables().map({ "\($0.name)=\($0.value)" }) != shown { rows = shown.map { Row(text: $0) } }
        }
    }

    /// `NAME=value`: the name without the spaces around it, the value as typed; nil without
    /// a name or a `=`.
    static func parse(_ text: String) -> (name: String, value: String)? {
        guard let equals = text.firstIndex(of: "=") else { return nil }
        let name = text[..<equals].trimmingCharacters(in: .whitespaces)
        return name.isEmpty ? nil : (name, String(text[text.index(after: equals)...]))
    }

    private func name(of row: Row) -> String { "Variable \((rows.firstIndex { $0.id == row.id } ?? 0) + 1)" }

    private func variables() -> [(name: String, value: String)] { rows.compactMap { Self.parse($0.text) } }

    /// Writes the variables of the rows that have a name; none removes the key.
    private func write() {
        model.set(option.key, Core.tableLiteral(variables()))
    }
}
