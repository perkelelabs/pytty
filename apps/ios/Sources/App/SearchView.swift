import PyTTYCore
import SwiftUI

/// Finds an open tab of any machine, or a command: the command palette of the core.
struct SearchView: View {
    let model: AppModel
    @Environment(\.dismiss) private var dismiss
    @State private var query = ""
    @State private var isSearching = true
    @State private var items: [Core.PaletteItem] = []

    var body: some View {
        NavigationStack {
            List { SearchResults(model: model, items: items, choose: choose) }
            .listStyle(.plain)
            .overlay { if items.isEmpty { ContentUnavailableView.search(text: query) } }
            .navigationTitle("Search")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("Done", systemImage: "checkmark") { dismiss() } }
            }
        }
        .searchable(text: $query, isPresented: $isSearching, prompt: "Tab, space, machine or folder")
        .textInputAutocapitalization(.never)
        .autocorrectionDisabled()
        .onSubmit(of: .search) { if let first = items.first { choose(first) } }
        .onChange(of: query, initial: true) { items = model.find(query) }
        // Tabs open, close and get new titles meanwhile.
        .onChange(of: model.spaces) { items = model.find(query) }
    }

    private func choose(_ item: Core.PaletteItem) {
        model.run(item)
        dismiss()
    }
}

/// What the palette found, in sections: rows for a list or a stack.
struct SearchResults: View {
    let model: AppModel
    let items: [Core.PaletteItem]
    /// A list gives its rows a height; a stack does not.
    var rowHeight: CGFloat?
    let choose: (Core.PaletteItem) -> Void

    var body: some View {
        section("Tabs", items.filter { $0.kind == .tab })
        section("Commands", items.filter { $0.kind == .action })
    }

    @ViewBuilder private func section(_ title: LocalizedStringKey, _ items: [Core.PaletteItem]) -> some View {
        if !items.isEmpty {
            Section {
                ForEach(items) { item in
                    Button { choose(item) } label: { row(item) }.buttonStyle(.plain)
                }
            } header: {
                Text(title).font(.footnote.weight(.semibold)).foregroundStyle(.secondary)
            }
        }
    }

    private func row(_ item: Core.PaletteItem) -> some View {
        HStack(spacing: 12) {
            if item.kind == .tab, let agent = model.agent(of: item) {
                AgentIcon(state: agent.state).frame(width: 22)
            } else {
                Image(systemName: item.kind == .tab ? "terminal" : "command").foregroundStyle(.secondary).frame(width: 22)
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(title(of: item)).lineLimit(1).truncationMode(.middle)
                if item.kind == .tab {
                    Text(item.subtitle).font(.footnote).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                }
            }
            Spacer(minLength: 0)
        }
        .frame(minHeight: rowHeight)
        .contentShape(.rect)
    }

    /// The title with the characters that match in bold.
    private func title(of item: Core.PaletteItem) -> AttributedString {
        guard !item.title.isEmpty else { return "Terminal" }
        var title = AttributedString(item.title)
        let scalars = title.unicodeScalars
        for offset in item.matched where offset < scalars.count {
            let start = scalars.index(scalars.startIndex, offsetBy: offset)
            title[start..<scalars.index(after: start)].inlinePresentationIntent = .stronglyEmphasized
        }
        return title
    }
}
