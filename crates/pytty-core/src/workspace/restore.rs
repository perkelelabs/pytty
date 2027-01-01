//! The workspace between launches: windows, tabs, splits and each pane's directory and
//! profile in `session.toml` in the state directory (apart from the config, so it is not
//! versioned with it), and optionally each terminal's screen and scrollback as an engine
//! snapshot next to it.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use serde::{Deserialize, Serialize};

use super::views::ViewKind;
use super::{
    PaneStart, SIDEBAR_SPLIT_MAX, SIDEBAR_SPLIT_MIN, SIDEBAR_WIDTH_MAX, SIDEBAR_WIDTH_MIN,
    SpawnOptions, Window, WindowFrame, WindowState, Workspace, WorkspaceEvent,
};
use crate::action::{Action, Direction, Platform};
use crate::config::{AgentsSort, RestoredFrame};
use crate::layout::{
    Axis, Node, PaneId, Pinned, Space, SplitId, Tab, WindowId, WindowLayout, ZoomRoot,
};
use crate::session::{Result, Session};
use crate::window_placement::{
    Stack, WindowPlace, WindowPlaces, WindowScreen, is_false, is_normal,
};
use pytty_pty::ProcessCommand;
use pytty_vt::GridSize;

pub(super) const STATE_FILE: &str = "session.toml";
/// Bumped when the file changes incompatibly; other versions are not restored.
const VERSION: u32 = 1;
const SNAPSHOT_PREFIX: &str = "pane-";
const SNAPSHOT_SUFFIX: &str = ".snapshot";
/// Wait this long after the last workspace change before writing a live `session.toml`
/// checkpoint, so bursts of tab, split, or window updates coalesce into one atomic write.
const CHECKPOINT_DEBOUNCE: Duration = Duration::from_secs(2);
/// Flush a live checkpoint at least this often during continuous changes.
const CHECKPOINT_MAX_WAIT: Duration = Duration::from_secs(10);
/// Upper bound for querying a single live process on the background checkpoint thread or at quit.
const PROCESS_QUERY_TIMEOUT: Duration = Duration::from_millis(500);
/// Base upper bound across all panes in a single background checkpoint pass (scaled up
/// per pane up to [`CHECKPOINT_QUERY_MAX_BUDGET`] so large workspaces do not starve).
const CHECKPOINT_QUERY_BUDGET: Duration = Duration::from_secs(2);
const CHECKPOINT_QUERY_PER_PANE: Duration = Duration::from_millis(250);
const CHECKPOINT_QUERY_MAX_BUDGET: Duration = Duration::from_secs(15);

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A saved foreground command currently running as a pane's root process after restore.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct RestoredCommand {
    pub(super) command: Vec<String>,
    pub(super) exe: Option<PathBuf>,
    pub(super) env: BTreeMap<String, String>,
    pub(super) env_remove: Vec<String>,
}

/// Explicit restore command registered for a pane via scripting/IPC (`set-restore-command`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RestoreCommandOverride {
    pub(super) command: Vec<String>,
    pub(super) owner_pid: Option<u32>,
}

/// Static pane launch metadata copied on the UI thread for saving or checkpointing.
#[derive(Clone, Debug, Default)]
pub(super) struct PaneCommandMeta {
    config_command: Vec<String>,
    config_env: BTreeMap<String, String>,
    launch_command: Option<Vec<String>>,
    launch_env: BTreeMap<String, String>,
    launch_env_remove: Vec<String>,
    restored_foreground: Option<RestoredCommand>,
    restore_override: Option<RestoreCommandOverride>,
    adopted: bool,
}

/// Command and environment fields produced by [`decide_saved_command`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct SavedCommand {
    pub(super) command: Vec<String>,
    exe: Option<PathBuf>,
    env: BTreeMap<String, String>,
    env_remove: Vec<String>,
    foreground: bool,
    foreground_root: bool,
    command_override: bool,
    command_override_pid: Option<u32>,
    launch_command: Vec<String>,
    launch_env: BTreeMap<String, String>,
    launch_env_remove: Vec<String>,
}

struct CheckpointTab {
    title: Option<String>,
    favorite: bool,
    focused: PaneId,
    zoom: Option<ZoomRoot>,
    root: Node,
}

struct CheckpointPinned {
    edge: String,
    share: f32,
    focused: bool,
    selected: PaneId,
    root: Node,
}

struct CheckpointSpace {
    name: Option<String>,
    machine: Option<String>,
    on_screen: bool,
    /// The index of its active tab in `tabs`, or where that tab would be.
    active_tab: usize,
    tabs: Vec<CheckpointTab>,
}

struct CheckpointWindow {
    font_size: f32,
    places: WindowPlaces,
    sidebar: Option<bool>,
    sidebar_width: Option<u32>,
    sidebar_split: Option<u32>,
    agents_sort: Option<AgentsSort>,
    spaces: Vec<CheckpointSpace>,
    pinned: Option<CheckpointPinned>,
}

/// The tabs of one space as a save found them, for [`flatten_spaces`].
struct SpaceTabs {
    name: Option<String>,
    machine: Option<String>,
    on_screen: bool,
    /// The index of its active tab in `tabs`, or where that tab would be.
    active_tab: usize,
    tabs: Vec<SavedTab>,
}

/// The tabs and the spaces of a window in the form of the session file.
#[derive(Default)]
struct FlatTabs {
    tabs: Vec<SavedTab>,
    spaces: Vec<SavedSpace>,
    active_tab: usize,
    active_space: usize,
}

/// One flat list of the tabs of all spaces, each tab with the index of its space
/// (ADR 0030). A space with no saved tab is not in the file: it had only tabs of tmux, or
/// only panes that `restore.skip` names. A window with one space of this computer that has no
/// name gets no `spaces` key, which is the form of a file from before the spaces.
fn flatten_spaces(spaces: Vec<SpaceTabs>) -> FlatTabs {
    let mut flat = FlatTabs::default();
    let mut on_screen = None;
    for space in spaces.into_iter().filter(|space| !space.tabs.is_empty()) {
        let index = flat.spaces.len();
        let active_tab = space.active_tab.min(space.tabs.len() - 1);
        if space.on_screen {
            on_screen = Some((index, flat.tabs.len() + active_tab));
        }
        let tabs = space.tabs.into_iter();
        flat.tabs.extend(tabs.map(|tab| SavedTab {
            space: index,
            ..tab
        }));
        flat.spaces.push(SavedSpace {
            name: space.name,
            machine: space.machine,
            active_tab,
        });
    }
    // Without the space on screen, the first space shows.
    let first = flat.spaces.first().map_or(0, |space| space.active_tab);
    (flat.active_space, flat.active_tab) = on_screen.unwrap_or((0, first));
    let plain = SavedSpace {
        name: None,
        machine: None,
        active_tab: first,
    };
    if flat.spaces == [plain] {
        flat.spaces.clear();
    }
    flat
}

struct CheckpointPane {
    pane: PaneId,
    session: Arc<Session>,
    cached_cwd: Option<PathBuf>,
    profile: Option<String>,
    font_size: Option<f32>,
    process: Option<String>,
    tyttyy_host: Option<String>,
    tyttyy_session: Option<String>,
    meta: PaneCommandMeta,
    agent_work: Option<(String, u64)>,
}

struct CheckpointJob {
    windows: Vec<CheckpointWindow>,
    panes: Vec<CheckpointPane>,
    restore_commands: bool,
    skip: Vec<String>,
    skip_commands: Vec<String>,
}

struct CheckpointShared {
    pending: Option<(PathBuf, CheckpointJob)>,
    deadline: Option<Instant>,
    first_dirty: Option<Instant>,
    generation: u64,
    writing: bool,
    stopped: bool,
    last_written: Option<String>,
    #[cfg(test)]
    writes: u64,
}

/// Debounced background writer that keeps `session.toml` up to date while the workspace
/// runs, so a crash does not lose tabs, splits, manual tab titles, or live daemon session
/// ids. Inactive until [`Checkpointer::set_dir`] is called (tests without a state directory
/// never spawn a thread or touch disk).
pub(super) struct Checkpointer {
    dir: Option<PathBuf>,
    debounce: Duration,
    max_wait: Duration,
    shared: Arc<(Mutex<CheckpointShared>, Condvar)>,
    last_pane_cmds: Arc<Mutex<HashMap<PaneId, SavedCommand>>>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl Default for Checkpointer {
    fn default() -> Self {
        Self {
            dir: None,
            debounce: CHECKPOINT_DEBOUNCE,
            max_wait: CHECKPOINT_MAX_WAIT,
            shared: Arc::new((
                Mutex::new(CheckpointShared {
                    pending: None,
                    deadline: None,
                    first_dirty: None,
                    generation: 0,
                    writing: false,
                    stopped: false,
                    last_written: None,
                    #[cfg(test)]
                    writes: 0,
                }),
                Condvar::new(),
            )),
            last_pane_cmds: Arc::new(Mutex::new(HashMap::new())),
            worker: Mutex::new(None),
        }
    }
}

impl Checkpointer {
    pub(super) fn set_dir(&mut self, dir: PathBuf) {
        self.dir = Some(dir);
    }

    pub(super) fn has_dir(&self) -> bool {
        self.dir.is_some()
    }

    fn seed_pane_command(&self, pane: PaneId, cmd: SavedCommand) {
        self.last_pane_cmds.lock().insert(pane, cmd);
    }

    fn last_pane_command(&self, pane: PaneId) -> Option<SavedCommand> {
        self.last_pane_cmds.lock().get(&pane).cloned()
    }

    fn update_pane_command(&self, pane: PaneId, cmd: Option<SavedCommand>) {
        let mut map = self.last_pane_cmds.lock();
        match cmd {
            Some(cmd) => {
                map.insert(pane, cmd);
            }
            None => {
                map.remove(&pane);
            }
        }
    }

    #[cfg(test)]
    pub(super) fn set_debounce(&mut self, debounce: Duration, max_wait: Duration) {
        self.debounce = debounce;
        self.max_wait = max_wait;
    }

    #[cfg(test)]
    pub(super) fn writes(&self) -> u64 {
        self.shared.0.lock().writes
    }

    fn schedule(&self, job: CheckpointJob) {
        let Some(dir) = self.dir.clone() else {
            return;
        };
        let (lock, cvar) = &*self.shared;
        let dropped = {
            let mut state = lock.lock();
            if state.stopped {
                return;
            }
            let now = Instant::now();
            let first = *state.first_dirty.get_or_insert(now);
            let deadline = (now + self.debounce).min(first + self.max_wait);
            let had_pending = state.deadline.is_some();
            let prev = state.pending.replace((dir, job));
            state.deadline = Some(deadline);
            if !had_pending {
                cvar.notify_all();
            }
            prev
        };
        drop(dropped);
        let mut worker = self.worker.lock();
        if worker.as_ref().is_some_and(JoinHandle::is_finished) {
            *worker = None;
        }
        if worker.is_none() {
            let shared = self.shared.clone();
            let last_pane_cmds = self.last_pane_cmds.clone();
            match std::thread::Builder::new()
                .name("session-checkpoint".into())
                .spawn(move || checkpoint_worker(shared, last_pane_cmds))
            {
                Ok(handle) => *worker = Some(handle),
                Err(err) => log::warn!("session checkpoint thread did not start: {err}"),
            }
        }
    }

    /// Discard any pending checkpoint that has not been written yet.
    pub(super) fn cancel_pending(&self) {
        let (lock, _) = &*self.shared;
        let dropped = {
            let mut state = lock.lock();
            state.generation = state.generation.wrapping_add(1);
            state.deadline = None;
            state.first_dirty = None;
            state.pending.take()
        };
        drop(dropped);
    }

    /// Discard any pending checkpoint and wait for any in-flight write to finish without
    /// permanently stopping the worker (used by `save_to` and config disable).
    pub(super) fn cancel_and_wait(&self) {
        let (lock, cvar) = &*self.shared;
        let mut state = lock.lock();
        state.generation = state.generation.wrapping_add(1);
        let dropped = state.pending.take();
        state.deadline = None;
        state.first_dirty = None;
        state.last_written = None;
        if dropped.is_some() {
            drop(state);
            drop(dropped);
            state = lock.lock();
        }
        while state.writing {
            cvar.wait(&mut state);
        }
    }

    /// Stop the worker thread permanently and wait for it to exit (called on `Drop`).
    pub(super) fn stop_and_wait(&self) {
        let (lock, cvar) = &*self.shared;
        let dropped = {
            let mut state = lock.lock();
            state.stopped = true;
            state.generation = state.generation.wrapping_add(1);
            let prev = state.pending.take();
            state.deadline = None;
            state.first_dirty = None;
            cvar.notify_all();
            prev
        };
        drop(dropped);
        if let Some(handle) = self.worker.lock().take() {
            let _ = handle.join();
        }
    }
}

impl Drop for Checkpointer {
    fn drop(&mut self) {
        self.stop_and_wait();
    }
}

struct WritingGuard<'a> {
    lock: &'a Mutex<CheckpointShared>,
    cvar: &'a Condvar,
}

impl Drop for WritingGuard<'_> {
    fn drop(&mut self) {
        self.lock.lock().writing = false;
        self.cvar.notify_all();
    }
}

fn merge_fallback_command(cmd: &mut SavedCommand, prev: &SavedCommand) {
    if cmd.command_override {
        if cmd.env.is_empty()
            && cmd.env_remove.is_empty()
            && prev.command_override_pid == cmd.command_override_pid
        {
            cmd.env.clone_from(&prev.env);
            cmd.env_remove.clone_from(&prev.env_remove);
            if cmd.exe.is_none()
                && !cmd.command.first().is_some_and(|p| p.contains(['/', '\\']))
                && prev.command.first().map(|s| command_basename(s))
                    == cmd.command.first().map(|s| command_basename(s))
            {
                cmd.exe.clone_from(&prev.exe);
            }
        }
    } else {
        *cmd = prev.clone();
    }
}

fn saved_command_from_pane(saved: &SavedPane, include_override_pid: bool) -> Option<SavedCommand> {
    if saved.command.is_empty()
        && saved.env.is_empty()
        && saved.env_remove.is_empty()
        && saved.launch_command.is_empty()
        && saved.launch_env.is_empty()
        && saved.launch_env_remove.is_empty()
    {
        return None;
    }
    Some(SavedCommand {
        command: saved.command.clone(),
        exe: saved.exe.clone(),
        env: saved.env.clone(),
        env_remove: saved.env_remove.clone(),
        foreground: saved.foreground,
        foreground_root: saved.foreground_root,
        command_override: include_override_pid && saved.command_override,
        command_override_pid: if include_override_pid {
            saved.command_override_pid
        } else {
            None
        },
        launch_command: saved.launch_command.clone(),
        launch_env: saved.launch_env.clone(),
        launch_env_remove: saved.launch_env_remove.clone(),
    })
}

fn checkpoint_query_budget(pane_count: usize) -> Duration {
    CHECKPOINT_QUERY_BUDGET
        .max(CHECKPOINT_QUERY_PER_PANE.saturating_mul(pane_count as u32))
        .min(CHECKPOINT_QUERY_MAX_BUDGET)
}

fn checkpoint_worker(
    shared: Arc<(Mutex<CheckpointShared>, Condvar)>,
    last_pane_cmds: Arc<Mutex<HashMap<PaneId, SavedCommand>>>,
) {
    let (lock, cvar) = &*shared;
    loop {
        let (dir, job, last_written, generation) = {
            let mut state = lock.lock();
            loop {
                if state.stopped {
                    return;
                }
                let Some(deadline) = state.deadline else {
                    cvar.wait(&mut state);
                    continue;
                };
                let now = Instant::now();
                if now < deadline {
                    cvar.wait_for(&mut state, deadline - now);
                    continue;
                }
                state.deadline = None;
                state.first_dirty = None;
                let Some((dir, job)) = state.pending.take() else {
                    continue;
                };
                state.writing = true;
                break (dir, job, state.last_written.clone(), state.generation);
            }
        };
        let _guard = WritingGuard { lock, cvar };
        let cancelled = || {
            let state = lock.lock();
            state.stopped || state.generation != generation
        };
        // Query live processes off the UI thread, then drop all cloned `Arc<Session>`
        // handles before writing to disk.
        let Some(saved) = resolve_checkpoint_job(job, &last_pane_cmds, &cancelled) else {
            continue;
        };
        let Ok(text) = toml::to_string(&saved) else {
            continue;
        };
        if last_written.as_deref() == Some(text.as_str()) {
            continue;
        }
        if cancelled() {
            continue;
        }
        match write_state_text(&dir, &text) {
            Ok(()) => {
                let mut state = lock.lock();
                if state.generation == generation && !state.stopped {
                    state.last_written = Some(text);
                    #[cfg(test)]
                    {
                        state.writes += 1;
                    }
                }
            }
            Err(err) => {
                log::warn!("session checkpoint: {err}");
            }
        }
    }
}

