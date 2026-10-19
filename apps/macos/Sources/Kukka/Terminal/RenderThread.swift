import Foundation
import KukkaCore
import QuartzCore

/// One thread with its own run loop where every pane's display link fires and frames are
/// built and rendered, so a busy main thread (menus, live resize) never delays output and
/// rendering never blocks input handling. The core renders through a thread-safe
/// `KukkaSurface`.
nonisolated final class RenderThread: Thread, @unchecked Sendable {
    static let shared: RenderThread = {
        let thread = RenderThread()
        thread.start()
        thread.ready.wait()
        return thread
    }()

    private let ready = DispatchSemaphore(value: 0)
    private var runLoop: CFRunLoop!

    private override init() {
        super.init()
        name = "kukka-render"
        qualityOfService = .userInteractive
    }

    override func main() {
        runLoop = CFRunLoopGetCurrent()
        // A run loop exits without sources; this port keeps it alive.
        RunLoop.current.add(NSMachPort(), forMode: .default)
        ready.signal()
        while true { RunLoop.current.run(mode: .default, before: .distantFuture) }
    }

    /// Runs `block` on the render thread.
    func perform(_ block: @escaping @Sendable () -> Void) {
        CFRunLoopPerformBlock(runLoop, CFRunLoopMode.defaultMode.rawValue, block)
        CFRunLoopWakeUp(runLoop)
    }

    /// Runs `block` on the render thread and waits for it (teardown).
    func performAndWait(_ block: @escaping @Sendable () -> Void) {
        let done = DispatchSemaphore(value: 0)
        perform {
            block()
            done.signal()
        }
        done.wait()
    }
}

/// A pane's display link and surface as the render thread sees them. Every field is only
/// touched on the render thread.
nonisolated final class PaneRenderer: NSObject, @unchecked Sendable {
    private var link: CADisplayLink?
    private var surface: OpaquePointer?

    /// Schedules `link` (created from the view on the main thread) on the render thread.
    func attach(_ link: CADisplayLink) {
        let link = UncheckedBox(link)
        RenderThread.shared.perform { [self] in
            self.link = link.value
            link.value.add(to: .current, forMode: .default)
        }
    }

    func setSurface(_ surface: OpaquePointer?) {
        let surface = UncheckedBox(surface)
        RenderThread.shared.perform { [self] in
            self.surface = surface.value
            self.link?.isPaused = false
        }
    }

    /// New output or a resize: render on the next refresh.
    func wake() {
        RenderThread.shared.perform { [self] in self.link?.isPaused = false }
    }

    /// Stops rendering; once this returns the surface may be freed.
    func detach() {
        RenderThread.shared.performAndWait { [self] in
            self.link?.invalidate()
            self.link = nil
            self.surface = nil
        }
    }

    @objc func tick(_ link: CADisplayLink) {
        // Idle until the next wake: no vsync callbacks while nothing changes.
        guard let surface, kukka_surface_draw(surface) else {
            link.isPaused = true
            return
        }
    }
}

/// Moves a non-Sendable value to the render thread where only it touches it.
nonisolated private struct UncheckedBox<T>: @unchecked Sendable {
    let value: T
    init(_ value: T) { self.value = value }
}
