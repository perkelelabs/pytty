//! Always-on, low-overhead runtime diagnostics for freezes, slowdowns, CPU wakeups,
//! and memory usage.
//!
//! Hot-path timing uses lock-free atomics; the ring buffer and capped on-disk log
//! (`<state_dir>/diagnostics.log`) are only touched when an operation stalls (>= 50 ms
//! in memory, >= 100 ms on disk). Frontends can also drive a lightweight UI-thread
//! watchdog that inspects the lock-free [`active_ui_phase`] without waiting for the UI
//! thread.

use std::collections::{HashMap, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::Config;
use crate::layout::PaneId;

/// Operations slower than this are recorded in the in-memory stall ring buffer.
pub const STALL_THRESHOLD_MS: u64 = 50;
/// Operations slower than this (and all watchdog stalls) are appended to `diagnostics.log`.
pub const LOG_THRESHOLD_MS: u64 = 100;
/// Maximum number of recent stall events kept in memory.
const MAX_STALL_EVENTS: usize = 128;
/// Maximum size of `<state_dir>/diagnostics.log` before it is trimmed to the newer half.
const MAX_LOG_BYTES: u64 = 512 * 1024;
/// Name of the persistent stall log inside [`Config::state_dir`].
const LOG_FILE_NAME: &str = "diagnostics.log";

/// Tracked runtime operations. Fixed enum so hot-path updates index a static array with
/// zero hashing or locking.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Op {
    VtResize = 0,
    VtLockWait = 1,
    SessionFillFrame = 2,
    PtyForeground = 3,
    UiPump = 4,
    UiRenderFrame = 5,
    UiGpuRender = 6,
    UiA11yUpdate = 7,
    UiWatchdog = 8,
    ResumeCheck = 9,
}

impl Op {
    pub const ALL: [Self; 10] = [
        Self::VtResize,
        Self::VtLockWait,
        Self::SessionFillFrame,
        Self::PtyForeground,
        Self::UiPump,
        Self::UiRenderFrame,
        Self::UiGpuRender,
        Self::UiA11yUpdate,
        Self::UiWatchdog,
        Self::ResumeCheck,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::VtResize => "vt.resize",
            Self::VtLockWait => "vt.lock_wait",
            Self::SessionFillFrame => "session.fill_frame",
            Self::PtyForeground => "pty.foreground_process",
            Self::UiPump => "ui.pump",
            Self::UiRenderFrame => "ui.render_frame",
            Self::UiGpuRender => "ui.gpu_render",
            Self::UiA11yUpdate => "ui.a11y_update",
            Self::UiWatchdog => "ui.watchdog",
            Self::ResumeCheck => "session.resume_check",
        }
    }

    fn from_u8(raw: u8) -> Option<Self> {
        Self::ALL.get(usize::from(raw)).copied()
    }
}

const NO_PHASE: u8 = u8::MAX;

#[derive(Default)]
struct OpCounters {
    count: AtomicU64,
    total_us: AtomicU64,
    max_us: AtomicU64,
    over_16ms: AtomicU64,
    over_50ms: AtomicU64,
    over_200ms: AtomicU64,
}

