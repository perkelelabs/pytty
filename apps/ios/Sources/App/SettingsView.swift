import SwiftUI

struct SettingsView: View {
    @Environment(\.dismiss) private var dismiss
    @State private var memory = Preferences.memory
    @State private var cores = Preferences.cores
    @State private var jit = Preferences.jit
    @State private var background = Preferences.background
    @State private var asksReset = false
    @State private var resetResult: String?

    var body: some View {
        NavigationStack {
            Form {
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
                    Button("Reset System", role: .destructive) { asksReset = true }
                } footer: {
                    Text("Installs Linux again. Your home folder stays.")
                }
                Section {
                    NavigationLink("Licenses") {
                        ScrollView { Text(Self.licenses).font(.caption).padding().textSelection(.enabled) }
                            .navigationTitle("Licenses")
                    }
                }
            }
            .navigationTitle("Settings")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
            .onChange(of: memory) { _, value in Preferences.memory = value }
            .onChange(of: cores) { _, value in Preferences.cores = value }
            .onChange(of: jit) { _, value in Preferences.jit = value }
            .onChange(of: background) { _, value in
                Preferences.background = value
                KeepAlive.shared.update(value)
            }
            .confirmationDialog("Reset the system?", isPresented: $asksReset, titleVisibility: .visible) {
                Button("Reset", role: .destructive) {
                    do {
                        try VirtualMachine.resetSystem()
                        resetResult = "Close PyTTY in the app switcher and open it again."
                    } catch {
                        resetResult = error.localizedDescription
                    }
                }
            } message: {
                Text("Installed packages and changes outside the home folder are deleted.")
            }
            .alert("Reset System", isPresented: .constant(resetResult != nil), presenting: resetResult) { _ in
                Button("OK") { resetResult = nil }
            } message: { Text($0) }
        }
    }

    private static let licenses = Bundle.main.url(forResource: "licenses", withExtension: "md")
        .flatMap { try? String(contentsOf: $0, encoding: .utf8) } ?? ""
}
