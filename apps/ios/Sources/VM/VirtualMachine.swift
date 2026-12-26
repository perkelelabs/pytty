import Foundation
import Observation
import UIKit
import os

/// The Linux inside the app: QEMU as a library, the disks in Application Support, and serial ports
/// where `tyttyy serve` answers (docs/ios.md). It starts on demand.
@Observable
final class VirtualMachine {
    enum State: Equatable {
        case off
        /// There is no system to start yet (`SystemImage`).
        case needsSystem
        /// Fast mode needs a debugger: StikDebug was asked, and did not attach yet.
        case waitingForJIT
        case booting
        case running
        case stopping
        /// It cannot start before the app starts again.
        case stopped(String)
    }

    enum Engine: String {
        case fast = "Fast (JIT)", slow = "Slow (interpreter)"
    }

    static let shared = VirtualMachine()

    private(set) var state = State.off
    var hasFailed: Bool { if case .stopped = state { true } else { false } }
    private(set) var engine: Engine?
    /// The end of the console, for the screen of a failure.
    var console: String { Self.tail(of: Self.consoleLog) + Self.tail(of: Self.errorLog) }

    /// The socket of the terminal port, from the home directory of the app: the whole path can
    /// be longer than a socket address, so the app runs in that directory.
    static let socket = "tmp/pytty.sock"
    nonisolated static let directory = URL.applicationSupportDirectory.appending(path: "Linux")
    private static let consoleLog = URL.cachesDirectory.appending(path: "console.log")
    private static let errorLog = URL.cachesDirectory.appending(path: "qemu.log")
    private var wait: Task<Void, Never>?
    /// QEMU runs once in a process. After a shutdown of Linux it waits for the next start.
    private var isLoaded = false
    private var monitor: Monitor?
    /// How often Linux told that it is ready.
    private var starts = 0

    /// Starts Linux: with JIT when a debugger is there or StikDebug can attach one.
    func start() {
        guard state == .off || state == .needsSystem else { return }
        if isLoaded { return startAgain() }
        do {
            guard try SystemImage.shared.diskForStart() != nil else {
                state = .needsSystem
                #if DEBUG
                if let url = ProcessInfo.processInfo.environment["PYTTY_SYSTEM"].flatMap(URL.init) {
                    SystemImage.shared.download(url)
                }
                #endif
                return
            }
        } catch {
            state = .stopped(error.localizedDescription)
            return
        }
        #if targetEnvironment(simulator)
        boot(ProcessInfo.processInfo.environment["PYTTY_SLOW"] == nil ? .fast : .slow)
        #else
        if pytty_debugger_attached() {
            boot(.fast)
        } else if Preferences.jit, let url = Self.stikDebugURL, UIApplication.shared.canOpenURL(url) {
            state = .waitingForJIT
            UIApplication.shared.open(url)
            wait = Task {
                while !Task.isCancelled {
                    if pytty_debugger_attached() { return boot(.fast) }
                    try? await Task.sleep(for: .milliseconds(200))
                }
            }
        } else {
            boot(.slow)
        }
        #endif
    }

    /// The user does not want to wait for the debugger.
    func startWithoutJIT() {
        guard state == .waitingForJIT else { return }
        wait?.cancel()
        boot(.slow)
    }

    /// Shuts Linux down. Its programs end, and `start()` starts it again.
    func stop() {
        switch state {
        case .waitingForJIT:
            wait?.cancel()
            state = .off
        case .running:
            state = .stopping
            let asked = Ports.shared.powerOff()
            Task {
                // systemd gives a service that hangs more time than a user waits.
                try? await Task.sleep(for: .seconds(asked ? 30 : 0))
                guard state == .stopping else { return }
                // As when the power goes: the journals of the file systems repair it.
                monitor?.pause()
                didShutDown()
            }
        default: break
        }
    }

    /// `legacy.js` of StikDebug answers the one breakpoint of QEMU (`brk #0x69`) and detaches.
    private static var stikDebugURL: URL? {
        var url = URLComponents()
        url.scheme = "stikdebug"
        url.host = "enable-jit"
        url.queryItems = [
            URLQueryItem(name: "bundle-id", value: Bundle.main.bundleIdentifier),
            URLQueryItem(name: "pid", value: String(getpid())),
            URLQueryItem(name: "script-name", value: "legacy.js"),
        ]
        return url.url
    }

