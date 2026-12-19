import AppKit
import PyTTYModel
import Observation
import SwiftUI

/// Find in All Panes (core `find_globally`): one query over every pane of every window,
/// a row per pane with its match count and newest match; choosing a row jumps there.
/// Histories are searched in the background; results refresh on `SEARCH_UPDATED`.
final class GlobalFindController: NSWindowController, NSWindowDelegate {
    @Observable
    final class Model {
        var pattern = ""
        var regex = false
        var caseSensitive = false
        var results: [PaneMatches] = []
        var error: String?
    }

    let model = Model()
    private unowned let windows: TerminalWindows

    init(windows: TerminalWindows) {
        self.windows = windows
        let panel = NSPanel(contentRect: NSRect(x: 0, y: 0, width: 560, height: 420),
                            styleMask: [.titled, .closable, .resizable, .utilityWindow], backing: .buffered, defer: false)
        panel.title = "Find in All Panes"
        panel.isFloatingPanel = true
        panel.hidesOnDeactivate = true
        panel.isRestorable = false
        super.init(window: panel)
        panel.delegate = self
        panel.contentViewController = NSHostingController(rootView: GlobalFindView(
            model: model, search: { [weak self] in self?.search() },
            reveal: { [weak self] in self?.reveal($0) }, title: { [weak windows] in windows?.title(of: $0) ?? "" },
            close: { [weak self] in self?.close() }))
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    func show() {
        guard let window else { return }
        if !window.isVisible { window.center() }
        FocusPolicy.show(window)
        if !model.pattern.isEmpty { search() }
    }

    var isVisible: Bool { window?.isVisible == true }

    /// Runs the query in every pane (empty ends every search).
    func search() {
        switch windows.core.searchAll(pattern: model.pattern, regex: model.regex,
                                      caseSensitive: model.caseSensitive ? true : nil) {
        case .success(let results):
            model.error = nil
            model.results = results
        case .failure(let error):
            model.error = error.message
        }
    }

    /// New matches in the background (`SEARCH_UPDATED`).
    func refresh() {
        guard isVisible, !model.pattern.isEmpty, model.error == nil else { return }
        model.results = windows.core.searchResults()
    }

    private func reveal(_ pane: PaneID) {
        windows.core.revealMatch(pane, index: 0)
    }

    func windowWillClose(_ notification: Notification) {
        // At quit AppKit closes this window after `applicationWillTerminate` freed the core.
        guard Core.shared != nil else { return }
        // Ends every pane's search and removes the highlights.
        _ = windows.core.searchAll(pattern: "", regex: false, caseSensitive: nil)
        model.results = []
    }
}

private struct GlobalFindView: View {
    @Bindable var model: GlobalFindController.Model
    let search: () -> Void
    let reveal: (PaneID) -> Void
    let title: (PaneID) -> String
    let close: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                TextField("Find in all panes", text: $model.pattern)
                    .textFieldStyle(.roundedBorder)
                    .onSubmit(search)
                    .onChange(of: model.pattern) { search() }
                    .onKeyPress(.escape) { close(); return .handled }
                Toggle("Aa", isOn: $model.caseSensitive).toggleStyle(.button).help("Match Case")
                    .onChange(of: model.caseSensitive) { search() }
                Toggle(".*", isOn: $model.regex).toggleStyle(.button).help("Regular Expression")
                    .onChange(of: model.regex) { search() }
            }
            .padding(10)
            if let error = model.error {
                Text(error).font(.caption).foregroundStyle(.red).padding(.horizontal, 10).padding(.bottom, 6)
            }
            Divider()
            List(model.results.filter { $0.count > 0 }) { result in
                Button { reveal(result.pane) } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        HStack {
                            Text(title(result.pane)).font(.headline).lineLimit(1)
                            Spacer()
                            Text(result.complete ? "\(result.count)" : "\(result.count)+")
                                .monospacedDigit().foregroundStyle(.secondary)
                        }
                        if let preview = result.preview {
                            Text(highlighted(preview, result.match)).font(.system(.callout, design: .monospaced))
                                .lineLimit(1)
                        }
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
            .overlay {
                if !model.pattern.isEmpty, model.error == nil, model.results.allSatisfy({ $0.count == 0 }) {
                    Text("No matches").foregroundStyle(.secondary)
                }
            }
        }
        .frame(minWidth: 420, minHeight: 240)
    }

    private func highlighted(_ text: String, _ range: Range<String.Index>?) -> AttributedString {
        var s = AttributedString(text)
        if let range, let lo = AttributedString.Index(range.lowerBound, within: s),
           let hi = AttributedString.Index(range.upperBound, within: s) {
            s[lo..<hi].backgroundColor = .yellow.opacity(0.35)
            s[lo..<hi].inlinePresentationIntent = .stronglyEmphasized
        }
        return s
    }
}
