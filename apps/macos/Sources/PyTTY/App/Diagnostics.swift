import Foundation
import PyTTYCore
import os

/// Where pytty's own log goes: the unified log, subsystem `com.perkelelabs.pytty`
/// (`log show --predicate 'subsystem == "com.perkelelabs.pytty"' --last 1h`, or Console), and stderr for
/// runs from a terminal. Entries are rare (errors, stalls), never per frame.
nonisolated enum Log {
    static let subsystem = "com.perkelelabs.pytty"
    static let app = Logger(subsystem: subsystem, category: "app")

    /// Sends what the core and the renderer log here. Before the core starts.
    static func installCoreSink() {
        let debug = ProcessInfo.processInfo.environment["PYTTY_LOG_DEBUG"] != nil
        pytty_log_install({ level, target, message in
            guard let target, let message else { return }
            let type: OSLogType = switch level {
            case 1: .error
            case 2: .default
            case 3: .info
            default: .debug
            }
            Log.write(type, category: String(cString: target), String(cString: message))
        }, debug)
    }

    static func warn(_ message: String) { write(.default, category: "app", message) }
    static func error(_ message: String) { write(.error, category: "app", message) }

    private static func write(_ type: OSLogType, category: String, _ message: String) {
        // Nothing here is the user's content: sizes, durations and error texts.
        Logger(subsystem: subsystem, category: category).log(level: type, "\(message, privacy: .public)")
        FileHandle.standardError.write(Data("pytty: \(category): \(message)\n".utf8))
    }

    /// Runs `body` on the main thread and logs it when it takes long; names what the main
    /// thread is doing for the stall watchdog meanwhile.
    @MainActor
    static func timed<T>(_ what: String, over limit: Double = 0.1, _ body: () -> T) -> T {
        let start = DispatchTime.now().uptimeNanoseconds
        let outer = StallWatchdog.shared.enter(what)
        defer {
            StallWatchdog.shared.leave(to: outer)
            let seconds = Double(DispatchTime.now().uptimeNanoseconds - start) / 1e9
            if seconds >= limit { warn("\(what) took \(Int(seconds * 1000)) ms on the main thread") }
        }
        return body()
    }
}

/// Logs when the main thread does not get back to its run loop: what a beach ball is. A run
/// loop observer notes when the main thread starts and stops working; a watchdog thread,
/// which only wakes once a second, logs a stall while it still lasts (a deadlock never
/// ends), and the observer logs how long it took once it is over.
nonisolated final class StallWatchdog: @unchecked Sendable {
    static let shared = StallWatchdog()

    /// A stall worth an entry afterwards, and how long one lasts before the watchdog reports
    /// it while it goes on.
    private static let slow: UInt64 = 250_000_000
    private static let stuck: UInt64 = 2_000_000_000

    private struct State {
        /// When the main thread last woke to do work; nil while it waits for events.
        var busySince: UInt64?
        var what = ""
        var reported = false
    }
    private let state = OSAllocatedUnfairLock(initialState: State())

    /// Starts watching. Main thread, once.
    @MainActor
    func start() {
        let activities: CFRunLoopActivity = [.afterWaiting, .beforeWaiting]
        let observer = CFRunLoopObserverCreateWithHandler(nil, activities.rawValue, true, 0) { [self] _, activity in
            let now = DispatchTime.now().uptimeNanoseconds
            if activity == .afterWaiting {
                state.withLock { $0 = State(busySince: now) }
                return
            }
            let (since, what) = state.withLock { s in
                defer { s = State() }
                return (s.busySince, s.what)
            }
            guard let since, now - since >= Self.slow else { return }
            Log.warn("main thread was busy for \(Self.ms(now - since)) ms" + (what.isEmpty ? "" : " (last: \(what))"))
        }
        CFRunLoopAddObserver(CFRunLoopGetMain(), observer, .commonModes)
        let thread = Thread { [self] in
            while true {
                Thread.sleep(forTimeInterval: 1)
                let now = DispatchTime.now().uptimeNanoseconds
                let stuck = state.withLock { s -> (UInt64, String)? in
                    guard let since = s.busySince, now > since, now - since >= Self.stuck, !s.reported else { return nil }
                    s.reported = true
                    return (now - since, s.what)
                }
                if let (time, what) = stuck {
                    Log.error("main thread blocked for \(Self.ms(time)) ms and still is"
                        + (what.isEmpty ? "" : " (in: \(what))") + "; `sample PyTTY` shows where")
                }
            }
        }
        thread.name = "pytty-stall-watchdog"
        thread.qualityOfService = .utility
        thread.start()
    }

    /// Names what the main thread does from now on; returns what it did before.
    func enter(_ what: String) -> String {
        state.withLock { s in
            defer { s.what = what }
            return s.what
        }
    }

    func leave(to outer: String) {
        state.withLock { $0.what = outer }
    }

    private static func ms(_ nanoseconds: UInt64) -> UInt64 { nanoseconds / 1_000_000 }
}
