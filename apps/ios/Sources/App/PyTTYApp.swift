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
                #if PYTTY_VM
                SystemImage.shared.proxy = { Tailnet.shared.proxy }
                #endif
                AppModel.shared.start()
                Tailnet.shared.resume()
                if let asleepSince {
                    let sleep = Date().timeIntervalSince(asleepSince)
                    Tailnet.shared.wake(after: sleep)
                    AppModel.shared.resumedFromBackground(after: sleep)
                }
                asleepSince = nil
                #if PYTTY_VM
                if !Preferences.background { Ports.shared.reopen() }
                #endif
            case .background:
                asleepSince = Date()
            default: break
            }
            AppModel.shared.activeChanged(phase == .active)
        }
        #if PYTTY_VM
        .onChange(of: VirtualMachine.shared.state == .running) { _, _ in KeepAlive.shared.updateForLinux() }
        #endif
    }
}

struct MainView: View {
    @Environment(\.colorScheme) private var scheme
    #if PYTTY_VM
    private let machine = VirtualMachine.shared
    #endif
    @Bindable private var model = AppModel.shared

    var body: some View {
        screen
            .background(Color(uiColor: .systemBackground))
            .onChange(of: scheme) { _, scheme in model.appearanceChanged(dark: scheme == .dark) }
            .sheet(isPresented: $model.showsMachines) { MachinesView(model: model, isSheet: true) }
            .sheet(item: $model.page) { PageView(page: $0).interactiveDismissDisabled() }
            .sheet(isPresented: $model.showsSearch) { SearchView(model: model) }
            .sheet(isPresented: $model.showsSettings) { SettingsView() }
            .modifier(Attachments(model: model))
            .alert("Paste this text?", isPresented: .init { model.unsafePaste != nil } set: { if !$0 { model.unsafePaste = nil } },
                   presenting: model.unsafePaste) { paste in
                Button("Paste") { model.pasteUnchecked(paste) }
                Button("Cancel", role: .cancel) {}
            } message: { paste in
                Text("It can run commands:\n\(paste.text.prefix(300))")
            }
            .modifier(PathMenu(model: model))
            .overlay(alignment: .bottom) { if model.activeTab != nil { MovingNote(model: model).allowsHitTesting(false) } }
            .modifier(MoveQuestions(model: model, isActive: !model.showsMachines))
    }

    @ViewBuilder private var screen: some View {
        #if PYTTY_VM
        if model.isWaitingForLinux {
            StartView(machine: machine)
        } else if model.activeTab != nil, let space = model.activeSpace {
            VStack(spacing: 0) {
                TabBar(model: model, space: space)
                if space.machine == Core.machine, machine.state != .running {
                    StartView(machine: machine)
                } else {
                    TerminalPager(space: space)
                        .overlay { if let opening = model.opening { OpeningView(opening: opening) } }
                        .overlay(alignment: .top) { OfflineNote(machine: model.activeMachine, isReconnecting: model.isReconnecting) }
                }
            }
            // The host of the terminal follows the keyboard itself.
            .ignoresSafeArea(.keyboard)
        } else if machine.hasFailed {
            StartView(machine: machine)
        } else {
            MachinesView(model: model, isSheet: false)
                .overlay { if let opening = model.opening { OpeningView(opening: opening) } }
        }
        #else
        if model.activeTab != nil, let space = model.activeSpace {
            VStack(spacing: 0) {
                TabBar(model: model, space: space)
                TerminalPager(space: space)
                    .overlay { if let opening = model.opening { OpeningView(opening: opening) } }
                    .overlay(alignment: .top) { OfflineNote(machine: model.activeMachine, isReconnecting: model.isReconnecting) }
            }
            // The host of the terminal follows the keyboard itself.
            .ignoresSafeArea(.keyboard)
        } else {
            MachinesView(model: model, isSheet: false)
                .overlay { if let opening = model.opening { OpeningView(opening: opening) } }
        }
        #endif
    }
}

