//! Files only the user may read: the state directory (session restore with scrollback,
//! the scripting socket, small state files of a frontend). Unix gets mode 0700 directories
//! and 0600 files; on Windows the per-user ACL of `%LOCALAPPDATA%` already keeps other
//! users out.

use std::io::{self, Write};
use std::path::Path;

/// Create `dir` (and its parents) and make it private to the user (0700 on Unix), even if
/// it already existed with wider permissions.
pub fn create_private_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        let mut perms = std::fs::metadata(dir)?.permissions();
        if perms.mode() & 0o077 != 0 {
            perms.set_mode(perms.mode() & 0o700);
            std::fs::set_permissions(dir, perms)?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(dir)
}

/// Write `bytes` to `path`, readable by the user only (0600 on Unix, from the moment it
/// exists; an existing file is narrowed too).
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    write_all(file, bytes)
}

/// The text of the state file `name` in [`Config::state_dir`](super::Config::state_dir),
/// trimmed; `None` when it does not exist or cannot be read. State, not a setting: a frontend
/// keeps a fact of an earlier run there (ADR 0011).
pub fn read_state(name: &str) -> Option<String> {
    read_state_in(&super::Config::state_dir()?, name)
}

/// Writes the state file `name` with `value`, private to the user; `None` removes it (a file
/// that does not exist is no error).
pub fn write_state(name: &str, value: Option<&str>) -> io::Result<()> {
    let dir = super::Config::state_dir()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no state directory"))?;
    write_state_in(&dir, name, value)
}

pub(crate) fn read_state_in(dir: &Path, name: &str) -> Option<String> {
    Some(
        std::fs::read_to_string(dir.join(name))
            .ok()?
            .trim()
            .to_owned(),
    )
}

pub(crate) fn write_state_in(dir: &Path, name: &str, value: Option<&str>) -> io::Result<()> {
    let path = dir.join(name);
    match value {
        Some(value) => {
            create_private_dir(dir)?;
            write_private(&path, value.as_bytes())
        }
        None => match std::fs::remove_file(&path) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            done => done,
        },
    }
}

fn write_all(mut file: std::fs::File, bytes: &[u8]) -> io::Result<()> {
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn state_is_private() {
        let dir = std::env::temp_dir().join(format!("pytty-private-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        create_private_dir(&dir).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700, "an existing directory is narrowed");
        let file = dir.join("f");
        std::fs::write(&file, "old").unwrap();
        write_private(&file, b"new").unwrap();
        assert_eq!(mode(&file), 0o600);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "new");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_state_file_is_private_and_goes_away() {
        let dir = std::env::temp_dir().join(format!("pytty-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(read_state_in(&dir, "gnome-extension"), None);
        write_state_in(&dir, "gnome-extension", Some("3\n")).unwrap();
        assert_eq!(read_state_in(&dir, "gnome-extension").as_deref(), Some("3"));
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join("gnome-extension")), 0o600);
        write_state_in(&dir, "gnome-extension", None).unwrap();
        assert_eq!(read_state_in(&dir, "gnome-extension"), None);
        // A file that does not exist is no error.
        write_state_in(&dir, "gnome-extension", None).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
