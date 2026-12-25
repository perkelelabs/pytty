import PyTTYCore
import SwiftUI

@main
struct PyTTYApp: App {
    @Environment(\.scenePhase) private var phase
    @State private var asleepSince: Date?

    #if DEBUG
    init() {
        if let address = ProcessInfo.processInfo.environment["PYTTY_TAILNET_PROBE"] { Tailnet.probe(address) }
    }
    #endif

    var body: some Scene {
        WindowGroup {
            MainView()
        }
        .onChange(of: phase, initial: true) { _, phase in
            switch phase {
            case .active:
                SystemImage.shared.proxy = { Tailnet.shared.proxy }
                AppModel.shared.start()
                Tailnet.shared.resume()
                if let asleepSince { Tailnet.shared.wake(after: Date().timeIntervalSince(asleepSince)) }
                asleepSince = nil
                if !Preferences.background { Ports.shared.reopen() }
            case .background:
                asleepSince = Date()
            default: break
            }
            AppModel.shared.activeChanged(phase == .active)
        }
        .onChange(of: VirtualMachine.shared.state == .running) { _, _ in KeepAlive.shared.updateForLinux() }
    }
}

struct MainView: View {
    @Environment(\.colorScheme) private var scheme
    private let machine = VirtualMachine.shared
    @Bindable private var model = AppModel.shared

    var body: some View {
        screen
            .background(Color(uiColor: .systemBackground))
            .onChange(of: scheme) { _, scheme in model.appearanceChanged(dark: scheme == .dark) }
            .sheet(isPresented: $model.showsMachines) { MachinesView(model: model, isSheet: true) }
            .sheet(isPresented: $model.showsSearch) { SearchView(model: model) }
            .sheet(isPresented: $model.showsSettings) { SettingsView() }
            .alert("Paste this text?", isPresented: .constant(model.unsafePaste != nil), presenting: model.unsafePaste) { text in
                Button("Paste") { model.pasteUnchecked(text); model.unsafePaste = nil }
                Button("Cancel", role: .cancel) { model.unsafePaste = nil }
            } message: { text in
                Text("It can run commands:\n\(text.prefix(300))")
            }
            .alert("PyTTY", isPresented: .constant(model.problem != nil), presenting: model.problem) { _ in
                Button("OK") { model.problem = nil }
            } message: { Text($0) }
    }

    @ViewBuilder private var screen: some View {
        if model.isWaitingForLinux {
            StartView(machine: machine)
        } else if let tab = model.activeTab, let space = model.activeSpace {
            VStack(spacing: 0) {
                TabBar(model: model, space: space)
                if space.machine == Core.machine, machine.state != .running {
                    StartView(machine: machine)
                } else {
                    TerminalPane(pane: tab.pane)
                        .overlay(alignment: .top) { OfflineNote(machine: model.activeMachine) }
                }
            }
        } else if machine.hasFailed {
            StartView(machine: machine)
        } else {
            MachinesView(model: model, isSheet: false)
        }
    }
}

/// Hosts the view of the active terminal. The views stay alive in the model.
private struct TerminalPane: UIViewRepresentable {
    let pane: UInt64

    func makeUIView(context: Context) -> TerminalHost { TerminalHost() }

    func updateUIView(_ host: TerminalHost, context: Context) {
        if let view = AppModel.shared.view(for: pane) { host.show(view) }
    }
}

/// Follows a finger that moves the terminal sideways to the next tab.
private final class TerminalHost: UIView {
    private weak var current: TerminalView?
    /// 1 when the next terminal comes from the right, -1 from the left, 0 without a swipe.
    private var direction: CGFloat = 0

    override init(frame: CGRect) {
        super.init(frame: frame)
        clipsToBounds = true
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not supported") }

    func show(_ view: TerminalView) {
        guard view.superview !== self else { return }
        let hadKeyboard = current?.isFirstResponder ?? true
        subviews.forEach { $0.removeFromSuperview() }
        view.transform = .identity
        view.frame = bounds
        view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        addSubview(view)
        current = view
        view.onSwipe = { [weak self] in self?.swiped($0, $1, $2) }
        if direction != 0 {
            view.transform = CGAffineTransform(translationX: direction * bounds.width, y: 0)
            direction = 0
            UIView.animate(withDuration: 0.18, delay: 0, options: .curveEaseOut) { view.transform = .identity }
        }
        if hadKeyboard { DispatchQueue.main.async { _ = view.becomeFirstResponder() } }
    }

    private func swiped(_ distance: CGFloat, _ speed: CGFloat, _ ended: Bool) {
        guard let view = current, let space = AppModel.shared.activeSpace else { return }
        let next = AppModel.shared.neighbour(distance < 0 ? 1 : -1)
        guard ended else {
            view.transform = CGAffineTransform(translationX: next == nil ? distance / 4 : distance, y: 0)
            return
        }
        let flicks = abs(speed) > 500 && speed.sign == distance.sign
        guard let next, flicks || abs(distance) > bounds.width / 3 else {
            UIView.animate(withDuration: 0.2) { view.transform = .identity }
            return
        }
        direction = distance < 0 ? 1 : -1
        let away = CGAffineTransform(translationX: -direction * bounds.width, y: 0)
        UIView.animate(withDuration: 0.12, delay: 0, options: .curveEaseIn) { view.transform = away } completion: { _ in
            AppModel.shared.select(next, in: space)
        }
    }
}

/// The machine of the terminal does not answer. The core connects again by itself.
private struct OfflineNote: View {
    let machine: Core.Machine?

