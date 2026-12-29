import CryptoKit
import Foundation
import Network
import Observation

/// The system that the Linux starts: the disk of a koppi, which the app downloads
/// (guest/system-image.sh makes it, docs/ios.md). The home directory is on a disk of its own, so a
/// new system does not touch it. The files are in `VirtualMachine.directory`:
///
/// - `koppi.qcow2`, `koppi.json`: the system in use
/// - `koppi-next.*`: downloaded, used from the next start of Linux on
/// - `koppi-old.*`: the one before, until the new one has started once
/// - `<checksum>.part`: a download that is not complete
/// - `system.qcow2`: the Debian of the versions of the app before ADR 0042
@Observable
final class SystemImage {
    static let shared = SystemImage()

    nonisolated struct Manifest: Codable, Equatable, Sendable {
        var version: String
        var file: String
        var size: Int64
        var sha256: String
    }

    struct Progress: Equatable {
        var done: Int64
        var total: Int64
        var isChecking = false
    }

    private(set) var installed: Manifest?
    /// Waits for the next start of Linux.
    private(set) var next: Manifest?
    private(set) var progress: Progress?
    var problem: String?
    /// The answer to "is there a new version".
    private(set) var isNewest = false
    private(set) var hasOldDebian = false

    /// How to reach a server in the tailnet. Asked for each download.
    @ObservationIgnored var proxy: () -> ProxyConfiguration? = { nil }
    @ObservationIgnored private var task: Task<Void, Never>?

    /// The address of the manifest.
    var source: URL? {
        get { UserDefaults.standard.url(forKey: "systemSource") }
        set { UserDefaults.standard.set(newValue, forKey: "systemSource") }
    }

    private init() {
        Self.takeOldNames()
        refresh()
    }

    /// The files had the old name of koppi until 2026-12-26, and a system is a large download.
    private nonisolated static func takeOldNames() {
        for end in ["", "-next", "-old"] where manifest("koppi\(end)") == nil && manifest("peti\(end)") != nil {
            try? move("peti\(end)", to: "koppi\(end)")
        }
    }

    private nonisolated static func path(_ name: String) -> URL { VirtualMachine.directory.appending(path: name) }

    private nonisolated static func manifest(_ name: String) -> Manifest? {
        guard FileManager.default.fileExists(atPath: path("\(name).qcow2").path),
              let data = try? Data(contentsOf: path("\(name).json")) else { return nil }
        return try? JSONDecoder().decode(Manifest.self, from: data)
    }

    private func refresh() {
        installed = Self.manifest("koppi")
        next = Self.manifest("koppi-next")
        hasOldDebian = FileManager.default.fileExists(atPath: Self.path("system.qcow2").path)
    }

    // MARK: Start of Linux

    /// The disk to start, after a change to the system that waits for it.
    func diskForStart() throws -> URL? {
        if Self.manifest("koppi-next") != nil {
            Self.remove("koppi-old")
            // The manifest makes a disk valid, so it goes last.
            if Self.manifest("koppi") != nil { try Self.move("koppi", to: "koppi-old") }
            Self.remove("koppi")
            try Self.move("koppi-next", to: "koppi")
        } else if Self.manifest("koppi") == nil, Self.manifest("koppi-old") != nil {
            // The app ended between the two moves.
            try Self.move("koppi-old", to: "koppi")
        }
        refresh()
        return installed == nil ? nil : Self.path("koppi.qcow2")
    }

    /// Linux runs: the system before this one is not needed any more.
    func didStart() { Self.remove("koppi-old") }

    /// A new system that does not start gives way to the one before.
    func didFailToStart() -> Bool {
        guard Self.manifest("koppi-old") != nil else { return false }
        Self.remove("koppi")
        try? Self.move("koppi-old", to: "koppi")
        refresh()
        return true
    }

    private nonisolated static func move(_ from: String, to: String) throws {
        let files = FileManager.default
        try? files.removeItem(at: path("\(to).json"))
        try? files.removeItem(at: path("\(to).qcow2"))
        try files.moveItem(at: path("\(from).qcow2"), to: path("\(to).qcow2"))
        try files.moveItem(at: path("\(from).json"), to: path("\(to).json"))
    }

    private nonisolated static func remove(_ name: String) {
        for end in ["json", "qcow2"] { try? FileManager.default.removeItem(at: path("\(name).\(end)")) }
    }

    /// The Debian of earlier versions stays until the user deletes it: it can have files outside the home.
    func removeOldDebian() {
        try? FileManager.default.removeItem(at: Self.path("system.qcow2"))
        refresh()
    }

