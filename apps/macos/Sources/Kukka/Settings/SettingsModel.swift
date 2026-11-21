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
    /// A config problem (file failed to load, skipped entries) for the banner.
    var problem: String?
    /// Why the hotkey window's shortcut is not registered, shown under its recorder.
    var hotkeyProblem: String?
    /// The last rejected edit, shown under the option.
    private(set) var rejected: (key: String, message: String)?

    @ObservationIgnored private let core: Core

    /// Sections edited in the file only (per-appearance colour layers, profiles, key bindings).
    /// The top-level section ("", "General") is shown: `default_profile` picks a profile.
    static let fileOnlySections: Set<String> = ["dark_colors", "light_colors", "profiles", "keybindings"]

    init(core: Core) {
        self.core = core
        reload()
    }

    /// Re-reads values from the core (after any edit or a reload from disk).
    func reload() {
        var order: [String] = []
        var bySection: [String: Section] = [:]
        for option in core.configOptions() where !Self.fileOnlySections.contains(option.section) {
            if bySection[option.section] == nil {
                order.append(option.section)
                bySection[option.section] = Section(id: option.section, title: option.sectionTitle, options: [])
            }
            bySection[option.section]?.options.append(option)
        }
        sections = order.compactMap { bySection[$0] }
        schemes = core.colorSchemes()
    }

    func option(_ key: String) -> ConfigOption? {
        sections.lazy.flatMap(\.options).first { $0.key == key }
    }

    /// Writes a TOML literal (empty resets to the default). Writing what is already in effect
    /// is skipped: controls echo their value when they appear, and opening Settings must
    /// never touch the file.
    func set(_ key: String, _ literal: String) {
        if let current = option(key), literal == current.value || (!literal.isEmpty && Self.same(literal, current.effective)) {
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
