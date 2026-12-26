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
                    if !model.agents.isEmpty {
                        Section("Agents") { ForEach(model.agents) { row($0) } }
                    }
                    ForEach(model.machines) { machine in
                        Section {
                            let spaces = model.spaces.filter { $0.machine == machine.id }
                            ForEach(spaces) { space in
                                row(space)
                                if isOpen(space) {
                                    ForEach(space.tabs) { row($0, in: space) }
                                }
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
                // The agents are at the top.
                .onAppear { if model.agents.isEmpty { reader.scrollTo(model.activeTab?.id, anchor: .center) } }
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
        let place = [machine?.name, space?.name, agent.name].compactMap(\.self).joined(separator: " · ")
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
                    Text(agent.title).lineLimit(1).fontWeight(agent.state.needsUser ? .semibold : .regular)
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

    private func row(_ space: Core.Space) -> some View {
        HStack(spacing: 12) {
            Button { go { model.select(space) } } label: {
                HStack(spacing: 12) {
                    Image(systemName: "folder").foregroundStyle(.secondary).frame(width: 22)
                    Text(space.name).lineLimit(1).fontWeight(.medium)
                    StateIcon(state: space.state)
                    Spacer(minLength: 0)
                    Text(space.tabs.count, format: .number).foregroundStyle(.secondary).monospacedDigit()
                }
                .contentShape(.rect)
            }
            .accessibilityLabel("Space \(space.name), \(space.tabs.count) tabs")
            Button {
                withAnimation { _ = toggled.remove(space.id) ?? { toggled.insert(space.id); return nil }() }
            } label: {
                Image(systemName: "chevron.right").font(.footnote.weight(.semibold)).foregroundStyle(.secondary)
                    .rotationEffect(.degrees(isOpen(space) ? 90 : 0))
                    .frame(width: 32, height: 32)
                    .contentShape(.rect)
            }
            .accessibilityLabel(isOpen(space) ? "Hide Tabs" : "Show Tabs")
        }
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

    private func row(_ tab: Core.Tab, in space: Core.Space) -> some View {
        let isActive = tab.id == model.activeTab?.id
        return Button { go { model.select(tab, in: space) } } label: {
            HStack(spacing: 12) {
                Image(systemName: "terminal").foregroundStyle(isActive ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary)).frame(width: 22)
                Text(tab.title.isEmpty ? "Terminal" : tab.title).lineLimit(1).truncationMode(.middle)
                Spacer(minLength: 0)
                if isActive { Image(systemName: "checkmark").foregroundStyle(.tint).fontWeight(.semibold) }
            }
            .padding(.leading, 24)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isActive ? .isSelected : [])
        .contextMenu {
            TabMenu(model: model, tab: tab, space: space) {
                tabTitle = $0.title
                renamingTab = $0
            }
        }
        // It asks nothing, so a long swipe alone must not close it.
        .swipeActions(allowsFullSwipe: false) { Button("Close", systemImage: "xmark", role: .destructive) { model.close(tab) }.tint(.red) }
        .id(tab.id)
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
private struct StateIcon: View {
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
        let index = space.tabs.firstIndex { $0.id == tab.id }
        let count = space.tabs.count
        let otherSpaces = model.spaces.filter {
            $0.machine == space.machine && $0.id != space.id && model.canMove(tab, to: $0)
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
        Divider()
        Button("Close Tab", systemImage: "xmark", role: .destructive) { model.close(tab) }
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
