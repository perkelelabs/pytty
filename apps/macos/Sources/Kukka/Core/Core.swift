import Foundation
import KukkaCore
import KukkaModel

/// An event from the core, copied out of the C callback.
struct CoreEvent {
    var kind: KukkaEventKind
    var window: UInt64
    var pane: PaneID
    var text: String?
    var title: String?
    var primary: Bool
    var number: Double
    var count: UInt64
    var index: Int64
    var code: Int32

    init(_ e: KukkaEvent) {
        kind = e.kind
        window = e.window
        pane = PaneID(e.pane)
        text = e.text.map { String(decoding: UnsafeRawBufferPointer(start: $0, count: e.text_len), as: UTF8.self) }
        title = e.title.map { String(cString: $0) }
        primary = e.primary
        number = Double(e.number)
        count = e.count
        index = e.index
        code = e.code
    }
}

/// An action as a menu shows it.
struct CoreActionInfo: Identifiable {
    var id: String
    var title: String
    /// Character typed, or W3C key name ("ArrowLeft", "F11"); nil when unbound.
    var key: String?
    var mods: UInt16

    /// The shortcut as macOS writes it (⇧⌘T, ⌥⌘←), empty when unbound.
    var shortcutLabel: String {
        guard let key else { return "" }
        var label = ""
        if mods & UInt16(KUKKA_MODS_CTRL) != 0 { label += "\u{2303}" }
        if mods & UInt16(KUKKA_MODS_ALT) != 0 { label += "\u{2325}" }
        if mods & UInt16(KUKKA_MODS_SHIFT) != 0 { label += "\u{21e7}" }
        if mods & UInt16(KUKKA_MODS_SUPER) != 0 { label += "\u{2318}" }
        let named = ["ArrowLeft": "\u{2190}", "ArrowRight": "\u{2192}", "ArrowUp": "\u{2191}", "ArrowDown": "\u{2193}",
                     "Enter": "\u{21a9}", "Tab": "\u{21e5}", "Escape": "\u{238b}", "Backspace": "\u{232b}",
                     "Delete": "\u{2326}", "PageUp": "\u{21de}", "PageDown": "\u{21df}", "Home": "\u{2196}",
                     "End": "\u{2198}", " ": "Space"]
        return label + (named[key] ?? key.uppercased())
    }
}

protocol CoreDelegate: AnyObject {
    func core(_ core: Core, handle event: CoreEvent)
    /// A pane had new output (its renderer is already woken).
    func core(_ core: Core, paneDidUpdate pane: PaneID)
    /// A batch of events was handled (tabs may have moved between windows).
    func coreDidHandleEvents(_ core: Core)
}

/// The Rust core behind `kukka-ffi` (crates/kukka-ffi/include/kukka.h): the workspace with
/// every window, tab, pane, session, action and the config. Main thread only.
final class Core {
    /// The one instance the C notify callback reaches.
    private(set) static var shared: Core?

    let handle: OpaquePointer
    weak var delegate: (any CoreDelegate)?

    /// Fails fast when the linked library was built from a different `kukka.h`.
    static func checkABI() {
        let linked = kukka_abi_version()
        precondition(linked == UInt32(KUKKA_ABI_VERSION),
                     "kukka-ffi ABI \(linked) does not match header \(KUKKA_ABI_VERSION)")
    }

    static var version: String { String(cString: kukka_version()) }

    init() {
        Self.checkABI()
        // KUKKA_CONFIG overrides the config file location (tests, trying out a config).
        handle = kukka_app_new(ProcessInfo.processInfo.environment["KUKKA_CONFIG"], Self.notify, nil)
        Self.shared = self
    }

    /// Hangs up every session. Free all surfaces first.
    func shutdown() {
        Self.shared = nil
        kukka_app_free(handle)
    }

    /// Called from any thread. Output wakes the pane's renderer directly on the render
    /// thread; the main thread hears about it at most once per main-loop turn.
    private nonisolated static let notify: KukkaNotifyCallback = { _, pane in
        NotifyRouter.shared.notify(pane: pane)
    }

