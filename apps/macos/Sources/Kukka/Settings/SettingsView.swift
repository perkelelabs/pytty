import AppKit
import KukkaCore
import KukkaModel
import SwiftUI

/// One Settings pane: the options of one config section as a grouped form, with
/// "Open Config File" at the bottom. The config problems are on the Problems page.
struct SettingsSectionView: View {
    let model: SettingsModel
    let sectionID: String

    var body: some View {
        ScrollViewReader { proxy in
            form
                // The Problems page led to a row of this page.
                .onChange(of: model.revealed, initial: true) { _, key in
                    guard let key, model.option(key)?.section == sectionID else { return }
                    DispatchQueue.main.async { withAnimation { proxy.scrollTo(key, anchor: .center) } }
                }
        }
    }

    private var form: some View {
        Form {
            if let section = model.sections.first(where: { $0.id == sectionID }) {
                Section {
                    ForEach(section.options) { option in
                        OptionRow(model: model, option: option).id(option.key)
                    }
                }
            }
            // The colours of the file win over the schemes of this page.
            if sectionID == "theme" {
                ColorOverridesSection(model: model, options: model.colorOverrides)
            }
            Section {
                HStack {
                    Text(model.configPath.map { ($0 as NSString).abbreviatingWithTildeInPath } ?? "No config file")
                        .font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                    Spacer()
                    if Core.iTerm2Available {
                        Button("Import from iTerm2\u{2026}") { AppDelegate.shared.importFromITerm2(nil) }
                    }
                    Button("Open Config File") { model.openConfigFile() }
                }
            } footer: {
                Text("Every option is in the config file; changes there apply as soon as it is saved.")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
        .frame(minWidth: 520, idealWidth: 560, minHeight: 360)
    }
}

/// The colours that the config file sets (`colors`, `dark_colors`, `light_colors`, or those of
/// a profile), each with a Remove button. They win over the colour schemes, so this tells the
/// user why a scheme does not change a colour. Nothing when the file sets none.
struct ColorOverridesSection: View {
    let model: SettingsModel
    let options: [ConfigOption]

    var body: some View {
        if !options.isEmpty {
            Section {
                ForEach(options) { option in
                    LabeledContent {
                        Text(TOML.unquote(option.value)).foregroundStyle(.secondary).textSelection(.enabled)
                        Button("Remove") { model.set(option.key, "") }
                            .accessibilityLabel("Remove \(option.key)")
                    } label: {
                        Text(option.isProfileField ? option.title : "\(option.sectionTitle): \(option.title)")
                    }
                }
            } header: {
                Text("Colors Set in config.toml")
            } footer: {
                Text("These colors replace the colors of the color schemes. Remove one to use the color of the scheme.")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
    }
}

/// `links.editor` has its own row (`EditorRow`), which also sets `links.editor_in_terminal`.
private let editorKey = "links.editor"
private let editorInTerminalKey = "links.editor_in_terminal"

/// The control for one option, chosen by its kind in the schema (the editor has its own).
/// The Profiles page uses it for the fields of a profile too.
struct OptionRow: View {
    let model: SettingsModel
    let option: ConfigOption

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            control
            if let message = model.rejection(for: option.key) {
                Text(message).font(.caption).foregroundStyle(.red)
            }
            if option.kind == KUKKA_OPTION_KIND_SHORTCUT, let problem = model.hotkeyProblem {
                Text(problem).font(.caption).foregroundStyle(.red)
            }
        }
        .help(option.help)
    }

    private var label: some View {
        VStack(alignment: .leading, spacing: 1) {
            Text(option.title)
            // The schema's help uses Markdown code spans.
            Text(LocalizedStringKey(option.help)).font(.caption).foregroundStyle(.secondary).lineLimit(2)
        }
    }

    @ViewBuilder private var control: some View {
        switch option.kind {
        case KUKKA_OPTION_KIND_BOOL:
            Toggle(isOn: Binding(get: { option.effective == "true" }, set: { model.set(option.key, bool: $0) })) { label }
        case KUKKA_OPTION_KIND_INTEGER, KUKKA_OPTION_KIND_FLOAT:
            NumberRow(model: model, option: option) { label }
        case KUKKA_OPTION_KIND_CHOICE:
            Picker(selection: Binding(get: { TOML.unquote(option.effective) }, set: { model.set(option.key, string: $0) })) {
                ForEach(option.choices, id: \.value) { Text($0.label).tag($0.value) }
            } label: { label }
        case KUKKA_OPTION_KIND_COLOR_SCHEME:
            let light = option.key.hasSuffix("light") || option.key.hasSuffix("light_theme")
            Picker(selection: Binding(get: { TOML.unquote(option.effective) }, set: { model.set(option.key, string: $0) })) {
                ForEach(model.schemes.filter { $0.dark != light }, id: \.name) { Text($0.title).tag($0.name) }
            } label: { label }
        case KUKKA_OPTION_KIND_FONT_FAMILY:
            Picker(selection: Binding(get: { TOML.unquote(option.value) }, set: { model.set(option.key, string: $0) })) {
                Text(option.isProfileField ? "General Setting" : "System Monospaced").tag("")
                ForEach(SettingsModel.monospacedFamilies, id: \.self) { Text($0).tag($0) }
            } label: { label }
        case KUKKA_OPTION_KIND_COLOR:
            ColorRow(model: model, option: option) { label }
        case KUKKA_OPTION_KIND_SHORTCUT:
            LabeledContent {
                // Delete clears: an empty string turns the shortcut off (no key: the default).
                ShortcutRecorder(shortcut: TOML.unquote(option.effective)) { model.set(option.key, TOML.quote($0)) }
                    .frame(width: 180, height: 24)
            } label: { label }
        case KUKKA_OPTION_KIND_PERCENT_OR_COUNT:
            ExtentRow(model: model, option: option) { label }
        case KUKKA_OPTION_KIND_TEXT where option.key == editorKey:
            EditorRow(model: model, option: option) { label }
        case KUKKA_OPTION_KIND_TEXT:
            TextRow(model: model, option: option) { label }
        case KUKKA_OPTION_KIND_PROFILE:
            ProfileRow(model: model, option: option) { label }
        case KUKKA_OPTION_KIND_TEXT_LIST:
            ListRow(model: model, option: option) { label }
        case KUKKA_OPTION_KIND_ENVIRONMENT:
            EnvironmentRow(model: model, option: option) { label }
        default:
            // Colour lists and tables: no page edits them (the colours come from the schemes).
            label
        }
    }
}

/// A profile option: "None" and the profiles of the config file from the core's `choices`,
/// never free text. A name that no profile has is the core's last choice, "(Missing)";
/// selecting it writes nothing, because `set` skips the value in effect. The core's note
/// tells what to do when there is no profile or the profile is missing, and "Manage
/// Profiles" opens the Profiles page, the one place where profiles are made.
private struct ProfileRow<Label: View>: View {
    let model: SettingsModel
    let option: ConfigOption
    @ViewBuilder let label: () -> Label

    var body: some View {
        Picker(selection: Binding(get: { TOML.unquote(option.value) }, set: { model.set(option.key, string: $0) })) {
            ForEach(option.choices, id: \.value) { Text($0.label).tag($0.value) }
        } label: { label() }
        HStack(alignment: .top) {
            Text(option.note)
                .font(.caption)
                .foregroundStyle(option.missing ? Color.red : Color.secondary)
            Spacer()
            Button("Manage Profiles\u{2026}") { model.showProfiles() }
                .controlSize(.small)
        }
    }
}

private struct NumberRow<Label: View>: View {
    let model: SettingsModel
    let option: ConfigOption
    @ViewBuilder let label: () -> Label

    var body: some View {
        let integer = option.kind == KUKKA_OPTION_KIND_INTEGER
        let value = Binding<Double>(
            get: { Double(option.effective) ?? option.min },
            set: { model.set(option.key, number: min(max($0, option.min), option.max), integer: integer) })
        if !integer, option.max - option.min <= 1 {
            // Fractions (opacity): a slider.
            LabeledContent {
                Slider(value: value, in: option.min...option.max).frame(width: 200)
                Text(String(format: "%.2f", value.wrappedValue)).monospacedDigit().frame(width: 40)
            } label: { label() }
        } else {
            LabeledContent {
                TextField("", value: value, format: .number).frame(width: 70).multilineTextAlignment(.trailing)
                Stepper("", value: value, in: option.min...option.max, step: integer ? 1 : 0.5).labelsHidden()
            } label: { label() }
        }
    }
}

/// `PERCENT_OR_COUNT` (`hotkey.height`, `hotkey.width`): a number and a unit, "%" or the
/// option's unit ("rows", "columns"). A percentage is written as a TOML string (`"40%"`,
/// 10 to 100), a count as a bare integer (1 to 1000). A row that is not set shows the
/// default, which follows Position; Reset writes the empty value.
private struct ExtentRow<Label: View>: View {
    let model: SettingsModel
    let option: ConfigOption
    @ViewBuilder let label: () -> Label

    /// What the row shows: the value, or the default when it is not set.
    private var shown: Extent {
        Extent(literal: option.effective) ?? Extent(number: 40, isPercent: true)
    }

    var body: some View {
        let number = Binding<Int>(
            get: { shown.number },
            set: { model.set(option.key, Extent(number: $0, isPercent: shown.isPercent).literal) })
        let percent = Binding<Bool>(
            get: { shown.isPercent },
            set: { model.set(option.key, Extent(number: shown.number, isPercent: $0).literal) })
        LabeledContent {
            if !option.value.isEmpty {
                Button("Reset") { model.set(option.key, "") }.controlSize(.small)
            }
            TextField("", value: number, format: .number.grouping(.never))
                .frame(width: 60).multilineTextAlignment(.trailing)
            Picker("", selection: percent) {
                Text("%").tag(true)
                Text(option.unit).tag(false)
            }.labelsHidden().frame(width: 90)
        } label: { label() }
    }
}

private struct TextRow<Label: View>: View {
    let model: SettingsModel
    let option: ConfigOption
    @ViewBuilder let label: () -> Label
    @State private var text = ""

    var body: some View {
        LabeledContent {
            TextField(placeholder, text: $text)
                .textFieldStyle(.roundedBorder)
                .frame(width: 220)
                .onSubmit { model.set(option.key, string: text) }
        } label: { label() }
        .onAppear { text = TOML.unquote(option.value) }
        // A reset, or a change in the file.
        .onChange(of: option.value) { text = TOML.unquote(option.value) }
    }

    /// The value that an empty field gives: the default, or for a field of a profile the
    /// general setting.
    private var placeholder: String {
        let general = TOML.unquote(option.defaultValue)
        switch (option.isProfileField, general.isEmpty) {
        case (true, true): return "Not set"
        case (true, false): return "Not set: \(general)"
        case (false, true): return "Default"
        case (false, false): return general
        }
    }
}

/// `links.editor`: System Default, the installed editors and Custom Command. The field
/// shows the command of the choice. A custom command, typed or chosen with "Choose…", is
/// written only when its program can run; else the reason shows under the field.
private struct EditorRow<Label: View>: View {
    let model: SettingsModel
    let option: ConfigOption
    @ViewBuilder let label: () -> Label
    @State private var choices: [EditorChoice] = []
    @State private var text = ""
    /// Custom Command is selected, and no custom command is written yet.
    @State private var editing = false
    @State private var problem: String?

    /// The tag of Custom Command: never a command, which cannot hold a NUL.
    private static var customTag: String { "\u{0}custom" }

    /// The command in effect; empty for the system's handler.
    private var command: String { TOML.unquote(option.value).trimmingCharacters(in: .whitespaces) }

    private var isKnown: Bool { command.isEmpty || choices.contains { $0.command == command } }

    var body: some View {
        let selection = Binding<String>(
            get: { editing || !isKnown ? Self.customTag : command },
            set: { select($0) })
        VStack(alignment: .leading, spacing: 4) {
            Picker(selection: selection) {
                Text("System Default").tag("")
                ForEach(choices, id: \.command) { choice in
                    Text(choice.name ?? choice.command).tag(choice.command)
                }
                Text("Custom Command").tag(Self.customTag)
            } label: { label() }
            if !selection.wrappedValue.isEmpty {
                HStack {
                    TextField("Command", text: $text)
                        .textFieldStyle(.roundedBorder)
                        .onSubmit { apply(text, inTerminal: nil) }
                    Button("Choose\u{2026}") { choose() }
                }
            }
            if let problem {
                Text(problem).font(.caption).foregroundStyle(.red)
            }
        }
        .onAppear {
            choices = Core.installedEditors()
            showCommand()
        }
        .onChange(of: option.value) { showCommand() }
    }

    /// Shows the command of the config, and why it cannot run when it is no known editor.
    private func showCommand() {
        text = command
        editing = false
        problem = isKnown ? nil : Core.editorProblem(command)
    }

    private func select(_ tag: String) {
        if tag == Self.customTag {
            editing = true
            return
        }
        let choice = choices.first { $0.command == tag }
        write(tag, inTerminal: choice?.inTerminal ?? false)
    }

    /// Writes `command` when its program can run, else shows why not.
    private func apply(_ command: String, inTerminal: Bool?) {
        let command = command.trimmingCharacters(in: .whitespaces)
        if let problem = Core.editorProblem(command) {
            self.problem = problem
            return
        }
        write(command, inTerminal: inTerminal)
    }

    /// Writes `links.editor`, and `links.editor_in_terminal` when it is not nil (off is the
    /// default, which is not written). The new value shows through `onChange`.
    private func write(_ command: String, inTerminal: Bool?) {
        editing = false
        problem = nil
        model.set(option.key, string: command)
        if let inTerminal { model.set(editorInTerminalKey, inTerminal ? "true" : "") }
    }

    /// A program from the Open panel. A known editor's program, or its app bundle, gives
    /// the command of that editor.
    private func choose() {
        let panel = NSOpenPanel()
        panel.message = "Choose the program of the editor."
        panel.prompt = "Choose"
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        var url: URL?
        #if DEBUG || KUKKA_AUTOMATION
        url = DebugAutomation.chosenFile.take()
        #endif
        if url == nil, panel.runModal() == .OK { url = panel.url }
        guard let url, let choice = Core.editor(forProgram: url.path) else { return }
        text = choice.command
        editing = true
        apply(choice.command, inTerminal: choice.name == nil ? nil : choice.inTerminal)
    }
}

private struct ColorRow<Label: View>: View {
    let model: SettingsModel
    let option: ConfigOption
    @ViewBuilder let label: () -> Label

    var body: some View {
        LabeledContent {
            if model.isSet(option) {
                Button("Reset") { model.set(option.key, "") }.controlSize(.small)
            }
            ColorPicker("", selection: Binding(
                get: { Color(nsColor: NSColor(hex: TOML.unquote(option.effective)) ?? .clear) },
                set: { model.set(option.key, string: NSColor($0).hex) }),
                supportsOpacity: false).labelsHidden()
        } label: { label() }
    }
}

extension NSColor {
    /// `#rrggbb` / `#rgb`.
    convenience init?(hex: String) {
        var s = hex.trimmingCharacters(in: .whitespaces)
        guard s.hasPrefix("#") else { return nil }
        s.removeFirst()
        if s.count == 3 { s = s.map { "\($0)\($0)" }.joined() }
        guard s.count == 6, let v = UInt32(s, radix: 16) else { return nil }
        self.init(srgbRed: CGFloat(v >> 16 & 0xff) / 255, green: CGFloat(v >> 8 & 0xff) / 255,
                  blue: CGFloat(v & 0xff) / 255, alpha: 1)
    }

    var hex: String {
        let c = usingColorSpace(.sRGB) ?? self
        func byte(_ x: CGFloat) -> Int { Int((x * 255).rounded()) }
        return String(format: "#%02x%02x%02x", byte(c.redComponent), byte(c.greenComponent), byte(c.blueComponent))
    }
}
