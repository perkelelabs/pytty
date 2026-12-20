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

use super::{PaneStart, SpawnOptions, Window, Workspace, WorkspaceEvent};
use crate::layout::{PaneId, WindowId, WindowLayout};

/// The fallback daemon's file name, next to the app's own executable or in the app bundle.
const PROGRAM: &str = if cfg!(windows) {
    "pytty-ptyd.exe"
} else {
    "pytty-ptyd"
};
/// A daemon that could not be reached is not tried again for every new pane.
const RETRY_AFTER: Duration = Duration::from_secs(30);

/// The workspace's links to `tyttyy` (primary) and `pytty-ptyd` (fallback).
#[derive(Default)]
pub(super) struct Processes {
    /// The fallback `pytty-ptyd` executable and state directory; `None` until the frontend
    /// calls [`Workspace::enable_process_daemon`].
    daemon: Option<(PathBuf, PathBuf)>,
    connection: Option<Daemon>,
    daemon_retry_after: Option<Instant>,
    /// Local panes run through `tyttyy` when `[restore] processes` is enabled.
    local_tyttyy: bool,
    /// Path to the local `tyttyy` binary, when known (for update watching).
    local_tyttyy_program: Option<PathBuf>,
    tyttyy_retry_after: Option<Instant>,
    /// The quit to come ends the programs ([`Workspace::end_programs_on_quit`]).
    pub(super) end_on_quit: bool,
    /// While restoring: legacy `pytty-ptyd` sessions waiting to be shown again.
    pub(super) detached: Vec<(SessionId, PaneId)>,
    /// Active `tyttyy serve` connections keyed by host name (`"local"` or `[[hosts]]` name).
    #[cfg(unix)]
    tyttyy_hosts: BTreeMap<String, Arc<pytty_pty::tyttyy::TyttyyConnection>>,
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
    /// `../Helpers`, `../libexec`, `~/.local/bin/tyttyy`, or on `PATH`.
    pub fn find_tyttyy() -> Option<PathBuf> {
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

    /// Get or open a `tyttyy serve` connection for `host` (`"local"`, a configured
    /// `[[hosts]]` entry, or an ad-hoc SSH host).
    #[cfg(unix)]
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
        let local_bin = Self::find_tyttyy();
        let transport = tyttyy_transport_command(
            host,
            cfg,
            local_bin.as_deref(),
            pytty_pty::in_flatpak_sandbox(),
        );
        let conn = pytty_pty::tyttyy::TyttyyConnection::connect(host, transport)
            .map_err(crate::Error::Spawn)?;
        self.processes
            .tyttyy_hosts
            .insert(host.to_owned(), conn.clone());
        Ok(conn)
    }

    #[cfg(not(unix))]
    pub fn tyttyy_connection(&mut self, _host: &str) -> crate::Result<Arc<()>> {
        Err(crate::Error::Spawn(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "tyttyy is not supported on this platform yet",
        )))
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
    /// Inside a Flatpak sandbox, probes the host once so systems without `tyttyy` seamlessly
    /// fall back to the bundled `pytty-ptyd`.
    pub fn enable_local_tyttyy(&mut self) {
        #[cfg(unix)]
        {
            let found = Self::find_tyttyy();
            let host_has_tyttyy = if pytty_pty::in_flatpak_sandbox() {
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
        if !self.config.restore.enabled
            || !self.config.restore.processes
            || !self.processes.local_tyttyy
        {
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
        (restore.enabled || self.restart.requested)
            && restore.processes
            && !self.processes.end_on_quit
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

    /// Before restoring: discover legacy `pytty-ptyd` sessions waiting to be shown again.
    /// When `tyttyy` is primary, only connects to an already-running `pytty-ptyd` so we never
    /// spawn a new legacy daemon unnecessarily while still preserving existing sessions.
    pub(super) fn find_detached_sessions(&mut self) {
        let daemon = if self.processes.local_tyttyy {
            let Some((_, dir)) = self.processes.daemon.clone() else {
                return;
            };
            match Daemon::connect_running(&dir) {
                Ok(Some(d)) => {
                    self.processes.connection = Some(d.clone());
                    Some(d)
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

    /// After restoring: legacy `pytty-ptyd` sessions that no restored pane shows become tabs.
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

    /// On quit, after the sessions to keep were detached: hang up remaining non-detached
    /// sessions in both `pytty-ptyd` and `tyttyy`.
    pub(super) fn end_attached_sessions(&self) {
        if let Some(daemon) = &self.processes.connection
            && let Err(err) = daemon.end_sessions()
        {
            log::warn!("the pty daemon did not end the remaining programs: {err}");
        }
        if self.processes.end_on_quit {
            for state in self.panes.values() {
                if state.session.tyttyy_running_identity().is_some() {
                    state.session.hangup();
                }
            }
        }
    }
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

pub(crate) fn tyttyy_transport_command(
    host: &str,
    cfg: Option<&crate::config::HostConfig>,
    local_bin: Option<&Path>,
    in_sandbox: bool,
) -> Vec<String> {
    if host == "local" {
        if in_sandbox {
            return wrap_host_path(vec!["tyttyy".to_owned(), "serve".to_owned()]);
        }
        let bin = local_bin
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "tyttyy".to_owned());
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
    if in_sandbox {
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
        return vec![
            "ssh".to_owned(),
            "-T".to_owned(),
            host.to_owned(),
            "tyttyy".to_owned(),
            "serve".to_owned(),
        ];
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
    use crate::config::HostConfig;
    use std::path::Path;

    #[test]
    fn transport_command_local_native_and_flatpak() {
        let local = Path::new("/home/u/.local/bin/tyttyy");
        assert_eq!(
            tyttyy_transport_command("local", None, Some(local), false),
            vec!["/home/u/.local/bin/tyttyy", "serve"]
        );
        assert_eq!(
            tyttyy_transport_command("local", None, None, false),
            vec!["tyttyy", "serve"]
        );
        assert_eq!(
            tyttyy_transport_command("local", None, Some(local), true),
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
        assert_eq!(
            tyttyy_transport_command("server", None, Some(local), false),
            vec!["/home/u/.local/bin/tyttyy", "server", "serve"]
        );
        assert_eq!(
            tyttyy_transport_command("server", None, None, false),
            vec!["ssh", "-T", "server", "tyttyy", "serve"]
        );
        let no_udp = HostConfig {
            name: "server".into(),
            udp: false,
            ..HostConfig::default()
        };
        assert_eq!(
            tyttyy_transport_command("server", Some(&no_udp), Some(local), false),
            vec!["/home/u/.local/bin/tyttyy", "--no-udp", "server", "serve"]
        );
        let flatpak = tyttyy_transport_command("server", None, None, true);
        assert_eq!(&flatpak[..3], ["flatpak-spawn", "--host", "--watch-bus"]);
        assert_eq!(flatpak.last().map(String::as_str), Some("server"));
        assert!(flatpak[5].contains("exec tyttyy \"$1\" serve"));
        assert!(flatpak[5].contains("exec ssh -T \"$1\" tyttyy serve"));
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