impl OpCounters {
    fn record(&self, us: u64) {
        self.count.fetch_add(1, Ordering::Relaxed);
        self.total_us.fetch_add(us, Ordering::Relaxed);
        update_max(&self.max_us, us);
        if us >= 16_000 {
            self.over_16ms.fetch_add(1, Ordering::Relaxed);
        }
        if us >= 50_000 {
            self.over_50ms.fetch_add(1, Ordering::Relaxed);
        }
        if us >= 200_000 {
            self.over_200ms.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn snapshot(&self, op: Op) -> OpSnapshot {
        let count = self.count.load(Ordering::Relaxed);
        let total_us = self.total_us.load(Ordering::Relaxed);
        OpSnapshot {
            name: op.as_str().to_owned(),
            count,
            total_ms: total_us as f64 / 1000.0,
            avg_ms: if count > 0 {
                (total_us as f64 / count as f64) / 1000.0
            } else {
                0.0
            },
            max_ms: self.max_us.load(Ordering::Relaxed) as f64 / 1000.0,
            over_16ms: self.over_16ms.load(Ordering::Relaxed),
            over_50ms: self.over_50ms.load(Ordering::Relaxed),
            over_200ms: self.over_200ms.load(Ordering::Relaxed),
        }
    }

    fn reset(&self) {
        self.count.store(0, Ordering::Relaxed);
        self.total_us.store(0, Ordering::Relaxed);
        self.max_us.store(0, Ordering::Relaxed);
        self.over_16ms.store(0, Ordering::Relaxed);
        self.over_50ms.store(0, Ordering::Relaxed);
        self.over_200ms.store(0, Ordering::Relaxed);
    }
}

fn update_max(slot: &AtomicU64, value: u64) {
    let mut cur = slot.load(Ordering::Relaxed);
    while value > cur {
        match slot.compare_exchange_weak(cur, value, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(actual) => cur = actual,
        }
    }
}

/// Lock-free tracker for whatever the UI thread is currently executing. Only one thread
/// at a time writes it: the thread that entered the outermost phase, until that phase
/// ends. The phases that other threads enter in that time (quit workers that ask for the
/// foreground process) do not show, so they cannot hide the phase of the UI thread or
/// stay in the slot after they end.
struct PhaseSlot {
    /// The [`thread_token`] of the thread that writes the slot, 0 when there is none.
    owner: AtomicU64,
    op: AtomicU8,
    pane: AtomicU64,
    started_us: AtomicU64,
}

/// A number of the calling thread: unique in the process and never 0.
fn thread_token() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    thread_local!(static TOKEN: u64 = NEXT.fetch_add(1, Ordering::Relaxed));
    TOKEN.with(|token| *token)
}

impl Default for PhaseSlot {
    fn default() -> Self {
        Self {
            owner: AtomicU64::new(0),
            op: AtomicU8::new(NO_PHASE),
            pane: AtomicU64::new(0),
            started_us: AtomicU64::new(0),
        }
    }
}

/// Per-pane frontend renderer counters reported by the UI thread.
#[derive(Clone, Copy, Debug, Default)]
pub struct PaneRenderMetrics {
    pub frames: u64,
    pub total_frame_us: u64,
    pub max_frame_us: u64,
    pub total_gpu_us: u64,
    pub max_gpu_us: u64,
    pub dmabuf: bool,
    pub gpu_bytes: u64,
    pub last_frame_uptime_ms: u64,
}

struct Registry {
    started: Instant,
    ops: [OpCounters; Op::ALL.len()],
    phase: PhaseSlot,
    stalls: Mutex<VecDeque<StallEvent>>,
    pane_renders: Mutex<HashMap<u64, PaneRenderMetrics>>,
    log_lock: Mutex<()>,
}

impl Registry {
    fn new() -> Self {
        Self {
            started: Instant::now(),
            ops: std::array::from_fn(|_| OpCounters::default()),
            phase: PhaseSlot::default(),
            stalls: Mutex::new(VecDeque::with_capacity(MAX_STALL_EVENTS)),
            pane_renders: Mutex::new(HashMap::new()),
            log_lock: Mutex::new(()),
        }
    }

    fn uptime_us(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_micros()).unwrap_or(u64::MAX)
    }

    fn uptime_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

static REGISTRY: OnceLock<Registry> = OnceLock::new();

fn registry() -> &'static Registry {
    REGISTRY.get_or_init(Registry::new)
}

/// Summary counters for one tracked operation.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct OpSnapshot {
    pub name: String,
    pub count: u64,
    pub total_ms: f64,
    pub avg_ms: f64,
    pub max_ms: f64,
    pub over_16ms: u64,
    pub over_50ms: u64,
    pub over_200ms: u64,
}

/// One slow operation or UI stall event.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct StallEvent {
    pub unix_ms: u64,
    pub uptime_ms: u64,
    pub op: String,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane: Option<u64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

/// What the UI thread is currently executing (captured lock-free).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ActivePhase {
    pub op: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane: Option<u64>,
    pub elapsed_ms: u64,
}

/// Process-level memory, thread, and CPU counters.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct ProcessMetrics {
    pub pid: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rss_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vm_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threads: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_user_secs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_sys_secs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voluntary_ctx_switches: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub involuntary_ctx_switches: Option<u64>,
}

