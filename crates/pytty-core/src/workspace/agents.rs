//! The agents list: the agent panes of the space on screen, of one window or of all windows
//! (`[sidebar] agents_scope`). A pane is an agent pane while its foreground program has a name of
//! `[sidebar] agent_programs`, or while a program in it reports its state (OSC 7501) or a
//! status (OSC 21337). OSC 9;4 progress alone does not make an agent pane: each program can
//! send it, a build tool too. pytty does not read the screen (ADR 0031).
//!
//! No event tells the core that the foreground program of a pane changed. So the core keeps
//! the program name of each pane, and a worker thread reads it: at once for a new pane and
//! for a pane that gave a prompt mark (OSC 133), a title or a status, and every
//! [`POLL_INTERVAL`] for a pane with no shell integration or with a running command. A read
//! of the list never asks the PTY, and the UI thread never waits for the worker: in the
//! Flatpak each question is a call to the host agent with no time limit (ADR 0019, ADR 0021).

use std::cmp::Reverse;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use pytty_vt::{ProgramState, Progress, SemanticMark};

use super::activity::{self, ActivityGroup};
use super::restore::matching_program;
use super::{Notify, Workspace, WorkspaceEvent};
use crate::action::Action;
use crate::config::{AgentsScope, AgentsSort};
use crate::diagnostics::{self, Op};
use crate::layout::{PaneId, Pinned, SpaceId, TabId, WindowId};
use crate::session::{Event, Session};
use crate::status::PaneStatus;

/// How often the worker reads the foreground program of the panes that give no event when
/// it changes.
const POLL_INTERVAL: Duration = Duration::from_secs(2);

/// The state of an agent pane. The order is the order of `agents_sort = "priority"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AgentPaneState {
    /// The program waits for the user (OSC 7501 `blocked`).
    Blocked,
    /// The program failed (`error`), or its progress shows an error (OSC 9;4).
    Error,
    /// The program finished, and the user did not see the result yet (`done`): the user did not
    /// go to the pane or act in it after that.
    Done,
    /// The program works (`working`), or it shows progress (OSC 9;4).
    Working,
    /// The program reports that it waits for work (`idle`), or the user saw its result.
    Idle,
    /// No program reports a state: the pane is an agent pane through the name of its
    /// program or through an OSC 21337 status.
    Unknown,
}

impl AgentPaneState {
    /// The state of a pane with `status` and the `finished` work that the core keeps for it
    /// ([`PaneRecord::finished`]): the group of the activity list; else `Done` for finished
    /// work that the user did not see; else `Working`; else `Idle` for an `idle` record or a
    /// seen result; else `Unknown`.
    fn of(status: &PaneStatus, finished: Option<Finished>) -> Self {
        let idle = status.records.iter().any(|r| r.state == ProgramState::Idle);
        match ActivityGroup::of(status, false) {
            Some(ActivityGroup::NeedsYou) => Self::Blocked,
            Some(ActivityGroup::Failed) => Self::Error,
            Some(ActivityGroup::Finished) => Self::Done,
            _ if finished == Some(Finished::Unseen) => Self::Done,
            Some(ActivityGroup::Working) => Self::Working,
            _ if idle || finished == Some(Finished::Seen) => Self::Idle,
            _ => Self::Unknown,
        }
    }

    /// For scripts: `blocked`, `error`, `done`, `working`, `idle` or `unknown`.
    pub fn id(self) -> &'static str {
        match self {
            Self::Blocked => "blocked",
            Self::Error => "error",
            Self::Done => "done",
            Self::Working => "working",
            Self::Idle => "idle",
            Self::Unknown => "unknown",
        }
    }

    /// The state with this [`Self::id`].
    fn from_id(id: &str) -> Option<Self> {
        use AgentPaneState::{Blocked, Done, Error, Idle, Unknown, Working};
        [Blocked, Error, Done, Working, Idle, Unknown]
            .into_iter()
            .find(|state| state.id() == id)
    }

    /// The program needs the user: `Blocked`, `Error` or `Done`. A frontend shows such a
    /// row in bold.
    pub fn needs_attention(self) -> bool {
        matches!(self, Self::Blocked | Self::Error | Self::Done)
    }

    /// The symbol at the left edge of a row, as in herdr: `×` Blocked, `!` Error, `✓` Done,
    /// `●` Working, `○` Idle, `·` Unknown.
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Blocked => "\u{d7}",
            Self::Error => "!",
            Self::Done => "\u{2713}",
            Self::Working => "\u{25cf}",
            Self::Idle => "\u{25cb}",
            Self::Unknown => "\u{b7}",
        }
    }

    /// For people: the titles of the groups of the activity list, and "Idle", "Unknown".
    pub fn title(self) -> &'static str {
        match self {
            Self::Blocked => "Needs you",
            Self::Error => "Failed",
            Self::Done => "Finished",
            Self::Working => "Working",
            Self::Idle => "Idle",
            Self::Unknown => "Unknown",
        }
    }
}

/// What makes a pane an agent pane, and what the list shows about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentPane {
    /// The name of the agent program: the name of `agent_programs` that the foreground program
    /// has, else the `app` of an OSC 7501 record, else the foreground program, else the
    /// title of the pane.
    pub name: String,
    pub state: AgentPaneState,
    /// The OSC 21337 status label (`Working`, `Waiting`...), when a program sends one.
    pub label: Option<String>,
}

impl AgentPane {
    /// The second line of a row: the name, with ` · <label>` when a program sends an
    /// OSC 21337 label.
    pub fn subtitle(&self) -> String {
        match &self.label {
            Some(label) => format!("{} \u{b7} {label}", self.name),
            None => self.name.clone(),
        }
    }

    /// The state in words: the title of the state, and for `Unknown` the OSC 21337 label,
    /// which says more. `None` for `Unknown` with no label.
    pub fn state_text(&self) -> Option<&str> {
        match (&self.label, self.state) {
            (Some(label), AgentPaneState::Unknown) => Some(label),
            (None, AgentPaneState::Unknown) => None,
            (_, state) => Some(state.title()),
        }
    }
}

/// One row of the agents list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentPaneRow {
    pub pane: PaneId,
    pub window: WindowId,
    /// The space of the tab; `None` for a pinned pane.
    pub space: Option<SpaceId>,
    /// The tab of the pane; `None` for a pinned pane, which shows in every tab of its window.
    pub tab: Option<TabId>,
    /// The tab is a favorite of the user.
    pub favorite: bool,
    /// The location or tab label of the row. In the `spaces` order (and in `priority` with
    /// one space in the current window) it is `<tab number> <tab name>` (the user-set tab
    /// title or the directory basename), `Tab <tab number>` when the pane has a program title
    /// but no directory, or the title of a pinned pane in `spaces`. In `priority` with a
    /// separate task title and a single space in the current window, it uses
    /// `Tab <tab number>` also when `<tab name>` repeats the agent program name. In
    /// `priority` with two or more spaces or another window, it uses a compact location:
    /// `<space> <tab number>` or `Pinned` in the current window, with `Win <N> - ` before it
    /// for another normal window (`Win <N> - Tab <tab number>` when that window has one
    /// space) and `Hotkey Window - ` for the hotkey window.
    pub heading: String,
    /// The optional task title of the row: the program title of the pane when it adds
    /// information beyond the agent program name (empty titles, the agent program name, and
    /// `Claude Code` for `claude` are suppressed). In `priority` with a compact location, it
    /// falls back to the tab name (or the title of a pinned pane) when that differs from the
    /// shown space name and is not redundant with the agent program name. `None` when the row
    /// has no distinct task title, and for a pinned pane in the `spaces` order.
    pub title: Option<String>,
    /// Where the pane is: `<space> · <tab number> <tab title>`, as in herdr,
    /// with `Window <number> · ` before it when two or more normal windows (not the hotkey
    /// window) are open.
    pub place: String,
    pub agent: AgentPane,
}

impl AgentPaneRow {
    /// The accessible label of the row: `<name>, <state>, <place>`, the name first
    /// because it is what the user looks for. No state part without
    /// [`AgentPane::state_text`]. It has the whole place also under a heading row, because a
    /// screen reader reads the row alone.
    pub fn accessible_label(&self) -> String {
        match self.agent.state_text() {
            Some(state) => format!("{}, {state}, {}", self.agent.name, self.place),
            None => format!("{}, {}", self.agent.name, self.place),
        }
    }
}

/// One row of the agents list as the frontends show it ([`Workspace::agents_list`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentsListRow {
    /// In the `spaces` order only: the name of a space, above its agent panes.
    Heading(AgentsHeading),
    Agent(AgentPaneRow),
}

/// A heading row of the agents list. It is not an agent pane: Next Agent and navigation
/// mode skip it, and a click on it selects its space.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentsHeading {
    pub window: WindowId,
    /// `None` for the heading of the pinned panes of a window.
    pub space: Option<SpaceId>,
    /// The name of the space, or `Pinned`, with `Window <number> · ` before it when the rows
    /// name their windows. The space of the hotkey window is `Hotkey Window`.
    pub title: String,
}

/// The agent panes of one space, or the pinned panes of one window, in the `spaces` order.
struct Group {
    heading: AgentsHeading,
    /// The rows with the first line that they have under the heading.
    rows: Vec<AgentPaneRow>,
}

/// The text of a place: the `parts` that are there, and before them `Window <number>` when
/// `window` is the index of the window (the rows name their windows).
fn place_text(window: Option<usize>, parts: [Option<&str>; 2]) -> String {
    let window = window.map(|window| format!("Window {}", window + 1));
    let parts: Vec<&str> = [window.as_deref(), parts[0], parts[1]]
        .into_iter()
        .flatten()
        .collect();
    parts.join(" \u{b7} ")
}

/// The title of a heading row ([`AgentsHeading::title`]): `space`, or `Pinned` for `None`,
/// and before it `Window <number>` when `window` is the index of the window. The hotkey
/// window has one space: its title is `Hotkey Window` in place of the space and the number.
fn group_title(space: Option<&str>, window: Option<usize>, hotkey: bool) -> String {
    if hotkey {
        let title = if space.is_some() {
            ""
        } else {
            " \u{b7} Pinned"
        };
        return format!("Hotkey Window{title}");
    }
    let window = window.map(|window| format!("Window {}", window + 1));
    let parts: Vec<&str> = [window.as_deref(), Some(space.unwrap_or("Pinned"))]
        .into_iter()
        .flatten()
        .collect();
    parts.join(" \u{b7} ")
}

/// The first line of a row that names its tab: `<tab number> <tab name>`, or
/// `Tab <tab number>` without a name.
fn tab_heading(number: &str, name: Option<&str>) -> String {
    match name {
        Some(name) => format!("{number} {name}"),
        None => format!("Tab {number}"),
    }
}

/// Whether a candidate task title adds no information beyond the agent program: empty,
/// equal to the agent program name, or `"Claude Code"` for `claude` (all case-insensitive).
fn is_redundant_agent_title(candidate: &str, agent_name: &str) -> bool {
    let trimmed = candidate.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case(agent_name)
        || (agent_name.eq_ignore_ascii_case("claude")
            && trimmed.eq_ignore_ascii_case("claude code"))
}

