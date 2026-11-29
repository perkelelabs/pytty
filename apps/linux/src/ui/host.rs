//! Programs on the host. Inside Flatpak, kukka starts them with `flatpak-spawn --host`
//! (see docs/linux.md#packaging-and-flatpak), and a file from the file chooser portal has a
//! path in the document portal, not its path on the host.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use gtk::gio::prelude::*;
use gtk::{gio, glib};
use kukka_core::editors::ProgramState;

fn in_flatpak() -> bool {
    Path::new("/.flatpak-info").exists()
}

/// `command` as the arguments of a process that runs it on the host. The Flatpak session
/// helper finds the program with its own `PATH`, as [`LOOKUP`] does.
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

/// One line for each program: `found`, `missing` or `noexec`. A bare name is found in
/// `PATH` as `posix_spawnp` finds it. `command -v` also accepts a path that cannot run,
/// thus a path is tested here.
const LOOKUP: &str = r#"for p do
  case $p in
    */*) if [ ! -e "$p" ]; then echo missing
      elif [ -f "$p" ] && [ -x "$p" ]; then echo found
      else echo noexec; fi ;;
    *) if command -v -- "$p" >/dev/null; then echo found; else echo missing; fi ;;
  esac
done"#;

/// Looks for `programs` on the host, as a command from [`spawn`] finds them.
pub async fn program_states(programs: &[String]) -> Result<Vec<ProgramState>, String> {
    let mut command = vec!["/bin/sh", "-c", LOOKUP, "sh"];
    command.extend(programs.iter().map(String::as_str));
    let output = subprocess(&command, gio::SubprocessFlags::STDOUT_PIPE)
        .map_err(|err| err.to_string())?
        .communicate_utf8_future(None)
        .await
        .map_err(|err| err.to_string())?
        .0;
    Ok(parse_states(
        output.as_deref().unwrap_or_default(),
        programs.len(),
    ))
}

fn parse_states(output: &str, count: usize) -> Vec<ProgramState> {
    let mut lines = output.lines();
    (0..count)
        .map(|_| match lines.next() {
            Some("found") => ProgramState::Found,
            Some("noexec") => ProgramState::NotExecutable,
            _ => ProgramState::Missing,
        })
        .collect()
}

/// The path of `file` on the host. Inside Flatpak, a file from the file chooser portal is
/// in the document portal (`$XDG_RUNTIME_DIR/doc/<id>/<name>`), and the portal tells its
/// path on the host. `None` when the portal does not.
pub async fn host_path(file: &gio::File) -> Option<PathBuf> {
    let path = file.path()?;
    let mount = glib::user_runtime_dir().join("doc");
    let Some(id) = document_id(&path, &mount) else {
        return Some(path);
    };
    let bus = gio::bus_get_future(gio::BusType::Session).await.ok()?;
    let reply = bus
        .call_future(
            Some("org.freedesktop.portal.Documents"),
            "/org/freedesktop/portal/documents",
            "org.freedesktop.portal.Documents",
            "GetHostPaths",
            Some(&(vec![id],).to_variant()),
            glib::VariantTy::new("(a{say})").ok(),
            gio::DBusCallFlags::NONE,
            5000,
        )
        .await
        .ok()?;
    let (paths,) = reply.get::<(HashMap<String, Vec<u8>>,)>()?;
    let bytes = paths.get(id)?;
    let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    Some(PathBuf::from(OsStr::from_bytes(bytes)))
}

/// The document of a path in the document portal mounted at `mount`.
fn document_id<'a>(path: &'a Path, mount: &Path) -> Option<&'a str> {
    let mut inside = path.strip_prefix(mount).ok()?.components();
    let id = inside.next()?.as_os_str().to_str()?;
    inside.next().is_some().then_some(id)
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

    #[test]
    fn reads_one_state_per_program() {
        assert_eq!(
            parse_states("found\nmissing\nnoexec\n", 4),
            [
                ProgramState::Found,
                ProgramState::Missing,
                ProgramState::NotExecutable,
                ProgramState::Missing,
            ]
        );
    }

    #[test]
    fn finds_the_document_of_a_portal_path() {
        let mount = Path::new("/run/user/1000/doc");
        assert_eq!(
            document_id(Path::new("/run/user/1000/doc/ab12/nvim"), mount),
            Some("ab12")
        );
        assert_eq!(
            document_id(Path::new("/run/user/1000/doc/ab12"), mount),
            None
        );
        assert_eq!(document_id(Path::new("/usr/bin/nvim"), mount), None);
    }
}