fn resolve_checkpoint_job(
    job: CheckpointJob,
    last_pane_cmds: &Mutex<HashMap<PaneId, SavedCommand>>,
    cancelled: &impl Fn() -> bool,
) -> Option<SavedSession> {
    let CheckpointJob {
        windows,
        panes,
        restore_commands,
        skip,
        skip_commands,
    } = job;
    let total_deadline = Instant::now() + checkpoint_query_budget(panes.len());
    let mut prepared: HashMap<PaneId, (Option<String>, Option<f32>, PreparedPane)> =
        HashMap::with_capacity(panes.len());
    for entry in panes {
        if cancelled() {
            return None;
        }
        let skipped = !skip.is_empty()
            && (entry.session.foreground_process())
                .is_some_and(|process| matching_program(&skip, &process.names()).is_some());
        let ready = if skipped {
            PreparedPane {
                skipped: true,
                ..PreparedPane::default()
            }
        } else {
            let deadline = (Instant::now() + PROCESS_QUERY_TIMEOUT).min(total_deadline);
            let (cwd, mut cmd, query_failed) = capture_live_pane(
                &entry.session,
                entry.cached_cwd,
                &entry.meta,
                restore_commands,
                &skip_commands,
                deadline,
            );
            // If an agent RPC timed out or failed transiently, preserve the last known
            // command (or its captured env when an explicit override is active) rather
            // than erasing it from session.toml.
            if query_failed {
                let prev = last_pane_cmds.lock().get(&entry.pane).cloned();
                if let Some(prev) = prev {
                    merge_fallback_command(&mut cmd, &prev);
                    if cmd.command_override {
                        last_pane_cmds.lock().insert(entry.pane, cmd.clone());
                    }
                }
            } else if restore_commands {
                last_pane_cmds.lock().insert(entry.pane, cmd.clone());
            } else {
                last_pane_cmds.lock().remove(&entry.pane);
            }
            PreparedPane {
                skipped: false,
                cwd,
                process: entry.process,
                tyttyy_host: entry.tyttyy_host,
                tyttyy_session: entry.tyttyy_session,
                snapshot: None,
                cmd,
                reported_title: entry.session.reported_title(),
                agent_work: entry.agent_work,
            }
        };
        prepared.insert(entry.pane, (entry.profile, entry.font_size, ready));
    }
    last_pane_cmds
        .lock()
        .retain(|pane, _| prepared.contains_key(pane));

    let mut saved_windows = Vec::new();
    for window in windows {
        let mut spaces = Vec::new();
        for space in window.spaces {
            let mut tabs = Vec::new();
            let mut active_tab = None;
            for (index, tab) in space.tabs.into_iter().enumerate() {
                if index == space.active_tab {
                    active_tab = Some(tabs.len());
                }
                let Some(root) = tab
                    .root
                    .clone()
                    .retain_panes(&|pane| prepared.get(&pane).is_none_or(|(_, _, p)| !p.skipped))
                else {
                    continue;
                };
                let mut nodes = Vec::new();
                save_tree(&root, &mut nodes, &mut |pane| {
                    let (profile, font_size, ready) = prepared.remove(&pane).unwrap_or_default();
                    SavedNode::Pane {
                        focused: tab.focused == pane,
                        pane: Box::new(saved_pane_from_prepared(profile, font_size, None, ready)),
                    }
                });
                let (zoomed, zoom_levels) = saved_zoom(&tab.root, &root, tab.focused, tab.zoom);
                tabs.push(SavedTab {
                    title: tab.title,
                    favorite: tab.favorite,
                    zoomed,
                    zoom_levels,
                    nodes,
                    space: 0,
                });
            }
            spaces.push(SpaceTabs {
                name: space.name,
                machine: space.machine,
                on_screen: space.on_screen,
                active_tab: active_tab.unwrap_or(tabs.len()),
                tabs,
            });
        }
        let FlatTabs {
            mut tabs,
            spaces,
            active_tab,
            active_space,
        } = flatten_spaces(spaces);
        let mut pinned = None;
        if let Some(pin) = window.pinned
            && let Some(root) = pin
                .root
                .retain_panes(&|pane| prepared.get(&pane).is_none_or(|(_, _, p)| !p.skipped))
        {
            let mut nodes = Vec::new();
            let mut save_pane = |pane| {
                let (profile, font_size, ready) = prepared.remove(&pane).unwrap_or_default();
                SavedNode::Pane {
                    focused: pin.selected == pane,
                    pane: Box::new(saved_pane_from_prepared(profile, font_size, None, ready)),
                }
            };
            if tabs.is_empty() {
                save_tree(&root, &mut nodes, &mut save_pane);
                tabs.push(SavedTab {
                    title: None,
                    favorite: false,
                    zoomed: false,
                    zoom_levels: 0,
                    nodes,
                    space: 0,
                });
            } else {
                let pane = match &root {
                    Node::Pane(pane) => {
                        let (profile, font_size, ready) = prepared.remove(pane).unwrap_or_default();
                        saved_pane_from_prepared(profile, font_size, None, ready)
                    }
                    Node::Split { .. } => {
                        save_tree(&root, &mut nodes, &mut save_pane);
                        SavedPane::default()
                    }
                };
                pinned = Some(SavedPinned {
                    edge: pin.edge,
                    share: pin.share,
                    focused: pin.focused,
                    nodes,
                    pane,
                });
            }
        }
        if tabs.is_empty() {
            continue;
        }
        let places = window.places;
        saved_windows.push(SavedWindow {
            active_tab: active_tab.min(tabs.len() - 1),
            font_size: window.font_size,
            state: places.home.state,
            frame: places.home.frame,
            screen: places.home.screen,
            workspace: places.home.workspace,
            all_workspaces: places.home.all_workspaces,
            minimized: places.home.minimized,
            active_space,
            sidebar: window.sidebar,
            sidebar_width: window.sidebar_width,
            sidebar_split: window.sidebar_split,
            agents_sort: window.agents_sort,
            away: places.away,
            pinned,
            spaces,
            tabs,
        });
    }
    if saved_windows.is_empty() {
        return None;
    }
    Some(SavedSession {
        version: VERSION,
        restart: false,
        windows: saved_windows,
        hotkey: None,
    })
}

/// Pre-collected per-pane data produced in parallel before writing `session.toml`.
#[derive(Default)]
struct PreparedPane {
    skipped: bool,
    cwd: Option<PathBuf>,
    process: Option<String>,
    tyttyy_host: Option<String>,
    tyttyy_session: Option<String>,
    snapshot: Option<Vec<u8>>,
    cmd: SavedCommand,
    reported_title: Option<String>,
    agent_work: Option<(String, u64)>,
}

fn collect_node_panes(node: &Node, out: &mut Vec<PaneId>) {
    match node {
        Node::Pane(pane) => out.push(*pane),
        Node::Split { first, second, .. } => {
            collect_node_panes(first, out);
            collect_node_panes(second, out);
        }
    }
}

/// The saved workspace, as `session.toml` holds it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedSession {
    pub version: u32,
    /// The quit was Relaunch to Update: the next launch restores the windows also with
    /// `[restore] enabled` off, and with their last frames. The first checkpoint writes the
    /// file again without it. An older pytty ignores it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restart: bool,
    #[serde(default)]
    pub windows: Vec<SavedWindow>,
    /// The hotkey window, only in the file of a restart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hotkey: Option<SavedHotkey>,
}

/// The hotkey window at a restart: it waits for the first press of the hotkey.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedHotkey {
    /// It was on the screen: the frontend shows it again after the launch.
    #[serde(default)]
    pub shown: bool,
    pub window: SavedWindow,
}

/// A saved window. `state`, `frame`, `screen`, `workspace`, `all_workspaces` and
/// `minimized` are its home place: an older pytty, which does not know the other keys, reads
/// the state and the frame of the home place. The windows are in the order of their focus.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedWindow {
    pub active_tab: usize,
    pub font_size: f32,
    #[serde(default, skip_serializing_if = "is_normal")]
    pub state: WindowState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<WindowFrame>,
    /// The home screen; with it, the position of `frame` is from its top left corner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<WindowScreen>,
    /// The workspace of the home place; none for a window on all workspaces and where the
    /// desktop gives no number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<u32>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub all_workspaces: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub minimized: bool,
    /// The index in `spaces` of the space on screen.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub active_space: usize,
    /// The sidebar is shown (`true`) or hidden (`false`) whatever the number of spaces;
    /// none: it follows the number of spaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar: Option<bool>,
    /// The width of the sidebar in logical pixels, when the user changed it
    /// ([`Workspace::set_sidebar_width`]); none: the default width. A restore puts a width
    /// out of the limits back in them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar_width: Option<u32>,
    /// The divider between the spaces list and the agents list of the sidebar: the share of
    /// the spaces list in parts of 1000, when the user dragged it
    /// ([`Workspace::set_sidebar_split`]); none: the place with no drag. A
    /// restore puts a share out of the limits back in them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar_split: Option<u32>,
    /// The order of the agents list that the user chose in the window
    /// (`toggle_agents_sort`); none: the setting `[sidebar] agents_sort`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents_sort: Option<AgentsSort>,
    /// The temporary place: where the window was while its home screen was not connected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub away: Option<WindowPlace>,
    /// The pane shown in every tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<SavedPinned>,
    /// The spaces of the window; none for a window with one space that has no name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spaces: Vec<SavedSpace>,
    /// The tabs of all spaces in one list, space by space. `active_tab` is the index of
    /// the tab on screen in this list. An older pytty reads only this list and
    /// `active_tab`: it opens all tabs in one list (ADR 0030).
    pub tabs: Vec<SavedTab>,
}

/// A saved space of a window. Its tabs are the tabs of the window that have its index
/// ([`SavedTab::space`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedSpace {
    /// The name set by the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Its machine: the name of a `[[hosts]]` entry or an SSH host; none: this computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// The index of its active tab among its own tabs.
    #[serde(default)]
    pub active_tab: usize,
}

fn is_zero<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// The machine of a saved tab: that of its panes, when all of them are on the same other
/// machine; else `None`, this computer.
fn machine_of_tab(tab: &SavedTab) -> Option<String> {
    let mut machines = tab.nodes.iter().filter_map(|node| match node {
        SavedNode::Pane { pane, .. } => {
            let host = pane.tyttyy_host.as_deref();
            Some(host.and_then(super::machines::machine_of_host))
        }
        SavedNode::Split { .. } => None,
    });
    let first = machines.next()??;
    machines
        .all(|machine| machine.as_ref() == Some(&first))
        .then_some(first)
}

/// Gives each tab of `window` a space of its machine (ADR 0037). A pytty that shows no
/// machines saves spaces with no machine, and one space can have tabs of several machines.
/// Such a space becomes one space for each machine, in the order of the tabs.
fn place_on_machines(window: &mut SavedWindow) {
    if window.spaces.is_empty() {
        window.spaces.push(SavedSpace {
            active_tab: window.active_tab,
            ..SavedSpace::default()
        });
    }
    let saved = std::mem::take(&mut window.spaces);
    let on_screen = std::mem::take(&mut window.active_space);
    let mut tabs: Vec<Vec<SavedTab>> = saved.iter().map(|_| Vec::new()).collect();
    for tab in std::mem::take(&mut window.tabs) {
        tabs[tab.space.min(saved.len() - 1)].push(tab);
    }
    for (index, (space, tabs)) in saved.into_iter().zip(tabs).enumerate() {
        let active = space.active_tab.min(tabs.len().saturating_sub(1));
        let mut parts: Vec<(SavedSpace, Vec<SavedTab>)> = Vec::new();
        for (at, tab) in tabs.into_iter().enumerate() {
            let machine = space.machine.clone().or_else(|| machine_of_tab(&tab));
            let known = parts.iter().position(|(part, _)| part.machine == machine);
            let part = known.unwrap_or_else(|| {
                let part = SavedSpace {
                    name: space.name.clone(),
                    machine,
                    active_tab: 0,
                };
                parts.push((part, Vec::new()));
                parts.len() - 1
            });
            if at == active {
                parts[part].0.active_tab = parts[part].1.len();
                if index == on_screen {
                    window.active_space = window.spaces.len() + part;
                }
            }
            parts[part].1.push(tab);
        }
        // The name of another machine is wrong for the tabs of this computer.
        let is_machine = parts
            .iter()
            .any(|(part, _)| part.machine.is_some() && part.machine == space.name);
        for (mut part, tabs) in parts {
            if is_machine && part.machine.is_none() {
                part.name = None;
            }
            let space = window.spaces.len();
            window
                .tabs
                .extend(tabs.into_iter().map(|tab| SavedTab { space, ..tab }));
            window.spaces.push(part);
        }
    }
}

/// The zoom of a saved tab: whether it is zoomed, and its [`Tab::zoom_levels`]. `root` is
/// the tree of the tab, `kept` the same tree without the panes that are not saved.
fn saved_zoom(root: &Node, kept: &Node, focused: PaneId, zoom: Option<ZoomRoot>) -> (bool, u8) {
    let levels = zoom
        .filter(|_| kept.contains(focused))
        .and_then(|zoom| root.retained_zoom(zoom, kept))
        .and_then(|zoom| kept.zoom_levels(focused, zoom));
    match levels {
        Some(levels) => (true, levels),
        None => (false, 0),
    }
}

/// A window's pinned pane (`pin_pane`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedPinned {
    /// The window edge it is docked at: `left`, `right`, `up` or `down`.
    pub edge: String,
    /// Its share of the window towards that edge.
    pub share: f32,
    /// The pinned group had the window's focus instead of the active tab.
    #[serde(default, skip_serializing_if = "is_false")]
    pub focused: bool,
    /// Split group in pre-order. A single-pane dock has none: it is `pane`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nodes: Vec<SavedNode>,
    #[serde(flatten)]
    pub pane: SavedPane,
}

/// What is saved of a pane's terminal.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedPane {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// The snapshot file with the terminal's contents, next to `session.toml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contents: Option<String>,
    /// The fallback `pytty-ptyd` daemon session the pane's program was left running in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<String>,
    /// The `tyttyy` host (`"local"`, a `[[hosts]]` name, or an SSH host) when backed by `tyttyy`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "pyttyd_host"
    )]
    pub tyttyy_host: Option<String>,
    /// The `tyttyy` session id on `tyttyy_host`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "pyttyd_session"
    )]
    pub tyttyy_session: Option<String>,
    /// Per-pane font zoom in points (`None` when at the default size).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f32>,
    /// Command and arguments to run when `process` is gone (empty: profile/default shell).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    /// Executable path captured alongside `command` as a fallback if `command[0]` is a bare
    /// name or login-shell `-name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe: Option<PathBuf>,
    /// Non-ephemeral environment variables added or changed for this pane / command.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Host baseline environment variables explicitly unset for this pane / command.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env_remove: Vec<String>,
    /// True when `command` was a foreground program running inside a shell (so exiting it
    /// after restore returns to the pane's usual shell).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub foreground: bool,
    /// True when `command` is already running directly as the pane's root process (e.g. a
    /// foreground command respawned after reboot and now running inside `pytty-ptyd`), as
    /// opposed to a foreground child still running under a root shell.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub foreground_root: bool,
    /// True when `command` came from an explicit per-pane override (`set-restore-command`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub command_override: bool,
    /// Process id the override is bound to (preserved across daemon re-attach so exiting the
    /// process expires the override automatically).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_override_pid: Option<u32>,
    /// The pane's own explicit root command when `foreground` or `command_override` is true.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub launch_command: Vec<String>,
    /// The pane's own explicit root environment when `foreground` is true.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub launch_env: BTreeMap<String, String>,
    /// The pane's own explicit root unset environment variables when `foreground` is true.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub launch_env_remove: Vec<String>,
    /// Per-pane reported title active while the attached daemon process is still running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_title: Option<String>,
    /// The state of the agent list (`working`, `idle`...) with `agent_since`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_state: Option<String>,
    /// When the work of the agent last began or ended (Unix time in ms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_since: Option<u64>,
}