impl ProcessMetrics {
    pub fn capture() -> Self {
        #[cfg_attr(
            not(target_os = "linux"),
            allow(unused_mut, reason = "only Linux fills in more")
        )]
        let mut metrics = Self {
            pid: std::process::id(),
            ..Self::default()
        };
        #[cfg(target_os = "linux")]
        metrics.fill_linux();
        metrics
    }

    #[cfg(target_os = "linux")]
    fn fill_linux(&mut self) {
        if let Ok(status) = fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("VmRSS:") {
                    self.rss_bytes = parse_proc_kb(rest);
                } else if let Some(rest) = line.strip_prefix("VmSize:") {
                    self.vm_bytes = parse_proc_kb(rest);
                } else if let Some(rest) = line.strip_prefix("Threads:") {
                    self.threads = rest.trim().parse().ok();
                } else if let Some(rest) = line.strip_prefix("voluntary_ctxt_switches:") {
                    self.voluntary_ctx_switches = rest.trim().parse().ok();
                } else if let Some(rest) = line.strip_prefix("nonvoluntary_ctxt_switches:") {
                    self.involuntary_ctx_switches = rest.trim().parse().ok();
                }
            }
        }
        if let Ok(stat) = fs::read_to_string("/proc/self/stat")
            && let Some((_, rest)) = stat.rsplit_once(") ")
        {
            let fields: Vec<&str> = rest.split_whitespace().collect();
            // After ") ", field 0 is state (field 3 overall); utime is field 14 (idx 11),
            // stime is field 15 (idx 12). On Linux `_SC_CLK_TCK` is ABI-fixed at 2.
            unsafe extern "C" {
                fn sysconf(name: std::ffi::c_int) -> std::ffi::c_long;
            }
            const SC_CLK_TCK: std::ffi::c_int = 2;
            let ticks = unsafe { sysconf(SC_CLK_TCK) };
            if ticks > 0
                && let (Some(u), Some(s)) = (
                    fields.get(11).and_then(|v| v.parse::<u64>().ok()),
                    fields.get(12).and_then(|v| v.parse::<u64>().ok()),
                )
            {
                let hz = ticks as f64;
                self.cpu_user_secs = Some(u as f64 / hz);
                self.cpu_sys_secs = Some(s as f64 / hz);
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn parse_proc_kb(field: &str) -> Option<u64> {
    let kb: u64 = field.split_whitespace().next()?.parse().ok()?;
    Some(kb.saturating_mul(1024))
}

/// Per-pane runtime resource and rendering metrics.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct PaneDiagnostics {
    pub id: u64,
    pub title: String,
    pub cols: u16,
    pub rows: u16,
    pub alt_screen: bool,
    pub timestamps: bool,
    pub scrollback_rows: u64,
    pub total_rows: u64,
    pub line_times_runs: usize,
    pub prompt_marks: usize,
    pub trigger_highlights: usize,
    pub output_bytes: u64,
    pub output_chunks: u64,
    pub wakeups: u64,
    pub last_resize_ms: f64,
    pub max_resize_ms: f64,
    pub frames: u64,
    pub avg_frame_ms: f64,
    pub max_frame_ms: f64,
    pub avg_gpu_ms: f64,
    pub max_gpu_ms: f64,
    pub dmabuf: bool,
    pub gpu_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_frame_ago_ms: Option<u64>,
}

/// Complete diagnostics report returned by `Workspace::diagnostics` and `kukka diagnostics`.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct DiagnosticsSnapshot {
    pub uptime_ms: u64,
    pub process: ProcessMetrics,
    pub window_count: usize,
    pub tab_count: usize,
    pub pane_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_ui_phase: Option<ActivePhase>,
    pub ops: Vec<OpSnapshot>,
    pub recent_stalls: Vec<StallEvent>,
    pub panes: Vec<PaneDiagnostics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_path: Option<String>,
}

/// RAII guard that marks what the UI thread is doing while alive so the watchdog can
/// pinpoint what stalled even before the operation returns.
pub struct UiPhaseGuard {
    /// What the drop puts back; `None` when another thread writes the slot.
    prev: Option<PrevPhase>,
}

struct PrevPhase {
    op: u8,
    pane: u64,
    started_us: u64,
    /// The outermost phase of its thread: the drop also frees the slot.
    outermost: bool,
}

