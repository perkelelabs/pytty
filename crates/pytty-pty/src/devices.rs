//! Which devices of the owner can use this computer from the tailnet: the list that
//! `tyttyy listen` reads too (docs/cluster.md), with the same rules as its `devices.rs`.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Whether a device that connects is in the list of this computer. `name` and `id` are `Node.Name`
/// and `Node.StableID` of the whois answer of Tailscale, never what the device says itself. The
/// caller has checked the owner and the tags before. Without a list nobody gets in. The error is
/// for the log, and has the line that lets the device in.
pub fn check(name: &str, id: &str) -> io::Result<()> {
    Devices::default().check(name, id)
}

/// The same for a device that is connected: call it at each ping, and end the connection at an
/// error, with all that goes through it. It waits a second and asks again before it says no,
/// because an editor can be writing the file.
pub fn check_again(name: &str, id: &str) -> io::Result<()> {
    Devices::default().check_again(name, id)
}

/// Whether the device can connect, for a switch in the settings of an app.
pub fn is_listed(name: &str, id: &str) -> bool {
    check(name, id).is_ok()
}

/// Lets the device in, or takes all its entries out of the list. The other lines stay. An error
/// also when it still cannot get in, because of another line.
pub fn set_listed(name: &str, id: &str, on: bool) -> io::Result<()> {
    Devices::default().set(name, id, on)
}

/// For the log at the start of a server: who gets in.
pub fn describe() -> String {
    Devices::default().describe()
}

/// The list, whether it exists or not.
pub fn file() -> Option<PathBuf> {
    let set = |key: &str| {
        let value = std::env::var_os(key).filter(|value| !value.is_empty());
        value.map(PathBuf::from)
    };
    let config = if cfg!(windows) {
        set("APPDATA")
    } else {
        // The one of a Flatpak is private to it.
        let key = match crate::in_flatpak_sandbox() {
            true => "HOST_XDG_CONFIG_HOME",
            false => "XDG_CONFIG_HOME",
        };
        set(key).or_else(|| Some(set("HOME")?.join(".config")))
    };
    Some(config?.join("tyttyy").join("devices"))
}

/// A list. The default is the one of this computer.
pub struct Devices {
    file: Option<PathBuf>,
    /// A sandbox can hide the folder of the file, and then there can be a list.
    in_sandbox: bool,
}

impl Default for Devices {
    fn default() -> Self {
        Self::new(file(), crate::in_flatpak_sandbox())
    }
}

impl Devices {
    /// Another file, for tests.
    pub fn at(file: PathBuf) -> Self {
        Self::new(Some(file), false)
    }

    fn new(file: Option<PathBuf>, in_sandbox: bool) -> Self {
        Self { file, in_sandbox }
    }

    fn path(&self) -> io::Result<&Path> {
        let none = || io::Error::other("there is no home folder for the list of devices");
        self.file.as_deref().ok_or_else(none)
    }

