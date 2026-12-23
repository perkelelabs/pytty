//! Looks for programs on the host. Inside Flatpak, pytty does so with `flatpak-spawn --host`
//! (see docs/linux.md#packaging-and-flatpak), and a file from the file chooser portal has a
//! path in the document portal, not its path on the host.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use gtk::gio::prelude::*;
use gtk::{gio, glib};
use pytty_core::editors::ProgramState;

pub fn in_flatpak() -> bool {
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

/// Looks for `programs` on the host, as the start of a program there finds them.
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

/// Prints the desktop file of the default application for plain text when the file `$1` is
/// text and its own type has no default application. shared-mime-info gives
/// `text/x-shellscript` only the parent `application/x-executable`, so without an
/// application for scripts `xdg-open` fails for them (exit status 4).
const TEXT_APPLICATION: &str = r#"command -v gtk-launch >/dev/null || exit 0
type=$(xdg-mime query filetype "$1")
case $type in text/*) ;; *) exit 0 ;; esac
[ -n "$(xdg-mime query default "$type")" ] || xdg-mime query default text/plain"#;

/// The program and its arguments that open `path` on the host with its default application.
pub async fn open_command(path: &str) -> Vec<String> {
    let query = ["/bin/sh", "-c", TEXT_APPLICATION, "sh", path];
    let flags = gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE;
    let output = match subprocess(&query, flags) {
        Ok(process) => process.communicate_utf8_future(None).await.ok(),
        Err(_) => None,
    };
    let application = output.and_then(|(stdout, _)| stdout);
    open_argv(application.as_deref().unwrap_or_default(), path)
}

/// `application` is the output of [`TEXT_APPLICATION`].
fn open_argv(application: &str, path: &str) -> Vec<String> {
    match application.trim() {
        "" => vec!["xdg-open".to_owned(), path.to_owned()],
        id => vec!["gtk-launch".to_owned(), id.to_owned(), path.to_owned()],
    }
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
    fn opens_text_without_an_application_as_plain_text() {
        assert_eq!(open_argv("", "/a b.png"), ["xdg-open", "/a b.png"]);
        assert_eq!(
            open_argv("org.gnome.TextEditor.desktop\n", "/a b.sh"),
            ["gtk-launch", "org.gnome.TextEditor.desktop", "/a b.sh"]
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
