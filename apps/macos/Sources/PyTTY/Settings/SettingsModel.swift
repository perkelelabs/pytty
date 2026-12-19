import AppKit
import PyTTYCore
import PyTTYModel
import Observation

/// What the Settings window shows: the core's config schema (docs/config.md) grouped by
/// section. Nothing about individual options is hardcoded here; every edit goes through
/// `pytty_app_set_config`, which keeps the file's comments and applies it at once.
@Observable
final class SettingsModel {
    struct Section: Identifiable {
        var id: String
        var title: String
        var options: [ConfigOption]
    }

    struct Page: Identifiable {
        var id: String
        var title: String
        var kind: SettingsPageDef.Kind
        var groups: [Section]
        var entries: [EntryKind]
    }

    private(set) var pages: [Page] = []
    private(set) var prefixOption: ConfigOption?
    private(set) var schemes: [ColorSchemeInfo] = []
    /// The config problems, for the Problems page (ADR 0004).
    private(set) var problems: [ConfigProblemInfo] = []
    /// The option that the Problems page or the search led to: its page scrolls to its row.
    private(set) var revealed: String?
    /// Counts the leads, so that a page scrolls to the same row again.
    private(set) var reveals = 0
    /// Why the hotkey window's shortcut is not registered, shown under its recorder.
    var hotkeyProblem: String?
    /// The last rejected edit, shown under the option.
    private(set) var rejected: (key: String, message: String)?
    /// The profiles of the config, for the Profiles page.
    private(set) var profiles: [ProfileInfo] = []
    /// The profile that the Profiles page edits, and its fields.
    private(set) var selectedProfile: String?
    private(set) var profileOptions: [ConfigOption] = []
    /// The automatic switching rules of the selected profile.
    private(set) var profileRules: [ProfileRuleInfo] = []
    /// The colours that the file sets in `colors`, `dark_colors` and `light_colors`, and in the
    /// selected profile. No page edits them: the lists remove them (`set(key, "")`).
    private(set) var colorOverrides: [ConfigOption] = []
    private(set) var profileColorOverrides: [ConfigOption] = []
    /// The default profile (when it exists) and any scheme or colour overrides it sets that
    /// replace the general `[theme]` schemes in terminals using that profile.
    private(set) var defaultProfileName: String?
    private(set) var defaultProfileThemeOverrides: [ConfigOption] = []
    /// Whether the effective app appearance (`theme.appearance` over macOS's) is dark.
    private(set) var isDarkAppearance: Bool = false
    /// Bumped on every `reload()` so theme previews re-read colours even if a scheme file changed.
    private(set) var revision: Int = 0
    /// Temporarily highlighted scheme in an open scheme picker menu, for live preview in Settings.
    var hoveredScheme: (dark: Bool, profile: String?, name: String)?
    /// The triggers, the link rules and the rules of Open Links of the config, for their pages.
    private(set) var entries: [EntryKind: [EntryInfo]] = [:]
    /// Every action with its shortcuts, for the Keyboard Shortcuts page.
    private(set) var shortcuts: [ShortcutInfo] = []
    /// Global send-to-terminal bindings and unbound built-in defaults.
    private(set) var sendBindings: [SendBindingInfo] = []
    /// Per-profile send-to-terminal bindings for the selected profile.
    private(set) var profileSendBindings: [SendBindingInfo] = []
    private(set) var hasCustomShortcuts = false
    private(set) var hasProfileKeybindings = false
    private(set) var profilesWithKeybindingsCount = 0
    /// The names of the profiles for the profile field of an entry.
    var profileNames: [String] { profiles.map(\.name) }
    /// Shows the Profiles page; the window sets it. The rows that name a profile send the
    /// user there.
    @ObservationIgnored var showProfiles: () -> Void = {}
    /// Selects the page of a section (the window sets it).
    @ObservationIgnored var showSection: (String) -> Void = { _ in }
    /// Called after each `reload` (the window adds and removes the Problems page).
    @ObservationIgnored var onReload: () -> Void = {}

    /// The Settings window: the sheets and the questions of the pages are its.
    @ObservationIgnored weak var window: NSWindow?
    @ObservationIgnored private let core: Core

