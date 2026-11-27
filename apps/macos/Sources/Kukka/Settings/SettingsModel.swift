import AppKit
import KukkaCore
import KukkaModel
import Observation

/// What the Settings window shows: the core's config schema (docs/config.md) grouped by
/// section. Nothing about individual options is hardcoded here; every edit goes through
/// `kukka_app_set_config`, which keeps the file's comments and applies it at once.
@Observable
final class SettingsModel {
    struct Section: Identifiable {
        var id: String
        var title: String
        var options: [ConfigOption]
    }

    private(set) var sections: [Section] = []
    private(set) var schemes: [ColorSchemeInfo] = []
    /// The config problems, for the Problems page (ADR 0004).
    private(set) var problems: [ConfigProblemInfo] = []
    /// The option that the Problems page led to: its page scrolls to its row.
    private(set) var revealed: String?
    /// Why the hotkey window's shortcut is not registered, shown under its recorder.
    var hotkeyProblem: String?
    /// The last rejected edit, shown under the option.
    private(set) var rejected: (key: String, message: String)?
    /// The profiles of the config, for the Profiles page.
    private(set) var profiles: [ProfileInfo] = []
    /// The profile that the Profiles page edits, and its fields.
    private(set) var selectedProfile: String?
    private(set) var profileOptions: [ConfigOption] = []
    /// The colours that the file sets in `colors`, `dark_colors` and `light_colors`, and in the
    /// selected profile. No page edits them: the lists remove them (`set(key, "")`).
    private(set) var colorOverrides: [ConfigOption] = []
    private(set) var profileColorOverrides: [ConfigOption] = []
    /// Shows the Profiles page; the window sets it. The rows that name a profile send the
    /// user there.
    @ObservationIgnored var showProfiles: () -> Void = {}
    /// Selects the page of a section (the window sets it).
    @ObservationIgnored var showSection: (String) -> Void = { _ in }
    /// Called after each `reload` (the window adds and removes the Problems page).
    @ObservationIgnored var onReload: () -> Void = {}

    @ObservationIgnored private let core: Core

    /// Sections edited in the file only (key bindings); the colour override sections are
    /// hidden by the core's rule (`ConfigOption.isColorOverride`), and the Profiles page edits
    /// profiles. The top-level section ("", "General") is shown:
    /// `default_profile` picks a profile.
    static let fileOnlySections: Set<String> = ["profiles", "keybindings"]

    init(core: Core) {
        self.core = core
        reload()
    }

    /// Re-reads values from the core (after any edit or a reload from disk).
    func reload() {
        var order: [String] = []
        var bySection: [String: Section] = [:]
        let all = core.configOptions()
        colorOverrides = all.filter { $0.isColorOverride && $0.isSetAwayFromDefault }
        for option in all where !Self.fileOnlySections.contains(option.section) && !option.isColorOverride {
            if bySection[option.section] == nil {
                order.append(option.section)
                bySection[option.section] = Section(id: option.section, title: option.sectionTitle, options: [])
            }
            bySection[option.section]?.options.append(option)
        }
        sections = order.compactMap { bySection[$0] }
        schemes = core.colorSchemes()
        profiles = core.profiles()
        if !profiles.contains(where: { $0.name == selectedProfile }) {
            selectedProfile = profiles.first?.name
        }
        loadProfileOptions()
        problems = core.configProblems()
        onReload()
    }

    /// Whether the file sets `option`, also to a value that kukka skips (its value is empty
    /// then): Reset shows and removes the entry.
    func isSet(_ option: ConfigOption) -> Bool { !option.value.isEmpty || core.configIsSet(option.key) }

    /// Whether `reveal(key)` can lead to a row.
    func canReveal(_ key: String) -> Bool {
        if key.hasPrefix("profiles.") {
            let rest = key.dropFirst("profiles.".count)
            return rest.lastIndex(of: ".").map { dot in profiles.contains { $0.name == rest[..<dot] } } ?? false
        }
        return sections.contains { $0.options.contains { $0.key == key } }
    }