impl Drop for UiPhaseGuard {
    fn drop(&mut self) {
        let Some(prev) = &self.prev else {
            return;
        };
        let phase = &registry().phase;
        phase.pane.store(prev.pane, Ordering::Relaxed);
        phase.started_us.store(prev.started_us, Ordering::Relaxed);
        phase.op.store(prev.op, Ordering::Release);
        if prev.outermost {
            phase.owner.store(0, Ordering::Release);
        }
    }
}

/// Mark the UI thread as executing `op` (optionally for `pane`) until the guard drops.
/// While another thread owns the slot, this changes nothing (see [`PhaseSlot`]).
pub fn enter_ui_phase(op: Op, pane: Option<PaneId>) -> UiPhaseGuard {
    let reg = registry();
    let me = thread_token();
    let claimed = reg
        .phase
        .owner
        .compare_exchange(0, me, Ordering::Acquire, Ordering::Relaxed);
    let outermost = match claimed {
        Ok(_) => true,
        Err(owner) if owner == me => false,
        Err(_) => return UiPhaseGuard { prev: None },
    };
    let prev = PrevPhase {
        op: reg.phase.op.load(Ordering::Relaxed),
        pane: reg.phase.pane.load(Ordering::Relaxed),
        started_us: reg.phase.started_us.load(Ordering::Relaxed),
        outermost,
    };
    let now_us = reg.uptime_us();
    reg.phase
        .pane
        .store(pane.map_or(0, PaneId::get), Ordering::Relaxed);
    reg.phase.started_us.store(now_us, Ordering::Relaxed);
    reg.phase.op.store(op as u8, Ordering::Release);
    UiPhaseGuard { prev: Some(prev) }
}

/// Inspect what the UI thread is currently doing (safe and lock-free from any thread).
pub fn active_ui_phase() -> Option<ActivePhase> {
    let reg = registry();
    let op_raw = reg.phase.op.load(Ordering::Acquire);
    let op = Op::from_u8(op_raw)?;
    let started_us = reg.phase.started_us.load(Ordering::Relaxed);
    let pane_raw = reg.phase.pane.load(Ordering::Relaxed);
    let now_us = reg.uptime_us();
    Some(ActivePhase {
        op: op.as_str().to_owned(),
        pane: (pane_raw != 0).then_some(pane_raw),
        elapsed_ms: now_us.saturating_sub(started_us) / 1000,
    })
}

/// Record the duration of `op`. When it exceeds [`STALL_THRESHOLD_MS`], `detail` is
/// evaluated lazily and the stall is stored in the ring buffer (and logged when severe).
pub fn record_op(
    op: Op,
    duration: Duration,
    pane: Option<PaneId>,
    detail: impl FnOnce() -> String,
) {
    let us = u64::try_from(duration.as_micros()).unwrap_or(u64::MAX);
    let reg = registry();
    reg.ops[op as usize].record(us);
    let ms = us / 1000;
    if ms >= STALL_THRESHOLD_MS || op == Op::UiWatchdog {
        let event = StallEvent {
            unix_ms: now_unix_ms(),
            uptime_ms: reg.uptime_ms(),
            op: op.as_str().to_owned(),
            duration_ms: ms,
            pane: pane.map(PaneId::get),
            detail: detail(),
        };
        push_stall(reg, event);
    }
}

/// Record a UI-thread watchdog stall observed from a background thread while the main
/// loop was unresponsive.
pub fn record_watchdog_stall(duration: Duration) {
    let phase = active_ui_phase();
    let pane = phase.as_ref().and_then(|p| p.pane).map(PaneId::from_raw);
    let detail = match phase {
        Some(p) => format!("stuck in {} ({}ms)", p.op, p.elapsed_ms),
        None => "main loop blocked outside instrumented phase".to_owned(),
    };
    record_op(Op::UiWatchdog, duration, pane, || detail);
}

