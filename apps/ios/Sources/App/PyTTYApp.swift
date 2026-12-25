import SwiftUI

@main
struct PyTTYApp: App {
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            MainView()
        }
        .onChange(of: phase, initial: true) { _, phase in
            if phase == .active {
                VirtualMachine.shared.start()
                if !Preferences.background { Ports.shared.reopen() }
            }
            AppModel.shared.activeChanged(phase == .active)
            KeepAlive.shared.update(Preferences.background)
        }
    }
}

struct MainView: View {
    @Environment(\.colorScheme) private var scheme
    private let machine = VirtualMachine.shared
    @Bindable private var model = AppModel.shared

    var body: some View {
        VStack(spacing: 0) {
            if case .running = machine.state {
                TabBar(model: model, showsSettings: $model.showsSettings)
                if let pane = model.activeTab?.pane {
                    TerminalPane(pane: pane)
                } else {
                    Spacer()
                }
            } else {
                StartView(machine: machine, showsSettings: $model.showsSettings)
            }
        }
        .background(Color(uiColor: .systemBackground))
        .onChange(of: machine.state) { _, state in if state == .running { model.open() } }
        .onChange(of: scheme) { _, scheme in model.appearanceChanged(dark: scheme == .dark) }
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
}

/// Hosts the view of the active terminal. The views stay alive in the model.
private struct TerminalPane: UIViewRepresentable {
    let pane: UInt64

    func makeUIView(context: Context) -> UIView { UIView() }

    func updateUIView(_ host: UIView, context: Context) {
        guard let view = AppModel.shared.view(for: pane), view.superview !== host else { return }
        let hadKeyboard = host.subviews.contains(where: \.isFirstResponder)
        let first = host.subviews.isEmpty
        host.subviews.forEach { $0.removeFromSuperview() }
        view.frame = host.bounds
        view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        host.addSubview(view)
        if hadKeyboard || first { DispatchQueue.main.async { _ = view.becomeFirstResponder() } }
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

private struct TabBar: View {
    let model: AppModel
    @Binding var showsSettings: Bool
    @State private var closing: Core.Tab?

    var body: some View {
        HStack(spacing: 4) {
            ScrollViewReader { reader in
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 4) {
                        ForEach(Array(model.tabs.enumerated()), id: \.element.id) { index, tab in
                            let isActive = index == model.active
                            Button { model.select(tab) } label: {
                                Text(tab.title.isEmpty ? "Terminal" : tab.title)
                                    .font(.subheadline.weight(isActive ? .semibold : .regular))
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                                    .frame(maxWidth: 180)
                                    .padding(.horizontal, 12)
                                    .frame(height: 32)
                                    .background(isActive ? Color(uiColor: .secondarySystemFill) : .clear, in: .rect(cornerRadius: 8))
                                    .contentShape(.rect)
                            }
                            .buttonStyle(.plain)
                            .foregroundStyle(isActive ? .primary : .secondary)
                            .accessibilityAddTraits(isActive ? .isSelected : [])
                            .contextMenu {
                                Button("Close Tab", systemImage: "xmark", role: .destructive) { closing = tab }
                            }
                            .id(tab.id)
                        }
                    }
                }
                .onChange(of: model.activeTab?.id) { _, id in withAnimation { reader.scrollTo(id) } }
            }
            Button { model.newTab() } label: { Image(systemName: "plus").frame(width: 40, height: 36) }
                .accessibilityLabel("New Tab")
            if !Ports.shared.open.isEmpty { PortsMenu() }
            Button { showsSettings = true } label: { Image(systemName: "gearshape").frame(width: 40, height: 36) }
                .accessibilityLabel("Settings")
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 4)
        .confirmationDialog("Close this tab? Its programs end.", isPresented: .constant(closing != nil),
                            titleVisibility: .visible, presenting: closing) { tab in
            Button("Close Tab", role: .destructive) { model.close(tab); closing = nil }
            Button("Cancel", role: .cancel) { closing = nil }
        }
    }
}

/// What the screen shows until Linux answers, and when it stops.
private struct StartView: View {
    let machine: VirtualMachine
    @Binding var showsSettings: Bool

    var body: some View {
        VStack(spacing: 20) {
            Spacer()
            switch machine.state {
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
            case .needsSystem:
                SystemImageView()
                    .onChange(of: SystemImage.shared.next) { _, next in if next != nil { machine.start() } }
            case .waitingForJIT:
                ProgressView()
                Text("Waiting for StikDebug").font(.headline)
                Text("It lets Linux run fast. StikDebug needs its VPN and a pairing file.")
                    .foregroundStyle(.secondary).multilineTextAlignment(.center)
                Button("Start Without It") { machine.startWithoutJIT() }.buttonStyle(.bordered)
            case .off:
                Button("Start Linux") { machine.start() }.buttonStyle(.borderedProminent)
            case .stopping:
                ProgressView()
                Text("Stopping Linux").font(.headline)
            case .booting, .running:
                ProgressView()
                Text("Starting Linux").font(.headline)
            }
            Spacer()
            Button("Settings") { showsSettings = true }
        }
        .padding(24)
        .frame(maxWidth: .infinity)
    }
}