/// What a save takes along.
#[derive(Clone, Copy, Default)]
struct Saving {
    /// Each terminal's screen and scrollback, in snapshot files.
    contents: bool,
    /// Leave running `tyttyy` or `pytty-ptyd` sessions detached for the next launch.
    processes: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedTab {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub favorite: bool,
    #[serde(default)]
    pub zoomed: bool,
    /// While `zoomed`: the zoom root is this number of splits above the focused pane
    /// ([`Tab::zoom_levels`]); 0 zooms the focused pane.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub zoom_levels: u8,
    /// The index of its space in the `spaces` of the window.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub space: usize,
    /// The split tree in pre-order: a split is followed by its first subtree, then its
    /// second.
    pub nodes: Vec<SavedNode>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SavedNode {
    Pane {
        #[serde(default)]
        focused: bool,
        #[serde(flatten)]
        pane: Box<SavedPane>,
    },
    Split {
        /// Side by side (`true`) or stacked.
        horizontal: bool,
        /// The first child's share.
        ratio: f32,
    },
}

/// The last window that the user closed while no other saved window was open, with the
/// contents of its terminals.
pub(super) struct ClosedWindow {
    window: SavedWindow,
    snapshots: Vec<(String, Vec<u8>)>,
}

/// Where the workspace is saved by default: `$XDG_STATE_HOME/pytty` (default
/// `~/.local/state/pytty`) on macOS and Linux, `%LOCALAPPDATA%\pytty` on Windows.
pub fn default_state_dir() -> Option<PathBuf> {
    crate::Config::state_dir()
}

impl Workspace {
    /// Override the command saved for restoring `pane` when its process is gone at the next
    /// launch (for stateful programs whose resume command differs from their initial argv).
    /// Passing `None` or an empty list clears the override. When `pid` is given, the override
    /// applies only while that process is still the pane's live root or foreground process.
    /// Returns `Ok(true)` when `pane` exists, `Ok(false)` when it does not, or `Err` when
    /// `command` or `pid` is invalid.
    pub fn set_pane_restore_command(
        &mut self,
        pane: PaneId,
        command: Option<Vec<String>>,
        pid: Option<u32>,
    ) -> std::result::Result<bool, &'static str> {
        let command = match command {
            None => None,
            Some(cmd) if cmd.is_empty() => None,
            Some(cmd) => {
                if cmd[0].is_empty() {
                    return Err("restore command program must not be empty");
                }
                if cmd.iter().any(|arg| arg.contains('\0')) {
                    return Err("restore command arguments must not contain NUL");
                }
                Some(cmd)
            }
        };
        if command.is_some() && pid == Some(0) {
            return Err("pid must be nonzero");
        }
        let Some(state) = self.panes.get_mut(&pane) else {
            return Ok(false);
        };
        let next = command.map(|command| RestoreCommandOverride {
            command,
            owner_pid: pid,
        });
        if state.restore_override != next {
            state.restore_override = next;
            self.mark_checkpoint_dirty();
        }
        Ok(true)
    }

    /// The explicit restore command override set on `pane`, with its optional owning pid.
    pub fn pane_restore_command(&self, pane: PaneId) -> Option<(&[String], Option<u32>)> {
        self.panes
            .get(&pane)?
            .restore_override
            .as_ref()
            .map(|ov| (ov.command.as_slice(), ov.owner_pid))
    }

    /// Tell the workspace which window is the hotkey (quick terminal) window. It is not
    /// saved with the session: the hotkey opens a new one. Only Relaunch to Update keeps it
    /// ([`Workspace::open_hotkey_window`]).
    pub fn set_hotkey_window(&mut self, window: WindowId) {
        self.hotkey_window = Some(window);
        self.mark_checkpoint_dirty();
    }

    /// At launch: the last session's windows from the state directory when
    /// `[restore] enabled` (see [`Workspace::restore_session`]); none otherwise. When none
    /// come back, open a window as usual.
    pub fn restore_on_launch(&mut self) -> Result<Vec<WindowId>> {
        self.restore_from(default_state_dir().as_deref())
    }

    /// Called after launch has restored or opened the initial windows. Even if the command
    /// fails, later activations and config reloads do not run it again.
    pub fn finish_startup(&mut self) -> io::Result<()> {
        if std::mem::replace(&mut self.startup_finished, true) || self.config.startup.run.is_empty()
        {
            return Ok(());
        }
        pytty_pty::spawn_detached_with_env(&self.config.startup.run, &self.session_env)
    }

    /// On quit: save the session to the state directory for
    /// [`Workspace::restore_on_launch`], with each terminal's contents when
    /// `[restore] contents`. With `[restore] enabled` off, a saved session is removed
    /// instead, so an old one cannot come back when it is turned on again.
    ///
    /// With `[restore] processes` and `tyttyy` or `pytty-ptyd` enabled, the saved panes'
    /// programs are left running for the next launch to attach to. After
    /// [`crate::Action::QuitAndEndPrograms`] they are ended instead. Call it once, on the
    /// way out.
    pub fn save_on_quit(&self) -> io::Result<()> {
        self.save_to(default_state_dir().as_deref())
    }

    pub(crate) fn restore_from(&mut self, dir: Option<&Path>) -> Result<Vec<WindowId>> {
        self.find_detached_sessions();
        let incompatible = dir.is_some_and(has_incompatible_session_version);
        let saved = dir.and_then(read_session);
        self.restart.followed = saved.as_ref().is_some_and(|saved| saved.restart);
        let enabled = self.config().restore.enabled;
        let mut opened = match (dir, saved) {
            (Some(dir), Some(saved)) if enabled || saved.restart => {
                self.restore_saved(dir, saved)?
            }
            _ => Vec::new(),
        };
        self.adopt_detached_sessions(&mut opened);
        // Without session restore, the file of a restart comes back one time only.
        if let Some(dir) = dir
            && self.restart.followed
            && !enabled
            && let Err(err) = forget(dir)
        {
            log::warn!("the saved session of the restart was not removed: {err}");
        }
        // Enable live checkpointing only after restore finishes (never mid-restore and
        // never clobbering a session file written by an incompatible newer version).
        if let Some(dir) = dir
            && !incompatible
        {
            self.checkpoint.set_dir(dir.to_path_buf());
            self.checkpoint_dirty = false;
            self.schedule_checkpoint();
        }
        self.start_cluster(dir.map(Path::to_owned), &mut opened);
        Ok(opened)
    }

    /// Schedule a debounced, non-blocking write of the current workspace layout, manual tab
    /// titles, live daemon session ids, and (on the background worker thread) each pane's
    /// live working directory, command, and environment diff to `session.toml`. Never
    /// detaches sessions, never blocks the UI thread on PTY/agent RPCs, and never
    /// overwrites `session.toml` with an empty window list.
    pub(super) fn schedule_checkpoint(&self) {
        if !self.checkpoint.has_dir() || !self.config.restore.enabled {
            return;
        }
        match self.build_checkpoint_job() {
            Some(job) => self.checkpoint.schedule(job),
            None => self.checkpoint.cancel_pending(),
        }
    }

    pub(super) fn pane_command_meta(&self, pane: &super::Pane) -> PaneCommandMeta {
        let profile = self.config.profile(pane.profile.as_deref());
        let config_command = profile
            .and_then(|p| p.command.clone())
            .unwrap_or_else(|| self.config.terminal.command.clone());
        let mut config_env = self.config.terminal.env.clone();
        if let Some(p) = profile {
            config_env.extend(p.env.clone());
        }
        PaneCommandMeta {
            config_command,
            config_env,
            launch_command: pane.launch_command.clone(),
            launch_env: pane.launch_env.iter().cloned().collect(),
            launch_env_remove: pane.launch_env_remove.clone(),
            restored_foreground: pane.restored_foreground.clone(),
            restore_override: pane.restore_override.clone(),
            adopted: pane.adopted,
        }
    }

    fn build_checkpoint_job(&self) -> Option<CheckpointJob> {
        let saved_windows = self.saved_windows();
        if saved_windows.is_empty() {
            return None;
        }
        let mut windows = Vec::with_capacity(saved_windows.len());
        let mut pane_ids = Vec::new();
        for window in saved_windows {
            let layout = &window.layout;
            let mut spaces = Vec::new();
            for (index, space) in layout.spaces().iter().enumerate() {
                let active = space.tabs().get(space.active_index()).map(Tab::id);
                let mut tabs = Vec::new();
                let mut active_tab = 0;
                for tab in space.manual_tabs() {
                    if Some(tab.id()) == active {
                        active_tab = tabs.len();
                    }
                    if self.is_tmux_tab(tab.id()) {
                        continue;
                    }
                    collect_node_panes(tab.root(), &mut pane_ids);
                    tabs.push(CheckpointTab {
                        title: tab.title.clone(),
                        favorite: tab.favorite,
                        focused: tab.focused(),
                        zoom: tab.zoom_root(),
                        root: tab.root().clone(),
                    });
                }
                spaces.push(CheckpointSpace {
                    name: space.name.clone(),
                    machine: space.machine().map(str::to_owned),
                    on_screen: index == layout.active_space_index(),
                    active_tab,
                    tabs,
                });
            }
            let pinned = window.layout.pinned().map(|pin| {
                collect_node_panes(&pin.root, &mut pane_ids);
                CheckpointPinned {
                    edge: pin.edge.name().to_owned(),
                    share: pin.share,
                    focused: pin.focused,
                    selected: pin.selected,
                    root: pin.root.clone(),
                }
            });
            if spaces.iter().all(|space| space.tabs.is_empty()) && pinned.is_none() {
                continue;
            }
            windows.push(CheckpointWindow {
                font_size: window.font_size,
                places: window.places.clone(),
                sidebar: window.sidebar,
                sidebar_width: window.sidebar_width,
                sidebar_split: window.sidebar_split,
                agents_sort: window.agents_sort,
                spaces,
                pinned,
            });
        }
        if windows.is_empty() {
            return None;
        }
        let keep_processes = self.quit_keeps_programs();
        let keep_tyttyy = self.keep_tyttyy_processes();
        let panes = pane_ids
            .into_iter()
            .filter_map(|pane| {
                let state = self.panes.get(&pane)?;
                let tyttyy = keep_tyttyy
                    .then(|| state.session.tyttyy_saved_identity())
                    .flatten();
                let (tyttyy_host, tyttyy_session) = match tyttyy {
                    Some((host, sid)) => (Some(host), Some(sid)),
                    None => (None, None),
                };
                Some(CheckpointPane {
                    pane,
                    session: state.session.clone(),
                    cached_cwd: state.cwd.clone(),
                    profile: state.profile.clone(),
                    font_size: state.font_size,
                    process: keep_processes
                        .then(|| state.session.daemon_session().map(|id| id.to_string()))
                        .flatten(),
                    tyttyy_host,
                    tyttyy_session,
                    meta: self.pane_command_meta(state),
                    agent_work: self.agent_panes.saved_work(pane),
                })
            })
            .collect();
        Some(CheckpointJob {
            windows,
            panes,
            restore_commands: self.config.restore.commands,
            skip: self.config.restore.skip.clone(),
            skip_commands: self.config.restore.skip_commands.clone(),
        })
    }

    pub(crate) fn save_to(&self, dir: Option<&Path>) -> io::Result<()> {
        // The panes have no sessions to save any more: keep what the first save wrote.
        if self.left_shared_sessions() {
            return Ok(());
        }
        self.checkpoint.cancel_and_wait();
        let saved = dir.map_or(Ok(()), |dir| self.save_or_forget(dir));
        self.end_attached_sessions();
        self.leave_shared_sessions();
        saved
    }

    /// [`Workspace::save_to`] for an app that goes on when the save fails. A directory that
    /// pytty cannot write to is found before the save detaches the programs of a server.
    pub(super) fn save_to_or_stay(&self, dir: Option<&Path>) -> io::Result<()> {
        if self.left_shared_sessions() {
            return Ok(());
        }
        let dir = dir.ok_or_else(|| io::Error::other("no state directory"))?;
        crate::config::create_private_dir(dir)?;
        let probe = dir.join("session.check");
        crate::config::write_private(&probe, b"pytty")?;
        std::fs::remove_file(&probe)?;
        self.checkpoint.cancel_and_wait();
        self.save_or_forget(dir)?;
        self.end_attached_sessions();
        self.leave_shared_sessions();
        Ok(())
    }

    fn save_or_forget(&self, dir: &Path) -> io::Result<()> {
        let restore = &self.config().restore;
        if restore.enabled || self.restart.requested {
            let saving = Saving {
                contents: restore.contents,
                processes: self.keep_tyttyy_processes() || self.quit_keeps_programs(),
            };
            return self.save(dir, saving);
        }
        forget(dir)
    }

    /// Save every window to `dir` for [`Workspace::restore_session`] at the next launch
    /// (typically on quit): tabs, splits, each pane's directory and profile, and with
    /// `contents` each terminal's screen and scrollback. With no window open, the last
    /// window that the user closed is saved (see [`Workspace::close_window`]).
    pub fn save_session(&self, dir: &Path, contents: bool) -> io::Result<()> {
        let saving = Saving {
            contents,
            processes: self.keep_tyttyy_processes() || self.quit_keeps_programs(),
        };
        self.save(dir, saving)
    }

    fn save(&self, dir: &Path, saving: Saving) -> io::Result<()> {
        // Private: the snapshots hold scrollback, which can contain secrets.
        crate::config::create_private_dir(dir)?;
        let saved_windows = self.saved_windows();
        // A restart keeps the hotkey window too.
        let restart = self.restart.requested;
        let hotkey = (self.hotkey_window)
            .filter(|_| restart)
            .and_then(|id| self.window(id));
        let panes: Vec<PaneId> = saved_windows
            .iter()
            .copied()
            .chain(hotkey)
            .flat_map(|window| self.collect_window_panes(window))
            .collect();
        let mut prepared = self.prepare_panes(&panes, saving);
        let mut snapshots = Vec::new();
        let mut windows: Vec<SavedWindow> = saved_windows
            .into_iter()
            .filter_map(|window| self.save_window(window, &mut prepared, &mut snapshots))
            .collect();
        let hotkey = hotkey
            .and_then(|window| self.save_window(window, &mut prepared, &mut snapshots))
            .map(|window| SavedHotkey {
                shown: self.restart.hotkey_shown,
                window,
            });
        if windows.is_empty()
            && let Some(closed) = &self.closed_window
        {
            let mut window = closed.window.clone();
            if saving.contents {
                snapshots.clone_from(&closed.snapshots);
            } else {
                for pane in saved_panes(&mut window) {
                    pane.contents = None;
                }
            }
            windows.push(window);
        }
        let saved = SavedSession {
            version: VERSION,
            restart,
            windows,
            hotkey,
        };
        for (name, bytes) in &snapshots {
            crate::config::write_private(&dir.join(name), bytes)?;
        }
        write_state(dir, &saved)?;
        // Snapshots of panes that are gone.
        remove_snapshots(dir, |name| snapshots.iter().any(|(saved, _)| saved == name))
    }

    /// A pane `[restore] skip` leaves out of the saved session: its foreground program is
    /// one of the names.
    pub(super) fn skipped_on_save(&self, pane: PaneId) -> bool {
        let skip = &self.config.restore.skip;
        !skip.is_empty()
            && self
                .session(pane)
                .and_then(|session| session.foreground_process())
                .is_some_and(|process| matching_program(skip, &process.names()).is_some())
    }

    /// The windows that a save writes, in the order of their focus: the window that had the
    /// focus last is the last one, and windows that never had it come first. A restore opens
    /// them in this order, so on each desktop the stack order comes back.
    fn saved_windows(&self) -> Vec<&Window> {
        let mut windows: Vec<&Window> = self
            .windows
            .iter()
            .filter(|window| self.is_saved(window))
            .collect();
        // One window has the set that several show, a native one when there is one.
        let shares = |window: &&&Window| self.shares(window.id);
        let native = |window: &&&Window| (window.kind == ViewKind::Window, window.used);
        let shown = windows.iter().filter(shares).max_by_key(native);
        let shown = shown.map(|window| window.id);
        windows.retain(|window| !self.shares(window.id) || Some(window.id) == shown);
        windows.sort_by_key(|window| window.focused_at);
        windows
    }

    /// Whether `window` is saved with the session: not the hotkey window, and with a tab
    /// of its own (tmux's tabs are its own to bring back: attach again) or a pinned pane.
    pub(super) fn is_saved(&self, window: &Window) -> bool {
        Some(window.id) != self.hotkey_window
            && (window.layout.pinned().is_some()
                || window
                    .layout
                    .all_tabs()
                    .any(|tab| !self.is_tmux_tab(tab.id())))
    }

    /// Before the user closes `window` ([`Workspace::close_window`]): when it is the last
    /// saved window, keep it for [`Workspace::save_session`]. Linux and Windows end the
    /// app with its last window, so this window is what the user had when pytty ended.
    /// macOS keeps the app open: there the session is what is open at quit.
    pub(super) fn keep_if_last(&mut self, window: WindowId) {
        let Some(closing) = self.window(window).filter(|w| self.is_saved(w)) else {
            return;
        };
        if self
            .windows
            .iter()
            .any(|w| w.id != window && self.is_saved(w))
        {
            return;
        }
        let restore = &self.config.restore;
        // Closing a window ends its programs: only the contents can come back.
        let saving = Saving {
            contents: restore.contents,
            processes: false,
        };
        let closed = (restore.enabled && self.platform != Platform::MacOs)
            .then(|| {
                let panes = self.collect_window_panes(closing);
                let mut prepared = self.prepare_panes(&panes, saving);
                let mut snapshots = Vec::new();
                let window = self.save_window(closing, &mut prepared, &mut snapshots)?;
                Some(ClosedWindow { window, snapshots })
            })
            .flatten();
        self.closed_window = closed;
    }

    /// The desktop asks to close `windows` together: "Quit" in the GNOME dock and "Close all
    /// windows" in the Windows taskbar ask each window of the app to close, one after the
    /// other. When `windows` are all the open saved windows, and more than one, that is a
    /// quit ([`Action::Quit`]): one question for the programs that still run, and every
    /// window comes back at the next launch. Closing the last window is a quit too when the
    /// app ends with it (not on macOS) and quitting leaves the programs running
    /// (`[restore] processes`): they run on and come back with it, as after Quit, where
    /// closing it would end them. Otherwise each window closes as with its close button
    /// ([`Action::CloseWindow`]).
    pub fn close_windows(&mut self, windows: &[WindowId]) -> Result<()> {
        let saved: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|w| self.is_saved(w))
            .map(|w| w.id)
            .collect();
        let quits = match saved.len() {
            0 => false,
            1 => {
                self.platform != Platform::MacOs
                    && (self.quit_keeps_programs() || self.keeps_server_sessions(windows))
                    && self.windows.iter().all(|w| windows.contains(&w.id))
            }
            _ => saved.iter().all(|w| windows.contains(w)),
        };
        if quits {
            if let Some(pane) = self.focused_pane(saved[0]) {
                self.perform(Action::Quit, pane)?;
            }
            return Ok(());
        }
        for &window in windows {
            if let Some(pane) = self.focused_pane(window) {
                self.perform(Action::CloseWindow, pane)?;
            }
        }
        Ok(())
    }

    fn collect_window_panes(&self, window: &Window) -> Vec<PaneId> {
        let mut panes = Vec::new();
        for tab in window.layout.spaces().iter().flat_map(Space::manual_tabs) {
            if self.is_tmux_tab(tab.id()) {
                continue;
            }
            collect_node_panes(tab.root(), &mut panes);
        }
        if let Some(pin) = window.layout.pinned() {
            collect_node_panes(&pin.root, &mut panes);
        }
        panes
    }

    /// Collect working directories, program resume records, daemon detaches, and terminal
    /// snapshots across `panes` in parallel so quitting a workspace with many panes does
    /// not serialize per-pane snapshots and daemon RPCs.
    fn prepare_panes(&self, panes: &[PaneId], saving: Saving) -> HashMap<PaneId, PreparedPane> {
        const MAX_WORKERS: usize = 8;
        if panes.len() <= 1 {
            return panes
                .iter()
                .map(|&pane| (pane, self.prepare_one_pane(pane, saving)))
                .collect();
        }
        let workers = panes.len().min(MAX_WORKERS);
        let chunk_size = panes.len().div_ceil(workers);
        std::thread::scope(|scope| {
            let handles: Vec<_> = panes
                .chunks(chunk_size)
                .map(|chunk| {
                    let handle = scope.spawn(move || {
                        chunk
                            .iter()
                            .map(|&pane| (pane, self.prepare_one_pane(pane, saving)))
                            .collect::<Vec<_>>()
                    });
                    (chunk.len(), handle)
                })
                .collect();
            let mut out = HashMap::with_capacity(panes.len());
            for (count, handle) in handles {
                match handle.join() {
                    Ok(results) => out.extend(results),
                    Err(panic) => {
                        let reason = panic
                            .downcast_ref::<&str>()
                            .copied()
                            .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
                            .unwrap_or("no message");
                        let panes_are = if count == 1 { "pane is" } else { "panes are" };
                        log::warn!(
                            "preparing panes for the save panicked ({reason}): \
                             {count} {panes_are} saved empty"
                        );
                    }
                }
            }
            out
        })
    }

