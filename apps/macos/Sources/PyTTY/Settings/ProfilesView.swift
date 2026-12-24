import AppKit
import PyTTYCore
import SwiftUI

/// The Profiles page, the one place where profiles are made and edited: a picker of the
/// profiles with New, Rename, Duplicate and Delete, then the fields of the selected profile
/// with the rows of the other pages (`OptionRow`). A field that the profile does not set
/// shows the general setting, and "Reset" removes a set field from the profile.
struct ProfilesView: View {
    let model: SettingsModel
    /// The name sheet that is open.
    @State private var naming: ProfileNaming?
    /// The profile that the delete question is about.
    @State private var deleting: String?
    /// The profile that the reset question is about.
    @State private var resetting: String?
    /// Why the last action failed.
    @State private var error: String?

    var body: some View {
        Form {
            Section {
                Text(Core.profilesDescription)
                    .font(.callout).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                if model.profiles.isEmpty {
                    Text("There are no profiles yet. New Profile makes one: it uses the general settings until you change them.")
                        .font(.callout)
                        .fixedSize(horizontal: false, vertical: true)
                } else {
                    Picker("Profile", selection: Binding(
                        get: { model.selectedProfile ?? "" },
                        set: { model.selectProfile($0) })) {
                        ForEach(model.profiles, id: \.name) { profile in
                            Text(profile.summary.isEmpty ? profile.name : "\(profile.name) (\(profile.summary))")
                                .tag(profile.name)
                        }
                    }
                }
                HStack {
                    Button("New Profile\u{2026}") { naming = .new }
                    if let name = model.selectedProfile {
                        Button("Rename\u{2026}") { naming = .rename(name) }
                        Button("Duplicate\u{2026}") { naming = .duplicate(name) }
                        Button("Reset to General Settings\u{2026}") { resetting = name }
                        Spacer()
                        Button("Delete\u{2026}", role: .destructive) { deleting = name }
                    }
                }
                if let error {
                    Text(error).font(.caption).foregroundStyle(.red)
                }
            }
            ForEach(groups, id: \.id) { group in
                Section(group.title) {
                    if group.id == "appearance", let profile = model.selectedProfile {
                        SchemePreviewPanes(model: model, profile: profile)
                    }
                    ForEach(group.options) { option in
                        HStack {
                            OptionRow(model: model, option: option)
                            // A colour row has its own Reset.
                            if model.isSet(option), option.kind != PY_TTY_OPTION_KIND_COLOR {
                                Button("Reset") { model.set(option.key, "") }
                                    .controlSize(.small)
                                    .help("Reset to the general setting")
                            }
                        }
                    }
                }
            }
            ColorOverridesSection(model: model, options: model.profileColorOverrides)
            if let name = model.selectedProfile {
                ProfileRulesSection(model: model)
                SendBindingsSection(model: model, profile: name, error: $error)
                Section {
                    HStack {
                        Text("A setting that this profile does not set uses the general setting.")
                            .font(.caption).foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                        Spacer()
                        Button("Open Config File") { model.openConfigFile() }
                    }
                }
            }
        }
        .formStyle(.grouped)
        .frame(minWidth: 520, idealWidth: 560, minHeight: 360)
        .sheet(isPresented: Binding(get: { naming != nil }, set: { if !$0 { naming = nil } })) {
            if let naming {
                NameSheet(model: model, naming: naming) { error = $0 }
            }
        }
        .alert(
            deleting.map { "Delete \u{201C}\($0)\u{201D}?" } ?? "",
            isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }),
            presenting: deleting
        ) { name in
            Button("Delete", role: .destructive) { error = model.deleteProfile(name) }
            Button("Cancel", role: .cancel) {}
        } message: { name in
            Text(model.profileDeleteText(name))
        }
        .alert(
            resetting.map { "Reset \u{201C}\($0)\u{201D} to General Settings?" } ?? "",
            isPresented: Binding(get: { resetting != nil }, set: { if !$0 { resetting = nil } }),
            presenting: resetting
        ) { name in
            Button("Reset Profile", role: .destructive) { error = model.resetProfile(name) }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("All field overrides, automatic switching rules, and per-profile keybindings will be cleared. The profile name stays intact and inherits the general settings.")
        }
    }

    /// The fields of the selected profile by their group (`section` of the core).
    private var groups: [FieldGroup] {
        var groups: [FieldGroup] = []
        for option in model.profileOptions {
            if let index = groups.firstIndex(where: { $0.id == option.section }) {
                groups[index].options.append(option)
            } else {
                groups.append(FieldGroup(id: option.section, title: option.sectionTitle, options: [option]))
            }
        }
        return groups
    }
}

private struct FieldGroup {
    var id: String
    var title: String
    var options: [ConfigOption]
}

/// What the name sheet does.
private enum ProfileNaming {
    case new
    case rename(String)
    case duplicate(String)

    /// The profile being renamed: it can keep its name in another case.
    var renaming: String? {
        if case .rename(let name) = self { return name }
        return nil
    }