/// Record one rendered frame of `pane` from a frontend.
pub fn record_pane_render(
    pane: PaneId,
    frame_duration: Duration,
    gpu_duration: Duration,
    dmabuf: bool,
    gpu_bytes: u64,
) {
    let frame_us = u64::try_from(frame_duration.as_micros()).unwrap_or(u64::MAX);
    let gpu_us = u64::try_from(gpu_duration.as_micros()).unwrap_or(u64::MAX);
    let reg = registry();
    let now_ms = reg.uptime_ms();
    let mut map = reg.pane_renders.lock();
    let entry = map.entry(pane.get()).or_default();
    entry.frames += 1;
    entry.total_frame_us = entry.total_frame_us.saturating_add(frame_us);
    entry.max_frame_us = entry.max_frame_us.max(frame_us);
    entry.total_gpu_us = entry.total_gpu_us.saturating_add(gpu_us);
    entry.max_gpu_us = entry.max_gpu_us.max(gpu_us);
    entry.dmabuf = dmabuf;
    entry.gpu_bytes = gpu_bytes;
    entry.last_frame_uptime_ms = now_ms;
}

/// Drop frontend render counters for a closed pane.
pub fn forget_pane(pane: PaneId) {
    registry().pane_renders.lock().remove(&pane.get());
}

/// Read frontend render counters for `pane`.
pub(crate) fn pane_render_metrics(pane: PaneId) -> Option<PaneRenderMetrics> {
    registry().pane_renders.lock().get(&pane.get()).copied()
}

/// Snapshot global operation counters, stalls, uptime, and process metrics.
pub(crate) fn global_snapshot() -> (
    u64,
    ProcessMetrics,
    Option<ActivePhase>,
    Vec<OpSnapshot>,
    Vec<StallEvent>,
    Option<String>,
) {
    let reg = registry();
    let ops = Op::ALL
        .iter()
        .map(|&op| reg.ops[op as usize].snapshot(op))
        .collect();
    let stalls = reg.stalls.lock().iter().cloned().collect();
    let log = log_path().map(|p| p.display().to_string());
    (
        reg.uptime_ms(),
        ProcessMetrics::capture(),
        active_ui_phase(),
        ops,
        stalls,
        log,
    )
}

/// Reset operation counters, stall ring buffer, and per-pane render counters.
pub fn reset() {
    let reg = registry();
    for counters in &reg.ops {
        counters.reset();
    }
    reg.stalls.lock().clear();
    for entry in reg.pane_renders.lock().values_mut() {
        entry.frames = 0;
        entry.total_frame_us = 0;
        entry.max_frame_us = 0;
        entry.total_gpu_us = 0;
        entry.max_gpu_us = 0;
    }
}

/// Path to the persistent stall log (`<state_dir>/diagnostics.log`).
pub fn log_path() -> Option<PathBuf> {
    Some(Config::state_dir()?.join(LOG_FILE_NAME))
}

/// Read up to the last `max_lines` lines of `diagnostics.log` (for CLI fallback when the
/// app is frozen or stopped).
pub fn read_recent_log(max_lines: usize) -> Option<String> {
    let path = log_path()?;
    let text = fs::read_to_string(path).ok()?;
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    Some(lines[start..].join("\n"))
}

fn push_stall(reg: &Registry, event: StallEvent) {
    let severe = event.duration_ms >= LOG_THRESHOLD_MS || event.op == Op::UiWatchdog.as_str();
    let line = format_stall_line(&event);
    {
        let mut stalls = reg.stalls.lock();
        if stalls.len() >= MAX_STALL_EVENTS {
            stalls.pop_front();
        }
        stalls.push_back(event);
    }
    if severe {
        log::warn!("stall: {line}");
        append_log_line(reg, &line);
    }
}

fn format_stall_line(event: &StallEvent) -> String {
    let pane = event
        .pane
        .map_or_else(String::new, |p| format!(" pane={p}"));
    let detail = if event.detail.is_empty() {
        String::new()
    } else {
        format!(" {}", event.detail)
    };
    format!(
        "unix_ms={} uptime_ms={} op={} dur_ms={}{}{}",
        event.unix_ms, event.uptime_ms, event.op, event.duration_ms, pane, detail
    )
}

