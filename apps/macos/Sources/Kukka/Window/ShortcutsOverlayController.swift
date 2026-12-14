import AppKit
import KukkaCore
import Observation
import SwiftUI

/// The multi-column keybindings reference overlay (`show_shortcuts_overlay`, `prefix+?`):
/// a floating panel sized to 80% of the screen, centred, with active bindings grouped by
/// menu in 3 to 4 balanced columns, vertical scrolling and live search (`/` focuses the
/// search field; Escape or clicking elsewhere closes the panel).
final class ShortcutsOverlayController: NSWindowController, NSWindowDelegate {
    @Observable
    final class Model {
        var columns: [ShortcutOverlayColumn] = []
        var columnCount = 3
        var prefixLabel: String?
        var query = ""
        var prefixOnly = false
        var searchFocused = false
        var focusSearchTick = 0
    }

    let model = Model()
    private let core: Core
    private var lastWidth = 1080

    init(core: Core) {
        self.core = core
        let panel = OverlayPanel(
            contentRect: NSRect(x: 0, y: 0, width: 1080, height: 640),
            styleMask: [.titled, .fullSizeContentView],
            backing: .buffered,
            defer: false)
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
        panel.onCancel = { [weak self] in self?.close() }
        panel.onFocusSearch = { [weak self] in
            guard let self, !self.model.searchFocused else { return false }
            self.model.focusSearchTick += 1
            return true
        }
        panel.contentViewController = NSHostingController(rootView: ShortcutsOverlayView(
            model: model,
            onQuery: { [weak self] in self?.refresh() },
            close: { [weak self] in self?.close() }))
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    /// Opens centred at 80% of `parent`'s screen (or toggles closed if already visible).
    func show(over parent: NSWindow?) {
        guard let window else { return }
        if window.isVisible {
            close()
            return
        }
        let area = parent?.screen?.visibleFrame ?? parent?.frame ?? NSScreen.main?.visibleFrame
            ?? NSRect(x: 0, y: 0, width: 1440, height: 900)
        let width = max(480, (area.width * 0.80).rounded())
        let height = max(320, (area.height * 0.80).rounded())
        lastWidth = Int(width)
        model.prefixLabel = core.prefixLabel
        model.query = ""
        model.prefixOnly = false
        model.searchFocused = false
        refresh()
        model.columnCount = max(1, model.columns.count)
        let frame = NSRect(
            x: area.midX - width / 2,
            y: area.midY - height / 2,
            width: width,
            height: height)
        window.setFrame(frame, display: true)
        FocusPolicy.show(window)
    }

    private func refresh() {
        model.columns = core.shortcutsOverlay(width: lastWidth, query: model.query, prefixOnly: model.prefixOnly)
    }

    func windowDidResignKey(_ notification: Notification) { close() }
}

private final class OverlayPanel: NSPanel {
    var onCancel: (() -> Void)?
    var onFocusSearch: (() -> Bool)?
    override var canBecomeKey: Bool { true }
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if event.type == .keyDown {
            // 53 is kVK_Escape (Carbon).
            if event.keyCode == 53 {
                onCancel?()
                return true
            }
            if event.characters == "/", onFocusSearch?() == true {
                return true
            }
        }
        return super.performKeyEquivalent(with: event)
    }
}

private struct ShortcutsOverlayView: View {
    private let sideMargin: CGFloat = 18
    private let colSpacing: CGFloat = 18

    @Bindable var model: ShortcutsOverlayController.Model
    let onQuery: () -> Void
    let close: () -> Void
    @FocusState private var searchFocused: Bool

    private var subtitle: String {
        if let prefix = model.prefixLabel {
            return "Prefix: \(prefix) \u{b7} / to search \u{b7} Esc to close"
        }
        return "Prefix: Off \u{b7} / to search \u{b7} Esc to close"
    }

