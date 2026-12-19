import AppKit
import PyTTYModel
import SwiftUI

/// Side-by-side Dark Scheme and Light Scheme sample terminal previews, matching Linux's
/// `SchemePreview` (`apps/linux/src/ui/scheme_preview.rs`): a short sample session in each
/// scheme's resolved colours (contrast, bold-as-bright, selection, cursor) and the 16 ANSI
/// colour swatches, with "In Use" on whichever appearance is active now.
struct SchemePreviewSection: View {
    let model: SettingsModel
    var profile: String? = nil

    var body: some View {
        Section {
            SchemePreviewPanes(model: model, profile: profile)
        }
    }
}

/// The two preview panes side by side (shared by the Theme page and a profile's Appearance section).
struct SchemePreviewPanes: View {
    let model: SettingsModel
    var profile: String? = nil

    var body: some View {
        let family = model.previewFontFamily(profile: profile)
        HStack(alignment: .top, spacing: 12) {
            SchemeSampleCard(
                caption: model.isDarkAppearance ? "Dark Scheme \u{00B7} In Use" : "Dark Scheme",
                preview: model.themePreview(dark: true, profile: profile),
                fontFamily: family)
            SchemeSampleCard(
                caption: !model.isDarkAppearance ? "Light Scheme \u{00B7} In Use" : "Light Scheme",
                preview: model.themePreview(dark: false, profile: profile),
                fontFamily: family)
        }
        .padding(.vertical, 4)
    }
}

/// One preview pane: caption above, terminal sample + 16 ANSI swatches in a rounded box.
private struct SchemeSampleCard: View {
    let caption: String
    let preview: ThemePreviewInfo
    let fontFamily: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(caption)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(.primary)
            VStack(alignment: .leading, spacing: 8) {
                Text(sampleText)
                    .lineSpacing(1.5)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                VStack(alignment: .leading, spacing: 3) {
                    swatchRow(0..<8)
                    swatchRow(8..<16)
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .background(Color(rgb: preview.background), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .strokeBorder(Color(rgb: preview.foreground).opacity(0.15), lineWidth: 1)
            )
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("\(caption) preview")
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func swatchRow(_ range: Range<Int>) -> some View {
        HStack(spacing: 4) {
            ForEach(range, id: \.self) { index in
                RoundedRectangle(cornerRadius: 2, style: .continuous)
                    .fill(Color(rgb: preview.ansi[index]))
                    .overlay(
                        RoundedRectangle(cornerRadius: 2, style: .continuous)
                            .strokeBorder(Color(rgb: preview.foreground).opacity(0.15), lineWidth: 0.5)
                    )
                    .frame(width: 16, height: 10)
            }
        }
    }

    /// The exact sample session of Linux's `scheme_preview.rs`, resolved by the core.
    private var sampleText: AttributedString {
        let regular = Self.font(family: fontFamily, bold: false)
        let bold = Self.font(family: fontFamily, bold: true)
        var out = AttributedString()

        func append(_ text: String, fg: UInt32, bg: UInt32? = nil, isBold: Bool = false) {
            var run = AttributedString(text)
            run.font = isBold ? bold : regular
            run.foregroundColor = Color(rgb: fg)
            if let bg { run.backgroundColor = Color(rgb: bg) }
            out.append(run)
        }

        let fg = preview.foreground
        let ansi = preview.ansiText
        let boldAnsi = preview.boldAnsiText

        append("~/pytty", fg: boldAnsi[4], isBold: true)
        append(" $ git diff\n", fg: fg)
        append("diff --git a/hello b/hello\n", fg: fg, isBold: true)
        append("@@ -1 +1 @@\n", fg: ansi[6])
        append("-Hello, world\n", fg: ansi[1])
        append("+Hello, PyTTY!\n", fg: ansi[2])
        append("~/pytty", fg: boldAnsi[4], isBold: true)
        append(" $ ls\n", fg: fg)
        append("docs", fg: boldAnsi[4], isBold: true)
        append("  ", fg: fg)
        append("link", fg: boldAnsi[6], isBold: true)
        append("  ", fg: fg)
        append("logo.png", fg: boldAnsi[5], isBold: true)
        append("  ", fg: fg)
        append("run.sh\n", fg: boldAnsi[2], isBold: true)
        append("~/pytty", fg: boldAnsi[4], isBold: true)
        append(" $ echo ", fg: fg)
        append("selected", fg: preview.selectionFg, bg: preview.selectionBg)
        append(" ", fg: fg)
        append(" ", fg: preview.cursorFg, bg: preview.cursorBg)
        return out
    }

    private static func font(family: String?, bold: Bool) -> Font {
        let size: CGFloat = 10
        if let family, !family.isEmpty {
            let traits: NSFontTraitMask = bold ? [.boldFontMask] : []
            if let resolved = NSFontManager.shared.font(
                withFamily: family, traits: traits, weight: bold ? 9 : 5, size: size) {
                return Font(resolved)
            }
            if let named = NSFont(name: family, size: size) {
                let nsFont = bold ? NSFontManager.shared.convert(named, toHaveTrait: .boldFontMask) : named
                return Font(nsFont)
            }
        }
        return Font.system(size: size, weight: bold ? .bold : .regular, design: .monospaced)
    }
}

/// A colour scheme picker row: lists every scheme with its background and 8 normal ANSI
/// colour swatches (like Linux's `SchemePicker`), previews hovered items live in Settings,
/// and shows a "(Missing)" entry when the configured scheme is gone.
struct SchemePickerRow<Label: View>: View {
    let model: SettingsModel
    let option: ConfigOption
    @ViewBuilder let label: () -> Label

    private var dark: Bool { !(option.key.hasSuffix("light") || option.key.hasSuffix("light_theme")) }
    private var profile: String? { option.isProfileField ? model.selectedProfile : nil }
    private var selected: String { TOML.unquote(option.effective) }
    private var isMissing: Bool { !selected.isEmpty && !model.schemes.contains { $0.name == selected } }

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            LabeledContent {
                SchemePickerControl(
                    schemes: model.schemes,
                    selected: selected,
                    dark: dark,
                    accessibilityTitle: option.title,
                    onSelect: { model.set(option.key, string: $0) },
                    onHighlight: { name in
                        model.hoveredScheme = name.map { (dark: dark, profile: profile, name: $0) }
                    })
            } label: { label() }
            if isMissing {
                Text("The scheme \u{201C}\(selected)\u{201D} is missing. Pick another one.")
                    .font(.caption)
                    .foregroundStyle(.red)
            }
        }
    }
}