    var title: String {
        switch self {
        case .new: return "New Profile"
        case .rename(let name): return "Rename \u{201C}\(name)\u{201D}"
        case .duplicate(let name): return "Duplicate \u{201C}\(name)\u{201D}"
        }
    }

    var message: String {
        switch self {
        case .new:
            return "A new profile has no settings of its own: it uses the general settings until you change them."
        case .rename:
            return "The default profile, the hotkey window and the triggers that use the profile get the new name too."
        case .duplicate:
            return "The copy gets the settings and the automatic switching rules of the profile."
        }
    }

    var action: String {
        switch self {
        case .new: return "Create"
        case .rename: return "Rename"
        case .duplicate: return "Duplicate"
        }
    }

    func suggestion(_ model: SettingsModel) -> String {
        switch self {
        case .new: return model.freeProfileName("New Profile")
        case .rename(let name): return name
        case .duplicate(let name): return model.freeProfileName("\(name) Copy")
        }
    }

    /// Runs the action; the error message on failure.
    func run(_ model: SettingsModel, name: String) -> String? {
        switch self {
        case .new: return model.createProfile(name)
        case .rename(let old): return old == name ? nil : model.renameProfile(old, to: name)
        case .duplicate(let source): return model.duplicateProfile(source, as: name)
        }
    }
}

/// Asks for a profile name and checks it at each key press: "Create" (or "Rename",
/// "Duplicate") is enabled only for a name that the core accepts.
private struct NameSheet: View {
    let model: SettingsModel
    let naming: ProfileNaming
    let done: (String?) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var name = ""

    private var trimmed: String { name.trimmingCharacters(in: .whitespaces) }
    private var problem: String? { model.checkProfileName(trimmed, renaming: naming.renaming) }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(naming.title).font(.headline)
            Text(naming.message)
                .font(.callout).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            TextField("Name", text: $name)
                .textFieldStyle(.roundedBorder)
                .onSubmit(apply)
            if let problem {
                Text(problem).font(.caption).foregroundStyle(.red)
            }
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button(naming.action, action: apply)
                    .keyboardShortcut(.defaultAction)
                    .disabled(problem != nil)
            }
        }
        .padding(20)
        .frame(width: 380)
        .onAppear { name = naming.suggestion(model) }
    }

    private func apply() {
        guard problem == nil else { return }
        done(naming.run(model, name: trimmed))
        dismiss()
    }
}

/// The automatic switching rules of the selected profile (its `when` list): a rule has a host,
/// a user, a directory and a program. All rules are written when a field is submitted or a
/// rule is removed; a rule with no field is not written. The core checks the patterns.
private struct ProfileRulesSection: View {
    let model: SettingsModel
    /// A rule has an identity of its own, so a removed rule does not give its text to the next.
    private struct Row: Identifiable {
        let id = UUID()
        var rule: ProfileRuleInfo
    }

    @State private var rows: [Row] = []
    @State private var error: String?

    var body: some View {
        Section {
            Text("A terminal switches to this profile while one of these rules matches, and back when none matches. All fields of a rule must match; empty fields match everything; * matches any text.")
                .font(.callout).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            ForEach($rows) { $row in
                let number = (rows.firstIndex { $0.id == row.id } ?? 0) + 1
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text("Rule \(number)").font(.headline)
                        Spacer()
                        Button {
                            rows.removeAll { $0.id == row.id }
                            write()
                        } label: {
                            Image(systemName: "trash")
                        }
                        .buttonStyle(.borderless)
                        .help("Remove Rule \(number)")
                        .accessibilityLabel("Remove Rule \(number)")
                    }
                    field("Host", "The computer that the shell reports, such as *.prod.example.com; any case",
                          $row.rule.host, number)
                    field("User", "The user that the shell reports, such as root", $row.rule.user, number)
                    field("Directory", "The working directory: ~ is your home, * stays in one directory, ** goes into subdirectories, such as ~/work/**",
                          $row.rule.cwd, number)
                    field("Program", "The program that runs in the terminal now, such as ssh or *vim",
                          $row.rule.command, number)
                }
            }
            Button("Add Rule") { rows.append(Row(rule: ProfileRuleInfo())) }
            if let error {
                Text(error).font(.caption).foregroundStyle(.red)
            }
        } header: {
            Text("Automatic Switching")
        }
        .onChange(of: model.profileRules, initial: true) { _, rules in
            // A rule that is still being typed stays when the file has the rules of the rows.
            if rows.map(\.rule).filter({ !$0.isBlank }) != rules { rows = rules.map { Row(rule: $0) } }
        }
        .onChange(of: model.selectedProfile) { error = nil }
    }

    /// Its own title in each rule, for the accessibility tree.
    private func field(_ title: String, _ help: String, _ text: Binding<String>, _ number: Int) -> some View {
        TextField("Rule \(number) \(title.lowercased())", text: text, prompt: Text(title))
            .textFieldStyle(.roundedBorder)
            .help(help)
            .onSubmit { write() }
    }

    private func write() {
        error = model.setProfileRules(rows.map(\.rule))
    }
}