    /// Leads to the row of option `key` (`profiles.<name>.<field>` to the page of the
    /// profile); false when no page has it.
    @discardableResult
    func reveal(_ key: String) -> Bool {
        if key.hasPrefix("profiles.") {
            let rest = key.dropFirst("profiles.".count)
            guard let dot = rest.lastIndex(of: "."), profiles.contains(where: { $0.name == rest[..<dot] }) else { return false }
            selectProfile(String(rest[..<dot]))
            revealed = key
            showProfiles()
            return true
        }
        guard let section = sections.first(where: { $0.options.contains { $0.key == key } }) else { return false }
        revealed = key
        showSection(section.id)
        return true
    }

    private func loadProfileOptions() {
        let all = selectedProfile.map { core.profileOptions($0) } ?? []
        profileOptions = all.filter { !$0.isColorOverride }
        profileColorOverrides = all.filter { $0.isColorOverride && $0.isSetAwayFromDefault }
    }

    func option(_ key: String) -> ConfigOption? {
        sections.lazy.flatMap(\.options).first { $0.key == key } ?? profileOptions.first { $0.key == key }
    }

    // MARK: Profiles

    func selectProfile(_ name: String) {
        selectedProfile = name
        loadProfileOptions()
    }

    /// Why a new profile, or profile `renaming` after a rename, cannot be called `name`.
    func checkProfileName(_ name: String, renaming: String?) -> String? {
        core.checkProfileName(name, renaming: renaming)
    }

    /// `base`, or `base 2`, `base 3`...: the first name that no profile has.
    func freeProfileName(_ base: String) -> String {
        let names = [base] + (2..<100).map { "\(base) \($0)" }
        return names.first { checkProfileName($0, renaming: nil) == nil } ?? base
    }

    func profileDeleteText(_ name: String) -> String { core.profileDeleteText(name) }

    /// These return the error message on failure; on success the page edits `select`.
    func createProfile(_ name: String) -> String? { profileEdit(core.createProfile(name), select: name) }
    func duplicateProfile(_ source: String, as name: String) -> String? {
        profileEdit(core.duplicateProfile(source, as: name), select: name)
    }
    func renameProfile(_ old: String, to new: String) -> String? {
        profileEdit(core.renameProfile(old, to: new), select: new)
    }
    func deleteProfile(_ name: String) -> String? { profileEdit(core.deleteProfile(name), select: nil) }

    private func profileEdit(_ error: String?, select name: String?) -> String? {
        if error == nil {
            selectedProfile = name
        }
        reload()
        return error
    }

    /// Writes a TOML literal (empty resets to the default). Writing what is already in effect
    /// is skipped: controls echo their value when they appear, and opening Settings must
    /// never touch the file.
    func set(_ key: String, _ literal: String) {
        if let current = option(key),
           literal.isEmpty ? !isSet(current) : (literal == current.value || Self.same(literal, current.effective)) {
            return
        }
        if let message = core.setConfig(key, literal) {
            rejected = (key, message)
        } else {
            rejected = nil
        }
        reload()
    }

    func set(_ key: String, bool: Bool) { set(key, bool ? "true" : "false") }
    func set(_ key: String, string: String) { set(key, string.isEmpty ? "" : TOML.quote(string)) }
    func set(_ key: String, number: Double, integer: Bool) {
        set(key, integer ? String(Int(number.rounded())) : String(format: "%g", number))
    }

    /// Two TOML literals for the same value (`16` and `16.0`).
    private static func same(_ a: String, _ b: String) -> Bool {
        if a == b { return true }
        if let x = Double(a), let y = Double(b) { return x == y }
        return false
    }

    func rejection(for key: String) -> String? { rejected?.key == key ? rejected?.message : nil }

    var configPath: String? { core.configPath }

    /// Opens the config file in the user's editor (created from the template if missing).
    func openConfigFile() {
        AppDelegate.shared.openConfigFile()
    }

    /// Monospaced font families for font pickers.
    static let monospacedFamilies: [String] = {
        let manager = NSFontManager.shared
        return manager.availableFontFamilies.filter { family in
            manager.availableMembers(ofFontFamily: family)?.contains { member in
                (member[3] as? NSNumber).map { NSFontTraitMask(rawValue: $0.uintValue).contains(.fixedPitchFontMask) } ?? false
            } ?? false
        }
    }()
}
