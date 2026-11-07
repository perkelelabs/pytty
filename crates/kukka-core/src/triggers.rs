//! Triggers at run time. The reader thread copies every piece of PTY output into a bounded
//! buffer (a memcpy under a lock the worker only holds to swap buffers, so it never waits);
//! a worker thread per session turns the bytes back into lines itself ([`stream`]) and
//! matches every line with one `RegexSet` over all triggers, then only the matching
//! triggers' regexes for their captures. So triggers see every line, also during floods,
//! without the terminal lock.
//!
//! Notifications, sent text and user variables act from the stream alone. Highlights and
//! marks need a place on the screen: they are collected and placed together, at most once
//! per [`PLACE_PACE`] while output flows. The worker counts the screen rows the lines take,
//! so it knows how far above the cursor a match is, also long after it scrolled by; the
//! match is looked for there, then around there, then (when a program moved the cursor
//! itself) in the last [`PLACE_ROWS`] rows. Matches not found are counted in
//! [`TriggerStats::unplaced`].
//!
//! If the worker falls more than [`BUFFER_BYTES`] behind, further output is not matched and
//! counted in [`TriggerStats::lost_bytes`]; output itself is never held up.

mod stream;

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use kukka_vt::{ScreenLine, Vt};
use parking_lot::{Condvar, Mutex, MutexGuard};
use regex::RegexSet;

use crate::config::{Trigger, TriggerAction};
use stream::LineStream;

/// Output waiting for the worker, at most; more is not matched (and counted).
pub const BUFFER_BYTES: usize = 32 << 20;

/// Highlights and marks are placed on the screen at most once per this long.
pub const PLACE_PACE: Duration = Duration::from_millis(20);

/// How far up the screen a match is looked for when it is not where it was counted to be.
pub const PLACE_ROWS: u64 = 500;

/// How many rows off from where it was counted to be a match is looked for.
const WINDOW_ROWS: u64 = 16;

/// Matches waiting to be placed, at most; older ones are dropped (and counted).
const MAX_PENDING_PLACEMENTS: usize = 1_000;

/// While output flows, the worker takes what came every this long.
const POLL: Duration = Duration::from_millis(4);

/// After output pauses this long, the unfinished line (a prompt such as `Password:`) is
/// matched by instant triggers.
pub const INSTANT_DELAY: Duration = Duration::from_millis(30);

/// What triggers did, for diagnostics and tests.
#[derive(Debug, Default)]
pub struct TriggerStats {
    /// Lines matched against the triggers.
    pub lines: AtomicU64,
    /// Trigger actions run.
    pub fired: AtomicU64,
    /// Output bytes not matched because the worker fell too far behind.
    pub lost_bytes: AtomicU64,
    /// Highlights and marks whose line had left the screen before they could be placed.
    pub unplaced: AtomicU64,
}

/// A trigger's effect outside the terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Effect {
    Notify {
        body: String,
    },
    Send(Vec<u8>),
    UserVar {
        name: String,
        value: String,
    },
    /// Highlights or marks changed: redraw.
    Redraw,
}

/// What the worker needs from the session.
pub(crate) trait Host: Send + Sync + 'static {
    fn vt(&self) -> &Mutex<Vt>;
    fn apply(&self, effects: Vec<Effect>);
    fn closed(&self) -> bool;
}

/// The triggers of a session and their regex set.
struct Compiled {
    triggers: Arc<[Trigger]>,
    set: RegexSet,
    any_instant: bool,
}

impl Compiled {
    fn new(triggers: Arc<[Trigger]>) -> Option<Self> {
        if triggers.is_empty() {
            return None;
        }
        // The regexes compiled once already; this cannot fail for them.
        let set = RegexSet::new(triggers.iter().map(|t| t.regex.as_str())).ok()?;
        let any_instant = triggers.iter().any(|t| t.instant);
        Some(Self {
            triggers,
            set,
            any_instant,
        })
    }
}

/// A highlight or mark to place on the screen.
struct Placement {
    trigger: usize,
    /// The matched text, to find the same match on the screen.
    text: String,
    /// [`Worker::rows`] when its line started.
    row: u64,
}

/// Per-session trigger state shared by the session, its reader and the worker.
pub(crate) struct Triggers {
    compiled: Mutex<Option<Arc<Compiled>>>,
    /// Output the worker has not taken yet.
    buffer: Mutex<Vec<u8>>,
    wake: Condvar,
    /// Output is collected: triggers are configured, or not decided yet (a new session's
    /// first output arrives before its triggers are set).
    active: AtomicBool,
    started: AtomicBool,
    /// The worker waits to be woken (no output lately).
    idle: AtomicBool,
    /// The session closed: the worker ends.
    stopped: AtomicBool,
    pub(crate) stats: TriggerStats,
}