/// The window prefix for a row of `priority` order: `Hotkey Window` for the hotkey window,
/// `Win <N>` for another normal window when the rows name their windows, or `None` for the
/// current window.
fn priority_window_prefix(
    window: WindowId,
    row_window: WindowId,
    number: Option<usize>,
    hotkey: bool,
) -> Option<String> {
    if hotkey {
        Some("Hotkey Window".to_owned())
    } else if row_window != window {
        number.map(|n| format!("Win {}", n + 1))
    } else {
        None
    }
}

/// The compact location heading of a tab row in `priority` order when another window or two
/// or more spaces are shown: `<space> <tab>` or `Tab <tab>`, prefixed with `<window> - `.
fn priority_location(
    window_prefix: Option<&str>,
    shown_space: Option<&str>,
    tab_number: &str,
) -> String {
    let loc = match shown_space {
        Some(space) => format!("{space} {tab_number}"),
        None => format!("Tab {tab_number}"),
    };
    match window_prefix {
        Some(prefix) => format!("{prefix} - {loc}"),
        None => loc,
    }
}

/// Whether `status` reports an agent: an OSC 7501 record or an OSC 21337 status. OSC 9;4
/// progress alone does not count (ADR 0031).
fn reports_agent(status: &PaneStatus) -> bool {
    !status.records.is_empty() || status.label.is_some() || status.indicator.is_some()
}

/// The agent pane that `status`, the `finished` work of the pane and the `names` of the
/// foreground program ([`pytty_pty::ProcessInfo::names`], none when not known) make, with no
/// name when only the title of the pane can give one; `None` when the pane is not an agent
/// pane.
fn detect(
    programs: &[String],
    names: &[impl AsRef<str>],
    status: &PaneStatus,
    finished: Option<Finished>,
) -> Option<(Option<String>, AgentPaneState)> {
    let configured = matching_program(programs, names);
    let reports = reports_agent(status);
    if configured.is_none() && !reports {
        return None;
    }
    let app = || status.attention().and_then(|record| record.app.clone());
    let name = configured
        .cloned()
        .or_else(app)
        .or_else(|| names.first().map(|name| name.as_ref().to_owned()));
    Some((name, AgentPaneState::of(status, finished)))
}

/// The pane after `current` in `rows` (before it, when not `forward`), round the end of the
/// list; the first (last) row when `current` is not in the list. `None` when no other pane
/// is in the list.
fn cycle(rows: &[PaneId], current: PaneId, forward: bool) -> Option<PaneId> {
    if rows.iter().all(|&pane| pane == current) {
        return None;
    }
    let count = rows.len();
    let index = match rows.iter().position(|&pane| pane == current) {
        Some(index) if forward => (index + 1) % count,
        Some(index) => (index + count - 1) % count,
        None if forward => 0,
        None => count - 1,
    };
    Some(rows[index])
}

/// An agent program finished its work (a `done` report).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Finished {
    /// The user did not see the result yet.
    Unseen,
    /// The user saw the result: the user went to the pane, or acted in it.
    Seen,
}

/// What the core keeps about the work in a pane, in addition to the reports of the program.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PaneRecord {
    /// It ends at the next prompt, at new work, and when the program stops being an agent
    /// program. It counts only while an agent program runs in the pane
    /// ([`Workspace::finished`]).
    finished: Option<Finished>,
}

/// The state of a pane, and when its work last began or ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Work {
    state: AgentPaneState,
    /// Unix time in ms, for the `priority` order; 0: not known. Panes that changed in one
    /// batch of events have the same time, so they keep the order of the tabs.
    since: u64,
    /// From `session.toml`, and the program did not report since then.
    restored: bool,
    /// The pane was an agent pane since this entry began. A restored entry waits for its
    /// agent: the worker can read the name of a wrapper first.
    agent: bool,
}

/// A pane for [`AgentPanes::update_work`].
struct PaneWork {
    pane: PaneId,
    state: AgentPaneState,
    is_agent: bool,
    /// The shell showed a prompt in this batch of events.
    prompted: bool,
    /// [`crate::Session::work_time`]; 0: not known.
    host_time: u64,
}

/// State of a consecutive `first_agent` priority cycle.
struct PriorityCycle {
    /// Panes already visited in the current consecutive cycle pass.
    visited: HashSet<PaneId>,
    /// True when this cycle started with (or saw) at least one attention pane (`Blocked`,
    /// `Error`, or `Done`). Once all attention panes clear, the cycle stops instead of
    /// falling back to `Working`, `Idle`, or `Unknown` until reset.
    triage_only: bool,
    /// The window that holds the pane this cycle last focused, so the focus-loss event on
    /// the old window during a cross-window jump does not reset the cycle.
    window: WindowId,
}

/// The candidate picked by [`Workspace::first_agent_pick`] and how it updates the cycle.
struct FirstAgentPick {
    pane: PaneId,
    triage_only: bool,
    wrapped: bool,
    current_in_candidates: bool,
}

/// A pane whose `Done` result the user just saw (via `first_agent` or an action in focus):
/// it keeps its `Done` sort key in the `priority` list until its program works again,
/// moves to another active state, loses focus, or closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HeldAgent {
    pane: PaneId,
    recency: Reverse<u64>,
}

/// The program names of the panes, the worker that reads them, and the work in the panes.
#[derive(Default)]
pub(super) struct AgentPanes {
    /// The names of the foreground program of each pane, as the worker read them last.
    programs: HashMap<PaneId, Vec<String>>,
    records: HashMap<PaneId, PaneRecord>,
    /// The work in the panes, for the `priority` order.
    work: HashMap<PaneId, Work>,
    /// The newest [`Work::since`].
    newest: u64,
    /// The pane whose `Done` result the user just saw via `first_agent` or acted on in focus
    /// ([`Workspace::see_result_in_focus`]): keeps its `Done` place in the `priority` order
    /// until its program works again or the focus leaves it
    /// ([`Workspace::release_first_agent`]).
    held: Option<HeldAgent>,
    /// Active consecutive `first_agent` cycle, cleared by any other user action.
    cycle: Option<PriorityCycle>,
    /// Counts the changes of the list ([`Workspace::agent_panes_revision`]).
    revision: u64,
    watcher: Option<Watcher>,
    /// Pane count as last synced to `watcher` (catches unhooked park/unpark mutations).
    synced_pane_count: usize,
    /// The worker thread did not start: the list has only the panes that report a state.
    no_thread: bool,
}

impl AgentPanes {
    /// The window that holds the pane the active `first_agent` cycle last focused.
    pub(super) fn cycle_window(&self) -> Option<WindowId> {
        self.cycle.as_ref().map(|cycle| cycle.window)
    }

    /// The config of the list changed.
    pub(super) fn config_changed(&mut self) {
        self.revision += 1;
    }

    fn finished(&self, pane: PaneId) -> Option<Finished> {
        self.records.get(&pane).and_then(|record| record.finished)
    }

    /// The user saw the result of `pane`.
    fn saw(&mut self, pane: PaneId) {
        self.records.entry(pane).or_default().finished = Some(Finished::Seen);
    }

    /// An event of the session of `pane`: a status, or a prompt (the program ended).
    fn pane_event(&mut self, pane: PaneId, event: &Event) {
        match event {
            Event::StatusChanged(status) => self.status_changed(pane, status),
            Event::Semantic(SemanticMark::PromptStart { .. }) => {
                self.records.remove(&pane);
            }
            _ => {}
        }
    }

    /// `pane` reports `status`. A `done` record is a result that the user did not see, and
    /// new work ends the result. When the `done` record ends with no new work, the user saw
    /// the result: a key press in the pane ended the record (or the program removed it).
    fn status_changed(&mut self, pane: PaneId, status: &PaneStatus) {
        let has = |state| status.records.iter().any(|r| r.state == state);
        let working = has(ProgramState::Working)
            || status
                .progress
                .is_some_and(|progress| !matches!(progress, Progress::Error(_)));
        let finished = self.finished(pane);
        let finished = if has(ProgramState::Done) {
            Some(Finished::Unseen)
        } else if working {
            None
        } else if finished == Some(Finished::Unseen) {
            Some(Finished::Seen)
        } else {
            finished
        };
        self.records.entry(pane).or_default().finished = finished;
    }

    /// The time of a new batch of changes. The clock of the system can go back.
    fn batch_time(&self, now: u64) -> u64 {
        now.max(self.newest + 1)
    }

    /// Whether a prompt in `pane` can change the list or the saved work.
    fn prompt_ends_work(&self, pane: PaneId) -> bool {
        self.records.contains_key(&pane) || self.recency(pane).0 != 0
    }

    /// Follow all `panes` at the `time` of the batch ([`AgentPanes::batch_time`]). Work that
    /// begins or ends, or that needs the user for another reason, makes a pane the newest
    /// one. A result that the user saw keeps the time of its end, so to look at a pane does
    /// not change its place among the idle ones. The work goes when its agent ends. The time
    /// that the host keeps comes first: it has also the work that this pytty did not see.
    /// Whether a time changed.
    fn update_work(&mut self, panes: impl Iterator<Item = PaneWork>, time: u64) -> bool {
        use AgentPaneState::{Idle, Unknown, Working};
        let mut changed = false;
        let mut newest = self.newest;
        let mut work = HashMap::new();
        for PaneWork {
            pane,
            state,
            is_agent,
            prompted,
            host_time,
        } in panes
        {
            let last = self.work.get(&pane).copied();
            let had_time = last.is_some_and(|last| last.since != 0);
            if !is_agent {
                match last {
                    Some(last) if last.restored && !last.agent => {
                        work.insert(pane, last);
                    }
                    _ => changed |= had_time,
                }
                continue;
            }
            if host_time == 0
                && let Some(last) = last
                && last.restored
                && state == Unknown
            {
                work.insert(
                    pane,
                    Work {
                        agent: true,
                        ..last
                    },
                );
                continue;
            }
            let since = match (last, state) {
                _ if host_time != 0 => {
                    changed |= last.is_none_or(|last| last.since != host_time);
                    host_time
                }
                // The worker can still have the name of the agent that ended: the next agent
                // does not get its time.
                (_, Unknown) if prompted => {
                    changed |= had_time;
                    0
                }
                (Some(last), _) if last.state == state => last.since,
                (Some(last), Idle | Unknown) if last.state != Working => last.since,
                (None, Idle | Unknown) => 0,
                _ => {
                    changed = true;
                    newest = newest.max(time);
                    time
                }
            };
            work.insert(
                pane,
                Work {
                    state,
                    since,
                    restored: false,
                    agent: true,
                },
            );
        }
        self.work = work;
        self.newest = newest;
        changed
    }

