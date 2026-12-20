//! Programs that outlive the app (`[restore] processes`, macOS and Linux): new panes run as
//! sessions of the `pytty-ptyd` daemon ([`pytty_pty::Daemon`]) instead of as children of
//! the app. Quitting leaves them running and saves their session ids with the workspace;
//! the next launch attaches to them again (see `restore.rs`), also after a crash, when
//! nothing was saved: sessions nobody shows come back as tabs. Closing a pane hangs its
//! program up as always, and `quit_and_end_programs` ends them all. Where the app ends
//! with its last window (Linux), the desktop closing that window is a quit
//! ([`Workspace::close_windows`]), so its programs run on too.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pytty_pty::{Daemon, SessionId, Upgrade};
use pytty_vt::GridSize;

use super::{PaneStart, SpawnOptions, Window, Workspace, WorkspaceEvent};
use crate::layout::{PaneId, WindowId, WindowLayout};

/// The daemon's file name, next to the app's own executable or in the app bundle.
const PROGRAM: &str = if cfg!(windows) {
    "pytty-ptyd.exe"
} else {
    "pytty-ptyd"
};
/// A daemon that could not be reached is not tried again for every new pane.
const RETRY_AFTER: Duration = Duration::from_secs(30);

/// The workspace's link to the daemon.
#[derive(Default)]
pub(super) struct Processes {
    /// The daemon's executable and the private state directory it serves; `None` until
    /// the frontend says where the daemon is ([`Workspace::enable_process_daemon`]).
    daemon: Option<(PathBuf, PathBuf)>,
    connection: Option<Daemon>,
    retry_after: Option<Instant>,
    /// The quit to come ends the programs ([`Workspace::end_programs_on_quit`]).
    pub(super) end_on_quit: bool,
    /// While restoring: the daemon's sessions that nobody shows yet, each with the pane
    /// id its program was started for.
    pub(super) detached: Vec<(SessionId, PaneId)>,
    /// Active `pyttyd serve` connections keyed by host name (`"local"` or `[[hosts]]` name).
    #[cfg(unix)]
    pyttyd_hosts: BTreeMap<String, Arc<pytty_pty::pyttyd::PyttydConnection>>,
}

impl Processes {
    /// The daemon's executable ([`Workspace::enable_process_daemon`]).
    pub(super) fn program(&self) -> Option<&Path> {
        self.daemon.as_ref().map(|(program, _)| program.as_path())
    }
}

