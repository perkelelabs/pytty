//! Programs that outlive the app (`[restore] processes`, macOS and Linux).
//!
//! Prefers the standalone `tyttyy` backend ([`pytty_pty::tyttyy::TyttyyConnection`]) when it
//! is installed locally (or on the host from inside Flatpak). When `tyttyy` is not available,
//! falls back seamlessly to the bundled `pytty-ptyd` daemon ([`pytty_pty::Daemon`]). Both
//! backends can coexist during transitions: existing `pytty-ptyd` sessions remain attached
//! and alive even when new local tabs launch in `tyttyy`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pytty_pty::{Daemon, SessionId, Upgrade};
use pytty_vt::GridSize;
#[cfg(unix)]
use pytty_vt::Vt;

#[cfg(unix)]
use super::Notify;
use super::{MachineLink, PaneStart, SpawnOptions, Window, Workspace, WorkspaceEvent};
use crate::layout::{PaneId, WindowId, WindowLayout};
#[cfg(unix)]
use crate::session::Session;

/// Target backend for [`Workspace::migrate_sessions`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionBackend {
    Tyttyy,
    Ptyd,
}

/// Summary returned by [`Workspace::migrate_sessions`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MigrationReport {
    pub migrated: usize,
    pub skipped_already: usize,
    pub skipped_remote: usize,
    pub failed: Vec<String>,
}

/// The fallback daemon's file name, next to the app's own executable or in the app bundle.
const PROGRAM: &str = if cfg!(windows) {
    "pytty-ptyd.exe"
} else {
    "pytty-ptyd"
};
/// A daemon that could not be reached is not tried again for every new pane.
const RETRY_AFTER: Duration = Duration::from_secs(30);

/// How long a new tab waits for its machine. The connection starts with the app, so only a
/// tab right after the start, or without a network, waits at all.
const MACHINE_WAIT: Duration = Duration::from_secs(3);

/// The workspace's links to `tyttyy` (primary) and `pytty-ptyd` (fallback).
#[derive(Default)]
pub(super) struct Processes {
    /// The fallback `pytty-ptyd` executable and state directory; `None` until the frontend
    /// calls [`Workspace::enable_process_daemon`].
    daemon: Option<(PathBuf, PathBuf)>,
    connection: Option<Daemon>,
    daemon_retry_after: Option<Instant>,
    /// Local panes run through `tyttyy` when `[restore] processes` is enabled.
    pub(super) local_tyttyy: bool,
    /// Path to the local `tyttyy` binary, when known (for update watching).
    pub(super) local_tyttyy_program: Option<PathBuf>,
    #[cfg(unix)]
    tyttyy_retry_after: Option<Instant>,
    /// The quit to come ends the programs ([`Workspace::end_programs_on_quit`]).
    pub(super) end_on_quit: bool,
    /// While restoring: legacy `pytty-ptyd` sessions waiting to be shown again.
    pub(super) detached: Vec<(SessionId, PaneId)>,
    /// While restoring: local `tyttyy` sessions tagged with `pytty_pane` waiting to be shown again.
    #[cfg(unix)]
    pub(super) detached_tyttyy: Vec<(String, PaneId)>,
    /// Sessions that started elsewhere and wait for a tab ([`Workspace::show_new_sessions`]).
    pub(super) new_sessions: Vec<(String, String)>,
    /// `[restore] show_new_sessions` started the connections to the machines.
    pub(super) follows_machines: bool,
    /// Active `tyttyy serve` connections keyed by host name (`"local"` or `[[hosts]]` name).
    pub(super) tyttyy_hosts: BTreeMap<String, Arc<pytty_pty::tyttyy::TyttyyConnection>>,
    /// After a machine did not answer: until then a new tab for one that is not connected
    /// does not wait.
    machine_retry_after: Option<Instant>,
}

/// What the terminal of a new `tyttyy` session starts with: the modes, title and directory
/// that the program set in `pytty-ptyd`, because it does not set them again, and then its
/// output that no app has read. The screen is not in it ([`Session::ask_repaint`]).
#[cfg(unix)]
fn adopt_seed(handed: &pytty_pty::HandedOff) -> Vec<u8> {
    let snapshot = handed.snapshot.as_deref();
    let mut seed = match snapshot.and_then(|snapshot| Vt::resume(snapshot).ok()) {
        Some(vt) => {
            let mut seed = vt.modes().to_sequences();
            for (osc, text) in [(2, vt.title()), (7, vt.pwd())] {
                if !text.is_empty() {
                    seed.extend_from_slice(format!("\x1b]{osc};{text}\x1b\\").as_bytes());
                }
            }
            seed
        }
        None => handed.modes.clone().unwrap_or_default(),
    };
    seed.extend_from_slice(&handed.output);
    seed
}

impl Processes {
    /// Executable watched for update detection (local `tyttyy` if present, else `pytty-ptyd`).
    pub(super) fn program(&self) -> Option<&Path> {
        self.local_tyttyy_program
            .as_deref()
            .or_else(|| self.daemon.as_ref().map(|(program, _)| program.as_path()))
    }
}

impl Workspace {
    /// Where the fallback `pytty-ptyd` daemon is installed for the running app.
    pub fn find_process_daemon() -> Option<PathBuf> {
        if let Some(path) = std::env::var_os("PYTTY_PTYD") {
            return Some(PathBuf::from(path)).filter(|path| path.is_file());
        }
        // The Flatpak has one binary that runs on the host: the host agent, which is the
        // fallback daemon too. `pytty-pty` starts it there.
        let agent = Path::new("/app/libexec/pytty-host-agent");
        if Path::new("/.flatpak-info").exists() {
            return agent.is_file().then(|| agent.to_owned());
        }
        let exe = std::env::current_exe().ok()?;
        let dir = exe.parent()?;
        ["", "../Helpers", "../libexec"]
            .into_iter()
            .map(|place| dir.join(place).join(PROGRAM))
            .find(|path| path.is_file())
    }

