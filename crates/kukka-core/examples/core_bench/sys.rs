//! What the process uses, as the system counts it: physical footprint (macOS, what
//! Activity Monitor shows) or resident size (Linux), malloc's bytes in use (Rust and the
//! engine both allocate through it), threads, and context switches (each one a thread
//! waking up). `None` where a platform cannot tell.

#[derive(Clone, Copy, Debug, Default)]
pub struct Usage {
    pub footprint: Option<u64>,
    pub malloc: Option<u64>,
    pub threads: Option<u64>,
    pub switches: Option<u64>,
}

/// CPU time of the calling thread, in seconds: steadier than wall time on a busy machine.
#[cfg(unix)]
pub fn thread_cpu() -> f64 {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: the struct is writable.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    time.tv_sec as f64 + time.tv_nsec as f64 / 1e9
}

#[cfg(not(unix))]
pub fn thread_cpu() -> f64 {
    0.0
}

pub fn usage() -> Usage {
    Usage {
        footprint: footprint(),
        malloc: malloc_in_use(),
        threads: threads(),
        switches: context_switches(),
    }
}

#[cfg(target_os = "macos")]
fn footprint() -> Option<u64> {
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
    // SAFETY: the buffer is a writable rusage_info_v4, the flavor that matches it.
    let rc = unsafe {
        libc::proc_pid_rusage(
            libc::getpid(),
            libc::RUSAGE_INFO_V4,
            info.as_mut_ptr().cast(),
        )
    };
    // SAFETY: filled on success.
    (rc == 0).then(|| unsafe { info.assume_init() }.ri_phys_footprint)
}

#[cfg(target_os = "macos")]
fn malloc_in_use() -> Option<u64> {
    let mut stats = std::mem::MaybeUninit::<libc::malloc_statistics_t>::zeroed();
    // SAFETY: a null zone asks for all zones; the struct is writable.
    unsafe { libc::malloc_zone_statistics(std::ptr::null_mut(), stats.as_mut_ptr()) };
    // SAFETY: always filled.
    Some(unsafe { stats.assume_init() }.size_in_use as u64)
}

#[cfg(target_os = "macos")]
fn task_info() -> Option<libc::proc_taskinfo> {
    let mut info = std::mem::MaybeUninit::<libc::proc_taskinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_taskinfo>() as i32;
    // SAFETY: the buffer is a writable proc_taskinfo of the size passed.
    let written = unsafe {
        libc::proc_pidinfo(
            libc::getpid(),
            libc::PROC_PIDTASKINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    // SAFETY: filled when the whole size was written.
    (written == size).then(|| unsafe { info.assume_init() })
}

#[cfg(target_os = "macos")]
fn threads() -> Option<u64> {
    task_info().map(|info| info.pti_threadnum as u64)
}

#[cfg(target_os = "macos")]
fn context_switches() -> Option<u64> {
    task_info().map(|info| info.pti_csw as u64)
}

#[cfg(target_os = "linux")]
fn footprint() -> Option<u64> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    // SAFETY: sysconf has no preconditions.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    Some(pages * u64::try_from(page).ok()?)
}

#[cfg(target_os = "linux")]
fn malloc_in_use() -> Option<u64> {
    // SAFETY: mallinfo2 has no preconditions.
    let info = unsafe { libc::mallinfo2() };
    Some((info.uordblks + info.hblkhd) as u64)
}

#[cfg(target_os = "linux")]
fn threads() -> Option<u64> {
    Some(std::fs::read_dir("/proc/self/task").ok()?.count() as u64)
}

#[cfg(target_os = "linux")]
fn context_switches() -> Option<u64> {
    let mut total = 0;
    for task in std::fs::read_dir("/proc/self/task").ok()?.flatten() {
        let Ok(status) = std::fs::read_to_string(task.path().join("status")) else {
            continue;
        };
        total += status
            .lines()
            .filter(|line| line.contains("ctxt_switches"))
            .filter_map(|line| line.split_whitespace().nth(1)?.parse::<u64>().ok())
            .sum::<u64>();
    }
    Some(total)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn footprint() -> Option<u64> {
    None
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn malloc_in_use() -> Option<u64> {
    None
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn threads() -> Option<u64> {
    None
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn context_switches() -> Option<u64> {
    None
}