    // MARK: Download

    /// Gets the system of the manifest at `url`, and goes on where an earlier try stopped.
    func download(_ url: URL) {
        source = url
        run { [proxy] in
            let configuration = URLSessionConfiguration.ephemeral
            configuration.timeoutIntervalForRequest = 60
            if let proxy = proxy() { configuration.proxyConfigurations = [proxy] }
            let session = URLSession(configuration: configuration)
            defer { session.finishTasksAndInvalidate() }

            let (data, response) = try await session.data(for: Self.request(url))
            try Self.check(response, is: 200)
            guard let manifest = try? JSONDecoder().decode(Manifest.self, from: data), manifest.size > 0,
                  manifest.sha256.count == 64, manifest.sha256.allSatisfy(\.isHexDigit),
                  let file = URL(string: manifest.file, relativeTo: url) else {
                throw Failure("There is no system for the phone at this address")
            }
            if manifest.sha256 == (self.next ?? self.installed)?.sha256 {
                self.isNewest = true
                return
            }
            let part = Self.path("\(manifest.sha256).part")
            // Parts of other versions are of no use.
            for name in (try? FileManager.default.contentsOfDirectory(atPath: VirtualMachine.directory.path)) ?? []
            where name.hasSuffix(".part") && name != part.lastPathComponent {
                try? FileManager.default.removeItem(at: Self.path(name))
            }
            try await Self.fetch(file, manifest: manifest, to: part, session: session) { done in
                await MainActor.run { self.progress = Progress(done: done, total: manifest.size) }
            }
            self.progress = Progress(done: manifest.size, total: manifest.size, isChecking: true)
            guard try await Self.checksum(of: part) == manifest.sha256 else {
                try? FileManager.default.removeItem(at: part)
                throw Failure("The download is damaged. Try again")
            }
            try Self.accept(part, manifest)
        }
    }

    /// Takes a disk that the user has as a file.
    func importFile(_ url: URL) {
        run {
            self.progress = Progress(done: 0, total: 1, isChecking: true)
            let manifest = try await Self.copyFile(url)
            try Self.accept(Self.path("import.part"), manifest)
        }
    }

    func cancel() { task?.cancel() }

    private func run(_ work: @escaping () async throws -> Void) {
        guard task == nil else { return }
        problem = nil
        isNewest = false
        progress = Progress(done: 0, total: 0)
        task = Task {
            do {
                try FileManager.default.createDirectory(at: VirtualMachine.directory, withIntermediateDirectories: true)
                try await work()
            } catch where Task.isCancelled || error is CancellationError {
            } catch {
                problem = error.localizedDescription
            }
            progress = nil
            task = nil
            refresh()
        }
    }

    private nonisolated struct Failure: LocalizedError {
        var errorDescription: String?
        init(_ text: String) { errorDescription = text }
    }

