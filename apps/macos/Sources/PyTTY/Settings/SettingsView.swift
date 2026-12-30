import AppKit
import PyTTYCore
import PyTTYModel
import SwiftUI

/// One Settings pane: one or more config sections (and any inline entry lists) as a grouped
/// form, with "Open Config File" at the bottom. The config problems are on the Problems page.
struct SettingsSectionView: View {
    let model: SettingsModel
    let pageID: String
    @State private var confirmResetAll = false
    @State private var resetError: String?

    private var page: SettingsModel.Page? {
        model.pages.first { $0.id == pageID }
    }

    var body: some View {
        ScrollViewReader { proxy in
            form
                // The Problems page or the search led to a row of this page.
                .onChange(of: model.reveals, initial: true) {
                    guard let key = model.revealed, containsOption(key) else { return }
                    DispatchQueue.main.async { withAnimation { proxy.scrollTo(key, anchor: .center) } }
                }
        }
    }

    private func containsOption(_ key: String) -> Bool {
        if SettingsModel.optionPages[key] == pageID { return true }
        return page?.groups.contains { $0.options.contains { $0.key == key } } ?? false
    }

    private func entryAnchor(_ kind: EntryKind) -> String {
        switch kind {
        case .trigger: return "triggers"
        case .machine: return "machines"
        case .linkRule: return "links.rules"
        case .linkOpen: return "links.open"
        }
    }

    private var form: some View {
        let groups = page?.groups ?? []
        let entries = page?.entries ?? []
        let showGroupHeaders = groups.count > 1 || !entries.isEmpty
        return Form {
            ForEach(groups) { group in
                if group.id == "theme" {
                    SchemePreviewSection(model: model)
                    ProfileThemeOverridesSection(model: model)
                }
                Section {
                    ForEach(group.options) { option in
                        OptionRow(model: model, option: option).id(option.key)
                    }
                } header: {
                    if showGroupHeaders {
                        Text(group.title)
                    }
                }
                // The colours of the file win over the schemes of this page.
                if group.id == "theme" {
                    ColorOverridesSection(model: model, options: model.colorOverrides)
                }
            }
            ForEach(entries, id: \.rawValue) { kind in
                EntriesSection(model: model, kind: kind, showTitle: true)
                    .id(entryAnchor(kind))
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
                if pageID == "terminal" {
                    HStack {
                        if let resetError {
                            Text(resetError).font(.caption).foregroundStyle(.red)
                        }
                        Spacer()
                        Button("Reset All Settings to Defaults\u{2026}", role: .destructive) {
                            confirmResetAll = true
                        }
                    }
                }
            } footer: {
                Text("Every option is in the config file; changes there apply as soon as it is saved.")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
        .frame(minWidth: 520, idealWidth: 560, minHeight: 360)
        .alert("Reset All Settings to Defaults?", isPresented: $confirmResetAll) {
            Button("Reset All", role: .destructive) { resetError = model.resetAllSettings() }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("All settings, profiles, triggers, link rules, and keybindings in config.toml will be replaced with defaults. Custom colour scheme files in themes/ are kept. This cannot be undone.")
        }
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
            if option.key == "hotkey.shortcut", let problem = model.hotkeyProblem {
                Text(problem).font(.caption).foregroundStyle(.red)
            }
            if option.key == "keys.prefix" {
                Text("Delete in the recorder turns the prefix and its key sequences off.")
                    .font(.caption).foregroundStyle(.secondary)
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
        case PYTTY_OPTION_KIND_BOOL:
            Toggle(isOn: Binding(get: { option.effective == "true" }, set: { model.set(option.key, bool: $0) })) { label }
        case PYTTY_OPTION_KIND_INTEGER, PYTTY_OPTION_KIND_FLOAT:
            NumberRow(model: model, option: option) { label }
        case PYTTY_OPTION_KIND_CHOICE:
            Picker(selection: Binding(get: { TOML.unquote(option.effective) }, set: { model.set(option.key, string: $0) })) {
                ForEach(option.choices, id: \.value) { Text($0.label).tag($0.value) }
            } label: { label }
        case PYTTY_OPTION_KIND_COLOR_SCHEME:
            SchemePickerRow(model: model, option: option) { label }
        case PYTTY_OPTION_KIND_FONT_FAMILY:
            Picker(selection: Binding(get: { TOML.unquote(option.value) }, set: { model.set(option.key, string: $0) })) {
                Text(option.isProfileField ? "General Setting" : "System Monospaced").tag("")
                ForEach(SettingsModel.monospacedFamilies, id: \.self) { Text($0).tag($0) }
            } label: { label }
        case PYTTY_OPTION_KIND_COLOR:
            ColorRow(model: model, option: option) { label }
        case PYTTY_OPTION_KIND_SHORTCUT:
            LabeledContent {
                // Delete clears: an empty string turns the shortcut off (no key: the default).
                ShortcutRecorder(shortcut: TOML.unquote(option.effective)) { model.set(option.key, TOML.quote($0)) }
                    .frame(width: 180, height: 24)
            } label: { label }
        case PYTTY_OPTION_KIND_PERCENT_OR_COUNT:
            ExtentRow(model: model, option: option) { label }
        case PYTTY_OPTION_KIND_TEXT where option.key == editorKey:
            EditorRow(model: model, option: option) { label }
        case PYTTY_OPTION_KIND_TEXT:
            TextRow(model: model, option: option) { label }
        case PYTTY_OPTION_KIND_PROFILE:
            ProfileRow(model: model, option: option) { label }
        case PYTTY_OPTION_KIND_TEXT_LIST:
            ListRow(model: model, option: option) { label }
        case PYTTY_OPTION_KIND_ENVIRONMENT:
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
        let integer = option.kind == PYTTY_OPTION_KIND_INTEGER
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
/// default of the core (80 %, 100 % at Full Screen); Reset writes the empty value.
private struct ExtentRow<Label: View>: View {
    let model: SettingsModel
    let option: ConfigOption
    @ViewBuilder let label: () -> Label

    /// What the row shows: the value, or the default when it is not set.
    private var shown: Extent {
        Extent(literal: option.effective) ?? Extent(number: 80, isPercent: true)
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

/// `links.editor`: System Default, the installed editors and Custom Command
/// (`ProgramPicker`). A custom command, typed or chosen with "Choose…", is written only when
/// its program can run; else the reason shows under the field.
private struct EditorRow<Label: View>: View {
    let model: SettingsModel
    let option: ConfigOption
    @ViewBuilder let label: () -> Label
    @State private var choices: [EditorChoice] = []
    @State private var text = ""
    /// Custom Command is selected, and no custom command is written yet.
    @State private var editing = false
    @State private var problem: String?

    /// The command in effect; empty for the system's handler.
    private var command: String { TOML.unquote(option.value).trimmingCharacters(in: .whitespaces) }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            ProgramPicker(
                emptyTitle: "System Default",
                programs: choices.map { (name: $0.name ?? $0.command, command: $0.command) },
                command: command, text: $text, custom: $editing,
                message: "Choose the program of the editor.",
                select: { select($0) }, submit: { apply(text, inTerminal: nil) }, choose: { choose($0) }
            ) { label() }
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
        let isKnown = command.isEmpty || choices.contains { $0.command == command }
        problem = isKnown ? nil : Core.editorProblem(command)
    }

    private func select(_ command: String) {
        let choice = choices.first { $0.command == command }
        write(command, inTerminal: choice?.inTerminal ?? false)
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

    /// A known editor's program, or its app bundle, gives the command of that editor.
    private func choose(_ path: String) {
        guard let choice = Core.editor(forProgram: path) else { return }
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
