import PyTTYCore
import SwiftUI

/// The devices of the user that can use the terminals of the phone.
struct DevicesView: View {
    private let tailnet = Tailnet.shared
    @State private var listed: Set<String> = []
    @State private var hasFailed = false

    private var devices: [Tailnet.Device] {
        tailnet.status.devices.filter(\.mine).sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
    }

    var body: some View {
        Form {
            Section {
                ForEach(devices) { device in
                    Toggle(isOn: binding(device)) {
                        Text(device.name)
                        Text(device.online ? device.address : "Offline")
                    }
                }
            } footer: {
                Text("A device that is on can use the terminals of this phone, also a program on it. Your tabs are shared with all your devices.")
            }
        }
        .overlay {
            if devices.isEmpty { ContentUnavailableView("No Other Devices", systemImage: "desktopcomputer") }
        }
        .navigationTitle("Devices That Can Connect")
        .navigationBarTitleDisplayMode(.inline)
        .onAppear(perform: read)
        .alert("The list could not be saved", isPresented: $hasFailed) {}
    }

    private func read() {
        listed = Set(devices.filter { pytty_device_is_listed($0.full_name, $0.id) }.map(\.id))
    }

    private func binding(_ device: Tailnet.Device) -> Binding<Bool> {
        Binding {
            listed.contains(device.id)
        } set: { isOn in
            hasFailed = !pytty_device_set_listed(device.full_name, device.id, isOn)
            read()
        }
    }
}
