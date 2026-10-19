//! Triggers at run time. A worker thread per session (only once triggers are configured)
//! matches the output lines the terminal completed against the configured regexes and acts
//! on matches: highlights and marks go into the terminal, notifications, sent text and user
//! variables to the session.
//!
//! The reader thread only flags that output arrived (a short lock and a condvar notify),
//! so parsing never waits for triggers. The worker looks at most once per [`PACE`] and at
//! most [`BUDGET_ROWS`] rows each time; when output comes faster than that (a flood), it
//! backs off to [`FLOOD_PACE`] and [`FLOOD_BUDGET_ROWS`], keeping its share of the terminal
//! lock to a few percent. Lines it does not get to are skipped and counted in
//! [`TriggerStats::skipped_rows`]. A `RegexSet` over every trigger finds which
//! triggers match a line in one pass; only those run their own regex for the captures.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use kukka_vt::{OutputLine, Vt};
use parking_lot::{Condvar, Mutex, MutexGuard};
use regex::RegexSet;

use crate::config::{Trigger, TriggerAction};

/// At most one look at new output per this long while output streams.
pub const PACE: Duration = Duration::from_millis(4);

/// Rows matched per look; older ones are skipped during floods.
pub const BUDGET_ROWS: u64 = 1_000;

/// While rows are being skipped: one look per this long, ...
pub const FLOOD_PACE: Duration = Duration::from_millis(25);

/// ... at the newest this many rows.
pub const FLOOD_BUDGET_ROWS: u64 = 200;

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
    /// Rows skipped because output came faster than triggers were matched.
    pub skipped_rows: AtomicU64,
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

/// Per-session trigger state shared by the session, its reader and the worker.
#[derive(Default)]
pub(crate) struct Triggers {
    compiled: Mutex<Option<Arc<Compiled>>>,
    /// Output arrived since the worker last looked.
    pending: Mutex<bool>,
    wake: Condvar,
    /// Triggers are configured: the reader flags output.
    active: AtomicBool,
    started: AtomicBool,
    /// [`Triggers::set`] ran before (the session's first configuration is not a reload).
    configured: AtomicBool,
    pub(crate) stats: TriggerStats,
}