    /// A batch of notifications on the main thread: panes that had output (for cursor blink
    /// timers and VoiceOver), then the events (titles, exits, layout) they may carry.
    func handleNotifications(panes: Set<UInt64>) {
        for pane in panes { delegate?.core(self, paneDidUpdate: PaneID(pane)) }
        poll()
    }

    func poll() {
        var events: [CoreEvent] = []
        withUnsafeMutablePointer(to: &events) { sink in
            kukka_app_poll_events(handle, { userdata, event in
                guard let userdata, let event else { return }
                userdata.assumingMemoryBound(to: [CoreEvent].self).pointee.append(CoreEvent(event.pointee))
            }, sink)
        }
        for event in events { delegate?.core(self, handle: event) }
        if !events.isEmpty { delegate?.coreDidHandleEvents(self) }
    }

    // MARK: Windows and layout

    func openWindow() -> UInt64 { kukka_app_open_window(handle) }
    func closeWindow(_ window: UInt64) { kukka_app_close_window(handle, window) }
    func closePane(_ pane: PaneID) { kukka_app_close_pane(handle, pane.raw) }
    func window(of pane: PaneID) -> UInt64 { kukka_app_window_of(handle, pane.raw) }
    func focusedPane(_ window: UInt64) -> PaneID? {
        let id = kukka_app_focused_pane(handle, window)
        return id == 0 ? nil : PaneID(id)
    }
    func setWindowFocused(_ window: UInt64, _ focused: Bool) { kukka_app_set_window_focused(handle, window, focused) }
    @discardableResult func focus(_ pane: PaneID) -> Bool { kukka_app_focus_pane(handle, pane.raw) }
    func selectTab(window: UInt64, tab: UInt64) { kukka_app_select_tab(handle, window, tab) }
    func setRatio(_ split: SplitID, _ ratio: Double) { kukka_app_set_split_ratio(handle, split.raw, Float(ratio)) }
    /// `window` nil: into a new window.
    func moveTab(_ tab: UInt64, to window: UInt64?, index: Int) {
        kukka_app_move_tab(handle, tab, window ?? 0, max(0, index))
    }
    func setAppearance(dark: Bool) { kukka_app_set_appearance(handle, dark) }
    var windowPadding: Double { Double(kukka_app_window_padding(handle)) }
    /// `[window] opacity`; below 1 windows are translucent (blurred with `window.blur`).
    var windowOpacity: Double { Double(kukka_app_window_opacity(handle)) }

    func initialGrid(pane: PaneID, fontSize: Double, scale: Double) -> KukkaGrid {
        kukka_app_initial_grid(handle, pane.raw, Float(fontSize), Float(scale))
    }

    func snapshot(_ window: UInt64) -> WindowLayout? {
        guard let s = kukka_app_snapshot(handle, window) else { return nil }
        defer { kukka_snapshot_free(s) }
        let w = s.pointee
        let tabs = UnsafeBufferPointer(start: w.tabs, count: w.tab_count).compactMap { tab -> TabLayout? in
            let flat = UnsafeBufferPointer(start: tab.nodes, count: tab.node_count).map { n in
                FlatLayoutNode(
                    pane: n.pane, split: n.split,
                    axis: n.axis == KUKKA_AXIS_VERTICAL ? .vertical : .horizontal,
                    ratio: Double(n.ratio), first: Int(n.first), second: Int(n.second))
            }
            guard let root = PaneNode(flat: flat) else { return nil }
            return TabLayout(id: tab.id, title: String(cString: tab.title), focused: PaneID(tab.focused_pane),
                             zoomed: tab.zoomed, root: root)
        }
        return WindowLayout(id: w.id, activeTab: Int(w.active_tab), fontSize: Double(w.font_size), tabs: tabs)
    }

    // MARK: Actions

