import PyTTYCore
import SwiftUI

/// The machines with their spaces and tabs: a sheet over a terminal, or the whole screen when
/// there is none.
struct MachinesView: View {
    let model: AppModel
    let isSheet: Bool
    @Environment(\.dismiss) private var dismiss
    /// The spaces that show their tabs, besides the active one, or do not.
    @State private var toggled: Set<UInt64> = []
    @State private var renaming: Core.Space?
    @State private var name = ""
    @State private var renamingTab: Core.Tab?
    @State private var tabTitle = ""

    var body: some View {
        NavigationStack {
            ScrollViewReader { reader in
                List {
                    if !model.agentsList.isEmpty {
                        Section("Agents") { ForEach(model.agentsList) { row($0) } }
                    }
                    let favorites = model.spaces.flatMap { space in space.tabs.filter(\.isFavorite).map { Favorite(tab: $0, space: space) } }
                    if !favorites.isEmpty {
                        Section("Favorites") {
                            ForEach(favorites) { row($0.tab, in: $0.space, isFavorite: true) }
                        }
                    }
                    ForEach(model.machines) { machine in
                        Section {
                            let spaces = model.spaces.filter { $0.machine == machine.id }
                            let rows = spaces.flatMap { space in
                                [Row(space: space)] + (isOpen(space) ? model.sorted(space).map { Row(space: space, tab: $0) } : [])
                            }
                            // One list of rows, so that a tab can drop between any two of them. Also the
                            // spaces move: iOS drops nothing on a row that cannot.
                            ForEach(rows) { item in
                                if let tab = item.tab { row(tab, in: item.space) } else { row(item.space) }
                            }
                            .onMove { from, offset in
                                guard let item = from.first.map({ rows[$0] }) else { return }
                                if let tab = item.tab { return drop(tab, at: offset, of: rows) }
                                let index = rows[..<offset].count { $0.tab == nil && $0.id != item.id }
                                withAnimation { model.move(item.space, to: index) }
                            }
                            if spaces.isEmpty {
                                Button("New Terminal", systemImage: "plus") { go { model.newTab(on: machine.id) } }
                                    .disabled(machine.isUnreachable)
                                    .foregroundStyle(machine.isUnreachable ? AnyShapeStyle(.tertiary) : AnyShapeStyle(.tint))
                            }
                        } header: {
                            MachineHeader(model: model, machine: machine, dismiss: { if isSheet { dismiss() } })
                        }
                    }
                    if model.machines.contains(where: { !$0.isOwn }) {
                        Section { NavigationLink { UsbView() } label: { Label("USB Devices", systemImage: "cable.connector") } }
                    }
                    TailnetSection()
                    #if !PYTTY_VM
                    if model.machines.isEmpty, Tailnet.shared.isRunning {
                        Section {
                            ContentUnavailableView(
                                "No Computers Found",
                                systemImage: "desktopcomputer",
                                description: Text("PyTTY shows your computers on the same Tailscale network that have [cluster] enabled.")
                            )
                        }
                    }
                    #endif
                }
                .listSectionSpacing(.compact)
                .refreshable { model.reconnect() }
                .onAppear {
                    // A computer that got its pytty a moment ago would else wait for minutes.
                    model.reconnect()
                    // The agents and favorites are at the top.
                    guard model.agentsList.isEmpty,
                          !model.spaces.contains(where: { $0.tabs.contains(where: \.isFavorite) }) else { return }
                    reader.scrollTo(model.activeTab.map { Row.ID.tab($0.id) }, anchor: .center)
                }
            }
            .navigationTitle("Machines")
            .navigationBarTitleDisplayMode(isSheet ? .inline : .large)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button("Settings", systemImage: "gearshape") {
                        // One sheet at a time.
                        dismiss()
                        model.showsSettings = true
                    }
                }
                ToolbarItem(placement: .topBarTrailing) { SortMenu(model: model) }
                if isSheet {
                    ToolbarItem(placement: .topBarTrailing) {
                        Button("Search", systemImage: "magnifyingglass") {
                            dismiss()
                            model.showsSearch = true
                        }
                    }
                    ToolbarItem(placement: .confirmationAction) { Button("Done", systemImage: "checkmark") { dismiss() } }
                }
            }
        }
        .safeAreaInset(edge: .bottom) { MovingNote(model: model) }
        // The screen under a sheet cannot ask.
        .modifier(MoveQuestions(model: model, isActive: isSheet))
        // Larger, the symbols cover the names.
        .dynamicTypeSize(...DynamicTypeSize.accessibility1)
        .alert("Rename Space", isPresented: Binding { renaming != nil } set: { if !$0 { renaming = nil } }, presenting: renaming) { space in
            TextField("Name", text: $name)
            Button("Rename") { model.rename(space, to: name) }
            Button("Cancel", role: .cancel) {}
        }
        .alert("Rename Tab", isPresented: Binding { renamingTab != nil } set: { if !$0 { renamingTab = nil } }, presenting: renamingTab) { tab in
            TextField("Title (empty resets)", text: $tabTitle)
            Button("Rename") { model.rename(tab, to: tabTitle) }
            Button("Cancel", role: .cancel) {}
        }
    }

    private func isOpen(_ space: Core.Space) -> Bool { (space.id == model.activeSpace?.id) != toggled.contains(space.id) }

    /// Shows the terminal that `action` picks.
    private func go(_ action: () -> Void) {
        action()
        if isSheet { dismiss() }
    }

    private func row(_ agent: Core.Agent) -> some View {
        let space = model.spaces.first { $0.id == agent.space }
        let machine = model.machines.first { $0.id == space?.machine }
        let isActive = agent.pane == model.activeTab?.pane
        let place = [machine?.name, space?.name, agent.program].compactMap(\.self).joined(separator: " · ")
        return Button { go { model.select(agent) } } label: {
            HStack(spacing: 12) {
                ZStack {
                    if agent.state == .idle || agent.state == .none {
                        Image(systemName: "circle").font(.footnote).foregroundStyle(.tertiary).accessibilityLabel("Idle")
                    } else {
                        StateIcon(state: agent.state)
                    }
                }
                .frame(width: 22)
                VStack(alignment: .leading, spacing: 2) {
                    Text(agent.title ?? agent.heading).lineLimit(1).fontWeight(agent.state.needsUser ? .semibold : .regular)
                    Text(place).font(.footnote).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                }
                Spacer(minLength: 0)
                if isActive { Image(systemName: "checkmark").foregroundStyle(.tint).fontWeight(.semibold) }
            }
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isActive ? .isSelected : [])
    }

    /// A row of a machine: a space, or a tab of it.
    private struct Row: Identifiable {
        enum ID: Hashable { case space(UInt64), tab(UInt64) }
        let space: Core.Space
        var tab: Core.Tab?
        var id: ID { tab.map { .tab($0.id) } ?? .space(space.id) }
    }

    /// `offset`: the row that will be below the tab.
    private func drop(_ tab: Core.Tab, at offset: Int, of rows: [Row]) {
        guard let above = offset > 0 ? rows[min(offset, rows.count) - 1] : rows.first else { return }
        // Below the row of a closed space: into it.
        let last = isOpen(above.space) ? nil : above.space.tabs.last
        withAnimation { model.drop(tab, in: above.space, below: above.tab ?? last) }
    }

    private func row(_ space: Core.Space) -> some View {
        // It only shows or hides the tabs: a tap on a tab goes to a terminal.
        Button {
            withAnimation { _ = toggled.remove(space.id) ?? { toggled.insert(space.id); return nil }() }
        } label: {
            HStack(spacing: 12) {
                Image(systemName: "folder").foregroundStyle(.secondary).frame(width: 22)
                Text(space.name).lineLimit(1).fontWeight(.medium)
                StateIcon(state: space.state)
                Spacer(minLength: 0)
                Text(space.tabs.count, format: .number).foregroundStyle(.secondary).monospacedDigit()
                Image(systemName: "chevron.right").font(.footnote.weight(.semibold)).foregroundStyle(.secondary)
                    .rotationEffect(.degrees(isOpen(space) ? 90 : 0))
                    .frame(width: 32, height: 32)
            }
            .contentShape(.rect)
        }
        .accessibilityLabel("Space \(space.name), \(space.tabs.count) tabs")
        .accessibilityValue(isOpen(space) ? "Open" : "Closed")
        .buttonStyle(.plain)
        .contextMenu {
            NewItems(model: model, machine: space.machine, space: space, done: { if isSheet { dismiss() } })
            Divider()
            Button("Rename Space", systemImage: "pencil") {
                name = space.name
                renaming = space
            }
            Button("Move Space Up", systemImage: "arrow.up") { model.move(space, by: -1) }
                .disabled(!model.canMove(space, by: -1))
            Button("Move Space Down", systemImage: "arrow.down") { model.move(space, by: 1) }
                .disabled(!model.canMove(space, by: 1))
        }
    }

    /// The same tab is also in its space.
    private struct Favorite: Identifiable {
        let tab: Core.Tab
        let space: Core.Space
        var id: String { "favorite-\(tab.id)" }
    }

    /// `isFavorite`: among the favorites, with its machine and its space.
    private func row(_ tab: Core.Tab, in space: Core.Space, isFavorite: Bool = false) -> some View {
        let machine = model.machines.first { $0.id == space.machine }?.name ?? space.machine
        let place = isFavorite ? "\(machine) · \(space.name)" : nil
        return Button { go { model.select(tab, in: space) } } label: {
            TabLabel(model: model, tab: tab, space: space, place: place)
            .padding(.leading, isFavorite ? 0 : 24)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(tab.id == model.activeTab?.id ? .isSelected : [])
        .contextMenu {
            TabMenu(model: model, tab: tab, space: space) {
                tabTitle = $0.isSplit ? "" : $0.title
                renamingTab = $0
            }
        }
        // It asks nothing, so a long swipe alone must not close it.
        .swipeActions(allowsFullSwipe: false) { Button("Close", systemImage: "xmark", role: .destructive) { model.close(tab) }.tint(.red) }
        .swipeActions(edge: .leading) {
            Button(tab.isFavorite ? "Remove" : "Favorite", systemImage: tab.isFavorite ? "star.slash" : "star") {
                model.setFavorite(tab, !tab.isFavorite)
            }
            .tint(.yellow)
        }
    }
}