impl Default for Triggers {
    fn default() -> Self {
        Self {
            compiled: Mutex::new(None),
            buffer: Mutex::new(Vec::new()),
            wake: Condvar::new(),
            active: AtomicBool::new(true),
            started: AtomicBool::new(false),
            idle: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            stats: TriggerStats::default(),
        }
    }
}

impl Triggers {
    /// Called by the reader with every piece of output: a copy, never a wait.
    pub(crate) fn output(&self, bytes: &[u8]) {
        if bytes.is_empty() || !self.active.load(Ordering::Acquire) {
            return;
        }
        let mut buffer = self.buffer.lock();
        if buffer.len() + bytes.len() > BUFFER_BYTES {
            self.stats
                .lost_bytes
                .fetch_add(bytes.len() as u64, Ordering::Relaxed);
            return;
        }
        buffer.extend_from_slice(bytes);
        drop(buffer);
        if self.idle.swap(false, Ordering::AcqRel) {
            self.wake.notify_one();
        }
    }

    /// Replace the triggers; starts the worker the first time there are some.
    pub(crate) fn set<H: Host>(
        self: &Arc<Self>,
        triggers: Arc<[Trigger]>,
        host: Weak<H>,
        input: &Sender<Vec<u8>>,
    ) {
        let compiled = Compiled::new(triggers).map(Arc::new);
        let active = compiled.is_some();
        *self.compiled.lock() = compiled;
        self.active.store(active, Ordering::Release);
        if !active {
            let mut buffer = self.buffer.lock();
            buffer.clear();
            buffer.shrink_to_fit();
        } else if !self.started.swap(true, Ordering::AcqRel) {
            let state = self.clone();
            let input = input.clone();
            let spawned = std::thread::Builder::new()
                .name("kukka-triggers".into())
                .spawn(move || state.run(&host, &input));
            if spawned.is_err() {
                self.started.store(false, Ordering::Release);
            }
        }
        // Let the worker see the change (and stop waiting on a closed session).
        self.wake.notify_one();
    }

    /// The session closed: end the worker (it sleeps until output or this).
    pub(crate) fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        // Under the lock the worker checks and waits under: it cannot miss this.
        let _buffer = self.buffer.lock();
        self.wake.notify_one();
    }

    fn run<H: Host>(&self, host: &Weak<H>, input: &Sender<Vec<u8>>) {
        let mut worker = Worker::default();
        let mut data = Vec::new();
        // While output flows the worker looks for more every POLL instead of being woken
        // for each read, which would cost the reader more than the copy.
        let mut flowing = false;
        let mut last_output = Instant::now();
        loop {
            {
                let mut buffer = self.buffer.lock();
                if buffer.is_empty() && !self.stopped.load(Ordering::Acquire) {
                    if flowing {
                        self.wake.wait_for(&mut buffer, POLL);
                    } else {
                        // Asleep until output (or the session closes): no timer unless an
                        // instant trigger waits for output to pause.
                        self.idle.store(true, Ordering::Release);
                        if worker.instant_due {
                            let timeout = INSTANT_DELAY.saturating_sub(last_output.elapsed());
                            self.wake.wait_for(&mut buffer, timeout);
                        } else {
                            self.wake.wait(&mut buffer);
                        }
                        self.idle.store(false, Ordering::Release);
                    }
                }
                // Take the output, leaving the emptied buffer of last time for the reader.
                data.clear();
                std::mem::swap(&mut *buffer, &mut data);
            }
            let Some(host) = host.upgrade() else { return };
            if host.closed() || self.stopped.load(Ordering::Acquire) {
                return;
            }
            let Some(compiled) = self.compiled.lock().clone() else {
                worker = Worker::default();
                continue;
            };
            let mut effects = Vec::new();
            flowing = !data.is_empty();
            if flowing {
                last_output = Instant::now();
                worker.feed(self, &*host, &compiled, &data, &mut effects);
            } else if worker.instant_due && last_output.elapsed() >= INSTANT_DELAY {
                worker.instant(self, &compiled, &mut effects);
            }
            if !worker.placements.is_empty()
                && (!flowing || worker.last_place.elapsed() >= PLACE_PACE)
            {
                worker.place(self, &*host, &compiled, 0, &mut effects);
            }
            effects.retain(|effect| match effect {
                Effect::Send(bytes) => {
                    let _ = input.send(bytes.clone());
                    false
                }
                _ => true,
            });
            if !effects.is_empty() {
                host.apply(effects);
            }
        }
    }
}

