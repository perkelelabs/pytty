//! Files and clipboard images for the program in a pane. The program can be on another
//! machine ([`Workspace::remote_connection`]), where a path of this computer means nothing, so
//! the bytes go there first. A worker does the slow part, and `poll_events` then gives
//! [`WorkspaceEvent::FilesReady`] or [`WorkspaceEvent::FilesFailed`].

use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use pytty_pty::tyttyy::TyttyyConnection;

use super::{Workspace, WorkspaceEvent};
use crate::layout::PaneId;

const MAX_SIZE: u64 = 100 << 20;
/// As on the other machines: an agent can come back to a file.
const KEEP: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// What to give to the program in a pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileToSend {
    /// A file of this computer.
    Path(PathBuf),
    /// Bytes that are in no file, such as an image on the clipboard.
    Data { name: String, data: Vec<u8> },
}

type Sent = (PaneId, Result<Vec<String>, String>);

/// The results that `poll_events` did not take yet.
#[derive(Default)]
pub(super) struct Sending(Arc<Mutex<Vec<Sent>>>);

impl Workspace {
    /// The connection to the machine of `pane`; `None`: the pane is on this computer.
    pub fn machine_connection(
        &mut self,
        pane: PaneId,
    ) -> Option<Result<Arc<TyttyyConnection>, String>> {
        let (host, _) = self.session(pane)?.tyttyy_identity()?;
        (host != "local").then(|| {
            self.remote_connection(&host)
                .map_err(|err| format!("{host}: {err}"))
        })
    }

    /// Puts `files` where the program in `pane` can read them: on the machine of the pane, or,
    /// for bytes in a pane of this computer, in the state directory. The answer is an event.
    /// `false` when there is nothing to do, because `pane` is on this computer and all files
    /// are paths: type [`Workspace::dropped_paths`] at once.
    pub fn send_files(&mut self, pane: PaneId, files: Vec<FileToSend>) -> bool {
        let connection = self.machine_connection(pane);
        let paths_only = files.iter().all(|file| matches!(file, FileToSend::Path(_)));
        if connection.is_none() && paths_only {
            return false;
        }
        let done = self.sending.0.clone();
        let (notifier, pending) = (self.notifier.clone(), self.notify_pending.clone());
        std::thread::spawn(move || {
            let result = connection.transpose().and_then(|connection| {
                files
                    .into_iter()
                    .map(|file| place(file, connection.as_ref()))
                    .collect()
            });
            done.lock().push((pane, result));
            super::space_name::wake(&notifier, &pending);
        });
        true
    }

    /// Sends the events of [`Workspace::send_files`] (from `poll_events`).
    pub(super) fn take_sent_files(&mut self) {
        let sent = std::mem::take(&mut *self.sending.0.lock());
        for (pane, result) in sent {
            self.push(match result {
                Ok(paths) => {
                    let quoted = self.dropped_paths(pane, paths.iter().map(String::as_str));
                    WorkspaceEvent::FilesReady {
                        pane,
                        text: quoted.text + " ",
                        confirm: quoted.confirm,
                    }
                }
                Err(error) => WorkspaceEvent::FilesFailed { pane, error },
            });
        }
    }
}

/// The path of `file` for a program on the machine of `connection` (`None`: this computer).
fn place(file: FileToSend, connection: Option<&Arc<TyttyyConnection>>) -> Result<String, String> {
    let (name, data) = match file {
        FileToSend::Path(path) => {
            let shown = path.display().to_string();
            if connection.is_none() {
                return Ok(shown);
            }
            let info = fs::metadata(&path).map_err(|err| format!("{shown}: {err}"))?;
            if !info.is_file() {
                return Err(format!("{shown} is not a file"));
            }
            if info.len() > MAX_SIZE {
                return Err(format!("{shown} is larger than 100 MB"));
            }
            let data = fs::read(&path).map_err(|err| format!("{shown}: {err}"))?;
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            (name.into_owned(), data)
        }
        FileToSend::Data { name, data } => (name, data),
    };
    if data.len() as u64 > MAX_SIZE {
        return Err(format!("{name} is larger than 100 MB"));
    }
    match connection {
        Some(connection) => connection
            .put_file(&name, &data)
            .map_err(|err| format!("{name} to {}: {err}", connection.host())),
        None => keep_here(&name, &data).map_err(|err| format!("{name}: {err}")),
    }
}

/// Writes `data` to a file that only this user can read, and removes the old ones.
fn keep_here(name: &str, data: &[u8]) -> io::Result<String> {
    let folder = super::default_state_dir()
        .ok_or(io::ErrorKind::NotFound)?
        .join("pasted");
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(&folder)?;
    for entry in fs::read_dir(&folder)?.flatten() {
        let time = entry.metadata().and_then(|info| info.modified()).ok();
        let age = time.and_then(|time| time.elapsed().ok());
        if age.is_some_and(|age| age > KEEP) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let place = folder.join(format!("{:x}", now.unwrap_or_default().as_nanos()));
    // Not recursive: two files at the same moment must not get one folder.
    builder.recursive(false).create(&place)?;
    let path = place.join(name);
    fs::write(&path, data)?;
    Ok(path.to_string_lossy().into_owned())
}