impl Triggers {
    /// Called by the reader after each piece of output: never waits for the worker.
    pub(crate) fn output(&self) {
        if !self.active.load(Ordering::Acquire) {
            return;
        }
        let mut pending = self.pending.lock();
        if !*pending {
            *pending = true;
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
        // Triggers added to a session that already ran (a config reload) do not fire on the
        // output it showed before; a new session's first output counts.
        if active
            && !self.active.load(Ordering::Acquire)
            && self.configured.swap(true, Ordering::AcqRel)
            && let Some(host) = host.upgrade()
        {
            host.vt().lock().skip_trigger_lines();
        }
        self.configured.store(true, Ordering::Release);
        *self.compiled.lock() = compiled;
        self.active.store(active, Ordering::Release);
        if active && !self.started.swap(true, Ordering::AcqRel) {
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
        let mut last_look: Option<Instant> = None;
        // Output came since the unfinished line was last looked at.
        let mut instant_due = false;
        let mut seen = SeenPartial::default();
        // Rows were skipped last time: output comes faster than triggers are matched.
        let mut flooding = false;
        loop {
            let woke = {
                let mut pending = self.pending.lock();
                if !*pending {
                    let timeout = if instant_due {
                        INSTANT_DELAY
                    } else {
                        Duration::from_secs(1)
                    };
                    self.wake.wait_for(&mut pending, timeout);
                }
                // Pace looks while output streams: the rest of it comes along next time.
                if *pending && let Some(last) = last_look {
                    let next = last + if flooding { FLOOD_PACE } else { PACE };
                    while Instant::now() < next {
                        self.wake.wait_until(&mut pending, next);
                    }
                }
                std::mem::take(&mut *pending)
            };
            let Some(host) = host.upgrade() else { return };
            if host.closed() {
                return;
            }
            let Some(compiled) = self.compiled.lock().clone() else {
                instant_due = false;
                continue;
            };
            if woke {
                last_look = Some(Instant::now());
                instant_due = compiled.any_instant;
                flooding = self.look(&*host, &compiled, false, flooding, &mut seen, input);
            } else if instant_due {
                instant_due = false;
                self.look(&*host, &compiled, true, false, &mut seen, input);
            }
        }
    }

    /// Match the new lines (and the unfinished one with `partial`) and act on matches.
    fn look<H: Host>(
        &self,
        host: &H,
        compiled: &Compiled,
        partial: bool,
        flooding: bool,
        seen: &mut SeenPartial,
        input: &Sender<Vec<u8>>,
    ) -> bool {
        let batch = {
            let mut vt = host.vt().lock();
            let budget = if flooding {
                FLOOD_BUDGET_ROWS
            } else {
                BUDGET_ROWS
            };
            let lines = vt.trigger_lines(budget, partial);
            MutexGuard::unlock_fair(vt);
            lines
        };
        self.stats
            .skipped_rows
            .fetch_add(batch.skipped_rows, Ordering::Relaxed);
        let flooded = batch.skipped_rows > 0;
        if batch.lines.is_empty() {
            return flooded;
        }
        let mut effects = Vec::new();
        let mut marks: Vec<(
            usize,
            Option<(
                std::ops::Range<usize>,
                kukka_frame::Rgb,
                Option<kukka_frame::Rgb>,
            )>,
        )> = Vec::new();
        for (index, line) in batch.lines.iter().enumerate() {
            let text = line.text();
            self.stats.lines.fetch_add(1, Ordering::Relaxed);
            let matching = compiled.set.matches(text);
            if !matching.matched_any() {
                if !line.partial {
                    seen.clear();
                }
                continue;
            }
            for t in matching.iter() {
                let trigger = &compiled.triggers[t];
                if line.partial && !trigger.instant {
                    continue;
                }
                // An instant trigger fires once per line: not again when the line it fired
                // on while unfinished completes.
                if trigger.instant && seen.fired(t, text, line.partial) {
                    continue;
                }
                for captures in trigger.regex.captures_iter(text) {
                    let Some(whole) = captures.get(0).filter(|m| !m.is_empty()) else {
                        continue;
                    };
                    self.stats.fired.fetch_add(1, Ordering::Relaxed);
                    let expand = |template: &str| {
                        let mut out = String::new();
                        captures.expand(template, &mut out);
                        out
                    };
                    match &trigger.action {
                        TriggerAction::Highlight { color, text_color } => {
                            marks.push((index, Some((whole.range(), *color, *text_color))));
                        }
                        TriggerAction::Mark => marks.push((index, None)),
                        TriggerAction::Notify { body } => {
                            effects.push(Effect::Notify { body: expand(body) })
                        }
                        TriggerAction::SendText(text) => {
                            effects.push(Effect::Send(expand(text).into_bytes()))
                        }
                        TriggerAction::SetUserVar { name, value } => {
                            effects.push(Effect::UserVar {
                                name: name.clone(),
                                value: expand(value),
                            })
                        }
                    }
                    // Marks and notifications once per line; highlights for every match.
                    if !matches!(trigger.action, TriggerAction::Highlight { .. }) {
                        break;
                    }
                }
            }
            if !line.partial {
                seen.clear();
            }
        }
        if !marks.is_empty() {
            let mut vt = host.vt().lock();
            let mut changed = false;
            for (index, highlight) in marks {
                let line: &OutputLine = &batch.lines[index];
                changed |= match highlight {
                    Some((range, color, text)) => {
                        vt.add_trigger_highlight(batch.batch, line, range, color, text)
                    }
                    None => vt.add_trigger_mark(batch.batch, line),
                };
            }
            drop(vt);
            if changed {
                effects.push(Effect::Redraw);
            }
        }
        for effect in &mut effects {
            if let Effect::Send(bytes) = effect {
                let _ = input.send(std::mem::take(bytes));
            }
        }
        effects.retain(|e| !matches!(e, Effect::Send(_)));
        if !effects.is_empty() {
            host.apply(effects);
        }
        flooded
    }
}

/// The unfinished line instant triggers fired on, so they do not fire again on it.
#[derive(Default)]
struct SeenPartial {
    text: String,
    fired: Vec<usize>,
}

impl SeenPartial {
    /// Whether trigger `t` already fired on this line; records it otherwise.
    fn fired(&mut self, t: usize, text: &str, partial: bool) -> bool {
        let same_line = !self.text.is_empty() && text.starts_with(&self.text);
        if !same_line {
            self.text.clear();
            self.fired.clear();
        }
        if same_line && self.fired.contains(&t) {
            return true;
        }
        if partial {
            self.text = text.to_owned();
            self.fired.push(t);
        }
        false
    }

    fn clear(&mut self) {
        self.text.clear();
        self.fired.clear();
    }
}