/// A tab in a list, with the state of its agent.
struct TabLabel: View {
    let model: AppModel
    let tab: Core.Tab
    let space: Core.Space
    /// The machine and the space, for a favorite.
    var place: String?

    var body: some View {
        let isActive = tab.id == model.activeTab?.id
        HStack(spacing: 12) {
            if let agent = model.agents[tab.id] {
                AgentIcon(state: agent.state).frame(width: 22)
                AgentText(tab: tab, number: (space.order.firstIndex(of: tab.tab) ?? 0) + 1, agent: agent, space: place)
            } else {
                Image(systemName: "terminal").foregroundStyle(isActive ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary)).frame(width: 22)
                VStack(alignment: .leading, spacing: 2) {
                    Text(tab.title.isEmpty ? "Terminal" : tab.title).lineLimit(1).truncationMode(.middle)
                    if let place { Text(place).font(.footnote).foregroundStyle(.secondary).lineLimit(1) }
                }
            }
            Spacer(minLength: 0)
            if tab.isFavorite, place == nil {
                Image(systemName: "star.fill").font(.footnote).foregroundStyle(.yellow).accessibilityLabel("Favorite")
            }
            if isActive { Image(systemName: "checkmark").foregroundStyle(.tint).fontWeight(.semibold) }
        }
    }
}

