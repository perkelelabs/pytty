import Foundation
import PyTTYCore

/// The Rust core behind `pytty-ffi` for the iPhone: one window with the terminals of the Linux in
/// the app and of the other machines. Main thread only.
final class Core {
    private(set) static var shared: Core?
    /// The Linux in the app in `[[hosts]]`. No tailnet has this name for another machine.
    static let machine = "this iphone"

    let handle: OpaquePointer
    var onEvent: ((Event) -> Void)?
    var onOutput: ((Set<UInt64>) -> Void)?
    /// After each `poll`, when its events are handled.
    var onPolled: (() -> Void)?

    struct Event {
        var kind: PyTTYEventKind
        var window: UInt64
        var pane: UInt64
        var text: String
        var title: String
        var code: Int32

        init(_ e: PyTTYEvent) {
            kind = e.kind
            window = e.window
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
        if let text = try? String(contentsOf: config, encoding: .utf8) {
            var new = text
            #if PYTTY_VM
            // The name that the first version gave.
            let old = "name = \"iphone\"\ntransport = [\"unix\""
            new = new.replacing(old, with: "name = \"\(Self.machine)\"\ntransport = [\"unix\"")
            #endif
            if !new.contains("[cluster]") { new = Self.cluster + new }
            if !new.contains("[sidebar]") { new = Self.sidebar + new }
            if new != text { try? new.write(to: config, atomically: true, encoding: .utf8) }
        } else {
            #if PYTTY_VM
            let text = Self.sidebar + Self.cluster + """
                [font]
                size = 12

                [restore]
                enabled = false

                # The Linux in the app.
                [[hosts]]
                name = "\(Self.machine)"
                transport = ["unix", "\(VirtualMachine.socket)"]

                """
            #else
            let text = Self.sidebar + Self.cluster + """
                [font]
                size = 12

                [restore]
                enabled = false

                """
            #endif
            try? FileManager.default.createDirectory(at: config.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? text.write(to: config, atomically: true, encoding: .utf8)
        }
        pytty_log_install(Self.log, false)
        pytty_set_dialer(Self.dial)
        handle = pytty_app_new(config.path, Self.notify, nil)
        pytty_app_cluster_through_app(handle)
        #if DEBUG
        if let peers = Self.directPeers {
            pytty_app_set_cluster_found(handle, Preferences.deviceName, nil, peers.replacing(",", with: "\n"))
        }
        #endif
        Self.shared = self
        pytty_app_set_shows_spaces(handle, true)
        setName(Preferences.deviceName)
        setNotifyAgentFinished(Preferences.notifyAgentFinished)
        pytty_app_set_shows_machines(handle, true)
        // The list of the machines shows the tabs of all spaces.
        _ = pytty_app_set_config(handle, "sidebar.agents_scope", "\"window\"", nil)
        setSortsByPriority(Preferences.sortsByPriority)
    }

    /// The phone shows the same spaces and tabs as the other computers (docs/cluster.md).
    private static let cluster = """
        [cluster]
        enabled = true


        """

    /// The agents of all machines in one list, those that need the user first.
    private static let sidebar = """
        [sidebar]
        agents_scope = "all"
        agents_sort = "priority"


        """

    /// The name of the phone in the lists.
    func setName(_ name: String) { pytty_app_set_own_machine(handle, Self.machine, name) }

    /// Whether agents reporting OSC 7501 `done` post notifications.
    func setNotifyAgentFinished(_ enabled: Bool) {
        _ = pytty_app_set_config(handle, "notifications.agent_finished", enabled ? "true" : "false", nil)
    }

    /// Whether the tabs that need the user come first, as in the agents list of a computer.
    func setSortsByPriority(_ enabled: Bool) {
        _ = pytty_app_set_config(handle, "sidebar.agents_sort", enabled ? "\"priority\"" : "\"spaces\"", nil)
    }

    /// Who this device and the others of the user are in the tailnet.
    func setNetwork(_ status: Tailnet.Status) {
        #if DEBUG
        if Self.directPeers != nil { return }
        #endif
        let address = status.address.isEmpty ? nil : status.address
        let peers = status.devices.filter { $0.mine && $0.online }.map(\.address)
        pytty_app_set_cluster_found(handle, Preferences.deviceName, address, peers.joined(separator: "\n"))
    }

    /// Any thread.
    private nonisolated static let dial: @convention(c) (UnsafePointer<CChar>?, Int32) -> Int32 = { address, timeout in
        #if DEBUG
        if directPeers != nil, let address { return connect(String(cString: address)) }
        #endif
        return tailnet_dial(address, timeout, nil)
    }

    #if DEBUG
    /// Tests without a tailnet: the other pyttys, on ports of the Mac (docs/ios.md).
    private nonisolated static let directPeers = ProcessInfo.processInfo.environment["PYTTY_PEERS"]

    private nonisolated static func connect(_ address: String) -> Int32 {
        guard let port = address.split(separator: ":").last.flatMap({ UInt16($0) }) else { return -EINVAL }
        var to = sockaddr_in()
        to.sin_family = sa_family_t(AF_INET)
        to.sin_port = port.bigEndian
        to.sin_addr.s_addr = inet_addr("127.0.0.1")
        let fd = socket(AF_INET, SOCK_STREAM, 0)
        let size = socklen_t(MemoryLayout<sockaddr_in>.size)
        let result = withUnsafePointer(to: &to) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.connect(fd, $0, size) }
        }
        guard result == 0 else {
            let error = errno
            close(fd)
            return -error
        }
        return fd
    }
    #endif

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
        onPolled?()
    }

    /// A window with a terminal of `machine`. 0 when the machine does not answer.
    func openWindow(on machine: String) -> UInt64 { pytty_app_open_window_on(handle, machine) }

    @discardableResult
    func perform(_ action: String, pane: UInt64) -> Bool { pytty_app_perform(handle, action, pane) }

    /// A page of the phone: one pane. The panes of a split tab are pages next to each other.
    struct Tab: Identifiable, Equatable {
        var pane: UInt64
        /// The tab of the core.
        var tab: UInt64
        var title: String
        /// The tab has other panes too.
        var isSplit = false
        var isFavorite = false
        var id: UInt64 { pane }
    }

    struct Space: Identifiable, Equatable {
        var id: UInt64
        var name: String
        /// The name that the user gave.
        var customName: String?
        var machine: String
        var tabs: [Tab]
        /// The index of the page of the focused pane in `tabs`.
        var activeTab: Int
        var state: ProgramState
        /// The tabs of the core, in their order.
        var order: [UInt64] { tabs.map(\.tab).reduce(into: []) { if $0.last != $1 { $0.append($1) } } }
    }

    struct Machine: Identifiable, Equatable {
        /// Its name for the core.
        var id: String
        var name: String
        var isOwn: Bool { id == Core.machine }
        var link: PyTTYMachineLink
        var state: ProgramState
    }

    /// What the programs of a space or a machine need, the most urgent of them.
    enum ProgramState {
        case none, blocked, error, done, working, idle

        var needsUser: Bool { [.blocked, .error, .done].contains(self) }
    }

    private static func state(_ state: PyTTYProgramState) -> ProgramState {
        switch state {
        case PY_TTY_PROGRAM_STATE_BLOCKED: .blocked
        case PY_TTY_PROGRAM_STATE_ERROR: .error
        case PY_TTY_PROGRAM_STATE_DONE: .done
        case PY_TTY_PROGRAM_STATE_WORKING: .working
        case PY_TTY_PROGRAM_STATE_IDLE: .idle
        default: .none
        }
    }

    func spaces(of window: UInt64) -> (spaces: [Space], active: Int) {
        guard window != 0, let all = pytty_app_spaces(handle, window) else { return ([], 0) }
        defer { pytty_spaces_free(all) }
        let w = all.pointee
        let spaces = UnsafeBufferPointer(start: w.spaces, count: w.space_count).map { space in
            let tabs = UnsafeBufferPointer(start: space.tabs, count: space.tab_count)
            let pages = tabs.flatMap(pages)
            let focused = tabs.indices.contains(space.active_tab) ? tabs[space.active_tab].focused_pane : 0
            return Space(id: space.id, name: String(cString: space.name),
                  customName: space.custom_name.map { String(cString: $0) },
                  machine: space.machine.map { String(cString: $0) } ?? Self.machine,
                  tabs: pages,
                  activeTab: pages.firstIndex { $0.pane == focused } ?? 0,
                  state: Self.state(pytty_app_space_state(handle, window, space.id)))
        }
        return (spaces, Int(w.active_space))
    }

    private func pages(_ tab: PyTTYTabSnapshot) -> [Tab] {
        let panes = UnsafeBufferPointer(start: tab.nodes, count: tab.node_count).map(\.pane).filter { $0 != 0 }
        return panes.map { pane in
            // The title of a tab is that of its focused pane.
            let title = panes.count > 1 ? Self.owned(pytty_app_pane_tab_title(handle, pane)) : nil
            return Tab(pane: pane, tab: tab.id, title: title ?? String(cString: tab.title), isSplit: panes.count > 1,
                       isFavorite: tab.favorite)
        }
    }

    /// The agent of a pane.
    struct Agent: Identifiable, Equatable {
        var pane: UInt64
        var space: UInt64
        /// Its place in the agents list, from 0.
        var rank: Int
        /// The program, with its own status text.
        var program: String
        /// The heading when `title` is absent.
        var heading: String
        /// What it works on, when that says more than the name of the program.
        var title: String?
        var state: ProgramState
        /// `Needs you`, `Working`, ...
        var stateText: String?
        var needsUser: Bool
        /// Not the number alone: tabs and spaces have the same ones.
        var id: String { "agent \(pane)" }
    }

    /// The agents by pane, in the order of the agents list.
    func agents(of window: UInt64) -> [UInt64: Agent] {
        guard window != 0 else { return [:] }
        var agents: [UInt64: Agent] = [:]
        withUnsafeMutablePointer(to: &agents) { sink in
            pytty_app_agents_list(handle, window, { userdata, row in
                guard let userdata, let row = row?.pointee, row.kind == PY_TTY_AGENT_ROW_KIND_AGENT, row.pane != 0 else { return }
                let agents = userdata.assumingMemoryBound(to: [UInt64: Agent].self)
                guard agents.pointee[row.pane] == nil else { return }
                agents.pointee[row.pane] = Agent(
                    pane: row.pane, space: row.space, rank: agents.pointee.count,
                    program: String(cString: row.subtitle), heading: String(cString: row.heading),
                    title: row.title.map { String(cString: $0) },
                    state: Core.state(row.state), stateText: row.state_text.map { String(cString: $0) }, needsUser: row.attention)
            }, sink)
        }
        return agents
    }

    /// Why `tab` cannot move to `machine`.
    func moveProblem(_ tab: UInt64, in window: UInt64, to machine: String) -> String? {
        Self.owned(pytty_app_move_tab_to_machine_unavailable(handle, tab, window, machine))
    }

    /// What to ask before the move, because it ends a program that works.
    func moveQuestion(_ tab: UInt64, to machine: String) -> String? {
        Self.owned(pytty_app_move_tab_to_machine_question(handle, tab, machine))
    }

    private static func owned(_ text: UnsafeMutablePointer<CChar>?) -> String? {
        guard let text else { return nil }
        defer { pytty_string_free(text) }
        return String(cString: text)
    }

    /// The machines, the phone first. Also with no window (0).
    func machines(of window: UInt64) -> [Machine] {
        var machines: [Machine] = []
        withUnsafeMutablePointer(to: &machines) { sink in
            pytty_app_machines(handle, window, { userdata, row in
                guard let userdata, let row = row?.pointee, let id = row.machine else { return }
                userdata.assumingMemoryBound(to: [Machine].self).pointee.append(
                    Machine(id: String(cString: id), name: String(cString: row.name), link: row.link, state: Core.state(row.state)))
            }, sink)
        }
        #if PYTTY_VM
        return machines
        #else
        return machines.filter { !$0.isOwn }
        #endif
    }

    /// A row of the command palette that the phone shows.
    struct PaletteItem: Identifiable, Equatable {
        enum Kind { case tab, action }
        var id: String
        var title: String
        var subtitle: String
        var kind: Kind
        /// The Unicode scalars of `title` that match.
        var matched: [Int]
    }

    /// The commands of the palette that do something on the phone.
    private static let commands: Set = [
        "action:new_tab", "action:new_space", "action:undo_close",
        "action:next_tab", "action:previous_tab",
        "action:move_tab:-1", "action:move_tab:1",
        "action:move_tab_to_first", "action:move_tab_to_last",
        "action:increase_font_size", "action:decrease_font_size", "action:reset_font_size",
    ]

    /// The open tabs of all machines and the commands that match `query`, the tabs first.
    func palette(_ query: String) -> [PaletteItem] {
        var items: [PaletteItem] = []
        withUnsafeMutablePointer(to: &items) { sink in
            pytty_app_palette_items(handle, query, { userdata, row in
                guard let userdata, let row = row?.pointee, row.enabled else { return }
                let id = String(cString: row.id)
                let isTab = row.kind == PY_TTY_PALETTE_KIND_TAB
                guard isTab || Core.commands.contains(id) else { return }
                userdata.assumingMemoryBound(to: [PaletteItem].self).pointee.append(
                    PaletteItem(id: id, title: String(cString: row.title), subtitle: String(cString: row.subtitle),
                                kind: isTab ? .tab : .action,
                                matched: UnsafeBufferPointer(start: row.matched, count: row.matched_count).map(Int.init)))
            }, sink)
        }
        return items.filter { $0.kind == .tab } + items.filter { $0.kind == .action }
    }

    func run(_ item: PaletteItem) { _ = pytty_app_run_palette_item(handle, item.id) }

    /// Types a command as from the keyboard. The shell reads it when it is ready.
    func run(_ command: String, pane: UInt64) {
        var event = PyTTYKeyEvent()
        event.action = PY_TTY_KEY_ACTION_PRESS
        command.withCString {
            event.text = $0
            _ = pytty_app_key(handle, pane, &event)
        }
        event.text = nil
        event.keycode = Key.enter
        _ = pytty_app_key(handle, pane, &event)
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
