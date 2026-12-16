//! Opening a link. The session says what the user opened ([`Event::OpenUrl`],
//! [`Event::OpenFile`]), the rules say what opens it ([`Config::open_with`]), and the
//! workspace starts the program. A frontend gets an event only for what needs the platform:
//! the system's default application and the file manager.
//!
//! [`Config::open_with`]: crate::Config::open_with

use std::path::{Path, PathBuf};

use super::{PaneId, SpawnOptions, Workspace, WorkspaceEvent};
use crate::action::Direction;
use crate::config::{LinkExit, OpenItem, OpenPlace, OpenWith, ProgramError};
use crate::session::{Error, Event};

/// The link that `event` asks to open, if it is such an event.
pub(super) fn opened_link(event: &Event) -> Option<OpenItem<'_>> {
    match event {
        Event::OpenUrl(url) => Some(OpenItem::Address(url)),
        Event::OpenFile {
            path,
            line,
            column,
            directory,
        } => Some(OpenItem::File {
            path,
            line: *line,
            column: *column,
            directory: *directory,
        }),
        _ => None,
    }
}

/// Where the program of a rule that opens `item` in a window or a tab starts: the folder, or the
/// folder of the file. An editor starts in the directory of the pane: it needs the project.
fn folder<'a>(item: &OpenItem<'a>) -> Option<&'a Path> {
    match *item {
        OpenItem::Address(_) => None,
        OpenItem::File {
            path,
            directory: true,
            ..
        } => Some(path),
        OpenItem::File { path, .. } => path.parent(),
    }
}

impl Workspace {
    /// Open the link of `event`, which the session of `pane` sent.
    pub(super) fn open_link_of(&mut self, pane: PaneId, event: Event) {
        let Some(item) = opened_link(&event) else {
            return;
        };
        let event = match self.config.open_with(&item) {
            OpenWith::Command {
                argv,
                place,
                on_exit,
            } => {
                return self.start_for(pane, argv, place, on_exit, folder(&item));
            }
            OpenWith::Editor { argv } => return self.start_editor(pane, argv),
            OpenWith::FileManager => match event {
                Event::OpenFile {
                    path, directory, ..
                } => Event::ShowInFileManager { path, directory },
                event => event,
            },
            OpenWith::System => event,
        };
        self.push(WorkspaceEvent::Pane { pane, event });
    }

    /// Open `path` with `links.editor`, whatever the rules say. False when no editor is set.
    pub(super) fn open_in_editor(&mut self, pane: PaneId, path: &Path) -> bool {
        let Some(argv) = self.config.editor_command(path, None, None) else {
            return false;
        };
        self.start_editor(pane, argv);
        true
    }

    fn start_editor(&mut self, pane: PaneId, argv: Vec<String>) {
        let place = if self.config.links.editor_in_terminal {
            OpenPlace::Tab
        } else {
            OpenPlace::Detached
        };
        self.start_for(pane, argv, place, LinkExit::Close, None);
    }

    /// Start the program `argv` for `pane` at `place`; in a window, tab or split pane it starts
    /// in `folder`, or where new windows and tabs do. [`Event::ProgramFailed`] follows when it
    /// does not start.
    fn start_for(
        &mut self,
        pane: PaneId,
        argv: Vec<String>,
        place: OpenPlace,
        on_exit: LinkExit,
        folder: Option<&Path>,
    ) {
        let program = argv.first().cloned().unwrap_or_default();
        let spawn = SpawnOptions {
            cwd: folder.map(PathBuf::from),
            command: Some(argv),
            ..SpawnOptions::default()
        };
        let opened = match place {
            OpenPlace::Detached => {
                let argv = spawn.command.unwrap_or_default();
                return self.with_session(pane, |session| session.start_program(&argv));
            }
            OpenPlace::Window => self
                .open_window_with(None, &spawn)
                .map(|window| self.focused_pane(window)),
            OpenPlace::Tab => self
                .open_tab(pane, None, &spawn, false)
                .map(|opened| opened.map(|tab| tab.pane)),
            OpenPlace::SplitRight | OpenPlace::SplitDown => {
                if self.panes.get(&pane).is_some_and(|p| p.tmux.is_some()) {
                    self.open_tab(pane, None, &spawn, false)
                        .map(|opened| opened.map(|tab| tab.pane))
                } else {
                    let dir = if place == OpenPlace::SplitRight {
                        Direction::Right
                    } else {
                        Direction::Down
                    };
                    self.split_pane(pane, dir, &spawn)
                }
            }
        };
        match opened {
            Ok(opened) => {
                if let Some(opened) = opened {
                    self.set_link_exit(opened, on_exit);
                }
            }
            Err(err) => {
                let error = self.why_not_started(&program, &err);
                self.push(WorkspaceEvent::Pane {
                    pane,
                    event: Event::ProgramFailed { program, error },
                });
            }
        }
    }

    /// A short message: `err` itself can have all of `PATH`.
    fn why_not_started(&self, program: &str, err: &Error) -> String {
        match self.config.find_program(None, program) {
            Err(found) if !matches!(found, ProgramError::Unchecked(_)) => found.reason(),
            _ => match err {
                // Its own text is about the shell.
                Error::Spawn(err) => err.to_string(),
                err => err.to_string(),
            },
        }
    }
}
