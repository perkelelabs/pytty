//! Shows a folder, or a file selected in its folder, in the file manager of the desktop: the
//! D-Bus service `org.freedesktop.FileManager1` (GNOME Files, Dolphin, Nemo, Thunar...). It runs
//! on the host, also when pytty is in the sandbox of the Flatpak.

use std::path::Path;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

const SERVICE: &str = "org.freedesktop.FileManager1";
const OBJECT: &str = "/org/freedesktop/FileManager1";

/// Why the file manager shows nothing.
pub enum Problem {
    /// The desktop has no such service, or cannot start it.
    NoService,
    /// The reason of the service.
    Failed(String),
}

/// Shows the folder `path` (`directory`), or the folder of the file `path` with the file
/// selected.
pub async fn show(path: &Path, directory: bool) -> Result<(), Problem> {
    let uri = glib::filename_to_uri(path, None)
        .map_err(|err| Problem::Failed(err.message().to_owned()))?;
    let bus = gio::bus_get_future(gio::BusType::Session)
        .await
        .map_err(|_| Problem::NoService)?;
    let method = if directory {
        "ShowFolders"
    } else {
        "ShowItems"
    };
    let parameters = (vec![uri.as_str()], startup_id()).to_variant();
    bus.call_future(
        Some(SERVICE),
        OBJECT,
        SERVICE,
        method,
        Some(&parameters),
        None,
        gio::DBusCallFlags::NONE,
        -1,
    )
    .await
    .map(|_| ())
    .map_err(|err| problem(&err))
}

/// The activation token with which the desktop lets the file manager take the focus.
fn startup_id() -> String {
    gdk::Display::default()
        .and_then(|display| {
            display
                .app_launch_context()
                .startup_notify_id(None::<&gio::AppInfo>, &[])
        })
        .map_or_else(String::new, String::from)
}

fn problem(err: &glib::Error) -> Problem {
    use gio::DBusError as E;
    match err.kind::<E>() {
        Some(
            E::ServiceUnknown
            | E::NameHasNoOwner
            | E::SpawnExecFailed
            | E::SpawnForkFailed
            | E::SpawnChildExited
            | E::SpawnChildSignaled
            | E::SpawnFailed
            | E::SpawnSetupFailed
            | E::SpawnConfigInvalid
            | E::SpawnServiceInvalid
            | E::SpawnServiceNotFound
            | E::SpawnPermissionsInvalid
            | E::SpawnFileInvalid
            | E::SpawnNoMemory,
        ) => Problem::NoService,
        _ => Problem::Failed(reason(err.message()).to_owned()),
    }
}

/// The text of a D-Bus error without the name of the error (`GDBus.Error:<name>: <text>`).
fn reason(message: &str) -> &str {
    match message.strip_prefix("GDBus.Error:") {
        Some(error) => error.split_once(": ").map_or(error, |(_, text)| text),
        None => message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reason_has_no_error_name() {
        assert_eq!(
            reason("GDBus.Error:org.freedesktop.DBus.Error.Failed: The folder: locked"),
            "The folder: locked"
        );
        assert_eq!(reason("Timeout was reached"), "Timeout was reached");
    }
}
