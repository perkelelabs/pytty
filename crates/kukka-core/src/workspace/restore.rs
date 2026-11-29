//! The workspace between launches: windows, tabs, splits and each pane's directory and
//! profile in `session.toml` in the state directory (apart from the config, so it is not
//! versioned with it), and optionally each terminal's screen and scrollback as an engine
//! snapshot next to it.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{SpawnOptions, Start, Window, WindowFrame, Workspace, WorkspaceEvent};
use crate::action::Direction;
use crate::layout::{Axis, Node, PaneId, Pinned, SplitId, Tab, WindowId, WindowLayout};
use crate::session::Result;
use kukka_vt::GridSize;

const STATE_FILE: &str = "session.toml";
/// Bumped when the file changes incompatibly; other versions are not restored.
const VERSION: u32 = 1;
const SNAPSHOT_PREFIX: &str = "pane-";
const SNAPSHOT_SUFFIX: &str = ".snapshot";

/// The saved workspace, as `session.toml` holds it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedSession {
    pub version: u32,
    #[serde(default)]
    pub windows: Vec<SavedWindow>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedWindow {
    pub active_tab: usize,
    pub font_size: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<WindowFrame>,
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

/// Where the workspace is saved by default: `$XDG_STATE_HOME/kukka` (default
/// `~/.local/state/kukka`) on macOS and Linux, `%LOCALAPPDATA%\kukka` on Windows.
pub fn default_state_dir() -> Option<PathBuf> {
    crate::Config::state_dir()
}

impl Workspace {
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
        let mut opened = match dir {
            Some(dir) if self.config().restore.enabled => self.restore_session(dir)?,
            _ => Vec::new(),
        };
        self.adopt_detached_sessions(&mut opened);
        Ok(opened)
    }

    pub(crate) fn save_to(&self, dir: Option<&Path>) -> io::Result<()> {
        let saved = dir.map_or(Ok(()), |dir| self.save_or_forget(dir));
        self.end_attached_sessions();
        saved
    }

    fn save_or_forget(&self, dir: &Path) -> io::Result<()> {
        let restore = &self.config().restore;
        if restore.enabled {
            let saving = Saving {
                contents: restore.contents,
                processes: self.keeps_programs() && !self.processes.end_on_quit,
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
    /// `contents` each terminal's screen and scrollback.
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
        let mut snapshots = Vec::new();
        let windows = self
            .windows
            .iter()
            .filter_map(|window| self.save_window(window, saving, &mut snapshots))
            .collect();
        let saved = SavedSession {
            version: VERSION,
            windows,
        };
        for (name, bytes) in &snapshots {
            crate::config::write_private(&dir.join(name), bytes)?;
        }
        let text = toml::to_string(&saved).map_err(io::Error::other)?;
        let temporary = dir.join(format!("{STATE_FILE}.tmp"));
        crate::config::write_private(&temporary, text.as_bytes())?;
        std::fs::rename(&temporary, dir.join(STATE_FILE))?;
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

    fn save_window(
        &self,
        window: &Window,
        saving: Saving,
        snapshots: &mut Vec<(String, Vec<u8>)>,
    ) -> Option<SavedWindow> {
        let keep = |pane| !self.skipped_on_save(pane);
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
            let Some(root) = tab.root().clone().retain_panes(&keep) else {
                continue;
            };
            let mut nodes = Vec::new();
            save_tree(&root, &mut nodes, &mut |pane| {
                self.save_pane(pane, tab.focused() == pane, saving, snapshots)
            });
            tabs.push(SavedTab {
                title: tab.title.clone(),
                zoomed: tab.is_zoomed() && root.contains(tab.focused()),
                nodes,
            });
        }
        let mut pinned = None;
        if let Some(pin) = window.layout.pinned()
            && let Some(root) = pin.root.clone().retain_panes(&keep)
        {
            let mut nodes = Vec::new();
            let mut save_pane =
                |pane| self.save_pane(pane, pin.selected == pane, saving, snapshots);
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
                    Node::Pane(pane) => self.save_pane_state(*pane, saving, snapshots),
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
        Some(SavedWindow {
            active_tab: active_tab.min(tabs.len() - 1),
            font_size: window.font_size,
            frame: window.frame,
            pinned,
            tabs,
        })
    }

    fn save_pane(
        &self,
        pane: PaneId,
        focused: bool,
        saving: Saving,
        snapshots: &mut Vec<(String, Vec<u8>)>,
    ) -> SavedNode {
        SavedNode::Pane {
            focused,
            pane: self.save_pane_state(pane, saving, snapshots),
        }
    }

    /// A pane's directory and profile, with `saving.contents` the name of its snapshot,
    /// which is added to `snapshots`, and with `saving.processes` the daemon session its
    /// program is left running in from here on.
    fn save_pane_state(
        &self,
        pane: PaneId,
        saving: Saving,
        snapshots: &mut Vec<(String, Vec<u8>)>,
    ) -> SavedPane {
        let state = self.panes.get(&pane);
        let session = state.map(|p| &p.session);
        // Before the program is let go: its directory is asked of the terminal.
        let cwd = session.and_then(|s| s.working_directory());
        let process = saving
            .processes
            .then(|| session?.detach())
            .flatten()
            .map(|id| id.to_string());
        // After it: with everything the program wrote up to there.
        let contents = saving
            .contents
            .then(|| session?.snapshot())
            .flatten()
            .map(|bytes| {
                let name = format!("{SNAPSHOT_PREFIX}{}{SNAPSHOT_SUFFIX}", snapshots.len());
                snapshots.push((name.clone(), bytes));
                name
            });
        SavedPane {
            cwd,
            profile: state.and_then(|p| p.profile.clone()),
            contents,
            process,
        }
    }

    /// Bring a saved pane back: attached to its program when that was left running in the
    /// daemon and still is, else its profile's shell in its directory, below its contents.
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
        let session = saved.process.and_then(|id| id.parse().ok());
        let waiting = session.and_then(|id| Some((id, self.claim_detached(id)?)));
        if let Some((id, known_as)) = waiting {
            let start = Start::Attach(id, known_as);
            match self.spawn_pane_with(window, size, None, &spawn, start) {
                Ok(pane) => return Ok(pane),
                Err(err) => log::warn!("session {id} could not be shown again: {err}"),
            }
        } else if let Some(id) = session {
            log::info!("session {id} is gone: its pane starts a new shell");
        }
        let snapshot = saved
            .contents
            .filter(|name| is_snapshot_name(name))
            .and_then(|name| std::fs::read(dir.join(name)).ok());
        let start = snapshot.as_deref().map_or(Start::Fresh, Start::Below);
        self.spawn_pane_with(window, size, None, &spawn, start)
    }

    /// Open the windows saved in `dir` and return them; none when nothing was saved or the
    /// file cannot be read or is from an incompatible version. Each pane starts its
    /// profile's shell in its saved directory, below its saved contents. Emits
    /// `WindowOpened` and `LayoutChanged` for each window.
    pub fn restore_session(&mut self, dir: &Path) -> Result<Vec<WindowId>> {
        let saved = std::fs::read_to_string(dir.join(STATE_FILE))
            .ok()
            .and_then(|text| toml::from_str::<SavedSession>(&text).ok());
        let Some(saved) = saved else {
            return Ok(Vec::new());
        };
        if saved.version != VERSION {
            return Ok(Vec::new());
        }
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
            self.windows.push(Window {
                tab_dragging: false,
                id,
                layout,
                font_size: window.font_size,
                focused: false,
                frame: window.frame,
                broadcast: None,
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
                frame: Some(WindowFrame {
                    x: 10.0,
                    y: 20.0,
                    width: 800.0,
                    height: 600.0,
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
}
