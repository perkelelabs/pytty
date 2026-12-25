//! Which devices of the owner can use this computer from the tailnet: the list that
//! `tyttyy listen` reads too (docs/cluster.md), with the same rules as its `devices.rs`.

use std::io;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Whether a device that connects is in the list of this computer. `name` and `id` are `Node.Name`
/// and `Node.StableID` of the whois answer of Tailscale, never what the device says itself. The
/// caller has checked the owner and the tags before. The error is for the log, and says how to
/// add the device.
pub fn check(name: &str, id: &str) -> io::Result<()> {
    list().check(name, id)
}

/// The same for a device that is connected: call it at each ping, and end the connection at an
/// error, with all that goes through it. It waits a second and asks again before it says no,
/// because an editor can be writing the file.
pub fn check_again(name: &str, id: &str) -> io::Result<()> {
    list().check_again(name, id)
}

/// For the log at the start of a server: who gets in.
pub fn describe() -> String {
    list().describe()
}

fn list() -> &'static Devices {
    static LIST: OnceLock<Devices> = OnceLock::new();
    LIST.get_or_init(|| Devices::new(file(), crate::in_flatpak_sandbox()))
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

struct Devices {
    file: Option<PathBuf>,
    /// There was a list. When its file is missing now, nobody gets in: an editor can be writing
    /// it again.
    listed: AtomicBool,
    /// A sandbox can hide the folder of the file, and then there can be a list.
    in_sandbox: bool,
}

impl Devices {
    fn new(file: Option<PathBuf>, in_sandbox: bool) -> Self {
        Self {
            file,
            listed: AtomicBool::new(false),
            in_sandbox,
        }
    }

    /// The entries of now. `None`: there is no list, so each device of the owner gets in.
    fn entries(&self) -> io::Result<Option<Vec<String>>> {
        let Some(file) = &self.file else {
            return Ok(None);
        };
        if self.in_sandbox && !file.parent().is_some_and(|folder| folder.is_dir()) {
            let why = format!(
                "the sandbox cannot see whether there is a list {}: create its folder, and let \
                 the Flatpak read it",
                file.display()
            );
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, why));
        }
        match std::fs::read_to_string(file) {
            Ok(text) => {
                self.listed.store(true, Ordering::Relaxed);
                Ok(Some(parse(&text).collect()))
            }
            // A link to a file that is gone was meant as a list.
            Err(err)
                if err.kind() == io::ErrorKind::NotFound
                    && !self.listed.load(Ordering::Relaxed)
                    && !file.is_symlink() =>
            {
                Ok(None)
            }
            Err(err) => {
                let why = format!("cannot read the list {}: {err}", file.display());
                Err(io::Error::new(err.kind(), why))
            }
        }
    }

    fn check(&self, name: &str, id: &str) -> io::Result<()> {
        let name = name.trim_end_matches('.');
        let file = self.file.as_deref().unwrap_or("".as_ref()).display();
        match self.entries() {
            Ok(Some(entries)) if !entries.iter().any(|entry| matches(entry, name, id)) => {
                let why = format!("{name} (id {id}) is not in the list {file}");
                Err(io::Error::new(io::ErrorKind::PermissionDenied, why))
            }
            Ok(_) => Ok(()),
            Err(err) => Err(io::Error::new(
                err.kind(),
                format!("{name} (id {id}): {err}"),
            )),
        }
    }

    fn check_again(&self, name: &str, id: &str) -> io::Result<()> {
        self.check(name, id).or_else(|_| {
            std::thread::sleep(Duration::from_secs(1));
            self.check(name, id)
        })
    }

    fn describe(&self) -> String {
        match (self.entries(), &self.file) {
            (Ok(Some(entries)), _) => format!("only the devices of the list: {}", entries.len()),
            (Ok(None), Some(file)) => format!(
                "ALL devices of the owner, because there is no list in {}",
                file.display()
            ),
            (Ok(None), None) => "ALL devices of the owner, because there is no list".into(),
            (Err(err), _) => format!("nobody: {err}"),
        }
    }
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
    fn the_list_counts_at_once_and_does_not_open_when_it_goes() {
        let file = std::env::temp_dir().join(format!("pytty-devices-{}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let list = Devices::new(Some(file.clone()), false);
        let gets_in = || list.check(NAME, ID).is_ok();
        assert!(gets_in() && list.describe().starts_with("ALL"));
        std::fs::write(&file, "\u{feff}# mine\r\nphone  # new\r\n\r\n").unwrap();
        assert!(gets_in());
        std::fs::write(&file, "laptop\n#phone\n").unwrap();
        let error = list.check(NAME, ID).unwrap_err().to_string();
        assert!(
            error.contains("phone.tail1.ts.net (id nAbc1CNTRL)"),
            "{error}"
        );
        std::fs::write(&file, "").unwrap();
        assert!(!gets_in());
        // An editor that empties the file before it writes it.
        let new = file.clone();
        let editor = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            std::fs::write(new, "phone\n").unwrap();
        });
        assert!(list.check_again(NAME, ID).is_ok());
        editor.join().unwrap();
        std::fs::write(&file, "laptop\n").unwrap();
        assert!(list.check_again(NAME, ID).is_err());
        std::fs::remove_file(&file).unwrap();
        assert!(!gets_in(), "it had a list");
        assert!(
            Devices::new(Some(file.clone()), true)
                .check(NAME, ID)
                .is_ok()
        );
        let hidden = std::env::temp_dir().join("no-such-folder").join("devices");
        let list = Devices::new(Some(hidden), true);
        assert!(list.check(NAME, ID).is_err() && list.describe().starts_with("nobody"));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/no/such/list", &file).unwrap();
            assert!(
                Devices::new(Some(file.clone()), false)
                    .check(NAME, ID)
                    .is_err()
            );
            std::fs::remove_file(&file).unwrap();
        }
    }
}
