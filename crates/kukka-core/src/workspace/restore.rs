//! The workspace between launches: windows, tabs, splits and each pane's directory and
//! profile in `session.toml` in the state directory (apart from the config, so it is not
//! versioned with it), and optionally each terminal's screen and scrollback as an engine
//! snapshot next to it, and the program that told how to start it again (OSC 7577,
//! [`super::program_resume`]).

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use serde::{Deserialize, Serialize};

use super::{PaneStart, SpawnOptions, Window, WindowFrame, WindowState, Workspace, WorkspaceEvent};
use crate::action::{Action, Direction, Platform};
use crate::config::{RestoredFrame, ResumePrograms};
use crate::layout::{Axis, Node, PaneId, Pinned, SplitId, Tab, WindowId, WindowLayout};
use crate::resume::ResumeRecord;
use crate::session::Result;
use crate::window_placement::{WindowPlace, WindowPlaces, WindowScreen, is_normal};
use kukka_vt::GridSize;

const STATE_FILE: &str = "session.toml";
/// Bumped when the file changes incompatibly; other versions are not restored.
const VERSION: u32 = 1;
const SNAPSHOT_PREFIX: &str = "pane-";
const SNAPSHOT_SUFFIX: &str = ".snapshot";
/// Wait this long after the last workspace change before writing a live `session.toml`
/// checkpoint, so bursts of tab, split, or window updates coalesce into one atomic write.
const CHECKPOINT_DEBOUNCE: Duration = Duration::from_secs(2);
/// Flush a live checkpoint at least this often during continuous changes.
const CHECKPOINT_MAX_WAIT: Duration = Duration::from_secs(10);

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct CheckpointShared {
    pending: Option<(PathBuf, SavedSession)>,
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

    #[cfg(test)]
    pub(super) fn set_debounce(&mut self, debounce: Duration, max_wait: Duration) {
        self.debounce = debounce;
        self.max_wait = max_wait;
    }

    #[cfg(test)]
    pub(super) fn writes(&self) -> u64 {
        self.shared.0.lock().writes
    }

    pub(super) fn schedule(&self, saved: SavedSession) {
        let Some(dir) = self.dir.clone() else {
            return;
        };
        let (lock, cvar) = &*self.shared;
        {
            let mut state = lock.lock();
            if state.stopped {
                return;
            }
            let now = Instant::now();
            let first = *state.first_dirty.get_or_insert(now);
            let deadline = (now + self.debounce).min(first + self.max_wait);
            let had_pending = state.deadline.is_some();
            state.pending = Some((dir, saved));
            state.deadline = Some(deadline);
            if !had_pending {
                cvar.notify_all();
            }
        }
        let mut worker = self.worker.lock();
        if worker.as_ref().is_some_and(JoinHandle::is_finished) {
            *worker = None;
        }
        if worker.is_none() {
            let shared = self.shared.clone();
            match std::thread::Builder::new()
                .name("session-checkpoint".into())
                .spawn(move || checkpoint_worker(shared))
            {
                Ok(handle) => *worker = Some(handle),
                Err(err) => log::warn!("session checkpoint thread did not start: {err}"),
            }
        }
    }

    /// Discard any pending checkpoint that has not been written yet.
    pub(super) fn cancel_pending(&self) {
        let (lock, _) = &*self.shared;
        let mut state = lock.lock();
        state.generation = state.generation.wrapping_add(1);
        state.pending = None;
        state.deadline = None;
        state.first_dirty = None;
    }

    /// Discard any pending checkpoint and wait for any in-flight write to finish without
    /// permanently stopping the worker (used by `save_to` and config disable).
    pub(super) fn cancel_and_wait(&self) {
        let (lock, cvar) = &*self.shared;
        let mut state = lock.lock();
        state.generation = state.generation.wrapping_add(1);
        state.pending = None;
        state.deadline = None;
        state.first_dirty = None;
        state.last_written = None;
        while state.writing {
            cvar.wait(&mut state);
        }
    }

    /// Stop the worker thread permanently and wait for it to exit (called on `Drop`).
    pub(super) fn stop_and_wait(&self) {
        let (lock, cvar) = &*self.shared;
        {
            let mut state = lock.lock();
            state.stopped = true;
            state.generation = state.generation.wrapping_add(1);
            state.pending = None;
            state.deadline = None;
            state.first_dirty = None;
            cvar.notify_all();
        }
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

fn checkpoint_worker(shared: Arc<(Mutex<CheckpointShared>, Condvar)>) {
    let (lock, cvar) = &*shared;
    loop {
        let (dir, saved, last_written, generation) = {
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
                let Some((dir, saved)) = state.pending.take() else {
                    continue;
                };
                state.writing = true;
                break (dir, saved, state.last_written.clone(), state.generation);
            }
        };
        let _guard = WritingGuard { lock, cvar };
        let Ok(text) = toml::to_string(&saved) else {
            continue;
        };
        if last_written.as_deref() == Some(text.as_str()) {
            continue;
        }
        {
            let state = lock.lock();
            if state.stopped || state.generation != generation {
                continue;
            }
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

/// Pre-collected per-pane data produced in parallel before writing `session.toml`.
#[derive(Default)]
struct PreparedPane {
    skipped: bool,
    cwd: Option<PathBuf>,
    process: Option<String>,
    snapshot: Option<Vec<u8>>,
    /// Program resume ([`Workspace::saved_program`]), taken before the detach.
    launch: Vec<String>,
    resume: Option<Box<ResumeRecord>>,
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
    #[serde(default)]
    pub windows: Vec<SavedWindow>,
}

/// A saved window. `state`, `frame` and `screen` are its home place: an older kukka, which
/// does not know `screen` and `away`, reads the state and the frame of the home place.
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
    /// The temporary place: where the window was while its home screen was not connected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub away: Option<WindowPlace>,
    /// The pane shown in every tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<SavedPinned>,
    pub tabs: Vec<SavedTab>,
}

/// A window's pinned pane (`pin_pane`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedPinned {
    /// The window edge it is docked at: `left`, `right`, `up` or `down`.
    pub edge: String,
    /// Its share of the window towards that edge.
    pub share: f32,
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
    /// The daemon session the pane's program was left running in (`[restore] processes`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<String>,
    /// Per-pane font zoom in points (`None` when at the default size).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f32>,
    /// The command the pane started with: a program of the pane that reports after the
    /// next launch starts again through it (`restore.programs`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub launch: Vec<String>,
    /// The program that told how to start it again (OSC 7577). Removed from the file at
    /// launch, before anything starts: a program that came back once and made kukka
    /// crash does not come back again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Box<ResumeRecord>>,
}

/// What a save takes along.
#[derive(Clone, Copy, Default)]
struct Saving {
    /// Each terminal's screen and scrollback, in snapshot files.
    contents: bool,
    /// The programs: left running in the daemon, for the next launch to attach to.
    processes: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedTab {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default)]
    pub zoomed: bool,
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
        pane: SavedPane,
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

/// Where the workspace is saved by default: `$XDG_STATE_HOME/kukka` (default
/// `~/.local/state/kukka`) on macOS and Linux, `%LOCALAPPDATA%\kukka` on Windows.
pub fn default_state_dir() -> Option<PathBuf> {
    crate::Config::state_dir()
}

impl Workspace {
    /// Tell the workspace which window is the hotkey (quick terminal) window. It is not
    /// saved with the session: the hotkey opens a new one.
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
        kukka_pty::spawn_detached_with_env(&self.config.startup.run, &self.session_env)
    }

    /// On quit: save the session to the state directory for
    /// [`Workspace::restore_on_launch`], with each terminal's contents when
    /// `[restore] contents`. With `[restore] enabled` off, a saved session is removed
    /// instead, so an old one cannot come back when it is turned on again.
    ///
    /// With `[restore] processes` (and a daemon, [`Workspace::enable_process_daemon`]) the
    /// saved panes' programs are left running for the next launch to attach to; their
    /// sessions here are over. Every other program in the daemon is hung up, and so are
    /// all of them after [`crate::Action::QuitAndEndPrograms`]. Call it once, on the way
    /// out.
    pub fn save_on_quit(&self) -> io::Result<()> {
        self.save_to(default_state_dir().as_deref())
    }

    pub(crate) fn restore_from(&mut self, dir: Option<&Path>) -> Result<Vec<WindowId>> {
        self.find_detached_sessions();
        let incompatible = dir.is_some_and(has_incompatible_session_version);
        let mut opened = match dir {
            Some(dir) if self.config().restore.enabled => self.restore_session(dir)?,
            _ => Vec::new(),
        };
        self.adopt_detached_sessions(&mut opened);
        // Enable live checkpointing only after restore finishes (never mid-restore and
        // never clobbering a session file written by an incompatible newer version).
        if let Some(dir) = dir
            && !incompatible
        {
            self.checkpoint.set_dir(dir.to_path_buf());
            self.checkpoint_dirty = false;
            self.schedule_checkpoint();
        }
        Ok(opened)
    }

    /// Schedule a debounced, non-blocking write of the current workspace layout, manual tab
    /// titles, cached CWDs, and live daemon session ids to `session.toml`. Never detaches
    /// sessions, never queries PTYs or the host agent, and never overwrites `session.toml`
    /// with an empty window list.
    pub(super) fn schedule_checkpoint(&self) {
        if !self.checkpoint.has_dir() || !self.config.restore.enabled {
            return;
        }
        match self.build_checkpoint() {
            Some(saved) => self.checkpoint.schedule(saved),
            None => self.checkpoint.cancel_pending(),
        }
    }

    fn build_checkpoint(&self) -> Option<SavedSession> {
        let saved_windows: Vec<&Window> = self
            .windows
            .iter()
            .filter(|window| self.is_saved(window))
            .collect();
        if saved_windows.is_empty() {
            return None;
        }
        let panes: Vec<PaneId> = saved_windows
            .iter()
            .flat_map(|window| self.collect_window_panes(window))
            .collect();
        let mut prepared = self.prepare_checkpoint_panes(&panes);
        let mut snapshots = Vec::new();
        let windows: Vec<SavedWindow> = saved_windows
            .into_iter()
            .filter_map(|window| self.save_window(window, &mut prepared, &mut snapshots))
            .collect();
        if windows.is_empty() {
            return None;
        }
        Some(SavedSession {
            version: VERSION,
            windows,
        })
    }

    fn prepare_checkpoint_panes(&self, panes: &[PaneId]) -> HashMap<PaneId, PreparedPane> {
        let keep_processes = self.quit_keeps_programs();
        let keep_launch = self.config.restore.programs != ResumePrograms::Off;
        panes
            .iter()
            .map(|&pane| {
                let prepared = match self.panes.get(&pane) {
                    Some(state) => PreparedPane {
                        skipped: false,
                        cwd: state
                            .cwd
                            .clone()
                            .or_else(|| self.waiting_cwd(pane).map(Path::to_path_buf)),
                        process: keep_processes
                            .then(|| state.session.daemon_session().map(|id| id.to_string()))
                            .flatten(),
                        snapshot: None,
                        launch: if keep_launch {
                            state.launch.clone()
                        } else {
                            Vec::new()
                        },
                        resume: None,
                    },
                    None => PreparedPane::default(),
                };
                (pane, prepared)
            })
            .collect()
    }

    pub(crate) fn save_to(&self, dir: Option<&Path>) -> io::Result<()> {
        self.checkpoint.cancel_and_wait();
        let saved = dir.map_or(Ok(()), |dir| self.save_or_forget(dir));
        self.end_attached_sessions();
        saved
    }

    fn save_or_forget(&self, dir: &Path) -> io::Result<()> {
        let restore = &self.config().restore;
        if restore.enabled {
            let saving = Saving {
                contents: restore.contents,
                processes: self.quit_keeps_programs(),
            };
            return self.save(dir, saving);
        }
        match std::fs::remove_file(dir.join(STATE_FILE)) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
            _ => {}
        }
        remove_snapshots(dir, |_| false)
    }

    /// Save every window to `dir` for [`Workspace::restore_session`] at the next launch
    /// (typically on quit): tabs, splits, each pane's directory and profile, and with
    /// `contents` each terminal's screen and scrollback. With no window open, the last
    /// window that the user closed is saved (see [`Workspace::close_window`]).
    pub fn save_session(&self, dir: &Path, contents: bool) -> io::Result<()> {
        let saving = Saving {
            contents,
            ..Saving::default()
        };
        self.save(dir, saving)
    }

    fn save(&self, dir: &Path, saving: Saving) -> io::Result<()> {
        // Private: the snapshots hold scrollback, which can contain secrets.
        crate::config::create_private_dir(dir)?;
        let saved_windows: Vec<&Window> = self
            .windows
            .iter()
            .filter(|window| self.is_saved(window))
            .collect();
        let panes: Vec<PaneId> = saved_windows
            .iter()
            .flat_map(|window| self.collect_window_panes(window))
            .collect();
        let mut prepared = self.prepare_panes(&panes, saving);
        let mut snapshots = Vec::new();
        let mut windows: Vec<SavedWindow> = saved_windows
            .into_iter()
            .filter_map(|window| self.save_window(window, &mut prepared, &mut snapshots))
            .collect();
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
            windows,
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
                .is_some_and(|process| skip.iter().any(|name| program_matches(name, &process.name)))
    }

    /// Whether `window` is saved with the session: not the hotkey window, and with a tab
    /// of its own (tmux's tabs are its own to bring back: attach again) or a pinned pane.
    pub(super) fn is_saved(&self, window: &Window) -> bool {
        Some(window.id) != self.hotkey_window
            && (window.layout.pinned().is_some()
                || window
                    .layout
                    .tabs()
                    .iter()
                    .any(|tab| !self.is_tmux_tab(tab.id())))
    }

    /// Before the user closes `window` ([`Workspace::close_window`]): when it is the last
    /// saved window, keep it for [`Workspace::save_session`]. Linux and Windows end the
    /// app with its last window, so this window is what the user had when kukka ended.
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
                    && self.quit_keeps_programs()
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
        for tab in window.layout.manual_tabs() {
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
        let Some(session) = self.panes.get(&pane).map(|p| &p.session) else {
            return PreparedPane::default();
        };
        // Before the program is let go: its directory is asked of the terminal, and the
        // owners of program resume records whether they run.
        let cwd = session
            .working_directory()
            .or_else(|| self.panes.get(&pane).and_then(|p| p.cwd.clone()))
            .or_else(|| self.waiting_cwd(pane).map(Path::to_path_buf));
        let (launch, resume) = self.saved_program(pane);
        let (process, snapshot) = if saving.processes {
            let (id, snap) = session.detach_with_snapshot(saving.contents);
            (id.map(|id| id.to_string()), snap)
        } else {
            let snap = saving.contents.then(|| session.snapshot()).flatten();
            (None, snap)
        };
        PreparedPane {
            skipped: false,
            cwd,
            process,
            snapshot,
            launch,
            resume,
        }
    }

    fn save_window(
        &self,
        window: &Window,
        prepared: &mut HashMap<PaneId, PreparedPane>,
        snapshots: &mut Vec<(String, Vec<u8>)>,
    ) -> Option<SavedWindow> {
        let active = window.layout.tabs().get(window.layout.active_index())?.id();
        let mut tabs = Vec::new();
        let mut active_tab = 0;
        for tab in window.layout.manual_tabs() {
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
            tabs.push(SavedTab {
                title: tab.title.clone(),
                zoomed: tab.is_zoomed() && root.contains(tab.focused()),
                nodes,
            });
        }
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
                    zoomed: false,
                    nodes,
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
            away: places.away.clone(),
            pinned,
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
            pane: self.save_pane_state(pane, prepared, snapshots),
        }
    }

    /// A pane's directory and profile, with its pre-collected snapshot, detached daemon
    /// session id and program resume record from [`Workspace::prepare_panes`].
    fn save_pane_state(
        &self,
        pane: PaneId,
        prepared: &mut HashMap<PaneId, PreparedPane>,
        snapshots: &mut Vec<(String, Vec<u8>)>,
    ) -> SavedPane {
        let state = self.panes.get(&pane);
        let ready = prepared.remove(&pane).unwrap_or_default();
        let contents = ready.snapshot.map(|bytes| {
            let name = format!("{SNAPSHOT_PREFIX}{}{SNAPSHOT_SUFFIX}", snapshots.len());
            snapshots.push((name.clone(), bytes));
            name
        });
        SavedPane {
            cwd: ready.cwd,
            profile: state.and_then(|p| p.profile.clone()),
            contents,
            process: ready.process,
            font_size: state.and_then(|p| p.font_size),
            launch: ready.launch,
            resume: ready.resume,
        }
    }

    /// Bring a saved pane back: attached to its program when that was left running in the
    /// daemon and still is, else its profile's shell in its directory, below its contents,
    /// or the program that told how to start it again ([`super::program_resume`]).
    fn restore_pane(
        &mut self,
        window: WindowId,
        size: GridSize,
        dir: &Path,
        saved: SavedPane,
    ) -> Result<PaneId> {
        let spawn = SpawnOptions {
            cwd: saved.cwd.filter(|cwd| cwd.is_dir()),
            command: None,
            profile: saved.profile,
        };
        let font_size = saved
            .font_size
            .map(|s| s.clamp(super::FONT_SIZE_RANGE.0, super::FONT_SIZE_RANGE.1));
        let session = saved.process.and_then(|id| id.parse().ok());
        let waiting = session.and_then(|id| Some((id, self.claim_detached(id)?)));
        let pane = if let Some((id, known_as)) = waiting {
            let start = PaneStart::Attach(id, known_as);
            match self.spawn_pane_with(window, size, None, &spawn, start) {
                Ok(pane) => Some(pane),
                Err(err) => {
                    log::warn!("session {id} could not be shown again: {err}");
                    None
                }
            }
        } else {
            if let Some(id) = session {
                log::info!("session {id} is gone: its pane starts a new shell");
            }
            None
        };
        let pane = match (pane, saved.resume) {
            (Some(pane), resume) => {
                // The program runs on: its record too, while its owner runs. The command
                // it started with is the saved one, whatever the config says now; a file
                // without one (an older kukka) keeps what the config says.
                if let Some(state) = self.panes.get_mut(&pane) {
                    if !saved.launch.is_empty() {
                        state.launch = saved.launch;
                    }
                    if let Some(record) = resume {
                        state.session.adopt_resume_record(*record);
                    }
                }
                pane
            }
            (None, resume) => {
                let snapshot = saved
                    .contents
                    .filter(|name| is_snapshot_name(name))
                    .and_then(|name| std::fs::read(dir.join(name)).ok());
                match resume {
                    Some(record) => self.restore_program(
                        window,
                        size,
                        &spawn,
                        snapshot.as_deref(),
                        *record,
                        saved.launch,
                    )?,
                    None => {
                        let start = PaneStart::below(snapshot.as_deref());
                        self.spawn_pane_with(window, size, None, &spawn, start)?
                    }
                }
            }
        };
        if let Some(state) = self.panes.get_mut(&pane) {
            state.font_size = font_size;
        }
        Ok(pane)
    }

    /// Open the windows saved in `dir` and return them; none when nothing was saved or the
    /// file cannot be read or is from an incompatible version. Each pane starts its
    /// profile's shell in its saved directory, below its saved contents. Emits
    /// `WindowOpened` and `LayoutChanged` for each window.
    pub fn restore_session(&mut self, dir: &Path) -> Result<Vec<WindowId>> {
        let saved = std::fs::read_to_string(dir.join(STATE_FILE))
            .ok()
            .and_then(|text| toml::from_str::<SavedSession>(&text).ok());
        let Some(mut saved) = saved else {
            return Ok(Vec::new());
        };
        if saved.version != VERSION {
            return Ok(Vec::new());
        }
        forget_programs(dir, &mut saved);
        let size = GridSize::new(self.config.window.columns, self.config.window.rows);
        let mut opened = Vec::new();
        for window in saved.windows {
            let id = WindowId::new();
            let mut tabs = Vec::new();
            for saved_tab in window.tabs {
                let mut nodes = saved_tab.nodes.into_iter();
                let mut focused = None;
                let Some(root) = self.restore_tree(&mut nodes, id, size, dir, &mut focused)? else {
                    continue;
                };
                let mut tab = Tab::from_root(root, focused, saved_tab.zoomed);
                tab.title = saved_tab.title;
                tabs.push(tab);
            }
            let Some(mut layout) = WindowLayout::from_tabs(tabs, window.active_tab) else {
                continue;
            };
            if let Some(saved) = window.pinned
                && let Some(edge) = Direction::from_name(&saved.edge)
            {
                let mut nodes = saved.nodes;
                if nodes.is_empty() {
                    nodes.push(SavedNode::Pane {
                        focused: true,
                        pane: saved.pane,
                    });
                }
                let mut focused = None;
                if let Some(root) =
                    self.restore_tree(&mut nodes.into_iter(), id, size, dir, &mut focused)?
                {
                    let selected = focused.unwrap_or_else(|| root.first_pane());
                    layout.set_pinned(Pinned {
                        root,
                        ..Pinned::new(selected, edge, saved.share)
                    });
                }
            }
            // `default`: a new window that keeps its state.
            let last = self.config.restore.window_frame == RestoredFrame::Last;
            let home = WindowPlace {
                state: window.state,
                frame: window.frame.filter(|_| last),
                screen: window.screen.filter(|_| last),
            };
            self.windows.push(Window {
                places: WindowPlaces::new(home, window.away.filter(|_| last)),
                ..Window::new(id, layout, window.font_size)
            });
            self.sync_broadcast(id);
            self.push(WorkspaceEvent::WindowOpened(id));
            self.push(WorkspaceEvent::LayoutChanged(id));
            opened.push(id);
        }
        Ok(opened)
    }

    /// The next subtree from `nodes`; `None` when the list ends early (a damaged file).
    fn restore_tree(
        &mut self,
        nodes: &mut impl Iterator<Item = SavedNode>,
        window: WindowId,
        size: GridSize,
        dir: &Path,
        focused: &mut Option<PaneId>,
    ) -> Result<Option<Node>> {
        Ok(match nodes.next() {
            None => None,
            Some(SavedNode::Pane {
                focused: is_focused,
                pane,
            }) => {
                let pane = self.restore_pane(window, size, dir, pane)?;
                if is_focused {
                    *focused = Some(pane);
                }
                Some(Node::Pane(pane))
            }
            Some(SavedNode::Split { horizontal, ratio }) => {
                let Some(first) = self.restore_tree(nodes, window, size, dir, focused)? else {
                    return Ok(None);
                };
                let Some(second) = self.restore_tree(nodes, window, size, dir, focused)? else {
                    return Ok(Some(first));
                };
                Some(Node::Split {
                    id: SplitId::new(),
                    axis: if horizontal {
                        Axis::Horizontal
                    } else {
                        Axis::Vertical
                    },
                    ratio: ratio.clamp(0.05, 0.95),
                    first: Box::new(first),
                    second: Box::new(second),
                })
            }
        })
    }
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
            SavedNode::Pane { pane, .. } => Some(pane),
            SavedNode::Split { .. } => None,
        });
    nodes.chain(pinned_pane)
}