    /// Sections with a page of their own: the Profiles page edits profiles, the Keyboard
    /// Shortcuts page `[keybindings]`. The colour override sections are hidden by the core's
    /// rule (`ConfigOption.isColorOverride`).
    static let fileOnlySections: Set<String> = ["profiles", "keybindings"]
    /// The option key of the prefix key, which lives on Keyboard Shortcuts.
    static let prefixKey = "keys.prefix"
    /// Options edited inline on a specific page instead of as a plain schema row.
    static let optionPages = [
        "links.rules": "links",
        "links.open": "links",
        "keys.prefix": "shortcuts",
    ]

    init(core: Core) {
        self.core = core
        reload()
    }

    /// Re-reads values from the core (after any edit or a reload from disk).
    func reload() {
        var bySection: [String: Section] = [:]
        let all = core.configOptions()
        prefixOption = all.first { $0.key == Self.prefixKey }
        colorOverrides = all.filter { $0.isColorOverride && $0.isSetAwayFromDefault }
        for option in all where !Self.fileOnlySections.contains(option.section) && !option.isColorOverride
            && Self.optionPages[option.key] == nil {
            if bySection[option.section] == nil {
                let title = option.section.isEmpty ? "General" : option.sectionTitle
                bySection[option.section] = Section(id: option.section, title: title, options: [])
            }
            bySection[option.section]?.options.append(option)
        }
        pages = Core.settingsPages().map { def in
            let groups = def.sections.compactMap { bySection[$0] }
            return Page(id: def.id, title: def.title, kind: def.kind, groups: groups, entries: def.entries)
        }
        schemes = core.colorSchemes()
        profiles = core.profiles()
        if !profiles.contains(where: { $0.name == selectedProfile }) {
            selectedProfile = profiles.first?.name
        }
        loadProfileOptions()
        loadDefaultProfileThemeOverrides(all: all)
        isDarkAppearance = core.chromeIsDark(systemDark: Self.systemIsDark)
        revision += 1
        problems = core.configProblems()
        for kind in EntryKind.allCases { entries[kind] = core.entries(kind) }
        shortcuts = core.shortcuts()
        sendBindings = core.sendBindings()
        hasCustomShortcuts = core.hasCustomShortcuts
        hasProfileKeybindings = core.hasProfileKeybindings
        profilesWithKeybindingsCount = core.profilesWithKeybindingsCount
        onReload()
    }

    /// Updates the active appearance indicator ("In Use") when the system switches Dark/Light.
    func updateAppearance(dark: Bool) {
        if isDarkAppearance != dark { isDarkAppearance = dark }
    }

    private static var systemIsDark: Bool {
        UserDefaults.standard.string(forKey: "AppleInterfaceStyle") == "Dark"
    }

    /// Resolved preview colours for dark or light mode, substituting any hovered picker item.
    func themePreview(dark: Bool, profile: String? = nil) -> ThemePreviewInfo {
        _ = revision
        let hovered = hoveredScheme.flatMap { h in
            h.dark == dark && h.profile == profile ? h.name : nil
        }
        return core.themePreview(dark: dark, profile: profile, scheme: hovered)
    }

    /// The font family to show in a theme preview (profile's `font_family`, else `font.family`).
    func previewFontFamily(profile: String? = nil) -> String? {
        if let profile,
           let opt = profileOptions.first(where: { $0.key == "profiles.\(profile).font_family" }),
           !opt.value.isEmpty {
            return TOML.unquote(opt.value)
        }
        if let opt = option("font.family"), !opt.effective.isEmpty {
            let family = TOML.unquote(opt.effective)
            if !family.isEmpty { return family }
        }
        return nil
    }

    /// The human-readable title of scheme `name`, or `name` itself if unknown.
    func schemeTitle(_ name: String) -> String {
        schemes.first(where: { $0.name == name })?.title ?? name
    }

    /// Opens the Profiles page with `name` selected.
    func openProfile(_ name: String) {
        selectProfile(name)
        showProfiles()
    }

    /// Removes the default profile's theme overrides so the general Theme schemes take effect.
    func clearDefaultProfileThemeOverrides() {
        for option in defaultProfileThemeOverrides {
            set(option.key, "")
        }
    }