/// The place of a new terminal until its machine gives it.
private struct OpeningView: View {
    let opening: AppModel.Opening

    var body: some View {
        VStack(spacing: 12) {
            ProgressView()
            Text("Opening a terminal on \(opening.name)…").font(.footnote.weight(.medium)).foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color(uiColor: .systemBackground))
        .contentShape(.rect)
        .accessibilityElement(children: .combine)
    }
}

/// For a path in a conversation.
private struct PathMenu: ViewModifier {
    let model: AppModel

    func body(content: Content) -> some View {
        content.confirmationDialog(model.path ?? "", isPresented: .init { model.path != nil } set: { if !$0 { model.path = nil } },
                                   titleVisibility: .visible, presenting: model.path) { path in
            Button("Copy Path") { UIPasteboard.general.string = path }
            Button("Add to the Message") { if let tab = model.activeTab { model.paste(path + " ", pane: tab.pane) } }
        }
    }
}

/// Connection state banner for remote machines: offline/refused pill with tap-to-retry, or a
/// compact spinner while connecting or recovering after returning from background.
private struct OfflineNote: View {
    let machine: Core.Machine?
    let isReconnecting: Bool
    @Environment(\.scenePhase) private var scenePhase

    private var showSpinner: Bool {
        guard let machine, !machine.isOwn, !machine.isUnreachable else { return false }
        return machine.link == PY_TTY_MACHINE_LINK_CONNECTING || isReconnecting
    }

    var body: some View {
        Group {
            if let machine, machine.isUnreachable {
                let refuses = machine.link == PY_TTY_MACHINE_LINK_REFUSED
                Button {
                    AppModel.shared.reconnect()
                } label: {
                    Label(
                        refuses ? "\(machine.name) refused the connection" : "\(machine.name) is offline",
                        systemImage: refuses ? "xmark.circle" : "wifi.slash"
                    )
                }
                .buttonStyle(.plain)
                .task(id: "\(machine.id)-\(scenePhase == .active)-\(Tailnet.shared.isRunning)") {
                    guard scenePhase == .active, Tailnet.shared.isRunning else { return }
                    let delays = [5, 15, 30]
                    var attempt = 0
                    while !Task.isCancelled {
                        let seconds = delays[min(attempt, delays.count - 1)]
                        attempt += 1
                        guard (try? await Task.sleep(for: .seconds(seconds))) != nil else { return }
                        guard !Task.isCancelled, scenePhase == .active, Tailnet.shared.isRunning else { return }
                        AppModel.shared.reconnect()
                    }
                }
                .font(.footnote.weight(.medium))
                .padding(.horizontal, 12)
                .padding(.vertical, 6)
                .background(.regularMaterial, in: .capsule)
                .padding(.top, 8)
            } else if let machine, showSpinner {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text(machine.link == PY_TTY_MACHINE_LINK_CONNECTING
                        ? "Connecting to \(machine.name)…"
                        : "Reconnecting to \(machine.name)…")
                }
                .font(.footnote.weight(.medium))
                .padding(.horizontal, 12)
                .padding(.vertical, 6)
                .background(.regularMaterial, in: .capsule)
                .padding(.top, 8)
            }
        }
        .animation(.easeInOut(duration: 0.2), value: machine?.link)
        .animation(.easeInOut(duration: 0.2), value: isReconnecting)
    }
}

#if PYTTY_VM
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
#endif

