import Foundation
import PyTTYCore
import os
import QuartzCore

/// A pane's render thread: a run loop where its display link fires and its frames are built
/// and rendered. One per pane, so heavy output in one pane (or waiting for its drawable)
/// never delays another, a busy main thread never delays output, and rendering never blocks
/// input handling. The core renders through a thread-safe `PyTTYSurface`; the renderers'
/// shared GPU device serializes device work internally (docs/rendering.md).
nonisolated final class RenderThread: Thread, @unchecked Sendable {
    private let ready = DispatchSemaphore(value: 0)
    private var runLoop: CFRunLoop!
    /// Only touched on this thread.
    private var stopped = false

    /// Starts the thread and waits until its run loop accepts work.
    init(name: String) {
        super.init()
        self.name = name
        qualityOfService = .userInteractive
        start()
        ready.wait()
    }

    override func main() {
        runLoop = CFRunLoopGetCurrent()
        // A run loop exits without sources; this port keeps it alive.
        RunLoop.current.add(NSMachPort(), forMode: .default)
        ready.signal()
        while !stopped { _ = RunLoop.current.run(mode: .default, before: .distantFuture) }
    }

    /// Ends the thread after the work queued so far.
    func stop() {
        perform { [self] in
            self.stopped = true
            CFRunLoopStop(CFRunLoopGetCurrent())
        }
    }

    /// Runs `block` on the render thread.
    func perform(_ block: @escaping @Sendable () -> Void) {
        CFRunLoopPerformBlock(runLoop, CFRunLoopMode.defaultMode.rawValue, block)
        CFRunLoopWakeUp(runLoop)
    }

    /// Runs `block` on the render thread and waits for its result (teardown, stats).
    func performAndWait<T: Sendable>(_ block: @escaping @Sendable () -> T) -> T {
        let done = DispatchSemaphore(value: 0)
        let result = ResultBox<T>()
        perform {
            result.value = block()
            done.signal()
        }
        done.wait()
        return result.value!
    }
}

/// Routes the core's notifications (any thread): a pane's output wakes its renderer on the
/// render thread directly, and the main thread gets one coalesced hop per batch for events,
/// blink timers and VoiceOver. Heavy output so never floods the main queue.
nonisolated final class NotifyRouter: Sendable {
    static let shared = NotifyRouter()

    private struct State {
        var renderers: [UInt64: PaneRenderer] = [:]
        var dirty: Set<UInt64> = []
        var mainPending = false
    }
    private let state = OSAllocatedUnfairLock(initialState: State())

    func register(_ renderer: PaneRenderer, pane: UInt64) {
        state.withLock { $0.renderers[pane] = renderer }
    }

    func unregister(pane: UInt64) {
        state.withLock { _ = $0.renderers.removeValue(forKey: pane) }
    }

    /// `pane` 0: the workspace has events.
    func notify(pane: UInt64) {
        let (renderer, hopToMain) = state.withLock { s -> (PaneRenderer?, Bool) in
            if pane != 0 { s.dirty.insert(pane) }
            let hop = !s.mainPending
            s.mainPending = true
            return (s.renderers[pane], hop)
        }
        renderer?.wake()
        guard hopToMain else { return }
        DispatchQueue.main.async {
            let panes = self.state.withLock { s -> Set<UInt64> in
                s.mainPending = false
                defer { s.dirty.removeAll() }
                return s.dirty
            }
            Core.shared?.handleNotifications(panes: panes)
        }
    }
}