    private func loadDefaultProfileThemeOverrides(all: [ConfigOption]) {
        guard let opt = all.first(where: { $0.key == "default_profile" }) else {
            defaultProfileName = nil
            defaultProfileThemeOverrides = []
            return
        }
        let name = TOML.unquote(opt.value)
        guard !name.isEmpty, profiles.contains(where: { $0.name == name }) else {
            defaultProfileName = nil
            defaultProfileThemeOverrides = []
            return
        }
        defaultProfileName = name
        let fields = core.profileOptions(name)
        defaultProfileThemeOverrides = fields.filter { field in
            if field.key.hasSuffix(".dark_theme") || field.key.hasSuffix(".light_theme") {
                return !field.value.isEmpty
            }
            return field.isColorOverride && field.isSetAwayFromDefault
        }
    }

    /// Whether the file sets `option`, also to a value that pytty skips (its value is empty
    /// then): Reset shows and removes the entry.
    func isSet(_ option: ConfigOption) -> Bool { !option.value.isEmpty || core.configIsSet(option.key) }

    /// The page ID that shows option `key` (or `section`), for search icons and reveal.
    func pageID(forOption key: String, section: String) -> String? {
        if let id = Self.optionPages[key] { return id }
        if key.hasPrefix("profiles.") { return "profiles" }
        return pages.first { $0.groups.contains { $0.id == section } }?.id
    }

    /// Whether `reveal(key)` can lead to a row.
    func canReveal(_ key: String) -> Bool {
        if Self.optionPages[key] != nil { return true }
        if key.hasPrefix("profiles.") {
            let rest = key.dropFirst("profiles.".count)
            return rest.lastIndex(of: ".").map { dot in profiles.contains { $0.name == rest[..<dot] } } ?? false
        }
        return pages.contains { $0.groups.contains { $0.options.contains { $0.key == key } } }
    }

    /// Leads to the row of option `key` (`profiles.<name>.<field>` to the page of the
    /// profile, a list or prefix key to its page); false when no page has it.
    @discardableResult
    func reveal(_ key: String) -> Bool {
        if let pageID = Self.optionPages[key] {
            revealed = key
            reveals += 1
            showSection(pageID)
            return true
        }
        if key.hasPrefix("profiles.") {
            let rest = key.dropFirst("profiles.".count)
            guard let dot = rest.lastIndex(of: "."), profiles.contains(where: { $0.name == rest[..<dot] }) else { return false }
            selectProfile(String(rest[..<dot]))
            revealed = key
            reveals += 1
            showProfiles()
            return true
        }
        guard let page = pages.first(where: { $0.groups.contains { $0.options.contains { $0.key == key } } }) else { return false }
        revealed = key
        reveals += 1
        showSection(page.id)
        return true
    }

    /// The options that the search of the window finds for `query`, in the core's order (the
    /// order of Linux and Windows), without those that `reveal` cannot lead to.
    func searchOptions(_ query: String) -> [OptionMatch] { core.searchOptions(query).filter { canReveal($0.key) } }

    private func loadProfileOptions() {
        let all = selectedProfile.map { core.profileOptions($0) } ?? []
        profileOptions = all.filter { !$0.isColorOverride }
        profileRules = selectedProfile.map { core.profileRules($0) } ?? []
        profileSendBindings = selectedProfile.map { core.profileSendBindings($0) } ?? []
        profileColorOverrides = all.filter { $0.isColorOverride && $0.isSetAwayFromDefault }
    }

    func option(_ key: String) -> ConfigOption? {
        if key == Self.prefixKey { return prefixOption }
        return pages.lazy.flatMap(\.groups).flatMap(\.options).first { $0.key == key }
            ?? profileOptions.first { $0.key == key }
    }

    // MARK: Triggers, link rules, shortcuts

    func checkEntry(_ kind: EntryKind, _ values: [String?]) -> [EntryProblem] { core.checkEntry(kind, values) }
    func entrySummary(_ kind: EntryKind, _ values: [String?]) -> (title: String, subtitle: String) {
        core.entrySummary(kind, values)
    }