    /// The text of now; empty without a file.
    fn text(&self) -> io::Result<String> {
        let path = self.path()?;
        let shown = path.display();
        if self.in_sandbox && !path.parent().is_some_and(Path::is_dir) {
            let why = format!(
                "the sandbox cannot see whether there is a list {shown}: create its folder, and \
                 let the Flatpak read it"
            );
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, why));
        }
        let read = || {
            // Not a pipe, which could wait for ever.
            if !path.metadata()?.is_file() {
                return Err(io::Error::other("not a file"));
            }
            std::fs::read_to_string(path)
        };
        match read() {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(String::new()),
            Err(err) => {
                let why = format!("cannot read the list {shown}: {err}");
                Err(io::Error::new(err.kind(), why))
            }
            text => text,
        }
    }

    fn entries(&self) -> io::Result<Vec<String>> {
        let entries: Vec<_> = parse(&self.text()?).collect();
        // Half a list could let in a device that the user meant to remove.
        if let Some(bad) = entries.iter().find(|entry| !is_entry(entry)) {
            let why = format!(
                "{bad:?} in the list {} is not a name or an id",
                self.path()?.display()
            );
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, why));
        }
        Ok(entries)
    }

    /// See [`check`].
    pub fn check(&self, name: &str, id: &str) -> io::Result<()> {
        let name = name.trim_end_matches('.');
        let refused = |kind, why| io::Error::new(kind, format!("{name} (id {id}): {why}"));
        let entries = self
            .entries()
            .map_err(|err| refused(err.kind(), err.to_string()))?;
        if entries.iter().any(|entry| matches(entry, name, id)) {
            return Ok(());
        }
        let file = self.path()?.display();
        let why = match entries.is_empty() {
            true => format!("no device is listed in {file}, so nobody gets in"),
            false => format!("it is not listed in {file}"),
        };
        let why = match line(name, id) {
            Some(line) => format!("{why}. To let it in, add the line: {line}"),
            None => why,
        };
        Err(refused(io::ErrorKind::PermissionDenied, why))
    }

    /// See [`check_again`].
    pub fn check_again(&self, name: &str, id: &str) -> io::Result<()> {
        self.check(name, id).or_else(|_| {
            std::thread::sleep(Duration::from_secs(1));
            self.check(name, id)
        })
    }

    fn set(&self, name: &str, id: &str, on: bool) -> io::Result<()> {
        let text = self.text()?;
        let is_other = |line: &&str| !parse(line).any(|entry| matches(&entry, name, id));
        let mut lines: Vec<&str> = text.lines().filter(is_other).collect();
        let new = line(name, id).ok_or(io::ErrorKind::InvalidInput)?;
        if on {
            lines.push(&new);
        }
        let mut text = lines.join("\n");
        text.push('\n');
        // The file itself when it is a link.
        let path = self.path()?;
        let path = path.canonicalize().unwrap_or_else(|_| path.to_owned());
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        // A server can read it at any time: never a part of it.
        let part = path.with_extension(format!("{}.new", std::process::id()));
        std::fs::write(&part, text)?;
        std::fs::rename(&part, &path).inspect_err(|_| {
            let _ = std::fs::remove_file(&part);
        })?;
        match on {
            true => self.check(name, id),
            false => Ok(()),
        }
    }

    fn describe(&self) -> String {
        match self.entries() {
            Ok(entries) if entries.is_empty() => {
                let file = self.file.as_deref().unwrap_or(Path::new("")).display();
                format!("nobody: no device is listed in {file}")
            }
            Ok(entries) => format!("only the devices of the list: {}", entries.len()),
            Err(err) => format!("nobody: {err}"),
        }
    }
}

/// The line that lets a device in: the id, which no other device can get.
fn line(name: &str, id: &str) -> Option<String> {
    let name = Some(name.trim_end_matches('.')).filter(|name| is_entry(name));
    match (Some(id).filter(|id| is_entry(id)), name) {
        (Some(id), Some(name)) => Some(format!("{id}    # {name}")),
        (one, other) => one.or(other).map(str::to_owned),
    }
}