    fn prepare_one_pane(&self, pane: PaneId, saving: Saving) -> PreparedPane {
        if self.skipped_on_save(pane) {
            return PreparedPane {
                skipped: true,
                ..PreparedPane::default()
            };
        }
        let Some(state) = self.panes.get(&pane) else {
            return PreparedPane::default();
        };
        let session = &state.session;
        let meta = self.pane_command_meta(state);
        let deadline = Instant::now() + PROCESS_QUERY_TIMEOUT;
        let restore_commands = self.config.restore.commands;
        // Quit and End Programs: the user ended the programs, so the next launch does
        // not start them again.
        let programs_ended = self.processes.end_on_quit;
        // Before the program is let go: capture its reported title, working directory,
        // command, and environment diff. Detaching a `tyttyy` session wakes its waiter
        // thread via EOF, which clears `reported_title`.
        let reported_title = session.reported_title();
        let (cwd, mut cmd, query_failed) = capture_live_pane(
            session,
            state.cwd.clone(),
            &meta,
            restore_commands && !programs_ended,
            &self.config.restore.skip_commands,
            deadline,
        );
        if restore_commands && programs_ended {
            cmd = ended_pane_command(&meta);
            self.checkpoint.update_pane_command(pane, None);
        } else if restore_commands && query_failed {
            if let Some(prev) = self.checkpoint.last_pane_command(pane) {
                merge_fallback_command(&mut cmd, &prev);
                if cmd.command_override {
                    self.checkpoint.seed_pane_command(pane, cmd.clone());
                }
            }
        } else if restore_commands {
            self.checkpoint.seed_pane_command(pane, cmd.clone());
        } else {
            self.checkpoint.update_pane_command(pane, None);
        }
        let (process, tyttyy_host, tyttyy_session, snapshot) =
            if session.tyttyy_running_identity().is_some() {
                if saving.processes {
                    if saving.contents {
                        match session.detach_tyttyy_with_snapshot() {
                            Some((host, sid, snap)) => (None, Some(host), Some(sid), snap),
                            None => (None, None, None, None),
                        }
                    } else {
                        match session.detach_tyttyy() {
                            Some((host, sid)) => (None, Some(host), Some(sid), None),
                            None => (None, None, None, None),
                        }
                    }
                } else {
                    let snap = saving.contents.then(|| session.snapshot()).flatten();
                    (None, None, None, snap)
                }
            } else if saving.processes
                && let Some((host, sid)) = session.tyttyy_saved_identity()
            {
                let snap = saving.contents.then(|| session.snapshot()).flatten();
                (None, Some(host), Some(sid), snap)
            } else if saving.processes && self.quit_keeps_programs() {
                let (id, snap) = session.detach_with_snapshot(saving.contents);
                (id.map(|id| id.to_string()), None, None, snap)
            } else {
                let snap = saving.contents.then(|| session.snapshot()).flatten();
                (None, None, None, snap)
            };
        PreparedPane {
            skipped: false,
            cwd,
            process,
            tyttyy_host,
            tyttyy_session,
            snapshot,
            cmd,
            reported_title,
            // `save_pane_state` adds it.
            agent_work: None,
        }
    }

    fn save_window(
        &self,
        window: &Window,
        prepared: &mut HashMap<PaneId, PreparedPane>,
        snapshots: &mut Vec<(String, Vec<u8>)>,
    ) -> Option<SavedWindow> {
        let layout = &window.layout;
        if layout.is_empty() {
            return None;
        }
        let mut spaces = Vec::new();
        for (index, space) in layout.spaces().iter().enumerate() {
            let active = space.active_tab().id();
            let mut tabs = Vec::new();
            let mut active_tab = 0;
            for tab in space.manual_tabs() {
                if tab.id() == active {
                    active_tab = tabs.len();
                }
                // tmux's tabs are its own to bring back (attach again).
                if self.is_tmux_tab(tab.id()) {
                    continue;
                }
                let Some(root) = tab
                    .root()
                    .clone()
                    .retain_panes(&|pane| prepared.get(&pane).is_none_or(|p| !p.skipped))
                else {
                    continue;
                };
                let mut nodes = Vec::new();
                save_tree(&root, &mut nodes, &mut |pane| {
                    self.save_pane(pane, tab.focused() == pane, prepared, snapshots)
                });
                let (zoomed, zoom_levels) =
                    saved_zoom(tab.root(), &root, tab.focused(), tab.zoom_root());
                tabs.push(SavedTab {
                    title: tab.title.clone(),
                    favorite: tab.favorite,
                    zoomed,
                    zoom_levels,
                    nodes,
                    space: 0,
                });
            }
            spaces.push(SpaceTabs {
                name: space.name.clone(),
                machine: space.machine().map(str::to_owned),
                on_screen: index == layout.active_space_index(),
                active_tab,
                tabs,
            });
        }
        let FlatTabs {
            mut tabs,
            spaces,
            active_tab,
            active_space,
        } = flatten_spaces(spaces);
        let mut pinned = None;
        if let Some(pin) = window.layout.pinned()
            && let Some(root) = pin
                .root
                .clone()
                .retain_panes(&|pane| prepared.get(&pane).is_none_or(|p| !p.skipped))
        {
            let mut nodes = Vec::new();
            let mut save_pane =
                |pane| self.save_pane(pane, pin.selected == pane, prepared, snapshots);
            if tabs.is_empty() {
                // As when closing the last tab, the surviving pinned group becomes a tab.
                save_tree(&root, &mut nodes, &mut save_pane);
                tabs.push(SavedTab {
                    title: None,
                    favorite: false,
                    zoomed: false,
                    zoom_levels: 0,
                    nodes,
                    space: 0,
                });
            } else {
                let pane = match &root {
                    Node::Pane(pane) => self.save_pane_state(*pane, prepared, snapshots),
                    Node::Split { .. } => {
                        save_tree(&root, &mut nodes, &mut save_pane);
                        SavedPane::default()
                    }
                };
                pinned = Some(SavedPinned {
                    edge: pin.edge.name().to_owned(),
                    share: pin.share,
                    focused: pin.focused,
                    nodes,
                    pane,
                });
            }
        }
        if tabs.is_empty() {
            return None;
        }
        let places = &window.places;
        Some(SavedWindow {
            active_tab: active_tab.min(tabs.len() - 1),
            font_size: window.font_size,
            state: places.home.state,
            frame: places.home.frame,
            screen: places.home.screen.clone(),
            workspace: places.home.workspace,
            all_workspaces: places.home.all_workspaces,
            minimized: places.home.minimized,
            active_space,
            sidebar: window.sidebar,
            sidebar_width: window.sidebar_width,
            sidebar_split: window.sidebar_split,
            agents_sort: window.agents_sort,
            away: places.away.clone(),
            pinned,
            spaces,
            tabs,
        })
    }

    fn save_pane(
        &self,
        pane: PaneId,
        focused: bool,
        prepared: &mut HashMap<PaneId, PreparedPane>,
        snapshots: &mut Vec<(String, Vec<u8>)>,
    ) -> SavedNode {
        SavedNode::Pane {
            focused,
            pane: Box::new(self.save_pane_state(pane, prepared, snapshots)),
        }
    }

    /// A pane's directory, profile, command and environment, with its pre-collected
    /// snapshot and detached daemon session id from [`Workspace::prepare_panes`].
    fn save_pane_state(
        &self,
        pane: PaneId,
        prepared: &mut HashMap<PaneId, PreparedPane>,
        snapshots: &mut Vec<(String, Vec<u8>)>,
    ) -> SavedPane {
        let state = self.panes.get(&pane);
        let mut ready = prepared.remove(&pane).unwrap_or_default();
        ready.agent_work = self.agent_panes.saved_work(pane);
        let contents = ready.snapshot.as_ref().map(|bytes| {
            let name = format!("{SNAPSHOT_PREFIX}{}{SNAPSHOT_SUFFIX}", snapshots.len());
            snapshots.push((name.clone(), bytes.clone()));
            name
        });
        saved_pane_from_prepared(
            state.and_then(|p| p.profile.clone()),
            state.and_then(|p| p.font_size),
            contents,
            ready,
        )
    }

    /// Bring a saved pane back: attached to its program when that was left running in the
    /// daemon and still is, else its saved command and environment (when
    /// `[restore] commands` is enabled), else its profile's shell in its directory, below
    /// its contents.
    fn restore_pane(
        &mut self,
        window: WindowId,
        size: GridSize,
        dir: &Path,
        saved: SavedPane,
    ) -> Result<PaneId> {
        let was = saved.tyttyy_host.clone().zip(saved.tyttyy_session.clone());
        let work = saved.agent_state.clone().zip(saved.agent_since);
        let pane = self.reopen_pane(window, size, dir, saved)?;
        if let Some((state, since)) = work {
            self.agent_panes.restore_work(pane, &state, since);
        }
        if let Some(was) = was {
            self.note_restored(pane, was);
        }
        Ok(pane)
    }

    fn reopen_pane(
        &mut self,
        window: WindowId,
        size: GridSize,
        dir: &Path,
        saved: SavedPane,
    ) -> Result<PaneId> {
        let cwd = saved
            .cwd
            .clone()
            .filter(|cwd| is_host_path_kind(cwd, pytty_pty::PathKind::Folder));
        let font_size = saved
            .font_size
            .map(|s| s.clamp(super::FONT_SIZE_RANGE.0, super::FONT_SIZE_RANGE.1));
        let restore_commands = self.config.restore.commands;

        let usual_command =
            if restore_commands && saved.foreground && !saved.launch_command.is_empty() {
                Some(saved.launch_command.clone())
            } else {
                None
            };
        let (usual_env, usual_env_remove) = if !restore_commands {
            (Vec::new(), Vec::new())
        } else if saved.foreground {
            (
                saved
                    .launch_env
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
                saved.launch_env_remove.clone(),
            )
        } else {
            (
                saved
                    .env
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
                saved.env_remove.clone(),
            )
        };
        let usual = SpawnOptions {
            cwd: cwd.clone(),
            command: usual_command,
            profile: saved.profile.clone(),
            env: usual_env,
            env_remove: usual_env_remove,
            ..SpawnOptions::default()
        };

        if let (Some(host), Some(sid)) = (saved.tyttyy_host.clone(), saved.tyttyy_session.clone()) {
            let attach_opts = SpawnOptions {
                host: Some(host.clone()),
                session: Some(sid.clone()),
                profile: saved.profile.clone(),
                ..SpawnOptions::default()
            };
            let start = if host == "local" {
                let pane_hint = self
                    .claim_detached_tyttyy(&sid)
                    .unwrap_or_else(|| PaneId::from_raw(0));
                PaneStart::AttachTyttyy(pane_hint, None)
            } else {
                PaneStart::AttachLater
            };
            match self.spawn_pane_inner(
                window,
                size,
                None,
                &attach_opts,
                start,
                saved.reported_title.as_deref(),
            ) {
                Ok(pane) => {
                    self.apply_attached_pane_metadata(pane, &saved, &usual, font_size);
                    return Ok(pane);
                }
                Err(err) => {
                    log::warn!("tyttyy session {host}/{sid} could not be re-attached ({err})");
                    if host != "local" {
                        let fresh_remote = SpawnOptions {
                            host: Some(host),
                            profile: saved.profile.clone(),
                            ..SpawnOptions::default()
                        };
                        if let Ok(pane) = self.spawn_pane_with(
                            window,
                            size,
                            None,
                            &fresh_remote,
                            PaneStart::Fresh,
                        ) {
                            if let Some(state) = self.panes.get_mut(&pane) {
                                state.font_size = font_size;
                            }
                            return Ok(pane);
                        }
                    }
                }
            }
        }

        let legacy_session = saved.process.as_ref().and_then(|id| id.parse().ok());
        let waiting = legacy_session.and_then(|id| Some((id, self.claim_detached(id)?)));
        let attached = if let Some((id, known_as)) = waiting {
            if let Some((new_sid, snap)) = self.migrate_ptyd_session_to_tyttyy(id, known_as) {
                let mig_opts = SpawnOptions {
                    host: Some("local".into()),
                    session: Some(new_sid),
                    profile: saved.profile.clone(),
                    ..SpawnOptions::default()
                };
                let start = PaneStart::AttachTyttyy(known_as, snap.as_deref());
                if let Ok(pane) = self.spawn_pane_inner(
                    window,
                    size,
                    None,
                    &mig_opts,
                    start,
                    saved.reported_title.as_deref(),
                ) {
                    self.apply_attached_pane_metadata(pane, &saved, &usual, font_size);
                    if let Some(session) = self.session(pane) {
                        session.ask_repaint();
                    }
                    return Ok(pane);
                }
            }
            let start = PaneStart::Attach(id, known_as);
            match self.spawn_pane_inner(
                window,
                size,
                None,
                &usual,
                start,
                saved.reported_title.as_deref(),
            ) {
                Ok(pane) => {
                    self.apply_attached_pane_metadata(pane, &saved, &usual, font_size);
                    Some(pane)
                }
                Err(err) => {
                    log::warn!("session {id} could not be shown again: {err}");
                    None
                }
            }
        } else {
            if let Some(id) = legacy_session {
                log::info!("session {id} is gone: its pane restarts from saved state");
            }
            None
        };

        let pane = match attached {
            Some(pane) => pane,
            None => {
                let snapshot = saved
                    .contents
                    .as_deref()
                    .filter(|name| is_snapshot_name(name))
                    .and_then(|name| std::fs::read(dir.join(name)).ok());
                let start = PaneStart::below(snapshot.as_deref());
                if restore_commands && !saved.command.is_empty() {
                    let argv = restore_argv(&saved.command, saved.exe.as_deref());
                    let cmd_env: Vec<(String, String)> = saved
                        .env
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    let cmd_spawn = SpawnOptions {
                        cwd: cwd.clone(),
                        command: Some(argv.clone()),
                        profile: saved.profile.clone(),
                        env: cmd_env.clone(),
                        env_remove: saved.env_remove.clone(),
                        ..SpawnOptions::default()
                    };
                    let spawned = match self.spawn_pane_inner(
                        window,
                        size,
                        None,
                        &cmd_spawn,
                        start,
                        saved.reported_title.as_deref(),
                    ) {
                        Ok(pane) => Ok(pane),
                        Err(err) => {
                            let exe_attempt = if let Some(exe) = saved.exe.as_deref()
                                && let Some(exe_str) = exe.to_str()
                                && argv.first().map(String::as_str) != Some(exe_str)
                                && is_host_path_kind(exe, pytty_pty::PathKind::File)
                            {
                                let mut retry = cmd_spawn.clone();
                                let mut fallback_argv = argv.clone();
                                fallback_argv[0] = exe_str.to_owned();
                                retry.command = Some(fallback_argv);
                                self.spawn_pane_inner(
                                    window,
                                    size,
                                    None,
                                    &retry,
                                    start,
                                    saved.reported_title.as_deref(),
                                )
                            } else {
                                Err(err)
                            };
                            match exe_attempt {
                                Ok(pane) => Ok(pane),
                                Err(_) if cmd_spawn.cwd.is_some() => {
                                    let mut no_cwd = cmd_spawn.clone();
                                    no_cwd.cwd = None;
                                    self.spawn_pane_inner(
                                        window,
                                        size,
                                        None,
                                        &no_cwd,
                                        start,
                                        saved.reported_title.as_deref(),
                                    )
                                }
                                Err(err) => Err(err),
                            }
                        }
                    };
                    match spawned {
                        Ok(pane) => {
                            let seed_cmd = saved_command_from_pane(&saved, false);
                            let reported_title = saved.reported_title.clone();
                            if saved.foreground {
                                self.mark_resumed(pane, usual.clone(), &saved.command);
                                if let Some(state) = self.panes.get_mut(&pane) {
                                    state.launch_command = usual.command;
                                    state.launch_env = usual.env;
                                    state.launch_env_remove = usual.env_remove;
                                    state.restored_foreground = Some(RestoredCommand {
                                        command: saved.command,
                                        exe: saved.exe,
                                        env: saved.env,
                                        env_remove: saved.env_remove,
                                    });
                                }
                            } else if let Some(state) = self.panes.get_mut(&pane) {
                                state.launch_command = Some(saved.command);
                                state.launch_env = cmd_env;
                                state.launch_env_remove = saved.env_remove;
                            }
                            if let Some(title) = reported_title
                                && let Some(session) = self.session(pane)
                            {
                                session.set_reported_title(Some(title));
                            }
                            if let Some(cmd) = seed_cmd {
                                self.checkpoint.seed_pane_command(pane, cmd);
                            }
                            pane
                        }
                        Err(err) => {
                            log::warn!(
                                "saved command {:?} cannot start ({err}); starting usual shell",
                                saved.command.first().map(String::as_str).unwrap_or("")
                            );
                            self.spawn_usual_pane(window, size, &usual, start)?
                        }
                    }
                } else {
                    self.spawn_usual_pane(window, size, &usual, start)?
                }
            }
        };
        if let Some(state) = self.panes.get_mut(&pane) {
            state.font_size = font_size;
        }
        Ok(pane)
    }

    fn apply_attached_pane_metadata(
        &mut self,
        pane: PaneId,
        saved: &SavedPane,
        usual: &SpawnOptions,
        font_size: Option<f32>,
    ) {
        if let Some(state) = self.panes.get_mut(&pane) {
            state.font_size = font_size;
            if saved.foreground {
                state.launch_command =
                    (!saved.launch_command.is_empty()).then_some(saved.launch_command.clone());
                state.launch_env = saved
                    .launch_env
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                state.launch_env_remove.clone_from(&saved.launch_env_remove);
                if saved.foreground_root && !saved.command.is_empty() {
                    state.restored_foreground = Some(RestoredCommand {
                        command: saved.command.clone(),
                        exe: saved.exe.clone(),
                        env: saved.env.clone(),
                        env_remove: saved.env_remove.clone(),
                    });
                }
            } else if saved.command_override {
                state.launch_command =
                    (!saved.launch_command.is_empty()).then_some(saved.launch_command.clone());
                state.launch_env = saved
                    .launch_env
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                state.launch_env_remove.clone_from(&saved.launch_env_remove);
            } else {
                state.launch_command = (!saved.command.is_empty()).then_some(saved.command.clone());
                state.launch_env = saved
                    .env
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                state.launch_env_remove.clone_from(&saved.env_remove);
            }
            if saved.command_override && !saved.command.is_empty() {
                state.restore_override = Some(RestoreCommandOverride {
                    command: saved.command.clone(),
                    owner_pid: saved.command_override_pid,
                });
            }
        }
        if saved.foreground && saved.foreground_root && !saved.command.is_empty() {
            self.mark_resumed(pane, usual.clone(), &saved.command);
        }
        if let Some(title) = saved.reported_title.clone()
            && let Some(session) = self.session(pane)
        {
            session.set_reported_title(Some(title));
        }
        if self.config.restore.commands
            && let Some(cmd) = saved_command_from_pane(saved, true)
        {
            self.checkpoint.seed_pane_command(pane, cmd);
        }
    }

