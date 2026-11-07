import Foundation

/// Launch milestones for the `launch:` automation step (docs/performance.md), on the
/// `CLOCK_UPTIME_RAW` clock the renderer's timings use. Records nothing outside automation
/// builds; only the first mark of each name counts.
enum LaunchTrace {
    #if DEBUG || KUKKA_AUTOMATION
    private(set) static var marks: [(name: String, ns: UInt64)] = []
    #endif

    static func mark(_ name: String) {
        #if DEBUG || KUKKA_AUTOMATION
        guard !marks.contains(where: { $0.name == name }) else { return }
        marks.append((name, clock_gettime_nsec_np(CLOCK_UPTIME_RAW)))
        #endif
    }

    #if DEBUG || KUKKA_AUTOMATION
    /// When the kernel started this process, on the same clock (the wall-clock start time
    /// from `sysctl`, moved over by the current offset between the two clocks).
    static var processStart: UInt64? {
        var info = kinfo_proc()
        var size = MemoryLayout<kinfo_proc>.stride
        var mib: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_PID, getpid()]
        guard sysctl(&mib, 4, &info, &size, nil, 0) == 0 else { return nil }
        let start = info.kp_proc.p_un.__p_starttime
        let wall = UInt64(start.tv_sec) * 1_000_000_000 + UInt64(start.tv_usec) * 1000
        let offset = clock_gettime_nsec_np(CLOCK_REALTIME) - clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
        return wall - offset
    }
    #endif
}