/// What the agent works on, and below it the tab and the program, as in the sidebar of a computer.
private struct AgentText: View {
    let tab: Core.Tab
    let number: Int
    let agent: Core.Agent
    /// The machine and the space, for a favorite.
    var space: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title).lineLimit(2).fontWeight(agent.needsUser ? .semibold : .regular)
            Text("\(space ?? place) · \(agent.program)").font(.footnote).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel([title, agent.stateText, agent.program].compactMap(\.self).joined(separator: ", "))
    }

    private var title: String { agent.title ?? (tab.title.isEmpty ? "Terminal" : tab.title) }

    /// The number, with the directory when the title of the tab has it before that of the agent.
    private var place: String {
        guard let title = agent.title, tab.title.hasSuffix(": \(title)") else { return "\(number)" }
        return "\(number) \(tab.title.dropLast(title.count + 2))"
    }
}

private struct SortMenu: View {
    @Bindable var model: AppModel

    var body: some View {
        Menu("Order of Tabs", systemImage: "arrow.up.arrow.down") {
            Picker("Order of Tabs", selection: $model.sortsByPriority) {
                Label("Priority", systemImage: "exclamationmark.bubble").tag(true)
                Label("Tab Order", systemImage: "list.number").tag(false)
            }
        }
    }
}

/// A tab is on its way to another machine.
struct MovingNote: View {
    let model: AppModel