    private func boot(_ engine: Engine) {
        self.engine = engine
        state = .booting
        Task {
            do {
                try await Self.prepareDisks()
                try launch(engine)
                await waitUntilReady()
            } catch {
                state = .stopped(error.localizedDescription)
            }
        }
    }

    private func startAgain() {
        guard SystemImage.shared.next == nil else {
            state = .stopped("The new system starts when you open PyTTY again")
            return
        }
        state = .booting
        monitor?.reset()
        Task { await waitUntilReady() }
    }

    private func handle(_ event: Monitor.Event) {
        switch event {
        case .shutdown: didShutDown()
        case .reboot where state == .booting:
            // The kernel gave up, and would do so again and again.
            monitor?.pause()
            didShutDown()
        case .reboot:
            Self.disconnect()
            guard state == .running else { return }
            state = .booting
            Task { await waitUntilReady() }
        }
    }

    /// Linux has shut down, also by a command in it.
    private func didShutDown() {
        guard !isStopped, state != .off else { return }
        let failed = state == .booting
        Self.disconnect()
        if failed {
            state = .stopped(SystemImage.shared.didFailToStart()
                ? "The new system does not start. PyTTY goes back to the one before" : "Linux did not start")
        } else {
            state = .off
        }
    }

    private var isStopped: Bool {
        if case .stopped = state { return true }
        return false
    }

    private nonisolated struct Failure: LocalizedError {
        var errorDescription: String?
    }

    @concurrent private static func prepareDisks() async throws {
        let files = FileManager.default
        try files.createDirectory(at: directory, withIntermediateDirectories: true)
        let home = directory.appending(path: "home.qcow2")
        guard !files.fileExists(atPath: home.path) else { return }
        guard let source = Bundle.main.url(forResource: "home", withExtension: "qcow2", subdirectory: "guest") else {
            throw Failure(errorDescription: "The app has no home disk")
        }
        // By way of a temporary name: a copy that stops in the middle is no disk.
        let part = directory.appending(path: "home.new")
        try? files.removeItem(at: part)
        try files.copyItem(at: source, to: part)
        try files.moveItem(at: part, to: home)
    }

    // MARK: Terminals for the other devices of the user

    /// The port "pytty" is for the app, "pytty1" and so on are for the others.
    private nonisolated static let terminals = Terminals(count: 8)

    /// A connection to `tyttyy` in the Linux. Nil when Linux does not run or all ports are in use.
    /// End it with `hangUp`. Any thread.
    nonisolated func dialTerminal() -> Int32? { Self.terminals.dial() }
    nonisolated func hangUp(_ fd: Int32) { Self.terminals.hangUp(fd) }

    /// The sockets of the terminals have their names only while Linux answers: QEMU accepts connections
    /// at any time, and who connects would wait for an answer.
    private static func showTerminals(_ shows: Bool) {
        for path in [socket] + terminals.paths {
            if shows { rename(hidden(path), path) } else { rename(path, hidden(path)) }
        }
    }

    private static func hidden(_ path: String) -> String { path + ".off" }

    /// Ends the connections to the Linux that shut down, which QEMU keeps open.
    private static func disconnect() {
        showTerminals(false)
        for fd in 0..<getdtablesize() {
            var address = sockaddr_un(), length = socklen_t(MemoryLayout<sockaddr_un>.size)
            let found = withUnsafeMutablePointer(to: &address) {
                $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { getsockname(fd, $0, &length) }
            }
            guard found == 0, address.sun_family == sa_family_t(AF_UNIX) else { continue }
            let path = withUnsafeBytes(of: address.sun_path) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
            var listens: Int32 = 0, size = socklen_t(MemoryLayout<Int32>.size)
            getsockopt(fd, SOL_SOCKET, SO_ACCEPTCONN, &listens, &size)
            if listens == 0, path == Ports.list || path.hasPrefix("tmp/pytty") { shutdown(fd, SHUT_RDWR) }
        }
    }