    fn spawn_usual_pane(
        &mut self,
        window: WindowId,
        size: GridSize,
        usual: &SpawnOptions,
        start: PaneStart<'_>,
    ) -> Result<PaneId> {
        match self.spawn_pane_with(window, size, None, usual, start) {
            Ok(pane) => Ok(pane),
            Err(err) => {
                let mut last_err = err;
                if usual.command.is_some() {
                    log::warn!(
                        "usual command {:?} cannot start ({last_err}); starting bare shell",
                        usual
                            .command
                            .as_ref()
                            .and_then(|c| c.first())
                            .map(String::as_str)
                            .unwrap_or("")
                    );
                    let bare = SpawnOptions {
                        cwd: usual.cwd.clone(),
                        profile: usual.profile.clone(),
                        ..SpawnOptions::default()
                    };
                    match self.spawn_pane_with(window, size, None, &bare, start) {
                        Ok(pane) => return Ok(pane),
                        Err(err) => last_err = err,
                    }
                }
                if usual.cwd.is_some() {
                    log::warn!(
                        "usual cwd {:?} cannot start ({last_err}); falling back to home directory",
                        usual.cwd
                    );
                    let bare_no_cwd = SpawnOptions {
                        cwd: None,
                        profile: usual.profile.clone(),
                        ..SpawnOptions::default()
                    };
                    return self.spawn_pane_with(window, size, None, &bare_no_cwd, start);
                }
                Err(last_err)
            }
        }
    }

    /// Open the windows saved in `dir` and return them; none when nothing was saved or the
    /// file cannot be read or is from an incompatible version. Each pane starts its
    /// profile's shell in its saved directory, below its saved contents. Emits
    /// `WindowOpened` and `LayoutChanged` for each window.
    pub fn restore_session(&mut self, dir: &Path) -> Result<Vec<WindowId>> {
        match read_session(dir) {
            Some(saved) => self.restore_saved(dir, saved),
            None => Ok(Vec::new()),
        }
    }

    /// [`Workspace::restore_session`] of `saved`, read from `dir`. After a restart the
    /// windows get their last frames and their workspaces, and the hotkey window waits for
    /// the hotkey ([`Workspace::open_hotkey_window`]), also when `hotkey.shortcut` is empty:
    /// a desktop shortcut that runs the toggle command, the desktop action and scripting can
    /// show it. When the hotkey opened a hotkey window before the restore, its programs become
    /// tabs of the first window ([`Workspace::adopt_detached_sessions`]).
    fn restore_saved(&mut self, dir: &Path, saved: SavedSession) -> Result<Vec<WindowId>> {
        // `default`: a new window that keeps its state.
        let last = self.config.restore.window_frame == RestoredFrame::Last || saved.restart;
        let mut opened = Vec::new();
        let mut first_err = None;
        for mut window in saved.windows {
            if self.shows_machines && self.shows_spaces {
                place_on_machines(&mut window);
            }
            if let Some(id) = self.restore_window(dir, window, last, saved.restart, &mut first_err)
            {
                self.push(WorkspaceEvent::WindowOpened(id));
                self.push(WorkspaceEvent::LayoutChanged(id));
                opened.push(id);
            }
        }
        let has_hotkey_window = self
            .hotkey_window
            .is_some_and(|id| self.window(id).is_some());
        if let Some(hotkey) = saved.hotkey.filter(|_| saved.restart)
            && !has_hotkey_window
            && let Some(id) =
                self.restore_window(dir, hotkey.window, last, saved.restart, &mut first_err)
        {
            self.hotkey_window = Some(id);
            self.restart.hotkey_waiting = Some(id);
            self.restart.hotkey_was_shown = hotkey.shown;
        }
        if opened.is_empty()
            && self.restart.hotkey_waiting.is_none()
            && let Some(err) = first_err
        {
            return Err(err);
        }
        // The file has the windows in the order of their focus.
        for (order, id) in (0u32..).zip(&opened) {
            let focus = Some(id) == opened.last();
            if let Some(w) = self.window_mut(*id) {
                w.places.set_stack(Stack { order, focus });
            }
        }
        Ok(opened)
    }

    /// One saved window, with no event for the frontend; `None` when nothing of it is
    /// left. `relaunch`: the saved workspace numbers are still correct (`Restarting` kept
    /// the workspaces). After a quit GNOME can remove a workspace and renumber the later
    /// ones, so the window opens on the workspace in use.
    fn restore_window(
        &mut self,
        dir: &Path,
        window: SavedWindow,
        last: bool,
        relaunch: bool,
        first_err: &mut Option<crate::session::Error>,
    ) -> Option<WindowId> {
        let size = GridSize::new(self.config.window.columns, self.config.window.rows);
        let id = WindowId::new();
        // A frontend that does not show spaces has no control that reaches a space that is
        // not on screen: it gets all tabs in one space, as from a file with no `spaces` key
        // (one space with no name, or an older pytty). `active_tab` of the window is then
        // the active tab of that space.
        let saved_spaces = if self.shows_spaces {
            window.spaces
        } else {
            Vec::new()
        };
        let count = saved_spaces.len().max(1);
        let mut tabs: Vec<Vec<Tab>> = (0..count).map(|_| Vec::new()).collect();
        for saved_tab in window.tabs {
            let mut nodes = saved_tab.nodes.into_iter();
            let mut focused = None;
            let Some(root) = self.restore_tree(&mut nodes, id, size, dir, &mut focused, first_err)
            else {
                continue;
            };
            let zoom_levels = saved_tab.zoomed.then_some(saved_tab.zoom_levels);
            let mut tab = Tab::from_root(root, focused, zoom_levels);
            tab.title = saved_tab.title;
            tab.favorite = saved_tab.favorite;
            tabs[saved_tab.space.min(count - 1)].push(tab);
        }
        let mut spaces = Vec::new();
        let mut on_screen = 0;
        for (index, tabs) in tabs.into_iter().enumerate() {
            let saved = saved_spaces.get(index);
            let active = saved.map_or(window.active_tab, |space| space.active_tab);
            let Some(mut space) = Space::from_tabs(tabs, active) else {
                continue;
            };
            space.name = saved.and_then(|space| space.name.clone());
            if self.shows_machines {
                space = space.on_machine(saved.and_then(|space| space.machine.clone()));
            }
            if index == window.active_space {
                on_screen = spaces.len();
            }
            spaces.push(space);
        }
        let layout = WindowLayout::from_spaces(spaces, on_screen)?;
        let mut layout = layout;
        if let Some(saved) = window.pinned
            && let Some(edge) = Direction::from_name(&saved.edge)
        {
            let mut nodes = saved.nodes;
            if nodes.is_empty() {
                nodes.push(SavedNode::Pane {
                    focused: true,
                    pane: Box::new(saved.pane),
                });
            }
            let mut focused = None;
            if let Some(root) = self.restore_tree(
                &mut nodes.into_iter(),
                id,
                size,
                dir,
                &mut focused,
                first_err,
            ) {
                let selected = focused.unwrap_or_else(|| root.first_pane());
                layout.set_pinned(Pinned {
                    root,
                    focused: saved.focused,
                    ..Pinned::new(selected, edge, saved.share)
                });
            }
        }
        // `default`: a new window that keeps its state (also minimized), on the workspace in
        // use.
        let home = WindowPlace {
            state: window.state,
            frame: window.frame.filter(|_| last),
            screen: window.screen.filter(|_| last),
            workspace: window.workspace.filter(|_| relaunch),
            all_workspaces: window.all_workspaces && last,
            minimized: window.minimized,
        };
        let away = window.away.filter(|_| last).map(|away| WindowPlace {
            workspace: away.workspace.filter(|_| relaunch),
            ..away
        });
        self.windows.push(Window {
            places: WindowPlaces::new(home, away),
            sidebar: window.sidebar,
            sidebar_width: window
                .sidebar_width
                .map(|width| width.clamp(SIDEBAR_WIDTH_MIN, SIDEBAR_WIDTH_MAX))
                .filter(|&width| width != self.config.sidebar.width),
            sidebar_split: window
                .sidebar_split
                .map(|share| share.clamp(SIDEBAR_SPLIT_MIN, SIDEBAR_SPLIT_MAX)),
            // The same as the setting: no override.
            agents_sort: window
                .agents_sort
                .filter(|&sort| sort != self.config.sidebar.agents_sort),
            ..Window::new(id, layout, window.font_size)
        });
        self.sync_broadcast(id);
        Some(id)
    }

    /// The next subtree from `nodes`; `None` when the list ends early (a damaged file) or
    /// every pane in the subtree failed to start.
    fn restore_tree(
        &mut self,
        nodes: &mut impl Iterator<Item = SavedNode>,
        window: WindowId,
        size: GridSize,
        dir: &Path,
        focused: &mut Option<PaneId>,
        first_err: &mut Option<crate::session::Error>,
    ) -> Option<Node> {
        match nodes.next() {
            None => None,
            Some(SavedNode::Pane {
                focused: is_focused,
                pane,
            }) => match self.restore_pane(window, size, dir, *pane) {
                Ok(pane) => {
                    if is_focused {
                        *focused = Some(pane);
                    }
                    Some(Node::Pane(pane))
                }
                Err(err) => {
                    log::warn!("session restore: pane did not start ({err}); skipping");
                    first_err.get_or_insert(err);
                    None
                }
            },
            Some(SavedNode::Split { horizontal, ratio }) => {
                // Always traverse both subtrees so the pre-order iterator stays aligned.
                let first = self.restore_tree(nodes, window, size, dir, focused, first_err);
                let second = self.restore_tree(nodes, window, size, dir, focused, first_err);
                match (first, second) {
                    (Some(first), Some(second)) => Some(Node::Split {
                        id: SplitId::new(),
                        axis: if horizontal {
                            Axis::Horizontal
                        } else {
                            Axis::Vertical
                        },
                        ratio: ratio.clamp(0.05, 0.95),
                        first: Box::new(first),
                        second: Box::new(second),
                    }),
                    (Some(only), None) | (None, Some(only)) => Some(only),
                    (None, None) => None,
                }
            }
        }
    }
}

/// The saved session in `dir`; `None` when there is none, it does not parse, or it has
/// another format.
fn read_session(dir: &Path) -> Option<SavedSession> {
    std::fs::read_to_string(dir.join(STATE_FILE))
        .ok()
        .and_then(|text| toml::from_str::<SavedSession>(&text).ok())
        .filter(|saved| saved.version == VERSION)
}

/// Remove the saved session from `dir`, so that an old one cannot come back.
fn forget(dir: &Path) -> io::Result<()> {
    match std::fs::remove_file(dir.join(STATE_FILE)) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
        _ => {}
    }
    remove_snapshots(dir, |_| false)
}

fn has_incompatible_session_version(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join(STATE_FILE))
        .ok()
        .and_then(|text| toml::from_str::<SavedSession>(&text).ok())
        .is_some_and(|saved| saved.version != VERSION)
}

/// Write `saved` as the state file in `dir`, private, in one step.
fn write_state(dir: &Path, saved: &SavedSession) -> io::Result<()> {
    let text = toml::to_string(saved).map_err(io::Error::other)?;
    write_state_text(dir, &text)
}

fn write_state_text(dir: &Path, text: &str) -> io::Result<()> {
    crate::config::create_private_dir(dir)?;
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temporary = dir.join(format!("{STATE_FILE}.{}.{seq}.tmp", std::process::id()));
    crate::config::write_private(&temporary, text.as_bytes())?;
    if let Err(err) = std::fs::rename(&temporary, dir.join(STATE_FILE)) {
        let _ = std::fs::remove_file(&temporary);
        return Err(err);
    }
    Ok(())
}

/// Every pane of `window`: of its tabs and its pinned group.
fn saved_panes(window: &mut SavedWindow) -> impl Iterator<Item = &mut SavedPane> {
    let pinned = window.pinned.as_mut().map(|pinned| {
        let SavedPinned { nodes, pane, .. } = pinned;
        (pane, nodes)
    });
    let (pinned_pane, pinned_nodes) = pinned.unzip();
    let tabs = window.tabs.iter_mut().map(|tab| &mut tab.nodes);
    let nodes = tabs
        .chain(pinned_nodes)
        .flatten()
        .filter_map(|node| match node {
            SavedNode::Pane { pane, .. } => Some(&mut **pane),
            SavedNode::Split { .. } => None,
        });
    nodes.chain(pinned_pane)
}

/// Check whether `path` has `expected` kind on the host where terminals run (ADR 0021).
/// Outside Flatpak this checks the local filesystem (following symlinks); inside Flatpak
/// it asks the host agent, and if the agent is not started yet (`WouldBlock` at cold
/// launch) or busy (`TimedOut`) it allows absolute paths through so `pytty-pty` validates
/// them on the host when spawning.
fn is_host_path_kind(path: &Path, expected: pytty_pty::PathKind) -> bool {
    match pytty_pty::path_kind(path) {
        Ok(kind) => kind == expected,
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ) =>
        {
            path.is_absolute()
        }
        Err(_) => false,
    }
}

/// The name of `configured` that one of the `names` of a foreground program
/// ([`pytty_pty::ProcessInfo::names`]) matches.
pub(super) fn matching_program<'a>(
    configured: &'a [String],
    names: &[impl AsRef<str>],
) -> Option<&'a String> {
    (configured.iter()).find(|c| names.iter().any(|name| program_matches(c, name.as_ref())))
}

/// Match the foreground executable name reported by the PTY.
pub(super) fn program_matches(configured: &str, foreground: &str) -> bool {
    #[cfg(windows)]
    {
        fn stem(name: &str) -> &str {
            match name.rsplit_once('.') {
                Some((stem, ext)) if ext.eq_ignore_ascii_case("exe") => stem,
                _ => name,
            }
        }
        stem(configured).eq_ignore_ascii_case(stem(foreground))
    }
    #[cfg(not(windows))]
    {
        configured == foreground
    }
}

fn saved_pane_from_prepared(
    profile: Option<String>,
    font_size: Option<f32>,
    contents: Option<String>,
    ready: PreparedPane,
) -> SavedPane {
    let (agent_state, agent_since) = ready.agent_work.unzip();
    SavedPane {
        cwd: ready.cwd,
        profile,
        contents,
        process: ready.process,
        tyttyy_host: ready.tyttyy_host,
        tyttyy_session: ready.tyttyy_session,
        font_size,
        command: ready.cmd.command,
        exe: ready.cmd.exe,
        env: ready.cmd.env,
        env_remove: ready.cmd.env_remove,
        foreground: ready.cmd.foreground,
        foreground_root: ready.cmd.foreground_root,
        command_override: ready.cmd.command_override,
        command_override_pid: ready.cmd.command_override_pid,
        launch_command: ready.cmd.launch_command,
        launch_env: ready.cmd.launch_env,
        launch_env_remove: ready.cmd.launch_env_remove,
        reported_title: ready.reported_title,
        agent_state,
        agent_since,
    }
}

/// Basename of a command path (handles both POSIX `/` and Windows `\`).
fn command_basename(program: &str) -> &str {
    program.rsplit(['/', '\\']).next().unwrap_or(program)
}

/// Normalized shell name (path, leading `-`, `.exe` stripped, lowercased).
fn shell_stem(program: &str) -> String {
    let base = command_basename(program);
    let base = base.strip_prefix('-').unwrap_or(base);
    let stem = base
        .strip_suffix(".exe")
        .or_else(|| base.strip_suffix(".EXE"))
        .unwrap_or(base);
    stem.to_ascii_lowercase()
}

fn is_shell_name(program: &str) -> bool {
    matches!(
        shell_stem(program).as_str(),
        "sh" | "bash"
            | "zsh"
            | "dash"
            | "fish"
            | "nu"
            | "nushell"
            | "ksh"
            | "mksh"
            | "ash"
            | "tcsh"
            | "csh"
            | "pwsh"
            | "powershell"
            | "cmd"
    )
}

fn is_skipped_command(program: &str, skip_commands: &[String]) -> bool {
    let base = command_basename(program);
    let base = base.strip_prefix('-').unwrap_or(base);
    skip_commands
        .iter()
        .any(|configured| program_matches(configured, base))
}

fn is_interactive_shell_flag(arg: &str) -> bool {
    matches!(
        arg,
        "-l" | "--login"
            | "-Login"
            | "-login"
            | "-i"
            | "--interactive"
            | "-il"
            | "-li"
            | "--posix"
            | "-NoLogo"
            | "-nologo"
    )
}

fn is_default_shell_args(args: &[String]) -> bool {
    if args.is_empty() {
        return true;
    }
    // Strip leading interactive/login flags (`bash --posix`, `zsh -l`, `pwsh -Login`).
    let mut rest = args;
    while let Some((first, tail)) = rest.split_first() {
        if is_interactive_shell_flag(first) {
            rest = tail;
        } else {
            break;
        }
    }
    if rest.is_empty() {
        return true;
    }
    // Recognise pytty's own shell-integration invocations for nushell and PowerShell
    // without misclassifying arbitrary `pwsh -Command ...` or `nu --execute ...` commands.
    if let [flag, script] = rest
        && flag == "--execute"
        && script.contains("pytty.nu")
    {
        return true;
    }
    if let [no_exit, cmd_flag, script] = rest
        && no_exit.eq_ignore_ascii_case("-NoExit")
        && cmd_flag.eq_ignore_ascii_case("-Command")
        && script.contains("pytty.ps1")
    {
        return true;
    }
    false
}

fn is_default_shell_process(argv: &[String], config_command: &[String]) -> bool {
    let Some(first) = argv.first() else {
        return true;
    };
    if !config_command.is_empty() {
        if argv == config_command {
            return true;
        }
        // When the configured command is an interactive shell (e.g. `["bash"]` or
        // `["pwsh"]`), shell integration or Windows path resolution rewrites its argv
        // (`["/bin/bash", "--posix"]`, `["C:\...\pwsh.exe", "-NoExit", "-Command", ...]`).
        if is_shell_name(&config_command[0]) && is_default_shell_args(&config_command[1..]) {
            return shell_stem(first) == shell_stem(&config_command[0])
                && is_default_shell_args(&argv[1..]);
        }
        return false;
    }
    (first.starts_with('-') && argv.len() == 1)
        || (is_shell_name(first) && is_default_shell_args(&argv[1..]))
}

/// Whether the pane's root process is an interactive shell (whose foreground child is the
/// user's running program) rather than a dedicated command or script.
fn root_process_is_shell(meta: &PaneCommandMeta) -> bool {
    if meta.restored_foreground.is_some() {
        return false;
    }
    if let Some(cmd) = &meta.launch_command {
        return is_shell_command(cmd);
    }
    if !meta.config_command.is_empty() {
        return is_shell_command(&meta.config_command);
    }
    true
}

/// Whether `cmd` starts an interactive shell (`zsh`, `bash -l`), not a program or script.
fn is_shell_command(cmd: &[String]) -> bool {
    cmd.first().is_some_and(|p| is_shell_name(p))
        && is_default_shell_args(cmd.get(1..).unwrap_or(&[]))
}