    var body: some View {
        if let machine, machine.link == PY_TTY_MACHINE_LINK_OFFLINE, !machine.isOwn {
            Label("\(machine.name) is offline", systemImage: "wifi.slash")
                .font(.footnote.weight(.medium))
                .padding(.horizontal, 12)
                .padding(.vertical, 6)
                .background(.regularMaterial, in: .capsule)
                .padding(.top, 8)
        }
    }
}

/// The servers in the Linux, to open in the browser.
private struct PortsMenu: View {
    @Environment(\.openURL) private var openURL

    var body: some View {
        Menu {
            ForEach(Ports.shared.open, id: \.self) { port in
                Button("localhost:\(String(port))") {
                    if let url = URL(string: "http://localhost:\(port)") { openURL(url) }
                }
            }
        } label: { Image(systemName: "globe").frame(width: 40, height: 36) }
            .accessibilityLabel("Servers")
    }
}

/// The machine and space on the screen, their tabs, and what makes a new one.
private struct TabBar: View {
    let model: AppModel
    let space: Core.Space

    var body: some View {
        HStack(spacing: 4) {
            Button { model.showsMachines = true } label: {
                HStack(spacing: 6) {
                    Image(systemName: "sidebar.left").font(.body)
                    VStack(alignment: .leading, spacing: 0) {
                        Text(model.activeMachine?.name ?? space.machine).font(.footnote.weight(.semibold))
                        Text(space.name).font(.caption2).foregroundStyle(.secondary)
                    }
                    .lineLimit(1)
                    .frame(maxWidth: 84, alignment: .leading)
                }
                .padding(.horizontal, 8)
                .frame(height: 36)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .fixedSize()
            .accessibilityLabel("Machines and Spaces")
            .accessibilityValue("\(model.activeMachine?.name ?? space.machine), \(space.name)")
            Divider().frame(height: 22)
            tabs
            Button { model.showsSearch = true } label: { Image(systemName: "magnifyingglass").frame(width: 36, height: 36) }
                .keyboardShortcut("p", modifiers: [.command, .shift])
                .accessibilityLabel("Search")
            NewMenu(model: model, machine: space.machine, space: space) {
                Image(systemName: "plus").frame(width: 40, height: 36)
            }
            if space.machine == Core.machine, !Ports.shared.open.isEmpty { PortsMenu() }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 4)
    }

    private var tabs: some View {
        ScrollViewReader { reader in
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 4) {
                    ForEach(Array(space.tabs.enumerated()), id: \.element.id) { index, tab in
                        let isActive = index == space.activeTab
                        Button { model.select(tab, in: space) } label: {
                            Text(tab.title.isEmpty ? "Terminal" : tab.title)
                                .font(.subheadline.weight(isActive ? .semibold : .regular))
                                .lineLimit(1)
                                .truncationMode(.middle)
                                .frame(maxWidth: 160)
                                .padding(.horizontal, 12)
                                .frame(height: 32)
                                .background(isActive ? Color(uiColor: .secondarySystemFill) : .clear, in: .rect(cornerRadius: 8))
                                .contentShape(.rect)
                        }
                        .buttonStyle(.plain)
                        .foregroundStyle(isActive ? .primary : .secondary)
                        .accessibilityAddTraits(isActive ? .isSelected : [])
                        .contextMenu {
                            Button("Close Tab", systemImage: "xmark", role: .destructive) { model.close(tab) }
                        }
                        .id(tab.id)
                    }
                }
            }
            .onChange(of: model.activeTab?.id, initial: true) { _, id in withAnimation { reader.scrollTo(id) } }
        }
    }
}

/// What the screen shows until Linux answers, and when it stops.
private struct StartView: View {
    let machine: VirtualMachine

    var body: some View {
        if machine.state == .needsSystem {
            VStack(spacing: 0) {
                SystemImageView()
                    .onChange(of: SystemImage.shared.next) { _, next in if next != nil { machine.start() } }
                buttons.padding(16)
            }
            .frame(maxWidth: .infinity)
            .background(Color(uiColor: .systemGroupedBackground))
        } else {
            progress
        }
    }

    private var buttons: some View {
        HStack(spacing: 32) {
            Button("Machines") { AppModel.shared.showsMachines = true }
            Button("Settings") { AppModel.shared.showsSettings = true }
        }
    }

    private var progress: some View {
        VStack(spacing: 20) {
            Spacer()
            switch machine.state {
            case .off:
                Image(systemName: "power").font(.largeTitle).foregroundStyle(.secondary)
                Text("Linux Is Off").font(.headline)
                // The terminals of the last time ended with it.
                Button("Start Linux") { AppModel.shared.newTab(on: Core.machine) }.buttonStyle(.borderedProminent)
            case .stopped(let reason):
                Image(systemName: "power").font(.largeTitle).foregroundStyle(.secondary)
                Text(reason).font(.headline)
                Text("Close PyTTY in the app switcher and open it again to start Linux.")
                    .foregroundStyle(.secondary).multilineTextAlignment(.center)
                ScrollView {
                    Text(machine.console).font(.caption.monospaced()).textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(maxHeight: 260)
            case .waitingForJIT:
                ProgressView()
                Text("Waiting for StikDebug").font(.headline)
                Text("It lets Linux run fast. StikDebug needs its VPN and a pairing file.")
                    .foregroundStyle(.secondary).multilineTextAlignment(.center)
                Button("Start Without It") { machine.startWithoutJIT() }.buttonStyle(.bordered)
            case .stopping:
                ProgressView()
                Text("Stopping Linux").font(.headline)
            case .needsSystem, .booting, .running:
                ProgressView()
                Text("Starting Linux").font(.headline)
            }
            Spacer()
            buttons
        }
        .padding(24)
        .frame(maxWidth: .infinity)
    }
}