/// Native `NSPopUpButton` with full-colour palette swatch images on each item and
/// `NSMenuDelegate` hover notifications so highlighting an item updates the preview live.
private struct SchemePickerControl: NSViewRepresentable {
    var schemes: [ColorSchemeInfo]
    var selected: String
    var dark: Bool
    var accessibilityTitle: String
    var onSelect: (String) -> Void
    var onHighlight: (String?) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(parent: self) }

    func makeNSView(context: Context) -> NSPopUpButton {
        let button = NSPopUpButton(frame: .zero, pullsDown: false)
        button.setContentHuggingPriority(.defaultHigh, for: .horizontal)
        button.target = context.coordinator
        button.action = #selector(Coordinator.changed(_:))
        button.menu?.delegate = context.coordinator
        button.setAccessibilityLabel(accessibilityTitle)
        context.coordinator.sync(button)
        return button
    }

    func updateNSView(_ button: NSPopUpButton, context: Context) {
        context.coordinator.parent = self
        button.setAccessibilityLabel(accessibilityTitle)
        context.coordinator.sync(button)
    }

    final class Coordinator: NSObject, NSMenuDelegate {
        var parent: SchemePickerControl
        private var lastSchemes: [ColorSchemeInfo] = []
        private var lastDark: Bool?
        private var lastMissing: String?

        init(parent: SchemePickerControl) {
            self.parent = parent
        }

        func sync(_ button: NSPopUpButton) {
            let hasSelected = parent.schemes.contains { $0.name == parent.selected }
            let missing = (!parent.selected.isEmpty && !hasSelected) ? parent.selected : nil
            if lastSchemes != parent.schemes || lastDark != parent.dark || lastMissing != missing {
                lastSchemes = parent.schemes
                lastDark = parent.dark
                lastMissing = missing
                button.removeAllItems()
                guard let menu = button.menu else { return }
                for scheme in parent.schemes {
                    let item = NSMenuItem(title: scheme.title, action: nil, keyEquivalent: "")
                    item.representedObject = scheme.name
                    let swatches = scheme.swatches(dark: parent.dark)
                    item.image = SchemeSwatchImage.make(background: swatches.background, palette: swatches.palette)
                    menu.addItem(item)
                }
                if let missing {
                    let item = NSMenuItem(title: "\(missing) (Missing)", action: nil, keyEquivalent: "")
                    item.representedObject = nil
                    menu.addItem(item)
                }
            }
            if let index = parent.schemes.firstIndex(where: { $0.name == parent.selected }) {
                if button.indexOfSelectedItem != index { button.selectItem(at: index) }
            } else if missing != nil, button.numberOfItems > parent.schemes.count {
                button.selectItem(at: parent.schemes.count)
            }
        }

        @objc func changed(_ sender: NSPopUpButton) {
            parent.onHighlight(nil)
            guard let name = sender.selectedItem?.representedObject as? String else { return }
            parent.onSelect(name)
        }

        func menu(_ menu: NSMenu, willHighlight item: NSMenuItem?) {
            parent.onHighlight(item?.representedObject as? String)
        }

        func menuDidClose(_ menu: NSMenu) {
            parent.onHighlight(nil)
        }
    }
}

