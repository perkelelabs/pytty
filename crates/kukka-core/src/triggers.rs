//! Triggers at run time. The reader thread copies every piece of PTY output into a bounded
//! buffer (a memcpy under a lock the worker only holds to swap buffers, so it never waits);
//! a worker thread per session turns the bytes back into lines itself ([`stream`]) and
//! matches every line with one `RegexSet` over all triggers, then only the matching
//! triggers' regexes for their captures. So triggers see every line, also during floods,
//! and the terminal lock is not involved at all.
//!
//! Notifications, sent text and user variables act from the stream alone. Highlights and
//! marks need a place on the screen: they are collected and placed together (at most once
//! per [`PLACE_PACE`]) by finding the newest unclaimed match of the same trigger with the
//! same text in the last [`PLACE_ROWS`] screen rows. A match that scrolled further away by
//! then is counted in [`TriggerStats::unplaced`].
//!
//! If the worker falls more than [`BUFFER_BYTES`] behind, further output is not matched and
//! counted in [`TriggerStats::lost_bytes`]; output itself is never held up.

mod stream;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use kukka_vt::Vt;
use parking_lot::{Condvar, Mutex, MutexGuard};
use regex::RegexSet;

use crate::config::{Trigger, TriggerAction};
use stream::LineStream;

/// Output waiting for the worker, at most; more is not matched (and counted).
pub const BUFFER_BYTES: usize = 32 << 20;

/// Highlights and marks are placed on the screen at most once per this long.
pub const PLACE_PACE: Duration = Duration::from_millis(20);

/// How far up the screen a match is looked for when it is placed.
pub const PLACE_ROWS: u64 = 500;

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
    Notify { body: String },
    Send(Vec<u8>),
    UserVar { name: String, value: String },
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
                if buffer.is_empty() {
                    if flowing {
                        self.wake.wait_for(&mut buffer, POLL);
                    } else {
                        let timeout = if worker.instant_due {
                            INSTANT_DELAY.saturating_sub(last_output.elapsed())
                        } else {
                            Duration::from_secs(1)
                        };
                        self.idle.store(true, Ordering::Release);
                        self.wake.wait_for(&mut buffer, timeout);
                        self.idle.store(false, Ordering::Release);
                    }
                }
                // Take the output, leaving the emptied buffer of last time for the reader.
                data.clear();
                std::mem::swap(&mut *buffer, &mut data);
            }
            let Some(host) = host.upgrade() else { return };
            if host.closed() {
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
                worker.feed(self, &compiled, &data, &mut effects);
            } else if worker.instant_due && last_output.elapsed() >= INSTANT_DELAY {
                worker.instant(self, &compiled, &mut effects);
            }
            if !worker.placements.is_empty()
                && (!flowing || worker.last_place.elapsed() >= PLACE_PACE)
            {
                worker.place(self, &*host, &compiled, &mut effects);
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
    placements: Vec<Placement>,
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
            placements: Vec::new(),
            last_place: Instant::now(),
            instant_due: false,
            instant_fired: Vec::new(),
        }
    }
}

impl Worker {
    fn feed(&mut self, triggers: &Triggers, compiled: &Compiled, data: &[u8], effects: &mut Vec<Effect>) {
        let mut stream = std::mem::take(&mut self.stream);
        stream.feed(data, |line| {
            let skip = std::mem::take(&mut self.instant_fired);
            self.on_line(triggers, compiled, line, &skip, false, effects);
        });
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
        let matching = compiled.set.matches(line);
        for t in matching.iter() {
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
                            self.placements.remove(0);
                            triggers.stats.unplaced.fetch_add(1, Ordering::Relaxed);
                        }
                        self.placements.push(Placement {
                            trigger: t,
                            text: whole.as_str().to_owned(),
                        });
                    }
                    TriggerAction::Notify { body } => effects.push(Effect::Notify { body: expand(body) }),
                    TriggerAction::SendText(text) => effects.push(Effect::Send(expand(text).into_bytes())),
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

    /// Put the pending highlights and marks on the screen: each at the newest unclaimed
    /// match of its trigger with its text in the last [`PLACE_ROWS`] rows, newest first.
    fn place<H: Host>(&mut self, triggers: &Triggers, host: &H, compiled: &Compiled, effects: &mut Vec<Effect>) {
        self.last_place = Instant::now();
        let placements = std::mem::take(&mut self.placements);
        let mut vt = host.vt().lock();
        let lines = vt.trigger_screen_lines(PLACE_ROWS);
        let mut upto = lines.len();
        let mut claimed: Vec<(usize, usize)> = Vec::new();
        let mut marked: Vec<usize> = Vec::new();
        let mut placed = false;
        for placement in placements.iter().rev() {
            let Some(trigger) = compiled.triggers.get(placement.trigger) else {
                continue;
            };
            let found = (0..upto).rev().find_map(|index| {
                trigger
                    .regex
                    .find_iter(lines[index].text())
                    .find(|m| m.as_str() == placement.text && !claimed.contains(&(index, m.start())))
                    .map(|m| (index, m.range()))
            });
            let Some((index, range)) = found else {
                triggers.stats.unplaced.fetch_add(1, Ordering::Relaxed);
                continue;
            };
            claimed.push((index, range.start));
            upto = index + 1;
            let line = &lines[index];
            placed |= match &trigger.action {
                TriggerAction::Highlight { color, text_color } => {
                    vt.add_trigger_highlight(line, range, *color, *text_color)
                }
                _ if marked.contains(&index) => false,
                _ => {
                    marked.push(index);
                    vt.add_trigger_mark(line)
                }
            };
        }
        MutexGuard::unlock_fair(vt);
        if placed {
            effects.push(Effect::Redraw);
        }
    }
}

#[cfg(test)]
mod bench_tmp {
    use super::*;
    #[test]
    #[ignore]
    fn bench() {
        let toml = std::fs::read_to_string("examples/trigger_throughput.rs").unwrap();
        let start = toml.find("r##\"").unwrap() + 4;
        let end = toml[start..].find("\"##").unwrap() + start;
        let config = crate::Config::from_toml(&toml[start..end]).unwrap();
        let compiled = Compiled::new(Arc::from(config.triggers_for(None))).unwrap();
        let data = std::fs::read(std::env::temp_dir().join("kukka-throughput-100mb.txt")).unwrap();
        let t = Instant::now();
        let mut stream = LineStream::default();
        let mut n = 0;
        for chunk in data.chunks(65536) { stream.feed(chunk, |l| n += l.len()); }
        eprintln!("stream {:?} {n}", t.elapsed());
        let mut lines = Vec::new();
        stream.feed(&data, |l| lines.push(l.to_owned()));
        let t = Instant::now();
        let mut m = 0;
        for l in &lines { if compiled.set.matches(l).matched_any() { m += 1; } }
        eprintln!("set.matches {:?} {m}", t.elapsed());
        let t = Instant::now();
        for l in &lines { if compiled.set.is_match(l) { m += 1; } }
        eprintln!("set.is_match {:?} {m}", t.elapsed());
        let all = lines.join("\n");
        let t = Instant::now();
        eprintln!("whole is_match {:?} {:?}", compiled.set.is_match(&all), t.elapsed());
    }
}