fn append_log_line(reg: &Registry, line: &str) {
    // Avoid writing to the user's real state dir during unit tests.
    if cfg!(test) {
        return;
    }
    let Some(path) = log_path() else {
        return;
    };
    let _guard = reg.log_lock.lock();
    if let Some(parent) = path.parent() {
        let _ = crate::config::create_private_dir(parent);
    }
    if let Ok(meta) = fs::metadata(&path)
        && meta.len() >= MAX_LOG_BYTES
        && let Ok(existing) = fs::read_to_string(&path)
    {
        // Keep roughly the newer half on line boundaries.
        let half = existing.len() / 2;
        let cut = existing[half..]
            .find('\n')
            .map_or(existing.len(), |i| half + i + 1);
        let _ = fs::write(&path, &existing[cut..]);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "{line}");
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread::Scope;

    use super::*;

    /// The tests that enter phases, one at a time: the slot is global.
    static PHASE_TESTS: Mutex<()> = Mutex::new(());

    /// Enters the phase of a quit worker on a thread of its own. The returned function ends
    /// the phase and waits for the thread.
    fn phase_on_other_thread<'scope>(
        scope: &'scope Scope<'scope, '_>,
        pane: u64,
    ) -> impl FnOnce() + 'scope {
        let (entered, wait_entered) = mpsc::channel();
        let (leave, wait_leave) = mpsc::channel::<()>();
        let thread = scope.spawn(move || {
            let _phase = enter_ui_phase(Op::PtyForeground, Some(PaneId::from_raw(pane)));
            entered.send(()).unwrap();
            let _ = wait_leave.recv();
        });
        wait_entered.recv().unwrap();
        move || {
            leave.send(()).unwrap();
            thread.join().unwrap();
        }
    }

    #[test]
    fn a_phase_of_another_thread_does_not_change_the_ui_phase() {
        let _serial = PHASE_TESTS.lock();
        let _ui = enter_ui_phase(Op::UiPump, None);
        std::thread::scope(|scope| {
            let worker = phase_on_other_thread(scope, 1);
            assert_eq!(active_ui_phase().unwrap().op, "ui.pump");
            worker();
        });
        assert_eq!(active_ui_phase().unwrap().op, "ui.pump");
    }

    #[test]
    fn overlapping_phases_of_other_threads_leave_no_phase() {
        let _serial = PHASE_TESTS.lock();
        std::thread::scope(|scope| {
            let first = phase_on_other_thread(scope, 1);
            let second = phase_on_other_thread(scope, 2);
            first();
            second();
        });
        assert_eq!(active_ui_phase(), None);
    }

    #[test]
    fn phase_guard_tracks_and_restores_nested_phases() {
        let _serial = PHASE_TESTS.lock();
        assert!(active_ui_phase().is_none());
        {
            let _outer = enter_ui_phase(Op::UiRenderFrame, Some(PaneId::from_raw(7)));
            let p = active_ui_phase().expect("outer phase active");
            assert_eq!(p.op, "ui.render_frame");
            assert_eq!(p.pane, Some(7));
            {
                let _inner = enter_ui_phase(Op::UiGpuRender, Some(PaneId::from_raw(7)));
                let p = active_ui_phase().expect("inner phase active");
                assert_eq!(p.op, "ui.gpu_render");
                assert_eq!(p.pane, Some(7));
            }
            let p = active_ui_phase().expect("outer restored");
            assert_eq!(p.op, "ui.render_frame");
        }
        assert!(active_ui_phase().is_none());
    }

    #[test]
    fn records_operation_counts_and_stalls() {
        reset();
        record_op(Op::VtResize, Duration::from_millis(5), None, || {
            "fast".into()
        });
        record_op(
            Op::VtResize,
            Duration::from_millis(75),
            Some(PaneId::from_raw(3)),
            || "100x40->90x40".into(),
        );
        let (_, _, _, ops, stalls, _) = global_snapshot();
        let resize = ops.iter().find(|o| o.name == "vt.resize").unwrap();
        assert_eq!(resize.count, 2);
        assert_eq!(resize.over_50ms, 1);
        assert_eq!(resize.over_200ms, 0);
        assert_eq!(stalls.len(), 1);
        assert_eq!(stalls[0].op, "vt.resize");
        assert_eq!(stalls[0].pane, Some(3));
        assert_eq!(stalls[0].detail, "100x40->90x40");
    }

    #[test]
    fn captures_process_metrics() {
        let m = ProcessMetrics::capture();
        assert!(m.pid > 0);
        #[cfg(target_os = "linux")]
        {
            assert!(m.rss_bytes.unwrap_or(0) > 0);
            assert!(m.threads.unwrap_or(0) >= 1);
        }
    }
}
