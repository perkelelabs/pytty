import AppKit
import KukkaCore
import Observation
import SwiftUI

/// The multi-column keybindings reference overlay (`show_shortcuts_overlay`, `prefix+?`):
/// a floating panel sized to 80% of the screen, centred, with active bindings grouped by
/// menu in 3 to 4 balanced columns and vertical scrolling. Escape or clicking elsewhere
/// closes it.
final class ShortcutsOverlayController: NSWindowController, NSWindowDelegate {
    @Observable
    final class Model {
        var columns: [ShortcutOverlayColumn] = []
        var prefixLabel: String?
    }

    let model = Model()
    private let core: Core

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
        panel.contentViewController = NSHostingController(rootView: ShortcutsOverlayView(
            model: model, close: { [weak self] in self?.close() }))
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
        model.prefixLabel = core.prefixLabel
        model.columns = core.shortcutsOverlay(width: Int(width))
        let frame = NSRect(
            x: area.midX - width / 2,
            y: area.midY - height / 2,
            width: width,
            height: height)
        window.setFrame(frame, display: true)
        FocusPolicy.show(window)
    }

    func windowDidResignKey(_ notification: Notification) { close() }
}

private final class OverlayPanel: NSPanel {
    var onCancel: (() -> Void)?
    override var canBecomeKey: Bool { true }
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        // 53 is kVK_Escape (Carbon).
        if event.type == .keyDown, event.keyCode == 53 {
            onCancel?()
            return true
        }
        return super.performKeyEquivalent(with: event)
    }
}

private struct ShortcutsOverlayView: View {
    @Bindable var model: ShortcutsOverlayController.Model
    let close: () -> Void

    private var subtitle: String {
        if let prefix = model.prefixLabel {
            return "Prefix: \(prefix) \u{b7} Esc to close"
        }
        return "Prefix: Off \u{b7} Esc to close"
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Shortcuts Overlay").font(.headline)
                    Text(subtitle).font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                Button(action: close) {
                    Image(systemName: "xmark.circle.fill")
                        .font(.title3)
                        .foregroundStyle(.secondary)
                }
                .buttonStyle(.plain)
                .help("Close (Esc)")
            }
            .padding(.horizontal, 18)
            .padding(.vertical, 12)
            Divider()
            ScrollView(.vertical) {
                HStack(alignment: .top, spacing: 18) {
                    ForEach(model.columns) { column in
                        VStack(alignment: .leading, spacing: 14) {
                            ForEach(column.groups) { group in
                                groupView(group)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .topLeading)
                    }
                }
                .padding(.horizontal, 18)
                .padding(.vertical, 14)
            }
        }
        .ignoresSafeArea()
        .onKeyPress(.escape) { close(); return .handled }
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
