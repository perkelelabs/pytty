import AuthenticationServices
import Network
import Observation
import PyTTYCore
import UIKit

/// The app as a device of the tailnet of the user (`tailnet/`), next to the one VPN of iOS.
@Observable
final class Tailnet: NSObject {
    static let shared = Tailnet()

    nonisolated struct Device: Decodable, Equatable, Identifiable {
        var name: String
        var full_name: String
        /// The stable id: it stays when the name changes.
        var id: String
        var address: String
        var online: Bool
        /// Of the same user, without tags.
        var mine: Bool
        var os: String

        /// In the list of devices that can connect (docs/cluster.md). Reads the file.
        var isAllowed: Bool { pytty_device_is_listed(full_name, id) }
        /// False when the list could not be saved.
        func allow(_ isAllowed: Bool) -> Bool { pytty_device_set_listed(full_name, id, isAllowed) }
    }

    nonisolated struct Status: Decodable, Equatable {
        var state = "NoState"
        var login_url = ""
        var error = ""
        var name = ""
        var address = ""
        var login = ""
        var devices: [Device] = []
    }

    private(set) var status = Status()
    /// The login page is asked for, or open.
    private(set) var isLoggingIn = false

    var isRunning: Bool { status.state == "Running" }

    @ObservationIgnored private var isStarted = false
    @ObservationIgnored private var network: Task<Void, Never>?
    @ObservationIgnored private var page: ASWebAuthenticationSession?

    /// The keys of the device. Only this app can read the folder, and a backup must not have it:
    /// two phones with one key are one device.
    private static let directory = URL.applicationSupportDirectory.appending(path: "Tailscale")

    /// Joins again when the user logged in before.
    func resume() {
        if FileManager.default.fileExists(atPath: Self.directory.path) { start() }
    }

    private func start() {
        guard !isStarted else { return }
        isStarted = true
        var directory = Self.directory
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? directory.setResourceValues(values)
        // A connection that ends while Go writes must not end the app.
        signal(SIGPIPE, SIG_IGN)
        var control = "", log = ""
        #if DEBUG
        control = ProcessInfo.processInfo.environment["PYTTY_TAILNET_SERVER"] ?? ""
        log = URL.cachesDirectory.appending(path: "tailnet.log").path
        #endif
        tailnet_start(directory.path, Preferences.deviceName, control, log, Self.changed)
        #if PYTTY_VM
        tailnet_listen(TerminalServer.port, pytty_device_allowed, TerminalServer.accept)
        #endif
        tailnet_listen(9091, pytty_device_allowed, Self.accept)
        network = Task { [weak self] in
            var old: NWPath?
            for await path in NWPathMonitor() {
                // A VPN is not what carries the packets of the tailnet.
                if path != old, path.status == .satisfied,
                   let interface = path.availableInterfaces.first(where: { $0.type != .other && $0.type != .loopback }) {
                    tailnet_network(interface.name)
                    if self?.isRunning == true { AppModel.shared.reconnect() }
                }
                old = path
            }
        }
    }

    /// Runs on a thread of Go.
    private nonisolated static let changed: @convention(c) () -> Void = {
        DispatchQueue.main.async { Tailnet.shared.refresh() }
    }

    /// Another pytty connects (docs/cluster.md). The library has checked its user. Runs on a thread of Go.
    private nonisolated static let accept: @convention(c) (Int32, UnsafePointer<CChar>?, UnsafePointer<CChar>?, UnsafePointer<CChar>?) -> Void = { fd, address, _, _ in
        // "ip:port", with brackets around an IPv6 address.
        let host = address.map { String(cString: $0) }?.split(separator: ":").dropLast().joined(separator: ":") ?? ""
        DispatchQueue.main.async { AppModel.shared.accept(fd, from: host.trimmingCharacters(in: ["[", "]"])) }
    }

    private func refresh() {
        guard let text = tailnet_status() else { return }
        defer { free(text) }
        guard let new = try? JSONDecoder().decode(Status.self, from: Data(bytes: text, count: strlen(text))) else { return }
        let joined = !isRunning && new.state == "Running"
        if new != status {
            status = new
            AppModel.shared.networkChanged(new)
        }
        if joined { AppModel.shared.reconnect() }
        if isRunning {
            isLoggingIn = false
            page?.cancel()
            page = nil
        } else if isLoggingIn, page == nil, let url = URL(string: status.login_url), url.scheme?.hasPrefix("http") == true {
            open(url)
        }
    }

    func login() {
        isLoggingIn = true
        start()
        if status.login_url.isEmpty { tailnet_login() }
        refresh()
    }

