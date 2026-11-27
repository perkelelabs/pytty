import KukkaCore
import KukkaModel
import SwiftUI

extension Core {
    /// The title of item `index` (from 0) of the list option `key`: "Path to command",
    /// "Argument 1" for a command, "Family 1" for the font fallback.
    static func listItemTitle(_ key: String, _ index: Int) -> String {
        guard let raw = kukka_list_item_title(key, index) else { return "" }
        defer { kukka_string_free(raw) }
        return String(cString: raw)
    }

    /// The label of the button that adds an item to `count` items: "Add Argument".
    static func listAddLabel(_ key: String, _ count: Int) -> String {
        guard let raw = kukka_list_add_label(key, count) else { return "" }
        defer { kukka_string_free(raw) }
        return String(cString: raw)
    }

    /// The value to write for `items`, a TOML literal or "" for the key to go: trimmed, no
    /// empty items, and `[]` for no items when the default has items. The core decides.
    static func listValue(_ items: [String], default defaultValue: String) -> String {
        var cItems: [UnsafePointer<CChar>?] = items.map { UnsafePointer(strdup($0)) }
        defer { cItems.forEach { free(UnsafeMutablePointer(mutating: $0)) } }
        guard let raw = kukka_list_value(&cItems, cItems.count, defaultValue) else { return "" }
        defer { kukka_string_free(raw) }
        return String(cString: raw)
    }

    /// The items of a list value, a TOML literal such as `["/bin/zsh", "-l"]`.
    static func listItems(_ literal: String) -> [String] {
        var result: [String] = []
        withUnsafeMutablePointer(to: &result) { sink in
            kukka_list_items(literal, { userdata, item in
                guard let userdata, let item else { return }
                userdata.assumingMemoryBound(to: [String].self).pointee.append(String(cString: item))
            }, sink)
        }
        return result
    }
}

/// A list option (`TEXT_LIST`): one field for each item, titled by the core ("Path to
/// command", then "Argument 1", "Argument 2" for a command), a Remove button for each, and
/// a button that says what it adds. Each item goes to the file as it is: a space does not
/// divide it. The list is written when a field is submitted and when an item is removed,
/// not while the user types. The program of a command is not checked here (Linux and
/// Windows check it); the banner tells when it cannot start.
struct ListRow<Label: View>: View {
    let model: SettingsModel
    let option: ConfigOption
    @ViewBuilder let label: () -> Label
    @State private var items: [String] = []

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            label()
            ForEach(Array(items.indices), id: \.self) { index in
                HStack {
                    TextField(Core.listItemTitle(option.key, index), text: item(index))
                        .textFieldStyle(.roundedBorder)
                        .onSubmit { write() }
                    Button {
                        items.remove(at: index)
                        write()
                    } label: {
                        Image(systemName: "trash")
                    }
                    .buttonStyle(.borderless)
                    .help("Remove")
                    .accessibilityLabel("Remove \(Core.listItemTitle(option.key, index))")
                    // Else the first argument becomes the program.
                    .disabled(hasProgram && index == 0 && items.count > 1)
                }
            }
            Button(Core.listAddLabel(option.key, items.count)) { items.append("") }
        }
        .onChange(of: option.effective, initial: true) { _, value in
            items = Core.listItems(value)
        }
    }

    /// The first item is of its own kind, the program of a command: its add button differs
    /// ("Add Path to Command", then "Add Argument").
    private var hasProgram: Bool {
        Core.listAddLabel(option.key, 0) != Core.listAddLabel(option.key, 1)
    }

    /// The text of item `index`; it stays valid while a removal rebuilds the rows.
    private func item(_ index: Int) -> Binding<String> {
        Binding(
            get: { index < items.count ? items[index] : "" },
            set: { if index < items.count { items[index] = $0 } })
    }

    /// Writes the items as the core says (`kukka_list_value`). A command without its program is not written: its first argument would become the
    /// program.
    private func write() {
        let trimmed = items.map { $0.trimmingCharacters(in: .whitespaces) }
        let kept = trimmed.filter { !$0.isEmpty }
        if hasProgram, trimmed.first?.isEmpty == true, !kept.isEmpty {
            return
        }
        model.set(option.key, Core.listValue(items, default: option.defaultValue))
    }
}