/// What a pane saves after Quit and End Programs: no program, foreground command or
/// `set-restore-command` override to start again. Only the pane's own shell (when it was
/// launched with one) and its launch environment come back.
fn ended_pane_command(meta: &PaneCommandMeta) -> SavedCommand {
    let shell = meta
        .launch_command
        .clone()
        .filter(|cmd| is_shell_command(cmd));
    SavedCommand {
        command: shell.unwrap_or_default(),
        env: meta.launch_env.clone(),
        env_remove: meta.launch_env_remove.clone(),
        ..SavedCommand::default()
    }
}

fn is_shell_integration_value(value: &str) -> bool {
    value.contains("/shell-integration/") || value.contains("\\shell-integration\\")
}

/// Remove pytty's own shell-integration variables and entries already provided by the
/// pane's `[terminal.env]` / profile `env` config so saved sessions never leak transient
/// integration paths or pin stale config values.
fn clean_captured_env(
    raw_env: &[(String, String)],
    raw_env_remove: &[String],
    meta: &PaneCommandMeta,
    is_root_shell: bool,
) -> (BTreeMap<String, String>, Vec<String>) {
    let mut env: BTreeMap<String, String> = raw_env.iter().cloned().collect();
    let mut env_remove = raw_env_remove.to_vec();

    // Never persist pytty's hashed shell-integration directory paths from any process.
    env.retain(|k, v| {
        if (k.eq_ignore_ascii_case("ZDOTDIR")
            || k.eq_ignore_ascii_case("ENV")
            || k.eq_ignore_ascii_case("XDG_DATA_DIRS"))
            && is_shell_integration_value(v)
        {
            return false;
        }
        if is_root_shell
            && (k.eq_ignore_ascii_case("ZDOTDIR")
                || k.eq_ignore_ascii_case("ENV")
                || k.eq_ignore_ascii_case("XDG_DATA_DIRS")
                || k.eq_ignore_ascii_case("HISTFILE"))
        {
            return false;
        }
        true
    });
    if is_root_shell {
        env_remove.retain(|k| {
            !k.eq_ignore_ascii_case("ZDOTDIR")
                && !k.eq_ignore_ascii_case("ENV")
                && !k.eq_ignore_ascii_case("XDG_DATA_DIRS")
                && !k.eq_ignore_ascii_case("HISTFILE")
        });
    }

    // Drop variables that merely repeat `[terminal.env]` / profile `env` (unless also
    // explicitly given as a per-pane launch override) so editing config.toml takes effect
    // on restore.
    if !meta.config_env.is_empty() {
        env.retain(|k, v| meta.launch_env.contains_key(k) || meta.config_env.get(k) != Some(v));
    }

    (env, env_remove)
}

/// Prepare saved `command` for spawning: if `argv[0]` is a login-shell `-name` (e.g.
/// `-zsh`), replace it with `exe` when known or strip the leading `-`.
fn restore_argv(command: &[String], exe: Option<&Path>) -> Vec<String> {
    let mut argv = command.to_vec();
    if let Some(first) = argv.first_mut()
        && let Some(stripped) = first.strip_prefix('-')
    {
        if let Some(exe_str) = exe.and_then(Path::to_str).filter(|s| !s.is_empty()) {
            *first = exe_str.to_owned();
        } else if !stripped.is_empty() {
            *first = stripped.to_owned();
        }
    }
    argv
}

/// Pure decision function for what command and environment fields to write to `session.toml`.
fn decide_saved_command(
    restore_commands: bool,
    skip_commands: &[String],
    meta: &PaneCommandMeta,
    live_fg_is_child: bool,
    override_active: bool,
    live_process: Option<ProcessCommand>,
) -> SavedCommand {
    if !restore_commands {
        return SavedCommand::default();
    }
    let root_is_shell = root_process_is_shell(meta);

    // 0. Explicit per-pane restore command override (`set-restore-command`), when still
    // active for the current process.
    if override_active
        && let Some(ov) = &meta.restore_override
        && !ov.command.is_empty()
        && !is_skipped_command(&ov.command[0], skip_commands)
    {
        let (env, env_remove) = if let Some(ref live) = live_process {
            clean_captured_env(
                &live.env,
                &live.env_remove,
                meta,
                root_is_shell && !live_fg_is_child,
            )
        } else if let Some(restored) = &meta.restored_foreground {
            (restored.env.clone(), restored.env_remove.clone())
        } else {
            (meta.launch_env.clone(), meta.launch_env_remove.clone())
        };
        let explicit_path = ov.command[0].contains(['/', '\\']);
        let exe = if explicit_path {
            None
        } else {
            live_process
                .as_ref()
                .filter(|live| {
                    live.argv.first().is_some_and(|first| {
                        command_basename(first) == command_basename(&ov.command[0])
                    })
                })
                .and_then(|live| live.exe.clone())
                .or_else(|| {
                    meta.restored_foreground
                        .as_ref()
                        .filter(|r| {
                            r.command.first().is_some_and(|first| {
                                command_basename(first) == command_basename(&ov.command[0])
                            })
                        })
                        .and_then(|r| r.exe.clone())
                })
        };
        let foreground = root_is_shell || meta.restored_foreground.is_some();
        let foreground_root = meta.restored_foreground.is_some();
        return SavedCommand {
            command: ov.command.clone(),
            exe,
            env,
            env_remove,
            foreground,
            foreground_root,
            command_override: true,
            command_override_pid: ov.owner_pid,
            launch_command: meta.launch_command.clone().unwrap_or_default(),
            launch_env: meta.launch_env.clone(),
            launch_env_remove: meta.launch_env_remove.clone(),
        };
    }

    // 1. Interactive shell running a foreground child process.
    if root_is_shell
        && live_fg_is_child
        && let Some(ref cmd) = live_process
        && !cmd.argv.is_empty()
        && !is_skipped_command(&cmd.argv[0], skip_commands)
    {
        let (env, env_remove) = clean_captured_env(&cmd.env, &cmd.env_remove, meta, false);
        return SavedCommand {
            command: cmd.argv.clone(),
            exe: cmd.exe.clone(),
            env,
            env_remove,
            foreground: true,
            foreground_root: false,
            launch_command: meta.launch_command.clone().unwrap_or_default(),
            launch_env: meta.launch_env.clone(),
            launch_env_remove: meta.launch_env_remove.clone(),
            ..SavedCommand::default()
        };
    }

    // 2. Pane still running a previously restored foreground program as its root process.
    if let Some(restored) = &meta.restored_foreground {
        if let Some(ref live) = live_process
            && !live.argv.is_empty()
            && !is_skipped_command(&live.argv[0], skip_commands)
        {
            let (env, env_remove) = if live.env.is_empty() && live.env_remove.is_empty() {
                (restored.env.clone(), restored.env_remove.clone())
            } else {
                clean_captured_env(&live.env, &live.env_remove, meta, false)
            };
            return SavedCommand {
                command: live.argv.clone(),
                exe: live.exe.clone().or_else(|| restored.exe.clone()),
                env,
                env_remove,
                foreground: true,
                foreground_root: true,
                launch_command: meta.launch_command.clone().unwrap_or_default(),
                launch_env: meta.launch_env.clone(),
                launch_env_remove: meta.launch_env_remove.clone(),
                ..SavedCommand::default()
            };
        }
        return SavedCommand {
            command: restored.command.clone(),
            exe: restored.exe.clone(),
            env: restored.env.clone(),
            env_remove: restored.env_remove.clone(),
            foreground: true,
            foreground_root: true,
            launch_command: meta.launch_command.clone().unwrap_or_default(),
            launch_env: meta.launch_env.clone(),
            launch_env_remove: meta.launch_env_remove.clone(),
            ..SavedCommand::default()
        };
    }

    // 3. Pane explicitly launched with a custom command (`SpawnOptions::command`).
    if let Some(launch_cmd) = &meta.launch_command {
        if !root_is_shell
            && let Some(ref live) = live_process
            && !live.argv.is_empty()
            && !is_skipped_command(&live.argv[0], skip_commands)
        {
            let (env, env_remove) = if live.env.is_empty() && live.env_remove.is_empty() {
                (meta.launch_env.clone(), meta.launch_env_remove.clone())
            } else {
                clean_captured_env(&live.env, &live.env_remove, meta, false)
            };
            return SavedCommand {
                command: live.argv.clone(),
                exe: live.exe.clone(),
                env,
                env_remove,
                foreground: false,
                foreground_root: false,
                ..SavedCommand::default()
            };
        }
        return SavedCommand {
            command: launch_cmd.clone(),
            exe: None,
            env: meta.launch_env.clone(),
            env_remove: meta.launch_env_remove.clone(),
            foreground: false,
            foreground_root: false,
            ..SavedCommand::default()
        };
    }

    // 4. Configured non-shell command/script (profile/terminal `command`): the profile
    // already owns the command; keep only explicit per-pane env overrides if any.
    if !root_is_shell {
        return SavedCommand {
            env: meta.launch_env.clone(),
            env_remove: meta.launch_env_remove.clone(),
            ..SavedCommand::default()
        };
    }

    // 5. Default/profile interactive shell with no eligible foreground child:
    // check if it `exec`'d a non-shell program (or was an adopted daemon pane), else
    // preserve any custom launch env.
    if !live_fg_is_child
        && let Some(ref live) = live_process
        && !live.argv.is_empty()
    {
        if !is_default_shell_process(&live.argv, &meta.config_command)
            && !is_skipped_command(&live.argv[0], skip_commands)
        {
            let (env, env_remove) = clean_captured_env(&live.env, &live.env_remove, meta, false);
            return SavedCommand {
                command: live.argv.clone(),
                exe: live.exe.clone(),
                env,
                env_remove,
                foreground: !meta.adopted,
                foreground_root: !meta.adopted,
                launch_command: Vec::new(),
                launch_env: meta.launch_env.clone(),
                launch_env_remove: meta.launch_env_remove.clone(),
                ..SavedCommand::default()
            };
        }
        if meta.adopted && meta.launch_env.is_empty() && meta.launch_env_remove.is_empty() {
            let (env, env_remove) = clean_captured_env(&live.env, &live.env_remove, meta, true);
            return SavedCommand {
                env,
                env_remove,
                ..SavedCommand::default()
            };
        }
    }

    SavedCommand {
        env: meta.launch_env.clone(),
        env_remove: meta.launch_env_remove.clone(),
        ..SavedCommand::default()
    }
}

/// Query a live session for its working directory, command, and environment diff.
/// The returned `bool` is `true` when a process-command query was attempted for a live
/// target PID and failed (e.g. host-agent timeout or protocol < 1.6).
pub(super) fn capture_live_pane(
    session: &Session,
    cached_cwd: Option<PathBuf>,
    meta: &PaneCommandMeta,
    restore_commands: bool,
    skip_commands: &[String],
    deadline: Instant,
) -> (Option<PathBuf>, SavedCommand, bool) {
    let child_pid = session.child_pid();
    let fg = (child_pid != 0 && session.exit_status().is_none())
        .then(|| session.foreground_command_process())
        .flatten();
    let root_is_shell = root_process_is_shell(meta);
    let fg_is_child = fg.as_ref().is_some_and(|p| p.pid != child_pid);

    let target_pid = if root_is_shell && fg_is_child {
        fg.as_ref().map(|p| p.pid)
    } else if child_pid != 0 && session.exit_status().is_none() {
        Some(child_pid)
    } else {
        None
    };

    let live_process = if restore_commands {
        target_pid.and_then(|pid| session.process_command(pid, deadline))
    } else {
        None
    };
    let override_anchor = if root_is_shell && fg_is_child {
        fg.as_ref().map(|p| p.pid)
    } else if !root_is_shell && child_pid != 0 {
        Some(child_pid)
    } else {
        None
    };
    let mut query_unknown = false;
    let override_active = meta
        .restore_override
        .as_ref()
        .is_some_and(|ov| match ov.owner_pid {
            None => true,
            Some(pid) => {
                if session.exit_status().is_some() {
                    false
                } else if child_pid == 0 {
                    query_unknown = true;
                    true
                } else if child_pid == pid || fg.as_ref().is_some_and(|p| p.pid == pid) {
                    true
                } else if let Some(anchor) = override_anchor {
                    match session.process_is_descendant(pid, anchor, deadline) {
                        Some(true) => true,
                        Some(false) => false,
                        None => {
                            query_unknown = true;
                            true
                        }
                    }
                } else if fg.is_none() {
                    query_unknown = true;
                    true
                } else {
                    false
                }
            }
        });

    let live_missing = live_process.is_none();
    let cmd = decide_saved_command(
        restore_commands,
        skip_commands,
        meta,
        fg_is_child,
        override_active,
        live_process,
    );
    let query_failed = restore_commands
        && (query_unknown
            || (session.exit_status().is_none() && child_pid == 0)
            || (target_pid.is_some() && live_missing));

    // Prefer the foreground child's directory when saving a foreground command; otherwise
    // prefer OSC 7 local CWD, then the process's OS cwd, then the cached CWD.
    let osc7_cwd = session
        .cwd()
        .filter(crate::session::Cwd::is_local)
        .map(|cwd| cwd.path)
        .filter(|path| is_host_path_kind(path, pytty_pty::PathKind::Folder));
    let cwd = if root_is_shell && fg_is_child {
        fg.as_ref()
            .and_then(|p| session.process_cwd(p.pid, deadline))
            .or(osc7_cwd)
            .or_else(|| {
                (child_pid != 0)
                    .then(|| session.process_cwd(child_pid, deadline))
                    .flatten()
            })
            .or(cached_cwd)
    } else {
        osc7_cwd
            .or_else(|| target_pid.and_then(|pid| session.process_cwd(pid, deadline)))
            .or(cached_cwd)
    };

    (cwd, cmd, query_failed)
}

/// `node` in pre-order into `out`, panes described by `save_pane`.
fn save_tree(
    node: &Node,
    out: &mut Vec<SavedNode>,
    save_pane: &mut impl FnMut(PaneId) -> SavedNode,
) {
    match node {
        Node::Pane(pane) => out.push(save_pane(*pane)),
        Node::Split {
            axis,
            ratio,
            first,
            second,
            ..
        } => {
            out.push(SavedNode::Split {
                horizontal: *axis == Axis::Horizontal,
                ratio: *ratio,
            });
            save_tree(first, out, save_pane);
            save_tree(second, out, save_pane);
        }
    }
}

/// A file name this module wrote, not a path somewhere else.
/// Remove the snapshot files in `dir` that `keep` does not want.
fn remove_snapshots(dir: &Path, keep: impl Fn(&str) -> bool) -> io::Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_snapshot_name(&name) && !keep(&name) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Ok(())
}

