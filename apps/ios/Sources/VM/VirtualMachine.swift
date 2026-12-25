import Foundation
import Observation
import UIKit
import os

/// The Linux inside the app: QEMU as a library, two disks in Application Support, and one
/// serial port where `tyttyy serve` answers (docs/ios.md).
@Observable
final class VirtualMachine {
    enum State: Equatable {
        case off
        /// Fast mode needs a debugger: StikDebug was asked, and did not attach yet.
        case waitingForJIT
        case booting
        case running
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

    /// Starts Linux: with JIT when a debugger is there or StikDebug can attach one.
    func start() {
        guard state == .off else { return }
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
                try await waitUntilReady()
            } catch {
                state = .stopped(error.localizedDescription)
            }
        }
    }

    private nonisolated struct Failure: LocalizedError {
        var errorDescription: String?
    }

    @concurrent private static func prepareDisks() async throws {
        let files = FileManager.default
        try files.createDirectory(at: directory, withIntermediateDirectories: true)
        for name in ["system", "home"] {
            var disk = directory.appending(path: "\(name).qcow2")
            guard !files.fileExists(atPath: disk.path) else { continue }
            guard let source = Bundle.main.url(forResource: name, withExtension: "qcow2", subdirectory: "guest") else {
                throw Failure(errorDescription: "The app has no \(name) disk")
            }
            // By way of a temporary name: a copy that stops in the middle is no disk.
            let part = directory.appending(path: "\(name).part")
            try? files.removeItem(at: part)
            try files.copyItem(at: source, to: part)
            try files.moveItem(at: part, to: disk)
            if name == "system" {
                var values = URLResourceValues()
                values.isExcludedFromBackup = true
                try disk.setResourceValues(values)
            }
        }
    }

    /// Deletes the system disk: the next start makes a new one. The home directory stays.
    static func resetSystem() throws {
        try FileManager.default.removeItem(at: directory.appending(path: "system.qcow2"))
    }

    private func launch(_ engine: Engine) throws {
        guard let guest = Bundle.main.url(forResource: "guest", withExtension: nil),
              let frameworks = Bundle.main.privateFrameworksURL else {
            throw Failure(errorDescription: "The app has no Linux")
        }
        FileManager.default.changeCurrentDirectoryPath(NSHomeDirectory())
        for path in [Self.socket, Ports.list, Ports.monitor] { try? FileManager.default.removeItem(atPath: path) }
        try? FileManager.default.removeItem(at: Self.consoleLog)
        // QEMU writes its errors to stderr.
        freopen(Self.errorLog.path, "w", stderr)
        setvbuf(stderr, nil, _IONBF, 0)

        func drive(_ name: String) -> [String] {
            let file = Self.directory.appending(path: "\(name).qcow2").path
            return ["-drive", "if=none,id=\(name),file=\(file),discard=unmap,detect-zeroes=unmap",
                    "-device", "virtio-blk-pci,drive=\(name)"]
        }
        #if targetEnvironment(simulator)
        // Linux does not start with two mappings in the simulator, and it needs only one.
        let mappings = "off"
        #else
        // Without the entitlement for JIT the writable and the executable view are two mappings.
        let mappings = "on"
        #endif
        var accelerator = engine == .fast ? "tcg,thread=multi,tb-size=512,split-wx=\(mappings)" : "tcg,thread=multi,tb-size=256"
        var cpu = "max", kernel = "console=ttyAMA0 quiet mitigations=off"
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
            + drive("system") + drive("home")
            + ["-netdev", "user,id=net", "-device", "virtio-net-pci,netdev=net,romfile=",
               "-device", "virtio-rng-pci", "-device", "virtio-serial-pci",
               "-chardev", "socket,id=pytty,path=\(Self.socket),server=on,wait=off",
               "-device", "virtserialport,chardev=pytty,name=pytty",
               "-chardev", "socket,id=ports,path=\(Ports.list),server=on,wait=off",
               "-device", "virtserialport,chardev=ports,name=ports",
               "-chardev", "socket,id=monitor,path=\(Ports.monitor),server=on,wait=off",
               "-mon", "chardev=monitor,mode=control"]
        let name = engine == .fast ? "qemu-aarch64-softmmu" : "qemu-aarch64-tcti"
        let library = frameworks.appending(path: "\(name).framework/\(name)").path
        let strings = arguments.map { strdup($0) }
        defer { strings.forEach { free($0) } }
        let pointers = strings.map { UnsafePointer($0) }
        let problem = pytty_qemu_start(library, Int32(pointers.count), pointers, Self.exited)
        if let problem { throw Failure(errorDescription: String(cString: problem)) }
    }

    /// Runs on the thread of QEMU.
    private nonisolated static let exited: @convention(c) (Int32) -> Void = { status in
        DispatchQueue.main.async {
            VirtualMachine.shared.state = .stopped(status == 0 ? "Linux has shut down" : "QEMU did not start")
        }
    }

    private func waitUntilReady() async throws {
        while state == .booting {
            if Self.tail(of: Self.consoleLog).contains("pytty: ready") {
                state = .running
                Ports.shared.start()
                return
            }
            try await Task.sleep(for: .milliseconds(100))
        }
    }

    private static func tail(of file: URL) -> String {
        guard let data = try? Data(contentsOf: file) else { return "" }
        return String(decoding: data.suffix(4000), as: UTF8.self)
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
