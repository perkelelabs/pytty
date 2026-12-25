import Observation
import PyTTYCore
import SwiftUI
import UserNotifications

/// The window of the core as the screen shows it: its tabs, and a view for each terminal.
@Observable
final class AppModel {
    static let shared = AppModel()

    #if DEBUG
    private static let startsWithSettings = ProcessInfo.processInfo.environment["PYTTY_SETTINGS"] != nil
    #else
    private static let startsWithSettings = false
    #endif

    private(set) var tabs: [Core.Tab] = []
    private(set) var active = 0
    var showsSettings = startsWithSettings {
        didSet { setKeyboard(!showsSettings) }
    }
    var unsafePaste: String?
    var problem: String?

    @ObservationIgnored private var core: Core?
    @ObservationIgnored private var window: UInt64 = 0
    @ObservationIgnored private var opening: Task<Void, Never>?
    @ObservationIgnored private var views: [UInt64: TerminalView] = [:]

    var activeTab: Core.Tab? { tabs.indices.contains(active) ? tabs[active] : nil }

    /// Linux answers: opens the first terminal.
    func open() {
        guard core == nil else {
            if window == 0 || tabs.isEmpty { openWindow() }
            return
        }
        let core = Core()
        self.core = core
        core.onEvent = { [weak self] in self?.handle($0) }
        core.onOutput = { [weak self] panes in
            for pane in panes { self?.views[pane]?.outputDidChange() }
        }
        appearanceChanged(dark: UITraitCollection.current.userInterfaceStyle == .dark)
        openWindow()
        #if DEBUG
        if let steps = ProcessInfo.processInfo.environment["PYTTY_STEPS"] {
            Task {
                while window == 0 { try? await Task.sleep(for: .milliseconds(100)) }
                run(steps: steps)
            }
            return
        }
        #endif
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { @Sendable _, _ in }
    }

    /// `tyttyy` in the Linux answers a moment after the start, and later on a busy phone.
    private func openWindow() {
        guard let core, opening == nil else { return }
        opening = Task {
            defer { opening = nil }
            for _ in 0..<150 {
                window = core.openWindow()
                core.poll()
                if window != 0 { return refresh() }
                try? await Task.sleep(for: .milliseconds(200))
            }
            problem = "The terminal did not start"
        }
    }

    func newTab() {
        guard let core, let pane = activeTab?.pane else { return openWindow() }
        core.perform("new_tab", pane: pane)
        core.poll()
    }

    func select(_ tab: Core.Tab) {
        guard let core else { return }
        _ = pytty_app_select_tab(core.handle, window, tab.id)
        core.poll()
        refresh()
    }

    func close(_ tab: Core.Tab) {
        guard let core else { return }
        for pane in tab.panes { pytty_app_close_pane(core.handle, pane) }
        core.poll()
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
        guard let core else { return }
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

    private func refresh() {
        guard let core else { return }
        let (tabs, active) = core.tabs(of: window)
        if tabs != self.tabs { self.tabs = tabs }
        if active != self.active { self.active = active }
        let open = Set(tabs.flatMap(\.panes))
        for (pane, view) in views where !open.contains(pane) {
            view.teardown()
            views[pane] = nil
        }
    }

    private func handle(_ event: Core.Event) {
        switch event.kind {
        case PY_TTY_EVENT_KIND_LAYOUT_CHANGED, PY_TTY_EVENT_KIND_TITLE_CHANGED:
            refresh()
        case PY_TTY_EVENT_KIND_WINDOW_CLOSED:
            // The last terminal ended: the phone always shows one.
            refresh()
            if VirtualMachine.shared.state == .running { DispatchQueue.main.async { self.openWindow() } }
        case PY_TTY_EVENT_KIND_FONT_SIZE_CHANGED, PY_TTY_EVENT_KIND_CONFIG_RELOADED, PY_TTY_EVENT_KIND_PANE_APPEARANCE_CHANGED:
            views.values.forEach { $0.reloadFont() }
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
    /// `enter`, `ctrl:<letter>`, `shift-tab`, `new-tab`, `vm-stop`, `vm-start`,
    /// `vm-download:<url>`, `wait:<seconds>`, one step a line.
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
                case "new-tab": newTab()
                case "vm-stop": VirtualMachine.shared.stop()
                case "vm-start": VirtualMachine.shared.start()
                case "vm-download": if let url = URL(string: parts[1]) { SystemImage.shared.download(url) }
                case "wait": try? await Task.sleep(for: .seconds(Double(parts[1]) ?? 1))
                default: NSLog("unknown step \(step)")
                }
            }
        }
    }
    #endif

    private func notify(title: String, body: String) {
        let content = UNMutableNotificationContent()
        content.title = title.isEmpty ? "PyTTY" : title
        content.body = body
        content.sound = .default
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: UUID().uuidString, content: content, trigger: nil))
    }
}
