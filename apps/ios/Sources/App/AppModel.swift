import Observation
import PyTTYCore
import SwiftUI
import UserNotifications

/// The window of the core as the screen shows it: the machines with their spaces and tabs, and a
/// view for each terminal that was on the screen.
@Observable
final class AppModel {
    static let shared = AppModel()

    private(set) var machines: [Core.Machine] = []
    private(set) var spaces: [Core.Space] = []
    private(set) var activeSpace: Core.Space?
    /// The agents by tab.
    private(set) var agents: [UInt64: Core.Agent] = [:]
    /// The agents of all machines, in the order of the core. Empty when the user does not want the list.
    var agentsList: [Core.Agent] { showsAgents ? agents.values.sorted { $0.rank < $1.rank } : [] }
    var showsAgents = Preferences.showsAgents {
        didSet { Preferences.showsAgents = showsAgents }
    }
    var sortsByPriority = Preferences.sortsByPriority {
        didSet {
            Preferences.sortsByPriority = sortsByPriority
            core?.setSortsByPriority(sortsByPriority)
            needsRefresh = true
            core?.poll()
        }
    }
    /// A move to another machine that waits for a yes: it ends a program that works.
    struct TabMove {
        let tab: Core.Tab
        let machine: Core.Machine
        let space: Core.Space?
        let question: String
    }
    var asksMove: TabMove?
    /// The title and the machine of a tab on its way.
    private(set) var moving: (title: String, machine: String)?
    /// A new terminal that the screen shows before its machine answers.
    struct Opening {
        let machine: String
        let name: String
        fileprivate var typed: [(TerminalView) -> Void] = []
    }
    private(set) var opening: Opening?
    /// The core found during the last try that the machine does not answer.
    @ObservationIgnored private var wasUnreachable = false
    /// A new terminal waits for the Linux in the app.
    private(set) var isWaitingForLinux = false
    /// Brief foreground-resume indicator while stale remote connections recover.
    private(set) var isReconnecting = false
    enum SettingsPage { case devices }
    var settingsPath: [SettingsPage] = []
    var showsSettings = debugFlag("PYTTY_SETTINGS") {
        didSet { setKeyboard(!showsSettings) }
    }
    var showsMachines = debugFlag("PYTTY_MACHINES") {
        didSet { setKeyboard(!showsMachines) }
    }
    /// Text that waits for a yes, and the terminal that it is for.
    struct UnsafePaste {
        let pane: UInt64
        let text: String
    }
    var unsafePaste: UnsafePaste?
    var page: Page? {
        didSet { if page == nil, let core { pytty_app_close_ports(core.handle) } }
    }
    var picksPhotos = false
    var picksFiles = false
    /// Files on their way to the machine of a terminal.
    private(set) var sending = 0
    var showsSearch = false {
        didSet { setKeyboard(!showsSearch) }
    }
    var problem: String?
    /// A path in a conversation that the user tapped.
    var path: String?
    /// Whether the conversation shows on the page of the user; nil without an agent.
    private(set) var isReading: Bool?

    @ObservationIgnored private var core: Core?
    @ObservationIgnored private var window: UInt64 = 0
    @ObservationIgnored private var views: [UInt64: TerminalView] = [:]
    @ObservationIgnored private var openingTask: Task<Void, Never>?
    @ObservationIgnored private let notificationDelegate = NotificationDelegate()
    /// The spaces and the agents of the core as `refresh` saw them last.
    @ObservationIgnored private var revision: (UInt64, UInt64) = (0, 0)
    @ObservationIgnored private var needsRefresh = false
    @ObservationIgnored private var needsReadingRefresh = false
    @ObservationIgnored private var needsTitleRefresh = false
    @ObservationIgnored private var titleRefreshWork: DispatchWorkItem?
    @ObservationIgnored private var reconnectClearTask: Task<Void, Never>?
    @ObservationIgnored private var lastActiveMachineLink: PyTTYMachineLink?
    @ObservationIgnored private var hasWarmedUp = false
    /// The terminal of the last time, until its machine tells of it or the user goes elsewhere.
    @ObservationIgnored private var returning: (session: String, until: Date)?

    var tabs: [Core.Tab] { activeSpace?.tabs ?? [] }
    var activeTab: Core.Tab? {
        activeSpace.flatMap { $0.tabs.indices.contains($0.activeTab) ? $0.tabs[$0.activeTab] : nil }
    }
    var activeMachine: Core.Machine? { machines.first { $0.id == activeSpace?.machine } }

    private static func debugFlag(_ name: String) -> Bool {
        #if DEBUG
        ProcessInfo.processInfo.environment[name] != nil
        #else
        false
        #endif
    }

