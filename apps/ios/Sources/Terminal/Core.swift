import Foundation
import PyTTYCore

/// The Rust core behind `pytty-ffi` for the iPhone: one window, whose terminals are all of the
/// Linux in the app. Main thread only.
final class Core {
    private(set) static var shared: Core?
    /// The name of the Linux in `[[hosts]]`.
    static let machine = "iphone"

    let handle: OpaquePointer
    var onEvent: ((Event) -> Void)?
    var onOutput: ((Set<UInt64>) -> Void)?

    struct Event {
        var kind: PyTTYEventKind
        var pane: UInt64
        var text: String
        var title: String
        var code: Int32

        init(_ e: PyTTYEvent) {
            kind = e.kind
            pane = e.pane
            text = e.text.map { String(decoding: UnsafeRawBufferPointer(start: $0, count: e.text_len), as: UTF8.self) } ?? ""
            title = e.title.map { String(cString: $0) } ?? ""
            code = e.code
        }
    }

    init() {
        precondition(pytty_abi_version() == UInt32(PYTTY_ABI_VERSION))
        let support = URL.applicationSupportDirectory
        // The home directory of an app is read-only: the state goes where the app can write.
        setenv("XDG_STATE_HOME", support.path, 1)
        setenv("XDG_CONFIG_HOME", support.path, 1)
        let config = support.appending(path: "pytty/config.toml")
        if !FileManager.default.fileExists(atPath: config.path) {
            let text = """
                [font]
                size = 12

                [restore]
                enabled = false

                # The Linux in the app.
                [[hosts]]
                name = "\(Self.machine)"
                transport = ["unix", "\(VirtualMachine.socket)"]

                """
            try? FileManager.default.createDirectory(at: config.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? text.write(to: config, atomically: true, encoding: .utf8)
        }
        pytty_log_install(Self.log, false)
        handle = pytty_app_new(config.path, Self.notify, nil)
        Self.shared = self
        pytty_app_set_shows_spaces(handle, true)
        pytty_app_set_shows_machines(handle, true)
    }

    /// The log of the core goes where QEMU writes its own (`VirtualMachine`). Any thread.
    private nonisolated static let log: PyTTYLogSink = { _, target, message in
        guard let target, let message else { return }
        FileHandle.standardError.write(Data("\(String(cString: target)): \(String(cString: message))\n".utf8))
    }

    /// Called from any thread.
    private nonisolated static let notify: PyTTYNotifyCallback = { _, pane in
        NotifyRouter.shared.notify(pane: pane)
    }

    /// From `NotifyRouter`: panes with new output, and events to poll.
    func handleNotifications(panes: Set<UInt64>) {
        onOutput?(panes)
        poll()
    }

    func poll() {
        var events: [Event] = []
        withUnsafeMutablePointer(to: &events) { sink in
            pytty_app_poll_events(handle, { userdata, event in
                guard let userdata, let event else { return }
                userdata.assumingMemoryBound(to: [Event].self).pointee.append(Event(event.pointee))
            }, sink)
        }
        for event in events { onEvent?(event) }
    }

    func openWindow() -> UInt64 { pytty_app_open_window_on(handle, Self.machine) }

    @discardableResult
    func perform(_ action: String, pane: UInt64) -> Bool { pytty_app_perform(handle, action, pane) }

    struct Tab: Identifiable, Equatable {
        var id: UInt64
        var title: String
        /// The phone shows one pane of a tab: the focused one.
        var pane: UInt64
        var panes: [UInt64]
    }

    func tabs(of window: UInt64) -> (tabs: [Tab], active: Int) {
        guard let snapshot = pytty_app_snapshot(handle, window) else { return ([], 0) }
        defer { pytty_snapshot_free(snapshot) }
        let w = snapshot.pointee
        let tabs = UnsafeBufferPointer(start: w.tabs, count: w.tab_count).map { tab in
            Tab(id: tab.id, title: String(cString: tab.title), pane: tab.focused_pane,
                panes: UnsafeBufferPointer(start: tab.nodes, count: tab.node_count).map(\.pane).filter { $0 != 0 })
        }
        return (tabs, Int(w.active_tab))
    }

    func paste(_ text: String, pane: UInt64, checked: Bool = true) -> Bool {
        var text = text
        return text.withUTF8 { bytes in
            bytes.withMemoryRebound(to: CChar.self) {
                if !checked {
                    pytty_app_paste_unchecked(handle, pane, $0.baseAddress, $0.count)
                    return true
                }
                return pytty_app_paste(handle, pane, $0.baseAddress, $0.count) == PY_TTY_PASTE_OUTCOME_PASTED
            }
        }
    }
}
