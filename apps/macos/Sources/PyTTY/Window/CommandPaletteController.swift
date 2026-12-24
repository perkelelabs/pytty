import AppKit
import PyTTYCore
import Observation
import SwiftUI

/// The command palette (core `command_palette`): a Spotlight-style panel over the window.
/// The core ranks every action, tab, profile and colour scheme for the query; Return runs
/// the selected row, the arrows move, Escape or clicking elsewhere closes it. Disabled
/// actions come last, dimmed, with the reason as subtitle; choosing one does nothing.
///
/// The activity list (core `show_activity`) is the same panel with the panes that need the
/// user (`activityItems`); Return goes to the pane. While it shows, `activityChanged` reads
/// its rows again.
final class CommandPaletteController: NSWindowController, NSWindowDelegate {
    @Observable
    final class Model {
        var query = ""
        var items: [PaletteItem] = []
        var selection = 0
        /// The activity list, not the command palette.
        var activity = false
    }

    let model = Model()
    private let core: Core

    init(core: Core) {
        self.core = core
        let panel = PalettePanel(contentRect: NSRect(x: 0, y: 0, width: 600, height: 380),
                                 styleMask: [.titled, .fullSizeContentView], backing: .buffered, defer: false)
        panel.titleVisibility = .hidden
        panel.titlebarAppearsTransparent = true
        panel.isMovableByWindowBackground = true
        panel.level = .floating
        panel.hidesOnDeactivate = true
        panel.isRestorable = false
        panel.standardWindowButton(.closeButton)?.isHidden = true
        panel.standardWindowButton(.miniaturizeButton)?.isHidden = true
        panel.standardWindowButton(.zoomButton)?.isHidden = true
        super.init(window: panel)
        panel.delegate = self
        panel.contentViewController = NSHostingController(rootView: PaletteView(
            model: model, query: { [weak self] in self?.update() }, run: { [weak self] in self?.run($0) },
            close: { [weak self] in self?.close() }))
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    /// Opens over `parent` (or the main screen), with an empty query: the command palette, or
    /// the activity list.
    func show(over parent: NSWindow?, activity: Bool = false) {
        guard let window else { return }
        model.activity = activity
        model.query = ""
        update()
        let area = parent?.frame ?? NSScreen.main?.visibleFrame ?? .zero
        window.setFrameTopLeftPoint(NSPoint(x: area.midX - window.frame.width / 2, y: area.maxY - area.height * 0.18))
        FocusPolicy.show(window)
    }

    private func update() {
        model.items = model.activity ? core.activityItems(model.query) : core.paletteItems(model.query)
        model.selection = 0
    }

    func run(_ item: PaletteItem?) {
        // A disabled action does nothing; the palette stays open and its row tells why.
        guard let item = item ?? model.items[safe: model.selection], item.enabled else { return }
        close()
        core.runPaletteItem(item.id)
    }

    /// The activity list can have changed: an open list reads its rows again, and the
    /// selected pane stays selected. Equal rows change nothing, as on Linux and Windows.
    func activityChanged() {
        guard model.activity, window?.isVisible == true else { return }
        let items = core.activityItems(model.query)
        guard items != model.items else { return }
        let selected = model.items[safe: model.selection]?.id
        model.items = items
        model.selection = model.items.firstIndex { $0.id == selected } ?? 0
    }

    func windowDidResignKey(_ notification: Notification) { close() }
}

/// Borderless-looking panels still need to take keyboard focus.
private final class PalettePanel: NSPanel {
    override var canBecomeKey: Bool { true }
}

extension Array {
    subscript(safe i: Int) -> Element? { indices.contains(i) ? self[i] : nil }
}

/// `title` with the characters at the `matched` offsets (Unicode scalars, as the core counts)
/// in bold: the rows of the palette, the activity list and Insert Path.
func bolded(_ title: String, _ matched: [Int]) -> AttributedString {
    var s = AttributedString()
    let set = Set(matched)
    for (i, ch) in title.unicodeScalars.enumerated() {
        var part = AttributedString(String(ch))
        if set.contains(i) { part.inlinePresentationIntent = .stronglyEmphasized }
        s += part
    }
    return s
}

private struct PaletteView: View {
    @Bindable var model: CommandPaletteController.Model
    let query: () -> Void
    let run: (PaletteItem?) -> Void
    let close: () -> Void
    @FocusState private var focused: Bool

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
                TextField(prompt, text: $model.query)
                    .textFieldStyle(.plain)
                    .font(.title3)
                    .focused($focused)
                    .onChange(of: model.query) { query() }
                    .onSubmit { run(nil) }
                    .onKeyPress(.downArrow) { move(1) }
                    .onKeyPress(.upArrow) { move(-1) }
                    .onKeyPress(.escape) { close(); return .handled }
            }
            .padding(14)
            Divider()
            ScrollViewReader { proxy in
                List(Array(model.items.enumerated()), id: \.element.id) { index, item in
                    row(item, selected: index == model.selection)
                        .id(index)
                        .contentShape(Rectangle())
                        .onTapGesture { run(item) }
                        .listRowBackground(index == model.selection ? Color.accentColor.opacity(0.25) : Color.clear)
                }
                .listStyle(.plain)
                .onChange(of: model.selection) { proxy.scrollTo(model.selection) }
            }
        }
        .frame(width: 600, height: 380)
        .ignoresSafeArea()
        .onAppear { focused = true }
    }

    private var prompt: String {
        model.activity ? "Go to a pane" : "Run a command, switch tab, pick a profile or colour scheme"
    }

    private func move(_ delta: Int) -> KeyPress.Result {
        guard !model.items.isEmpty else { return .handled }
        model.selection = (model.selection + delta + model.items.count) % model.items.count
        return .handled
    }

    private func row(_ item: PaletteItem, selected: Bool) -> some View {
        HStack {
            Image(systemName: icon(item.kind)).foregroundStyle(.secondary).frame(width: 18)
            VStack(alignment: .leading, spacing: 1) {
                Text(bolded(item.title, item.matched))
                    .foregroundStyle(item.enabled ? Color.primary : Color(nsColor: .disabledControlTextColor))
                if !item.subtitle.isEmpty {
                    Text(item.subtitle).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                }
            }
            Spacer()
            if let shortcut = item.shortcut {
                Text(shortcut).foregroundStyle(.secondary).monospaced()
            }
        }
        .padding(.vertical, 2)
    }

    private func icon(_ kind: PyTTYPaletteKind) -> String {
        switch kind {
        case PY_TTY_PALETTE_KIND_TAB: "macwindow"
        case PY_TTY_PALETTE_KIND_PROFILE: "person.crop.square"
        case PY_TTY_PALETTE_KIND_COLOR_SCHEME: "paintpalette"
        case PY_TTY_PALETTE_KIND_PANE: "terminal"
        default: "command"
        }
    }
}