    @discardableResult
    func perform(_ id: String, pane: PaneID?) -> Bool {
        kukka_app_perform(handle, id, pane?.raw ?? 0)
    }

    func actionState(_ id: String, pane: PaneID?) -> KukkaActionState {
        kukka_app_action_state(handle, id, pane?.raw ?? 0)
    }

    /// Every action with its title and first shortcut, by id (menus).
    func actions() -> [String: CoreActionInfo] {
        Dictionary(actionList().map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
    }

    /// Every action in the core's order (window, tab, pane, edit, find, view, app).
    func actionList() -> [CoreActionInfo] {
        var result: [CoreActionInfo] = []
        withUnsafeMutablePointer(to: &result) { sink in
            kukka_app_actions(handle, 0, { userdata, info in
                guard let userdata, let info else { return }
                let i = info.pointee
                let action = CoreActionInfo(
                    id: String(cString: i.id), title: String(cString: i.title),
                    key: i.key.map { String(cString: $0) }, mods: i.mods)
                userdata.assumingMemoryBound(to: [CoreActionInfo].self).pointee.append(action)
            }, sink)
        }
        return result
    }

    // MARK: Input, clipboard, selection

    func paste(_ text: String, pane: PaneID) -> KukkaPasteOutcome {
        var text = text
        return text.withUTF8 { kukka_app_paste(handle, pane.raw, UnsafeRawPointer($0.baseAddress)?.assumingMemoryBound(to: CChar.self), $0.count) }
    }

    func pasteUnchecked(_ text: String, pane: PaneID) {
        var text = text
        text.withUTF8 { kukka_app_paste_unchecked(handle, pane.raw, UnsafeRawPointer($0.baseAddress)?.assumingMemoryBound(to: CChar.self), $0.count) }
    }

    func hasSelection(_ pane: PaneID) -> Bool { kukka_app_has_selection(handle, pane.raw) }

    func selectionText(_ pane: PaneID) -> String? {
        guard let s = kukka_app_selection_text(handle, pane.raw) else { return nil }
        defer { kukka_string_free(s) }
        return String(cString: s)
    }

    /// Starts the `kukka` CLI's socket; nil uses the default location. False when it is
    /// taken (another instance) or cannot be created.
    @discardableResult
    func startIPC(socketPath: String?) -> Bool { kukka_app_start_ipc(handle, socketPath) }

    func badge(_ pane: PaneID) -> String? {
        guard let raw = kukka_app_pane_badge(handle, pane.raw) else { return nil }
        defer { kukka_string_free(raw) }
        return String(cString: raw)
    }

    func cursorBlinking(_ pane: PaneID) -> Bool { kukka_app_cursor_blinking(handle, pane.raw) }
    func setCursorBlink(_ pane: PaneID, on: Bool) { kukka_app_set_cursor_blink_on(handle, pane.raw, on) }
}

// MARK: - Search

struct SearchStatus: Equatable {
    var total: Int
    /// Counted from the newest match; nil without a selection.
    var selected: Int?
    var truncated: Bool

    init(total: Int, selected: Int?, truncated: Bool = false) {
        self.total = total
        self.selected = selected
        self.truncated = truncated
    }

    init(_ s: KukkaSearchStatus) {
        total = Int(s.total_matches)
        selected = s.selected < 0 ? nil : Int(s.selected)
        truncated = s.truncated
    }
}

extension Core {
    /// Searches a pane (empty pattern closes the search). Returns the status, or the error
    /// message for an invalid regex (the previous search stays).
    func search(_ pane: PaneID, pattern: String, regex: Bool, caseSensitive: Bool?) -> Result<SearchStatus, SearchError> {
        let mode = caseSensitive.map { $0 ? KUKKA_SEARCH_CASE_SENSITIVE : KUKKA_SEARCH_CASE_INSENSITIVE }
            ?? KUKKA_SEARCH_CASE_SMART
        var status = KukkaSearchStatus()
        var error: UnsafeMutablePointer<CChar>?
        guard kukka_app_search(handle, pane.raw, pattern, regex, mode, &status, &error) else {
            defer { kukka_string_free(error) }
            return .failure(SearchError(message: error.map { String(cString: $0) } ?? "invalid pattern"))
        }
        return .success(SearchStatus(status))
    }