/// A pane's display link and surface as its render thread sees them. `link` and `surface`
/// are only touched on that thread.
nonisolated final class PaneRenderer: NSObject, @unchecked Sendable {
    private let thread: RenderThread
    /// For diagnostics ("pytty-render-<pane>").
    let name: String
    private var link: CADisplayLink?
    private var surface: OpaquePointer?
    /// The view is in a window. Render thread only.
    private var shown = true
    /// A wake is queued on the render thread; further wakes until it runs are free.
    private let wakePending = OSAllocatedUnfairLock(initialState: false)

    init(name: String) {
        self.name = name
        #if os(iOS)
        thread = Self.sharedThread
        ownsThread = false
        super.init()
        return
        #else
        #if DEBUG || PYTTY_AUTOMATION
        // Benchmark A/B: PYTTY_SHARED_RENDER_THREAD=1 renders every pane on one thread.
        if ProcessInfo.processInfo.environment["PYTTY_SHARED_RENDER_THREAD"] != nil {
            thread = Self.sharedThread
            ownsThread = false
            super.init()
            return
        }
        #endif
        thread = RenderThread(name: name)
        ownsThread = true
        super.init()
        #endif
    }

    #if os(iOS) || DEBUG || PYTTY_AUTOMATION
    private static let sharedThread = RenderThread(name: "pytty-render-shared")
    #endif
    private let ownsThread: Bool

    /// Schedules `link` (created from the view on the main thread) on the render thread.
    func attach(_ link: CADisplayLink) {
        let link = UncheckedBox(link)
        thread.perform { [self] in
            self.link = link.value
            link.value.add(to: .current, forMode: .default)
        }
    }

    func setSurface(_ surface: OpaquePointer?) {
        let surface = UncheckedBox(surface)
        thread.perform { [self] in
            self.surface = surface.value
            if surface.value != nil {
                self.resume()
            } else {
                self.link?.isPaused = true
            }
        }
    }

    /// Whether the view is in a window. Without one nothing draws: the display link of a view
    /// that left its window can go on for a while (a pane of a space that does not show).
    func setShown(_ shown: Bool) {
        thread.perform { [self] in
            self.shown = shown
            if shown {
                self.resume()
            } else {
                self.link?.isPaused = true
            }
        }
    }

    /// A/B for input latency (docs/performance.md): with `PYTTY_WAKE_DRAW=1` an idle pane
    /// draws as soon as it wakes instead of on the next refresh. Automation switches it at
    /// run time (`wakedraw:` step), so both settings are measured interleaved.
    static let wakeDraw = OSAllocatedUnfairLock(initialState: ProcessInfo.processInfo.environment["PYTTY_WAKE_DRAW"] == "1")

    /// New output or a resize: render on the next refresh. Any thread; coalesced.
    func wake() {
        let queued = wakePending.withLock { pending -> Bool in
            defer { pending = true }
            return pending
        }
        guard !queued else { return }
        thread.perform { [self] in
            self.wakePending.withLock { $0 = false }
            self.resume()
        }
    }

    /// Something changed (render thread): an idle pane draws now with wake-draw, else on the
    /// next refresh. The link runs afterwards either way, so a burst of output that follows
    /// is paced by vsync, not drawn on every wake.
    private func resume() {
        guard let link, surface != nil, shown else { return }
        if Self.wakeDraw.withLock({ $0 }), link.isPaused { _ = draw() }
        link.isPaused = false
    }

    /// Stops rendering, frees `surface` on the render thread and ends that thread. Does not
    /// wait: a draw in progress may be waiting for a drawable for up to a second, and the
    /// main thread must not wait with it. `layer` (the surface's) lives until then.
    func detach(freeing surface: OpaquePointer?, layer: CALayer?) {
        let (surface, layer) = (UncheckedBox(surface), UncheckedBox(layer))
        thread.perform { [self] in
            self.link?.invalidate()
            self.link = nil
            self.surface = nil
            if let surface = surface.value { pytty_surface_free(surface) }
            _ = layer
        }
        if ownsThread { thread.stop() }
    }

    @objc func tick(_ link: CADisplayLink) {
        // Idle until the next wake: no vsync callbacks while nothing changes.
        if !draw() { link.isPaused = true }
    }

    /// Draws the pane if it changed; whether it still needs rendering (render thread).
    private func draw() -> Bool {
        guard let surface else { return false }
        #if DEBUG || PYTTY_AUTOMATION
        return RenderStats.measure(pane: name) { pytty_surface_draw(surface) }
        #else
        return pytty_surface_draw(surface)
        #endif
    }
}

#if DEBUG || PYTTY_AUTOMATION
/// Per-tick cost of `pytty_surface_draw` on the render threads (benchmarks).
nonisolated final class RenderStats: Sendable {
    static let shared = RenderStats()
    private struct Samples {
        var cpu: [UInt64] = []
        var wall: [UInt64] = []
        var perThread: [String: Int] = [:]
        /// Time between a thread's consecutive presents while it keeps rendering: what a
        /// pane's frame rate looks like to the user.
        var interval: [UInt64] = []
        var lastTick: [String: UInt64] = [:]
    }
    private let samples = OSAllocatedUnfairLock(initialState: Samples())

    /// `pane` keys the per-pane tick counts and frame intervals.
    static func measure(pane: String, _ draw: () -> Bool) -> Bool {
        let c0 = clock_gettime_nsec_np(CLOCK_THREAD_CPUTIME_ID), w0 = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
        let more = draw()
        let cpu = clock_gettime_nsec_np(CLOCK_THREAD_CPUTIME_ID) - c0, wall = clock_gettime_nsec_np(CLOCK_UPTIME_RAW) - w0
        let thread = pane
        let end = w0 + wall
        shared.samples.withLock {
            guard $0.cpu.count < 1_000_000 else { return }
            $0.cpu.append(cpu)
            $0.wall.append(wall)
            $0.perThread[thread, default: 0] += 1
            // Only consecutive busy ticks count; an idle pane pauses its link.
            if let last = $0.lastTick[thread], end - last < 500_000_000 { $0.interval.append(end - last) }
            $0.lastTick[thread] = more ? end : nil
        }
        return more
    }

    /// Summary since the last call (ticks, CPU and wall time percentiles in ms), then resets.
    func takeSummary() -> String {
        let taken = samples.withLock { s in
            defer { s = Samples() }
            return s
        }
        let (cpu, wall, perThread, interval) = (taken.cpu, taken.wall, taken.perThread, taken.interval)
        guard !cpu.isEmpty else { return "ticks 0" }
        func line(_ name: String, _ v: [UInt64]) -> String {
            let s = v.sorted()
            func ms(_ x: UInt64) -> String { String(format: "%.3f", Double(x) / 1e6) }
            let total = s.reduce(0, +)
            return "\(name): mean \(ms(total / UInt64(s.count))) p50 \(ms(s[s.count / 2])) "
                + "p99 \(ms(s[min(s.count - 1, s.count * 99 / 100)])) max \(ms(s.last!)) total \(ms(total))"
        }
        let threads = perThread.sorted { $0.key < $1.key }.map { "\($0.key)=\($0.value)" }.joined(separator: " ")
        return "ticks \(cpu.count) (\(threads))\n" + line("cpu", cpu) + "\n" + line("wall", wall)
            + (interval.isEmpty ? "" : "\n" + line("frame interval", interval))
    }
}
#endif

/// Carries a result back from the render thread; the semaphore orders the accesses.
nonisolated private final class ResultBox<T>: @unchecked Sendable {
    var value: T?
}

/// Moves a non-Sendable value to the render thread where only it touches it.
nonisolated private struct UncheckedBox<T>: @unchecked Sendable {
    let value: T
    init(_ value: T) { self.value = value }
}