    /// The page has no address that leads back to the app: the new state closes it.
    private func open(_ url: URL) {
        let page = ASWebAuthenticationSession(url: url, callback: .customScheme("pytty")) { @Sendable _, _ in
            DispatchQueue.main.async {
                Tailnet.shared.page = nil
                Tailnet.shared.isLoggingIn = false
            }
        }
        page.presentationContextProvider = self
        self.page = page
        page.start()
    }

    func logout() { tailnet_logout() }

    func rename(_ name: String) {
        Preferences.deviceName = name
        if isStarted { tailnet_set_name(name) }
    }

    /// iOS ends the sockets of an app that sleeps, and after a minute the other side gave up.
    func wake(after sleep: TimeInterval) {
        guard isStarted else { return }
        tailnet_wake(sleep > 60 ? 1 : 0)
        AppModel.shared.reconnect()
    }

    /// For `URLSession`, which does not see the tailnet. Read it for each session.
    var proxy: ProxyConfiguration? {
        var password: UnsafeMutablePointer<CChar>?
        guard isRunning, let port = NWEndpoint.Port(rawValue: UInt16(tailnet_proxy(&password))), port != 0,
              let password else { return nil }
        defer { free(password) }
        let proxy = ProxyConfiguration(socksv5Proxy: .hostPort(host: "127.0.0.1", port: port))
        proxy.applyCredential(username: "pytty", password: String(cString: password))
        return proxy
    }
}

extension Tailnet: ASWebAuthenticationPresentationContextProviding {
    func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
        UIApplication.shared.connectedScenes.compactMap { ($0 as? UIWindowScene)?.keyWindow }.first ?? ASPresentationAnchor()
    }
}

#if DEBUG
extension Tailnet {
    /// `PYTTY_TAILNET_PROBE=host:port` of an echo server: measures the start, the memory and the
    /// speed, and writes them to `probe.log` in the caches directory.
    static func probe(_ address: String) {
        let file = URL.cachesDirectory.appending(path: "probe.log")
        FileManager.default.createFile(atPath: file.path, contents: nil)
        let begin = Date()
        let write: @Sendable (String) -> Void = { text in
            guard let handle = try? FileHandle(forWritingTo: file) else { return }
            _ = try? handle.seekToEnd()
            handle.write(Data("\(Int(Date().timeIntervalSince(begin) * 1000)) ms, \(footprint() >> 10) KiB: \(text)\n".utf8))
        }
        write("before")
        shared.start()
        write("start returned")
        Task {
            var last = ""
            while !shared.isRunning {
                let now = "\(shared.status.state) \(shared.status.login_url)"
                if now != last { write(now) }
                last = now
                try? await Task.sleep(for: .milliseconds(20))
            }
            write("running as \(shared.status.name) \(shared.status.address) \(shared.status.login), \(shared.status.devices)")
            Thread.detachNewThread {
                for size in [1, 1 << 10, 8 << 20, 8 << 20] { write(echo(size, address)) }
                Thread.sleep(forTimeInterval: 10)
                write("idle")
            }
        }
    }

    private nonisolated static func echo(_ size: Int, _ address: String) -> String {
        var reason: UnsafeMutablePointer<CChar>?
        let start = Date()
        let fd = tailnet_dial(address, 10_000, &reason)
        guard fd >= 0 else { return "dial: \(reason.map { String(cString: $0) } ?? "")" }
        let connected = Date()
        let sent = Data((0..<size).map { UInt8(truncatingIfNeeded: $0 &* 31 &+ $0 >> 8) })
        Thread.detachNewThread {
            sent.withUnsafeBytes { bytes in
                var done = 0
                while done < size {
                    let n = Darwin.write(fd, bytes.baseAddress! + done, size - done)
                    if n <= 0 { break }
                    done += n
                }
            }
        }
        var received = Data(capacity: size)
        var buffer = [UInt8](repeating: 0, count: 65536)
        while received.count < size {
            let n = read(fd, &buffer, buffer.count)
            if n <= 0 { break }
            received.append(contentsOf: buffer[0..<n])
        }
        close(fd)
        return "echo \(size) \(received == sent ? "same" : "DIFFERENT"), dial \(Int(connected.timeIntervalSince(start) * 1000)) ms, data \(Int(Date().timeIntervalSince(connected) * 1000)) ms"
    }

    private nonisolated static func footprint() -> UInt64 {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<natural_t>.size)
        _ = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
            }
        }
        return info.phys_footprint
    }
}
#endif