    func searchStatus(_ pane: PaneID) -> SearchStatus { SearchStatus(kukka_app_search_status(handle, pane.raw)) }
}

struct SearchError: Error { let message: String }

// MARK: - Config

/// One option of the config schema (docs/config.md), values as TOML literals.
struct ConfigOption: Identifiable {
    var key: String
    var section: String
    var sectionTitle: String
    var title: String
    var help: String
    var kind: KukkaOptionKind
    var min: Double
    var max: Double
    var choices: [(value: String, label: String)]
    var defaultValue: String
    /// Empty when unset (the default applies).
    var value: String

    var id: String { key }
    /// The value in effect.
    var effective: String { value.isEmpty ? defaultValue : value }
}

struct ColorSchemeInfo: Hashable {
    var name: String
    var title: String
    var dark: Bool
}

extension Core {
    func configOptions() -> [ConfigOption] {
        var result: [ConfigOption] = []
        withUnsafeMutablePointer(to: &result) { sink in
            kukka_app_config_options(handle, { userdata, option in
                guard let userdata, let o = option?.pointee else { return }
                let choices = UnsafeBufferPointer(start: o.choices, count: o.choice_count).map {
                    (value: String(cString: $0.value), label: String(cString: $0.label))
                }
                userdata.assumingMemoryBound(to: [ConfigOption].self).pointee.append(ConfigOption(
                    key: String(cString: o.key), section: String(cString: o.section),
                    sectionTitle: String(cString: o.section_title), title: String(cString: o.title),
                    help: String(cString: o.help), kind: o.kind, min: o.min, max: o.max, choices: choices,
                    defaultValue: String(cString: o.default_value), value: String(cString: o.value)))
            }, sink)
        }
        return result
    }

    /// The value in effect for `key` as a TOML literal, nil for an unknown key.
    func config(_ key: String) -> String? {
        guard let raw = kukka_app_config_get(handle, key) else { return nil }
        defer { kukka_string_free(raw) }
        return String(cString: raw)
    }

    /// A string option's value without TOML quotes.
    func configString(_ key: String) -> String? {
        config(key).map { TOML.unquote($0) }
    }

    func configBool(_ key: String) -> Bool? { config(key).map { $0 == "true" } }
    func configNumber(_ key: String) -> Double? { config(key).flatMap(Double.init) }

    /// Writes one option (TOML literal, empty resets it). Returns the error message on failure.
    @discardableResult
    func setConfig(_ key: String, _ value: String) -> String? {
        var error: UnsafeMutablePointer<CChar>?
        if kukka_app_set_config(handle, key, value, &error) { return nil }
        defer { kukka_string_free(error) }
        return error.map { String(cString: $0) } ?? "could not set \(key)"
    }

    var configPath: String? {
        guard let raw = kukka_app_config_path(handle) else { return nil }
        defer { kukka_string_free(raw) }
        return String(cString: raw)
    }

    func colorSchemes() -> [ColorSchemeInfo] {
        var result: [ColorSchemeInfo] = []
        withUnsafeMutablePointer(to: &result) { sink in
            kukka_app_color_schemes(handle, { userdata, scheme in
                guard let userdata, let s = scheme?.pointee else { return }
                userdata.assumingMemoryBound(to: [ColorSchemeInfo].self).pointee.append(
                    ColorSchemeInfo(name: String(cString: s.name), title: String(cString: s.title), dark: s.dark))
            }, sink)
        }
        return result
    }

    func chromeIsDark(systemDark: Bool) -> Bool { kukka_app_chrome_is_dark(handle, systemDark) }
    var windowBlur: Bool { kukka_app_window_blur(handle) }
}