/// Renders a scheme's background with its 8 normal ANSI colour squares as an `NSImage` for
/// menu items (non-template, so macOS keeps the exact RGB colours).
private enum SchemeSwatchImage {
    static func make(background: UInt32, palette: [UInt32]) -> NSImage {
        let cell: CGFloat = 5
        let gap: CGFloat = 1.5
        let padX: CGFloat = 4
        let padY: CGFloat = 3
        let count = min(palette.count, 8)
        let width = padX * 2 + CGFloat(count) * cell + CGFloat(max(count - 1, 0)) * gap
        let height = padY * 2 + 8
        let size = NSSize(width: width, height: height)
        let image = NSImage(size: size, flipped: false) { rect in
            let bgRect = rect.insetBy(dx: 0.5, dy: 0.5)
            let bgPath = NSBezierPath(roundedRect: bgRect, xRadius: 3, yRadius: 3)
            NSColor(rgb: background).setFill()
            bgPath.fill()
            NSColor.labelColor.withAlphaComponent(0.22).setStroke()
            bgPath.lineWidth = 0.75
            bgPath.stroke()
            for i in 0..<count {
                let x = padX + CGFloat(i) * (cell + gap)
                let swatchRect = NSRect(x: x, y: padY, width: cell, height: 8)
                NSColor(rgb: palette[i]).setFill()
                NSBezierPath(roundedRect: swatchRect, xRadius: 1, yRadius: 1).fill()
            }
            return true
        }
        image.isTemplate = false
        return image
    }
}

/// Shown on the Theme page when `default_profile` sets its own `dark_theme`, `light_theme`,
/// or `colors`, which silently replace the general `[theme]` schemes in terminals using that
/// profile (common after importing from iTerm2).
struct ProfileThemeOverridesSection: View {
    let model: SettingsModel

    var body: some View {
        if let profile = model.defaultProfileName, !model.defaultProfileThemeOverrides.isEmpty {
            Section {
                ForEach(model.defaultProfileThemeOverrides) { option in
                    LabeledContent {
                        Text(displayValue(for: option))
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                        Button("Remove") { model.set(option.key, "") }
                            .accessibilityLabel("Remove \(option.key)")
                    } label: {
                        Text(option.title)
                    }
                }
                HStack {
                    Button("Use These Schemes") { model.clearDefaultProfileThemeOverrides() }
                    Spacer()
                    Button("Edit Profile \u{201C}\(profile)\u{201D}\u{2026}") { model.openProfile(profile) }
                }
            } header: {
                Label("Overridden by Default Profile \u{201C}\(profile)\u{201D}", systemImage: "exclamationmark.triangle.fill")
                    .foregroundStyle(.orange)
            } footer: {
                Text("Terminals using your default profile \u{201C}\(profile)\u{201D} use these settings instead of the schemes on this page. Remove them to use the schemes here, or change them on the Profiles page.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
    }

    private func displayValue(for option: ConfigOption) -> String {
        let raw = TOML.unquote(option.value)
        if option.key.hasSuffix(".dark_theme") || option.key.hasSuffix(".light_theme") {
            return model.schemeTitle(raw)
        }
        return raw
    }
}

private extension NSColor {
    convenience init(rgb: UInt32) {
        self.init(
            srgbRed: CGFloat(rgb >> 16 & 0xff) / 255,
            green: CGFloat(rgb >> 8 & 0xff) / 255,
            blue: CGFloat(rgb & 0xff) / 255,
            alpha: 1)
    }
}

private extension Color {
    init(rgb: UInt32) {
        self.init(nsColor: NSColor(rgb: rgb))
    }
}