    /// The user saw the result of `pane` in focus, and the pane has `next_state` now. A result
    /// that came before keeps the time of its end; a new one ends at `time`. The time of the
    /// result, and whether `session.toml` must change.
    fn note_seen_done(
        &mut self,
        pane: PaneId,
        next_state: AgentPaneState,
        is_agent: bool,
        host_time: u64,
        time: u64,
    ) -> (Reverse<u64>, bool) {
        let last = self.work.get(&pane).copied();
        let known = last.filter(|last| last.state == AgentPaneState::Done);
        let since = match host_time {
            0 => known.map_or(time, |last| last.since),
            host_time => host_time,
        };
        self.newest = self.newest.max(since);
        if is_agent {
            self.work.insert(
                pane,
                Work {
                    state: next_state,
                    since,
                    restored: false,
                    agent: true,
                },
            );
            return (Reverse(since), known.is_none());
        }
        // A pane that only reports is no agent pane after its result is seen.
        self.work.remove(&pane);
        (Reverse(since), last.is_some_and(|last| last.since != 0))
    }

    /// What `session.toml` keeps of the work in `pane`: its state and when it began or ended.
    pub(super) fn saved_work(&self, pane: PaneId) -> Option<(String, u64)> {
        let work = self.work.get(&pane).filter(|work| work.since != 0)?;
        Some((work.state.id().to_owned(), work.since))
    }

    /// The other way: `pane` came back with the work that `session.toml` kept.
    pub(super) fn restore_work(&mut self, pane: PaneId, state: &str, since: u64) {
        let Some(state) = AgentPaneState::from_id(state) else {
            return;
        };
        self.newest = self.newest.max(since);
        self.work.insert(
            pane,
            Work {
                state,
                since,
                restored: true,
                agent: false,
            },
        );
    }

    /// The place of `pane` in its state in the `priority` order: the newest one first.
    fn recency(&self, pane: PaneId) -> Reverse<u64> {
        Reverse(self.work.get(&pane).map_or(0, |work| work.since))
    }

    /// The worker read the `names` of the foreground program of `pane` (`None`: not known).
    /// When the program stops being an agent program, its work ends.
    fn program_read(&mut self, pane: PaneId, names: Option<Vec<String>>, programs: &[String]) {
        let agent = |names: &[String]| matching_program(programs, names).is_some();
        let was_agent = self.programs.get(&pane).is_some_and(|names| agent(names));
        if was_agent && !names.as_deref().is_some_and(agent) {
            self.records.remove(&pane);
        }
        match names {
            Some(names) => self.programs.insert(pane, names),
            None => self.programs.remove(&pane),
        };
    }

    /// Stop the worker before the workspace closes its sessions, and wait a short time
    /// for a read in progress. Then no session of the workspace lives on in the worker: a
    /// session that lives on keeps its connection to the pty daemon, and the daemon does
    /// not replace itself while a session is attached (ADR 0023).
    pub(super) fn stop(&mut self) {
        if let Some(watcher) = self.watcher.take() {
            watcher.stop();
            drop(watcher.shared.busy.try_lock_for(STOP_WAIT));
        }
    }
}

/// How long [`AgentPanes::stop`] waits for a read in progress. A read through the Flatpak
/// host agent has no time limit.
const STOP_WAIT: Duration = Duration::from_millis(500);

/// The side of the worker thread that the UI thread keeps. The worker stops when it drops.
struct Watcher {
    shared: Arc<Shared>,
}

struct Shared {
    inbox: Mutex<Inbox>,
    wake: Condvar,
    stop: AtomicBool,
    /// Held while the worker reads a program name, with the session that it reads.
    busy: Mutex<()>,
}

#[derive(Default)]
struct Inbox {
    panes: HashMap<PaneId, Watched>,
    /// Panes to read at once.
    asked: Vec<PaneId>,
    /// The program names that changed since the UI thread took them; `None`: not known.
    read: Vec<(PaneId, Option<Vec<String>>)>,
}

struct Watched {
    session: Weak<Session>,
    /// The shell reports prompts (OSC 133): while no command runs, the shell is the
    /// foreground program, and the next mark asks for the pane.
    prompts: bool,
    /// The names that the worker gave to the UI thread last. They go with the entry when
    /// the pane closes, so a pane that Undo Close brings back gets its names again.
    posted: Option<Vec<String>>,
}

