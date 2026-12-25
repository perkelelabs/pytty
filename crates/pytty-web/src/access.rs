//! The files and the ports of a machine, for the threads of the network and of the chats.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{Ipv4Addr, Ipv6Addr, Shutdown, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::UNIX_EPOCH;

use pytty_core::Workspace;

use crate::upload;

/// A connection that one thread reads and another one writes.
pub trait Stream: Send + Sync {
    fn read(&self, data: &mut [u8]) -> io::Result<usize>;
    fn write(&self, data: &[u8]) -> io::Result<usize>;
    /// Nothing more comes from this side.
    fn end(&self);
    fn close(&self);
}

/// One side of a [`Stream`].
pub struct Side<'a>(pub &'a dyn Stream);

impl Read for Side<'_> {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        self.0.read(data)
    }
}

impl Write for Side<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub path: String,
    pub size: u64,
    pub modified_ms: u64,
}

/// A machine that has terminals. The calls can wait for a network.
pub trait Machine: Send + Sync {
    /// A server that listens on 127.0.0.1 of the machine.
    fn connect(&self, port: u16) -> io::Result<Box<dyn Stream>>;
    /// The file from a place to its end.
    fn read(&self, path: &str, from: u64) -> io::Result<Box<dyn Read>>;
    /// The files and folders that match. A `*` is a part of one name. A pattern can start with
    /// `~` or `$NAME`, a variable of the machine; without its value it matches nothing.
    fn find(&self, patterns: &[&str]) -> io::Result<Vec<Found>>;
    /// The files that a process has open.
    fn open_files(&self, pid: u32) -> io::Result<Vec<String>>;
    /// Writes a new file that only the user can read. Gives its path.
    fn put(&self, name: &str, data: &mut dyn Read, size: u64) -> io::Result<String>;
}

/// The machines of the workspace, by name; `None` is this computer.
pub struct Machines(Mutex<HashMap<Option<String>, Arc<dyn Machine>>>);

impl Default for Machines {
    fn default() -> Self {
        let here: Arc<dyn Machine> = Arc::new(Here);
        Self(Mutex::new(HashMap::from([(None, here)])))
    }
}

impl Machines {
    pub fn get(&self, name: Option<&str>) -> Option<Arc<dyn Machine>> {
        let machines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        machines.get(&name.map(str::to_owned)).cloned()
    }

    /// Takes over the machines that the workspace is connected to.
    pub fn follow(&self, _ws: &mut Workspace) {}
}

/// This computer, without a detour through `tyttyy`.
struct Here;

impl Stream for TcpStream {
    fn read(&self, data: &mut [u8]) -> io::Result<usize> {
        Read::read(&mut &*self, data)
    }
    fn write(&self, data: &[u8]) -> io::Result<usize> {
        Write::write(&mut &*self, data)
    }
    fn end(&self) {
        let _ = self.shutdown(Shutdown::Write);
    }
    fn close(&self) {
        let _ = self.shutdown(Shutdown::Both);
    }
}

fn expand(pattern: &str) -> Option<PathBuf> {
    let (start, rest) = pattern.split_once('/').unwrap_or((pattern, ""));
    let variable = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    let start = match (start, start.strip_prefix('$')) {
        ("~", _) => variable("HOME").or_else(|| variable("USERPROFILE"))?,
        (_, Some(name)) => variable(name)?,
        _ => return Some(PathBuf::from(pattern)),
    };
    Some(PathBuf::from(start).join(rest))
}

/// Whether `*` in `pattern` can stand for the rest of `name`.
fn matches(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or("");
    let Some(mut rest) = name.strip_prefix(first) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        return rest.is_empty();
    };
    for part in parts {
        match rest.split_once(part) {
            Some((_, after)) => rest = after,
            None => return false,
        }
    }
    rest.ends_with(last)
}

fn find_in(folder: &Path, parts: &[&str], found: &mut Vec<Found>) {
    let Some((part, rest)) = parts.split_first() else {
        let Ok(info) = folder.metadata() else { return };
        let time = info.modified().ok();
        let time = time.and_then(|time| time.duration_since(UNIX_EPOCH).ok());
        found.push(Found {
            path: folder.to_string_lossy().into_owned(),
            size: info.len(),
            modified_ms: time.map_or(0, |time| time.as_millis() as u64),
        });
        return;
    };
    if !part.contains('*') {
        find_in(&folder.join(part), rest, found);
        return;
    }
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        if matches(part, &entry.file_name().to_string_lossy()) {
            find_in(&entry.path(), rest, found);
        }
    }
}