/// Remove the program resume records from the state file in `dir` before any of them
/// starts: one that makes kukka crash does not start again at the next launch. The
/// panes save them again at quit. When the file cannot be written, none of them starts
/// at this launch either: they are removed from `saved` too.
fn forget_programs(dir: &Path, saved: &mut SavedSession) {
    let mut forgotten = saved.clone();
    let mut changed = false;
    for window in &mut forgotten.windows {
        for pane in saved_panes(window) {
            changed |= pane.resume.take().is_some();
        }
    }
    if changed && let Err(err) = write_state(dir, &forgotten) {
        log::warn!("no program starts again: the state file cannot be written ({err})");
        *saved = forgotten;
    }
}

/// Match the foreground executable name reported by the PTY.
fn program_matches(configured: &str, foreground: &str) -> bool {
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
        config.startup.run = vec!["kukka-no-such-startup-program".into()];
        let (mut ws, _) = Workspace::new(config, std::sync::Arc::new(|_| {}));
        assert!(ws.finish_startup().is_err());
        assert!(ws.finish_startup().is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn startup_passes_the_workspace_environment_and_literal_arguments() {
        let path = std::env::temp_dir().join(format!("kukka-startup-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut config = crate::Config::default();
        config.startup.run = [
            "/bin/sh",
            "-c",
            r#"printf '%s' "$1" > "$KUKKA_TEST_OUTPUT""#,
            "sh",
            "a b $HOME",
        ]
        .map(String::from)
        .to_vec();
        let (mut ws, _) = Workspace::new(config, std::sync::Arc::new(|_| {}));
        ws.set_session_env("KUKKA_TEST_OUTPUT", path.to_str().unwrap());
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

    #[test]
    fn the_file_is_readable_toml() {
        let saved = SavedSession {
            version: VERSION,
            windows: vec![SavedWindow {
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
                away: Some(WindowPlace {
                    state: WindowState::Fullscreen,
                    frame: None,
                    screen: Some(WindowScreen {
                        connector: "eDP-1".into(),
                        ..WindowScreen::default()
                    }),
                }),
                pinned: Some(SavedPinned {
                    edge: "down".into(),
                    share: 0.25,
                    nodes: Vec::new(),
                    pane: SavedPane {
                        cwd: Some("/var".into()),
                        ..SavedPane::default()
                    },
                }),
                tabs: vec![SavedTab {
                    title: None,
                    zoomed: false,
                    nodes: vec![
                        SavedNode::Split {
                            horizontal: true,
                            ratio: 0.5,
                        },
                        SavedNode::Pane {
                            focused: true,
                            pane: SavedPane {
                                cwd: Some("/tmp".into()),
                                contents: Some("pane-0.snapshot".into()),
                                process: Some("00c0ffee00c0ffee".into()),
                                ..SavedPane::default()
                            },
                        },
                        SavedNode::Pane {
                            focused: false,
                            pane: SavedPane {
                                profile: Some("work".into()),
                                ..SavedPane::default()
                            },
                        },
                    ],
                }],
            }],
        };
        let text = toml::to_string(&saved).unwrap();
        assert!(text.contains("kind = \"split\""), "{text}");
        // A pane's fields stay where they always were: beside its kind.
        assert!(text.contains("cwd = \"/tmp\""), "{text}");
        assert!(text.contains("process = \"00c0ffee00c0ffee\""), "{text}");
        assert_eq!(toml::from_str::<SavedSession>(&text).unwrap(), saved);
    }

    #[test]
    fn only_its_own_snapshot_files_are_read() {
        assert!(is_snapshot_name("pane-3.snapshot"));
        assert!(!is_snapshot_name("pane-../../secret.snapshot"));
        assert!(!is_snapshot_name("/etc/pane-1.snapshot"));
        assert!(!is_snapshot_name("notes.txt"));
    }

    #[cfg(unix)]
    #[test]
    fn live_checkpoint_writes_tabs_splits_and_manual_titles_without_quit() {
        let dir = std::env::temp_dir().join(format!(
            "kukka-checkpoint-test-{}-{}",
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

        drop(ws);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