    var body: some View {
        if let moving = model.moving {
            HStack(spacing: 10) {
                ProgressView()
                Text("Moving “\(moving.title)” to \(moving.machine)").font(.footnote).lineLimit(1).truncationMode(.middle)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 10)
            .background(.regularMaterial, in: .capsule)
            .padding(8)
        }
    }
}

/// Asks before a move that ends a program, and says why a tab did not move.
struct MoveQuestions: ViewModifier {
    @Bindable var model: AppModel
    let isActive: Bool

    func body(content: Content) -> some View {
        content
            .alert("Move to \(model.asksMove?.machine.name ?? "")?",
                   isPresented: Binding { isActive && model.asksMove != nil } set: { if !$0 { model.asksMove = nil } },
                   presenting: model.asksMove) { move in
                Button("Move") { model.move(move) }
                Button("Cancel", role: .cancel) {}
            } message: { Text($0.question) }
            .alert("PyTTY", isPresented: Binding { isActive && model.problem != nil } set: { if !$0 { model.problem = nil } },
                   presenting: model.problem) { _ in
                Button("OK") { model.problem = nil }
            } message: { Text($0) }
    }
}

private struct MachineHeader: View {
    let model: AppModel
    let machine: Core.Machine
    let dismiss: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            Button {
                model.select(machine)
                dismiss()
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: machine.isOwn ? "iphone" : "desktopcomputer")
                    Text(machine.name).lineLimit(1)
                    StateIcon(state: machine.state)
                    if let note { Text(note).font(.subheadline).fontWeight(.regular).foregroundStyle(.secondary) }
                }
                .contentShape(.rect)
            }
            .disabled(machine.isUnreachable)
            Spacer()
            NewMenu(model: model, machine: machine.id, space: nil, done: dismiss) {
                Image(systemName: "plus").frame(width: 36, height: 32).contentShape(.rect)
            }
            .disabled(machine.isUnreachable)
        }
        .buttonStyle(.plain)
        .font(.headline)
        .foregroundStyle(machine.isUnreachable ? .tertiary : .primary)
        .textCase(nil)
    }

    private var note: String? {
        #if PYTTY_VM
        if machine.isOwn { return VirtualMachine.shared.state == .running ? nil : "Off" }
        #endif
        return switch machine.link {
        case PY_TTY_MACHINE_LINK_OFFLINE: "Offline"
        case PY_TTY_MACHINE_LINK_REFUSED: "Refused"
        case PY_TTY_MACHINE_LINK_CONNECTING: "Connecting…"
        default: nil
        }
    }
}

extension Core.Machine {
    /// The Linux in the app starts when it is needed.
    var isUnreachable: Bool { !isOwn && [PY_TTY_MACHINE_LINK_OFFLINE, PY_TTY_MACHINE_LINK_REFUSED].contains(link) }
}

/// What the programs need, as a symbol next to a name.
struct StateIcon: View {
    let state: Core.ProgramState

    var body: some View {
        switch state {
        case .blocked: icon("exclamationmark.bubble.fill", .orange, "Needs you")
        case .error: icon("exclamationmark.triangle.fill", .red, "Error")
        case .done: icon("checkmark.circle.fill", .green, "Done")
        case .working: icon("circle.dotted", .blue, "Working")
        case .idle, .none: EmptyView()
        }
    }

    private func icon(_ name: String, _ color: Color, _ label: String) -> some View {
        Image(systemName: name).font(.footnote).foregroundStyle(color).accessibilityLabel(label)
    }
}

/// The state of an agent at the start of its row. Also idle and unknown have a symbol there.
struct AgentIcon: View {
    let state: Core.ProgramState

    var body: some View {
        switch state {
        case .idle: Image(systemName: "circle").font(.footnote).foregroundStyle(.secondary)
        case .none: Image(systemName: "circle.fill").font(.system(size: 5)).foregroundStyle(.secondary)
        default: StateIcon(state: state)
        }
    }
}

/// A plus: a tap opens a terminal, a menu has the rest.
struct NewMenu<Label: View>: View {
    let model: AppModel
    let machine: String
    let space: Core.Space?
    var done: () -> Void = {}
    @ViewBuilder let label: () -> Label

    var body: some View {
        Menu { NewItems(model: model, machine: machine, space: space, done: done) } label: { label() }
            .accessibilityLabel("New")
    }
}

private struct NewItems: View {
    let model: AppModel
    let machine: String
    let space: Core.Space?
    let done: () -> Void