/// The machine and space on the screen, their tabs, and what makes a new one.
private struct TabBar: View {
    let model: AppModel
    let space: Core.Space
    @State private var frames: [UInt64: CGRect] = [:]
    @State private var renamingTab: Core.Tab?
    @State private var tabTitle = ""
    /// The tab with the open list of the tabs.
    @State private var listing: UInt64?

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
            if let isReading = model.isReading {
                Button { model.toggleReading() } label: {
                    Image(systemName: isReading ? "text.bubble.fill" : "text.bubble")
                        .foregroundStyle(isReading ? AnyShapeStyle(.tint) : AnyShapeStyle(.primary))
                        .frame(width: 36, height: 36)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(isReading ? "Show the Terminal" : "Show the Conversation")
            }
            Button { model.showsSearch = true } label: { Image(systemName: "magnifyingglass").frame(width: 36, height: 36) }
                .keyboardShortcut("p", modifiers: [.command, .shift])
                .accessibilityLabel("Search")
            NewMenu(model: model, machine: space.machine, space: space) {
                Image(systemName: "plus").frame(width: 40, height: 36)
            }
            #if PYTTY_VM
            if space.machine == Core.machine, !Ports.shared.open.isEmpty { PortsMenu() }
            #endif
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 4)
        // A bar does not grow without a limit, as those of iOS.
        .dynamicTypeSize(...DynamicTypeSize.xLarge)
        .alert("Rename Tab", isPresented: Binding { renamingTab != nil } set: { if !$0 { renamingTab = nil } }, presenting: renamingTab) { tab in
            TextField("Title (empty resets)", text: $tabTitle)
            Button("Rename") { model.rename(tab, to: tabTitle) }
            Button("Cancel", role: .cancel) {}
        }
    }

    private var tabs: some View {
        ScrollViewReader { reader in
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 4) {
                    ForEach(Array(space.tabs.enumerated()), id: \.element.id) { index, tab in
                        let isActive = index == PagerPosition.shared.nearest
                        // A tap on the tab that shows lists the tabs.
                        Button { tab.id == model.activeTab?.id ? listing = tab.id : model.select(tab, in: space) } label: {
                            HStack(spacing: 4) {
                                if tab.isFavorite { Image(systemName: "star.fill").imageScale(.small).accessibilityLabel("Favorite") }
                                // One weight: another width would move the highlight.
                                Text(tab.title.isEmpty ? "Terminal" : tab.title)
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                            }
                                .font(.subheadline.weight(.medium))
                                .frame(maxWidth: 160)
                                .padding(.horizontal, 12)
                                .frame(height: 32)
                                .contentShape(.rect)
                        }
                        .buttonStyle(.plain)
                        .foregroundStyle(isActive ? .primary : .secondary)
                        .accessibilityAddTraits(isActive ? .isSelected : [])
                        .accessibilityHint(isActive ? "Lists the tabs" : "")
                        .popover(isPresented: Binding { listing == tab.id } set: { if !$0 { listing = nil } }, arrowEdge: .top) {
                            TabList(model: model, space: space) { listing = nil }
                        }
                        .contextMenu {
                            TabMenu(model: model, tab: tab, space: space) {
                                tabTitle = $0.isSplit ? "" : $0.title
                                renamingTab = $0
                            }
                        }
                        .onGeometryChange(for: CGRect.self) { $0.frame(in: .named("tabs")) } action: { frames[tab.id] = $0 }
                        .id(tab.id)
                    }
                }
                .background(alignment: .topLeading) { TabHighlight(frames: space.tabs.map { frames[$0.id] ?? .zero }) }
                .coordinateSpace(.named("tabs"))
            }
            .onChange(of: nearestTab, initial: true) { _, id in withAnimation { reader.scrollTo(id) } }
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { _ in reader.scrollTo(nearestTab) }
            // At the start the tabs come one after the other: once more when they have their places.
            .task(id: nearestTab) {
                guard (try? await Task.sleep(for: .milliseconds(400))) != nil else { return }
                withAnimation { reader.scrollTo(nearestTab) }
            }
            // A new title can move the tab out of the bar.
            .onChange(of: nearestTab.flatMap { frames[$0] }) { withAnimation { reader.scrollTo(nearestTab) } }
        }
    }

    private var nearestTab: UInt64? {
        let nearest = PagerPosition.shared.nearest
        return space.tabs.indices.contains(nearest) ? space.tabs[nearest].id : nil
    }
}

