import Foundation
import PyTTYCore
import PyTTYModel

/// An event from the core, copied out of the C callback.
struct CoreEvent {
    var kind: PyTTYEventKind
    var window: UInt64
    var pane: PaneID
    var text: String?
    var title: String?
    var primary: Bool
    var number: Double
    var count: UInt64
    var index: Int64
    var code: Int32
    /// Binary payload (`DOWNLOAD`).
    var data: Data?

    init(_ e: PyTTYEvent) {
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
        data = e.data.map { Data(bytes: $0, count: e.data_len) }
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
        if mods & UInt16(PYTTY_MODS_CTRL) != 0 { label += "\u{2303}" }
        if mods & UInt16(PYTTY_MODS_ALT) != 0 { label += "\u{2325}" }
        if mods & UInt16(PYTTY_MODS_SHIFT) != 0 { label += "\u{21e7}" }
        if mods & UInt16(PYTTY_MODS_SUPER) != 0 { label += "\u{2318}" }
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

/// The Rust core behind `pytty-ffi` (crates/pytty-ffi/include/pytty.h): the workspace with
/// every window, tab, pane, session, action and the config. Main thread only.
final class Core {
    /// The one instance the C notify callback reaches.
    private(set) static var shared: Core?

    let handle: OpaquePointer
    weak var delegate: (any CoreDelegate)?
    /// `agentPanesRevision` after the last poll.
    private var polledAgentPanesRevision: UInt64 = 0

    /// Fails fast when the linked library was built from a different `pytty.h`.
    static func checkABI() {
        let linked = pytty_abi_version()
        precondition(linked == UInt32(PYTTY_ABI_VERSION),
                     "pytty-ffi ABI \(linked) does not match header \(PYTTY_ABI_VERSION)")
    }

    static var version: String { String(cString: pytty_version()) }

    init() {
        Self.checkABI()
        // PYTTY_CONFIG overrides the config file location (tests, trying out a config).
        handle = pytty_app_new(ProcessInfo.processInfo.environment["PYTTY_CONFIG"], Self.notify, nil)
        Self.shared = self
    }

    /// Starts the GPU device and the configured font at `scale` on background threads, so the
    /// first window does not wait for them (`pytty_app_warm_up`).
    func warmUp(scale: Float) { pytty_app_warm_up(handle, scale) }

    /// Hangs up every session. Free all surfaces first.
    func shutdown() {
        Self.shared = nil
        pytty_app_free(handle)
    }

    /// Called from any thread. Output wakes the pane's renderer directly on the render
    /// thread; the main thread hears about it at most once per main-loop turn.
    private nonisolated static let notify: PyTTYNotifyCallback = { _, pane in
        NotifyRouter.shared.notify(pane: pane)
    }

    /// A batch of notifications on the main thread: panes that had output (for cursor blink
    /// timers and VoiceOver), then the events (titles, exits, layout) they may carry.
    func handleNotifications(panes: Set<UInt64>) {
        // Until the app has launched the events wait in the core (no windows before AppKit
        // is set up, activation policy included); `TerminalWindows.start` polls them.
        guard let delegate else { return }
        // Named for the stall watchdog only; its own entry tells how long a stall took.
        Log.timed("core events", over: .infinity) {
            for pane in panes { delegate.core(self, paneDidUpdate: PaneID(pane)) }
            poll()
        }
    }

    func poll() {
        var events: [CoreEvent] = []
        withUnsafeMutablePointer(to: &events) { sink in
            pytty_app_poll_events(handle, { userdata, event in
                guard let userdata, let event else { return }
                userdata.assumingMemoryBound(to: [CoreEvent].self).pointee.append(CoreEvent(event.pointee))
            }, sink)
        }
        for event in events { delegate?.core(self, handle: event) }
        // The worker of the agents list finds a program with no event: only the revision
        // changes, in the poll.
        let revision = agentPanesRevision
        if !events.isEmpty || revision != polledAgentPanesRevision { delegate?.coreDidHandleEvents(self) }
        polledAgentPanesRevision = revision
    }

    // MARK: Windows and layout

    func openWindow() -> UInt64 { pytty_app_open_window(handle) }
    func closeWindow(_ window: UInt64) { pytty_app_close_window(handle, window) }
    func closePane(_ pane: PaneID) { pytty_app_close_pane(handle, pane.raw) }
    func window(of pane: PaneID) -> UInt64 { pytty_app_window_of(handle, pane.raw) }
    func focusedPane(_ window: UInt64) -> PaneID? {
        let id = pytty_app_focused_pane(handle, window)
        return id == 0 ? nil : PaneID(id)
    }
    func setWindowFocused(_ window: UInt64, _ focused: Bool) { pytty_app_set_window_focused(handle, window, focused) }
    @discardableResult func focus(_ pane: PaneID) -> Bool { pytty_app_focus_pane(handle, pane.raw) }

    // MARK: Desktop notifications of panes (ADR 0002)

    /// The user looks at the pane: its window has the keyboard focus, its tab is selected and
    /// it is the focused pane. A pane in view gets no desktop notification.
    func paneInView(_ pane: PaneID) -> Bool { pytty_app_pane_in_view(handle, pane.raw) }
    /// The id to post a desktop notification about `pane` with; nil when the pane is gone.
    /// A `WITHDRAW_NOTIFICATION` event names it when the pane comes into view or closes.
    func registerNotification(_ pane: PaneID) -> UInt64? {
        let id = pytty_app_register_notification(handle, pane.raw)
        return id == 0 ? nil : id
    }
    /// When the app ends: the notifications that are still on the desktop (the core forgets them).
    func takeNotifications() -> [UInt64] {
        var ids: [UInt64] = []
        withUnsafeMutablePointer(to: &ids) { sink in
            pytty_app_take_notifications(handle, { userdata, event in
                guard let userdata, let event else { return }
                userdata.assumingMemoryBound(to: [UInt64].self).pointee.append(event.pointee.count)
            }, sink)
        }
        return ids
    }
    func selectTab(window: UInt64, tab: UInt64) { pytty_app_select_tab(handle, window, tab) }
    func setRatio(_ split: SplitID, _ ratio: Double) { pytty_app_set_split_ratio(handle, split.raw, Float(ratio)) }
    func setTabDragging(_ window: UInt64, _ dragging: Bool) {
        pytty_app_set_tab_dragging(handle, window, dragging)
    }
    /// `window` nil: into a new window.
    func moveTab(_ tab: UInt64, to window: UInt64?, index: Int) {
        pytty_app_move_tab(handle, tab, window ?? 0, max(0, index))
    }
    /// A pane dragged by its title bar and dropped on `target`: it goes to that side of it.
    @discardableResult
    func movePane(_ pane: PaneID, onto target: PaneID, side: PaneSide) -> Bool {
        let direction = switch side {
        case .left: PYTTY_DIRECTION_LEFT
        case .right: PYTTY_DIRECTION_RIGHT
        case .up: PYTTY_DIRECTION_UP
        case .down: PYTTY_DIRECTION_DOWN
        }
        return pytty_app_move_pane(handle, pane.raw, target.raw, direction)
    }
    func setAppearance(dark: Bool) { pytty_app_set_appearance(handle, dark) }
    var windowPadding: Double { Double(pytty_app_window_padding(handle)) }
    /// `[window] opacity`; below 1 windows are translucent (blurred with `window.blur`).
    var windowOpacity: Double { Double(pytty_app_window_opacity(handle)) }

    func initialGrid(pane: PaneID, fontSize: Double, scale: Double) -> PyTTYGrid {
        pytty_app_initial_grid(handle, pane.raw, Float(fontSize), Float(scale))
    }

    /// A tmux tab as tmux lays it out, in cells; nil for other tabs.
    func tmuxCells(_ tab: UInt64) -> TmuxGrid? {
        var panes: [PaneID: CellRect] = [:]
        let total = withUnsafeMutablePointer(to: &panes) { sink in
            pytty_app_tmux_cells(handle, tab, { userdata, cells in
                guard let userdata, let c = cells?.pointee else { return }
                userdata.assumingMemoryBound(to: [PaneID: CellRect].self).pointee[PaneID(c.pane)] =
                    CellRect(col: Int(c.col), row: Int(c.row), cols: Int(c.cols), rows: Int(c.rows))
            }, sink)
        }
        guard total.cols > 0, !panes.isEmpty else { return nil }
        return TmuxGrid(cols: Int(total.cols), rows: Int(total.rows), panes: panes)
    }

    func snapshot(_ window: UInt64) -> WindowLayout? {
        guard let s = pytty_app_snapshot(handle, window) else { return nil }
        defer { pytty_snapshot_free(s) }
        let w = s.pointee
        let tabs = UnsafeBufferPointer(start: w.tabs, count: w.tab_count).compactMap { tab -> TabLayout? in
            let flat = UnsafeBufferPointer(start: tab.nodes, count: tab.node_count).map { n in
                FlatLayoutNode(
                    pane: n.pane, split: n.split,
                    axis: n.axis == PYTTY_AXIS_VERTICAL ? .vertical : .horizontal,
                    ratio: Double(n.ratio), first: Int(n.first), second: Int(n.second))
            }
            guard let root = PaneNode(flat: flat) else { return nil }
            let zoomRoot: ZoomRoot? = tab.zoomed_split != 0
                ? .split(SplitID(tab.zoomed_split))
                : tab.zoomed_pane != 0 ? .pane(PaneID(tab.zoomed_pane)) : nil
            return TabLayout(id: tab.id, title: String(cString: tab.title), focused: PaneID(tab.focused_pane),
                             zoomRoot: zoomRoot, titleBars: tab.title_bars, root: root)
        }
        return WindowLayout(id: w.id, activeTab: Int(w.active_tab), fontSize: Double(w.font_size),
                            pinned: UnsafeBufferPointer(start: w.pinned_panes, count: w.pinned_count).map(PaneID.init), tabs: tabs)
    }

    // MARK: Actions

    @discardableResult
    func perform(_ id: String, pane: PaneID?) -> Bool {
        pytty_app_perform(handle, id, pane?.raw ?? 0)
    }

    func actionState(_ id: String, pane: PaneID?) -> PyTTYActionState {
        pytty_app_action_state(handle, id, pane?.raw ?? 0)
    }

    /// Every action with its title and first shortcut, by id (menus).
    func actions() -> [String: CoreActionInfo] {
        Dictionary(actionList().map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
    }

    /// Every action in the core's order (window, tab, pane, edit, find, view, app).
    func actionList() -> [CoreActionInfo] {
        var result: [CoreActionInfo] = []
        withUnsafeMutablePointer(to: &result) { sink in
            pytty_app_actions(handle, 0, { userdata, info in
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

    /// A row of the broadcast chooser: an action with its state for the pane.
    struct BroadcastChoice {
        var id: String
        var title: String
        var enabled: Bool
        var checked: Bool
    }

    /// What the broadcast chooser offers at `pane`, top to bottom (`PYTTY_UI_BROADCAST_CHOOSER`);
    /// nil is a separator.
    func broadcastChoices(_ pane: PaneID) -> [BroadcastChoice?] {
        var result: [BroadcastChoice?] = []
        withUnsafeMutablePointer(to: &result) { sink in
            pytty_app_broadcast_choices(handle, pane.raw, { userdata, info in
                guard let userdata, let i = info?.pointee else { return }
                let choice = i.id.map {
                    BroadcastChoice(id: String(cString: $0), title: String(cString: i.title),
                                    enabled: i.enabled, checked: i.checked)
                }
                userdata.assumingMemoryBound(to: [BroadcastChoice?].self).pointee.append(choice)
            }, sink)
        }
        return result
    }

    // MARK: Input, clipboard, selection

    func paste(_ text: String, pane: PaneID) -> PyTTYPasteOutcome {
        var text = text
        return text.withUTF8 { pytty_app_paste(handle, pane.raw, UnsafeRawPointer($0.baseAddress)?.assumingMemoryBound(to: CChar.self), $0.count) }
    }

    /// The core's text for files dropped on `pane` (quoted for the shell, no trailing space);
    /// `confirm` means ask the user before typing it. nil when there is nothing to type.
    func droppedPaths(_ paths: [String], pane: PaneID) -> (text: String, confirm: Bool)? {
        var cPaths: [UnsafePointer<CChar>?] = paths.map { UnsafePointer(strdup($0)) }
        defer { cPaths.forEach { free(UnsafeMutablePointer(mutating: $0)) } }
        var confirm = false
        guard let raw = pytty_app_dropped_paths(handle, pane.raw, &cPaths, cPaths.count, &confirm) else { return nil }
        defer { pytty_string_free(raw) }
        return (String(cString: raw), confirm)
    }

    /// Copies files to the machine of `pane`, when that is not this Mac: `FILES_READY` or
    /// `FILES_FAILED` follows. False when the program in the pane can read the paths as they are.
    func sendFiles(_ paths: [String], pane: PaneID) -> Bool {
        var cPaths: [UnsafePointer<CChar>?] = paths.map { UnsafePointer(strdup($0)) }
        defer { cPaths.forEach { free(UnsafeMutablePointer(mutating: $0)) } }
        return pytty_app_send_files(handle, pane.raw, &cPaths, cPaths.count)
    }

    /// Saves `data` as a file `name` on the machine of `pane`; the events of `sendFiles` follow.
    func sendData(_ data: Data, name: String, pane: PaneID) {
        data.withUnsafeBytes {
            pytty_app_send_data(handle, pane.raw, name, $0.bindMemory(to: UInt8.self).baseAddress, $0.count)
        }
    }

    /// `text` for a confirmation dialog: control characters visible, a long text cut in the middle.
    func textPreview(_ text: String) -> String {
        guard let raw = pytty_text_preview(text) else { return text }
        defer { pytty_string_free(raw) }
        return String(cString: raw)
    }

    /// What the dialog says about dropped paths that the core flags.
    var droppedPathsWarning: String {
        guard let raw = pytty_dropped_paths_warning() else { return "" }
        defer { pytty_string_free(raw) }
        return String(cString: raw)
    }

    func pasteUnchecked(_ text: String, pane: PaneID) {
        var text = text
        text.withUTF8 { pytty_app_paste_unchecked(handle, pane.raw, UnsafeRawPointer($0.baseAddress)?.assumingMemoryBound(to: CChar.self), $0.count) }
    }

    /// Paste Escaped: types `text` as one argument, quoted for the shell. Nil when it typed
    /// (or the text is empty); else nothing was typed and this is the quoted text to confirm.
    func pasteEscaped(_ text: String, pane: PaneID) -> String? {
        var text = text
        return Self.owned(text.withUTF8 {
            pytty_app_paste_escaped(handle, pane.raw, UnsafeRawPointer($0.baseAddress)?.assumingMemoryBound(to: CChar.self), $0.count)
        })
    }

    func composerOpen(pane: PaneID) -> Bool {
        pytty_app_composer_open(handle, pane.raw)
    }

    func setComposerOpen(_ open: Bool, pane: PaneID) {
        pytty_app_set_composer_open(handle, pane.raw, open)
    }

    func composerDraft(pane: PaneID) -> String {
        Self.owned(pytty_app_composer_draft(handle, pane.raw)) ?? ""
    }

    func setComposerDraft(_ text: String, pane: PaneID) {
        var text = text
        text.withUTF8 {
            pytty_app_set_composer_draft(handle, pane.raw, UnsafeRawPointer($0.baseAddress)?.assumingMemoryBound(to: CChar.self), $0.count)
        }
    }

    @discardableResult
    func sendComposer(_ text: String, pane: PaneID, submit: Bool) -> Bool {
        var text = text
        return text.withUTF8 {
            pytty_app_send_composer(handle, pane.raw, UnsafeRawPointer($0.baseAddress)?.assumingMemoryBound(to: CChar.self), $0.count, submit)
        }
    }

    /// A string the core gave away, freed; nil for NULL.
    static func owned(_ raw: UnsafeMutablePointer<CChar>?) -> String? {
        guard let raw else { return nil }
        defer { pytty_string_free(raw) }
        return String(cString: raw)
    }

    func hasSelection(_ pane: PaneID) -> Bool { pytty_app_has_selection(handle, pane.raw) }

    func selectionText(_ pane: PaneID) -> String? {
        guard let s = pytty_app_selection_text(handle, pane.raw) else { return nil }
        defer { pytty_string_free(s) }
        return String(cString: s)
    }

    /// Starts the `pytty` CLI's socket; nil uses the default location. False when it is
    /// taken (another instance) or cannot be created.
    @discardableResult
    func startIPC(socketPath: String?) -> Bool { pytty_app_start_ipc(handle, socketPath) }

    func cursorBlinking(_ pane: PaneID) -> Bool { pytty_app_cursor_blinking(handle, pane.raw) }
    func cursorBlinkEpoch(_ pane: PaneID) -> UInt64 { pytty_app_cursor_blink_epoch(handle, pane.raw) }
    func setCursorBlink(_ pane: PaneID, on: Bool) { pytty_app_set_cursor_blink_on(handle, pane.raw, on) }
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

    init(_ s: PyTTYSearchStatus) {
        total = Int(s.total_matches)
        selected = s.selected < 0 ? nil : Int(s.selected)
        truncated = s.truncated
    }
}

extension Core {
    /// Searches a pane (empty pattern closes the search). Returns the status, or the error
    /// message for an invalid regex (the previous search stays).
    func search(_ pane: PaneID, pattern: String, regex: Bool, caseSensitive: Bool?) -> Result<SearchStatus, SearchError> {
        let mode = caseSensitive.map { $0 ? PYTTY_SEARCH_CASE_SENSITIVE : PYTTY_SEARCH_CASE_INSENSITIVE }
            ?? PYTTY_SEARCH_CASE_SMART
        var status = PyTTYSearchStatus()
        var error: UnsafeMutablePointer<CChar>?
        guard pytty_app_search(handle, pane.raw, pattern, regex, mode, &status, &error) else {
            defer { pytty_string_free(error) }
            return .failure(SearchError(message: error.map { String(cString: $0) } ?? "invalid pattern"))
        }
        return .success(SearchStatus(status))
    }

    func searchStatus(_ pane: PaneID) -> SearchStatus { SearchStatus(pytty_app_search_status(handle, pane.raw)) }
}

/// A core call that failed with a message for the user (search, import).
struct SearchError: Error { let message: String }

// MARK: - Config

/// One page in the settings sidebar (`pytty_settings_pages`), in the canonical cross-platform
/// order (`pytty_core::config::SETTINGS_PAGES`).
struct SettingsPageDef: Identifiable {
    enum Kind {
        case sections
        case profiles
        case shortcuts
        case entries(EntryKind)
    }

    var id: String
    var title: String
    var kind: Kind
    var sections: [String]
    var entries: [EntryKind]
}

/// One option of the config schema (docs/config.md), values as TOML literals.
struct ConfigOption: Identifiable {
    var key: String
    var section: String
    var sectionTitle: String
    var title: String
    var help: String
    var kind: PyTTYOptionKind
    var min: Double
    var max: Double
    var choices: [(value: String, label: String)]
    var defaultValue: String
    /// Empty when unset (the default applies).
    var value: String
    /// `PROFILE`: what to do when there is no profile or `value` names a missing one; else empty.
    var note: String
    /// `PROFILE`: `value` names a profile that does not exist.
    var missing: Bool
    /// `PERCENT_OR_COUNT`: what a whole number counts, "rows" or "columns"; else empty.
    var unit: String

    var id: String { key }
    /// The value in effect.
    var effective: String { value.isEmpty ? defaultValue : value }
}

/// An option that the search of the settings window found (`pytty_app_search_options`).
struct OptionMatch {
    var key: String
    var section: String
    var sectionTitle: String
    var title: String
    /// Character offsets of `title` to embolden; none when only another text matched.
    var matched: [Int]
}

struct ColorSchemeInfo: Hashable {
    var name: String
    var title: String
    var dark: Bool
    var darkBackground: UInt32
    var darkPalette: [UInt32]
    var lightBackground: UInt32
    var lightPalette: [UInt32]

    func swatches(dark: Bool) -> (background: UInt32, palette: [UInt32]) {
        dark ? (darkBackground, darkPalette) : (lightBackground, lightPalette)
    }
}

/// Resolved 0xRRGGBB colours for a settings theme preview (`pytty_app_theme_preview`).
struct ThemePreviewInfo: Equatable {
    var background: UInt32
    var foreground: UInt32
    var ansi: [UInt32]
    var ansiText: [UInt32]
    var boldAnsiText: [UInt32]
    var selectionFg: UInt32
    var selectionBg: UInt32
    var cursorFg: UInt32
    var cursorBg: UInt32

    init(_ p: PyTTYThemePreview) {
        background = p.background
        foreground = p.foreground
        ansi = withUnsafeBytes(of: p.ansi) { Array($0.bindMemory(to: UInt32.self)) }
        ansiText = withUnsafeBytes(of: p.ansi_text) { Array($0.bindMemory(to: UInt32.self)) }
        boldAnsiText = withUnsafeBytes(of: p.bold_ansi_text) { Array($0.bindMemory(to: UInt32.self)) }
        selectionFg = p.selection_fg
        selectionBg = p.selection_bg
        cursorFg = p.cursor_fg
        cursorBg = p.cursor_bg
    }
}

extension ConfigOption {
    /// A copy of an option of a callback (its strings are valid only during the callback).
    init(_ o: PyTTYConfigOption) {
        let choices = UnsafeBufferPointer(start: o.choices, count: o.choice_count).map {
            (value: String(cString: $0.value), label: String(cString: $0.label))
        }
        self.init(
            key: String(cString: o.key), section: String(cString: o.section),
            sectionTitle: String(cString: o.section_title), title: String(cString: o.title),
            help: String(cString: o.help), kind: o.kind, min: o.min, max: o.max, choices: choices,
            defaultValue: String(cString: o.default_value), value: String(cString: o.value),
            note: String(cString: o.note), missing: o.missing, unit: String(cString: o.unit))
    }

    /// The option sits in `colors`, `dark_colors` or `light_colors` (also in a profile): the core
    /// says that no window shows a page of them, only the ones the file sets.
    var isColorOverride: Bool { pytty_config_is_color_override_section(section) }

    /// The file sets this option to something else than the default.
    var isSetAwayFromDefault: Bool { !value.isEmpty && value != defaultValue }

    /// A field of a profile (`profiles.<name>.<field>`): unset means the general setting.
    var isProfileField: Bool { key.hasPrefix("profiles.") }
}

extension Core {
    static func settingsPages() -> [SettingsPageDef] {
        var result: [SettingsPageDef] = []
        withUnsafeMutablePointer(to: &result) { sink in
            pytty_settings_pages({ userdata, page in
                guard let userdata, let p = page?.pointee else { return }
                let sections: [String] = UnsafeBufferPointer(start: p.sections, count: p.section_count)
                    .compactMap { $0.map { String(cString: $0) } }
                let entries: [EntryKind] = UnsafeBufferPointer(start: p.entries, count: p.entry_count)
                    .compactMap { EntryKind(rawValue: $0) }
                let kind: SettingsPageDef.Kind
                switch p.kind {
                case PYTTY_SETTINGS_PAGE_KIND_PROFILES: kind = .profiles
                case PYTTY_SETTINGS_PAGE_KIND_SHORTCUTS: kind = .shortcuts
                case PYTTY_SETTINGS_PAGE_KIND_ENTRIES: kind = .entries(entries.first ?? .trigger)
                default: kind = .sections
                }
                userdata.assumingMemoryBound(to: [SettingsPageDef].self).pointee.append(SettingsPageDef(
                    id: String(cString: p.id), title: String(cString: p.title),
                    kind: kind, sections: sections, entries: entries))
            }, sink)
        }
        return result
    }

    func configOptions() -> [ConfigOption] {
        var result: [ConfigOption] = []
        withUnsafeMutablePointer(to: &result) { sink in
            pytty_app_config_options(handle, { userdata, option in
                guard let userdata, let o = option?.pointee else { return }
                userdata.assumingMemoryBound(to: [ConfigOption].self).pointee.append(ConfigOption(o))
            }, sink)
        }
        return result
    }

    /// The options that the search of the settings window finds for `query`, best first: the
    /// same options in the same order as the core gives Linux and Windows.
    func searchOptions(_ query: String) -> [OptionMatch] {
        var result: [OptionMatch] = []
        withUnsafeMutablePointer(to: &result) { sink in
            pytty_app_search_options(handle, query, { userdata, match in
                guard let userdata, let m = match?.pointee else { return }
                userdata.assumingMemoryBound(to: [OptionMatch].self).pointee.append(OptionMatch(
                    key: String(cString: m.key), section: String(cString: m.section),
                    sectionTitle: String(cString: m.section_title), title: String(cString: m.title),
                    matched: UnsafeBufferPointer(start: m.matched, count: m.matched_count).map { Int($0) }))
            }, sink)
        }
        return result
    }

    /// The value in effect for `key` as a TOML literal, nil for an unknown key.
    func config(_ key: String) -> String? {
        guard let raw = pytty_app_config_get(handle, key) else { return nil }
        defer { pytty_string_free(raw) }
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
        if pytty_app_set_config(handle, key, value, &error) { return nil }
        defer { pytty_string_free(error) }
        return error.map { String(cString: $0) } ?? "could not set \(key)"
    }

    var configPath: String? {
        guard let raw = pytty_app_config_path(handle) else { return nil }
        defer { pytty_string_free(raw) }
        return String(cString: raw)
    }

    func colorSchemes() -> [ColorSchemeInfo] {
        var result: [ColorSchemeInfo] = []
        withUnsafeMutablePointer(to: &result) { sink in
            pytty_app_color_schemes(handle, { userdata, scheme in
                guard let userdata, let s = scheme?.pointee else { return }
                let darkPalette = withUnsafeBytes(of: s.dark_palette) { Array($0.bindMemory(to: UInt32.self)) }
                let lightPalette = withUnsafeBytes(of: s.light_palette) { Array($0.bindMemory(to: UInt32.self)) }
                userdata.assumingMemoryBound(to: [ColorSchemeInfo].self).pointee.append(
                    ColorSchemeInfo(
                        name: String(cString: s.name), title: String(cString: s.title), dark: s.dark,
                        darkBackground: s.dark_background, darkPalette: darkPalette,
                        lightBackground: s.light_background, lightPalette: lightPalette))
            }, sink)
        }
        return result
    }

    func themePreview(dark: Bool, profile: String? = nil, scheme: String? = nil) -> ThemePreviewInfo {
        ThemePreviewInfo(pytty_app_theme_preview(handle, dark, profile, scheme))
    }

    func chromeIsDark(systemDark: Bool) -> Bool { pytty_app_chrome_is_dark(handle, systemDark) }
    var windowBlur: Bool { pytty_app_window_blur(handle) }
    /// `[window] tab_bar_buttons`: show the buttons at the leading end of the title bar.
    var tabBarButtons: Bool { configBool("window.tab_bar_buttons") ?? true }
}

// MARK: - Config problems

/// A config problem with its fix (ADR 0004); the core decides the words and the action.
struct ConfigProblemInfo: Identifiable, Equatable {
    var text: String
    var title: String
    var subtitle: String
    var fixLabel: String
    var fixDescription: String
    var confirmHeading: String
    var confirmBody: String
    var confirmAccept: String
    /// The option the problem is about (`font.size`, `profiles.work.font_size`); empty: none.
    var option: String

    var id: String { text }

    /// A copy of a problem of a callback (its strings are valid only during the callback).
    init(_ p: PyTTYConfigProblem) {
        text = String(cString: p.text)
        title = String(cString: p.title)
        subtitle = String(cString: p.subtitle)
        fixLabel = String(cString: p.fix_label)
        fixDescription = String(cString: p.fix_description)
        confirmHeading = String(cString: p.confirm_heading)
        confirmBody = String(cString: p.confirm_body)
        confirmAccept = String(cString: p.confirm_accept)
        option = String(cString: p.option)
    }
}

/// The banner row of a newer installed build (`Core.updateNotice`).
struct UpdateNoticeInfo: Equatable {
    var text: String
    var version: String?
    var relaunchLabel: String
    var dismissLabel: String
    var declineLabel: String
}

/// The banner of the terminal windows: the first problem and a second button.
struct ConfigBannerInfo: Equatable {
    var text: String
    var first: ConfigProblemInfo
    var showsProblems: Bool
    var moreLabel: String
}

extension Core {
    func configProblems() -> [ConfigProblemInfo] {
        var result: [ConfigProblemInfo] = []
        withUnsafeMutablePointer(to: &result) { sink in
            pytty_app_config_problems(handle, { userdata, problem in
                guard let userdata, let p = problem?.pointee else { return }
                userdata.assumingMemoryBound(to: [ConfigProblemInfo].self).pointee.append(ConfigProblemInfo(p))
            }, sink)
        }
        return result
    }

    /// Nil when the config has no problems: hide the banner.
    func configBanner() -> ConfigBannerInfo? {
        var result: ConfigBannerInfo?
        withUnsafeMutablePointer(to: &result) { sink in
            pytty_app_config_banner(handle, { userdata, banner in
                guard let userdata, let b = banner?.pointee else { return }
                userdata.assumingMemoryBound(to: ConfigBannerInfo?.self).pointee = ConfigBannerInfo(
                    text: String(cString: b.text), first: ConfigProblemInfo(b.first),
                    showsProblems: b.more == PYTTY_BANNER_MORE_SHOW_PROBLEMS, moreLabel: String(cString: b.more_label))
            }, sink)
        }
        return result
    }

    /// Applies the fix of the problem with this `text`. Returns the error message on failure.
    func fixConfigProblem(_ text: String) -> String? {
        var error: UnsafeMutablePointer<CChar>?
        if pytty_app_fix_config_problem(handle, text, &error) { return nil }
        defer { pytty_string_free(error) }
        return error.map { String(cString: $0) } ?? "could not fix the problem"
    }

    /// Whether the file sets `key`, also to a value that pytty skips.
    func configIsSet(_ key: String) -> Bool { pytty_app_config_is_set(handle, key) }
}

// MARK: - Profiles

/// A profile of the config, for the Profiles page.
struct ProfileInfo: Hashable {
    var name: String
    /// What uses it ("Default profile, hotkey window"); empty when only the menus and the
    /// palette can.
    var summary: String
}

extension Core {
    /// What a profile is and where pytty uses one.
    static var profilesDescription: String {
        guard let raw = pytty_profiles_description() else { return "" }
        defer { pytty_string_free(raw) }
        return String(cString: raw)
    }

    func profiles() -> [ProfileInfo] {
        var result: [ProfileInfo] = []
        withUnsafeMutablePointer(to: &result) { sink in
            pytty_app_profiles(handle, { userdata, profile in
                guard let userdata, let p = profile?.pointee else { return }
                userdata.assumingMemoryBound(to: [ProfileInfo].self).pointee.append(
                    ProfileInfo(name: String(cString: p.name), summary: String(cString: p.summary)))
            }, sink)
        }
        return result
    }

    /// The fields of profile `name` as options; write them with `setConfig`.
    func profileOptions(_ name: String) -> [ConfigOption] {
        var result: [ConfigOption] = []
        withUnsafeMutablePointer(to: &result) { sink in
            pytty_app_profile_options(handle, name, { userdata, option in
                guard let userdata, let o = option?.pointee else { return }
                userdata.assumingMemoryBound(to: [ConfigOption].self).pointee.append(ConfigOption(o))
            }, sink)
        }
        return result
    }

    /// Why a new profile, or profile `renaming` after a rename, cannot be called `name`;
    /// nil when it can.
    func checkProfileName(_ name: String, renaming: String?) -> String? {
        let raw = if let renaming {
            pytty_app_check_profile_name(handle, name, renaming)
        } else {
            pytty_app_check_profile_name(handle, name, nil)
        }
        guard let raw else { return nil }
        defer { pytty_string_free(raw) }
        return String(cString: raw)
    }

    /// What a delete of profile `name` changes, for the question before it.
    func profileDeleteText(_ name: String) -> String {
        guard let raw = pytty_app_profile_delete_text(handle, name) else { return "" }
        defer { pytty_string_free(raw) }
        return String(cString: raw)
    }

    /// These return the error message on failure.
    @discardableResult
    func createProfile(_ name: String) -> String? {
        var error: UnsafeMutablePointer<CChar>?
        return profileResult(pytty_app_create_profile(handle, name, &error), error)
    }

    @discardableResult
    func duplicateProfile(_ source: String, as name: String) -> String? {
        var error: UnsafeMutablePointer<CChar>?
        return profileResult(pytty_app_duplicate_profile(handle, source, name, &error), error)
    }

    @discardableResult
    func renameProfile(_ old: String, to new: String) -> String? {
        var error: UnsafeMutablePointer<CChar>?
        return profileResult(pytty_app_rename_profile(handle, old, new, &error), error)
    }

    @discardableResult
    func deleteProfile(_ name: String) -> String? {
        var error: UnsafeMutablePointer<CChar>?
        return profileResult(pytty_app_delete_profile(handle, name, &error), error)
    }

    @discardableResult
    func resetProfile(_ name: String) -> String? {
        var error: UnsafeMutablePointer<CChar>?
        return profileResult(pytty_app_reset_profile(handle, name, &error), error)
    }

    @discardableResult
    func resetAllSettings() -> String? {
        var error: UnsafeMutablePointer<CChar>?
        if pytty_app_reset_all_settings(handle, &error) { return nil }
        defer { pytty_string_free(error) }
        return error.map { String(cString: $0) } ?? "settings could not be reset"
    }

    private func profileResult(_ ok: Bool, _ error: UnsafeMutablePointer<CChar>?) -> String? {
        if ok { return nil }
        defer { pytty_string_free(error) }
        return error.map { String(cString: $0) } ?? "the profile could not be changed"
    }
}

// MARK: - Editors

/// An editor for `links.editor`, copied out of the C callback.
struct EditorChoice {
    /// nil for a chosen program that is no known editor.
    var name: String?
    /// The `links.editor` value.
    var command: String
    /// The `links.editor_in_terminal` value (not for a program that is no known editor).
    var inTerminal: Bool

    init(_ e: PyTTYEditor) {
        name = e.name.map { String(cString: $0) }
        command = String(cString: e.command)
        inTerminal = e.in_terminal
    }
}

extension Core {
    /// The known editors that are installed (found in `PATH` or at their usual place), in
    /// the order of the menu.
    static func installedEditors() -> [EditorChoice] {
        var result: [EditorChoice] = []
        withUnsafeMutablePointer(to: &result) { sink in
            pytty_installed_editors({ userdata, editor in
                guard let userdata, let editor else { return }
                userdata.assumingMemoryBound(to: [EditorChoice].self).pointee.append(EditorChoice(editor.pointee))
            }, sink)
        }
        return result
    }

    /// Why `command` cannot be the `links.editor` value or the program of a rule of Open Links;
    /// nil when it can run.
    static func editorProblem(_ command: String) -> String? {
        guard let raw = pytty_editor_problem(command) else { return nil }
        defer { pytty_string_free(raw) }
        return String(cString: raw)
    }

    /// The `links.editor` value for a program that the user chose: the command of the known
    /// editor of that name (or of that app bundle), else the program alone.
    static func editor(forProgram path: String) -> EditorChoice? {
        var result: EditorChoice?
        withUnsafeMutablePointer(to: &result) { sink in
            pytty_editor_for_program(path, { userdata, editor in
                guard let userdata, let editor else { return }
                userdata.assumingMemoryBound(to: EditorChoice?.self).pointee = EditorChoice(editor.pointee)
            }, sink)
        }
        return result
    }
}

// MARK: - Links, status, sessions, global search

/// One pane's matches in Find in All Panes.
struct PaneMatches: Identifiable {
    var pane: PaneID
    var window: UInt64
    var count: Int
    var complete: Bool
    /// The newest match's line and the match's range in it.
    var preview: String?
    var match: Range<String.Index>?
    var id: UInt64 { pane.raw }
}

extension Core {
    /// Cmd held over a pane: underline the link at that pixel; false removes it.
    @discardableResult
    func setHover(_ pane: PaneID, at p: CGPoint, held: Bool) -> Bool {
        pytty_app_set_hover(handle, pane.raw, Float(p.x), Float(p.y), held)
    }

    func openLink(_ pane: PaneID, at p: CGPoint) -> Bool {
        pytty_app_open_link(handle, pane.raw, Float(p.x), Float(p.y))
    }

    func mouseShape(_ pane: PaneID) -> PyTTYMouseShape { pytty_app_mouse_shape(handle, pane.raw) }

    /// The IME composition, caret as a UTF-8 byte offset; nil ends it.
    func setPreedit(_ pane: PaneID, text: String?, caret: Int) {
        pytty_app_set_preedit(handle, pane.raw, text, caret)
    }

    func answerClipboardRead(_ pane: PaneID, primary: Bool, text: String?) {
        guard var text else {
            pytty_app_answer_clipboard_read(handle, pane.raw, primary, nil, 0)
            return
        }
        text.withUTF8 {
            pytty_app_answer_clipboard_read(handle, pane.raw, primary,
                                            UnsafeRawPointer($0.baseAddress)?.assumingMemoryBound(to: CChar.self), $0.count)
        }
    }

    /// The visible screen for VoiceOver (UTF-16 offsets).
    func accessibilityText(_ pane: PaneID) -> (text: String, lineStarts: [Int], cursor: Int?, selection: NSRange?) {
        guard let raw = pytty_app_accessibility_text(handle, pane.raw) else { return ("", [0], nil, nil) }
        defer { pytty_accessibility_text_free(raw) }
        let a = raw.pointee
        let starts = UnsafeBufferPointer(start: a.line_starts, count: a.line_count).map { Int($0) }
        return (String(cString: a.text), starts.isEmpty ? [0] : starts,
                a.cursor < 0 ? nil : Int(a.cursor),
                a.selection_start < 0 ? nil : NSRange(location: Int(a.selection_start), length: Int(a.selection_length)))
    }

    func contentGeneration(_ pane: PaneID) -> UInt64 { pytty_app_content_generation(handle, pane.raw) }

    /// Whether quitting leaves programs running in the process daemon (`[restore] processes`).
    var keepsPrograms: Bool { pytty_app_keeps_programs(handle) }

    /// A close the core waits to have confirmed (`PYTTY_UI_CONFIRM_CLOSE`).
    struct CloseRequest {
        var action: PyTTYCloseAction
        var pane: PaneID
        var busyCount: Int
        /// The running programs' names, without duplicates.
        var programs: [String]
        var heading: String
        var body: String
        var confirm: String
    }

    func closeRequest(_ id: UInt64) -> CloseRequest? {
        var result: CloseRequest?
        withUnsafeMutablePointer(to: &result) { sink in
            _ = pytty_app_close_request(handle, id, { userdata, request in
                guard let userdata, let r = request?.pointee else { return }
                let programs = String(cString: r.programs).split(separator: "\n").map(String.init)
                userdata.assumingMemoryBound(to: CloseRequest?.self).pointee = CloseRequest(
                    action: r.action,
                    pane: PaneID(r.pane),
                    busyCount: Int(r.busy_count),
                    programs: programs,
                    heading: String(cString: r.heading),
                    body: String(cString: r.body),
                    confirm: String(cString: r.confirm)
                )
            }, sink)
        }
        return result
    }

    /// Answers a close request: close after all, or keep everything.
    func confirmClose(_ id: UInt64, proceed: Bool) { _ = pytty_app_confirm_close(handle, id, proceed) }

    func setWindowFrame(_ window: UInt64, _ frame: NSRect) {
        pytty_app_set_window_frame(handle, window, frame.minX, frame.minY, frame.width, frame.height)
    }

    func windowFrame(_ window: UInt64) -> NSRect? {
        let f = pytty_app_window_frame(handle, window)
        return f.valid ? NSRect(x: f.x, y: f.y, width: f.width, height: f.height) : nil
    }

    /// Full screen is a state for session restore: the frame stays the normal one.
    func setWindowFullScreen(_ window: UInt64, _ fullScreen: Bool) {
        let state = fullScreen ? PYTTY_WINDOW_FULLSCREEN : PYTTY_WINDOW_NORMAL
        pytty_app_set_window_state(handle, window, UInt32(state))
    }

    /// The restored window was full screen.
    func windowWasFullScreen(_ window: UInt64) -> Bool {
        pytty_app_window_state(handle, window) == UInt32(PYTTY_WINDOW_FULLSCREEN)
    }

    func setWindowMinimized(_ window: UInt64, _ minimized: Bool) {
        pytty_app_set_window_minimized(handle, window, minimized)
    }

    func windowWasMinimized(_ window: UInt64) -> Bool {
        pytty_app_window_minimized(handle, window)
    }

    func setWindowWorkspace(_ window: UInt64, _ space: UInt64?) {
        let raw = space.flatMap { Int64(exactly: $0) } ?? -1
        pytty_app_set_window_workspace(handle, window, raw)
    }

    func windowWorkspace(_ window: UInt64) -> UInt64? {
        let raw = pytty_app_window_workspace(handle, window)
        return raw >= 0 ? UInt64(raw) : nil
    }

    /// Reopens the last session (`[restore]`); how many windows came back.
    func finishStartup() { pytty_app_finish_startup(handle) }
    func restoreOnLaunch() -> Int { Int(pytty_app_restore_on_launch(handle)) }
    func saveOnQuit() { pytty_app_save_on_quit(handle) }
    /// Opens the hotkey window: not saved with the session, and its sessions use
    /// `hotkey.profile`. 0 when the shell could not start.
    func openHotkeyWindow() -> UInt64 { pytty_app_open_hotkey_window(handle) }

    // MARK: Updates and relaunch

    func watchInstalledBuild() { pytty_app_watch_installed_build(handle) }
    func checkInstalledBuild() { pytty_app_check_installed_build(handle) }

    func updateNotice() -> UpdateNoticeInfo? {
        var result: UpdateNoticeInfo?
        withUnsafeMutablePointer(to: &result) { sink in
            pytty_app_update_notice(handle, { userdata, raw in
                guard let userdata, let n = raw?.pointee else { return }
                let version = n.version.map { String(cString: $0) }
                userdata.assumingMemoryBound(to: UpdateNoticeInfo?.self).pointee = UpdateNoticeInfo(
                    text: n.text.map { String(cString: $0) } ?? "",
                    version: version?.isEmpty == true ? nil : version,
                    relaunchLabel: n.relaunch_label.map { String(cString: $0) } ?? "Relaunch to Update",
                    dismissLabel: n.dismiss_label.map { String(cString: $0) } ?? "Dismiss",
                    declineLabel: n.decline_label.map { String(cString: $0) } ?? "Do not show again for this version")
            }, sink)
        }
        return result
    }

    func dismissUpdateNotice(neverAgain: Bool) { pytty_app_dismiss_update_notice(handle, neverAgain) }
    var updateWaits: Bool { pytty_app_update_waits(handle) }
    var restarting: Bool { pytty_app_restarting(handle) }
    var restarted: Bool { pytty_app_restarted(handle) }
    func setHotkeyWindowShown(_ shown: Bool) { pytty_app_set_hotkey_window_shown(handle, shown) }
    var waitingHotkeyWindow: UInt64 { pytty_app_waiting_hotkey_window(handle) }
    var hotkeyWasShown: Bool { pytty_app_hotkey_was_shown(handle) }

    /// The frame of the hotkey window on a screen by the core's rule (ADR 0001). All
    /// rectangles are in points with the origin at the top left (y grows down), as the
    /// core wants them; `window` is 0 before the window exists.
    func hotkeyFrame(window: UInt64, work: NSRect, screen: NSRect, scale: CGFloat) -> NSRect {
        func frame(_ r: NSRect) -> PyTTYWindowFrame {
            PyTTYWindowFrame(valid: true, x: r.minX, y: r.minY, width: r.width, height: r.height)
        }
        let f = pytty_app_hotkey_frame(handle, window, frame(work), frame(screen), Float(scale))
        return NSRect(x: f.x, y: f.y, width: f.width, height: f.height)
    }

    /// Starts (or with an empty pattern ends) Find in All Panes.
    func searchAll(pattern: String, regex: Bool, caseSensitive: Bool?) -> Result<[PaneMatches], SearchError> {
        let mode = caseSensitive.map { $0 ? PYTTY_SEARCH_CASE_SENSITIVE : PYTTY_SEARCH_CASE_INSENSITIVE }
            ?? PYTTY_SEARCH_CASE_SMART
        var results: [PaneMatches] = []
        var error: UnsafeMutablePointer<CChar>?
        let ok = withUnsafeMutablePointer(to: &results) { sink in
            pytty_app_search_all(handle, pattern, regex, mode, Self.collectMatches, sink, &error)
        }
        guard ok else {
            defer { pytty_string_free(error) }
            return .failure(SearchError(message: error.map { String(cString: $0) } ?? "invalid pattern"))
        }
        return .success(results)
    }

    func searchResults() -> [PaneMatches] {
        var results: [PaneMatches] = []
        withUnsafeMutablePointer(to: &results) { pytty_app_search_results(handle, Self.collectMatches, $0) }
        return results
    }

    @discardableResult
    func revealMatch(_ pane: PaneID, index: Int = 0) -> Bool { pytty_app_reveal_match(handle, pane.raw, index) }

    private nonisolated static let collectMatches: PyTTYPaneMatchesCallback = { userdata, matches in
        guard let userdata, let m = matches?.pointee else { return }
        var preview: String?
        var range: Range<String.Index>?
        if let raw = m.preview {
            let bytes = Array(UnsafeBufferPointer(start: UnsafeRawPointer(raw).assumingMemoryBound(to: UInt8.self),
                                                   count: strlen(raw)))
            let text = String(decoding: bytes, as: UTF8.self)
            preview = text
            let utf8 = text.utf8
            if m.preview_end <= bytes.count, m.preview_start <= m.preview_end,
               let lo = utf8.index(utf8.startIndex, offsetBy: m.preview_start, limitedBy: utf8.endIndex),
               let hi = utf8.index(utf8.startIndex, offsetBy: m.preview_end, limitedBy: utf8.endIndex) {
                range = lo..<hi
            }
        }
        userdata.assumingMemoryBound(to: [PaneMatches].self).pointee.append(PaneMatches(
            pane: PaneID(m.pane), window: m.window, count: Int(m.match_count), complete: m.complete,
            preview: preview, match: range))
    }
}

// MARK: - Command palette

struct PaletteItem: Identifiable, Equatable {
    var id: String
    var title: String
    var subtitle: String
    var shortcut: String?
    var kind: PyTTYPaletteKind
    /// Character offsets of `title` to embolden.
    var matched: [Int]
    /// False for an action that cannot run now: `subtitle` tells why. Drawn dimmed;
    /// choosing it does nothing and the palette stays open.
    var enabled: Bool
}

extension Core {
    func paletteItems(_ query: String) -> [PaletteItem] { paletteRows(pytty_app_palette_items, query) }

    @discardableResult
    func runPaletteItem(_ id: String) -> Bool { pytty_app_run_palette_item(handle, id) }

    /// The activity list: the panes that need the user, as palette rows (kind
    /// `PYTTY_PALETTE_KIND_PANE`; `runPaletteItem` goes to the pane).
    func activityItems(_ query: String) -> [PaletteItem] { paletteRows(pytty_app_activity_items, query) }

    /// Changes when the activity list can change: compare it after the events of a poll.
    var activityRevision: UInt64 { pytty_app_activity_revision(handle) }

    /// The rows that `list` (`pytty_app_palette_items` or `pytty_app_activity_items`) gives.
    private func paletteRows(
        _ list: (OpaquePointer?, UnsafePointer<CChar>?, PyTTYPaletteCallback?, UnsafeMutableRawPointer?) -> Void,
        _ query: String
    ) -> [PaletteItem] {
        var items: [PaletteItem] = []
        withUnsafeMutablePointer(to: &items) { sink in
            list(handle, query, { userdata, item in
                guard let userdata, let i = item?.pointee else { return }
                userdata.assumingMemoryBound(to: [PaletteItem].self).pointee.append(PaletteItem(
                    id: String(cString: i.id), title: String(cString: i.title), subtitle: String(cString: i.subtitle),
                    shortcut: i.shortcut.map { String(cString: $0) }, kind: i.kind,
                    matched: UnsafeBufferPointer(start: i.matched, count: i.matched_count).map { Int($0) },
                    enabled: i.enabled))
            }, sink)
        }
        return items
    }
}

// MARK: - Insert Path

/// A row of the Insert Path list.
struct PathRow: Equatable {
    var name: String
    var folder: Bool
    /// Character offsets of `name` to embolden.
    var matched: [Int]
}

/// What the Insert Path list shows for a folder.
enum PathList: Equatable {
    /// The core reads the folder: `INSERT_PATH_READY` comes when it is done.
    case loading
    case failed(String)
    case ready([PathRow])
}

/// What Tab or Right does in the Insert Path list (`pytty_app_insert_path_complete`).
enum PathCompletion: Equatable {
    case none
    case query(String)
    case folder(String)
}

extension Core {
    /// The folder of the shell in `pane`, where the list starts; or why there is no list
    /// ("Needs a shell on this machine"), to show at the cursor.
    func insertPathStart(_ pane: PaneID) -> Result<String, SearchError> {
        var reason: UnsafeMutablePointer<CChar>?
        let directory = Self.owned(pytty_app_insert_path_start(handle, pane.raw, &reason))
        let why = Self.owned(reason)
        return directory.map { .success($0) } ?? .failure(SearchError(message: why ?? ""))
    }

    /// The items of `directory` that match `query`, best first. Call it on each keystroke.
    func insertPathItems(_ pane: PaneID, directory: String, query: String) -> PathList {
        var rows: [PathRow] = []
        var failure: UnsafeMutablePointer<CChar>?
        let list = withUnsafeMutablePointer(to: &rows) { sink in
            pytty_app_insert_path_items(handle, pane.raw, directory, query, { userdata, item in
                guard let userdata, let i = item?.pointee else { return }
                userdata.assumingMemoryBound(to: [PathRow].self).pointee.append(PathRow(
                    name: String(cString: i.name), folder: i.folder,
                    matched: UnsafeBufferPointer(start: i.matched, count: i.matched_count).map { Int($0) }))
            }, sink, &failure)
        }
        let text = Self.owned(failure)
        switch list {
        case PYTTY_PATH_LIST_READY: return .ready(rows)
        case PYTTY_PATH_LIST_FAILED: return .failed(text ?? "")
        default: return .loading
        }
    }

    /// What Tab or Right does in the Insert Path list: completes from the start of the name
    /// (shell style) into the filter or enters a folder, never committing a path.
    func insertPathComplete(directory: String, query: String, selected: Int) -> PathCompletion {
        var text: UnsafeMutablePointer<CChar>?
        let kind = pytty_app_insert_path_complete(handle, directory, query, max(0, selected), &text)
        let owned = Self.owned(text)
        switch kind {
        case PYTTY_PATH_COMPLETION_QUERY: return owned.map { .query($0) } ?? .none
        case PYTTY_PATH_COMPLETION_FOLDER: return owned.map { .folder($0) } ?? .none
        default: return .none
        }
    }

    /// Types `path` at the cursor of `pane`, quoted for the shell. Nil when it typed; else
    /// nothing was typed and this is the quoted text to confirm.
    func insertPathCommit(_ pane: PaneID, path: String) -> String? {
        Self.owned(pytty_app_insert_path_commit(handle, pane.raw, path))
    }

    /// The list of `pane` closed: the core forgets its folder.
    func insertPathEnd(_ pane: PaneID) { pytty_app_insert_path_end(handle, pane.raw) }
}

// MARK: - Import from iTerm2

/// What importing iTerm2's settings would change (`pytty_app_import_iterm2_plan`).
struct ITerm2ImportPlan {
    struct Skipped: Identifiable {
        let id: Int
        /// nil for global settings.
        var profile: String?
        var setting: String
        var reason: String
    }

    var profiles: [String]
    var triggers: Int
    var linkRules: Int
    var diff: String
    var skipped: [Skipped]
}

extension Core {
    /// Whether iTerm2's settings exist on this Mac.
    static var iTerm2Available: Bool { pytty_iterm2_available() }

    /// Plans the import (reads only); the core keeps the plan for `applyITerm2Import`.
    func planITerm2Import() -> Result<ITerm2ImportPlan, SearchError> {
        var plan: ITerm2ImportPlan?
        var error: UnsafeMutablePointer<CChar>?
        let ok = withUnsafeMutablePointer(to: &plan) { sink in
            pytty_app_import_iterm2_plan(handle, { userdata, raw in
                guard let userdata, let p = raw?.pointee else { return }
                let skipped = UnsafeBufferPointer(start: p.skipped, count: p.skipped_count).enumerated().map { i, s in
                    ITerm2ImportPlan.Skipped(id: i, profile: s.profile.map { String(cString: $0) },
                                             setting: String(cString: s.setting), reason: String(cString: s.reason))
                }
                userdata.assumingMemoryBound(to: ITerm2ImportPlan?.self).pointee = ITerm2ImportPlan(
                    profiles: String(cString: p.profiles).split(separator: "\n").map(String.init),
                    triggers: p.triggers, linkRules: p.link_rules, diff: String(cString: p.diff), skipped: skipped)
            }, sink, &error)
        }
        defer { pytty_string_free(error) }
        guard ok, let plan else {
            return .failure(SearchError(message: error.map { String(cString: $0) } ?? "nothing to import"))
        }
        return .success(plan)
    }

    /// Writes the planned import; the config reloads by itself.
    func applyITerm2Import() -> Result<Void, SearchError> {
        var error: UnsafeMutablePointer<CChar>?
        defer { pytty_string_free(error) }
        guard pytty_app_import_iterm2_apply(handle, &error) else {
            return .failure(SearchError(message: error.map { String(cString: $0) } ?? "import failed"))
        }
        return .success(())
    }
}

// MARK: - Spaces and the sidebar (ADR 0030)

/// The favicon of a space's project (`PyTTYSpaceSnapshot::icon_*`).
enum ProjectIconInfo: Equatable {
    case svg(Data)
    case pixels(width: Int, height: Int, rgba: Data)
}

/// A space of a window, as `pytty_app_spaces` gives it.
struct SpaceInfo: Equatable {
    var id: UInt64
    /// The name that the user gave, else the directory of its first tab.
    var name: String
    /// The name that the user gave; nil while the name follows the directory.
    var customName: String?
    /// Its machine (`MachineInfo.machine`); nil for this computer.
    var machine: String?
    /// Its tabs in order (the snapshot has only those of the space on screen).
    var tabs: [UInt64]
    /// The favicon of the project of the space, if any.
    var icon: ProjectIconInfo?
}

/// All spaces of a window in their order, and the one on screen.
struct WindowSpaces: Equatable {
    var active: UInt64
    var spaces: [SpaceInfo]

    /// The spaces of the machine on screen (ADR 0037): the rows of the spaces list. The
    /// numbers and the places of the core count in this list.
    var ofShownMachine: [SpaceInfo] {
        let machine = spaces.first { $0.id == active }?.machine
        return spaces.filter { $0.machine == machine }
    }
}

/// A row of the machines list (`pytty_app_machines`).
struct MachineInfo: Equatable {
    /// The name of a `[[hosts]]` entry or an SSH host; nil for this computer.
    var machine: String?
    var name: String
    var active: Bool
    var link: PyTTYMachineLink
    var error: String?
    var state: PyTTYProgramState
}

extension Core {
    /// The frontend shows spaces: set once, before `restoreOnLaunch`.
    func setShowsSpaces(_ shows: Bool) { pytty_app_set_shows_spaces(handle, shows) }

    /// The frontend shows the machines above the spaces: set once, after `setShowsSpaces` and
    /// before `restoreOnLaunch`.
    func setShowsMachines(_ shows: Bool) { pytty_app_set_shows_machines(handle, shows) }

    /// The machines list of the window; empty when there is only this computer. Read it again
    /// when `agentPanesRevision` changes.
    func machines(_ window: UInt64) -> [MachineInfo] {
        var rows: [MachineInfo] = []
        withUnsafeMutablePointer(to: &rows) { sink in
            pytty_app_machines(handle, window, { userdata, row in
                guard let userdata, let r = row?.pointee else { return }
                userdata.assumingMemoryBound(to: [MachineInfo].self).pointee.append(MachineInfo(
                    machine: r.machine.map { String(cString: $0) }, name: String(cString: r.name),
                    active: r.active, link: r.link, error: r.error.map { String(cString: $0) },
                    state: r.state))
            }, sink)
        }
        return rows
    }

    /// A click on a machine (nil: this computer): shows its last space, or a new one. The core
    /// sends `MACHINE_UNREACHABLE` when it does not answer.
    @discardableResult func selectMachine(_ window: UInt64, _ machine: String?) -> Bool {
        pytty_app_select_machine(handle, window, machine)
    }

    func spaces(_ window: UInt64) -> WindowSpaces? {
        guard let s = pytty_app_spaces(handle, window) else { return nil }
        defer { pytty_spaces_free(s) }
        let w = s.pointee
        let spaces = UnsafeBufferPointer(start: w.spaces, count: w.space_count).map { space in
            let icon: ProjectIconInfo? = switch space.icon_kind {
            case PYTTY_PROJECT_ICON_KIND_SVG where space.icon_bytes != nil && space.icon_len > 0:
                .svg(Data(bytes: space.icon_bytes, count: space.icon_len))
            case PYTTY_PROJECT_ICON_KIND_PIXELS where space.icon_bytes != nil && space.icon_len > 0:
                .pixels(width: Int(space.icon_width), height: Int(space.icon_height),
                        rgba: Data(bytes: space.icon_bytes, count: space.icon_len))
            default:
                nil
            }
            return SpaceInfo(id: space.id, name: String(cString: space.name),
                             customName: space.custom_name.map { String(cString: $0) },
                             machine: space.machine.map { String(cString: $0) },
                             tabs: UnsafeBufferPointer(start: space.tabs, count: space.tab_count).map(\.id),
                             icon: icon)
        }
        guard spaces.indices.contains(w.active_space) else { return nil }
        return WindowSpaces(active: spaces[w.active_space].id, spaces: spaces)
    }

    /// Changes when the spaces, a status or an agent pane can have changed (it includes
    /// `pytty_app_spaces_revision`): compare it after the events of a poll.
    var agentPanesRevision: UInt64 { pytty_app_agent_panes_revision(handle) }

    func sidebarShown(_ window: UInt64) -> Bool { pytty_app_sidebar_shown(handle, window) }
    /// The width the user gave the sidebar of the window (points), 200 before.
    func sidebarWidth(_ window: UInt64) -> CGFloat { CGFloat(pytty_app_sidebar_width(handle, window)) }
    func setSidebarWidth(_ window: UInt64, _ width: CGFloat) {
        pytty_app_set_sidebar_width(handle, window, UInt32(max(0, width.rounded())))
    }

    func spaceState(window: UInt64, space: UInt64) -> PyTTYProgramState {
        pytty_app_space_state(handle, window, space)
    }

    /// The state in words ("Working"); nil for no state.
    static func title(of state: PyTTYProgramState) -> String? {
        pytty_program_state_title(state).map { String(cString: $0) }
    }

    /// The herdr state symbol (`×`, `!`, `✓`, `●`, `○`, `·`); nil for no state.
    static func symbol(of state: PyTTYProgramState) -> String? {
        pytty_program_state_symbol(state).map { String(cString: $0) }
    }

    /// The sidebar's vertical divider share in parts of 1000 (100–900), or nil for the default
    /// place (`SidebarSplitLayout.defaultShare`).
    func sidebarSplit(_ window: UInt64) -> UInt32? {
        let share = pytty_app_sidebar_split(handle, window)
        return share == 0 ? nil : share
    }

    @discardableResult
    func setSidebarSplit(_ window: UInt64, share: UInt32?) -> Bool {
        pytty_app_set_sidebar_split(handle, window, share ?? 0)
    }

    /// The order of the agents list of `window` (`grouped` or `priority`).
    func agentsSort(_ window: UInt64) -> PyTTYAgentsSort {
        pytty_app_agents_sort(handle, window)
    }

    static func agentsSortLabel(_ sort: PyTTYAgentsSort) -> String {
        String(cString: pytty_agents_sort_label(sort))
    }

    /// Colours, font family, size, window opacity and `[font] files` for the sidebar.
    struct SidebarLookInfo: Equatable {
        var background: UInt32
        var foreground: UInt32
        var dim: UInt32
        var selected: UInt32
        var selectedForeground: UInt32
        var blocked: UInt32
        var error: UInt32
        var done: UInt32
        var working: UInt32
        var idle: UInt32
        var unknown: UInt32
        var agentIconColors: [UInt32: UInt32]
        var opacity: Double
        var fontFamily: String?
        var fontSize: CGFloat
        var fontFiles: [String]
    }

    static let allAgentIcons: [PyTTYAgentIcon] = [
        PYTTY_AGENT_ICON_ANTIGRAVITY,
        PYTTY_AGENT_ICON_CLAUDE,
        PYTTY_AGENT_ICON_CODEX,
        PYTTY_AGENT_ICON_COPILOT,
        PYTTY_AGENT_ICON_CURSOR,
        PYTTY_AGENT_ICON_GEMINI,
        PYTTY_AGENT_ICON_OPEN_CODE,
        PYTTY_AGENT_ICON_PI,
        PYTTY_AGENT_ICON_OTHER,
    ]

    func sidebarLook() -> SidebarLookInfo {
        let raw = pytty_app_sidebar_look(handle)
        var iconColors: [UInt32: UInt32] = [:]
        for icon in Self.allAgentIcons {
            iconColors[icon.rawValue] = pytty_app_sidebar_agent_icon_color(handle, icon)
        }
        let family = Self.owned(pytty_app_sidebar_font_family(handle))
        var files: [String] = []
        withUnsafeMutablePointer(to: &files) { sink in
            pytty_app_sidebar_font_files(handle, { userdata, item in
                guard let userdata, let item else { return }
                userdata.assumingMemoryBound(to: [String].self).pointee.append(String(cString: item))
            }, sink)
        }
        return SidebarLookInfo(
            background: raw.background, foreground: raw.foreground, dim: raw.dim,
            selected: raw.selected, selectedForeground: raw.selected_foreground,
            blocked: raw.blocked, error: raw.error, done: raw.done,
            working: raw.working, idle: raw.idle, unknown: raw.unknown,
            agentIconColors: iconColors,
            opacity: windowOpacity, fontFamily: family, fontSize: CGFloat(raw.font_size),
            fontFiles: files)
    }

    /// The panes of all tabs of a space, not the pinned panes.
    func panes(ofSpace space: UInt64) -> [PaneID] {
        var panes: [PaneID] = []
        withUnsafeMutablePointer(to: &panes) { sink in
            pytty_app_panes_of_space(handle, space, { userdata, pane in
                userdata?.assumingMemoryBound(to: [PaneID].self).pointee.append(PaneID(pane))
            }, sink)
        }
        return panes
    }

    /// "Tab 1 of logs": where a pane is, for a question about a pane that can be hidden.
    func panePlace(_ pane: PaneID) -> String? { Self.owned(pytty_app_pane_place(handle, pane.raw)) }

    @discardableResult func selectSpace(_ space: UInt64) -> Bool { pytty_app_select_space(handle, space) }
    /// An empty name follows the directory again.
    func renameSpace(_ space: UInt64, _ name: String) { _ = pytty_app_rename_space(handle, space, name) }
    /// A pane of the space, to perform a space action on it (`close_space`, `rename_space`).
    func spacePane(_ space: UInt64) -> PaneID? {
        let pane = pytty_app_space_pane(handle, space)
        return pane == 0 ? nil : PaneID(pane)
    }
    /// Why the space cannot move by `delta` ("The space is first"), nil when it can.
    func moveSpaceUnavailable(_ space: UInt64, by delta: Int) -> String? {
        Self.owned(pytty_app_move_space_unavailable(handle, space, Int32(delta)))
    }
    func moveSpace(_ space: UInt64, by delta: Int) { _ = pytty_app_move_space_by(handle, space, Int32(delta)) }
    func moveSpace(_ space: UInt64, to index: Int) { _ = pytty_app_move_space_to(handle, space, index) }
    /// Why `tab` cannot move to `space` ("Already in that space", "Not for a tmux tab"), nil when it can.
    func moveTabToSpaceUnavailable(_ tab: UInt64, space: UInt64) -> String? {
        Self.owned(pytty_app_move_tab_to_space_unavailable(handle, tab, space))
    }
    @discardableResult func moveTabToSpace(_ tab: UInt64, space: UInt64) -> Bool {
        pytty_app_move_tab_to_space(handle, tab, space)
    }

    /// The selected row of navigation mode in the window, nil while the mode is off there.
    func sidebarNavigation(_ window: UInt64) -> PyTTYSidebarNavigation? {
        let n = pytty_app_sidebar_navigation(handle, window)
        return n.on ? n : nil
    }
    func endSidebarNavigation() { pytty_app_end_sidebar_navigation(handle) }

    /// The rows of the agents list of the window (`pytty_app_agents_list`), including heading
    /// rows in the grouped order. It never asks the PTY; read again when `agentPanesRevision`
    /// changes.
    func agentsList(_ window: UInt64) -> [AgentPaneInfo] {
        var rows: [AgentPaneInfo] = []
        withUnsafeMutablePointer(to: &rows) { sink in
            pytty_app_agents_list(handle, window, { userdata, row in
                guard let userdata, let r = row?.pointee else { return }
                userdata.assumingMemoryBound(to: [AgentPaneInfo].self).pointee.append(AgentPaneInfo(
                    kind: r.kind, pane: PaneID(r.pane), window: r.window, space: r.space, tab: r.tab,
                    heading: String(cString: r.heading),
                    title: r.title.map { String(cString: $0) },
                    name: String(cString: r.name),
                    state: r.state, subtitle: String(cString: r.subtitle),
                    stateText: r.state_text.map { String(cString: $0) },
                    accessibleLabel: String(cString: r.accessible_label),
                    attention: r.attention,
                    icon: r.icon))
            }, sink)
        }
        return rows
    }

    /// A click on an agent row: the pane shows and gets the focus, and the core sends
    /// `ACTIVATE_WINDOW` for another window. End navigation mode first.
    @discardableResult func activatePane(_ pane: PaneID) -> Bool { pytty_app_activate_pane(handle, pane.raw) }
}

/// A row of the agents list (`pytty_app_agents_list`): an agent pane or a space heading.
struct AgentPaneInfo: Equatable {
    var kind: PyTTYAgentRowKind
    var pane: PaneID
    var window: UInt64
    /// The space id; 0 for pinned panes and the Pinned heading.
    var space: UInt64
    var tab: UInt64
    /// First line (place/tab name for an agent row; space/window title for a heading row).
    var heading: String
    /// Optional wrapped title line below the first line (program title or tab name).
    var title: String?
    var name: String
    var state: PyTTYProgramState
    /// `<name>`, with ` · <label>` for an OSC 21337 label.
    var subtitle: String
    /// The state in words (the label for an unknown state), nil for none.
    var stateText: String?
    var accessibleLabel: String
    /// True for Blocked, Error, and Done (bold first line).
    var attention: Bool
    /// The icon of the agent program (`PYTTY_AGENT_ICON_OTHER` for a heading row).
    var icon: PyTTYAgentIcon
}