    var body: some View {
        Button("New Tab", systemImage: "terminal") { model.newTab(on: machine, in: space); done() }
        Button("New Agent", systemImage: "sparkles") { model.newTab(on: machine, in: space, agent: true); done() }
        Button("New Space", systemImage: "folder.badge.plus") { model.newSpace(on: machine); done() }
    }
}

/// Actions for a tab in the tab bar or machines list context menu.
struct TabMenu: View {
    let model: AppModel
    let tab: Core.Tab
    let space: Core.Space
    let onRename: (Core.Tab) -> Void

    var body: some View {
        let index = space.order.firstIndex(of: tab.tab)
        let count = space.order.count
        let otherSpaces = model.spaces.filter {
            $0.machine == space.machine && $0.id != space.id && model.canMove(tab, to: $0)
        }
        Button(tab.isFavorite ? "Remove from Favorites" : "Add to Favorites", systemImage: tab.isFavorite ? "star.slash" : "star") {
            model.setFavorite(tab, !tab.isFavorite)
        }
        Button("Rename Tab", systemImage: "pencil") { onRename(tab) }
        if let index, count > 1 {
            Section {
                Button("Move Tab Left", systemImage: "arrow.left") { model.move(tab, to: index - 1) }
                    .disabled(index == 0)
                Button("Move Tab Right", systemImage: "arrow.right") { model.move(tab, to: index + 1) }
                    .disabled(index >= count - 1)
                Button("Move Tab to First", systemImage: "arrow.left.to.line") { model.move(tab, to: 0) }
                    .disabled(index == 0)
                Button("Move Tab to Last", systemImage: "arrow.right.to.line") { model.move(tab, to: count - 1) }
                    .disabled(index >= count - 1)
            }
        }
        if !otherSpaces.isEmpty {
            Menu("Move to Space", systemImage: "folder") {
                ForEach(otherSpaces) { target in
                    Button(target.name) { model.move(tab, to: target) }
                }
            }
        }
        let machines = model.machines.filter { $0.id != space.machine && !$0.isOwn && !$0.isUnreachable }
        if !machines.isEmpty {
            Menu("Move to Machine", systemImage: "desktopcomputer") {
                ForEach(machines) { machine in
                    Section(machine.name) { MoveTargets(model: model, tab: tab, space: space, machine: machine) }
                }
            }
        }
        Divider()
        Button(tab.isSplit ? "Close Pane" : "Close Tab", systemImage: "xmark", role: .destructive) { model.close(tab) }
    }
}

/// The spaces of another machine where a tab can go, or the reason why it cannot.
private struct MoveTargets: View {
    let model: AppModel
    let tab: Core.Tab
    let space: Core.Space
    let machine: Core.Machine

    var body: some View {
        if let problem = model.moveProblem(tab, to: machine) {
            Button(problem) {}.disabled(true)
        } else {
            let there = model.spaces.filter { $0.machine == machine.id }
            ForEach(there) { target in
                Button(target.name) { model.move(tab, to: machine, space: target) }
            }
            if let name = space.customName {
                if !there.contains(where: { $0.customName == name }) {
                    Button("New Space “\(name)”", systemImage: "folder.badge.plus") { model.move(tab, to: machine, space: nil) }
                }
            } else if there.isEmpty {
                Button("New Space", systemImage: "folder.badge.plus") { model.move(tab, to: machine, space: nil) }
            }
        }
    }
}

/// How to see the other computers, until the phone is in the tailnet.
private struct TailnetSection: View {
    private let tailnet = Tailnet.shared

    var body: some View {
        if !tailnet.isRunning {
            Section {
                TailnetLogin()
            } footer: {
                Text("Shows the terminals of your other computers. PyTTY joins your tailnet by itself, next to any VPN.")
            }
        }
    }
}

struct TailnetLogin: View {
    private let tailnet = Tailnet.shared

    var body: some View {
        if tailnet.isLoggingIn || tailnet.status.state == "Starting" {
            HStack(spacing: 12) {
                ProgressView()
                Text("Connecting to Tailscale").foregroundStyle(.secondary)
            }
        } else if tailnet.status.state == "NeedsMachineAuth" {
            Label("An admin of the tailnet must approve this phone", systemImage: "hourglass")
        } else {
            Button("Log In to Tailscale", systemImage: "network") { tailnet.login() }
        }
        if !tailnet.status.error.isEmpty {
            Text(tailnet.status.error).font(.footnote).foregroundStyle(.red).textSelection(.enabled)
        }
    }
}
