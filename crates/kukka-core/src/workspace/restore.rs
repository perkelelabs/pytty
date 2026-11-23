//! The workspace between launches: windows, tabs, splits and each pane's directory and
//! profile in `session.toml` in the state directory (apart from the config, so it is not
//! versioned with it), and optionally each terminal's screen and scrollback as an engine
//! snapshot next to it.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{SpawnOptions, Window, WindowFrame, WindowState, Workspace, WorkspaceEvent};
use crate::action::{Action, Platform};
use crate::layout::{Axis, Node, PaneId, SplitId, Tab, WindowId, WindowLayout};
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
    #[serde(default, skip_serializing_if = "is_normal")]
    pub state: WindowState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<WindowFrame>,
    pub tabs: Vec<SavedTab>,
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<PathBuf>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<String>,
        /// The snapshot file with the terminal's contents, next to `session.toml`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        contents: Option<String>,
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
    }

    /// At launch: the last session's windows from the state directory when
    /// `[restore] enabled` (see [`Workspace::restore_session`]); none otherwise. When none
    /// come back, open a window as usual.
    pub fn restore_on_launch(&mut self) -> Result<Vec<WindowId>> {
        self.restore_from(default_state_dir().as_deref())
    }

    /// On quit: save the session to the state directory for
    /// [`Workspace::restore_on_launch`], with each terminal's contents when
    /// `[restore] contents`. With `[restore] enabled` off, a saved session is removed
    /// instead, so an old one cannot come back when it is turned on again.
    pub fn save_on_quit(&self) -> io::Result<()> {
        self.save_to(default_state_dir().as_deref())
    }

    pub(crate) fn restore_from(&mut self, dir: Option<&Path>) -> Result<Vec<WindowId>> {
        match dir {
            Some(dir) if self.config().restore.enabled => self.restore_session(dir),
            _ => Ok(Vec::new()),
        }
    }

    pub(crate) fn save_to(&self, dir: Option<&Path>) -> io::Result<()> {
        let Some(dir) = dir else {
            return Ok(());
        };
        let restore = &self.config().restore;
        if restore.enabled {
            return self.save_session(dir, restore.contents);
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
        // Private: the snapshots hold scrollback, which can contain secrets.
        crate::config::create_private_dir(dir)?;
        let mut snapshots = Vec::new();
        let mut windows: Vec<SavedWindow> = self
            .windows
            .iter()
            .filter(|window| self.is_saved(window))
            .map(|window| self.save_window(window, contents, &mut snapshots))
            .collect();
        if windows.is_empty()
            && let Some(closed) = &self.closed_window
        {
            let mut window = closed.window.clone();
            if contents {
                snapshots.clone_from(&closed.snapshots);
            } else {
                for node in window.tabs.iter_mut().flat_map(|tab| &mut tab.nodes) {
                    if let SavedNode::Pane { contents, .. } = node {
                        *contents = None;
                    }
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
        let text = toml::to_string(&saved).map_err(io::Error::other)?;
        let temporary = dir.join(format!("{STATE_FILE}.tmp"));
        crate::config::write_private(&temporary, text.as_bytes())?;
        std::fs::rename(&temporary, dir.join(STATE_FILE))?;
        // Snapshots of panes that are gone.
        remove_snapshots(dir, |name| snapshots.iter().any(|(saved, _)| saved == name))
    }

    /// Whether `window` is saved with the session: not the hotkey window, and with a tab
    /// of its own (tmux's tabs are its own to bring back: attach again).
    fn is_saved(&self, window: &Window) -> bool {
        Some(window.id) != self.hotkey_window
            && window
                .layout
                .tabs()
                .iter()
                .any(|tab| !self.is_tmux_tab(tab.id()))
    }

    fn save_window(
        &self,
        window: &Window,
        contents: bool,
        snapshots: &mut Vec<(String, Vec<u8>)>,
    ) -> SavedWindow {
        let local = |tab: &&Tab| !self.is_tmux_tab(tab.id());
        SavedWindow {
            active_tab: window.layout.tabs()[..window.layout.active_index()]
                .iter()
                .filter(local)
                .count(),
            font_size: window.font_size,
            state: window.state,
            frame: window.frame,
            tabs: window
                .layout
                .tabs()
                .iter()
                .filter(local)
                .map(|tab| {
                    let mut nodes = Vec::new();
                    let mut save_pane = |pane: PaneId| {
                        self.save_pane(pane, tab.focused() == pane, contents, snapshots)
                    };
                    save_tree(tab.root(), &mut nodes, &mut save_pane);
                    SavedTab {
                        title: tab.title.clone(),
                        zoomed: tab.is_zoomed(),
                        nodes,
                    }
                })
                .collect(),
        }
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
        let closed = (restore.enabled && self.platform != Platform::MacOs).then(|| {
            let mut snapshots = Vec::new();
            let window = self.save_window(closing, restore.contents, &mut snapshots);
            ClosedWindow { window, snapshots }
        });
        self.closed_window = closed;
    }

    /// The desktop asks to close `windows` together: "Quit" in the GNOME dock and "Close all
    /// windows" in the Windows taskbar ask each window of the app to close, one after the
    /// other. When `windows` are all the open saved windows, and more than one, that is a
    /// quit ([`Action::Quit`]): one question for the programs that still run, and every
    /// window comes back at the next launch. Otherwise each window closes as with its close
    /// button ([`Action::CloseWindow`]).
    pub fn close_windows(&mut self, windows: &[WindowId]) -> Result<()> {
        let saved: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|w| self.is_saved(w))
            .map(|w| w.id)
            .collect();
        if saved.len() > 1 && saved.iter().all(|w| windows.contains(w)) {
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

    fn save_pane(
        &self,
        pane: PaneId,
        focused: bool,
        contents: bool,
        snapshots: &mut Vec<(String, Vec<u8>)>,
    ) -> SavedNode {
        let state = self.panes.get(&pane);
        let session = state.map(|p| &p.session);
        let contents = contents
            .then(|| session?.snapshot())
            .flatten()
            .map(|bytes| {
                let name = format!("{SNAPSHOT_PREFIX}{}{SNAPSHOT_SUFFIX}", snapshots.len());
                snapshots.push((name.clone(), bytes));
                name
            });
        SavedNode::Pane {
            focused,
            cwd: session.and_then(|s| s.working_directory()),
            profile: state.and_then(|p| p.profile.clone()),
            contents,
        }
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
            let Some(layout) = WindowLayout::from_tabs(tabs, window.active_tab) else {
                continue;
            };
            self.windows.push(Window {
                id,
                layout,
                font_size: window.font_size,
                focused: false,
                frame: window.frame,
                state: window.state,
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
                cwd,
                profile,
                contents,
            }) => {
                let spawn = SpawnOptions {
                    cwd: cwd.filter(|cwd| cwd.is_dir()),
                    command: None,
                    profile,
                };
                let snapshot = contents
                    .filter(|name| is_snapshot_name(name))
                    .and_then(|name| std::fs::read(dir.join(name)).ok());
                let pane =
                    self.spawn_pane_with_contents(window, size, None, &spawn, snapshot.as_deref())?;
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

fn is_normal(state: &WindowState) -> bool {
    *state == WindowState::Normal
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
                            cwd: Some("/tmp".into()),
                            profile: None,
                            contents: Some("pane-0.snapshot".into()),
                        },
                        SavedNode::Pane {
                            focused: false,
                            cwd: None,
                            profile: Some("work".into()),
                            contents: None,
                        },
                    ],
                }],
            }],
        };
        let text = toml::to_string(&saved).unwrap();
        assert!(text.contains("kind = \"split\""), "{text}");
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