    private func launch(_ engine: Engine) throws {
        guard let guest = Bundle.main.url(forResource: "guest", withExtension: nil),
              let frameworks = Bundle.main.privateFrameworksURL else {
            throw Failure(errorDescription: "The app has no Linux")
        }
        FileManager.default.changeCurrentDirectoryPath(NSHomeDirectory())
        let sockets = [Self.socket, Ports.list, Ports.monitor, Monitor.path] + Self.terminals.paths
        for path in sockets + sockets.map(Self.hidden) { try? FileManager.default.removeItem(atPath: path) }
        try? FileManager.default.removeItem(at: Self.consoleLog)
        // QEMU writes its errors to stderr.
        freopen(Self.errorLog.path, "w", stderr)
        setvbuf(stderr, nil, _IONBF, 0)

        func drive(_ name: String, _ file: URL, _ options: String) -> [String] {
            ["-drive", "if=none,id=\(name),file=\(file.path),\(options)", "-device", "virtio-blk-pci,drive=\(name)"]
        }
        func terminal(_ name: String, _ path: String) -> [String] {
            ["-chardev", "socket,id=\(name),path=\(Self.hidden(path)),server=on,wait=off",
             "-device", "virtserialport,chardev=\(name),name=\(name)"]
        }
        let writable = "discard=unmap,detect-zeroes=unmap"
        #if targetEnvironment(simulator)
        // Linux does not start with two mappings in the simulator, and it needs only one.
        let mappings = "off"
        #else
        // Without the entitlement for JIT the writable and the executable view are two mappings.
        let mappings = "on"
        #endif
        var accelerator = engine == .fast ? "tcg,thread=multi,tb-size=512,split-wx=\(mappings)" : "tcg,thread=multi,tb-size=256"
        var cpu = "max", kernel = "console=ttyAMA0 quiet mitigations=off panic=1 pytty.name=\(Preferences.deviceName)"
        #if DEBUG
        cpu = ProcessInfo.processInfo.environment["PYTTY_CPU"] ?? cpu
        kernel = ProcessInfo.processInfo.environment["PYTTY_KERNEL"] ?? kernel
        accelerator = ProcessInfo.processInfo.environment["PYTTY_ACCEL"] ?? accelerator
        #endif
        let arguments = ["qemu", "-nodefaults", "-machine", "virt", "-cpu", cpu, "-accel", accelerator,
                         "-smp", String(Preferences.cores), "-m", String(Preferences.memory),
                         "-display", "none", "-serial", "file:\(Self.consoleLog.path)",
                         "-kernel", guest.appending(path: "vmlinuz").path,
                         "-initrd", guest.appending(path: "initramfs").path,
                         "-append", kernel]
            // The order is that of guest/initramfs-init.
            + drive("host", guest.appending(path: "host.img"), "format=raw,readonly=on")
            + drive("system", Self.directory.appending(path: "peti.qcow2"), writable)
            + drive("home", Self.directory.appending(path: "home.qcow2"), writable)
            + ["-netdev", "user,id=net", "-device", "virtio-net-pci,netdev=net,romfile=",
               "-device", "virtio-rng-pci", "-device", "virtio-serial-pci",
               "-chardev", "socket,id=ports,path=\(Ports.list),server=on,wait=off",
               "-device", "virtserialport,chardev=ports,name=ports",
               "-chardev", "socket,id=monitor,path=\(Ports.monitor),server=on,wait=off",
               "-mon", "chardev=monitor,mode=control",
               "-chardev", "socket,id=control,path=\(Monitor.path),server=on,wait=off",
               "-mon", "chardev=control,mode=control",
               "-action", "shutdown=pause,reboot=reset"]
            + terminal("pytty", Self.socket)
            + Self.terminals.paths.enumerated().flatMap { terminal("pytty\($0 + 1)", $1) }
        let name = engine == .fast ? "qemu-aarch64-softmmu" : "qemu-aarch64-tcti"
        let library = frameworks.appending(path: "\(name).framework/\(name)").path
        let strings = arguments.map { strdup($0) }
        defer { strings.forEach { free($0) } }
        let pointers = strings.map { UnsafePointer($0) }
        let problem = pytty_qemu_start(library, Int32(pointers.count), pointers, Self.exited)
        if let problem { throw Failure(errorDescription: String(cString: problem)) }
        isLoaded = true
        monitor = Monitor { event in DispatchQueue.main.async { VirtualMachine.shared.handle(event) } }
        Ports.shared.start()
    }

    /// Runs on the thread of QEMU.
    private nonisolated static let exited: @convention(c) (Int32) -> Void = { status in
        DispatchQueue.main.async {
            VirtualMachine.shared.state = .stopped(status == 0 ? "QEMU has ended" : "QEMU did not start")
        }
    }

    private func waitUntilReady() async {
        while state == .booting {
            // One line for each start; what an earlier one wrote does not count.
            let count = Self.tail(of: Self.consoleLog, bytes: .max).components(separatedBy: "pytty: ready").count - 1
            if count > starts {
                starts = count
                Self.showTerminals(true)
                state = .running
                SystemImage.shared.didStart()
                return
            }
            try? await Task.sleep(for: .milliseconds(200))
        }
    }