    /// Shows the machines. The Linux in the app starts with its first terminal.
    func start() {
        guard core == nil else { return }
        UNUserNotificationCenter.current().delegate = notificationDelegate
        let core = Core()
        self.core = core
        core.onEvent = { [weak self] in self?.handle($0) }
        core.onOutput = { [weak self] panes in
            guard let self else { return }
            if let activePane = activeTab?.pane, panes.contains(activePane) {
                clearReconnecting()
            }
            for pane in panes { views[pane]?.outputDidChange() }
        }
        core.onPolled = { [weak self] in self?.refreshIfChanged() }
        appearanceChanged(dark: UITraitCollection.current.userInterfaceStyle == .dark)
        core.setNetwork(Tailnet.shared.status)
        if Preferences.notifyAgentFinished { requestNotifications() }
        NotificationCenter.default.addObserver(
            forName: UIApplication.didReceiveMemoryWarningNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.handleMemoryWarning() }
        }
        returning = Preferences.lastSession.map { ($0, .now + 20) }
        pytty_app_restore_on_launch(core.handle)
        core.poll()
        refresh()
        warmUpIfNeeded()
        #if DEBUG
        if let steps = ProcessInfo.processInfo.environment["PYTTY_STEPS"] { run(steps: steps) }
        #endif
    }

    private func warmUpIfNeeded() {
        guard !hasWarmedUp, let core, UIApplication.shared.applicationState != .background else { return }
        hasWarmedUp = true
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let scale = (scenes.first { $0.activationState == .foregroundActive } ?? scenes.first)?.screen.scale ?? 3.0
        pytty_app_warm_up(core.handle, Float(scale))
    }

    private func handleMemoryWarning() {
        let previewViews = views.values.filter { $0.isPreview }
        for view in previewViews { release(view) }
        for view in views.values { view.trimMemory() }
        if let core { pytty_app_memory_pressure(core.handle) }
    }

    // MARK: Tabs and spaces

    /// A new terminal in `space`, else in a space of `machine`. With `agent` it runs the agent.
    func newTab(on machine: String, in space: Core.Space? = nil, agent: Bool = false) {
        // The one before can wait for Linux, which can take long.
        stopWaiting()
        openingTask = Task {
            await showOpening(on: machine)
            guard !Task.isCancelled else { return }
            await openTab(on: machine, in: space, agent: agent)
            if !Task.isCancelled { opened() }
        }
    }

    /// The core waits for the machine: the screen comes first.
    private func showOpening(on machine: String) async {
        opening = Opening(machine: machine, name: machines.first { $0.id == machine }?.name ?? machine)
        // The field of a conversation would take what is for the new terminal.
        if let view = activeTab.flatMap({ views[$0.pane] }), view.isReading { view.hideKeyboard() }
        try? await Task.sleep(for: .milliseconds(30))
    }

    /// The terminal is there, or does not come. What the user typed meanwhile goes to it.
    private func opened(_ isThere: Bool = true) {
        let typed = opening?.typed ?? []
        opening = nil
        guard isThere, let pane = activeTab?.pane, let view = self.view(for: pane) else { return }
        typed.forEach { $0(view) }
    }

    /// Keeps a key for the terminal that opens. False when none does.
    func typeAhead(_ key: @escaping (TerminalView) -> Void) -> Bool {
        guard opening != nil else { return false }
        opening?.typed.append(key)
        return true
    }

    /// The user goes to another terminal. Linux starts all the same.
    private func stopWaiting() {
        returning = nil
        openingTask?.cancel()
        opening = nil
        isWaitingForLinux = false
    }

    private func openTab(on machine: String, in space: Core.Space?, agent: Bool) async {
        #if PYTTY_VM
        if machine == Core.machine, VirtualMachine.shared.state != .running {
            isWaitingForLinux = true
            VirtualMachine.shared.start()
            while VirtualMachine.shared.state != .running {
                // The start screen stays, with the reason.
                if VirtualMachine.shared.hasFailed || Task.isCancelled { return }
                try? await Task.sleep(for: .milliseconds(100))
            }
        }
        #endif
        #if PYTTY_VM
        // `tyttyy` in the Linux answers a moment after the start, and later on a busy phone.
        let attempts = machine == Core.machine ? 150 : 1
        #else
        let attempts = 1
        #endif
        for _ in 0..<attempts {
            let isOpen = await start(on: machine) { self.open(on: machine, in: space) }
            if Task.isCancelled { return }
            if isOpen {
                isWaitingForLinux = false
                if agent, let pane = activeTab?.pane { core?.run(Preferences.agent, pane: pane) }
                requestNotifications()
                return
            }
            try? await Task.sleep(for: .milliseconds(200))
        }
        isWaitingForLinux = false
        didNotOpen(on: machine)
    }

    /// `open` starts a terminal on `machine`. A connection can look good and be dead, for example
    /// after the phone slept: the core sees it only then and connects again, so there is a second try.
    private func start(on machine: String, _ open: () -> Bool) async -> Bool {
        for _ in 0..<2 {
            // The first connection to another computer, or one that ended.
            if link(of: machine) == PY_TTY_MACHINE_LINK_OFFLINE { reconnect() }
            // `openTab` itself tries the Linux in the app many times.
            for _ in 0..<(machine == Core.machine ? 1 : 100) where [PY_TTY_MACHINE_LINK_CONNECTING, PY_TTY_MACHINE_LINK_OFFLINE].contains(link(of: machine)) {
                if Task.isCancelled { return false }
                try? await Task.sleep(for: .milliseconds(100))
            }
            if Task.isCancelled { return false }
            wasUnreachable = false
            if open() { return true }
            // Another reason: the program can run there already, and a second try would start it twice.
            guard wasUnreachable, machine != Core.machine else { return false }
            try? await Task.sleep(for: .milliseconds(200))
        }
        return false
    }

    private func didNotOpen(on machine: String) {
        opened(false)
        let row = machines.first { $0.id == machine }
        let name = row?.name ?? machine
        if row?.link == PY_TTY_MACHINE_LINK_REFUSED {
            problem = "\(name) refused the connection"
        } else if wasUnreachable || row?.link != PY_TTY_MACHINE_LINK_CONNECTED {
            if let error = row?.error {
                problem = "\(name): \(error)"
            } else {
                problem = "\(name) does not answer"
            }
        } else {
            problem = "The terminal on \(name) did not start"
        }
    }

    private func link(of machine: String) -> PyTTYMachineLink? { machines.first { $0.id == machine }?.link }

    private func open(on machine: String, in space: Core.Space?) -> Bool {
        guard let core else { return false }
        let spaces = spaces.filter { $0.machine == machine }
        let opened: Bool
        if window == 0 {
            window = core.openWindow(on: machine)
            opened = window != 0
        } else if let space = space ?? spaces.first(where: { $0.id == activeSpace?.id }) ?? spaces.first {
            opened = core.perform("new_tab", pane: pytty_app_space_pane(core.handle, space.id))
            // The window still shows the space of before.
            if opened { _ = pytty_app_select_space(core.handle, space.id) }
        } else {
            opened = pytty_app_select_machine(core.handle, window, machine)
        }
        needsRefresh = true
        core.poll()
        return opened && activeTab != nil
    }

    func newSpace(on machine: String) {
        guard let core, let space = spaces.first(where: { $0.machine == machine }) else { return newTab(on: machine) }
        stopWaiting()
        openingTask = Task {
            await showOpening(on: machine)
            guard !Task.isCancelled else { return }
            let isThere = await start(on: machine) {
                let isThere = core.perform("new_space", pane: pytty_app_space_pane(core.handle, space.id))
                self.needsRefresh = true
                core.poll()
                return isThere
            }
            if Task.isCancelled { return }
            isThere ? opened() : didNotOpen(on: machine)
        }
    }

    /// The space of the machine that showed last, or a first terminal there.
    func select(_ machine: Core.Machine) {
        guard let core else { return }
        guard spaces.contains(where: { $0.machine == machine.id }) else { return newTab(on: machine.id) }
        stopWaiting()
        if pytty_app_select_machine(core.handle, window, machine.id) { needsRefresh = true }
        core.poll()
    }

    func select(_ space: Core.Space) {
        guard let core else { return }
        stopWaiting()
        if pytty_app_select_space(core.handle, space.id) { needsRefresh = true }
        core.poll()
    }

    func select(_ tab: Core.Tab, in space: Core.Space) {
        guard let core else { return }
        stopWaiting()
        let spaceChanged = space.id != activeSpace?.id && pytty_app_select_space(core.handle, space.id)
        let tabChanged = pytty_app_focus_pane(core.handle, tab.pane)
        if spaceChanged || tabChanged { needsRefresh = true }
        core.poll()
    }

    func select(_ agent: Core.Agent) {
        guard let core else { return }
        stopWaiting()
        _ = pytty_app_activate_pane(core.handle, agent.pane)
        core.poll()
        refresh()
    }

    func find(_ query: String) -> [Core.PaletteItem] { core?.palette(query) ?? [] }

    /// The agent of a tab that the search found: `tab:<id>`, or `pane:<id>` in a split tab.
    func agent(of item: Core.PaletteItem) -> Core.Agent? {
        let parts = item.id.split(separator: ":")
        guard parts.count == 2, let id = UInt64(parts[1]) else { return nil }
        if parts[0] == "pane" { return agents[id] }
        guard let space = spaces.first(where: { $0.order.contains(id) }) else { return nil }
        // The row of a split tab is that of its focused pane, which only its title tells.
        let tabs = space.tabs.filter { $0.tab == id }
        return agents[(tabs.first { $0.title == item.title } ?? tabs[0]).pane]
    }

    func run(_ item: Core.PaletteItem) {
        guard let core else { return }
        stopWaiting()
        core.run(item)
        needsRefresh = true
        core.poll()
    }

    /// Only what the page shows: the other panes of a split tab have pages of their own.
    func close(_ tab: Core.Tab) {
        guard let core else { return }
        pytty_app_close_pane(core.handle, tab.pane)
        core.poll()
    }

    func rename(_ space: Core.Space, to name: String) {
        guard let core else { return }
        if pytty_app_rename_space(core.handle, space.id, name) { needsRefresh = true }
        core.poll()
    }

    func move(_ tab: Core.Tab, to index: Int) {
        guard let core else { return }
        if pytty_app_move_tab(core.handle, tab.tab, window, index) != 0 { needsRefresh = true }
        core.poll()
    }

    func move(_ tab: Core.Tab, to space: Core.Space) {
        guard let core else { return }
        if pytty_app_move_tab_to_space(core.handle, tab.tab, space.id) { needsRefresh = true }
        core.poll()
    }

    /// Puts `tab` into a space of the same machine, after the tab `above` or first. An order by hand
    /// is an order of the tabs, so the list shows that one then.
    func drop(_ tab: Core.Tab, in space: Core.Space, below above: Core.Tab?) {
        // The list can be older than the drop.
        guard let from = spaces.first(where: { $0.order.contains(tab.tab) }),
              let space = spaces.first(where: { $0.id == space.id }) else { return }
        if from.id == space.id {
            // Where it was.
            let others = sorted(space).map(\.tab), place = others.firstIndex(of: tab.tab)!
            if above?.tab == tab.tab || above?.tab == (place > 0 ? others[place - 1] : nil) { return }
            sortsByPriority = false
        } else if canMove(tab, to: space) {
            move(tab, to: space)
        } else {
            problem = "The tab cannot move to “\(space.name)”."
            return
        }
        let others = space.order.filter { $0 != tab.tab }
        move(tab, to: above.flatMap { others.firstIndex(of: $0.tab) }.map { $0 + 1 } ?? 0)
    }

    func canMove(_ tab: Core.Tab, to space: Core.Space) -> Bool {
        guard let core else { return false }
        guard let reason = pytty_app_move_tab_to_space_unavailable(core.handle, tab.tab, space.id) else {
            return true
        }
        pytty_string_free(reason)
        return false
    }

    /// The tabs of a space as the list shows them: those with an agent first, in the order of the
    /// agents list of a computer.
    func sorted(_ space: Core.Space) -> [Core.Tab] {
        guard sortsByPriority else { return space.tabs }
        let withAgent = space.tabs.filter { agents[$0.id] != nil }.sorted { agents[$0.id]!.rank < agents[$1.id]!.rank }
        return withAgent + space.tabs.filter { agents[$0.id] == nil }
    }

    /// Why the tab cannot move to the machine; nil when it can.
    func moveProblem(_ tab: Core.Tab, to machine: Core.Machine) -> String? {
        core?.moveProblem(tab.tab, in: window, to: machine.id)
    }

    /// Without `space` the tab goes to the space with the same name there, which can be new.
    func move(_ tab: Core.Tab, to machine: Core.Machine, space: Core.Space?) {
        guard let core else { return }
        if let question = core.moveQuestion(tab.tab, to: machine.id) {
            asksMove = TabMove(tab: tab, machine: machine, space: space, question: question)
        } else {
            move(TabMove(tab: tab, machine: machine, space: space, question: ""))
        }
    }

    func move(_ move: TabMove) {
        guard let core else { return }
        if !pytty_app_move_tab_to_machine(core.handle, move.tab.tab, window, move.machine.id, move.space?.id ?? 0) {
            problem = core.moveProblem(move.tab.tab, in: window, to: move.machine.id) ?? "The tab cannot move now."
        }
        needsRefresh = true
        core.poll()
    }

    func setFavorite(_ tab: Core.Tab, _ favorite: Bool) {
        guard let core else { return }
        if pytty_app_set_tab_favorite(core.handle, tab.tab, favorite) { needsRefresh = true }
        core.poll()
    }

    func rename(_ tab: Core.Tab, to title: String) {
        guard let core else { return }
        if pytty_app_set_tab_title(core.handle, tab.tab, title) { needsRefresh = true }
        core.poll()
    }

    func move(_ space: Core.Space, by delta: Int) {
        guard let core else { return }
        if pytty_app_move_space_by(core.handle, space.id, Int32(delta)) { needsRefresh = true }
        core.poll()
    }

    /// `index`: the place among the spaces of its machine.
    func move(_ space: Core.Space, to index: Int) {
        guard let core else { return }
        if pytty_app_move_space_to(core.handle, space.id, index) { needsRefresh = true }
        core.poll()
    }

    func canMove(_ space: Core.Space, by delta: Int) -> Bool {
        guard let core else { return false }
        guard let reason = pytty_app_move_space_unavailable(core.handle, space.id, Int32(delta)) else {
            return true
        }
        pytty_string_free(reason)
        return false
    }

    func undoClose() {
        guard let core, let pane = activeTab?.pane else { return }
        if core.perform("undo_close", pane: pane) { needsRefresh = true }
        core.poll()
    }

    /// The name, the login or the devices of the tailnet changed.
    func networkChanged(_ status: Tailnet.Status) { core?.setNetwork(status) }

    /// Another pytty of the user connected from `address`.
    func accept(_ fd: Int32, from address: String) {
        guard let core else {
            Darwin.close(fd)
            return
        }
        pytty_app_cluster_accept(core.handle, fd, address)
    }

    /// The tailnet answers (again).
    func reconnect() {
        guard let core else { return }
        pytty_app_reconnect_machines(core.handle)
    }

    func deviceNameChanged() {
        core?.setName(Preferences.deviceName)
        core?.setNetwork(Tailnet.shared.status)
        refresh()
    }

    func setNotifyAgentFinished(_ enabled: Bool) {
        core?.setNotifyAgentFinished(enabled)
        if enabled { requestNotifications() }
    }

    func open(pane: UInt64) {
        guard let space = spaces.first(where: { $0.tabs.contains { $0.pane == pane } }),
              let tab = space.tabs.first(where: { $0.pane == pane }) else { return }
        select(tab, in: space)
    }

    func setKeyboard(_ shows: Bool) {
        guard let view = activeTab.flatMap({ views[$0.pane] }) else { return }
        if !shows { return view.hideKeyboard() }
        openKeyboard(view)
    }

    /// A sheet that closes is still there for a moment: no view gets the keyboard then.
    private func openKeyboard(_ view: TerminalView, tries: Int = 15) {
        // A talk needs no keyboard.
        guard tries > 0, view.pane == activeTab?.pane, !(showsSettings || showsMachines || showsSearch), TerminalView.wantsKeyboard,
              view.reading?.isTalking != true, !view.hasKeyboard, !view.becomeFirstResponder() else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) { [weak self] in self?.openKeyboard(view, tries: tries - 1) }
    }

    // MARK: The conversation of an agent

    /// Remembered for the session: the number of a pane is only for a while.
    @ObservationIgnored private var choices: [UInt64: Bool] = [:]

    private func choiceKey(_ pane: UInt64) -> String? { session(pane).map { "read:" + $0 } }

    private func session(_ pane: UInt64) -> String? {
        guard let core, let session = pytty_app_pane_session(core.handle, pane) else { return nil }
        defer { pytty_string_free(session) }
        return String(cString: session)
    }

    private func readAgent(_ pane: UInt64) -> String? {
        guard let core, let name = pytty_app_read_agent(core.handle, pane) else { return nil }
        defer { pytty_string_free(name) }
        return String(cString: name)
    }

    /// A phone starts with the conversation: the terminal of an agent is hard to read there.
    func updateReading(_ view: TerminalView) {
        let agent = readAgent(view.pane)
        let chosen = choiceKey(view.pane).flatMap { UserDefaults.standard.object(forKey: $0) as? Bool } ?? choices[view.pane]
        view.read(chosen ?? (UIDevice.current.userInterfaceIdiom == .phone) ? agent : nil)
    }

    func read(_ reads: Bool, pane: UInt64) {
        choices[pane] = reads
        if let key = choiceKey(pane) { UserDefaults.standard.set(reads, forKey: key) }
        guard let view = views[pane] else { return }
        if reads, let reading = view.reading {
            // It waits until the conversation is certain.
            if !view.isReading { problem = reading.problem }
            return
        }
        updateReading(view)
        // The user asks for the conversation to write to the agent, also after the keyboard was closed.
        if reads || TerminalView.wantsKeyboard { _ = view.becomeFirstResponder() }
        readingChanged()
    }

    /// One tap: the other one of the conversation and the terminal.
    func toggleReading() {
        guard let pane = activeTab?.pane, let isReading else { return }
        read(!isReading, pane: pane)
    }

    func readingChanged() {
        let pane = activeTab?.pane
        let new = pane.flatMap(readAgent) == nil ? nil : pane.flatMap { views[$0]?.isReading } ?? false
        if new != isReading { isReading = new }
    }

    func pasteUnchecked(_ paste: UnsafePaste) {
        _ = core?.paste(paste.text, pane: paste.pane, checked: false)
        core?.poll()
    }

    func paste(_ text: String, pane: UInt64) {
        guard let core else { return }
        if let view = views[pane], view.isReading { return view.insert(text) }
        views[pane]?.forgetText()
        if !core.paste(text, pane: pane) { unsafePaste = UnsafePaste(pane: pane, text: text) }
        core.poll()
    }

    /// Text goes to the terminal, and a file to its machine: then its path comes as an event.
    func paste(_ pasted: Pasted, pane: UInt64) {
        guard let core else { return }
        switch pasted {
        case .text(let text): paste(text, pane: pane)
        case .file(let name, let data):
            sending += 1
            data.withUnsafeBytes { pytty_app_send_data(core.handle, pane, name, $0.baseAddress?.assumingMemoryBound(to: UInt8.self), $0.count) }
        }
    }

    /// The items of a paste. The terminal can change while they load: it is that of the start.
    func paste(_ providers: [NSItemProvider], pane: UInt64) {
        attach(to: pane) { send in for provider in providers { send(try await Pasted.load(provider)) } }
    }

    func attach(to pane: UInt64? = nil, _ load: @escaping @MainActor (@MainActor (Pasted) -> Void) async throws -> Void) {
        guard let pane = pane ?? activeTab?.pane else { return }
        Task {
            do {
                try await load { self.paste($0, pane: pane) }
            } catch {
                problem = "This cannot be pasted: \(error.localizedDescription)"
            }
        }
    }

    func appearanceChanged(dark: Bool) {
        guard let core else { return }
        pytty_app_set_appearance(core.handle, dark)
        for view in views.values { view.redraw() }
    }

    func activeChanged(_ isActive: Bool) {
        if isActive {
            warmUpIfNeeded()
        } else {
            clearReconnecting()
        }
        guard let core, window != 0 else { return }
        // A program in the background can then send a notification.
        pytty_app_set_window_focused(core.handle, window, isActive)
        if isActive { views.values.forEach { $0.redraw() } }
        core.poll()
    }

    /// Shows a brief reconnecting spinner and refreshes visible views after returning from background.
    func resumedFromBackground(after sleep: TimeInterval) {
        guard sleep >= 2.0 else { return }
        let reopen = sleep > 15.0
        views.values.forEach { $0.resumedFromBackground(reopen: reopen) }
        guard let machine = activeMachine, !machine.isOwn else { return }
        isReconnecting = true
        reconnectClearTask?.cancel()
        reconnectClearTask = Task { [weak self] in
            guard (try? await Task.sleep(for: .seconds(5))) != nil else { return }
            guard !Task.isCancelled else { return }
            self?.clearReconnecting()
        }
    }

    private func clearReconnecting() {
        reconnectClearTask?.cancel()
        reconnectClearTask = nil
        if isReconnecting { isReconnecting = false }
    }

    func view(for pane: UInt64, preview: Bool = false) -> TerminalView? {
        guard let core else { return nil }
        if let view = views[pane] { return view }
        let view = TerminalView(pane: pane, core: core)
        view.isPreview = preview
        views[pane] = view
        updateReading(view)
        return view
    }

    /// The view is far from the screen: its memory goes, and the terminal runs on.
    func release(_ view: TerminalView) {
        view.teardown()
        views[view.pane] = nil
    }

    /// The loopback in a link is that of the machine where the program runs.
    func open(_ url: URL, from pane: UInt64) {
        guard ["http", "https", "mailto"].contains(url.scheme?.lowercased()) else { return }
        guard let core, let host = url.host(), Page.isLoopback(host), ["http", "https"].contains(url.scheme?.lowercased()),
              let space = spaces.first(where: { $0.tabs.contains { $0.pane == pane } }), space.machine != Core.machine else {
            return UIApplication.shared.open(url)
        }
        let port = url.port ?? (url.scheme?.lowercased() == "https" ? 443 : 80)
        let machine = machines.first { $0.id == space.machine }?.name ?? space.machine
        let here = pytty_app_open_port(core.handle, pane, UInt16(clamping: port))
        guard here > 0, let local = Page.local(url, port: Int(here)) else {
            problem = "Port \(port) of \(machine) cannot be opened."
            return
        }
        page = Page(url: local, machine: machine, link: url)
    }

    private func refreshIfChanged() {
        guard let core else { return }
        let spacesRev = pytty_app_spaces_revision(core.handle)
        let agentsRev = pytty_app_agent_panes_revision(core.handle)
        if agentsRev != revision.1 { needsReadingRefresh = true }
        let spacesChanged = spacesRev != revision.0
        if needsRefresh || spacesChanged || needsReadingRefresh {
            cancelTitleRefresh()
            let updateReadings = needsReadingRefresh
            needsRefresh = false
            needsReadingRefresh = false
            needsTitleRefresh = false
            refresh(updateReadings: updateReadings)
        } else if needsTitleRefresh {
            needsTitleRefresh = false
            scheduleTitleRefresh()
        }
    }

    private func scheduleTitleRefresh() {
        titleRefreshWork?.cancel()
        let work = DispatchWorkItem { [weak self] in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.titleRefreshWork = nil
                self.refresh(updateReadings: false)
            }
        }
        titleRefreshWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.12, execute: work)
    }

    private func cancelTitleRefresh() {
        titleRefreshWork?.cancel()
        titleRefreshWork = nil
    }

    private func refresh(updateReadings: Bool = true) {
        guard let core else { return }
        revision = (pytty_app_spaces_revision(core.handle), pytty_app_agent_panes_revision(core.handle))
        let (spaces, active) = core.spaces(of: window)
        let shown = spaces.indices.contains(active) ? spaces[active] : nil
        let machines = core.machines(of: window)
        let agents = core.agents(of: window)
        if spaces != self.spaces { self.spaces = spaces }
        if shown != activeSpace { activeSpace = shown }
        if agents != self.agents { self.agents = agents }
        if machines != self.machines { self.machines = machines }
        let newLink = activeMachine?.link
        if let active = activeMachine, active.isUnreachable {
            clearReconnecting()
        } else if newLink == PY_TTY_MACHINE_LINK_CONNECTED,
                  lastActiveMachineLink == PY_TTY_MACHINE_LINK_CONNECTING || lastActiveMachineLink == PY_TTY_MACHINE_LINK_OFFLINE {
            clearReconnecting()
        }
        lastActiveMachineLink = newLink
        let open = Set(spaces.flatMap(\.tabs).map(\.pane))
        for (pane, view) in views where !open.contains(pane) {
            view.teardown()
            views[pane] = nil
            choices[pane] = nil
        }
        if updateReadings { views.values.forEach(updateReading) }
        readingChanged()
        followTerminal()
    }

    /// Goes back to the terminal of the last time, else remembers the one that shows. iOS ends the
    /// app without a word, so this is not for the end.
    private func followTerminal() {
        if let (last, until) = returning {
            guard until > .now else { return returning = nil }
            for space in spaces {
                if let tab = space.tabs.first(where: { session($0.pane) == last }) { return select(tab, in: space) }
            }
        } else if let session = activeTab.flatMap({ session($0.pane) }), session != Preferences.lastSession {
            Preferences.lastSession = session
        }
    }

    private func handle(_ event: Core.Event) {
        switch event.kind {
        case PY_TTY_EVENT_KIND_LAYOUT_CHANGED:
            needsRefresh = true
        case PY_TTY_EVENT_KIND_TITLE_CHANGED:
            needsTitleRefresh = true
        case PY_TTY_EVENT_KIND_WINDOW_OPENED:
            // The first tabs that another pytty sent open it too.
            if window == 0 { window = event.window }
            needsRefresh = true
        case PY_TTY_EVENT_KIND_WINDOW_CLOSED:
            // The last terminal ended.
            if event.window == window { window = 0 }
            needsRefresh = true
        case PY_TTY_EVENT_KIND_MACHINE_UNREACHABLE:
            // `start` tries again, and the message comes only when that fails too.
            if opening != nil { wasUnreachable = true } else if event.text != Core.machine { problem = "\(event.text) does not answer" }
        case PY_TTY_EVENT_KIND_TAB_MOVE:
            moving = event.code == 0 ? (event.title, event.text) : nil
            if event.code == 2 { problem = "“\(event.title)” did not move: \(event.text)" }
            needsRefresh = true
        case PY_TTY_EVENT_KIND_FONT_SIZE_CHANGED, PY_TTY_EVENT_KIND_CONFIG_RELOADED, PY_TTY_EVENT_KIND_PANE_APPEARANCE_CHANGED:
            views.values.forEach { $0.reloadFont() }
        case PY_TTY_EVENT_KIND_SHOW_UI:
            // From a keyboard: the shortcut of the core, Control+Shift+P.
            if PyTTYUi(rawValue: UInt32(event.code)) == PY_TTY_UI_COMMAND_PALETTE { showsSearch = true }
        case PY_TTY_EVENT_KIND_COPY_TO_CLIPBOARD:
            if !event.text.isEmpty { UIPasteboard.general.string = event.text }
        case PY_TTY_EVENT_KIND_PASTE_REQUESTED:
            views[event.pane]?.pasteFromClipboard()
        case PY_TTY_EVENT_KIND_FILES_READY:
            sending = max(0, sending - 1)
            if event.code != 0, views[event.pane]?.isReading != true {
                unsafePaste = UnsafePaste(pane: event.pane, text: event.text)
            } else {
                paste(event.text, pane: event.pane)
            }
        case PY_TTY_EVENT_KIND_FILES_FAILED:
            sending = max(0, sending - 1)
            problem = "The file was not sent: \(event.text)"
        case PY_TTY_EVENT_KIND_OPEN_URL:
            if let url = URL(string: event.text) { open(url, from: event.pane) }
        case PY_TTY_EVENT_KIND_BELL:
            UINotificationFeedbackGenerator().notificationOccurred(.warning)
        case PY_TTY_EVENT_KIND_NOTIFICATION, PY_TTY_EVENT_KIND_APP_NOTIFICATION:
            notify(pane: event.pane, title: event.title, body: event.text)
        case PY_TTY_EVENT_KIND_CLIPBOARD_READ:
            if let core { pytty_app_answer_clipboard_read(core.handle, event.pane, false, nil, 0) }
        case PY_TTY_EVENT_KIND_CONFIG_WARNING, PY_TTY_EVENT_KIND_CONFIG_FAILED:
            problem = event.text
        default: break
        }
    }

    #if DEBUG
    /// Scripted input for tests, as the simulator has none without its window: `type:<text>`,
    /// `enter`, `ctrl:<letter>`, `shift-tab`, `wait:<seconds>`, ... (docs/ios.md), one step a line.
    private func run(steps: String) {
        Task {
            for step in steps.split(separator: "\n") {
                let parts = step.split(separator: ":", maxSplits: 1).map(String.init)
                let view = activeTab.flatMap { views[$0.pane] }
                switch parts[0] {
                case "type": view?.insertText(parts[1])
                case "enter": view?.insertText("\n")
                case "ctrl":
                    view?.toggle(PYTTY_MODS_CTRL)
                    view?.insertText(parts[1])
                case "shift-tab": view?.press(Key.tab, mods: UInt16(PYTTY_MODS_SHIFT))
                case "new-tab": newTab(on: parts.count > 1 ? parts[1] : activeSpace?.machine ?? Core.machine)
                case "new-agent": newTab(on: parts.count > 1 ? parts[1] : activeSpace?.machine ?? Core.machine, agent: true)
                case "new-space": newSpace(on: parts[1])
                case "machine": machines.first { $0.name == parts[1] }.map(select)
                case "space": spaces.first { $0.name == parts[1] }.map(select)
                case "tab":
                    // `last`, or an index.
                    let index = Int(parts[1]) ?? tabs.count - 1
                    if let space = activeSpace, tabs.indices.contains(index) { select(tabs[index], in: space) }
                case "close-tab": activeTab.map(close)
                case "favorite": activeTab.map { setFavorite($0, !$0.isFavorite) }
                case "talk": view?.reading?.toggleTalk()
                case "heard": view?.reading?.pretend(parts[1])
                case "quote": view?.reading?.quote(parts[1])
                case "move-tab":
                    if let tab = activeTab, let machine = machines.first(where: { $0.name == parts[1] }) { move(tab, to: machine, space: nil) }
                case "keyboard":
                    _ = parts[1] == "on" ? view?.becomeFirstResponder() : view?.resignFirstResponder()
                case "rotate":
                    view?.window?.windowScene?.requestGeometryUpdate(
                        .iOS(interfaceOrientations: parts[1] == "landscape" ? .landscapeRight : .portrait))
                case "machines": showsMachines = true
                case "search":
                    if parts.count > 1 { find(parts[1]).first.map(run) } else { showsSearch = true }
                case "settings": showsSettings = true
                case "devices":
                    settingsPath = [.devices]
                    showsSettings = true
                case "allow", "forbid":
                    _ = Tailnet.shared.status.devices.first { $0.name == parts[1] }?.allow(parts[0] == "allow")
                case "login": Tailnet.shared.login()
                case "logout": Tailnet.shared.logout()
                #if PYTTY_VM
                case "vm-stop": VirtualMachine.shared.stop()
                case "vm-start": newTab(on: Core.machine)
                case "vm-download": if let url = URL(string: parts[1]) { SystemImage.shared.download(url) }
                #endif
                case "wait": try? await Task.sleep(for: .seconds(Double(parts[1]) ?? 1))
                default: NSLog("unknown step \(step)")
                }
            }
        }
    }
    #endif

    /// With the first terminal: only programs have something to tell.
    private func requestNotifications() {
        #if DEBUG
        if ProcessInfo.processInfo.environment["PYTTY_STEPS"] != nil { return }
        #endif
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { @Sendable _, _ in }
    }

    private func notify(pane: UInt64, title: String, body: String) {
        let content = UNMutableNotificationContent()
        content.title = title.isEmpty ? "PyTTY" : title
        content.body = body
        content.sound = .default
        if pane != 0 { content.userInfo["pane"] = pane }
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: UUID().uuidString, content: content, trigger: nil))
    }
}

private final class NotificationDelegate: NSObject, UNUserNotificationCenterDelegate {
    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions {
        [.banner, .sound]
    }

    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse
    ) async {
        let pane = (response.notification.request.content.userInfo["pane"] as? NSNumber)?.uint64Value ?? 0
        guard pane != 0 else { return }
        await MainActor.run { AppModel.shared.open(pane: pane) }
    }
}
