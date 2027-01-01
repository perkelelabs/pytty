import PyTTYCore
import SwiftUI

/// The USB devices that ubik brings from one machine to another (docs/usb.md).
@Observable
final class UsbDevices {
    nonisolated struct Device: Decodable, Identifiable, Equatable {
        var name: String
        var what: String
        /// Where it is plugged in, when that computer answers.
        var home: String?
        /// The machine that uses it; nil at home.
        var at: String?
        var who: String?
        var path: String?
        var plugged: Bool
        var ready: Bool
        var id: String { name }
        var homeName: String { home ?? "Its own computer" }
    }

    private nonisolated struct Answer: Decodable {
        var devices: [Device]
        var machines: [String]
        var problem: String?
    }

    static let shared = UsbDevices()
    private(set) var devices: [Device] = []
    private(set) var machines: [String] = []
    private(set) var isAsking = false
    private(set) var hasAnswer = false
    /// The device on its way, and the machine where it goes; nil is home.
    private(set) var moving: (name: String, to: String?)?
    var problem: String?

    func look() { ask(nil, to: nil) }

    func move(_ device: Device, to machine: String?) {
        guard !isAsking || moving == nil else { return }
        moving = (device.name, machine)
        ask(device.name, to: machine)
    }

    private func ask(_ device: String?, to machine: String?) {
        guard let core = Core.shared, device != nil || !isAsking else { return }
        isAsking = true
        pytty_app_usb_devices(core.handle, device, machine, device == nil ? Self.looked : Self.moved, nil)
    }

    /// Any thread.
    private nonisolated static let looked: PyTTYUsbCallback = { _, text in answer(text, ofMove: false) }
    private nonisolated static let moved: PyTTYUsbCallback = { _, text in answer(text, ofMove: true) }

    private nonisolated static func answer(_ text: UnsafePointer<CChar>?, ofMove: Bool) {
        let new = text.flatMap { try? JSONDecoder().decode(Answer.self, from: Data(String(cString: $0).utf8)) }
        DispatchQueue.main.async { shared.show(new, ofMove: ofMove) }
    }

    private func show(_ new: Answer?, ofMove: Bool) {
        // It is older than the move that runs.
        if moving != nil, !ofMove { return }
        isAsking = false
        hasAnswer = true
        moving = nil
        guard let new else { return }
        (devices, machines, problem) = (new.devices, new.machines, new.problem)
    }
}

struct UsbView: View {
    @Bindable private var usb = UsbDevices.shared
    @State private var asks: (device: UsbDevices.Device, to: String?)?

    var body: some View {
        List {
            Section {
                ForEach(usb.devices) { row($0) }
            } footer: {
                if !usb.devices.isEmpty { Text("A device is on one machine at a time. Programs there use it as if it were plugged in.") }
            }
        }
        .overlay {
            if usb.devices.isEmpty {
                if usb.hasAnswer {
                    ContentUnavailableView("No USB Devices", systemImage: "cable.connector",
                                           description: Text("The devices show when ubik runs on one of your machines."))
                } else {
                    ProgressView()
                }
            }
        }
        .navigationTitle("USB Devices")
        .navigationBarTitleDisplayMode(.inline)
        .onAppear { usb.look() }
        .refreshable { usb.look() }
        .confirmationDialog("Move the device?", isPresented: Binding { asks != nil } set: { if !$0 { asks = nil } }, titleVisibility: .visible) {
            Button("Move", role: .destructive) { if let asks { usb.move(asks.device, to: asks.to) } }
        } message: {
            if let asks { Text("\(asks.device.name) is in use on \(asks.device.at ?? ""): \(asks.device.who ?? "")") }
        }
        .alert("USB Devices", isPresented: Binding { usb.problem != nil } set: { if !$0 { usb.problem = nil } }, presenting: usb.problem) { _ in
            Button("OK") {}
        } message: { Text($0) }
    }

    private func row(_ device: UsbDevices.Device) -> some View {
        let isMoving = usb.moving?.name == device.name
        // Where the user wants it, at once.
        let place = isMoving ? usb.moving?.to : device.at
        return HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(device.name).lineLimit(1).truncationMode(.middle)
                if !device.what.isEmpty { Text(device.what).font(.footnote).foregroundStyle(.secondary).lineLimit(1) }
                if let who = device.who { Text(who).font(.footnote).foregroundStyle(.secondary).lineLimit(1).truncationMode(.head) }
            }
            Spacer(minLength: 0)
            if isMoving { ProgressView() }
            if device.ready {
                Menu {
                    choice(device, nil, now: place)
                    ForEach(usb.machines, id: \.self) { choice(device, $0, now: place) }
                } label: {
                    HStack(spacing: 4) {
                        Text(place ?? device.homeName).lineLimit(1)
                        Image(systemName: "chevron.up.chevron.down").imageScale(.small)
                    }
                }
                .disabled(usb.moving != nil)
                .accessibilityLabel("Machine of \(device.name)")
                .accessibilityValue(place ?? device.homeName)
            } else {
                Text(device.plugged ? "Not connected" : "Not available").font(.footnote).foregroundStyle(.secondary)
            }
        }
    }

    private func choice(_ device: UsbDevices.Device, _ machine: String?, now: String?) -> some View {
        Button {
            guard machine != now else { return }
            if device.who != nil { asks = (device, machine) } else { usb.move(device, to: machine) }
        } label: {
            if machine == now { Label(machine ?? device.homeName, systemImage: "checkmark") } else { Text(machine ?? device.homeName) }
        }
    }
}
