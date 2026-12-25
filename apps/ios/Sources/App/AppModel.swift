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
    /// A new terminal waits for the Linux in the app.
    private(set) var isWaitingForLinux = false
    enum SettingsPage { case devices }
    var settingsPath: [SettingsPage] = []
    var showsSettings = debugFlag("PYTTY_SETTINGS") {
        didSet { setKeyboard(!showsSettings) }
    }
    var showsMachines = debugFlag("PYTTY_MACHINES") {
        didSet { setKeyboard(!showsMachines) }
    }
    var showsSearch = false {
        didSet { setKeyboard(!showsSearch) }
    }
    var unsafePaste: String?
    var problem: String?

    @ObservationIgnored private var core: Core?
    @ObservationIgnored private var window: UInt64 = 0
    @ObservationIgnored private var views: [UInt64: TerminalView] = [:]
    @ObservationIgnored private var opening: Task<Void, Never>?
    /// The spaces and the agents of the core as `refresh` saw them last.
    @ObservationIgnored private var revision: (UInt64, UInt64) = (0, 0)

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
        let core = Core()
        self.core = core
        core.onEvent = { [weak self] in self?.handle($0) }
        core.onOutput = { [weak self] panes in
            for pane in panes { self?.views[pane]?.outputDidChange() }
        }
        core.onPolled = { [weak self] in self?.refreshIfChanged() }
        appearanceChanged(dark: UITraitCollection.current.userInterfaceStyle == .dark)
        core.setNetwork(Tailnet.shared.status)
        pytty_app_restore_on_launch(core.handle)
        core.poll()
        refresh()
        #if DEBUG
        if let steps = ProcessInfo.processInfo.environment["PYTTY_STEPS"] { run(steps: steps) }
        #endif
    }

    // MARK: Tabs and spaces

    /// A new terminal in `space`, else in a space of `machine`. With `agent` it runs the agent.
    func newTab(on machine: String, in space: Core.Space? = nil, agent: Bool = false) {
        // The one before can wait for Linux, which can take long.
        stopWaiting()
        opening = Task { await openTab(on: machine, in: space, agent: agent) }
    }

    /// The user goes to another terminal. Linux starts all the same.
    private func stopWaiting() {
        opening?.cancel()
        isWaitingForLinux = false
    }

    private func openTab(on machine: String, in space: Core.Space?, agent: Bool) async {
        if machine == Core.machine, VirtualMachine.shared.state != .running {
            isWaitingForLinux = true
            VirtualMachine.shared.start()
            while VirtualMachine.shared.state != .running {
                // The start screen stays, with the reason.
                if VirtualMachine.shared.hasFailed || Task.isCancelled { return }
                try? await Task.sleep(for: .milliseconds(100))
            }
        }
        // The first connection to another computer.
        for _ in 0..<100 where machines.first(where: { $0.id == machine })?.link == PY_TTY_MACHINE_LINK_CONNECTING {
            try? await Task.sleep(for: .milliseconds(100))
        }
        // `tyttyy` in the Linux answers a moment after the start, and later on a busy phone.
        for _ in 0..<(machine == Core.machine ? 150 : 1) {
            if Task.isCancelled { return }
            if open(on: machine, in: space) {
                isWaitingForLinux = false
                if agent, let pane = activeTab?.pane { core?.run(Preferences.agent, pane: pane) }
                requestNotifications()
                return
            }
            try? await Task.sleep(for: .milliseconds(200))
        }
        isWaitingForLinux = false
        problem = "\(machines.first { $0.id == machine }?.name ?? machine) does not answer"
    }

    private func open(on machine: String, in space: Core.Space?) -> Bool {
        guard let core else { return false }
        let before = activeTab?.id
        let spaces = spaces.filter { $0.machine == machine }
        if window == 0 {
            window = core.openWindow(on: machine)
        } else if let space = space ?? spaces.first(where: { $0.id == activeSpace?.id }) ?? spaces.first {
            core.perform("new_tab", pane: pytty_app_space_pane(core.handle, space.id))
        } else {
            _ = pytty_app_select_machine(core.handle, window, machine)
        }
        core.poll()
        refresh()
        return activeTab != nil && activeTab?.id != before
    }

    func newSpace(on machine: String) {
        guard let core, let space = spaces.first(where: { $0.machine == machine }) else { return newTab(on: machine) }
        core.perform("new_space", pane: pytty_app_space_pane(core.handle, space.id))
        core.poll()
    }

    /// The space of the machine that showed last, or a first terminal there.
    func select(_ machine: Core.Machine) {
        guard let core else { return }
        guard spaces.contains(where: { $0.machine == machine.id }) else { return newTab(on: machine.id) }
        stopWaiting()
        _ = pytty_app_select_machine(core.handle, window, machine.id)
        core.poll()
        refresh()
    }

    func select(_ space: Core.Space) {
        guard let core else { return }
        stopWaiting()
        _ = pytty_app_select_space(core.handle, space.id)
        core.poll()
        refresh()
    }

    func select(_ tab: Core.Tab, in space: Core.Space) {
        guard let core else { return }
        stopWaiting()
        if space.id != activeSpace?.id { _ = pytty_app_select_space(core.handle, space.id) }
        _ = pytty_app_select_tab(core.handle, window, tab.id)
        core.poll()
        refresh()
    }

    func find(_ query: String) -> [Core.PaletteItem] { core?.palette(query) ?? [] }

    func run(_ item: Core.PaletteItem) {
        guard let core else { return }
        stopWaiting()
        core.run(item)
        core.poll()
        refresh()
    }

    /// The tab next to the active one in its space.
    func neighbour(_ step: Int) -> Core.Tab? {
        guard let space = activeSpace, space.tabs.indices.contains(space.activeTab + step) else { return nil }
        return space.tabs[space.activeTab + step]
    }

    func close(_ tab: Core.Tab) {
        guard let core else { return }
        for pane in tab.panes { pytty_app_close_pane(core.handle, pane) }
        core.poll()
    }

    func rename(_ space: Core.Space, to name: String) {
        guard let core else { return }
        _ = pytty_app_rename_space(core.handle, space.id, name)
        core.poll()
        refresh()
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

    private func setKeyboard(_ shows: Bool) {
        let view = activeTab.flatMap { views[$0.pane] }
        _ = shows ? view?.becomeFirstResponder() : view?.resignFirstResponder()
    }

    func pasteUnchecked(_ text: String) {
        guard let core, let pane = activeTab?.pane else { return }
        _ = core.paste(text, pane: pane, checked: false)
    }

    func appearanceChanged(dark: Bool) {
        guard let core else { return }
        pytty_app_set_appearance(core.handle, dark)
        for view in views.values { view.redraw() }
    }

    func activeChanged(_ isActive: Bool) {
        guard let core, window != 0 else { return }
        // A program in the background can then send a notification.
        pytty_app_set_window_focused(core.handle, window, isActive)
        if isActive { views.values.forEach { $0.redraw() } }
        core.poll()
    }

    func view(for pane: UInt64) -> TerminalView? {
        guard let core else { return nil }
        if let view = views[pane] { return view }
        let view = TerminalView(pane: pane, core: core)
        view.onUnsafePaste = { [weak self] in self?.unsafePaste = $0 }
        views[pane] = view
        return view
    }

    private func refreshIfChanged() {
        guard let core else { return }
        let new = (pytty_app_spaces_revision(core.handle), pytty_app_agent_panes_revision(core.handle))
        if new != revision { refresh() }
    }

    private func refresh() {
        guard let core else { return }
        revision = (pytty_app_spaces_revision(core.handle), pytty_app_agent_panes_revision(core.handle))
        let (spaces, active) = core.spaces(of: window)
        let shown = spaces.indices.contains(active) ? spaces[active] : nil
        let machines = core.machines(of: window)
        if spaces != self.spaces { self.spaces = spaces }
        if shown != activeSpace { activeSpace = shown }
        if machines != self.machines { self.machines = machines }
        let open = Set(spaces.flatMap(\.tabs).flatMap(\.panes))
        for (pane, view) in views where !open.contains(pane) {
            view.teardown()
            views[pane] = nil
        }
    }

    private func handle(_ event: Core.Event) {
        switch event.kind {
        case PY_TTY_EVENT_KIND_LAYOUT_CHANGED, PY_TTY_EVENT_KIND_TITLE_CHANGED:
            refresh()
        case PY_TTY_EVENT_KIND_WINDOW_OPENED:
            // The first tabs that another pytty sent open it too.
            if window == 0 { window = event.window }
            refresh()
        case PY_TTY_EVENT_KIND_WINDOW_CLOSED:
            // The last terminal ended.
            if event.window == window { window = 0 }
            refresh()
        case PY_TTY_EVENT_KIND_MACHINE_UNREACHABLE:
            if event.text != Core.machine { problem = "\(event.text) does not answer" }
        case PY_TTY_EVENT_KIND_FONT_SIZE_CHANGED, PY_TTY_EVENT_KIND_CONFIG_RELOADED, PY_TTY_EVENT_KIND_PANE_APPEARANCE_CHANGED:
            views.values.forEach { $0.reloadFont() }
        case PY_TTY_EVENT_KIND_SHOW_UI:
            // From a keyboard: the shortcut of the core, Control+Shift+P.
            if PyTTYUi(rawValue: UInt32(event.code)) == PY_TTY_UI_COMMAND_PALETTE { showsSearch = true }
        case PY_TTY_EVENT_KIND_COPY_TO_CLIPBOARD:
            if !event.text.isEmpty { UIPasteboard.general.string = event.text }
        case PY_TTY_EVENT_KIND_PASTE_REQUESTED:
            views[event.pane]?.pasteFromClipboard()
        case PY_TTY_EVENT_KIND_OPEN_URL:
            if let url = URL(string: event.text), ["http", "https", "mailto"].contains(url.scheme?.lowercased()) {
                UIApplication.shared.open(url)
            }
        case PY_TTY_EVENT_KIND_BELL:
            UINotificationFeedbackGenerator().notificationOccurred(.warning)
        case PY_TTY_EVENT_KIND_NOTIFICATION, PY_TTY_EVENT_KIND_APP_NOTIFICATION:
            notify(title: event.title, body: event.text)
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
                case "tab": Int(parts[1]).map { tabs[$0] }.map { select($0, in: activeSpace!) }
                case "close-tab": activeTab.map(close)
                case "swipe":
                    let distance = Double(parts[1]) ?? 0
                    for step in 1...10 {
                        view?.onSwipe?(distance * Double(step) / 10, 0, false)
                        try? await Task.sleep(for: .milliseconds(16))
                    }
                    view?.onSwipe?(distance, 0, true)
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
                case "vm-stop": VirtualMachine.shared.stop()
                case "vm-start": newTab(on: Core.machine)
                case "vm-download": if let url = URL(string: parts[1]) { SystemImage.shared.download(url) }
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

    private func notify(title: String, body: String) {
        let content = UNMutableNotificationContent()
        content.title = title.isEmpty ? "PyTTY" : title
        content.body = body
        content.sound = .default
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: UUID().uuidString, content: content, trigger: nil))
    }
}