impl Workspace {
    /// Where the daemon is installed for the running app: `PYTTY_PTYD` if set, else
    /// `pytty-ptyd` next to the app's executable, in `../Helpers` (a macOS app bundle) or
    /// in `../libexec` (Linux packages). `None` when it is in none of them (a development
    /// build run without it): programs then end with the app.
    pub fn find_process_daemon() -> Option<PathBuf> {
        if let Some(path) = std::env::var_os("PYTTY_PTYD") {
            return Some(PathBuf::from(path)).filter(|path| path.is_file());
        }
        // The Flatpak has one binary that runs on the host: the host agent, which is the
        // daemon too. `pytty-pty` starts it there.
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

    /// Locate the standalone `pyttyd` binary: `PYTTY_PYTTYD`, next to the executable,
    /// `../Helpers`, `../libexec`, `~/.local/bin/pyttyd`, or on `PATH`.
    pub fn find_pyttyd() -> Option<PathBuf> {
        if let Some(path) = std::env::var_os("PYTTY_PYTTYD") {
            let p = PathBuf::from(path);
            if p.is_file() {
                return Some(p);
            }
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
            && let Some(found) = ["", "../Helpers", "../libexec"]
                .into_iter()
                .map(|place| dir.join(place).join("pyttyd"))
                .find(|path| path.is_file())
        {
            return Some(found);
        }
        if let Some(home) = std::env::var_os("HOME") {
            let local_bin = PathBuf::from(home).join(".local/bin/pyttyd");
            if local_bin.is_file() {
                return Some(local_bin);
            }
        }
        if let Some(path_var) = std::env::var_os("PATH") {
            for entry in std::env::split_paths(&path_var) {
                let candidate = entry.join("pyttyd");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }

    /// Get or open a `pyttyd serve` connection for `host` (`"local"`, a configured
    /// `[[hosts]]` entry, or an ad-hoc SSH host).
    #[cfg(unix)]
    pub fn pyttyd_connection(
        &mut self,
        host: &str,
    ) -> crate::Result<Arc<pytty_pty::pyttyd::PyttydConnection>> {
        if let Some(conn) = self.processes.pyttyd_hosts.get(host)
            && conn.is_connected()
        {
            return Ok(conn.clone());
        }
        let cfg = self.config.hosts.iter().find(|h| h.name == host);
        let local_bin = Self::find_pyttyd();
        let transport = pyttyd_transport_command(
            host,
            cfg,
            local_bin.as_deref(),
            pytty_pty::in_flatpak_sandbox(),
        );
        let conn = pytty_pty::pyttyd::PyttydConnection::connect(host, transport)
            .map_err(crate::Error::Spawn)?;
        self.processes
            .pyttyd_hosts
            .insert(host.to_owned(), conn.clone());
        Ok(conn)
    }

    #[cfg(not(unix))]
    pub fn pyttyd_connection(&mut self, _host: &str) -> crate::Result<Arc<()>> {
        Err(crate::Error::Spawn(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "pyttyd is not supported on this platform yet",
        )))
    }

    /// Let `[restore] processes` work: `program` is the `pytty-ptyd` executable
    /// ([`Workspace::find_process_daemon`]). Call it before the first window opens;
    /// without it every program is a child of the app and ends with it. Inside a Flatpak
    /// sandbox the daemon runs on the host (the host agent in its daemon mode).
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

    /// Make the quit to come end the programs in every pane, whatever `[restore]
    /// processes` says, and save no command for the next launch to start again (`[restore]
    /// commands`): the panes come back with their shells. This is what
    /// [`Action::QuitAndEndPrograms`] does once it goes ahead. For quits that must leave
    /// nothing behind without asking (scripted test runs).
    ///
    /// [`Action::QuitAndEndPrograms`]: crate::Action::QuitAndEndPrograms
    pub fn end_programs_on_quit(&mut self) {
        self.processes.end_on_quit = true;
    }

    /// Programs are to outlive the app: the config says so and there is a daemon to run
    /// them in.
    pub fn keeps_programs(&self) -> bool {
        let restore = &self.config.restore;
        restore.enabled && restore.processes && self.processes.daemon.is_some()
    }

    /// The daemon new sessions run in: connected to (and started) when first needed,
    /// again when it went away. `None` when programs are not kept or it cannot be reached.
    pub(super) fn process_daemon(&mut self) -> Option<Daemon> {
        if !self.keeps_programs() {
            return None;
        }
        let processes = &mut self.processes;
        if let Some(daemon) = processes.connection.as_ref().filter(|d| d.is_connected()) {
            return Some(daemon.clone());
        }
        if processes.retry_after.is_some_and(|at| Instant::now() < at) {
            return None;
        }
        let (program, dir) = processes.daemon.as_ref()?;
        // Private before the daemon's socket goes into it.
        let connected =
            crate::config::create_private_dir(dir).and_then(|()| Daemon::connect(dir, program));
        match connected {
            Ok(daemon) => {
                log::info!("pty daemon {} (pid {})", program.display(), daemon.pid());
                processes.retry_after = None;
                processes.connection = Some(daemon.clone());
                Some(daemon)
            }
            Err(err) => {
                log::warn!(
                    "the pty daemon {} cannot be reached ({err}); programs end with the app",
                    program.display()
                );
                processes.retry_after = Some(Instant::now() + RETRY_AFTER);
                None
            }
        }
    }

    /// Whether quitting now leaves programs running (not when it is to end them,
    /// [`Workspace::end_programs_on_quit`]).
    pub(super) fn quit_keeps_programs(&self) -> bool {
        self.keeps_programs() && !self.processes.end_on_quit
    }

    /// Whether `pyttyd`-backed panes stay alive across quit or restart.
    pub(super) fn keep_pyttyd_processes(&self) -> bool {
        let restore = &self.config.restore;
        (restore.enabled || self.restart.requested)
            && restore.processes
            && !self.processes.end_on_quit
    }

    /// Whether quitting now leaves the pane's program running: it runs in a daemon
    /// session, and the pane is saved for the next launch to show it again (not one of
    /// the hotkey window, not skipped by `[restore] skip`).
    pub(super) fn outlives_quit(&self, pane: PaneId) -> bool {
        self.outlives(pane, self.restart.requested)
    }

    /// [`Workspace::outlives_quit`] for a quit, or for a restart (Relaunch to Update),
    /// which keeps the hotkey window too.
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
            || (self.keep_pyttyd_processes() && session.pyttyd_running_identity().is_some())
    }

    /// Before restoring: ask the daemon which sessions wait to be shown again. With
    /// programs not kept (any more), sessions left from before are ended instead:
    /// nothing would ever show them.
    pub(super) fn find_detached_sessions(&mut self) {
        let Some(daemon) = self.process_daemon() else {
            self.end_detached_sessions();
            return;
        };
        let Some(daemon) = self.upgrade_daemon(daemon) else {
            return;
        };
        let sessions = daemon.sessions().unwrap_or_default().into_iter();
        let detached: Vec<_> = sessions
            .map(|(id, tag)| (id, PaneId::from_raw(tag)))
            .collect();
        // Their panes get their ids back; no new pane may take one first.
        PaneId::reserve(
            detached
                .iter()
                .map(|(_, pane)| pane.get())
                .max()
                .unwrap_or(0),
        );
        self.processes.detached = detached;
    }

    /// At each launch, before the first attach: the daemon replaces itself with the daemon
    /// of this build when it runs another file, and keeps its sessions (ADR 0023). A
    /// daemon that cannot (one older than this, one with another client) serves on as it
    /// is. The connection to use from here on; `None` when the daemon is not reached again.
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

    /// Take `id` off the list of sessions waiting to be shown, if it is on it: the pane
    /// id its program knows.
    pub(super) fn claim_detached(&mut self, id: SessionId) -> Option<PaneId> {
        let detached = &mut self.processes.detached;
        let found = detached.iter().position(|&(waiting, _)| waiting == id);
        found.map(|index| detached.remove(index).1)
    }

    /// After restoring: the daemon's sessions that no restored pane shows (the app
    /// crashed after they were started, or the saved workspace was lost) become tabs of
    /// the first window, or of a new one. A program never runs on where nothing shows it.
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
                    layout.add_tab(pane);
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

    /// On quit, after the sessions to keep were detached: hang up the others, which the
    /// daemon would otherwise keep running with nothing to show them (panes left out of
    /// the saved workspace, or all of them when quitting ends the programs).
    pub(super) fn end_attached_sessions(&self) {
        if let Some(daemon) = &self.processes.connection
            && let Err(err) = daemon.end_sessions()
        {
            log::warn!("the pty daemon did not end the remaining programs: {err}");
        }
    }
}

fn wrap_host_path(cmd: Vec<String>) -> Vec<String> {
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

pub(crate) fn pyttyd_transport_command(
    host: &str,
    cfg: Option<&crate::config::HostConfig>,
    local_bin: Option<&Path>,
    in_sandbox: bool,
) -> Vec<String> {
    if host == "local" {
        if in_sandbox {
            return wrap_host_path(vec!["pyttyd".to_owned(), "serve".to_owned()]);
        }
        let bin = local_bin
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "pyttyd".to_owned());
        return vec![bin, "serve".to_owned()];
    }

    if let Some(custom) = cfg.and_then(|c| c.transport.as_ref())
        && !custom.is_empty()
    {
        return if in_sandbox {
            wrap_host_path(custom.clone())
        } else {
            custom.clone()
        };
    }

    let allow_udp = cfg.is_none_or(|c| c.udp);
    let mut bridge = Vec::with_capacity(4);
    if in_sandbox {
        bridge.push("pyttyd".to_owned());
    } else if let Some(bin) = local_bin {
        bridge.push(bin.to_string_lossy().into_owned());
    } else {
        return vec![
            "ssh".to_owned(),
            "-T".to_owned(),
            host.to_owned(),
            "pyttyd".to_owned(),
            "serve".to_owned(),
        ];
    }
    if !allow_udp {
        bridge.push("--no-udp".to_owned());
    }
    bridge.push(host.to_owned());
    bridge.push("serve".to_owned());
    if in_sandbox {
        wrap_host_path(bridge)
    } else {
        bridge
    }
}

#[cfg(test)]
mod tests {
    use super::pyttyd_transport_command;
    use crate::config::HostConfig;
    use std::path::Path;

    #[test]
    fn transport_command_local_native_and_flatpak() {
        let local = Path::new("/home/u/.local/bin/pyttyd");
        assert_eq!(
            pyttyd_transport_command("local", None, Some(local), false),
            vec!["/home/u/.local/bin/pyttyd", "serve"]
        );
        assert_eq!(
            pyttyd_transport_command("local", None, None, false),
            vec!["pyttyd", "serve"]
        );
        assert_eq!(
            pyttyd_transport_command("local", None, Some(local), true),
            vec![
                "flatpak-spawn",
                "--host",
                "--watch-bus",
                "/bin/sh",
                "-c",
                "export PATH=\"$HOME/.local/bin:/usr/local/bin:$PATH\"; exec \"$@\"",
                "--",
                "pyttyd",
                "serve",
            ]
        );
    }

    #[test]
    fn transport_command_remote_udp_and_no_udp_and_fallback() {
        let local = Path::new("/home/u/.local/bin/pyttyd");
        assert_eq!(
            pyttyd_transport_command("pond-1", None, Some(local), false),
            vec!["/home/u/.local/bin/pyttyd", "pond-1", "serve"]
        );
        assert_eq!(
            pyttyd_transport_command("pond-1", None, None, false),
            vec!["ssh", "-T", "pond-1", "pyttyd", "serve"]
        );
        let no_udp = HostConfig {
            name: "pond-1".into(),
            udp: false,
            ..HostConfig::default()
        };
        assert_eq!(
            pyttyd_transport_command("pond-1", Some(&no_udp), Some(local), false),
            vec!["/home/u/.local/bin/pyttyd", "--no-udp", "pond-1", "serve"]
        );
        assert_eq!(
            pyttyd_transport_command("pond-1", None, None, true),
            vec![
                "flatpak-spawn",
                "--host",
                "--watch-bus",
                "/bin/sh",
                "-c",
                "export PATH=\"$HOME/.local/bin:/usr/local/bin:$PATH\"; exec \"$@\"",
                "--",
                "pyttyd",
                "pond-1",
                "serve",
            ]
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
            pyttyd_transport_command("box", Some(&cfg), None, false),
            vec!["my-proxy", "box"]
        );
        assert_eq!(
            pyttyd_transport_command("box", Some(&cfg), None, true),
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