/// Has the form of a name in the tailnet or of an id.
fn is_entry(entry: &str) -> bool {
    let entry = entry.strip_suffix('.').unwrap_or(entry);
    let is_part = |part: &str| {
        (1..=63).contains(&part.len())
            && !part.starts_with('-')
            && !part.ends_with('-')
            && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    entry.len() <= 253 && entry.split('.').all(is_part)
}

/// One device in each line. A `#` starts a comment.
fn parse(text: &str) -> impl Iterator<Item = String> {
    // An editor of Windows can write the mark at the start.
    let lines = text.trim_start_matches('\u{feff}').lines();
    lines
        .map(|line| line.split('#').next().unwrap_or("").trim().to_owned())
        .filter(|entry| !entry.is_empty())
}

/// An entry is the id, the full name, or the name without the tailnet.
fn matches(entry: &str, name: &str, id: &str) -> bool {
    let name = name.trim_end_matches('.');
    let entry = entry.trim_end_matches('.');
    if entry.is_empty() {
        return false;
    }
    // Another device can take the id as its name.
    let lower = entry.to_ascii_lowercase();
    if lower.starts_with('n') && lower.ends_with("cntrl") {
        return entry == id;
    }
    let short = name.split('.').next().unwrap_or("");
    entry == id || entry.eq_ignore_ascii_case(name) || entry.eq_ignore_ascii_case(short)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAME: &str = "phone.tail1.ts.net.";
    const ID: &str = "nAbc1CNTRL";

    #[test]
    fn an_entry_is_an_id_or_a_name() {
        for entry in [ID, "phone", "Phone", "phone.tail1.ts.net", NAME] {
            assert!(matches(entry, NAME, ID), "{entry}");
        }
        for entry in [
            "nabc1cntrl",
            "phon",
            "phone-1",
            "phone.tail1",
            "phone.tail2.ts.net",
            ".",
            "",
        ] {
            assert!(!matches(entry, NAME, ID), "{entry}");
        }
        for entry in ["", ".", "phone"] {
            assert!(!matches(entry, "", ""), "{entry:?}");
        }
    }

    #[test]
    fn a_name_like_an_id_is_not_the_id() {
        assert!(!matches(ID, "nabc1cntrl.tail1.ts.net", "nOtherCNTRL"));
    }

    struct File(PathBuf);

    impl File {
        fn new(name: &str) -> Self {
            let name = format!("pytty-devices-{name}-{}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).unwrap();
            Self(folder.join("devices"))
        }

        fn write(&self, text: &str) {
            std::fs::write(&self.0, text).unwrap();
        }

        fn list(&self) -> Devices {
            Devices::at(self.0.clone())
        }
    }

    impl Drop for File {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    #[test]
    fn without_a_list_nobody_gets_in_and_the_error_says_what_to_do() {
        let file = File::new("none");
        let list = file.list();
        let path = file.0.display().to_string();
        let line = "add the line: nAbc1CNTRL    # phone.tail1.ts.net";
        for text in [None, Some(""), Some("# phone\n")] {
            if let Some(text) = text {
                file.write(text);
            }
            let error = list.check(NAME, ID).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
            let error = error.to_string();
            assert!(error.contains("no device is listed in"), "{error}");
            assert!(error.contains(&path) && error.ends_with(line), "{error}");
            let who = list.describe();
            assert!(who.starts_with("nobody") && who.contains(&path), "{who}");
        }
        file.write("laptop\n");
        let error = list.check(NAME, ID).unwrap_err().to_string();
        assert!(error.contains("it is not listed in"), "{error}");
        assert!(error.contains(&path) && error.ends_with(line), "{error}");
        // The line that it gives is right.
        file.write(line.strip_prefix("add the line: ").unwrap());
        assert!(list.check(NAME, ID).is_ok());
        assert!(Devices::new(None, false).check(NAME, ID).is_err());
    }

    #[test]
    fn the_list_counts_at_once() {
        let file = File::new("changes");
        let list = file.list();
        let gets_in = || list.check(NAME, ID).is_ok();
        file.write("\u{feff}# mine\r\nphone  # new\r\n\r\n");
        assert!(gets_in() && list.describe().starts_with("only"));
        file.write("phone\nnot a name\n");
        assert!(!gets_in(), "half a list");
        file.write("");
        // An editor that empties the file before it writes it.
        let new = file.0.clone();
        let editor = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            std::fs::write(new, "phone\n").unwrap();
        });
        assert!(list.check_again(NAME, ID).is_ok());
        editor.join().unwrap();
        std::fs::remove_file(&file.0).unwrap();
        assert!(list.check_again(NAME, ID).is_err());
        std::fs::create_dir(&file.0).unwrap();
        assert!(!gets_in(), "a folder");
    }

    #[test]
    fn a_switch_changes_only_the_lines_of_its_device() {
        let file = File::new("switch");
        // The folder is not there at first.
        std::fs::remove_dir(file.0.parent().unwrap()).unwrap();
        let list = file.list();
        let text = || std::fs::read_to_string(&file.0).unwrap();
        list.set(NAME, ID, true).unwrap();
        assert_eq!(text(), "nAbc1CNTRL    # phone.tail1.ts.net\n");
        file.write("# mine\nphone # old\n\nlaptop # not phone\nnAbc1CNTRL");
        list.set(NAME, ID, false).unwrap();
        assert_eq!(text(), "# mine\n\nlaptop # not phone\n");
        assert!(list.check(NAME, ID).is_err() && list.check("laptop.x.", "n2").is_ok());
        for _ in 0..2 {
            list.set(NAME, ID, true).unwrap();
        }
        assert_eq!(text().matches(ID).count(), 1);
        assert!(list.set("", "", true).is_err());
        file.write("not a name\n");
        assert!(list.set(NAME, ID, true).is_err(), "nobody gets in still");
        let files = std::fs::read_dir(file.0.parent().unwrap()).unwrap();
        assert_eq!(files.count(), 1, "nothing is left");
    }

    #[test]
    fn a_sandbox_that_hides_the_folder_says_so() {
        let file = File::new("sandbox");
        file.write("phone\n");
        let list = |path: PathBuf| Devices::new(Some(path), true);
        assert!(list(file.0.clone()).check(NAME, ID).is_ok());
        let hidden = file.0.with_file_name("no-such-folder").join("devices");
        let error = list(hidden).check(NAME, ID).unwrap_err().to_string();
        assert!(error.contains("sandbox"), "{error}");
    }
}