    /// Locate the standalone `tyttyy` binary: `PYTTY_TYTTYY`, next to the executable,
    /// `../Helpers`, `../libexec`, `~/.local/bin/tyttyy`, or on `PATH`. Inside a Flatpak
    /// sandbox, returns the host path from `PYTTY_TYTTYY` or `<app-path>/libexec/tyttyy`
    /// from `/.flatpak-info`, or `None` so callers fall back to host `PATH`.
    pub fn find_tyttyy() -> Option<PathBuf> {
        if pytty_pty::in_flatpak_sandbox() {
            if let Some(path) = std::env::var_os("PYTTY_TYTTYY").filter(|p| !p.is_empty()) {
                return Some(PathBuf::from(path));
            }
            return pytty_pty::flatpak_bundled_tyttyy();
        }
        if let Some(path) = std::env::var_os("PYTTY_TYTTYY") {
            let p = PathBuf::from(path);
            if p.is_file() {
                return Some(p);
            }
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
            && let Some(found) = ["", "../Helpers", "../libexec"]
                .into_iter()
                .map(|place| dir.join(place).join("tyttyy"))
                .find(|path| path.is_file())
        {
            return Some(found);
        }
        if let Some(home) = std::env::var_os("HOME") {
            let local_bin = PathBuf::from(home).join(".local/bin/tyttyy");
            if local_bin.is_file() {
                return Some(local_bin);
            }
        }
        if let Some(path_var) = std::env::var_os("PATH") {
            for entry in std::env::split_paths(&path_var) {
                let candidate = entry.join("tyttyy");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }

    /// The connection to the remote `host`, which can still be on its way: this function
    /// does not wait.
    pub(super) fn remote_connection(
        &mut self,
        host: &str,
    ) -> crate::Result<Arc<pytty_pty::tyttyy::TyttyyConnection>> {
        // Also when it is down now: it reconnects.
        if let Some(conn) = self.processes.tyttyy_hosts.get(host) {
            conn.reconnect_soon();
            return Ok(conn.clone());
        }
        let cfg = self.config.hosts.iter().find(|h| h.name == host);
        let local_bin = Self::find_tyttyy();
        let sandbox = pytty_pty::in_flatpak_sandbox();
        let member = match cfg {
            Some(_) => None,
            None => self.member_transport(host),
        };
        let transport = member
            .unwrap_or_else(|| tyttyy_transport_command(host, cfg, local_bin.as_deref(), sandbox));
        let conn = pytty_pty::tyttyy::TyttyyConnection::connect_later(host, transport)
            .map_err(crate::Error::Spawn)?;
        // The state of the cluster decides when a pane goes.
        conn.keep_ended(self.shares_sessions());
        let (notifier, pending) = (self.notifier.clone(), self.notify_pending.clone());
        conn.on_link_change(move || super::space_name::wake(&notifier, &pending));
        self.processes
            .tyttyy_hosts
            .insert(host.to_owned(), conn.clone());
        Ok(conn)
    }

    /// The connections to the other machines, by the name of the machine, also those that are
    /// down now. For the frontends that reach files and ports there.
    pub fn machine_connections(
        &self,
    ) -> impl Iterator<Item = (&str, &Arc<pytty_pty::tyttyy::TyttyyConnection>)> {
        let hosts = self.processes.tyttyy_hosts.iter();
        hosts
            .map(|(name, conn)| (name.as_str(), conn))
            .filter(|(name, _)| *name != "local")
    }

    /// Start the connections to the machines of the config, and keep them: the machines list
    /// shows which ones answer, and a new tab must not wait for ssh.
    pub(super) fn connect_machines(&mut self) {
        if self.shows_machines || self.shows_new_sessions() {
            let hosts = self.config.hosts.iter().map(|host| host.name.clone());
            let hosts = hosts.chain(self.member_machines());
            for host in hosts.filter(|host| host != "local").collect::<Vec<_>>() {
                match self.remote_connection(&host) {
                    Ok(conn) => conn.keep_always(),
                    Err(err) => log::warn!("{host}: {err}"),
                }
            }
        }
    }

    /// The connection to `machine` (`None`: this computer).
    pub(super) fn machine_link(&self, machine: Option<&str>) -> MachineLink {
        let Some(machine) = machine else {
            return MachineLink::Here;
        };
        if let Some(conn) = self.processes.tyttyy_hosts.get(machine) {
            return if conn.is_connected() {
                MachineLink::Connected
            } else if conn.refused() {
                MachineLink::Refused
            } else if conn.failed() {
                MachineLink::Offline
            } else {
                MachineLink::Connecting
            };
        }
        MachineLink::Offline
    }

    /// Why the last connection attempt to `machine` failed, while disconnected.
    pub(super) fn machine_error(&self, machine: Option<&str>) -> Option<String> {
        let machine = machine?;
        self.processes
            .tyttyy_hosts
            .get(machine)
            .and_then(|conn| conn.last_error())
    }

    /// The config changed: a host with another transport needs a new connection for its next
    /// panes. The panes that it has keep the old one.
    pub(super) fn hosts_changed(&mut self, old: &crate::Config) {
        if old.hosts == self.config.hosts {
            return;
        }
        let of = |config: &crate::Config, name: &str| {
            config.hosts.iter().find(|h| h.name == name).cloned()
        };
        let new = &self.config;
        self.processes.tyttyy_hosts.retain(|name, conn| {
            let keep = of(old, name) == of(new, name);
            if !keep {
                conn.keep_for_sessions();
            }
            keep
        });
        self.connect_machines();
        self.spaces_revision += 1;
    }

    /// The machine for a split of `pane`: that of `pane`. `None` for this computer, and when
    /// `spawn` says where it starts. A command or a directory belongs to this computer.
    pub(super) fn machine_of_split(&self, pane: PaneId, spawn: &SpawnOptions) -> Option<String> {
        if spawn.host.is_some() {
            return None;
        }
        let (host, _) = self.session(pane)?.tyttyy_running_identity()?;
        Self::machine_of_spawn(Some(&host).filter(|h| *h != "local").map(|h| &**h), spawn)
    }

    /// Whether `host` is ready for a new pane, after a short wait at most.
    pub(super) fn machine_is_ready(&mut self, host: &str) -> bool {
        let Ok(conn) = self.remote_connection(host) else {
            return false;
        };
        let now = Instant::now();
        let ready = if conn.is_connected() {
            conn.answers_within(MACHINE_WAIT)
        } else {
            let wait = self
                .processes
                .machine_retry_after
                .is_none_or(|at| at <= now);
            // One that failed already gets a new attempt, but the UI does not wait for it.
            let wait = wait && !conn.failed();
            conn.reconnect_soon();
            wait && conn.wait_connected(MACHINE_WAIT)
        };
        self.processes.machine_retry_after = (!ready).then(|| Instant::now() + RETRY_AFTER);
        ready
    }

    /// Get or open a `tyttyy serve` connection for `host` (`"local"`, a configured
    /// `[[hosts]]` entry, or an ad-hoc SSH host).
    pub fn tyttyy_connection(
        &mut self,
        host: &str,
    ) -> crate::Result<Arc<pytty_pty::tyttyy::TyttyyConnection>> {
        if let Some(conn) = self.processes.tyttyy_hosts.get(host)
            && conn.is_connected()
        {
            return Ok(conn.clone());
        }
        let cfg = self.config.hosts.iter().find(|h| h.name == host);
        let local_bin = self.processes.local_tyttyy_program.clone();
        let local_bin = local_bin.or_else(Self::find_tyttyy);
        let member = match cfg {
            Some(_) => None,
            None => self.member_transport(host),
        };
        let sandbox = pytty_pty::in_flatpak_sandbox();
        let transport = member
            .unwrap_or_else(|| tyttyy_transport_command(host, cfg, local_bin.as_deref(), sandbox));
        let conn = pytty_pty::tyttyy::TyttyyConnection::connect(host, transport)
            .map_err(crate::Error::Spawn)?;
        self.processes
            .tyttyy_hosts
            .insert(host.to_owned(), conn.clone());
        Ok(conn)
    }

    /// Enable the fallback `pytty-ptyd` daemon for `[restore] processes`.
    pub fn enable_process_daemon(&mut self, program: impl Into<PathBuf>) {
        match super::default_state_dir() {
            Some(dir) => self.enable_process_daemon_in(program, dir),
            None => log::warn!("no state directory: programs end with the app"),
        }
    }

    /// [`Workspace::enable_process_daemon`] for the daemon of the state directory `dir`.
    pub fn enable_process_daemon_in(&mut self, program: impl Into<PathBuf>, dir: PathBuf) {
        self.processes.daemon = Some((program.into(), dir));
    }

    /// Enable `tyttyy` as the primary backend for local panes when `[restore] processes` is on.
    /// Inside a Flatpak sandbox, uses `PYTTY_TYTTYY` or the bundled `<app-path>/libexec/tyttyy`
    /// first, and only probes the host `PATH` when neither is present.
    pub fn enable_local_tyttyy(&mut self) {
        #[cfg(unix)]
        {
            let found = Self::find_tyttyy();
            let host_has_tyttyy = if found.is_none() && pytty_pty::in_flatpak_sandbox() {
                host_has_command("tyttyy")
            } else {
                false
            };
            if host_has_tyttyy || found.is_some() {
                self.processes.local_tyttyy = true;
                self.processes.local_tyttyy_program = found;
            }
        }
    }

    /// Make the quit to come end the programs in every pane, whatever `[restore]
    /// processes` says, and save no command for the next launch to start again (`[restore]
    /// commands`).
    pub fn end_programs_on_quit(&mut self) {
        self.processes.end_on_quit = true;
    }

    /// Programs are to outlive the app: the config says so and either `tyttyy` or
    /// `pytty-ptyd` is enabled.
    pub fn keeps_programs(&self) -> bool {
        let restore = &self.config.restore;
        restore.enabled
            && restore.processes
            && (self.processes.local_tyttyy || self.processes.daemon.is_some())
    }

    /// Connection to local `tyttyy serve` for new panes without an explicit host.
    /// `None` when `tyttyy` is not enabled/available or cannot be reached.
    #[cfg(unix)]
    pub(super) fn local_tyttyy_connection(
        &mut self,
    ) -> Option<Arc<pytty_pty::tyttyy::TyttyyConnection>> {
        let restore = &self.config.restore;
        let wanted = restore.enabled && restore.processes || self.shares_sessions();
        if !wanted || !self.processes.local_tyttyy {
            return None;
        }
        if self
            .processes
            .tyttyy_retry_after
            .is_some_and(|at| Instant::now() < at)
        {
            return None;
        }
        match self.tyttyy_connection("local") {
            Ok(conn) => {
                self.processes.tyttyy_retry_after = None;
                Some(conn)
            }
            Err(err) => {
                log::warn!("local tyttyy cannot be reached ({err}); falling back");
                self.processes.tyttyy_retry_after = Some(Instant::now() + RETRY_AFTER);
                None
            }
        }
    }

    /// The fallback `pytty-ptyd` daemon: connected to (and started) when needed, or `None`
    /// when programs are not kept or it cannot be reached.
    pub(super) fn process_daemon(&mut self) -> Option<Daemon> {
        if !self.config.restore.enabled
            || !self.config.restore.processes
            || self.processes.daemon.is_none()
        {
            return None;
        }
        let processes = &mut self.processes;
        if let Some(daemon) = processes.connection.as_ref().filter(|d| d.is_connected()) {
            return Some(daemon.clone());
        }
        if processes
            .daemon_retry_after
            .is_some_and(|at| Instant::now() < at)
        {
            return None;
        }
        let (program, dir) = processes.daemon.as_ref()?;
        let connected =
            crate::config::create_private_dir(dir).and_then(|()| Daemon::connect(dir, program));
        match connected {
            Ok(daemon) => {
                log::info!("pty daemon {} (pid {})", program.display(), daemon.pid());
                processes.daemon_retry_after = None;
                processes.connection = Some(daemon.clone());
                Some(daemon)
            }
            Err(err) => {
                log::warn!(
                    "the pty daemon {} cannot be reached ({err}); programs end with the app",
                    program.display()
                );
                processes.daemon_retry_after = Some(Instant::now() + RETRY_AFTER);
                None
            }
        }
    }

    /// Whether quitting now leaves programs running (not when it is to end them).
    pub(super) fn quit_keeps_programs(&self) -> bool {
        self.keeps_programs() && !self.processes.end_on_quit
    }

    /// Whether `tyttyy`-backed panes stay alive across quit or restart.
    pub(super) fn keep_tyttyy_processes(&self) -> bool {
        let restore = &self.config.restore;
        let kept = (restore.enabled || self.restart.requested) && restore.processes;
        (kept || self.shares_sessions()) && !self.processes.end_on_quit
    }

    /// Whether quitting now leaves a `tyttyy` session of `windows` running: also without a
    /// local daemon (Windows), because the session is on a server.
    pub(super) fn keeps_server_sessions(&self, windows: &[WindowId]) -> bool {
        self.keep_tyttyy_processes()
            && (self.panes.values()).any(|pane| {
                windows.contains(&pane.window) && pane.session.tyttyy_running_identity().is_some()
            })
    }

    /// Whether quitting now leaves the pane's program running.
    pub(super) fn outlives_quit(&self, pane: PaneId) -> bool {
        self.outlives(pane, self.restart.requested)
    }

    /// [`Workspace::outlives_quit`] for a quit, or for a restart (Relaunch to Update).
    pub(super) fn outlives(&self, pane: PaneId, restart: bool) -> bool {
        let saved_window = !self.skipped_on_save(pane)
            && (self.window_of(pane))
                .and_then(|window| self.window(window))
                .is_some_and(|window| {
                    self.is_saved(window) || restart && Some(window.id) == self.hotkey_window
                });
        if !saved_window {
            return false;
        }
        let Some(session) = self.session(pane) else {
            return false;
        };
        (self.quit_keeps_programs() && session.daemon_session().is_some())
            || (self.keep_tyttyy_processes() && session.tyttyy_running_identity().is_some())
    }

    /// Before restoring: discover legacy `pytty-ptyd` sessions and `pytty_pane`-tagged local
    /// `tyttyy` sessions waiting to be shown again. When `tyttyy` is primary, only connects to
    /// an already-running `pytty-ptyd` so we never spawn a new legacy daemon unnecessarily while
    /// still preserving existing sessions.
    pub(super) fn find_detached_sessions(&mut self) {
        #[cfg(unix)]
        if self.processes.local_tyttyy
            && let Some(conn) = self.local_tyttyy_connection()
        {
            let detached_tyttyy: Vec<(String, PaneId)> = conn
                .sessions()
                .unwrap_or_default()
                .into_iter()
                .filter(|s| {
                    s.state == pytty_pty::tyttyy::SessionLifecycle::Running && !s.has_writer
                })
                .filter_map(|s| {
                    let raw: u64 = s
                        .tags
                        .iter()
                        .find(|(k, _)| k == "pytty_pane")
                        .and_then(|(_, v)| v.parse().ok())
                        .filter(|&id| id != 0)?;
                    Some((s.id, PaneId::from_raw(raw)))
                })
                .collect();
            let max_id = detached_tyttyy
                .iter()
                .map(|(_, pane)| pane.get())
                .max()
                .unwrap_or(0);
            if max_id != 0 {
                PaneId::reserve(max_id);
            }
            self.processes.detached_tyttyy = detached_tyttyy;
        }
        let daemon = if self.processes.local_tyttyy {
            let Some((_, dir)) = self.processes.daemon.clone() else {
                return;
            };
            match Daemon::connect_running(&dir) {
                Ok(Some(d)) => {
                    self.processes.connection = Some(d.clone());
                    self.upgrade_daemon(d)
                }
                _ => return,
            }
        } else {
            let Some(d) = self.process_daemon() else {
                self.end_detached_sessions();
                return;
            };
            self.upgrade_daemon(d)
        };
        let Some(daemon) = daemon else {
            return;
        };
        let sessions = daemon.sessions().unwrap_or_default().into_iter();
        let detached: Vec<_> = sessions
            .map(|(id, tag)| (id, PaneId::from_raw(tag)))
            .collect();
        PaneId::reserve(
            detached
                .iter()
                .map(|(_, pane)| pane.get())
                .max()
                .unwrap_or(0),
        );
        self.processes.detached = detached;
    }

    fn upgrade_daemon(&mut self, daemon: Daemon) -> Option<Daemon> {
        let (program, dir) = self.processes.daemon.clone()?;
        let (pid, (major, minor)) = (daemon.pid(), daemon.protocol());
        match daemon.upgrade(&dir, &program) {
            Ok(Upgrade::Current) => {
                log::info!(
                    "the pty daemon (pid {pid}, protocol {major}.{minor}) runs {}",
                    program.display()
                );
                Some(daemon)
            }
            Ok(Upgrade::Replaced) => {
                self.processes.connection = None;
                let daemon = self.process_daemon()?;
                let (major, minor) = daemon.protocol();
                match daemon.pid() == pid {
                    true => log::info!(
                        "the pty daemon (pid {pid}) replaced itself with {} (protocol {major}.{minor})",
                        program.display()
                    ),
                    false => log::warn!(
                        "the pty daemon (pid {pid}) ended while it replaced itself with {}; \
                         its programs ended too",
                        program.display()
                    ),
                }
                Some(daemon)
            }
            Err(err) if err.kind() == std::io::ErrorKind::Unsupported => {
                log::warn!(
                    "the pty daemon (pid {pid}, protocol {major}.{minor}) cannot replace itself \
                     ({err}): it runs on until its last program ends"
                );
                Some(daemon)
            }
            Err(err) => {
                log::warn!(
                    "the pty daemon (pid {pid}) did not replace itself with {}: {err}",
                    program.display()
                );
                Some(daemon)
            }
        }
    }

    fn end_detached_sessions(&self) {
        let Some((_, dir)) = &self.processes.daemon else {
            return;
        };
        let Ok(Some(daemon)) = Daemon::connect_running(dir) else {
            return;
        };
        for (id, _) in daemon.sessions().unwrap_or_default() {
            log::info!("ending session {id}: programs are not kept running any more");
            let _ = daemon.hangup(id);
        }
    }

    /// Take `id` off the list of legacy `pytty-ptyd` sessions waiting to be shown.
    pub(super) fn claim_detached(&mut self, id: SessionId) -> Option<PaneId> {
        let detached = &mut self.processes.detached;
        let found = detached.iter().position(|&(waiting, _)| waiting == id);
        found.map(|index| detached.remove(index).1)
    }

    /// Take `id` off the list of local `tyttyy` sessions waiting to be shown.
    pub(super) fn claim_detached_tyttyy(&mut self, id: &str) -> Option<PaneId> {
        #[cfg(unix)]
        {
            let detached = &mut self.processes.detached_tyttyy;
            let found = detached.iter().position(|(waiting, _)| waiting == id);
            found.map(|index| detached.remove(index).1)
        }
        #[cfg(not(unix))]
        {
            let _ = id;
            None
        }
    }

    /// After restoring: legacy `pytty-ptyd` and `pytty_pane`-tagged local `tyttyy` sessions
    /// that no restored pane shows become tabs.
    pub(super) fn adopt_detached_sessions(&mut self, opened: &mut Vec<WindowId>) {
        let size = GridSize::new(self.config.window.columns, self.config.window.rows);
        for (id, known_as) in std::mem::take(&mut self.processes.detached) {
            let window = opened.first().copied().unwrap_or_else(WindowId::new);
            let spawn = SpawnOptions::default();
            let start = PaneStart::Attach(id, known_as);
            let pane = match self.spawn_pane_with(window, size, None, &spawn, start) {
                Ok(pane) => pane,
                Err(err) => {
                    log::warn!("session {id} could not be shown again: {err}");
                    continue;
                }
            };
            if let Some(state) = self.panes.get_mut(&pane) {
                state.adopted = true;
            }
            log::info!("session {id} was not in the saved workspace: shown in a new tab");
            if opened.contains(&window) {
                self.change_layout(window, |layout| {
                    layout.add_local_tab(pane);
                    true
                });
                continue;
            }
            let layout = WindowLayout::new(pane);
            (self.windows).push(Window::new(window, layout, self.config.font.size));
            self.sync_broadcast(window);
            self.push(WorkspaceEvent::WindowOpened(window));
            self.push(WorkspaceEvent::LayoutChanged(window));
            opened.push(window);
        }
        #[cfg(unix)]
        for (sid, known_as) in std::mem::take(&mut self.processes.detached_tyttyy) {
            let window = opened.first().copied().unwrap_or_else(WindowId::new);
            let spawn = SpawnOptions {
                host: Some("local".into()),
                session: Some(sid.clone()),
                ..SpawnOptions::default()
            };
            let start = PaneStart::AttachTyttyy(known_as, None);
            let pane = match self.spawn_pane_with(window, size, None, &spawn, start) {
                Ok(pane) => pane,
                Err(err) => {
                    log::warn!("tyttyy session {sid} could not be shown again: {err}");
                    continue;
                }
            };
            if let Some(state) = self.panes.get_mut(&pane) {
                state.adopted = true;
            }
            log::info!("tyttyy session {sid} was not in the saved workspace: shown in a new tab");
            if opened.contains(&window) {
                self.change_layout(window, |layout| {
                    layout.add_local_tab(pane);
                    true
                });
                continue;
            }
            let layout = WindowLayout::new(pane);
            (self.windows).push(Window::new(window, layout, self.config.font.size));
            self.sync_broadcast(window);
            self.push(WorkspaceEvent::WindowOpened(window));
            self.push(WorkspaceEvent::LayoutChanged(window));
            opened.push(window);
        }
    }

    /// On quit, after the sessions to keep were detached: hang up remaining non-detached
    /// sessions in both `pytty-ptyd` and `tyttyy`.
    pub(super) fn end_attached_sessions(&self) {
        if let Some(daemon) = &self.processes.connection
            && let Err(err) = daemon.end_sessions()
        {
            log::warn!("the pty daemon did not end the remaining programs: {err}");
        }
        if self.processes.end_on_quit {
            // The programs of other machines are not those of this pytty alone.
            let others_stay = self.shares_sessions();
            for state in self.panes.values() {
                let identity = state.session.tyttyy_running_identity();
                if identity.is_some_and(|(host, _)| !others_stay || host == "local") {
                    state.session.hangup();
                }
            }
        }
    }

    /// Try to live-migrate a detached legacy `pytty-ptyd` session into local `tyttyy`.
    /// Returns `Some((session_id, snapshot))` on success, `None` when not applicable.
    #[cfg(unix)]
    pub(super) fn migrate_ptyd_session_to_tyttyy(
        &mut self,
        id: SessionId,
        pane_hint: PaneId,
    ) -> Option<(String, Option<Vec<u8>>)> {
        if !self.processes.local_tyttyy {
            return None;
        }
        let daemon = self.processes.connection.clone()?;
        if !daemon.can_migrate() {
            return None;
        }
        let local_bin = Self::find_tyttyy();
        let adopt_cmd = tyttyy_adopt_command(local_bin.as_deref(), pytty_pty::in_flatpak_sandbox());
        let handed = match daemon.handoff(id) {
            Ok(h) => h,
            Err(err) => {
                log::warn!("session {id} handoff from pytty-ptyd failed: {err}");
                return None;
            }
        };
        let mut tags = Vec::new();
        if pane_hint.get() != 0 {
            tags.push(("pytty_pane".to_owned(), pane_hint.get().to_string()));
        }
        let req = pytty_pty::tyttyy::TyttyyAdoptRequest {
            child_pid: handed.pid,
            size: handed.size,
            name: None,
            cwd: None,
            command: Vec::new(),
            tags,
            seed: adopt_seed(&handed),
        };
        match pytty_pty::tyttyy::adopt_into_tyttyy(&adopt_cmd, &req, handed.master) {
            Ok(sid) => {
                log::info!("migrated pytty-ptyd session {id} to tyttyy {sid}");
                Some((sid, handed.snapshot))
            }
            Err(err) => {
                log::warn!("tyttyy adopt failed for session {id}: {err}");
                None
            }
        }
    }

    #[cfg(not(unix))]
    pub(super) fn migrate_ptyd_session_to_tyttyy(
        &mut self,
        _id: SessionId,
        _pane_hint: PaneId,
    ) -> Option<(String, Option<Vec<u8>>)> {
        None
    }

    /// Live-migrate all open (and detached) local persistent sessions to `target`.
    pub fn migrate_sessions(&mut self, target: SessionBackend) -> MigrationReport {
        #[cfg(unix)]
        {
            match target {
                SessionBackend::Tyttyy => self.migrate_all_to_tyttyy(),
                SessionBackend::Ptyd => self.migrate_all_to_ptyd(),
            }
        }
        #[cfg(not(unix))]
        {
            let _ = target;
            MigrationReport {
                failed: vec!["live migration is only supported on Unix".to_owned()],
                ..MigrationReport::default()
            }
        }
    }

    #[cfg(unix)]
    fn running_ptyd_for_migration(&mut self, start_if_missing: bool) -> Option<Daemon> {
        if let Some(d) = self
            .processes
            .connection
            .as_ref()
            .filter(|d| d.is_connected())
        {
            return self.upgrade_daemon(d.clone());
        }
        let (program, dir) = self.processes.daemon.clone()?;
        let found = if start_if_missing {
            crate::config::create_private_dir(&dir)
                .and_then(|()| Daemon::connect(&dir, &program))
                .ok()
        } else {
            Daemon::connect_running(&dir).ok().flatten()
        }?;
        self.processes.connection = Some(found.clone());
        self.upgrade_daemon(found)
    }

    #[cfg(unix)]
    fn migrate_all_to_tyttyy(&mut self) -> MigrationReport {
        let mut report = MigrationReport::default();
        let conn = match self.tyttyy_connection("local") {
            Ok(c) => c,
            Err(err) => {
                report
                    .failed
                    .push(format!("local tyttyy unavailable: {err}"));
                return report;
            }
        };
        let Some(daemon) = self.running_ptyd_for_migration(false) else {
            return report;
        };
        if !daemon.can_migrate() {
            report
                .failed
                .push("running pytty-ptyd is too old for live migration".to_owned());
            return report;
        }
        let local_bin = Self::find_tyttyy();
        let adopt_cmd = tyttyy_adopt_command(local_bin.as_deref(), pytty_pty::in_flatpak_sandbox());

        let panes: Vec<PaneId> = self.panes.keys().copied().collect();
        for pane in panes {
            let Some((old_session, window, profile)) = self
                .panes
                .get(&pane)
                .map(|p| (p.session.clone(), p.window, p.profile.clone()))
            else {
                continue;
            };
            if let Some((host, _)) = old_session.tyttyy_running_identity() {
                if host == "local" {
                    report.skipped_already += 1;
                } else {
                    report.skipped_remote += 1;
                }
                continue;
            }
            let Some(ptyd_id) = old_session.daemon_session() else {
                continue;
            };
            let size = old_session.size();
            let reported_title = old_session.reported_title();
            let (detached_id, snap) = old_session.detach_with_snapshot(true);
            let Some(id) = detached_id else {
                report
                    .failed
                    .push(format!("pane {} ({ptyd_id}) could not detach", pane.get()));
                continue;
            };
            let handed = match daemon.handoff(id) {
                Ok(h) => h,
                Err(err) => {
                    report
                        .failed
                        .push(format!("pane {} ({id}) handoff failed: {err}", pane.get()));
                    continue;
                }
            };
            let req = pytty_pty::tyttyy::TyttyyAdoptRequest {
                child_pid: handed.pid,
                size: handed.size,
                name: None,
                cwd: None,
                command: Vec::new(),
                tags: vec![("pytty_pane".to_owned(), pane.get().to_string())],
                seed: adopt_seed(&handed),
            };
            let new_sid =
                match pytty_pty::tyttyy::adopt_into_tyttyy(&adopt_cmd, &req, handed.master) {
                    Ok(sid) => sid,
                    Err(err) => {
                        report.failed.push(format!(
                            "pane {} ({id}) tyttyy adopt failed: {err}",
                            pane.get()
                        ));
                        continue;
                    }
                };

            let mut cfg = self
                .config
                .session_config(profile.as_deref(), self.appearance, size);
            self.config.prepare_shell_integration(&mut cfg);
            cfg.tyttyy = Some(conn.clone());
            cfg.tyttyy_session = Some(new_sid.clone());
            cfg.predictive_echo_ms = self
                .config
                .hosts
                .iter()
                .find(|h| h.name == "local")
                .map_or(50, |h| h.predictive_echo_ms);

            let notifier = self.notifier.clone();
            let wakeup: crate::session::Wakeup = Arc::new(move || notifier(Notify::Pane(pane)));
            let new_session = match snap.as_deref() {
                Some(bytes) => Session::spawn_restored(cfg, wakeup, bytes),
                None => Session::spawn(cfg, wakeup),
            };
            match new_session {
                Ok(sess) => {
                    if let Some(title) = reported_title {
                        sess.set_reported_title(Some(title));
                    }
                    sess.ask_repaint();
                    let focused = self.focused_pane(window) == Some(pane);
                    sess.focus(focused);
                    sess.set_diagnostics_pane(pane);
                    if let Some(state) = self.panes.get_mut(&pane) {
                        state.session = Arc::new(sess);
                    }
                    self.refresh_badge(pane);
                    self.refresh_background(pane);
                    (self.notifier)(Notify::Pane(pane));
                    self.push(WorkspaceEvent::LayoutChanged(window));
                    report.migrated += 1;
                }
                Err(err) => {
                    report.failed.push(format!(
                        "pane {} re-attach to tyttyy {new_sid} failed: {err}",
                        pane.get()
                    ));
                }
            }
        }

        // Also migrate any detached legacy sessions not yet attached to a pane.
        let detached = std::mem::take(&mut self.processes.detached);
        let mut remaining = Vec::new();
        for (id, known_as) in detached {
            if let Some((_sid, _snap)) = self.migrate_ptyd_session_to_tyttyy(id, known_as) {
                report.migrated += 1;
            } else {
                remaining.push((id, known_as));
            }
        }
        self.processes.detached = remaining;
        report
    }

    #[cfg(unix)]
    fn migrate_all_to_ptyd(&mut self) -> MigrationReport {
        let mut report = MigrationReport::default();
        let Some(daemon) = self.running_ptyd_for_migration(true) else {
            report
                .failed
                .push("pytty-ptyd is not configured or could not start".to_owned());
            return report;
        };
        if !daemon.can_migrate() {
            report
                .failed
                .push("running pytty-ptyd is too old for live migration".to_owned());
            return report;
        }
        let local_bin = Self::find_tyttyy();
        let in_sandbox = pytty_pty::in_flatpak_sandbox();

        let panes: Vec<PaneId> = self.panes.keys().copied().collect();
        for pane in panes {
            let Some((old_session, window, profile)) = self
                .panes
                .get(&pane)
                .map(|p| (p.session.clone(), p.window, p.profile.clone()))
            else {
                continue;
            };
            if old_session.daemon_session().is_some() {
                report.skipped_already += 1;
                continue;
            }
            let Some((host, _)) = old_session.tyttyy_running_identity() else {
                continue;
            };
            if host != "local" {
                report.skipped_remote += 1;
                continue;
            }
            let size = old_session.size();
            let reported_title = old_session.reported_title();
            let Some((_host, sid, snap)) = old_session.detach_tyttyy_with_snapshot() else {
                report
                    .failed
                    .push(format!("pane {} could not detach from tyttyy", pane.get()));
                continue;
            };
            let handoff_cmd = tyttyy_handoff_command(&sid, local_bin.as_deref(), in_sandbox);
            let handed = match pytty_pty::tyttyy::handoff_from_tyttyy(&handoff_cmd) {
                Ok(h) => h,
                Err(err) => {
                    report.failed.push(format!(
                        "pane {} ({sid}) tyttyy handoff failed: {err}",
                        pane.get()
                    ));
                    continue;
                }
            };
            let new_id = match daemon.adopt(pytty_pty::AdoptSession {
                master: handed.master,
                pid: handed.child_pid,
                tag: pane.get(),
                snapshot: snap,
                output: Vec::new(),
                truncated: false,
                modes: None,
            }) {
                Ok(id) => id,
                Err(err) => {
                    report.failed.push(format!(
                        "pane {} ({sid}) pytty-ptyd adopt failed: {err}",
                        pane.get()
                    ));
                    continue;
                }
            };

            let mut cfg = self
                .config
                .session_config(profile.as_deref(), self.appearance, size);
            self.config.prepare_shell_integration(&mut cfg);
            cfg.daemon = Some(daemon.clone());
            cfg.daemon_tag = pane.get();
            let notifier = self.notifier.clone();
            let wakeup: crate::session::Wakeup = Arc::new(move || notifier(Notify::Pane(pane)));
            match Session::attach(cfg, wakeup, new_id) {
                Ok(sess) => {
                    if let Some(title) = reported_title {
                        sess.set_reported_title(Some(title));
                    }
                    let focused = self.focused_pane(window) == Some(pane);
                    sess.focus(focused);
                    sess.set_diagnostics_pane(pane);
                    if let Some(state) = self.panes.get_mut(&pane) {
                        state.session = Arc::new(sess);
                    }
                    self.refresh_badge(pane);
                    self.refresh_background(pane);
                    (self.notifier)(Notify::Pane(pane));
                    self.push(WorkspaceEvent::LayoutChanged(window));
                    report.migrated += 1;
                }
                Err(err) => {
                    report.failed.push(format!(
                        "pane {} re-attach to pytty-ptyd {new_id} failed: {err}",
                        pane.get()
                    ));
                }
            }
        }
        report
    }
}

#[cfg(unix)]
fn wrap_host_path_with_fd3(cmd: Vec<String>) -> Vec<String> {
    let mut argv = vec![
        "flatpak-spawn".to_owned(),
        "--host".to_owned(),
        "--watch-bus".to_owned(),
        "--forward-fd=3".to_owned(),
        "/bin/sh".to_owned(),
        "-c".to_owned(),
        "export PATH=\"$HOME/.local/bin:/usr/local/bin:$PATH\"; exec \"$@\"".to_owned(),
        "--".to_owned(),
    ];
    argv.extend(cmd);
    argv
}

#[cfg(unix)]
pub(crate) fn tyttyy_adopt_command(local_bin: Option<&Path>, in_sandbox: bool) -> Vec<String> {
    let bin = local_bin
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "tyttyy".to_owned());
    if in_sandbox {
        if local_bin.is_some() {
            return vec![
                "flatpak-spawn".to_owned(),
                "--host".to_owned(),
                "--watch-bus".to_owned(),
                "--forward-fd=3".to_owned(),
                bin,
                "adopt".to_owned(),
                "--socket-fd".to_owned(),
                "3".to_owned(),
            ];
        }
        return wrap_host_path_with_fd3(vec![
            bin,
            "adopt".to_owned(),
            "--socket-fd".to_owned(),
            "3".to_owned(),
        ]);
    }
    vec![
        bin,
        "adopt".to_owned(),
        "--socket-fd".to_owned(),
        "3".to_owned(),
    ]
}

#[cfg(unix)]
pub(crate) fn tyttyy_handoff_command(
    session_id: &str,
    local_bin: Option<&Path>,
    in_sandbox: bool,
) -> Vec<String> {
    let bin = local_bin
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "tyttyy".to_owned());
    if in_sandbox {
        if local_bin.is_some() {
            return vec![
                "flatpak-spawn".to_owned(),
                "--host".to_owned(),
                "--watch-bus".to_owned(),
                "--forward-fd=3".to_owned(),
                bin,
                "handoff".to_owned(),
                "--socket-fd".to_owned(),
                "3".to_owned(),
                session_id.to_owned(),
            ];
        }
        return wrap_host_path_with_fd3(vec![
            bin,
            "handoff".to_owned(),
            "--socket-fd".to_owned(),
            "3".to_owned(),
            session_id.to_owned(),
        ]);
    }
    vec![
        bin,
        "handoff".to_owned(),
        "--socket-fd".to_owned(),
        "3".to_owned(),
        session_id.to_owned(),
    ]
}

#[cfg(unix)]
fn host_has_command(name: &str) -> bool {
    std::process::Command::new("flatpak-spawn")
        .args([
            "--host",
            "/bin/sh",
            "-c",
            &format!("export PATH=\"$HOME/.local/bin:/usr/local/bin:$PATH\"; command -v {name} >/dev/null 2>&1"),
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn wrap_host_path(cmd: Vec<String>) -> Vec<String> {
    // Ensure ~/.local/bin and /usr/local/bin are searchable on the host even when
    // flatpak-spawn --host inherits a minimal PATH.
    let mut argv = vec![
        "flatpak-spawn".to_owned(),
        "--host".to_owned(),
        "--watch-bus".to_owned(),
        "/bin/sh".to_owned(),
        "-c".to_owned(),
        "export PATH=\"$HOME/.local/bin:/usr/local/bin:$PATH\"; exec \"$@\"".to_owned(),
        "--".to_owned(),
    ];
    argv.extend(cmd);
    argv
}

/// Options of the default `ssh` transport. The Windows app has no terminal where `ssh` could
/// ask for a password or about a new host key: it fails at once, and its message says why.
/// Without a terminal nobody would see a dead connection either, so `ssh` looks for one.
const SSH_OPTIONS: &[&str] = if cfg!(windows) {
    &[
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=8",
        "-o",
        "ServerAliveInterval=15",
    ]
} else {
    &[]
};

fn ssh_command(host: &str) -> Vec<String> {
    let mut argv = vec!["ssh".to_owned(), "-T".to_owned()];
    argv.extend(SSH_OPTIONS.iter().map(|&option| option.to_owned()));
    argv.extend([host, "tyttyy", "serve"].map(str::to_owned));
    argv
}

pub(crate) fn tyttyy_transport_command(
    host: &str,
    cfg: Option<&crate::config::HostConfig>,
    local_bin: Option<&Path>,
    in_sandbox: bool,
) -> Vec<String> {
    if host == "local" {
        let bin = local_bin
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "tyttyy".to_owned());
        if in_sandbox {
            return if local_bin.is_some() {
                vec![
                    "flatpak-spawn".to_owned(),
                    "--host".to_owned(),
                    "--watch-bus".to_owned(),
                    bin,
                    "serve".to_owned(),
                ]
            } else {
                wrap_host_path(vec![bin, "serve".to_owned()])
            };
        }
        return vec![bin, "serve".to_owned()];
    }

    if let Some(custom) = cfg.and_then(|c| c.transport.as_ref())
        && !custom.is_empty()
    {
        // The connections that pytty makes itself run no program.
        let is_program = !matches!(custom[0].as_str(), "tcp" | "unix");
        return if in_sandbox && is_program {
            wrap_host_path(custom.clone())
        } else {
            custom.clone()
        };
    }

    let allow_udp = cfg.is_none_or(|c| c.udp);
    if in_sandbox {
        if let Some(bin) = local_bin {
            let mut argv = vec![
                "flatpak-spawn".to_owned(),
                "--host".to_owned(),
                "--watch-bus".to_owned(),
                bin.to_string_lossy().into_owned(),
            ];
            if !allow_udp {
                argv.push("--no-udp".to_owned());
            }
            argv.push(host.to_owned());
            argv.push("serve".to_owned());
            return argv;
        }
        let udp_flag = if allow_udp { "" } else { "--no-udp " };
        // Use local host `tyttyy` UDP bridge if installed, otherwise fall back directly to ssh.
        return vec![
            "flatpak-spawn".to_owned(),
            "--host".to_owned(),
            "--watch-bus".to_owned(),
            "/bin/sh".to_owned(),
            "-c".to_owned(),
            format!(
                "export PATH=\"$HOME/.local/bin:/usr/local/bin:$PATH\"; \
                 if command -v tyttyy >/dev/null 2>&1; then \
                     exec tyttyy {udp_flag}\"$1\" serve; \
                 fi; \
                 exec ssh -T \"$1\" tyttyy serve"
            ),
            "--".to_owned(),
            host.to_owned(),
        ];
    }

    let mut bridge = Vec::with_capacity(4);
    if let Some(bin) = local_bin {
        bridge.push(bin.to_string_lossy().into_owned());
    } else {
        return ssh_command(host);
    }
    if !allow_udp {
        bridge.push("--no-udp".to_owned());
    }
    bridge.push(host.to_owned());
    bridge.push("serve".to_owned());
    bridge
}

#[cfg(test)]
mod tests {
    use super::tyttyy_transport_command;
    #[cfg(unix)]
    use super::{tyttyy_adopt_command, tyttyy_handoff_command};
    use crate::config::HostConfig;
    use std::path::Path;

    #[test]
    fn transport_command_local_native_and_flatpak() {
        let local = Path::new("/home/u/.local/bin/tyttyy");
        let bundled = Path::new(
            "/var/lib/flatpak/app/com.perkelelabs.PyTTY/x86_64/stable/abc/files/libexec/tyttyy",
        );
        assert_eq!(
            tyttyy_transport_command("local", None, Some(local), false),
            vec!["/home/u/.local/bin/tyttyy", "serve"]
        );
        assert_eq!(
            tyttyy_transport_command("local", None, None, false),
            vec!["tyttyy", "serve"]
        );
        assert_eq!(
            tyttyy_transport_command("local", None, Some(bundled), true),
            vec![
                "flatpak-spawn",
                "--host",
                "--watch-bus",
                "/var/lib/flatpak/app/com.perkelelabs.PyTTY/x86_64/stable/abc/files/libexec/tyttyy",
                "serve",
            ]
        );
        assert_eq!(
            tyttyy_transport_command("local", None, None, true),
            vec![
                "flatpak-spawn",
                "--host",
                "--watch-bus",
                "/bin/sh",
                "-c",
                "export PATH=\"$HOME/.local/bin:/usr/local/bin:$PATH\"; exec \"$@\"",
                "--",
                "tyttyy",
                "serve",
            ]
        );
    }

    #[test]
    fn transport_command_remote_udp_and_no_udp_and_fallback() {
        let local = Path::new("/home/u/.local/bin/tyttyy");
        let bundled = Path::new(
            "/var/lib/flatpak/app/com.perkelelabs.PyTTY/x86_64/stable/abc/files/libexec/tyttyy",
        );
        assert_eq!(
            tyttyy_transport_command("server", None, Some(local), false),
            vec!["/home/u/.local/bin/tyttyy", "server", "serve"]
        );
        assert_eq!(
            tyttyy_transport_command("server", None, None, false),
            super::ssh_command("server")
        );
        let ssh = super::ssh_command("server");
        assert_eq!(ssh[..2], ["ssh", "-T"]);
        assert_eq!(ssh[ssh.len() - 3..], ["server", "tyttyy", "serve"]);
        let no_udp = HostConfig {
            name: "server".into(),
            udp: false,
            ..HostConfig::default()
        };
        assert_eq!(
            tyttyy_transport_command("server", Some(&no_udp), Some(local), false),
            vec!["/home/u/.local/bin/tyttyy", "--no-udp", "server", "serve"]
        );
        assert_eq!(
            tyttyy_transport_command("server", None, Some(bundled), true),
            vec![
                "flatpak-spawn",
                "--host",
                "--watch-bus",
                "/var/lib/flatpak/app/com.perkelelabs.PyTTY/x86_64/stable/abc/files/libexec/tyttyy",
                "server",
                "serve",
            ]
        );
        assert_eq!(
            tyttyy_transport_command("server", Some(&no_udp), Some(bundled), true),
            vec![
                "flatpak-spawn",
                "--host",
                "--watch-bus",
                "/var/lib/flatpak/app/com.perkelelabs.PyTTY/x86_64/stable/abc/files/libexec/tyttyy",
                "--no-udp",
                "server",
                "serve",
            ]
        );
        let flatpak = tyttyy_transport_command("server", None, None, true);
        assert_eq!(&flatpak[..3], ["flatpak-spawn", "--host", "--watch-bus"]);
        assert_eq!(flatpak.last().map(String::as_str), Some("server"));
        assert!(flatpak[5].contains("exec tyttyy \"$1\" serve"));
        assert!(flatpak[5].contains("exec ssh -T \"$1\" tyttyy serve"));
    }

    #[cfg(unix)]
    #[test]
    fn adopt_and_handoff_commands_native_and_flatpak() {
        let bundled = Path::new(
            "/var/lib/flatpak/app/com.perkelelabs.PyTTY/x86_64/stable/abc/files/libexec/tyttyy",
        );
        assert_eq!(
            tyttyy_adopt_command(Some(bundled), true),
            vec![
                "flatpak-spawn",
                "--host",
                "--watch-bus",
                "--forward-fd=3",
                "/var/lib/flatpak/app/com.perkelelabs.PyTTY/x86_64/stable/abc/files/libexec/tyttyy",
                "adopt",
                "--socket-fd",
                "3",
            ]
        );
        assert_eq!(
            tyttyy_adopt_command(None, true)[..4],
            ["flatpak-spawn", "--host", "--watch-bus", "--forward-fd=3"]
        );
        assert_eq!(
            tyttyy_handoff_command("sess-1", Some(bundled), true),
            vec![
                "flatpak-spawn",
                "--host",
                "--watch-bus",
                "--forward-fd=3",
                "/var/lib/flatpak/app/com.perkelelabs.PyTTY/x86_64/stable/abc/files/libexec/tyttyy",
                "handoff",
                "--socket-fd",
                "3",
                "sess-1",
            ]
        );
        assert_eq!(
            tyttyy_handoff_command("sess-1", None, false),
            vec!["tyttyy", "handoff", "--socket-fd", "3", "sess-1"]
        );
    }

    #[test]
    fn transport_command_custom_native_and_flatpak() {
        let cfg = HostConfig {
            name: "box".into(),
            transport: Some(vec!["my-proxy".into(), "box".into()]),
            ..HostConfig::default()
        };
        assert_eq!(
            tyttyy_transport_command("box", Some(&cfg), None, false),
            vec!["my-proxy", "box"]
        );
        assert_eq!(
            tyttyy_transport_command("box", Some(&cfg), None, true),
            vec![
                "flatpak-spawn",
                "--host",
                "--watch-bus",
                "/bin/sh",
                "-c",
                "export PATH=\"$HOME/.local/bin:/usr/local/bin:$PATH\"; exec \"$@\"",
                "--",
                "my-proxy",
                "box",
            ]
        );
    }
}
