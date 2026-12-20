//! Programs that outlive the app (`[restore] processes`, macOS and Linux): new panes run as
//! sessions of the standalone `pyttyd` daemon ([`pytty_pty::pyttyd::PyttydConnection`])
//! instead of as direct children of the app. Quitting leaves them running and saves their
//! `(host, session_id)` in `session.toml`; the next launch attaches to them again (see
//! `restore.rs`). Closing a pane hangs its program up as always, and `quit_and_end_programs`
//! ends them all. Where the app ends with its last window (Linux), the desktop closing
//! that window is a quit ([`Workspace::close_windows`]), so its programs run on too.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::Workspace;
use crate::layout::PaneId;

/// A daemon that could not be reached is not tried again for every new pane.
const RETRY_AFTER: Duration = Duration::from_secs(30);

/// The workspace's link to `pyttyd`.
#[derive(Default)]
pub(super) struct Processes {
    /// Local panes run through `pyttyd` when `[restore] processes` is enabled.
    local_pyttyd: bool,
    /// Path to the local `pyttyd` binary, when known (for update watching).
    local_pyttyd_program: Option<PathBuf>,
    retry_after: Option<Instant>,
    /// The quit to come ends the programs ([`Workspace::end_programs_on_quit`]).
    pub(super) end_on_quit: bool,
    /// Active `pyttyd serve` connections keyed by host name (`"local"` or `[[hosts]]` name).
    #[cfg(unix)]
    pyttyd_hosts: BTreeMap<String, Arc<pytty_pty::pyttyd::PyttydConnection>>,
}

impl Processes {
    /// The local `pyttyd` executable, when resolved on this host.
    pub(super) fn program(&self) -> Option<&Path> {
        self.local_pyttyd_program.as_deref()
    }
}

impl Workspace {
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

    /// Let `[restore] processes` run local panes through `pyttyd` on Unix.
    /// Inside a Flatpak sandbox, `pyttyd` runs on the host via `flatpak-spawn --host`.
    pub fn enable_local_pyttyd(&mut self) {
        #[cfg(unix)]
        {
            let found = Self::find_pyttyd();
            if pytty_pty::in_flatpak_sandbox() || found.is_some() {
                self.processes.local_pyttyd = true;
                self.processes.local_pyttyd_program = found;
            }
        }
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

    /// Programs are to outlive the app: the config says so and local `pyttyd` is enabled.
    pub fn keeps_programs(&self) -> bool {
        let restore = &self.config.restore;
        restore.enabled && restore.processes && self.processes.local_pyttyd
    }

    /// Connection to local `pyttyd serve` for new panes without an explicit host.
    /// `None` when programs are not kept or `pyttyd` cannot be reached.
    #[cfg(unix)]
    pub(super) fn local_pyttyd_connection(
        &mut self,
    ) -> Option<Arc<pytty_pty::pyttyd::PyttydConnection>> {
        if !self.keeps_programs() {
            return None;
        }
        if self
            .processes
            .retry_after
            .is_some_and(|at| Instant::now() < at)
        {
            return None;
        }
        match self.pyttyd_connection("local") {
            Ok(conn) => {
                self.processes.retry_after = None;
                Some(conn)
            }
            Err(err) => {
                log::warn!("local pyttyd cannot be reached ({err}); programs end with the app");
                self.processes.retry_after = Some(Instant::now() + RETRY_AFTER);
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

    /// Whether quitting now leaves the pane's program running: it runs in a `pyttyd`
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
        self.keep_pyttyd_processes() && session.pyttyd_running_identity().is_some()
    }

    /// On quit, after the sessions to keep were detached: hang up any remaining live
    /// non-detached `pyttyd` sessions (detached sessions ignore `hangup`).
    pub(super) fn end_attached_sessions(&self) {
        if !self.processes.end_on_quit {
            return;
        }
        for state in self.panes.values() {
            if state.session.pyttyd_running_identity().is_some() {
                state.session.hangup();
            }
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