impl Machine for Here {
    fn connect(&self, port: u16) -> io::Result<Box<dyn Stream>> {
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .or_else(|_| TcpStream::connect((Ipv6Addr::LOCALHOST, port)))?;
        Ok(Box::new(stream))
    }

    fn read(&self, path: &str, from: u64) -> io::Result<Box<dyn Read>> {
        let path = expand(path).ok_or(io::ErrorKind::NotFound)?;
        let mut file = File::open(path)?;
        file.seek(SeekFrom::Start(from))?;
        Ok(Box::new(file))
    }

    fn find(&self, patterns: &[&str]) -> io::Result<Vec<Found>> {
        let mut found = Vec::new();
        for pattern in patterns {
            let Some(path) = expand(pattern) else {
                continue;
            };
            let text = path.to_string_lossy();
            let Some(at) = text.find('*') else {
                find_in(&path, &[], &mut found);
                continue;
            };
            let folder = text[..at].rfind('/').map_or(0, |at| at + 1);
            let parts: Vec<&str> = text[folder..].split('/').collect();
            find_in(Path::new(&text[..folder]), &parts, &mut found);
        }
        Ok(found)
    }

    #[cfg(target_os = "linux")]
    fn open_files(&self, pid: u32) -> io::Result<Vec<String>> {
        let files = fs::read_dir(format!("/proc/{pid}/fd"))?.flatten();
        let files = files.filter_map(|file| fs::read_link(file.path()).ok());
        Ok(files.map(|f| f.to_string_lossy().into_owned()).collect())
    }

    #[cfg(target_os = "macos")]
    fn open_files(&self, pid: u32) -> io::Result<Vec<String>> {
        let output = std::process::Command::new("/usr/sbin/lsof")
            .args(["-n", "-P", "-Fn", "-p", &pid.to_string()])
            .output()?;
        let lines = String::from_utf8_lossy(&output.stdout);
        let names = lines.lines().filter_map(|line| line.strip_prefix('n'));
        Ok(names.map(str::to_owned).collect())
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn open_files(&self, _: u32) -> io::Result<Vec<String>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn put(&self, name: &str, data: &mut dyn Read, size: u64) -> io::Result<String> {
        upload::keep(name, data, size)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn here() -> Arc<dyn Machine> {
        Arc::new(Here)
    }

    #[test]
    fn a_star_is_a_part_of_a_name() {
        for (pattern, name, is) in [
            ("a.jsonl", "a.jsonl", true),
            ("a.jsonl", "a.jsonl2", false),
            ("*-7.jsonl", "x-7.jsonl", true),
            ("*-7.jsonl", "x-77.jsonl", false),
            ("a*b*c", "a1b2c", true),
            ("a*b*c", "a1c", false),
            ("*", "", true),
        ] {
            assert_eq!(matches(pattern, name), is, "{pattern} {name}");
        }
    }

    #[test]
    fn files_are_found_by_a_pattern() {
        let folder = std::env::temp_dir().join(format!("pytty-find-{}", std::process::id()));
        for name in ["one/a.txt", "two/a.txt", "two/b.txt"] {
            fs::create_dir_all(folder.join(name).parent().unwrap()).unwrap();
            fs::write(folder.join(name), "text").unwrap();
        }
        let at = folder.to_string_lossy();
        let find = |pattern: &str| here().find(&[&format!("{at}/{pattern}")]).unwrap().len();
        assert_eq!(
            (find("*/a.txt"), find("two/*"), find("two/b.txt")),
            (2, 2, 1)
        );
        assert_eq!((find("*"), find("none"), find("*/none")), (2, 0, 0));
        let found = here().find(&["$PYTTY_NOT_SET/*", "~"]).unwrap();
        assert!(found.len() <= 1, "a variable that is not set gives nothing");
        fs::remove_dir_all(folder).unwrap();
    }
}
