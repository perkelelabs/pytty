//! Programs on the host. Inside Flatpak, kukka starts them with `flatpak-spawn --host`
//! (see docs/linux.md#packaging-and-flatpak).

use std::ffi::{OsStr, OsString};
use std::path::Path;

use gtk::{gio, glib};

fn in_flatpak() -> bool {
    Path::new("/.flatpak-info").exists()
}

/// `command` as the arguments of a process that runs it on the host. The Flatpak session
/// helper finds the program with its own `PATH`.
fn on_host<S: AsRef<OsStr>>(flatpak: bool, command: &[S]) -> Vec<OsString> {
    let prefix: &[&str] = if flatpak {
        &["flatpak-spawn", "--host"]
    } else {
        &[]
    };
    let prefix = prefix.iter().map(OsString::from);
    prefix
        .chain(command.iter().map(|arg| arg.as_ref().to_owned()))
        .collect()
}

fn subprocess<S: AsRef<OsStr>>(
    command: &[S],
    flags: gio::SubprocessFlags,
) -> Result<gio::Subprocess, glib::Error> {
    let argv = on_host(in_flatpak(), command);
    let argv: Vec<&OsStr> = argv.iter().map(OsString::as_os_str).collect();
    gio::Subprocess::newv(&argv, flags)
}

/// Starts `command` on the host and does not wait for it.
pub fn spawn(command: &[String]) -> Result<(), glib::Error> {
    subprocess(command, gio::SubprocessFlags::NONE).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_on_the_host_inside_flatpak() {
        let text = |flatpak| on_host(flatpak, &["code", "--goto", "/a b:1:1"]);
        assert_eq!(text(false), ["code", "--goto", "/a b:1:1"]);
        assert_eq!(
            text(true),
            ["flatpak-spawn", "--host", "code", "--goto", "/a b:1:1"]
        );
    }
}