fn is_snapshot_name(name: &str) -> bool {
    name.starts_with(SNAPSHOT_PREFIX)
        && name.ends_with(SNAPSHOT_SUFFIX)
        && !name.contains(['/', '\\'])
        && !name.contains("..")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_attempts_the_command_once_even_after_an_error() {
        let mut config = crate::Config::default();
        config.startup.run = vec!["pytty-no-such-startup-program".into()];
        let (mut ws, _) = Workspace::new(config, std::sync::Arc::new(|_| {}));
        assert!(ws.finish_startup().is_err());
        assert!(ws.finish_startup().is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn startup_passes_the_workspace_environment_and_literal_arguments() {
        let path = std::env::temp_dir().join(format!("pytty-startup-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut config = crate::Config::default();
        config.startup.run = [
            "/bin/sh",
            "-c",
            r#"printf '%s' "$1" > "$PYTTY_TEST_OUTPUT""#,
            "sh",
            "a b $HOME",
        ]
        .map(String::from)
        .to_vec();
        let (mut ws, _) = Workspace::new(config, std::sync::Arc::new(|_| {}));
        ws.set_session_env("PYTTY_TEST_OUTPUT", path.to_str().unwrap());
        ws.finish_startup().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::fs::read(&path).ok().as_deref() != Some(b"a b $HOME") {
            assert!(
                std::time::Instant::now() < deadline,
                "startup command did not write its argument"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn skip_matches_executable_names() {
        assert!(program_matches("monitor", "monitor"));
        assert!(!program_matches("mon", "monitor"));
        assert!(!program_matches("mon*", "monitor"));
        assert_eq!(program_matches("monitor", "MONITOR.Exe"), cfg!(windows));
    }

    /// `[restore] skip` matches each name of the foreground program (ADR 0034).
    #[test]
    fn skip_matches_either_name_of_the_program() {
        let skip = vec!["claude".to_owned()];
        assert_eq!(
            matching_program(&skip, &["2.1.345", "claude"]),
            Some(&skip[0])
        );
        assert_eq!(matching_program(&skip, &["2.1.345"]), None);
    }

    /// On macOS a save skips a program by the name of the symlink that started it: the
    /// `proc_name` of a symlink `claude` to `sleep` is `sleep`.
    #[cfg(target_vendor = "apple")]
    #[test]
    fn a_save_skips_a_program_by_the_name_of_its_symlink() {
        let dir = std::env::temp_dir().join(format!("pytty-skip-link-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let link = dir.join("claude");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink("/bin/sleep", &link).unwrap();
        let mut config = crate::Config::default();
        config.terminal.command = vec![link.to_str().unwrap().to_owned(), "30".to_owned()];
        config.restore.skip = vec!["claude".to_owned()];
        let (mut ws, _) = Workspace::new(config, Arc::new(|_| {}));
        let window = ws.open_window(None).unwrap();
        let pane = ws.focused_pane(window).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        // The exec helper holds the terminal for a moment before it runs the program.
        while !(ws.session(pane).unwrap().foreground_process()).is_some_and(|p| p.name == "sleep") {
            assert!(Instant::now() < deadline, "sleep did not start");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(ws.skipped_on_save(pane));
        drop(ws);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_file_is_readable_toml() {
        let window = SavedWindow {
            active_tab: 0,
            font_size: 13.0,
            state: WindowState::Maximized,
            frame: Some(WindowFrame {
                x: 10.0,
                y: 20.0,
                width: 800.0,
                height: 600.0,
            }),
            screen: Some(WindowScreen {
                connector: "DP-6".into(),
                scale: 2.0,
                ..WindowScreen::default()
            }),
            workspace: Some(1),
            all_workspaces: false,
            minimized: true,
            away: Some(WindowPlace {
                state: WindowState::Fullscreen,
                frame: None,
                screen: Some(WindowScreen {
                    connector: "eDP-1".into(),
                    ..WindowScreen::default()
                }),
                ..WindowPlace::default()
            }),
            pinned: Some(SavedPinned {
                edge: "down".into(),
                share: 0.25,
                focused: true,
                nodes: Vec::new(),
                pane: SavedPane {
                    cwd: Some("/var".into()),
                    ..SavedPane::default()
                },
            }),
            active_space: 0,
            sidebar: None,
            sidebar_width: None,
            sidebar_split: None,
            agents_sort: None,
            spaces: Vec::new(),
            tabs: vec![SavedTab {
                title: None,
                favorite: false,
                zoomed: false,
                zoom_levels: 0,
                space: 0,
                nodes: vec![
                    SavedNode::Split {
                        horizontal: true,
                        ratio: 0.5,
                    },
                    SavedNode::Pane {
                        focused: true,
                        pane: Box::new(SavedPane {
                            cwd: Some("/tmp".into()),
                            contents: Some("pane-0.snapshot".into()),
                            process: Some("00c0ffee00c0ffee".into()),
                            ..SavedPane::default()
                        }),
                    },
                    SavedNode::Pane {
                        focused: false,
                        pane: Box::new(SavedPane {
                            profile: Some("work".into()),
                            ..SavedPane::default()
                        }),
                    },
                ],
            }],
        };
        // The file of a restart: the flag and the hotkey window.
        let saved = SavedSession {
            version: VERSION,
            restart: true,
            windows: vec![window.clone()],
            hotkey: Some(SavedHotkey {
                shown: true,
                window,
            }),
        };
        let text = toml::to_string(&saved).unwrap();
        assert!(text.contains("restart = true"), "{text}");
        assert!(text.contains("[hotkey]\nshown = true"), "{text}");
        assert!(text.contains("kind = \"split\""), "{text}");
        // A pane's fields stay where they always were: beside its kind.
        assert!(text.contains("cwd = \"/tmp\""), "{text}");
        assert!(text.contains("process = \"00c0ffee00c0ffee\""), "{text}");
        // The workspace and the minimized state of the home place are keys of the window;
        // the false `all_workspaces` is absent.
        assert!(text.contains("workspace = 1\nminimized = true\n"), "{text}");
        assert!(!text.contains("all_workspaces"), "{text}");
        assert_eq!(toml::from_str::<SavedSession>(&text).unwrap(), saved);
        // The file of a quit, also that of an older pytty, has neither.
        let quit = toml::from_str::<SavedSession>("version = 1\n").unwrap();
        assert!(!quit.restart && quit.hotkey.is_none());
        let text = toml::to_string(&quit).unwrap();
        assert!(
            !text.contains("restart") && !text.contains("hotkey"),
            "{text}"
        );
    }

    #[test]
    fn only_its_own_snapshot_files_are_read() {
        assert!(is_snapshot_name("pane-3.snapshot"));
        assert!(!is_snapshot_name("pane-../../secret.snapshot"));
        assert!(!is_snapshot_name("/etc/pane-1.snapshot"));
        assert!(!is_snapshot_name("notes.txt"));
    }

    #[test]
    fn a_save_and_a_checkpoint_write_the_windows_in_the_order_of_their_focus() {
        let mut config = crate::Config::default();
        config.terminal.command = vec!["/bin/sh".into(), "-c".into(), "sleep 30".into()];
        let (mut ws, _) = Workspace::new(config, Arc::new(|_| {}));
        let [a, b, c] = [(); 3].map(|_| ws.open_window(None).unwrap());
        let hotkey = ws.open_window(None).unwrap();
        ws.set_hotkey_window(hotkey);
        let order =
            |ws: &Workspace| -> Vec<WindowId> { ws.saved_windows().iter().map(|w| w.id).collect() };
        assert_eq!(order(&ws), [a, b, c]);
        for (window, focused) in [(c, true), (c, false), (a, true), (a, false), (c, true)] {
            ws.set_window_focused(window, focused);
        }
        ws.set_window_focused(hotkey, true);
        // b never had the focus, c had it last.
        assert_eq!(order(&ws), [b, a, c]);
    }

    #[cfg(unix)]
    #[test]
    fn live_checkpoint_writes_tabs_splits_and_manual_titles_without_quit() {
        let dir = std::env::temp_dir().join(format!(
            "pytty-checkpoint-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut config = crate::Config::default();
        config.terminal.command = vec!["/bin/sh".into(), "-c".into(), "sleep 30".into()];
        let (mut ws, _) = Workspace::new(config, Arc::new(|_| {}));
        ws.checkpoint
            .set_debounce(Duration::from_millis(25), Duration::from_millis(100));
        assert!(ws.restore_from(Some(&dir)).unwrap().is_empty());

        let window = ws.open_window(None).unwrap();
        let first_pane = ws.focused_pane(window).unwrap();
        let first_tab = ws.snapshot(window).unwrap().tabs[0].id;
        assert!(ws.set_tab_title(first_tab, Some("Primary".into())));
        assert!(
            ws.perform(Action::Split(Direction::Right), first_pane)
                .unwrap()
        );
        assert!(ws.perform(Action::NewTab, first_pane).unwrap());
        let second_tab = ws.snapshot(window).unwrap().tabs[1].id;
        assert!(ws.set_tab_title(second_tab, Some("Logs".into())));
        let _ = ws.poll_events();

        let state_file = dir.join(STATE_FILE);
        let deadline = Instant::now() + Duration::from_secs(5);
        let saved = loop {
            if let Ok(text) = std::fs::read_to_string(&state_file)
                && let Ok(parsed) = toml::from_str::<SavedSession>(&text)
                && parsed.windows.first().is_some_and(|w| {
                    w.tabs.len() == 2 && w.tabs[1].title.as_deref() == Some("Logs")
                })
            {
                break parsed;
            }
            assert!(
                Instant::now() < deadline,
                "live checkpoint did not write updated session.toml"
            );
            std::thread::sleep(Duration::from_millis(15));
        };

        assert_eq!(saved.windows.len(), 1);
        let win = &saved.windows[0];
        assert_eq!(win.active_tab, 1);
        assert_eq!(win.tabs.len(), 2);
        assert_eq!(win.tabs[0].title.as_deref(), Some("Primary"));
        assert_eq!(win.tabs[0].nodes.len(), 3); // split + 2 panes
        assert_eq!(win.tabs[1].title.as_deref(), Some("Logs"));
        let writes_before = ws.checkpoint.writes();

        // Opening a hotkey window must not leak it into the checkpoint or trigger a write.
        let hotkey = ws.open_window(None).unwrap();
        ws.set_hotkey_window(hotkey);
        let _ = ws.poll_events();
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(ws.checkpoint.writes(), writes_before);
        let after =
            toml::from_str::<SavedSession>(&std::fs::read_to_string(&state_file).unwrap()).unwrap();
        assert_eq!(after.windows.len(), 1);

        // cancel_and_wait (used by save_to) must not permanently stop future checkpoints.
        ws.checkpoint.cancel_and_wait();
        assert!(ws.set_tab_title(second_tab, Some("Logs2".into())));
        let _ = ws.poll_events();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(text) = std::fs::read_to_string(&state_file)
                && text.contains("Logs2")
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "checkpoint did not resume after cancel_and_wait"
            );
            std::thread::sleep(Duration::from_millis(15));
        }

        // A new width of the sidebar (a drag) is written with no other change.
        assert!(ws.set_sidebar_width(window, 260));
        let _ = ws.poll_events();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !std::fs::read_to_string(&state_file)
            .is_ok_and(|text| text.contains("sidebar_width = 260"))
        {
            assert!(
                Instant::now() < deadline,
                "a new sidebar width did not start a checkpoint"
            );
            std::thread::sleep(Duration::from_millis(15));
        }

        drop(ws);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn decide_saved_command_captures_foreground_and_skips_denylisted() {
        let skip = crate::config::default_skip_commands();
        let shell_meta = PaneCommandMeta::default();

        // Foreground child with custom env is captured as foreground = true.
        let claude = ProcessCommand {
            argv: vec!["claude".into(), "--resume".into(), "sess-1".into()],
            exe: Some(PathBuf::from("/usr/local/bin/claude")),
            env: vec![("CLAUDE_CONFIG_DIR".into(), "/home/u/.claude-work".into())],
            env_remove: vec!["OLD_FLAG".into()],
        };
        let saved = decide_saved_command(true, &skip, &shell_meta, true, false, Some(claude));
        assert!(saved.foreground);
        assert!(!saved.foreground_root);
        assert_eq!(saved.command, vec!["claude", "--resume", "sess-1"]);
        assert_eq!(
            saved.env.get("CLAUDE_CONFIG_DIR").map(String::as_str),
            Some("/home/u/.claude-work")
        );
        assert_eq!(saved.env_remove, vec!["OLD_FLAG"]);

        // Restored foreground command running as root sets foreground_root = true and
        // strips shell-integration paths and redundant config [env] entries.
        let mut root_resumed = PaneCommandMeta::default();
        root_resumed
            .config_env
            .insert("EDITOR".into(), "nvim".into());
        root_resumed.restored_foreground = Some(RestoredCommand {
            command: vec!["claude".into()],
            exe: None,
            env: BTreeMap::new(),
            env_remove: Vec::new(),
        });
        let live_root = ProcessCommand {
            argv: vec!["claude".into()],
            exe: None,
            env: vec![
                ("CLAUDE_CONFIG_DIR".into(), "/home/u/.claude-b".into()),
                ("EDITOR".into(), "nvim".into()),
                (
                    "ZDOTDIR".into(),
                    "/home/u/.local/state/pytty/shell-integration/abcd/zsh".into(),
                ),
            ],
            env_remove: vec![],
        };
        let saved = decide_saved_command(true, &skip, &root_resumed, false, false, Some(live_root));
        assert!(saved.foreground);
        assert!(saved.foreground_root);
        assert_eq!(
            saved.env.get("CLAUDE_CONFIG_DIR").map(String::as_str),
            Some("/home/u/.claude-b")
        );
        assert!(!saved.env.contains_key("EDITOR"));
        assert!(!saved.env.contains_key("ZDOTDIR"));

        // Destructive foreground child in skip_commands is NOT captured, while pane's own
        // launch env is still preserved.
        let mut env_shell_meta = PaneCommandMeta::default();
        env_shell_meta
            .launch_env
            .insert("CLAUDE_CONFIG_DIR".into(), "/home/u/.claude-a".into());
        let rm = ProcessCommand {
            argv: vec!["/bin/rm".into(), "-rf".into(), "/tmp/x".into()],
            exe: Some(PathBuf::from("/bin/rm")),
            env: vec![],
            env_remove: vec![],
        };
        let saved = decide_saved_command(true, &skip, &env_shell_meta, true, false, Some(rm));
        assert!(saved.command.is_empty());
        assert!(!saved.foreground);
        assert_eq!(
            saved.env.get("CLAUDE_CONFIG_DIR").map(String::as_str),
            Some("/home/u/.claude-a")
        );

        // Idle login shell produces empty SavedCommand (no clutter in session.toml).
        let zsh = ProcessCommand {
            argv: vec!["-zsh".into()],
            exe: Some(PathBuf::from("/usr/bin/zsh")),
            env: vec![("ZDOTDIR".into(), "/tmp/pytty-si".into())],
            env_remove: vec![],
        };
        let saved = decide_saved_command(true, &skip, &shell_meta, false, false, Some(zsh));
        assert_eq!(saved, SavedCommand::default());

        // `restore.commands = false` saves nothing.
        let nvim = ProcessCommand {
            argv: vec!["nvim".into(), "README.md".into()],
            ..ProcessCommand::default()
        };
        let saved = decide_saved_command(false, &skip, &shell_meta, true, false, Some(nvim));
        assert_eq!(saved, SavedCommand::default());
    }

    #[test]
    fn decide_saved_command_applies_active_override_and_preserves_env() {
        let skip = crate::config::default_skip_commands();
        let meta = PaneCommandMeta {
            restore_override: Some(RestoreCommandOverride {
                command: vec![
                    "agy".into(),
                    "--dangerously-skip-permissions".into(),
                    "--resume".into(),
                    "1a701133".into(),
                ],
                owner_pid: Some(4242),
            }),
            ..PaneCommandMeta::default()
        };

        // Active override replaces the OS cmdline while keeping live env and matching exe.
        let live = ProcessCommand {
            argv: vec!["agy".into(), "--dangerously-skip-permissions".into()],
            exe: Some(PathBuf::from("/home/u/.local/bin/agy")),
            env: vec![("AWS_PROFILE".into(), "dev".into())],
            env_remove: vec!["OLD".into()],
        };
        let saved = decide_saved_command(true, &skip, &meta, true, true, Some(live.clone()));
        assert!(saved.foreground);
        assert!(!saved.foreground_root);
        assert!(saved.command_override);
        assert_eq!(saved.command_override_pid, Some(4242));
        assert_eq!(
            saved.command,
            vec![
                "agy",
                "--dangerously-skip-permissions",
                "--resume",
                "1a701133"
            ]
        );
        assert_eq!(
            saved.exe.as_deref(),
            Some(Path::new("/home/u/.local/bin/agy"))
        );
        assert_eq!(
            saved.env.get("AWS_PROFILE").map(String::as_str),
            Some("dev")
        );
        assert_eq!(saved.env_remove, vec!["OLD"]);

        // Override still works when live_process query is unavailable (e.g. older ptyd).
        let saved_offline = decide_saved_command(true, &skip, &meta, true, true, None);
        assert!(saved_offline.command_override);
        assert_eq!(
            saved_offline.command,
            vec![
                "agy",
                "--dangerously-skip-permissions",
                "--resume",
                "1a701133"
            ]
        );
        assert!(saved_offline.exe.is_none());

        // Override with an explicit path does not borrow a different live exe path.
        let explicit_exe = PaneCommandMeta {
            restore_override: Some(RestoreCommandOverride {
                command: vec!["/opt/custom/agy".into(), "--resume".into(), "id".into()],
                owner_pid: Some(4242),
            }),
            ..PaneCommandMeta::default()
        };
        let saved_explicit =
            decide_saved_command(true, &skip, &explicit_exe, true, true, Some(live.clone()));
        assert_eq!(
            saved_explicit.command,
            vec!["/opt/custom/agy", "--resume", "id"]
        );
        assert!(saved_explicit.exe.is_none());

        // Override naming a different executable does not inherit an unrelated exe path.
        let diff_exe = PaneCommandMeta {
            restore_override: Some(RestoreCommandOverride {
                command: vec!["nvim".into(), "-S".into(), "sess.vim".into()],
                owner_pid: None,
            }),
            ..PaneCommandMeta::default()
        };
        let saved_diff =
            decide_saved_command(true, &skip, &diff_exe, true, true, Some(live.clone()));
        assert_eq!(saved_diff.command, vec!["nvim", "-S", "sess.vim"]);
        assert!(saved_diff.exe.is_none());

        // Inactive override (owning pid exited) falls back to normal shell detection.
        let zsh = ProcessCommand {
            argv: vec!["-zsh".into()],
            exe: Some(PathBuf::from("/usr/bin/zsh")),
            env: vec![],
            env_remove: vec![],
        };
        let saved_inactive = decide_saved_command(true, &skip, &meta, false, false, Some(zsh));
        assert_eq!(saved_inactive, SavedCommand::default());

        // Override on a restored foreground root keeps foreground_root = true.
        let mut root_meta = meta.clone();
        root_meta.restored_foreground = Some(RestoredCommand {
            command: vec!["agy".into(), "--resume".into(), "old".into()],
            exe: Some(PathBuf::from("/home/u/.local/bin/agy")),
            env: BTreeMap::from([("FOO".into(), "bar".into())]),
            env_remove: vec![],
        });
        let saved_root = decide_saved_command(true, &skip, &root_meta, false, true, None);
        assert!(saved_root.foreground);
        assert!(saved_root.foreground_root);
        assert!(saved_root.command_override);
        assert_eq!(saved_root.env.get("FOO").map(String::as_str), Some("bar"));
        assert_eq!(
            saved_root.exe.as_deref(),
            Some(Path::new("/home/u/.local/bin/agy"))
        );

        // Respects skip_commands and restore.commands = false.
        let skip_agy = vec!["agy".into()];
        let saved_skipped =
            decide_saved_command(true, &skip_agy, &meta, true, true, Some(live.clone()));
        assert!(saved_skipped.command.is_empty());
        let saved_disabled = decide_saved_command(false, &skip, &meta, true, true, Some(live));
        assert_eq!(saved_disabled, SavedCommand::default());
    }

    #[test]
    fn restore_argv_normalizes_login_shell_argv0() {
        assert_eq!(
            restore_argv(&["-zsh".into()], Some(Path::new("/usr/bin/zsh"))),
            vec!["/usr/bin/zsh"]
        );
        assert_eq!(restore_argv(&["-zsh".into()], None), vec!["zsh"]);
        assert_eq!(
            restore_argv(&["claude".into(), "--continue".into()], None),
            vec!["claude", "--continue"]
        );
    }

    #[test]
    fn default_shell_detection_handles_integration_rewrites_and_windows_paths() {
        let s = |items: &[&str]| items.iter().map(|v| (*v).to_owned()).collect::<Vec<_>>();

        // Configured `["bash"]` rewritten to `["/bin/bash", "--posix"]` by shell integration.
        assert!(is_default_shell_process(
            &s(&["/bin/bash", "--posix"]),
            &s(&["bash"])
        ));
        assert!(is_default_shell_process(
            &s(&["/usr/bin/bash", "--posix"]),
            &s(&["/usr/bin/bash", "-l"])
        ));
        // Windows resolved full path + PowerShell shell integration.
        assert!(is_default_shell_process(
            &s(&[
                r"C:\Program Files\PowerShell\7\pwsh.exe",
                "-NoExit",
                "-Command",
                r". 'C:\Users\u\AppData\Local\pytty\shell-integration\abc\powershell\pytty.ps1'",
            ]),
            &s(&["pwsh"])
        ));
        // Nushell shell integration.
        assert!(is_default_shell_process(
            &s(&[
                "nu",
                "--login",
                "--execute",
                "source r#'/tmp/shell-integration/abc/nushell/pytty.nu'#"
            ]),
            &s(&[])
        ));
        // Arbitrary PowerShell / bash commands are NOT idle default shells.
        assert!(!is_default_shell_process(
            &s(&["pwsh", "-Command", "Get-Process"]),
            &s(&["pwsh"])
        ));
        assert!(!is_default_shell_process(
            &s(&["/bin/bash", "-c", "sleep 30"]),
            &s(&["bash"])
        ));
    }

    fn space_tabs(
        name: Option<&str>,
        on_screen: bool,
        active_tab: usize,
        titles: &[&str],
    ) -> SpaceTabs {
        let tab = |title: &&str| SavedTab {
            title: Some((*title).to_owned()),
            favorite: false,
            zoomed: false,
            zoom_levels: 0,
            space: 0,
            nodes: Vec::new(),
        };
        SpaceTabs {
            name: name.map(str::to_owned),
            machine: None,
            on_screen,
            active_tab,
            tabs: titles.iter().map(tab).collect(),
        }
    }

    fn flat_titles(flat: &FlatTabs) -> Vec<(usize, &str)> {
        let tabs = flat.tabs.iter();
        tabs.map(|tab| (tab.space, tab.title.as_deref().unwrap()))
            .collect()
    }

    /// A pane that is not saved goes out of the tree as a close does: when the split of
    /// the zoom root goes away, the child that stays is the zoom root.
    #[test]
    fn a_saved_zoom_keeps_what_stays_of_the_zoom_root() {
        // `((a | b) | x) / c`, the zoom root `(a | b) | x`, and x is not saved.
        let [a, b, c, x] = std::array::from_fn(|_| PaneId::new());
        let mut tab = Tab::new(a);
        tab.split(a, Direction::Down, c);
        tab.split(a, Direction::Right, x);
        tab.split(a, Direction::Right, b);
        tab.focus(a);
        tab.zoom_pane_group(a);
        tab.zoom_pane_group(a);
        let kept = tab.root().clone().retain_panes(&|pane| pane != x).unwrap();
        assert_eq!(
            saved_zoom(tab.root(), &kept, a, tab.zoom_root()),
            (true, 1),
            "the zoom root is (a | b)"
        );
        // When the focused pane is not saved, the tab is not zoomed.
        let kept = tab.root().clone().retain_panes(&|pane| pane != a).unwrap();
        assert_eq!(
            saved_zoom(tab.root(), &kept, a, tab.zoom_root()),
            (false, 0)
        );
    }

    #[test]
    fn the_file_has_one_flat_list_of_the_tabs_of_all_spaces() {
        let flat = flatten_spaces(vec![
            space_tabs(Some("pytty"), false, 1, &["a", "b"]),
            space_tabs(None, true, 0, &["c"]),
        ]);
        assert_eq!(flat_titles(&flat), [(0, "a"), (0, "b"), (1, "c")]);
        assert_eq!(flat.active_space, 1);
        assert_eq!(
            flat.active_tab, 2,
            "the index of the tab on screen in the flat list"
        );
        let spaces = |name: Option<&str>, active_tab| SavedSpace {
            name: name.map(str::to_owned),
            machine: None,
            active_tab,
        };
        assert_eq!(flat.spaces, [spaces(Some("pytty"), 1), spaces(None, 0)]);
    }

    #[test]
    fn one_space_with_no_name_has_the_form_of_a_file_from_before_the_spaces() {
        let flat = flatten_spaces(vec![space_tabs(None, true, 1, &["a", "b"])]);
        assert_eq!(flat_titles(&flat), [(0, "a"), (0, "b")]);
        assert!(flat.spaces.is_empty());
        assert_eq!((flat.active_space, flat.active_tab), (0, 1));
        let window = SavedWindow {
            active_tab: flat.active_tab,
            font_size: 13.0,
            state: WindowState::Normal,
            frame: None,
            screen: None,
            workspace: None,
            all_workspaces: false,
            minimized: false,
            active_space: flat.active_space,
            sidebar: None,
            sidebar_width: None,
            sidebar_split: None,
            agents_sort: None,
            away: None,
            pinned: None,
            spaces: flat.spaces,
            tabs: flat.tabs,
        };
        let text = toml::to_string(&window).unwrap();
        for key in ["spaces", "active_space", "\nspace =", "sidebar"] {
            assert!(!text.contains(key), "{key}: {text}");
        }

        // One space with a name keeps the name.
        let flat = flatten_spaces(vec![space_tabs(Some("pytty"), true, 0, &["a"])]);
        assert_eq!(flat.spaces.len(), 1);
    }

    fn window_of(spaces: Vec<SpaceTabs>) -> SavedWindow {
        let flat = flatten_spaces(spaces);
        let text = "active_tab = 0\nfont_size = 13.0\ntabs = []";
        SavedWindow {
            active_tab: flat.active_tab,
            active_space: flat.active_space,
            spaces: flat.spaces,
            tabs: flat.tabs,
            ..toml::from_str(text).unwrap()
        }
    }

    /// A tab with one pane for each host.
    fn on_hosts(mut space: SpaceTabs, hosts: &[&[&str]]) -> SpaceTabs {
        for (tab, hosts) in space.tabs.iter_mut().zip(hosts) {
            let pane = |host: &&str| SavedNode::Pane {
                focused: false,
                pane: Box::new(SavedPane {
                    tyttyy_host: Some((*host).to_owned()),
                    ..SavedPane::default()
                }),
            };
            tab.nodes = hosts.iter().map(pane).collect();
        }
        space
    }

    type Placed<'a> = Vec<(Option<&'a str>, Option<&'a str>, usize, Vec<&'a str>)>;

    /// The name, the machine, the active tab and the titles of the tabs of each space.
    fn placed(window: &SavedWindow) -> Placed<'_> {
        let spaces = window.spaces.iter().enumerate();
        spaces
            .map(|(index, space)| {
                let tabs = window.tabs.iter().filter(|tab| tab.space == index);
                let titles = tabs.map(|tab| tab.title.as_deref().unwrap()).collect();
                let (name, machine) = (space.name.as_deref(), space.machine.as_deref());
                (name, machine, space.active_tab, titles)
            })
            .collect()
    }

    #[test]
    fn a_space_with_tabs_of_two_machines_becomes_a_space_for_each() {
        let mixed = space_tabs(Some("box"), true, 3, &["a", "b", "c", "d"]);
        let mut window = window_of(vec![
            on_hosts(space_tabs(None, false, 0, &["z"]), &[&["local"]]),
            on_hosts(mixed, &[&["box"], &["box"], &["local"], &["local"]]),
            on_hosts(space_tabs(Some("logs"), false, 0, &["e"]), &[&["other"]]),
        ]);
        place_on_machines(&mut window);
        assert_eq!(
            placed(&window),
            [
                (None, None, 0, vec!["z"]),
                (Some("box"), Some("box"), 0, vec!["a", "b"]),
                // Not "box": these tabs are on this computer.
                (None, None, 1, vec!["c", "d"]),
                (Some("logs"), Some("other"), 0, vec!["e"]),
            ]
        );
        assert_eq!(window.active_space, 2, "the tab on screen stays on screen");
        let again = window.clone();
        place_on_machines(&mut window);
        assert_eq!(window, again);
    }

    #[test]
    fn a_window_with_no_spaces_key_gets_spaces_of_its_machines() {
        let hosts: &[&[&str]] = &[&["local"], &["box"], &["box", "local"]];
        let tabs = space_tabs(None, true, 1, &["a", "b", "c"]);
        let mut window = window_of(vec![on_hosts(tabs, hosts)]);
        assert!(window.spaces.is_empty());
        place_on_machines(&mut window);
        // A tab with panes of two machines stays on this computer.
        let expected = [
            (None, None, 0, vec!["a", "c"]),
            (None, Some("box"), 0, vec!["b"]),
        ];
        assert_eq!(placed(&window), expected);
        assert_eq!(window.active_space, 1);
    }

    #[test]
    fn a_space_with_no_saved_tab_is_not_in_the_file() {
        // The space on screen had only tabs of tmux: the first space shows.
        let flat = flatten_spaces(vec![
            space_tabs(Some("one"), false, 1, &["a", "b"]),
            space_tabs(Some("tmux"), true, 0, &[]),
            space_tabs(Some("three"), false, 5, &["c"]),
        ]);
        assert_eq!(flat_titles(&flat), [(0, "a"), (0, "b"), (1, "c")]);
        let names: Vec<_> = flat.spaces.iter().map(|s| s.name.as_deref()).collect();
        assert_eq!(names, [Some("one"), Some("three")]);
        assert_eq!(
            flat.spaces[1].active_tab, 0,
            "the index is in the saved tabs"
        );
        assert_eq!((flat.active_space, flat.active_tab), (0, 1));

        let flat = flatten_spaces(vec![space_tabs(None, true, 0, &[])]);
        assert!(flat.tabs.is_empty() && flat.spaces.is_empty());
    }

    /// A checkpoint and a save at quit write the same spaces.
    #[cfg(unix)]
    #[test]
    fn a_checkpoint_writes_the_spaces_as_a_save_does() {
        let mut config = crate::Config::default();
        config.terminal.command = vec!["/bin/sh".into(), "-c".into(), "read x".into()];
        let (mut ws, _) = Workspace::new(config, Arc::new(|_| {}));
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        for _ in 0..2 {
            assert!(ws.perform(Action::NewTab, first).unwrap());
        }
        let third = ws.focused_pane(window).unwrap();
        ws.split_off_space(window, 1);
        ws.name_space(window, 1, "logs");
        assert!(ws.focus_pane(third));
        ws.window_mut(window).unwrap().sidebar = Some(false);
        assert!(ws.set_sidebar_width(window, 260));
        assert!(ws.set_sidebar_split(window, Some(350)));
        ws.window_mut(window).unwrap().agents_sort = Some(AgentsSort::Priority);

        let job = ws.build_checkpoint_job().unwrap();
        let checkpoint =
            resolve_checkpoint_job(job, &Mutex::new(HashMap::new()), &|| false).unwrap();
        let dir = std::env::temp_dir().join(format!("pytty-space-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        ws.save_session(&dir, false).unwrap();
        let saved = read_session(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        for session in [&checkpoint, &saved] {
            let window = &session.windows[0];
            let spaces: Vec<usize> = window.tabs.iter().map(|tab| tab.space).collect();
            assert_eq!(spaces, [0, 1, 1]);
            assert_eq!(window.active_tab, 2);
            assert_eq!(window.active_space, 1);
            assert_eq!(window.sidebar, Some(false));
            assert_eq!(window.sidebar_width, Some(260));
            assert_eq!(window.sidebar_split, Some(350));
            assert_eq!(window.agents_sort, Some(AgentsSort::Priority));
            assert_eq!(window.spaces.len(), 2);
            assert_eq!(window.spaces[0].name, None);
            assert_eq!(window.spaces[1].name.as_deref(), Some("logs"));
            assert_eq!(window.spaces[1].active_tab, 1);
        }
    }

    /// A checkpoint and a save at quit write the same focus for the pinned pane.
    #[cfg(unix)]
    #[test]
    fn a_checkpoint_writes_the_focus_of_a_pinned_pane() {
        let mut config = crate::Config::default();
        config.terminal.command = vec!["/bin/sh".into(), "-c".into(), "read x".into()];
        let (mut ws, _) = Workspace::new(config, Arc::new(|_| {}));
        let window = ws.open_window(None).unwrap();
        let first = ws.focused_pane(window).unwrap();
        assert!(ws.perform(Action::Split(Direction::Right), first).unwrap());
        let tab_pane = ws.focused_pane(window).unwrap();
        assert!(ws.set_pane_pinned(first, Some(true)).unwrap());
        let dir = std::env::temp_dir().join(format!(
            "pytty-pinned-focus-checkpoint-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);

        for (target, want) in [(first, true), (tab_pane, false)] {
            assert!(ws.focus_pane(target));
            let job = ws.build_checkpoint_job().unwrap();
            let checkpoint =
                resolve_checkpoint_job(job, &Mutex::new(HashMap::new()), &|| false).unwrap();
            ws.save_session(&dir, false).unwrap();
            let saved = read_session(&dir).unwrap();
            for session in [&checkpoint, &saved] {
                let pinned = session.windows[0].pinned.as_ref().unwrap();
                assert_eq!(pinned.focused, want);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_fallback_command_preserves_previous_command_and_override_env() {
        let prev = SavedCommand {
            command: vec!["agy".into(), "--resume".into(), "conv-1".into()],
            exe: Some(PathBuf::from("/usr/local/bin/agy")),
            env: BTreeMap::from([("AWS_PROFILE".into(), "dev".into())]),
            env_remove: vec!["OLD".into()],
            foreground: true,
            foreground_root: false,
            command_override: true,
            command_override_pid: Some(4242),
            ..SavedCommand::default()
        };

        // Transient query failure produced an empty command: previous command is kept verbatim.
        let mut empty = SavedCommand::default();
        merge_fallback_command(&mut empty, &prev);
        assert_eq!(empty, prev);

        // Active override with same pid but empty env inherits previous env and exe.
        let mut ov = SavedCommand {
            command: vec!["agy".into(), "--resume".into(), "conv-2".into()],
            command_override: true,
            command_override_pid: Some(4242),
            foreground: true,
            ..SavedCommand::default()
        };
        merge_fallback_command(&mut ov, &prev);
        assert_eq!(ov.command, vec!["agy", "--resume", "conv-2"]);
        assert_eq!(ov.env.get("AWS_PROFILE").map(String::as_str), Some("dev"));
        assert_eq!(ov.env_remove, vec!["OLD"]);
        assert_eq!(ov.exe.as_deref(), Some(Path::new("/usr/local/bin/agy")));

        // Override with a different pid does not borrow stale env from an earlier process.
        let mut other_pid = SavedCommand {
            command: vec!["agy".into(), "--resume".into(), "conv-3".into()],
            command_override: true,
            command_override_pid: Some(9999),
            foreground: true,
            ..SavedCommand::default()
        };
        merge_fallback_command(&mut other_pid, &prev);
        assert!(other_pid.env.is_empty());
        assert!(other_pid.env_remove.is_empty());
        assert!(other_pid.exe.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn restore_from_preserves_tyttyy_pane_id_and_adopts_orphan() {
        let Some(bin) = Workspace::find_tyttyy() else {
            eprintln!("skipping: tyttyy binary not present");
            return;
        };
        let state_dir =
            std::env::temp_dir().join(format!("pytty-restore-tyttyy-adopt-{}", std::process::id()));
        let session_dir = state_dir.join("session");
        let _ = std::fs::remove_dir_all(&state_dir);
        std::fs::create_dir_all(&session_dir).unwrap();
        let prev_env = std::env::var("TYTTYY_STATE_DIR").ok();
        unsafe {
            std::env::set_var("TYTTYY_STATE_DIR", &state_dir);
        }

        let mut cfg = crate::Config::default();
        cfg.restore.enabled = true;
        cfg.restore.processes = true;
        cfg.restore.commands = true;
        cfg.restore.contents = false;

        let (mut ws, _) = Workspace::new(cfg.clone(), Arc::new(|_| {}));
        ws.enable_local_tyttyy();
        let w1 = ws.open_window(None).unwrap();
        let p_saved = ws.focused_pane(w1).unwrap();
        let p_orphan = ws
            .split_pane(p_saved, Direction::Right, &SpawnOptions::default())
            .unwrap()
            .unwrap();
        let (host_s, sid_saved) = ws
            .session(p_saved)
            .unwrap()
            .tyttyy_running_identity()
            .unwrap();
        let (_, sid_orphan) = ws
            .session(p_orphan)
            .unwrap()
            .tyttyy_running_identity()
            .unwrap();
        assert_eq!(host_s, "local");

        // Detach the orphan directly via tyttyy and save only p_saved in session.toml.
        ws.session(p_orphan).unwrap().detach_tyttyy();
        ws.session(p_saved).unwrap().detach_tyttyy();
        let saved = SavedSession {
            version: VERSION,
            restart: false,
            hotkey: None,
            windows: vec![SavedWindow {
                active_tab: 0,
                font_size: cfg.font.size,
                state: WindowState::Normal,
                frame: None,
                screen: None,
                workspace: None,
                all_workspaces: false,
                minimized: false,
                active_space: 0,
                sidebar: None,
                sidebar_width: None,
                sidebar_split: None,
                agents_sort: None,
                away: None,
                pinned: None,
                spaces: Vec::new(),
                tabs: vec![SavedTab {
                    title: None,
                    favorite: false,
                    zoomed: false,
                    zoom_levels: 0,
                    space: 0,
                    nodes: vec![SavedNode::Pane {
                        focused: true,
                        pane: Box::new(SavedPane {
                            tyttyy_host: Some("local".into()),
                            tyttyy_session: Some(sid_saved.clone()),
                            ..SavedPane::default()
                        }),
                    }],
                }],
            }],
        };
        write_state(&session_dir, &saved).unwrap();
        drop(ws);

        let (mut ws2, _) = Workspace::new(cfg, Arc::new(|_| {}));
        ws2.enable_local_tyttyy();
        let opened = ws2.restore_from(Some(&session_dir)).unwrap();
        assert_eq!(opened.len(), 1);
        let snap = ws2.snapshot(opened[0]).unwrap();
        assert_eq!(
            snap.tabs.len(),
            2,
            "expected saved pane + adopted orphan tab"
        );
        let mut restored_ids: Vec<(String, PaneId)> = Vec::new();
        for tab in &snap.tabs {
            for node in &tab.nodes {
                if let crate::layout::LayoutNodeKind::Pane(pid) = node.kind {
                    let (_, sid) = ws2.session(pid).unwrap().tyttyy_running_identity().unwrap();
                    restored_ids.push((sid, pid));
                }
            }
        }
        assert!(
            restored_ids.contains(&(sid_saved.clone(), p_saved)),
            "saved tyttyy session did not preserve PaneId {p_saved:?}: {restored_ids:?}"
        );
        assert!(
            restored_ids.contains(&(sid_orphan.clone(), p_orphan)),
            "orphan tyttyy session was not adopted with PaneId {p_orphan:?}: {restored_ids:?}"
        );

        drop(ws2);
        if let Ok(conn) = pytty_pty::tyttyy::TyttyyConnection::connect(
            "local",
            vec![bin.to_string_lossy().into_owned(), "serve".into()],
        ) {
            for sid in [sid_saved, sid_orphan] {
                let _ = conn.kill(&sid, libc::SIGKILL);
                std::thread::sleep(Duration::from_millis(50));
                let _ = conn.forget(&sid);
            }
        }
        match prev_env {
            Some(v) => unsafe { std::env::set_var("TYTTYY_STATE_DIR", v) },
            None => unsafe { std::env::remove_var("TYTTYY_STATE_DIR") },
        }
        let _ = std::fs::remove_dir_all(&state_dir);
    }
}