    private nonisolated static func request(_ url: URL) -> URLRequest {
        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalAndRemoteCacheData)
        // A length and an offset are those of the file only without compression.
        request.setValue("identity", forHTTPHeaderField: "Accept-Encoding")
        return request
    }

    private nonisolated static func check(_ response: URLResponse, is status: Int) throws {
        let found = (response as? HTTPURLResponse)?.statusCode ?? 0
        guard found == status else { throw Failure("The server answered \(found)") }
    }

    @concurrent private nonisolated static func fetch(
        _ url: URL, manifest: Manifest, to part: URL, session: URLSession, progress: @Sendable (Int64) async -> Void
    ) async throws {
        if !FileManager.default.fileExists(atPath: part.path) {
            guard FileManager.default.createFile(atPath: part.path, contents: nil) else { throw Failure("The phone has no space") }
            try excludeFromBackup(part)
        }
        let file = try FileHandle(forWritingTo: part)
        defer { try? file.close() }
        var failures = 0
        while true {
            var done = Int64(try file.seekToEnd())
            if done > manifest.size {
                try file.truncate(atOffset: 0)
                done = 0
            }
            if done == manifest.size { return }
            let free = try part.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey])
                .volumeAvailableCapacityForImportantUsage ?? .max
            // Linux writes into the disk too.
            guard free > manifest.size - done + 1 << 30 else {
                throw Failure("The phone needs \(ByteCountFormatter.string(fromByteCount: manifest.size - done + 1 << 30, countStyle: .file)) of free space")
            }
            await progress(done)
            let start = done
            var shown = done
            do {
                var request = request(url)
                if done > 0 { request.setValue("bytes=\(done)-", forHTTPHeaderField: "Range") }
                let receiver = Receiver()
                let chunks = receiver.start(request, session: session)
                for try await chunk in chunks {
                    switch chunk {
                    case .response(let response):
                        if done > 0, (response as? HTTPURLResponse)?.statusCode == 200 {
                            // A server without ranges sends all of it.
                            try file.truncate(atOffset: 0)
                            done = 0
                        } else {
                            try check(response, is: done > 0 ? 206 : 200)
                        }
                    case .data(let data):
                        try file.write(contentsOf: data)
                        done += Int64(data.count)
                        receiver.consumed(data.count)
                        if done - shown > 1 << 20 {
                            shown = done
                            await progress(done)
                        }
                    }
                }
                try Task.checkCancellation()
                if done < manifest.size { throw URLError(.networkConnectionLost) }
            } catch let error as URLError where error.code != .cancelled {
                // A phone changes its network and sleeps: go on, but not for ever without a byte.
                failures = done > start ? 0 : failures + 1
                if failures == 5 { throw error }
                try await Task.sleep(for: .seconds(2))
            }
        }
    }

    @concurrent private nonisolated static func checksum(of url: URL) async throws -> String {
        let file = try FileHandle(forReadingFrom: url)
        defer { try? file.close() }
        var hash = SHA256()
        while let data = try file.read(upToCount: 4 << 20), !data.isEmpty {
            try Task.checkCancellation()
            hash.update(data: data)
        }
        return hash.finalize().map { String(format: "%02x", $0) }.joined()
    }

    @concurrent private nonisolated static func copyFile(_ url: URL) async throws -> Manifest {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let source = try FileHandle(forReadingFrom: url)
        guard try source.read(upToCount: 4) == Data([0x51, 0x46, 0x49, 0xFB]) else { throw Failure("This file is no qcow2 disk") }
        let part = path("import.part")
        try? FileManager.default.removeItem(at: part)
        try FileManager.default.copyItem(at: url, to: part)
        try excludeFromBackup(part)
        let size = try part.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0
        return Manifest(version: url.deletingPathExtension().lastPathComponent, file: url.lastPathComponent,
                        size: Int64(size), sha256: try await checksum(of: part))
    }

    private nonisolated static func accept(_ part: URL, _ manifest: Manifest) throws {
        remove("koppi-next")
        try FileManager.default.moveItem(at: part, to: path("koppi-next.qcow2"))
        try JSONEncoder().encode(manifest).write(to: path("koppi-next.json"), options: .atomic)
    }

    private nonisolated static func excludeFromBackup(_ url: URL) throws {
        var url = url, values = URLResourceValues()
        values.isExcludedFromBackup = true
        try url.setResourceValues(values)
    }
}

/// The body of an answer in the pieces in which it arrives: `URLSession.bytes` gives single bytes,
/// and a download task keeps its part where only the system finds it. The task pauses while the
/// disk is slower than the network.
private nonisolated final class Receiver: NSObject, URLSessionDataDelegate, @unchecked Sendable {
    enum Chunk { case response(URLResponse), data(Data) }

    private static let limit = 16 << 20
    private let lock = NSLock()
    /// Guarded by `lock`.
    private var waiting = 0, isPaused = false
    private var task: URLSessionDataTask?
    private var output: AsyncThrowingStream<Chunk, any Error>.Continuation?

    func start(_ request: URLRequest, session: URLSession) -> AsyncThrowingStream<Chunk, any Error> {
        let (stream, output) = AsyncThrowingStream<Chunk, any Error>.makeStream()
        let task = session.dataTask(with: request)
        self.output = output
        self.task = task
        task.delegate = self
        output.onTermination = { _ in task.cancel() }
        task.resume()
        return stream
    }

    func consumed(_ count: Int) {
        lock.withLock {
            waiting -= count
            guard isPaused, waiting < Self.limit / 2 else { return }
            isPaused = false
            task?.resume()
        }
    }

    func urlSession(_: URLSession, dataTask _: URLSessionDataTask, didReceive response: URLResponse) async -> URLSession.ResponseDisposition {
        output?.yield(.response(response))
        return .allow
    }

    func urlSession(_: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        output?.yield(.data(data))
        lock.withLock {
            waiting += data.count
            guard !isPaused, waiting > Self.limit else { return }
            isPaused = true
            dataTask.suspend()
        }
    }

    func urlSession(_: URLSession, task _: URLSessionTask, didCompleteWithError error: (any Error)?) {
        output?.finish(throwing: error)
    }
}
