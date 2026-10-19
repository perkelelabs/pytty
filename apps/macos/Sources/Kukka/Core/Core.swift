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
struct CoreActionInfo {
    var id: String
    var title: String
    /// Character typed, or W3C key name ("ArrowLeft", "F11"); nil when unbound.
    var key: String?
    var mods: UInt16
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
    /// `[window] opacity`; below 1 windows are translucent with a blur behind.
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

    /// Every action with its title and first shortcut, for building menus.
    func actions() -> [String: CoreActionInfo] {
        var result: [String: CoreActionInfo] = [:]
        withUnsafeMutablePointer(to: &result) { sink in
            kukka_app_actions(handle, 0, { userdata, info in
                guard let userdata, let info else { return }
                let i = info.pointee
                let action = CoreActionInfo(
                    id: String(cString: i.id), title: String(cString: i.title),
                    key: i.key.map { String(cString: $0) }, mods: i.mods)
                userdata.assumingMemoryBound(to: [String: CoreActionInfo].self).pointee[action.id] = action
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

    func cursorBlinking(_ pane: PaneID) -> Bool { kukka_app_cursor_blinking(handle, pane.raw) }
    func setCursorBlink(_ pane: PaneID, on: Bool) { kukka_app_set_cursor_blink_on(handle, pane.raw, on) }
}