impl Watcher {
    fn start(notify: impl Fn() + Send + 'static) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            inbox: Mutex::new(Inbox::default()),
            wake: Condvar::new(),
            stop: AtomicBool::new(false),
            busy: Mutex::new(()),
        });
        let worker = shared.clone();
        std::thread::Builder::new()
            .name("pytty-agent-panes".into())
            .spawn(move || watch(&worker, &notify))?;
        Ok(Self { shared })
    }

    /// Give the worker the panes of the workspace (when `panes` is `Some`) and the panes
    /// to read at once (a new pane is read at once), and take the program names that changed.
    fn sync(
        &self,
        panes: Option<Vec<(PaneId, Weak<Session>, bool)>>,
        asked: &[PaneId],
    ) -> Vec<(PaneId, Option<Vec<String>>)> {
        let mut inbox = self.shared.inbox.lock();
        let inbox = &mut *inbox;
        if let Some(panes) = panes {
            let mut seen = HashSet::with_capacity(panes.len());
            for (pane, session, prompts) in panes {
                seen.insert(pane);
                match inbox.panes.entry(pane) {
                    Entry::Occupied(mut entry) => entry.get_mut().prompts = prompts,
                    Entry::Vacant(entry) => {
                        entry.insert(Watched {
                            session,
                            prompts,
                            posted: None,
                        });
                        inbox.asked.push(pane);
                    }
                }
            }
            inbox.panes.retain(|pane, _| seen.contains(pane));
        }
        inbox.asked.extend(
            asked
                .iter()
                .filter(|pane| inbox.panes.contains_key(pane))
                .copied(),
        );
        if !inbox.asked.is_empty() {
            self.shared.wake.notify_one();
        }
        std::mem::take(&mut inbox.read)
    }

    /// Tell the worker to end, with no wait.
    fn stop(&self) {
        let _inbox = self.shared.inbox.lock();
        self.shared.stop.store(true, Ordering::Release);
        self.shared.wake.notify_one();
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The loop of the worker thread. It holds the lock of the inbox only to take its work and
/// to give the names, never while it asks the PTY.
fn watch(shared: &Shared, notify: &dyn Fn()) {
    let stopped = || shared.stop.load(Ordering::Acquire);
    let mut next_poll = Instant::now() + POLL_INTERVAL;
    loop {
        let work: Vec<(PaneId, Weak<Session>, bool)> = {
            let mut inbox = shared.inbox.lock();
            while inbox.asked.is_empty() && !stopped() && Instant::now() < next_poll {
                shared.wake.wait_until(&mut inbox, next_poll);
            }
            if stopped() {
                return;
            }
            let due = Instant::now() >= next_poll;
            if due {
                next_poll = Instant::now() + POLL_INTERVAL;
            }
            let asked = std::mem::take(&mut inbox.asked);
            // An asked pane is read; at the poll, a pane with no shell integration or with
            // a running command is read too.
            inbox
                .panes
                .iter()
                .filter(|(pane, _)| due || asked.contains(pane))
                .map(|(&pane, watched)| {
                    let always =
                        !watched.prompts || watched.posted.is_none() || asked.contains(&pane);
                    (pane, watched.session.clone(), always)
                })
                .collect()
        };
        let mut read = Vec::new();
        for (pane, session, always) in work {
            let _busy = shared.busy.lock();
            if stopped() {
                return;
            }
            // Dropped before `_busy`: the session never outlives a wait of `stop`.
            let Some(session) = session.upgrade() else {
                continue;
            };
            if !always && !session.command_running() {
                continue;
            }
            read.push((pane, foreground_program(pane, &session)));
        }
        if post(shared, read) {
            notify();
        }
    }
}

/// Give the UI thread the names of `read` that changed; false when none changed.
fn post(shared: &Shared, read: Vec<(PaneId, Option<Vec<String>>)>) -> bool {
    let mut inbox = shared.inbox.lock();
    let inbox = &mut *inbox;
    let before = inbox.read.len();
    for (pane, name) in read {
        // A pane that closed during the reads has no entry.
        if let Some(watched) = inbox.panes.get_mut(&pane)
            && watched.posted != name
        {
            watched.posted.clone_from(&name);
            inbox.read.push((pane, name));
        }
    }
    inbox.read.len() != before
}

/// The names of the foreground program of `session`. On Linux this includes descendants in
/// the foreground process group so wrapped agents expose both wrapper and agent names. On
/// Windows it is the direct child of the shell: the end of the chain can be a tool or a
/// server that the agent program started.
fn foreground_program(pane: PaneId, session: &Session) -> Option<Vec<String>> {
    let start = Instant::now();
    let names = session.foreground_command_names();
    diagnostics::record_op(Op::PtyForeground, start.elapsed(), Some(pane), || {
        "agent pane: foreground_process query on the worker thread".to_owned()
    });
    names
}

/// Whether `event` can change the foreground program of its pane: ask the worker at once.
fn asks_for_program(event: &WorkspaceEvent) -> Option<PaneId> {
    match event {
        WorkspaceEvent::Pane {
            pane,
            event: Event::Semantic(_) | Event::TitleChanged(_) | Event::StatusChanged(_),
        } => Some(*pane),
        _ => None,
    }
}

impl Workspace {
    /// The rows of the agents list of `window` as the frontends show it: the rows of
    /// [`Workspace::agent_panes`], and in the `spaces` order a heading row before the rows of
    /// each space, and before the pinned panes of each window. A space with no agent pane
    /// has no heading row, and neither has the space on screen when the list is of that space
    /// only: the spaces list shows which one it is. It never asks the PTY.
    pub fn agents_list(&self, window: WindowId) -> Vec<AgentsListRow> {
        let scope = self.agents_scope();
        let groups = self.agent_groups(window, scope);
        if self.agents_sort(window) == AgentsSort::Priority {
            let mut rows: Vec<AgentPaneRow> =
                groups.into_iter().flat_map(|group| group.rows).collect();
            // A stable sort: rows with the same key keep the order of the windows and tabs.
            // A pane whose `Done` result was just seen keeps its `Done` sort key while held,
            // so it stays in place instead of dropping below `Working` panes or jumping ahead
            // of `Blocked` or `Error` panes.
            rows.sort_by_key(|row| self.list_priority_key(row));
            return rows.into_iter().map(AgentsListRow::Agent).collect();
        }
        let mut list = Vec::new();
        for group in groups.into_iter().filter(|group| !group.rows.is_empty()) {
            if scope != AgentsScope::Space || group.heading.space.is_none() {
                list.push(AgentsListRow::Heading(group.heading));
            }
            list.extend(group.rows.into_iter().map(AgentsListRow::Agent));
        }
        list
    }

    /// `[sidebar] agents_scope`. A frontend that shows no spaces has no space on screen to
    /// select with: `space` is `all` there.
    fn agents_scope(&self) -> AgentsScope {
        match self.config.sidebar.agents_scope {
            AgentsScope::Space if !self.shows_spaces => AgentsScope::All,
            scope => scope,
        }
    }

    /// The agent panes of the agents list of `window`, in its order, with no heading row:
    /// those of the space on screen and the pinned panes, of all windows, or of `window` only
    /// (`[sidebar] agents_scope`). Order
    /// ([`Workspace::agents_sort`]): `spaces` is window by window, the spaces of a window in
    /// their order, the tabs of a space in the order of the tab bar, the panes of a tab in
    /// layout order, and the pinned panes of a window after its tabs; `priority` orders by
    /// [`AgentPaneState`] first, and in each state the pane whose work began or ended last is
    /// first; to see a result does not count. A pane whose `Done` result was just seen via
    /// `first_agent` or while it had the focus keeps its `Done` place until its program works
    /// again or the focus leaves it. It never asks the PTY.
    pub fn agent_panes(&self, window: WindowId) -> Vec<AgentPaneRow> {
        let rows = self.agents_list(window).into_iter();
        rows.filter_map(|row| match row {
            AgentsListRow::Agent(row) => Some(row),
            AgentsListRow::Heading(_) => None,
        })
        .collect()
    }

    /// The agent panes of `scope` for `window` in the `spaces` order, space by space, with the
    /// lines of the order of `window`.
    fn agent_groups(&self, window: WindowId, scope: AgentsScope) -> Vec<Group> {
        let priority = self.agents_sort(window) == AgentsSort::Priority;
        // The rows name their windows when two or more normal windows (not the hotkey
        // window) are open. The hotkey window keeps its number, as in the place texts of the
        // palette.
        let listed = self.listed_windows(Some(window));
        let normal = listed.iter().filter(|w| Some(w.id) != self.hotkey_window);
        let named = scope == AgentsScope::All && normal.count() > 1;
        let mut groups = Vec::new();
        for (number, w) in listed.into_iter().enumerate() {
            if scope != AgentsScope::All && w.id != window {
                continue;
            }
            let number = named.then_some(number);
            let hotkey = Some(w.id) == self.hotkey_window;
            let window_prefix = priority_window_prefix(window, w.id, number, hotkey);
            let spaces = w.layout.spaces();
            for (at, space) in spaces.iter().enumerate() {
                if scope == AgentsScope::Space && at != w.layout.active_space_index() {
                    continue;
                }
                let mut space_meta: Option<(String, bool)> = None;
                let mut group = Group {
                    heading: AgentsHeading {
                        window: w.id,
                        space: Some(space.id()),
                        title: String::new(),
                    },
                    rows: Vec::new(),
                };
                for (index, tab) in space.tabs().iter().enumerate() {
                    let mut tab_meta: Option<(String, String)> = None;
                    for pane in tab.panes() {
                        let Some(agent) = self.agent_pane(pane) else {
                            continue;
                        };
                        let (space_name, names_space) = match &mut space_meta {
                            Some((sname, nspace)) => (sname.as_str(), *nspace),
                            slot @ None => {
                                let sname = self.full_name_of_space(&w.layout, at);
                                // The place names the space only when the window has two or more,
                                // or when it is on another machine. Rows that are all of the space
                                // on screen do not.
                                let nspace = scope != AgentsScope::Space
                                    && (spaces.len() > 1 || space.machine().is_some());
                                group.heading.title = group_title(Some(&sname), number, hotkey);
                                let (s, n) = slot.insert((sname, nspace));
                                (s.as_str(), *n)
                            }
                        };
                        let name = names_space.then_some(space_name);
                        let shown_space = name.filter(|_| !hotkey);
                        let (tab_name, raw_agent_title, computed_tab_title) =
                            self.agent_tab_parts(tab, pane, tab_meta.is_none());
                        let (tab_number, place) = match &mut tab_meta {
                            Some((num, place)) => (num.as_str(), place.as_str()),
                            slot @ None => {
                                let num = (index + 1).to_string();
                                let ttitle = computed_tab_title.unwrap_or_default();
                                let numbered = format!("{num} {ttitle}");
                                let p = place_text(number, [name, Some(&numbered)]);
                                let (n, p) = slot.insert((num, p));
                                (n.as_str(), p.as_str())
                            }
                        };
                        let agent_title = raw_agent_title
                            .filter(|title| !is_redundant_agent_title(title, &agent.name));
                        let (line, title) = if priority {
                            if window_prefix.is_some() || shown_space.is_some() {
                                let heading = priority_location(
                                    window_prefix.as_deref(),
                                    shown_space,
                                    tab_number,
                                );
                                let title = agent_title.or_else(|| {
                                    tab_name.filter(|name| {
                                        !shown_space.is_some_and(|space| {
                                            name.trim().eq_ignore_ascii_case(space)
                                        }) && !is_redundant_agent_title(name, &agent.name)
                                    })
                                });
                                (heading, title)
                            } else {
                                let name = tab_name.filter(|name| {
                                    agent_title.is_none()
                                        || !is_redundant_agent_title(name, &agent.name)
                                });
                                (tab_heading(tab_number, name.as_deref()), agent_title)
                            }
                        } else {
                            (tab_heading(tab_number, tab_name.as_deref()), agent_title)
                        };
                        group.rows.push(AgentPaneRow {
                            pane,
                            window: w.id,
                            space: Some(space.id()),
                            tab: Some(tab.id()),
                            favorite: tab.favorite,
                            heading: line,
                            title,
                            place: place.to_owned(),
                            agent,
                        });
                    }
                }
                groups.push(group);
            }
            let mut pinned_meta: Option<(String, String)> = None;
            let mut pinned = Group {
                heading: AgentsHeading {
                    window: w.id,
                    space: None,
                    title: String::new(),
                },
                rows: Vec::new(),
            };
            for pane in w.layout.pinned().into_iter().flat_map(Pinned::panes) {
                let Some(agent) = self.agent_pane(pane) else {
                    continue;
                };
                let (place, pinned_heading) = match &mut pinned_meta {
                    Some((p, h)) => (p.as_str(), h.as_str()),
                    slot @ None => {
                        let p = place_text(number, [None, Some("Pinned")]);
                        let h = match &window_prefix {
                            Some(prefix) => format!("{prefix} - Pinned"),
                            None => "Pinned".to_owned(),
                        };
                        pinned.heading.title = group_title(None, number, hotkey);
                        let (p, h) = slot.insert((p, h));
                        (p.as_str(), h.as_str())
                    }
                };
                let pane_title = self.pane_title(pane);
                let (line, title) = if priority {
                    let title =
                        (!is_redundant_agent_title(&pane_title, &agent.name)).then_some(pane_title);
                    (pinned_heading.to_owned(), title)
                } else {
                    (pane_title, None)
                };
                pinned.rows.push(AgentPaneRow {
                    pane,
                    window: w.id,
                    space: None,
                    tab: None,
                    favorite: false,
                    heading: line,
                    title,
                    place: place.to_owned(),
                    agent,
                });
            }
            groups.push(pinned);
        }
        groups
    }

    /// The status of the space `space` of `window`: the most urgent state of its panes, in
    /// the order of [`AgentPaneState`]. The state of a pane is that of a row of the agents
    /// list, also for a pane that is not an agent pane. The panes are those of
    /// [`Workspace::panes_of_space`], so a pinned pane gives no state. `None` when no pane of
    /// the space reports a state, or when `space` is not a space of `window`.
    pub fn space_state(&self, window: WindowId, space: SpaceId) -> Option<AgentPaneState> {
        if self.window_of_space(space)? != window {
            return None;
        }
        self.panes_of_space(space)
            .into_iter()
            .filter_map(|pane| self.pane_state(pane))
            .filter(|&state| state != AgentPaneState::Unknown)
            .min()
    }

    /// The state of `pane` by its reports and by the result that the core keeps for it,
    /// also for a pane that is not an agent pane. First match: a `blocked` record; an
    /// `error` record or OSC 9;4 error; a `done` record or a result that the user did not
    /// see; a `working` record or OSC 9;4 progress; an `idle` record or a seen result. Else
    /// `Unknown`. `None` when the pane is not open.
    pub fn pane_state(&self, pane: PaneId) -> Option<AgentPaneState> {
        let status = self.session(pane)?.status();
        Some(AgentPaneState::of(&status, self.finished(pane)))
    }

    /// The finished work that the core keeps for `pane`, only while the foreground program
    /// is an agent program of `agent_programs`. A pane that only reports has its reports
    /// alone: after the user saw its result, it is not an agent pane.
    fn finished(&self, pane: PaneId) -> Option<Finished> {
        let names = self.agent_panes.programs.get(&pane)?;
        matching_program(&self.config.sidebar.agent_programs, names)?;
        self.agent_panes.finished(pane)
    }

    /// The user went to `pane` or left it, or acted in it: the user saw its result, so its
    /// `done` records end and its row shows `Idle`. A result that comes in the focused pane
    /// does not end by itself, because the user can look away from the screen. `error` records
    /// stay until a key press. Nothing is seen while navigation mode moves the focus through
    /// the panes: the focus history pauses then too. Whether there was a new result.
    pub(super) fn see_result(&mut self, pane: PaneId) -> bool {
        if self.focus_history_paused() || !self.session(pane).is_some_and(Session::viewed) {
            return false;
        }
        if let Some(state) = self.panes.get_mut(&pane) {
            state.done_in_focus = false;
        }
        self.agent_panes.saw(pane);
        self.refresh_timestamps(pane);
        self.refresh_prompt_marks(pane);
        true
    }

    /// Whether the result of `pane` came while the user was in the pane, and did not end yet.
    pub(super) fn done_in_focus(&self, pane: PaneId) -> bool {
        self.panes
            .get(&pane)
            .is_some_and(|state| state.done_in_focus)
    }

    /// The panes in other windows with a result that came while the user was in the pane: the
    /// user left them when `window` gets the keyboard focus. Not a pane that `window` shows in
    /// focus too. The loss of the focus does not tell another window from another application.
    pub(super) fn results_left_for(&self, window: WindowId) -> Vec<PaneId> {
        let here = self.focused_pane(window);
        // `window_of` a pane of the shared spaces is the last used window, also `window`.
        let shared = self.shares(window);
        let in_focus = self.panes.iter().filter(|(_, state)| state.done_in_focus);
        in_focus
            .map(|(&pane, _)| pane)
            .filter(|&pane| Some(pane) != here)
            .filter(|&pane| shared || self.window_of(pane) != Some(window))
            .collect()
    }

    /// The user acts in `pane` (typing, a paste, a click, a scroll): the result ends when the
    /// pane is in view. Call it before the input goes to the program: the program can answer at
    /// once with a new result, which must stay.
    pub(super) fn acknowledge_result(&mut self, pane: PaneId) {
        if self.pane_in_view(pane) {
            self.see_result_in_focus(pane);
        }
    }

    /// As [`Workspace::see_result`], for a result in the pane that the user is in, or came back
    /// to from another application. The user did not go to the pane for the result, so its row
    /// keeps its `Done` place in the `priority` order instead of falling to the idle ones until
    /// the pane is released ([`Workspace::release_first_agent`]).
    pub(super) fn see_result_in_focus(&mut self, pane: PaneId) {
        let window = self.window_of(pane);
        let focused = window.and_then(|window| self.focused_pane(window)) == Some(pane);
        // A more urgent record gives the pane its place and its time.
        let was_done = self.pane_state(pane) == Some(AgentPaneState::Done);
        if self.see_result(pane) && focused && was_done {
            let time = self.agents_batch_time();
            let state = self.pane_state(pane).unwrap_or(AgentPaneState::Unknown);
            let is_agent = self.is_agent_pane(pane);
            let host_time = self.session(pane).map_or(0, Session::work_time);
            let (recency, dirty) =
                (self.agent_panes).note_seen_done(pane, state, is_agent, host_time, time);
            self.agent_panes.held = Some(HeldAgent { pane, recency });
            self.agent_panes.revision += 1;
            self.checkpoint_dirty |= dirty;
        }
    }

    /// The time for all changes of the work in the panes that are handled together.
    pub(super) fn agents_batch_time(&self) -> u64 {
        self.agent_panes.batch_time(diagnostics::now_unix_ms())
    }

    /// A number that changes each time the agents list can change: what changes the
    /// activity list ([`Workspace::activity_revision`]), the foreground program of a pane,
    /// `[sidebar]`, or the spaces ([`Workspace::spaces_revision`]: a row names its space).
    /// While the list shows, read it again when this number is different after
    /// [`Workspace::poll_events`] and the handling of its events.
    pub fn agent_panes_revision(&self) -> u64 {
        // Two counters that only grow: the sum changes when one of them changes.
        self.agent_panes.revision + self.spaces_revision()
    }

    /// Whether `pane` is an agent pane (ADR 0031): its foreground program matches
    /// `[sidebar] agent_programs`, or a program in it reports OSC 7501 or OSC 21337. It
    /// never asks the PTY.
    pub(super) fn is_agent_pane(&self, pane: PaneId) -> bool {
        let Some(session) = self.session(pane) else {
            return false;
        };
        let names = self
            .agent_panes
            .programs
            .get(&pane)
            .map_or(&[][..], Vec::as_slice);
        matching_program(&self.config.sidebar.agent_programs, names).is_some()
            || reports_agent(&session.status())
    }

    /// What makes `pane` an agent pane, `None` when it is not an agent pane. It never asks the PTY: the
    /// foreground program is the name the worker thread read last.
    pub fn agent_pane(&self, pane: PaneId) -> Option<AgentPane> {
        let status = self.session(pane)?.status();
        let names = self
            .agent_panes
            .programs
            .get(&pane)
            .map_or(&[][..], Vec::as_slice);
        let (name, state) = detect(
            &self.config.sidebar.agent_programs,
            names,
            &status,
            self.finished(pane),
        )?;
        Some(AgentPane {
            name: name.unwrap_or_else(|| self.pane_title(pane)),
            state,
            label: status.label,
        })
    }

    /// The pane where `next_agent` (`previous_agent` when not `forward`) goes from
    /// `current`, in the order of the agents list of its window.
    fn next_agent_pane(&self, current: PaneId, forward: bool) -> Option<PaneId> {
        let window = self.window_of(current)?;
        let rows: Vec<PaneId> = self
            .agent_panes(window)
            .iter()
            .map(|row| row.pane)
            .collect();
        cycle(&rows, current, forward)
    }

    /// The pane where `first_agent` goes from `current`: the next unvisited agent pane in
    /// the `priority` order, also when the list shows the `spaces` order. When the list is of
    /// the space on screen only, it looks in all windows: it is the way to an agent that
    /// needs the user in a space or on a machine that does not show. The held row has no
    /// effect here, so the action on it goes on to the next agent. While any pane needs
    /// attention (or once a triage cycle started), candidates are limited to attention panes;
    /// otherwise a fresh cycle includes all agent panes. A finished `current` alone does not
    /// limit them. `None` when no candidate other than `current` exists.
    fn first_agent_pane(&self, current: PaneId) -> Option<PaneId> {
        self.first_agent_pick(current).map(|pick| pick.pane)
    }

    /// Candidate selection for [`Workspace::first_agent_pane`] and
    /// [`Workspace::go_to_first_agent_pane`].
    fn first_agent_pick(&self, current: PaneId) -> Option<FirstAgentPick> {
        let window = self.window_of(current)?;
        let scope = match self.agents_scope() {
            AgentsScope::Space => AgentsScope::All,
            scope => scope,
        };
        let mut rows: Vec<AgentPaneRow> = self
            .agent_groups(window, scope)
            .into_iter()
            .flat_map(|group| group.rows)
            .collect();
        rows.sort_by_key(|row| self.priority_key(row));
        let triage_only = self
            .agent_panes
            .cycle
            .as_ref()
            .is_some_and(|c| c.triage_only)
            || rows.iter().any(|r| {
                let finished_here = r.pane == current && r.agent.state == AgentPaneState::Done;
                r.agent.state.needs_attention() && !finished_here
            });
        if triage_only {
            rows.retain(|r| r.agent.state.needs_attention());
        }
        if rows.iter().all(|r| r.pane == current) {
            return None;
        }
        let current_in_candidates = rows.iter().any(|r| r.pane == current);
        let (pane, wrapped) = match &self.agent_panes.cycle {
            Some(cycle) => match rows
                .iter()
                .find(|r| r.pane != current && !cycle.visited.contains(&r.pane))
            {
                Some(row) => (row.pane, false),
                None => (rows.iter().find(|r| r.pane != current)?.pane, true),
            },
            None => (rows.iter().find(|r| r.pane != current)?.pane, false),
        };
        Some(FirstAgentPick {
            pane,
            triage_only,
            wrapped,
            current_in_candidates,
        })
    }

    /// The sort key of `row` in the `priority` order.
    fn priority_key(&self, row: &AgentPaneRow) -> (AgentPaneState, Reverse<u64>) {
        (row.agent.state, self.agent_panes.recency(row.pane))
    }

    /// The sort key of `row` as shown in the `priority` sidebar list: [`Workspace::priority_key`],
    /// except a held pane keeps its `Done` key while `Idle` or `Unknown` so it stays in place
    /// instead of dropping below `Working` panes or jumping ahead of `Blocked`/`Error` panes.
    fn list_priority_key(&self, row: &AgentPaneRow) -> (AgentPaneState, Reverse<u64>) {
        let key = self.priority_key(row);
        match self.agent_panes.held {
            Some(held)
                if held.pane == row.pane
                    && matches!(
                        row.agent.state,
                        AgentPaneState::Idle | AgentPaneState::Unknown
                    ) =>
            {
                (AgentPaneState::Done, held.recency)
            }
            _ => key,
        }
    }

    /// The pane where `first_agent`, `next_agent` or `previous_agent` goes from `current`.
    pub(super) fn agent_pane_for(&self, action: Action, current: PaneId) -> Option<PaneId> {
        match action {
            Action::FirstAgent => self.first_agent_pane(current),
            _ => self.next_agent_pane(current, action == Action::NextAgent),
        }
    }

    /// Reset the consecutive `first_agent` priority cycle and any held-prefix cycling state.
    pub(super) fn end_first_agent_cycle(&mut self) {
        self.agent_panes.cycle = None;
        self.end_held_prefix_cycle();
    }

    /// `first_agent`, `next_agent` or `previous_agent` on `current`. A pane in another window
    /// gets the focus as with `pytty focus --pane`: its window comes to the front
    /// ([`Workspace::activate_pane`]).
    pub(super) fn go_to_agent_pane(&mut self, action: Action, current: PaneId) -> bool {
        if action == Action::FirstAgent {
            return self.go_to_first_agent_pane(current);
        }
        let Some(pane) = self.next_agent_pane(current, action == Action::NextAgent) else {
            return false;
        };
        if self.window_of(pane) == self.window_of(current) {
            self.focus_pane(pane)
        } else {
            self.activate_pane(pane)
        }
    }

    /// Perform `first_agent`, preserving and updating the consecutive priority cycle across
    /// the internal focus or window activation.
    fn go_to_first_agent_pane(&mut self, current: PaneId) -> bool {
        let Some(pick) = self.first_agent_pick(current) else {
            return false;
        };
        let pane = pick.pane;
        let done_recency = (self.pane_state(pane) == Some(AgentPaneState::Done))
            .then(|| self.agent_panes.recency(pane));
        let target_window = self.window_of(pane);
        let went = if target_window == self.window_of(current) {
            self.focus_pane_inner(pane)
        } else {
            self.activate_pane_inner(pane)
        };
        if went {
            let next_held = done_recency.map(|recency| HeldAgent { pane, recency });
            if self.agent_panes.held != next_held {
                self.agent_panes.held = next_held;
                self.agent_panes.revision += 1;
            }
            if let Some(window) = target_window {
                match &mut self.agent_panes.cycle {
                    Some(cycle) => {
                        cycle.triage_only |= pick.triage_only;
                        cycle.window = window;
                        if pick.wrapped {
                            cycle.visited.clear();
                        }
                        cycle.visited.insert(pane);
                    }
                    None => {
                        let mut visited = HashSet::new();
                        if pick.current_in_candidates {
                            visited.insert(current);
                        }
                        visited.insert(pane);
                        self.agent_panes.cycle = Some(PriorityCycle {
                            visited,
                            triage_only: pick.triage_only,
                            window,
                        });
                    }
                }
            }
        }
        went
    }

    /// Let the held pane (whose `Done` result was just seen via `first_agent` or in focus)
    /// take its own place in the `priority` order when its program starts new work or enters
    /// another active state, when another pane has the focus in its window, or when it closed.
    /// Navigation mode only passes panes: it ends nothing. Whether the list changed.
    fn release_first_agent(&mut self) -> bool {
        let Some(held) = self.agent_panes.held else {
            return false;
        };
        let pane = held.pane;
        let window = self.window_of(pane);
        let focused = window.and_then(|window| self.focused_pane(window)) == Some(pane);
        let left = !focused && !(window.is_some() && self.focus_history_paused());
        let active = matches!(
            self.pane_state(pane),
            Some(AgentPaneState::Working | AgentPaneState::Blocked | AgentPaneState::Error)
        );
        if !left && !active {
            return false;
        }
        self.agent_panes.held = None;
        true
    }

    /// `window` got the keyboard focus: the user left a held pane of another window.
    pub(super) fn release_first_agent_outside(&mut self, window: WindowId) {
        if let Some(held) = self.agent_panes.held
            && self.window_of(held.pane) != Some(window)
        {
            self.agent_panes.held = None;
            self.agent_panes.revision += 1;
        }
    }

    /// In `poll_events`, after the events of the panes: give the worker the panes and the
    /// panes to read at once, take the program names it read, and count the changes of the
    /// list. `time` is the time of the batch ([`Workspace::agents_batch_time`]).
    pub(super) fn update_agent_panes(&mut self, time: u64) {
        let mut changed = self.events.iter().any(activity::changes_list);
        let mut refresh_panes = HashSet::new();
        let mut prompted = HashSet::new();
        for event in &self.events {
            if let WorkspaceEvent::Pane { pane, event } = event {
                if matches!(event, Event::Semantic(SemanticMark::PromptStart { .. })) {
                    prompted.insert(*pane);
                    // Before `pane_event` removes the record. Not for each prompt: the
                    // frontends read the list again after a change.
                    changed |= self.agent_panes.prompt_ends_work(*pane);
                }
                self.agent_panes.pane_event(*pane, event);
                if matches!(event, Event::StatusChanged(_)) {
                    refresh_panes.insert(*pane);
                }
            }
        }
        let mut dirty_membership =
            self.agent_watcher_dirty || self.panes.len() != self.agent_panes.synced_pane_count;
        if self.config.sidebar.agent_programs.is_empty() {
            // No name can match: the worker has no work.
            self.agent_panes.watcher = None;
            changed |= !self.agent_panes.programs.is_empty();
            self.agent_panes.programs.clear();
        } else if self.start_agent_panes_watcher() {
            dirty_membership |= self.agent_watcher_dirty;
            let sync_panes = dirty_membership.then(|| {
                self.panes
                    .iter()
                    .map(|(&pane, state)| {
                        let prompts = self.prompt_panes.contains(&pane);
                        (pane, Arc::downgrade(&state.session), prompts)
                    })
                    .collect()
            });
            if let Some(watcher) = &self.agent_panes.watcher {
                let asked: Vec<PaneId> = self.events.iter().filter_map(asks_for_program).collect();
                let read = watcher.sync(sync_panes, &asked);
                self.agent_watcher_dirty = false;
                self.agent_panes.synced_pane_count = self.panes.len();
                for (pane, names) in read {
                    changed = true;
                    refresh_panes.insert(pane);
                    let programs = &self.config.sidebar.agent_programs;
                    self.agent_panes.program_read(pane, names, programs);
                }
            }
            if dirty_membership {
                let programs = &mut self.agent_panes.programs;
                programs.retain(|pane, _| self.panes.contains_key(pane));
            }
        }
        if dirty_membership {
            let records = &mut self.agent_panes.records;
            records.retain(|pane, _| self.panes.contains_key(pane));
            if let Some(cycle) = &mut self.agent_panes.cycle {
                cycle.visited.retain(|pane| self.panes.contains_key(pane));
            }
        }
        changed |= self.release_first_agent();
        if changed {
            let panes = self.panes.keys();
            let panes: Vec<PaneWork> = panes
                .filter_map(|&pane| {
                    Some(PaneWork {
                        pane,
                        state: self.pane_state(pane)?,
                        is_agent: self.is_agent_pane(pane),
                        prompted: prompted.contains(&pane),
                        host_time: self.session(pane)?.work_time(),
                    })
                })
                .collect();
            if self.agent_panes.update_work(panes.into_iter(), time) {
                self.checkpoint_dirty = true;
            }
            self.agent_panes.revision += 1;
            for pane in refresh_panes {
                self.refresh_agent_decorations(pane);
            }
        }
    }

    /// Start the worker at the first use; false when its thread cannot start.
    fn start_agent_panes_watcher(&mut self) -> bool {
        let agent_panes = &mut self.agent_panes;
        if agent_panes.watcher.is_none() && !agent_panes.no_thread {
            let notifier = self.notifier.clone();
            let pending = self.notify_pending.clone();
            let notify = move || {
                if !pending.swap(true, Ordering::AcqRel) {
                    notifier(Notify::Workspace);
                }
            };
            match Watcher::start(notify) {
                Ok(watcher) => {
                    agent_panes.watcher = Some(watcher);
                    self.agent_watcher_dirty = true;
                }
                Err(err) => {
                    log::warn!("the agents list knows no program names: {err}");
                    agent_panes.no_thread = true;
                }
            }
        }
        agent_panes.watcher.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status::ProgramRecord;

    fn record(state: ProgramState, app: Option<&str>) -> ProgramRecord {
        ProgramRecord {
            id: None,
            state,
            kind: None,
            progress: None,
            app: app.map(str::to_owned),
            title: None,
            msg: None,
        }
    }

    fn status(records: Vec<ProgramRecord>) -> PaneStatus {
        PaneStatus {
            records,
            ..PaneStatus::default()
        }
    }

    fn programs() -> Vec<String> {
        crate::config::default_agent_programs()
    }

    /// The names of a pane whose foreground program is not known.
    const NONE: &[&str] = &[];

    #[test]
    fn a_program_of_the_list_makes_an_agent_pane_with_an_unknown_state() {
        let found = detect(&programs(), &["claude"], &PaneStatus::default(), None);
        assert_eq!(
            found,
            Some((Some("claude".to_owned()), AgentPaneState::Unknown))
        );
        assert_eq!(
            detect(&programs(), &["zsh"], &PaneStatus::default(), None),
            None
        );
        assert_eq!(
            detect(&programs(), NONE, &PaneStatus::default(), None),
            None
        );
        // The user can add names; an empty list matches no program.
        let mine = vec!["aider".to_owned()];
        assert!(detect(&mine, &["aider"], &PaneStatus::default(), None).is_some());
        assert_eq!(detect(&[], &["claude"], &PaneStatus::default(), None), None);
    }

    /// The texts of a row, which each frontend shows and gives the screen reader.
    #[test]
    fn a_row_says_its_state_in_words_and_an_osc_21337_label_for_unknown() {
        let row = |state, label: Option<&str>| AgentPaneRow {
            pane: PaneId::from_raw(1),
            window: WindowId::from_raw(1),
            space: None,
            tab: None,
            favorite: false,
            heading: "1 zsh".to_owned(),
            title: None,
            place: "pytty \u{b7} 1 zsh".to_owned(),
            agent: AgentPane {
                name: "claude".to_owned(),
                state,
                label: label.map(str::to_owned),
            },
        };
        let working = row(AgentPaneState::Working, Some("Thinking"));
        assert_eq!(working.agent.subtitle(), "claude \u{b7} Thinking");
        // The whole place, also under a heading row.
        assert_eq!(
            working.accessible_label(),
            "claude, Working, pytty \u{b7} 1 zsh"
        );
        let labelled = row(AgentPaneState::Unknown, Some("Thinking"));
        assert_eq!(
            labelled.accessible_label(),
            "claude, Thinking, pytty \u{b7} 1 zsh"
        );
        let unknown = row(AgentPaneState::Unknown, None);
        assert_eq!(unknown.agent.subtitle(), "claude");
        assert_eq!(unknown.agent.state_text(), None);
        assert_eq!(unknown.accessible_label(), "claude, pytty \u{b7} 1 zsh");
    }

    #[test]
    fn program_names_match_as_session_restore_matches_them() {
        // Only Windows ignores the case and a final `.exe`.
        let windows = cfg!(windows);
        let found = |program| detect(&programs(), &[program], &PaneStatus::default(), None);
        assert!(found("claude").is_some());
        assert_eq!(found("Claude").is_some(), windows);
        assert_eq!(found("claude.exe").is_some(), windows);
        // The name of the list shows, not the spelling of the process.
        if windows {
            assert_eq!(found("Codex.EXE").unwrap().0.as_deref(), Some("codex"));
        }
        assert!(found("claude-code").is_none(), "only whole names");
    }

    /// The names that macOS gives (`proc_name`, then `argv[0]` when it is another name):
    /// one of them is enough, and the name of the list shows.
    #[test]
    fn either_name_of_the_program_matches() {
        let found = |names: &[&str]| detect(&programs(), names, &PaneStatus::default(), None);
        let name = |names: &[&str]| found(names).and_then(|(name, _)| name);
        // The official installer of claude: a symlink to `versions/2.1.345`.
        assert_eq!(name(&["2.1.345", "claude"]).as_deref(), Some("claude"));
        // npm: a symlink to `bin/claude.exe`, `bin/opencode.exe`.
        assert_eq!(name(&["claude.exe", "claude"]).as_deref(), Some("claude"));
        assert_eq!(
            name(&["opencode.exe", "opencode"]).as_deref(),
            Some("opencode")
        );
        // pi, which node runs, after it sets its process title.
        assert_eq!(name(&["node", "pi"]).as_deref(), Some("pi"));
        assert_eq!(found(&["node"]), None, "before the title");
        // A title with a slash in its text is one name (`argv0_name` of pytty-pty).
        assert_eq!(found(&["node", "pi - fix /tmp/claude"]), None);
        // The Homebrew cask of agy.
        assert_eq!(name(&["antigravity"]).as_deref(), Some("antigravity"));
        // Matches as before: codex of npm, the official installers of opencode and agy.
        for program in ["codex", "opencode", "agy"] {
            assert_eq!(name(&[program]).as_deref(), Some(program));
        }
        assert_eq!(found(&["zsh", "-zsh"]), None);
    }

    #[test]
    fn an_osc_7501_report_makes_an_agent_pane_named_by_its_app() {
        let blocked = status(vec![
            record(ProgramState::Working, Some("deploy")),
            record(ProgramState::Blocked, Some("deploy")),
        ]);
        assert_eq!(
            detect(&programs(), &["sh"], &blocked, None),
            Some((Some("deploy".to_owned()), AgentPaneState::Blocked))
        );
        // Without `app`: the foreground program, else (`None`) the title of the pane.
        let working = status(vec![record(ProgramState::Working, None)]);
        assert_eq!(
            detect(&programs(), &["sh"], &working, None),
            Some((Some("sh".to_owned()), AgentPaneState::Working))
        );
        assert_eq!(
            detect(&programs(), NONE, &working, None),
            Some((None, AgentPaneState::Working))
        );
        // A program of the list keeps its name over the app of its report.
        let named = status(vec![record(ProgramState::Done, Some("Claude Code"))]);
        assert_eq!(
            detect(&programs(), &["claude"], &named, None),
            Some((Some("claude".to_owned()), AgentPaneState::Done))
        );
    }

    #[test]
    fn an_osc_21337_status_makes_an_agent_pane_with_an_unknown_state() {
        let label = PaneStatus {
            label: Some("Waiting".to_owned()),
            ..PaneStatus::default()
        };
        assert_eq!(
            detect(&programs(), &["k3"], &label, None),
            Some((Some("k3".to_owned()), AgentPaneState::Unknown))
        );
        let dot = PaneStatus {
            indicator: Some(pytty_frame::Rgb::new(0xff, 0xa5, 0x00)),
            ..PaneStatus::default()
        };
        assert!(detect(&programs(), &["k3"], &dot, None).is_some());
    }

    #[test]
    fn osc_9_4_progress_alone_makes_no_agent_pane() {
        let progress = PaneStatus {
            progress: Some(pytty_vt::Progress::Set(40)),
            ..PaneStatus::default()
        };
        assert_eq!(detect(&programs(), &["cargo"], &progress, None), None);
        // An agent pane with progress works.
        assert_eq!(
            detect(&programs(), &["codex"], &progress, None),
            Some((Some("codex".to_owned()), AgentPaneState::Working))
        );
    }

    #[test]
    fn the_state_follows_the_activity_groups_plus_idle_and_unknown() {
        use ProgramState::{Blocked, Done, Error, Idle, Working};
        let of = |states: &[ProgramState]| {
            AgentPaneState::of(
                &status(states.iter().map(|&s| record(s, None)).collect()),
                None,
            )
        };
        assert_eq!(of(&[Working, Blocked]), AgentPaneState::Blocked);
        assert_eq!(of(&[Done, Error]), AgentPaneState::Error);
        assert_eq!(of(&[Idle, Done]), AgentPaneState::Done);
        assert_eq!(of(&[Idle, Working]), AgentPaneState::Working);
        assert_eq!(of(&[Idle]), AgentPaneState::Idle);
        assert_eq!(of(&[]), AgentPaneState::Unknown);
        let failed = PaneStatus {
            progress: Some(pytty_vt::Progress::Error(None)),
            ..status(vec![record(Idle, None)])
        };
        assert_eq!(AgentPaneState::of(&failed, None), AgentPaneState::Error);
        // The order of `priority`.
        let mut states = [
            AgentPaneState::Unknown,
            AgentPaneState::Idle,
            AgentPaneState::Working,
            AgentPaneState::Done,
            AgentPaneState::Error,
            AgentPaneState::Blocked,
        ];
        states.sort();
        let ids: Vec<_> = states.iter().map(|s| s.id()).collect();
        assert_eq!(
            ids,
            ["blocked", "error", "done", "working", "idle", "unknown"]
        );
    }

    /// The first match of the rule of `Workspace::pane_state`: the reports first, then the
    /// finished work that the core keeps for the pane.
    #[test]
    fn the_state_of_a_pane_takes_the_first_match() {
        use ProgramState::{Blocked, Done, Error, Idle, Working};
        let of = |states: &[ProgramState], finished| {
            let records = states.iter().map(|&s| record(s, None)).collect();
            AgentPaneState::of(&status(records), finished)
        };
        let not_seen = Some(Finished::Unseen);
        let seen = Some(Finished::Seen);
        assert_eq!(of(&[Blocked], not_seen), AgentPaneState::Blocked);
        assert_eq!(of(&[Error], not_seen), AgentPaneState::Error);
        let failed = PaneStatus {
            progress: Some(pytty_vt::Progress::Error(None)),
            ..PaneStatus::default()
        };
        assert_eq!(AgentPaneState::of(&failed, seen), AgentPaneState::Error);
        assert_eq!(of(&[Done], seen), AgentPaneState::Done);
        assert_eq!(of(&[Working], not_seen), AgentPaneState::Done);
        assert_eq!(of(&[], not_seen), AgentPaneState::Done);
        assert_eq!(of(&[Working, Idle], seen), AgentPaneState::Working);
        let progress = PaneStatus {
            progress: Some(pytty_vt::Progress::Indeterminate),
            ..PaneStatus::default()
        };
        assert_eq!(AgentPaneState::of(&progress, seen), AgentPaneState::Working);
        assert_eq!(of(&[Idle], None), AgentPaneState::Idle);
        assert_eq!(of(&[], seen), AgentPaneState::Idle);
        assert_eq!(of(&[], None), AgentPaneState::Unknown);
    }

    /// A `done` report is finished work that the user did not see. It is seen when its
    /// record ends with no new work (a key press, or the pane came into view), and new work
    /// ends it.
    #[test]
    fn the_core_keeps_the_finished_work_of_a_pane() {
        use ProgramState::{Done, Error, Working};
        let pane = PaneId::from_raw(1);
        let mut panes = AgentPanes::default();
        let report = |panes: &mut AgentPanes, states: &[ProgramState]| {
            let records = states.iter().map(|&s| record(s, None)).collect();
            panes.status_changed(pane, &status(records));
            panes.finished(pane)
        };
        let (unseen, seen) = (Some(Finished::Unseen), Some(Finished::Seen));
        assert_eq!(report(&mut panes, &[Working]), None);
        assert_eq!(report(&mut panes, &[Done]), unseen);
        assert_eq!(report(&mut panes, &[Error, Done]), unseen);
        assert_eq!(
            report(&mut panes, &[Error]),
            seen,
            "the pane came into view"
        );
        assert_eq!(report(&mut panes, &[]), seen);
        assert_eq!(report(&mut panes, &[Working]), None, "new work");
        assert_eq!(report(&mut panes, &[Done]), unseen);
        panes.saw(pane);
        assert_eq!(panes.finished(pane), seen);
        assert_eq!(panes.finished(PaneId::from_raw(2)), None);
    }

    /// Agent panes in these states, with no prompt.
    fn agents<const N: usize>(
        states: [(PaneId, AgentPaneState); N],
    ) -> impl Iterator<Item = PaneWork> {
        states.into_iter().map(|(pane, state)| PaneWork {
            pane,
            state,
            is_agent: true,
            prompted: false,
            host_time: 0,
        })
    }

    /// In each state the newest work is first. To see a result keeps the time of its end.
    #[test]
    fn the_priority_order_has_the_newest_work_first() {
        use AgentPaneState::{Blocked, Done, Idle, Unknown, Working};
        let [a, b, c] = [1, 2, 3].map(PaneId::from_raw);
        let mut panes = AgentPanes::default();
        let since = |panes: &AgentPanes, pane| panes.recency(pane).0;
        assert!(!panes.update_work(agents([(a, Unknown), (b, Idle)]), 10));
        assert_eq!((since(&panes, a), since(&panes, b)), (0, 0), "not known");
        assert!(panes.update_work(agents([(a, Working), (b, Working)]), 20));
        assert_eq!(panes.recency(a), panes.recency(b), "one batch");
        assert!(panes.update_work(agents([(a, Done), (b, Working)]), 30));
        assert!(panes.update_work(agents([(a, Done), (b, Done)]), 40));
        assert!(!panes.update_work(agents([(a, Idle), (b, Done)]), 50));
        assert!(!panes.update_work(agents([(a, Idle), (b, Idle)]), 60));
        assert_eq!((since(&panes, a), since(&panes, b)), (30, 40), "seen");
        assert!(panes.recency(b) < panes.recency(a), "b ended last");
        // An answer to a question is new work, and the end of work with no `done` counts.
        assert!(panes.update_work(agents([(a, Blocked), (b, Idle)]), 70));
        assert!(panes.update_work(agents([(a, Working), (b, Idle)]), 80));
        assert!(panes.update_work(agents([(a, Idle), (b, Idle)]), 90));
        assert_eq!(since(&panes, a), 90);
        // The clock went back, and a pane closed.
        assert!(panes.update_work(agents([(b, Idle), (c, Working)]), panes.batch_time(5)));
        assert_eq!((since(&panes, a), since(&panes, c)), (0, 91));
    }

    /// The times come back from `session.toml`: a pane has no state until its program reports,
    /// and work that ended meanwhile is new.
    #[test]
    fn the_priority_order_comes_back_after_a_restart() {
        use AgentPaneState::{Done, Idle, Unknown, Working};
        let [a, b, c] = [1, 2, 3].map(PaneId::from_raw);
        let mut old = AgentPanes::default();
        old.update_work(agents([(a, Done), (b, Working), (c, Unknown)]), 10);
        old.update_work(agents([(a, Idle), (b, Working), (c, Unknown)]), 20);
        assert_eq!(old.saved_work(c), None, "nothing to keep");
        let mut panes = AgentPanes::default();
        for pane in [a, b] {
            let (state, since) = old.saved_work(pane).unwrap();
            panes.restore_work(pane, &state, since);
        }
        assert!(!panes.update_work(agents([(a, Unknown), (b, Unknown)]), 30));
        assert!(panes.update_work(agents([(a, Idle), (b, Done)]), 40));
        assert_eq!((panes.recency(a).0, panes.recency(b).0), (10, 40));
        panes.restore_work(c, "of a newer pytty", 50);
        assert_eq!(panes.recency(c).0, 0);
    }

    /// When a pane is no agent pane, or its agent ended at a prompt, its time goes.
    #[test]
    fn exited_agent_clears_work_and_saved_work() {
        use AgentPaneState::{Done, Idle, Unknown};
        let pane = PaneId::from_raw(1);
        let idle_agent = || {
            let mut panes = AgentPanes::default();
            assert!(panes.update_work(agents([(pane, Done)]), 30));
            assert!(!panes.update_work(agents([(pane, Idle)]), 40));
            assert_eq!(panes.recency(pane).0, 30);
            panes
        };
        for (is_agent, prompted) in [(false, false), (true, true)] {
            let mut panes = idle_agent();
            let ended = PaneWork {
                pane,
                state: Unknown,
                is_agent,
                prompted,
                host_time: 0,
            };
            assert!(panes.update_work([ended].into_iter(), 50));
            assert_eq!(panes.recency(pane).0, 0);
            assert_eq!(panes.saved_work(pane), None);
            assert_eq!(panes.newest, 30, "a removal is no new work");
        }
    }

    /// The time that a `tyttyy` session keeps is the same on all devices: it also counts
    /// for a pane that was idle when this pytty saw it for the first time.
    #[test]
    fn the_time_of_the_host_comes_first() {
        use AgentPaneState::{Done, Idle};
        let pane = PaneId::from_raw(1);
        let of = |state, host_time| {
            [PaneWork {
                pane,
                state,
                is_agent: true,
                prompted: false,
                host_time,
            }]
            .into_iter()
        };
        let mut panes = AgentPanes::default();
        panes.restore_work(pane, "idle", 5);
        assert!(panes.update_work(of(Idle, 20), 90), "worked while away");
        assert_eq!(panes.recency(pane).0, 20);
        assert!(!panes.update_work(of(Idle, 20), 91));
        assert!(panes.update_work(of(Done, 30), 92));
        assert_eq!(
            panes.note_seen_done(pane, Idle, true, 30, 93).0,
            Reverse(30)
        );
        assert!(!panes.update_work(of(Idle, 30), 94));
        assert_eq!(panes.recency(pane).0, 30);
    }

    #[test]
    fn a_prompt_keeps_the_time_of_an_unseen_result() {
        use AgentPaneState::{Done, Error};
        let pane = PaneId::from_raw(1);
        for state in [Done, Error] {
            let mut panes = AgentPanes::default();
            assert!(panes.update_work(agents([(pane, state)]), 30));
            for time in [40, 50] {
                let prompt = PaneWork {
                    pane,
                    state,
                    is_agent: true,
                    prompted: true,
                    host_time: 0,
                };
                assert!(!panes.update_work([prompt].into_iter(), time));
                assert_eq!(panes.recency(pane).0, 30, "{state:?}");
            }
        }
    }

    #[test]
    fn a_seen_result_of_a_pane_that_only_reports_leaves_no_work() {
        use AgentPaneState::{Unknown, Working};
        let pane = PaneId::from_raw(1);
        let mut panes = AgentPanes::default();
        assert!(panes.update_work(agents([(pane, Working)]), 30));
        assert_eq!(
            panes.note_seen_done(pane, Unknown, false, 0, 40),
            (Reverse(40), true)
        );
        assert_eq!(panes.saved_work(pane), None);
    }

    /// The name of the agent can come after the first read of the pane, and the old output
    /// has old prompts: the restored time stays until the agent was there and ended.
    #[test]
    fn restored_work_stays_until_its_agent_ends() {
        use AgentPaneState::Unknown;
        let pane = PaneId::from_raw(1);
        let mut panes = AgentPanes::default();
        panes.restore_work(pane, "idle", 30);
        for (is_agent, prompted, changed, since) in [
            (false, false, false, 30),
            (false, true, false, 30),
            (true, false, false, 30),
            (false, false, true, 0),
        ] {
            let work = PaneWork {
                pane,
                state: Unknown,
                is_agent,
                prompted,
                host_time: 0,
            };
            assert_eq!(panes.update_work([work].into_iter(), 40), changed);
            assert_eq!(panes.recency(pane).0, since);
        }
    }

    #[test]
    fn one_batch_has_one_time() {
        use AgentPaneState::{Done, Idle};
        let [a, b] = [1, 2].map(PaneId::from_raw);
        let mut panes = AgentPanes::default();
        let time = panes.batch_time(30);
        panes.note_seen_done(a, Idle, true, 0, time);
        assert!(panes.update_work(agents([(a, Idle), (b, Done)]), time));
        assert_eq!(panes.recency(a), Reverse(30));
        assert_eq!(panes.recency(a), panes.recency(b));
        assert_eq!(panes.batch_time(30), 31, "the next batch is newer");
    }

    #[test]
    fn note_seen_done_uses_unix_ms_and_records_unobserved_work() {
        use AgentPaneState::{Done, Idle};
        const TIME: u64 = 1_700_000_000_000;
        let [a, b] = [1, 2].map(PaneId::from_raw);
        let mut panes = AgentPanes::default();
        assert_eq!(
            panes.note_seen_done(a, Idle, true, 0, TIME),
            (Reverse(TIME), true)
        );
        assert_eq!(panes.saved_work(a), Some(("idle".to_owned(), TIME)));

        // The result came before the user saw it: it keeps its time.
        let mut panes = AgentPanes::default();
        assert!(panes.update_work(agents([(b, Done)]), TIME));
        assert_eq!(
            panes.note_seen_done(b, Idle, true, 0, TIME + 50_000),
            (Reverse(TIME), false)
        );
        assert_eq!(panes.saved_work(b), Some(("idle".to_owned(), TIME)));
    }

    /// The finished work of a pane ends at the next prompt, and when its program stops being
    /// an agent program.
    #[test]
    fn the_finished_work_ends_with_the_program() {
        let pane = PaneId::from_raw(1);
        let names = |names: &[&str]| Some(names.iter().map(|&n| n.to_owned()).collect());
        let done = Event::StatusChanged(status(vec![record(ProgramState::Done, None)]));
        let prompt = Event::Semantic(pytty_vt::SemanticMark::PromptStart { aid: None });
        let mut panes = AgentPanes::default();
        panes.pane_event(pane, &done);
        panes.saw(pane);
        panes.pane_event(pane, &prompt);
        assert_eq!(panes.finished(pane), None, "a prompt");

        // A program of `sh` that reports: its name never matched, so a read keeps the work.
        panes.pane_event(pane, &done);
        panes.program_read(pane, names(&["sh"]), &programs());
        assert_eq!(panes.finished(pane), Some(Finished::Unseen));
        // The agent program starts, and another program follows it.
        panes.program_read(pane, names(&["claude"]), &programs());
        panes.program_read(pane, names(&["2.1.345", "claude"]), &programs());
        assert_eq!(
            panes.finished(pane),
            Some(Finished::Unseen),
            "the same agent program"
        );
        panes.program_read(pane, names(&["zsh"]), &programs());
        assert_eq!(panes.finished(pane), None, "the name does not match");
        panes.pane_event(pane, &done);
        panes.program_read(pane, names(&["claude"]), &programs());
        panes.program_read(pane, None, &programs());
        assert_eq!(panes.finished(pane), None, "the program is not known");
    }

    /// A seen result shows an agent program as Idle. It does not make an agent pane: a
    /// pane that only reported is not one after the user saw its result.
    #[test]
    fn a_seen_result_alone_makes_no_agent_pane() {
        let empty = PaneStatus::default();
        let seen = Some(Finished::Seen);
        assert_eq!(
            detect(&programs(), &["claude"], &empty, seen),
            Some((Some("claude".to_owned()), AgentPaneState::Idle))
        );
        assert_eq!(detect(&programs(), &["sh"], &empty, seen), None);
    }

    #[test]
    fn the_states_that_need_the_user_and_their_symbols() {
        let all = [
            AgentPaneState::Blocked,
            AgentPaneState::Error,
            AgentPaneState::Done,
            AgentPaneState::Working,
            AgentPaneState::Idle,
            AgentPaneState::Unknown,
        ];
        let needs: Vec<bool> = all.iter().map(|s| s.needs_attention()).collect();
        assert_eq!(needs, [true, true, true, false, false, false]);
        let symbols: Vec<&str> = all.iter().map(|s| s.symbol()).collect();
        assert_eq!(
            symbols,
            ["\u{d7}", "!", "\u{2713}", "\u{25cf}", "\u{25cb}", "\u{b7}"]
        );
    }

    #[test]
    fn a_place_has_the_parts_that_are_there_after_the_window() {
        assert_eq!(place_text(None, [None, Some("3 build")]), "3 build");
        assert_eq!(
            place_text(Some(1), [None, Some("Pinned")]),
            "Window 2 \u{b7} Pinned"
        );
        assert_eq!(
            place_text(None, [Some("pytty"), Some("3 build")]),
            "pytty \u{b7} 3 build"
        );
        assert_eq!(
            place_text(Some(1), [Some("1"), Some("logs")]),
            "Window 2 \u{b7} 1 \u{b7} logs"
        );
    }

    #[test]
    fn a_heading_row_names_the_space_and_with_two_windows_the_window() {
        assert_eq!(group_title(Some("pytty"), None, false), "pytty");
        assert_eq!(group_title(None, None, false), "Pinned");
        assert_eq!(
            group_title(Some("logs"), Some(1), false),
            "Window 2 \u{b7} logs"
        );
        assert_eq!(group_title(None, Some(0), false), "Window 1 \u{b7} Pinned");
        // The hotkey window: no number and no space name.
        assert_eq!(group_title(Some("~"), Some(1), true), "Hotkey Window");
        assert_eq!(group_title(None, None, true), "Hotkey Window \u{b7} Pinned");
    }

    #[test]
    fn redundant_agent_titles_are_suppressed() {
        assert!(is_redundant_agent_title("", "claude"));
        assert!(is_redundant_agent_title("   ", "agy"));
        assert!(is_redundant_agent_title("agy", "agy"));
        assert!(is_redundant_agent_title("AGY", "agy"));
        assert!(is_redundant_agent_title("claude", "claude"));
        assert!(is_redundant_agent_title("Claude Code", "claude"));
        assert!(is_redundant_agent_title("  claude code ", "Claude"));
        assert!(!is_redundant_agent_title("Claude Code", "codex"));
        assert!(!is_redundant_agent_title("PR review", "claude"));
        assert!(!is_redundant_agent_title("sleep 30", "sleep"));
    }

    #[test]
    fn priority_locations_omit_the_current_window_and_use_compact_prefixes() {
        let win1 = WindowId::from_raw(1);
        let win2 = WindowId::from_raw(2);
        assert_eq!(priority_window_prefix(win1, win1, Some(0), false), None);
        assert_eq!(
            priority_window_prefix(win1, win2, Some(1), false).as_deref(),
            Some("Win 2")
        );
        assert_eq!(
            priority_window_prefix(win2, win1, Some(0), false).as_deref(),
            Some("Win 1")
        );
        assert_eq!(
            priority_window_prefix(win1, win2, None, true).as_deref(),
            Some("Hotkey Window")
        );
        assert_eq!(priority_location(None, Some("tennesee"), "1"), "tennesee 1");
        assert_eq!(
            priority_location(Some("Win 1"), Some("pytty"), "2"),
            "Win 1 - pytty 2"
        );
        assert_eq!(priority_location(Some("Win 1"), None, "2"), "Win 1 - Tab 2");
        assert_eq!(
            priority_location(Some("Hotkey Window"), None, "1"),
            "Hotkey Window - Tab 1"
        );
    }

    /// The rows name the spaces, and the name of a space can change with no event (the
    /// answer of a repository search): the revision of the list changes with the revision of
    /// the spaces.
    #[cfg(unix)]
    #[test]
    fn the_revision_changes_when_a_space_gets_another_name() {
        let mut config = crate::Config::default();
        config.terminal.command = vec!["/bin/sh".into(), "-c".into(), "read x".into()];
        let (mut ws, _) = Workspace::new(config, std::sync::Arc::new(|_| {}));
        let window = ws.open_window(None).unwrap();
        let pane = ws.focused_pane(window).unwrap();
        assert!(ws.perform(crate::Action::NewTab, pane).unwrap());
        ws.split_off_space(window, 1);
        // The worker reads the programs of the new panes first.
        ws.poll_events();
        std::thread::sleep(Duration::from_millis(300));
        ws.poll_events();
        let root = std::env::temp_dir().join(format!("pytty-agents-name-{}", std::process::id()));
        std::fs::create_dir_all(root.join("pytty/.git")).unwrap();
        std::fs::create_dir_all(root.join("pytty/docs")).unwrap();
        let url = format!("\x1b]7;file://{}\x07", root.join("pytty/docs").display());
        ws.session(pane).unwrap().output_sink().feed(url.as_bytes());
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let (spaces, agents) = (ws.spaces_revision(), ws.agent_panes_revision());
            ws.poll_events();
            if ws.spaces_revision() != spaces {
                assert_ne!(ws.agent_panes_revision(), agents);
            }
            let space = ws.spaces(window).unwrap().spaces[0].id;
            if ws.space_name(window, space).as_deref() == Some("pytty") {
                break;
            }
            assert!(Instant::now() < deadline, "no name from the repository");
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn next_and_previous_go_round_the_list() {
        let pane = PaneId::from_raw;
        let rows = [pane(1), pane(2), pane(3)];
        assert_eq!(cycle(&rows, pane(1), true), Some(pane(2)));
        assert_eq!(cycle(&rows, pane(3), true), Some(pane(1)));
        assert_eq!(cycle(&rows, pane(1), false), Some(pane(3)));
        assert_eq!(cycle(&rows, pane(2), false), Some(pane(1)));
        // From a pane that is not in the list: the first row, or the last one.
        assert_eq!(cycle(&rows, pane(9), true), Some(pane(1)));
        assert_eq!(cycle(&rows, pane(9), false), Some(pane(3)));
        // No other agent pane.
        assert_eq!(cycle(&[pane(1)], pane(1), true), None);
        assert_eq!(cycle(&[], pane(1), false), None);
        assert_eq!(cycle(&[pane(1)], pane(2), true), Some(pane(1)));
    }
}