/// The worker's own state.
struct Worker {
    stream: LineStream,
    /// Screen rows the lines so far took, and the width that is counted for.
    rows: u64,
    cols: u16,
    placements: VecDeque<Placement>,
    last_place: Instant,
    /// Output came since the unfinished line was looked at.
    instant_due: bool,
    /// Instant triggers that fired on the unfinished line: not again when it completes.
    instant_fired: Vec<usize>,
}

impl Default for Worker {
    fn default() -> Self {
        Self {
            stream: LineStream::default(),
            rows: 0,
            cols: 0,
            placements: VecDeque::new(),
            last_place: Instant::now(),
            instant_due: false,
            instant_fired: Vec::new(),
        }
    }
}

impl Worker {
    fn feed<H: Host>(
        &mut self,
        triggers: &Triggers,
        host: &H,
        compiled: &Compiled,
        data: &[u8],
        effects: &mut Vec<Effect>,
    ) {
        if self.cols == 0 {
            self.cols = host.vt().lock().size().cols.max(1);
        }
        let mut stream = std::mem::take(&mut self.stream);
        let mut rest = data;
        loop {
            let used = stream.feed_until(rest, |line| {
                let skip = std::mem::take(&mut self.instant_fired);
                self.on_line(triggers, compiled, line, &skip, false, effects);
                self.rows += rows_taken(line, self.cols);
                self.placements.len() < MAX_PENDING_PLACEMENTS
            });
            rest = &rest[used..];
            if rest.is_empty() {
                break;
            }
            // As many matches as can wait: place them now, before more scroll by. The
            // terminal is ahead by the rest of this output too.
            self.place(triggers, host, compiled, line_ends(rest), effects);
        }
        self.stream = stream;
        self.instant_due = compiled.any_instant;
    }

    /// Instant triggers on the unfinished line, once output paused.
    fn instant(&mut self, triggers: &Triggers, compiled: &Compiled, effects: &mut Vec<Effect>) {
        self.instant_due = false;
        let Some(line) = self.stream.partial().map(|l| l.into_owned()) else {
            return;
        };
        let skip = self.instant_fired.clone();
        let fired = self.on_line(triggers, compiled, &line, &skip, true, effects);
        self.instant_fired.extend(fired);
    }

    /// Match one line; returns the triggers that fired. `skip` already fired on it.
    fn on_line(
        &mut self,
        triggers: &Triggers,
        compiled: &Compiled,
        line: &str,
        skip: &[usize],
        partial: bool,
        effects: &mut Vec<Effect>,
    ) -> Vec<usize> {
        if !partial {
            triggers.stats.lines.fetch_add(1, Ordering::Relaxed);
        }
        let mut fired = Vec::new();
        // Most lines match nothing, and telling that is quicker than which triggers match.
        if !compiled.set.is_match(line) {
            return fired;
        }
        for t in compiled.set.matches(line).iter() {
            let trigger = &compiled.triggers[t];
            if (partial && !trigger.instant) || skip.contains(&t) {
                continue;
            }
            fired.push(t);
            for captures in trigger.regex.captures_iter(line) {
                let Some(whole) = captures.get(0).filter(|m| !m.is_empty()) else {
                    continue;
                };
                triggers.stats.fired.fetch_add(1, Ordering::Relaxed);
                let expand = |template: &str| {
                    let mut out = String::new();
                    captures.expand(template, &mut out);
                    out
                };
                match &trigger.action {
                    TriggerAction::Highlight { .. } | TriggerAction::Mark => {
                        if self.placements.len() >= MAX_PENDING_PLACEMENTS {
                            self.placements.pop_front();
                            triggers.stats.unplaced.fetch_add(1, Ordering::Relaxed);
                        }
                        self.placements.push_back(Placement {
                            trigger: t,
                            text: whole.as_str().to_owned(),
                            row: self.rows,
                        });
                    }
                    TriggerAction::Notify { body } => {
                        effects.push(Effect::Notify { body: expand(body) })
                    }
                    TriggerAction::SendText(text) => {
                        effects.push(Effect::Send(expand(text).into_bytes()))
                    }
                    TriggerAction::SetUserVar { name, value } => effects.push(Effect::UserVar {
                        name: name.clone(),
                        value: expand(value),
                    }),
                }
                // Highlights for every match; the other actions once per line.
                if !matches!(trigger.action, TriggerAction::Highlight { .. }) {
                    break;
                }
            }
        }
        fired
    }