/// The tabs of the space in the order of the tab bar, and a search of all tabs and commands above
/// them.
private struct TabList: View {
    let model: AppModel
    let space: Core.Space
    let dismiss: () -> Void
    @State private var height: CGFloat = 0
    @State private var query = ""
    @State private var items: [Core.PaletteItem] = []
    @FocusState private var hasField: Bool
    /// The field took the keyboard from the terminal.
    @State private var tookKeyboard = false

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                Image(systemName: "magnifyingglass").foregroundStyle(.secondary).frame(width: 22)
                TextField("Search All Tabs", text: $query)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .submitLabel(.go)
                    .focused($hasField)
                    .onChange(of: hasField) { if hasField { tookKeyboard = true } }
                    .onSubmit { if let first = items.first { choose(first) } }
                if !query.isEmpty {
                    Button("Clear", systemImage: "xmark.circle.fill") { query = "" }
                        .labelStyle(.iconOnly).foregroundStyle(.secondary)
                }
            }
            .buttonStyle(.plain)
            .padding(.horizontal, 16)
            .frame(height: 48)
            Divider()
            ScrollViewReader { reader in
                ScrollView {
                    Group { if isSearching { results } else { rows } }
                        .id(isSearching)
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 }
                }
                .scrollBounceBehavior(.basedOnSize)
                .onChange(of: height) { old, _ in if old == 0 { reader.scrollTo(model.activeTab?.id, anchor: .center) } }
                .onChange(of: query) { reader.scrollTo(isSearching, anchor: .top) }
            }
            // A scroll view has no height of its own. Above the keyboard there can be less room.
            // The results do not move the edge at each letter.
            .frame(idealHeight: isSearching ? 420 : min(max(height, 44), 420), maxHeight: isSearching ? 420 : min(max(height, 44), 420))
        }
        .frame(width: 320)
        .presentationBackground(Color(uiColor: .secondarySystemGroupedBackground))
        // A popover on a phone too, not a sheet.
        .presentationCompactAdaptation(.popover)
        .onDisappear { if tookKeyboard { model.setKeyboard(true) } }
        .onChange(of: query) { items = isSearching ? model.find(query) : [] }
        // Tabs open, close and get new titles meanwhile.
        .onChange(of: model.spaces) { if isSearching { items = model.find(query) } }
    }

    private var isSearching: Bool { !query.allSatisfy(\.isWhitespace) }

    private func choose(_ item: Core.PaletteItem) {
        model.run(item)
        dismiss()
    }

    private var results: some View {
        LazyVStack(alignment: .leading, spacing: 0) {
            if items.isEmpty {
                ContentUnavailableView.search(text: query)
            } else {
                SearchResults(model: model, items: items, rowHeight: 48, choose: choose)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 8)
            }
        }
    }

    private var rows: some View {
        VStack(spacing: 0) {
            ForEach(space.tabs) { tab in
                Button {
                    model.select(tab, in: space)
                    dismiss()
                } label: {
                    TabLabel(model: model, tab: tab, space: space)
                        .padding(.horizontal, 16)
                        .padding(.vertical, 8)
                        .frame(minHeight: 44)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(tab.id == model.activeTab?.id ? .isSelected : [])
                .id(tab.id)
                if tab.id != space.tabs.last?.id { Divider().padding(.leading, 50) }
            }
        }
        .padding(.bottom, 6)
    }
}

/// Moves with the finger between two tabs.
private struct TabHighlight: View {
    let frames: [CGRect]

    var body: some View {
        let at = max(0, min(PagerPosition.shared.page, Double(frames.count - 1)))
        if let from = frames.indices.contains(Int(at)) ? frames[Int(at)] : nil {
            let to = frames.indices.contains(Int(at) + 1) ? frames[Int(at) + 1] : from
            let part = at - at.rounded(.down)
            RoundedRectangle(cornerRadius: 8)
                .fill(Color(uiColor: .secondarySystemFill))
                .frame(width: from.width + (to.width - from.width) * part, height: from.height)
                .offset(x: from.minX + (to.minX - from.minX) * part, y: from.minY)
        }
    }
}

#if PYTTY_VM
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
#endif