    /// These return the error message on failure.
    func addEntry(_ kind: EntryKind, _ values: [String?]) -> String? { entryEdit(core.addEntry(kind, values)) }
    func setEntry(_ kind: EntryKind, _ index: Int, _ values: [String?]) -> String? {
        entryEdit(core.setEntry(kind, index, values))
    }
    func deleteEntry(_ kind: EntryKind, _ index: Int) -> String? { entryEdit(core.deleteEntry(kind, index)) }
    func moveEntry(_ kind: EntryKind, from: Int, to: Int) -> String? {
        entryEdit(core.moveEntry(kind, from: from, to: to))
    }
    func addShortcut(_ action: String, _ chord: String) -> String? { entryEdit(core.addShortcut(action, chord)) }
    func removeShortcut(_ action: String, _ chord: String) -> String? { entryEdit(core.removeShortcut(action, chord)) }
    func revertShortcut(_ action: String) -> String? { entryEdit(core.revertShortcut(action)) }
    /// The actions that the search of the Keyboard Shortcuts page finds for `query`, in the
    /// core's order (the order of Linux and Windows); every action for an empty query.
    func shortcuts(matching query: String) -> [ShortcutInfo] {
        // Read for a query too, so that the page observes `shortcuts` and shows an edit.
        let all = shortcuts
        return query.isEmpty ? all : core.searchShortcuts(query)
    }

    /// The action that has `chord` now, nil when none or when the page does not list it (a
    /// space action while the app shows no spaces).
    func shortcutOwner(_ chord: String) -> ShortcutInfo? {
        core.shortcutOwner(chord).flatMap(listed)
    }

    /// The action that has key sequence `sequence` now, as `shortcutOwner`.
    func sequenceOwner(_ sequence: String) -> ShortcutInfo? {
        core.sequenceOwner(sequence).flatMap(listed)
    }

    private func listed(_ action: String) -> ShortcutInfo? { shortcuts.first { $0.action == action } }

    func chordUse(_ chord: String) -> PyTTYChordUse { core.chordUse(chord) }
    func sequenceLabel(_ sequence: String) -> String { core.sequenceLabel(sequence) }
    func addSequence(_ action: String, _ sequence: String) -> String? { entryEdit(core.addSequence(action, sequence)) }
    func removeSequence(_ action: String, _ sequence: String) -> String? {
        entryEdit(core.removeSequence(action, sequence))
    }

    func sendBindingPreview(kind: SendKind, value: String) -> (hex: String?, error: String?) {
        core.sendBindingPreview(kind: kind, value: value)
    }
    func chordSendSummary(_ chord: String) -> String? { core.chordSendSummary(chord) }
    func setSendBinding(_ shortcut: String, kind: SendKind, value: String, primaryOnly: Bool) -> String? {
        entryEdit(core.setSendBinding(shortcut, kind: kind, value: value, primaryOnly: primaryOnly))
    }
    func removeSendBinding(_ shortcut: String) -> String? { entryEdit(core.removeSendBinding(shortcut)) }
    func revertSendBinding(_ shortcut: String) -> String? { entryEdit(core.revertSendBinding(shortcut)) }
    func resetSendBindings() -> String? { entryEdit(core.resetSendBindings()) }
    func setProfileSendBinding(
        _ profile: String,
        chord: String,
        kind: SendKind,
        value: String,
        primaryOnly: Bool,
        unbind: Bool
    ) -> String? {
        entryEdit(core.setProfileSendBinding(profile, chord: chord, kind: kind, value: value, primaryOnly: primaryOnly, unbind: unbind))
    }
    func removeProfileSendBinding(_ profile: String, chord: String) -> String? {
        entryEdit(core.removeProfileSendBinding(profile, chord: chord))
    }
    func resetProfileSendBindings(_ profile: String) -> String? {
        entryEdit(core.resetProfileSendBindings(profile))
    }
    func resetKeybindings(includeProfiles: Bool) -> String? {
        entryEdit(core.resetKeybindings(includeProfiles: includeProfiles))
    }
    func resetProfile(_ name: String) -> String? {
        profileEdit(core.resetProfile(name), select: name)
    }
    func resetAllSettings() -> String? {
        entryEdit(core.resetAllSettings())
    }

    private func entryEdit(_ error: String?) -> String? {
        reload()
        return error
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

    /// Writes the rules of the selected profile; the error message on failure.
    func setProfileRules(_ rules: [ProfileRuleInfo]) -> String? {
        guard let name = selectedProfile else { return nil }
        return entryEdit(core.setProfileRules(name, rules.filter { !$0.isBlank }))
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