    var body: some View {
        VStack(spacing: 0) {
            headerBar
            Divider()
            if model.columns.isEmpty {
                Spacer()
                Text("No matching shortcuts")
                    .foregroundStyle(.secondary)
                Spacer()
            } else {
                ScrollView(.vertical) {
                    HStack(alignment: .top, spacing: colSpacing) {
                        ForEach(model.columns) { column in
                            VStack(alignment: .leading, spacing: 14) {
                                ForEach(column.groups) { group in
                                    groupView(group)
                                }
                            }
                            .frame(maxWidth: .infinity, alignment: .topLeading)
                        }
                    }
                    .padding(.horizontal, sideMargin)
                    .padding(.vertical, 14)
                }
            }
        }
        .ignoresSafeArea()
        .onChange(of: searchFocused) { _, focused in model.searchFocused = focused }
        .onChange(of: model.focusSearchTick) { _, _ in searchFocused = true }
        .onKeyPress(.escape) { close(); return .handled }
    }

    /// Header aligned to the same column grid as the body so the search input starts at the
    /// left edge of the third column.
    private var headerBar: some View {
        GeometryReader { geo in
            let cols = max(1, model.columnCount)
            let avail = max(1, geo.size.width - sideMargin * 2)
            let colW = max(80, (avail - colSpacing * CGFloat(cols - 1)) / CGFloat(cols))
            let searchCol = min(2, cols - 1)
            let titleWidth = searchCol > 0
                ? CGFloat(searchCol) * colW + CGFloat(searchCol - 1) * colSpacing
                : avail * 0.45

            HStack(spacing: colSpacing) {
                HStack(spacing: 12) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Shortcuts Overlay").font(.headline).lineLimit(1)
                        Text(subtitle).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                    }
                    Spacer(minLength: 4)
                    Toggle("Prefix only", isOn: $model.prefixOnly)
                        .toggleStyle(.checkbox)
                        .font(.callout)
                        .disabled(model.prefixLabel == nil)
                        .onChange(of: model.prefixOnly) { onQuery() }
                }
                .frame(width: titleWidth, alignment: .leading)

                HStack(spacing: 8) {
                    HStack(spacing: 6) {
                        Image(systemName: "magnifyingglass")
                            .foregroundStyle(.secondary)
                            .font(.callout)
                        TextField("Search (/)", text: $model.query)
                            .textFieldStyle(.plain)
                            .font(.callout)
                            .focused($searchFocused)
                            .onChange(of: model.query) { onQuery() }
                        if !model.query.isEmpty {
                            Button { model.query = "" } label: {
                                Image(systemName: "xmark.circle.fill")
                                    .foregroundStyle(.secondary)
                                    .font(.caption)
                            }
                            .buttonStyle(.plain)
                        }
                    }
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(
                        RoundedRectangle(cornerRadius: 6)
                            .fill(Color.primary.opacity(0.08))
                    )

                    Button(action: close) {
                        Image(systemName: "xmark.circle.fill")
                            .font(.title3)
                            .foregroundStyle(.secondary)
                    }
                    .buttonStyle(.plain)
                    .help("Close (Esc)")
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.horizontal, sideMargin)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .center)
        }
        .frame(height: 48)
    }

    private func groupView(_ group: ShortcutOverlayGroup) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(group.title)
                .font(.caption.weight(.bold))
                .textCase(.uppercase)
                .tracking(0.8)
                .foregroundStyle(Color.accentColor)
            Rectangle()
                .fill(Color.accentColor.opacity(0.32))
                .frame(height: 1)
            ForEach(group.items) { item in
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text(item.title)
                        .font(.callout)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 4)
                    VStack(alignment: .trailing, spacing: 2) {
                        ForEach(item.chords, id: \.self) { chord in
                            keyPill(chord, sequence: false)
                        }
                        ForEach(item.sequences, id: \.self) { sequence in
                            sequenceView(sequence)
                        }
                    }
                }
                .padding(.vertical, 2)
            }
        }
    }

    private func sequenceView(_ sequence: String) -> some View {
        let parts = sequence.components(separatedBy: ", ")
        return HStack(spacing: 3) {
            ForEach(Array(parts.enumerated()), id: \.offset) { _, part in
                keyPill(part, sequence: true)
            }
        }
    }

    private func keyPill(_ text: String, sequence: Bool) -> some View {
        Text(text)
            .font(.system(.caption2, design: .monospaced))
            .foregroundStyle(sequence ? Color.accentColor : Color.primary)
            .padding(.horizontal, 5)
            .padding(.vertical, 1)
            .background(
                RoundedRectangle(cornerRadius: 4)
                    .fill(sequence ? Color.accentColor.opacity(0.16) : Color.primary.opacity(0.10))
            )
    }
}
