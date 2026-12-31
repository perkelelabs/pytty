import Speech
import SwiftUI

struct SettingsView: View {
    @Environment(\.dismiss) private var dismiss
    #if PYTTY_VM
    @State private var memory = Preferences.memory
    @State private var cores = Preferences.cores
    @State private var jit = Preferences.jit
    @State private var background = Preferences.background
    #endif
    @State private var agent = Preferences.agent
    @State private var closesKeyboard = Preferences.closesKeyboard
    @State private var notifyAgentFinished = Preferences.notifyAgentFinished
    @State private var talkLanguage = Preferences.talkLanguage
    @State private var talkLanguages: [String] = []
    @State private var deviceName = Preferences.deviceName
    @State private var asksLogout = false
    private let tailnet = Tailnet.shared
    @Bindable private var model = AppModel.shared

    var body: some View {
        NavigationStack(path: $model.settingsPath) {
            Form {
                tailscale
                Section {
                    LabeledContent("New Agent Runs") {
                        TextField("claude", text: $agent)
                            .multilineTextAlignment(.trailing)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                    }
                }
                Section {
                    Toggle("Show Agents Above Machines", isOn: $model.showsAgents)
                } footer: {
                    Text("One list of the agents of all machines, in the order that you chose for the tabs.")
                }
                Section {
                    Toggle("Close Keyboard After Return", isOn: $closesKeyboard)
                } footer: {
                    Text("Tap the terminal to open it again.")
                }
                Section {
                    Picker("Spoken Language", selection: $talkLanguage) {
                        ForEach(talkLanguages, id: \.self) { Text(Self.name(ofLanguage: $0)).tag($0) }
                    }
                } footer: {
                    Text("For Talk in the conversation of an agent. Your voice stays on this device. iOS has better voices in Settings > Accessibility > Read & Speak.")
                }
                Section {
                    Toggle("Notify When Agent Finishes", isOn: $notifyAgentFinished)
                } footer: {
                    Text("Sends a notification when an agent finishes in another tab.")
                }
                #if PYTTY_VM
                Section {
                    Toggle("Run in the Background", isOn: $background)
                } footer: {
                    Text("Agents go on when the phone is locked. It uses more battery.")
                }
                Section {
                    Toggle("Use StikDebug", isOn: $jit)
                    Picker("Memory", selection: $memory) {
                        ForEach([1024, 2048, 3072, 4096, 6144], id: \.self) { Text("\($0 / 1024) GB").tag($0) }
                    }
                    Stepper("Processors: \(cores)", value: $cores, in: 1...max(1, ProcessInfo.processInfo.activeProcessorCount))
                    if let engine = VirtualMachine.shared.engine { LabeledContent("Runs Now", value: engine.rawValue) }
                } header: {
                    Text("Linux")
                } footer: {
                    Text("Changes take effect the next time PyTTY starts. StikDebug gives the app the right to compile code, which makes Linux many times faster.")
                }
                Section {
                    NavigationLink("System") {
                        SystemImageView().navigationTitle("System").navigationBarTitleDisplayMode(.inline)
                    }
                }
                #endif
                Section {
                    NavigationLink("Licenses") {
                        ScrollView { Text(Self.licenses).font(.caption).padding().textSelection(.enabled) }
                            .navigationTitle("Licenses")
                    }
                }
            }
            .navigationTitle("Settings")
            .navigationDestination(for: AppModel.SettingsPage.self) { _ in DevicesView() }
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
            .onChange(of: agent) { _, value in Preferences.agent = value.isEmpty ? "claude" : value }
            .onChange(of: talkLanguage) { _, value in Preferences.talkLanguage = value }
            .task {
                let all = await DictationTranscriber.supportedLocales.map { $0.identifier(.bcp47) }
                let now = await DictationTranscriber.supportedLocale(equivalentTo: Locale(identifier: talkLanguage))
                talkLanguages = Array(Set(all)).sorted { Self.name(ofLanguage: $0) < Self.name(ofLanguage: $1) }
                if let now { talkLanguage = now.identifier(.bcp47) }
            }
            .onChange(of: closesKeyboard) { _, value in Preferences.closesKeyboard = value }
            .onChange(of: notifyAgentFinished) { _, value in
                Preferences.notifyAgentFinished = value
                AppModel.shared.setNotifyAgentFinished(value)
            }
            #if PYTTY_VM
            .onChange(of: memory) { _, value in Preferences.memory = value }
            .onChange(of: cores) { _, value in Preferences.cores = value }
            .onChange(of: jit) { _, value in Preferences.jit = value }
            .onChange(of: background) { _, value in
                Preferences.background = value
                KeepAlive.shared.updateForLinux()
            }
            #endif
        }
    }

    private static func name(ofLanguage id: String) -> String { Locale.current.localizedString(forIdentifier: id) ?? id }

    private var tailscale: some View {
        Section {
            LabeledContent("Name") {
                TextField("iphone", text: $deviceName)
                    .multilineTextAlignment(.trailing)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .onSubmit(rename)
            }
            if tailnet.isRunning {
                LabeledContent("Account", value: tailnet.status.login)
                LabeledContent("Address", value: tailnet.status.address)
                #if PYTTY_VM
                NavigationLink("Devices That Can Connect", value: AppModel.SettingsPage.devices)
                #endif
                Button("Log Out", role: .destructive) { asksLogout = true }
                    .confirmationDialog("Log out of Tailscale?", isPresented: $asksLogout, titleVisibility: .visible) {
                        Button("Log Out", role: .destructive) { tailnet.logout() }
                    } message: {
                        Text("Your other computers do not show here until you log in again.")
                    }
            } else {
                TailnetLogin()
            }
        } header: {
            Text("Tailscale")
        } footer: {
            Text("The name of this phone on your other computers.")
        }
        .onDisappear(perform: rename)
    }

    /// Letters, digits and hyphens, as in each name of a tailnet.
    private func rename() {
        let name = deviceName.lowercased().map { $0.isASCII && ($0.isLetter || $0.isNumber) ? $0 : "-" }
        let new = String(name).trimmingCharacters(in: ["-"])
        deviceName = new.isEmpty ? Preferences.deviceName : new
        guard deviceName != Preferences.deviceName else { return }
        tailnet.rename(deviceName)
        AppModel.shared.deviceNameChanged()
    }

    private static let licenses = Bundle.main.url(forResource: "licenses", withExtension: "md")
        .flatMap { try? String(contentsOf: $0, encoding: .utf8) } ?? ""
}