    /// Put the pending highlights and marks on the screen, newest first. Each goes where
    /// the rows counted since its line put it, give or take [`WINDOW_ROWS`] (long lines
    /// wrap differently than counted); failing that (a program moved the cursor up), at
    /// the newest unclaimed match in the last [`PLACE_ROWS`] rows.
    fn place<H: Host>(
        &mut self,
        triggers: &Triggers,
        host: &H,
        compiled: &Compiled,
        also_ahead: u64,
        effects: &mut Vec<Effect>,
    ) {
        self.last_place = Instant::now();
        let placements = std::mem::take(&mut self.placements);
        let unplaced = |n: usize| {
            triggers
                .stats
                .unplaced
                .fetch_add(n as u64, Ordering::Relaxed)
        };
        let mut vt = host.vt().lock();
        self.cols = vt.size().cols.max(1);
        let Some(cursor) = vt.trigger_cursor_row() else {
            unplaced(placements.len());
            return;
        };
        // The terminal is ahead by the output the worker has not taken yet (the reader
        // hands it over under the terminal lock).
        let ahead = line_ends(&triggers.buffer.lock()) + also_ahead;
        let now = self.rows + ahead;
        let mut window: Option<(Range<u64>, Vec<ScreenLine>)> = None;
        let mut recent: Option<Vec<ScreenLine>> = None;
        let mut claimed: Vec<(u64, usize)> = Vec::new();
        let mut marked: Vec<u64> = Vec::new();
        let mut placed = false;
        for placement in placements.iter().rev() {
            let Some(trigger) = compiled.triggers.get(placement.trigger) else {
                continue;
            };
            let back = now.saturating_sub(placement.row);
            let mut found = None;
            if let Some(estimate) = cursor.checked_sub(back) {
                // Usually the count is right: look there first, then around it.
                for slack in [0, WINDOW_ROWS] {
                    let rows = estimate.saturating_sub(slack)..estimate + slack + 1;
                    if window.as_ref().is_none_or(|(at, _)| *at != rows) {
                        window = Some((rows.clone(), vt.trigger_screen_lines(rows)));
                    }
                    if let Some((_, lines)) = &window {
                        found = nearest_match(lines, estimate, trigger, &placement.text, &claimed);
                    }
                    if found.is_some() {
                        break;
                    }
                }
            }
            if found.is_none() && back <= PLACE_ROWS {
                let lines = recent.get_or_insert_with(|| {
                    vt.trigger_screen_lines(cursor.saturating_sub(PLACE_ROWS)..cursor + 1)
                });
                found = nearest_match(lines, cursor, trigger, &placement.text, &claimed);
            }
            let Some((line, range)) = found else {
                unplaced(1);
                continue;
            };
            let row = line.first_row().unwrap_or_default();
            claimed.push((row, range.start));
            placed |= match &trigger.action {
                TriggerAction::Highlight { color, text_color } => {
                    vt.add_trigger_highlight(&line, range, *color, *text_color)
                }
                _ if marked.contains(&row) => false,
                _ => {
                    marked.push(row);
                    vt.add_trigger_mark(&line)
                }
            };
        }
        MutexGuard::unlock_fair(vt);
        if placed {
            effects.push(Effect::Redraw);
        }
    }
}

/// The unclaimed match of `trigger` with `text` in `lines` nearest to row `near`.
fn nearest_match(
    lines: &[ScreenLine],
    near: u64,
    trigger: &Trigger,
    text: &str,
    claimed: &[(u64, usize)],
) -> Option<(ScreenLine, Range<usize>)> {
    lines
        .iter()
        .filter_map(|line| {
            let row = line.first_row()?;
            let found = trigger
                .regex
                .find_iter(line.text())
                .find(|m| m.as_str() == text && !claimed.contains(&(row, m.start())))?;
            Some((row.abs_diff(near), line, found.range()))
        })
        .min_by_key(|(distance, ..)| *distance)
        .map(|(_, line, range)| (line.clone(), range))
}

/// The line feeds in `bytes` (LF, VT, FF: each moves the cursor down a row).
fn line_ends(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .filter(|&&b| matches!(b, b'\n' | 0x0b | 0x0c))
        .count() as u64
}

/// The screen rows a line of output takes `cols` wide (wide characters and tabs aside).
fn rows_taken(line: &str, cols: u16) -> u64 {
    let width = if line.is_ascii() {
        line.len()
    } else {
        line.chars().count()
    };
    width.div_ceil(usize::from(cols.max(1))).max(1) as u64
}