    private static func tail(of file: URL, bytes: Int = 4000) -> String {
        guard let data = try? Data(contentsOf: file) else { return "" }
        return String(decoding: data.suffix(bytes), as: UTF8.self)
    }
}

/// The monitor of QEMU for the start and the end of Linux. `Ports` has one of its own.
private nonisolated final class Monitor: @unchecked Sendable {
    enum Event { case shutdown, reboot }

    static let path = "tmp/control.sock"
    private let lock = NSLock()
    private var socket: LineSocket?

    /// Calls `changed` from a thread when Linux shuts down or starts again.
    init(changed: @escaping @Sendable (Event) -> Void) {
        Thread.detachNewThread { [self] in
            // QEMU makes the socket a moment after its start.
            while true {
                if let socket = LineSocket(Self.path), socket.startsCommands() {
                    lock.withLock { self.socket = socket }
                    while let line = socket.read() {
                        guard let message = try? JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: Any] else { continue }
                        // A reset by `reset()` has guest = false.
                        let guest = (message["data"] as? [String: Any])?["guest"] as? Bool == true
                        switch message["event"] as? String {
                        case "SHUTDOWN": changed(.shutdown)
                        case "RESET" where guest: changed(.reboot)
                        default: break
                        }
                    }
                    return
                }
                Thread.sleep(forTimeInterval: 0.1)
            }
        }
    }

    func reset() { write("system_reset", "cont") }

    func pause() { write("stop") }

    private func write(_ commands: String...) {
        lock.withLock { for command in commands { _ = socket?.write(#"{"execute":"\#(command)"}"#) } }
    }
}

/// The serial ports for other devices. A port takes one connection at a time, and QEMU lets a second one
/// wait without a word.
private nonisolated final class Terminals: @unchecked Sendable {
    let paths: [String]
    private let lock = NSLock()
    /// Guarded by `lock`: the connection of each port, and when a port was last in use.
    private var used: [Int: Int32] = [:]
    private var ended: [Int: Date] = [:]

    init(count: Int) { paths = (1...count).map { "tmp/pytty\($0).sock" } }

    func dial() -> Int32? {
        lock.withLock {
            for (port, path) in paths.enumerated() where used[port] == nil {
                // `tyttyy serve` of the last connection must have ended.
                if let last = ended[port], last.timeIntervalSinceNow > -1.5 { continue }
                guard let fd = LineSocket.connect(path) else { return nil }
                used[port] = fd
                return fd
            }
            return nil
        }
    }

    func hangUp(_ fd: Int32) {
        lock.withLock {
            guard let port = used.first(where: { $0.value == fd })?.key else { return }
            used[port] = nil
            ended[port] = Date()
            close(fd)
        }
    }
}

/// What the settings screen changes. The machine reads it when it starts.
enum Preferences {
    private static let store = UserDefaults.standard

    static var memory: Int {
        get { store.object(forKey: "memory") as? Int ?? defaultMemory }
        set { store.set(newValue, forKey: "memory") }
    }
    static var cores: Int {
        get { store.object(forKey: "cores") as? Int ?? min(4, ProcessInfo.processInfo.activeProcessorCount) }
        set { store.set(newValue, forKey: "cores") }
    }
    static var jit: Bool {
        get { store.object(forKey: "jit") as? Bool ?? true }
        set { store.set(newValue, forKey: "jit") }
    }
    /// The name of the phone in the tailnet and for the other pyttys.
    static var deviceName: String {
        get { store.string(forKey: "deviceName") ?? "iphone" }
        set { store.set(newValue, forKey: "deviceName") }
    }
    /// The command of New Agent.
    static var agent: String {
        get { store.string(forKey: "agent") ?? "claude" }
        set { store.set(newValue, forKey: "agent") }
    }
    /// After Return, to see more of the answer.
    static var closesKeyboard: Bool {
        get { store.bool(forKey: "closesKeyboard") }
        set { store.set(newValue, forKey: "closesKeyboard") }
    }
    static var background: Bool {
        get { store.object(forKey: "background") as? Bool ?? true }
        set { store.set(newValue, forKey: "background") }
    }

    /// Half of what iOS lets the app use, in whole GiB, from 1 to 4.
    private static var defaultMemory: Int {
        #if targetEnvironment(simulator)
        return 2048
        #else
        return min(4, max(1, Int(os_proc_available_memory() >> 31))) * 1024
        #endif
    }
}
