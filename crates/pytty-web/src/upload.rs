//! Files that the browser sends: a photo of the phone, or a file dropped on the page. They go to
//! the state directory of the machine of the pane, and the page then types their paths in the pane.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Read};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};

use crate::access::Machines;
use crate::http::{Request, respond};

const MAX_SIZE: u64 = 100 << 20;
/// The conversation of an agent can go back to a file, so the files stay for a while.
const KEEP: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// The last part of the name, without what a file system or a terminal could read in it.
fn safe_name(name: &str) -> String {
    let name = name.rsplit(['/', '\\']).next().unwrap_or("");
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    let name = name.trim().trim_start_matches(['.', '-']);
    // 255 bytes is the limit of most file systems. The end has the extension.
    let mut start = name.len().saturating_sub(200);
    while !name.is_char_boundary(start) {
        start += 1;
    }
    match &name[start..] {
        "" => "file".to_owned(),
        name => name.to_owned(),
    }
}

/// Removes the files that are older than `KEEP`. Each is in a folder of its own.
fn clean(folder: &Path) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let time = entry.metadata().and_then(|info| info.modified()).ok();
        let age = time.and_then(|time| time.elapsed().ok());
        if age.is_some_and(|age| age > KEEP) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

fn store(folder: &Path, name: &str, body: &mut dyn Read, size: u64) -> io::Result<PathBuf> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let place = folder.join(format!("{:x}", now.unwrap_or_default().as_nanos()));
    let mut builder = DirBuilder::new();
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        builder.mode(0o700);
        options.mode(0o600);
    }
    builder.recursive(true).create(folder)?;
    // Not recursive: two files at the same moment must not get one folder.
    builder.recursive(false).create(&place)?;
    let path = place.join(safe_name(name));
    let copied = options
        .open(&path)
        .and_then(|mut file| io::copy(&mut body.take(size), &mut file));
    match copied {
        Ok(copied) if copied == size => Ok(path),
        result => {
            let _ = fs::remove_dir_all(&place);
            Err(result
                .err()
                .unwrap_or_else(|| io::ErrorKind::UnexpectedEof.into()))
        }
    }
}

/// Keeps a file of the browser on this computer.
pub fn keep(name: &str, body: &mut dyn Read, size: u64) -> io::Result<String> {
    let folder = pytty_core::Config::state_dir().ok_or(io::ErrorKind::NotFound)?;
    let folder = folder.join("web-files");
    clean(&folder);
    let path = store(&folder, name, body, size)?;
    Ok(path.to_string_lossy().into_owned())
}

/// `POST /upload?name=<name>&machine=<name>` with the file as its body. The answer is the path
/// of the file on the machine; without a machine it goes to this computer.
pub fn receive(
    stream: &TcpStream,
    request: &Request,
    body: &mut impl Read,
    machines: &Machines,
) -> io::Result<()> {
    if !request.is_same_origin() {
        return respond(stream, "403 Forbidden", &[], b"");
    }
    let size = request.header("content-length");
    let Some(size) = size.and_then(|size| size.parse().ok()) else {
        return respond(stream, "411 Length Required", &[], b"");
    };
    if size > MAX_SIZE {
        return respond(stream, "413 Content Too Large", &[], b"");
    }
    let text = [("Content-Type", "text/plain; charset=utf-8")];
    let Some(machine) = machines.get(request.machine()) else {
        return respond(stream, "404 Not Found", &text, b"the machine is not there");
    };
    match machine.put(request.query("name"), &mut body.take(size), size) {
        Ok(path) => respond(stream, "200 OK", &text, path.as_bytes()),
        Err(err) => {
            log::warn!("a file from the browser is not saved: {err}");
            respond(stream, "502 Bad Gateway", &text, err.to_string().as_bytes())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_stays_in_its_folder() {
        for (name, safe) in [
            ("IMG 1.jpg", "IMG 1.jpg"),
            ("../../.ssh/config", "config"),
            ("C:\\a\\b.png", "b.png"),
            ("..", "file"),
            ("", "file"),
            ("-rf", "rf"),
            ("a\n\u{1b}b", "ab"),
        ] {
            assert_eq!(safe_name(name), safe, "{name:?}");
        }
        let long = format!("{}.png", "ä".repeat(300));
        assert!(safe_name(&long).len() <= 200 && safe_name(&long).ends_with("ä.png"));
    }

    #[test]
    fn a_file_is_whole_or_absent() {
        let folder = std::env::temp_dir().join(format!("pytty-upload-{}", std::process::id()));
        let path = store(&folder, "a.txt", &mut &b"hello, rest"[..], 5).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"hello");
        assert!(store(&folder, "b.txt", &mut &b"hel"[..], 5).is_err());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        clean(&folder);
        assert!(path.is_file(), "a new file stays");
        fs::remove_dir_all(folder).unwrap();
    }
}
