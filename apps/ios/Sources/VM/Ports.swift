import Foundation
import Observation

/// The TCP ports that programs in the Linux listen on, open on the localhost of the phone too:
/// Safari reaches a development server at `http://localhost:3000`. The guest tells the ports
/// (`guest/ports`), and QEMU opens and closes them.
@Observable
final class Ports {
    static let shared = Ports()

    /// Both from the home directory of the app, as `VirtualMachine.socket`.
    nonisolated static let list = "tmp/ports.sock", monitor = "tmp/monitor.sock"

    private(set) var open: [Int] = []
    @ObservationIgnored private let forwarder = Forwarder()

    func start() {
        let forwarder = forwarder
        Thread.detachNewThread { forwarder.run { ports in DispatchQueue.main.async { Ports.shared.open = ports } } }
    }

    /// Asks the Linux to shut down. False when it does not listen.
    func powerOff() -> Bool { forwarder.send("poweroff") }

    /// iOS closes the listening sockets of an app that it stopped in the background.
    func reopen() { forwarder.reopen() }
}

/// Blocks on its sockets, so it has a thread of its own.
private nonisolated final class Forwarder: @unchecked Sendable {
    private let lock = NSLock()
    /// Guarded by `lock`: open all ports again.
    private var stale = false
    private var guest: LineSocket?

    func send(_ line: String) -> Bool { lock.withLock { guest?.write(line) ?? false } }

    func reopen() { lock.withLock { stale = true } }

    func run(changed: @escaping @Sendable ([Int]) -> Void) {
        var open: Set<Int> = []
        while true {
            if let list = LineSocket(Ports.list), let monitor = LineSocket(Ports.monitor), monitor.startsCommands() {
                lock.withLock { guest = list }
                while let line = list.read() {
                    let wanted = Set(line.split(separator: " ").compactMap { Int($0) })
                    let again = lock.withLock { () -> Bool in
                        defer { stale = false }
                        return stale
                    }
                    let before = open
                    for port in again ? open : open.subtracting(wanted) {
                        _ = monitor.command("hostfwd_remove net tcp:127.0.0.1:\(port)")
                        open.remove(port)
                    }
                    // A port that another app has stays closed; the next message tries again.
                    for port in wanted.subtracting(open)
                    where monitor.command("hostfwd_add net tcp:127.0.0.1:\(port)-:\(port)") == "" {
                        open.insert(port)
                    }
                    if open != before { changed(open.sorted()) }
                }
                // Linux has shut down.
                lock.withLock { guest = nil }
                for port in open { _ = monitor.command("hostfwd_remove net tcp:127.0.0.1:\(port)") }
                open = []
                changed([])
            }
            Thread.sleep(forTimeInterval: 0.5)
        }
    }
}

/// A Unix socket with one message a line.
nonisolated final class LineSocket {
    private let file: UnsafeMutablePointer<FILE>
    /// Not by `fileno`: it waits while another thread reads.
    private let fd: Int32

    init?(_ path: String) {
        guard let fd = Self.connect(path) else { return nil }
        guard let file = fdopen(fd, "r+") else {
            close(fd)
            return nil
        }
        self.file = file
        self.fd = fd
    }

    /// A connection to the socket of a chardev of QEMU.
    static func connect(_ path: String) -> Int32? {
        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { return nil }
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: path.utf8.prefix($0.count - 1)) }
        let connected = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) == 0
            }
        }
        var on: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &on, socklen_t(MemoryLayout<Int32>.size))
        guard connected else {
            close(fd)
            return nil
        }
        return fd
    }

    deinit { fclose(file) }

    func read() -> String? {
        var length = 0
        guard let line = fgetln(file, &length) else { return nil }
        return String(decoding: UnsafeRawBufferPointer(start: line, count: length), as: UTF8.self)
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// Around the buffer of `file`, which a socket cannot share between both directions.
    func write(_ line: String) -> Bool {
        let bytes = Data((line + "\n").utf8)
        return bytes.withUnsafeBytes { Darwin.write(fd, $0.baseAddress, $0.count) } == bytes.count
    }

    // The monitor of QEMU: one JSON object a line, with events between the answers.

    /// The monitor accepts commands only after this one.
    func startsCommands() -> Bool { send(["execute": "qmp_capabilities"]) != nil }

    /// What the command prints: nothing when it worked. `nil` when the monitor is gone.
    func command(_ line: String) -> String? {
        let answer = send(["execute": "human-monitor-command", "arguments": ["command-line": line]])
        return (answer as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private func send(_ message: [String: Any]) -> Any? {
        guard let data = try? JSONSerialization.data(withJSONObject: message),
              write(String(decoding: data, as: UTF8.self)) else { return nil }
        while let line = read() {
            guard let answer = try? JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: Any] else { continue }
            if let result = answer["return"] { return result }
            if answer["error"] != nil { return nil }
        }
        return nil
    }
}
