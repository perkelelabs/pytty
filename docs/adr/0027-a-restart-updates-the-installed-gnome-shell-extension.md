# A restart updates the installed GNOME Shell extension

Status: accepted. Changes ADR 0005: one write without a click of the user.

ADR 0005 lets kukka write the files of its GNOME Shell extension only after a click in the
preferences. Each new build then costs the user a click on Update and a logout. The
launch after "Relaunch to Update" now writes the files of an installed extension by
itself, because the user started the restart to get the new build, and the extension is
part of the build.

## Decision

- Only the new launch after "Relaunch to Update" writes (the restart flag of
  `session.toml`, `Workspace::restarted`). The old app cannot: its binary has the old
  files. A launch that does not follow a restart writes
  nothing, as before.
- It writes only when the extension is installed and its files are not the files in the
  binary, also when the binary has a lower `VERSION`. It writes on a worker thread through
  the programs of the host, as the Update button does. A failure is only logged; the
  preferences row then shows Update.
- It does not change `enabled-extensions` or `disabled-extensions`: a turned-off
  extension gets the new files and stays off. An extension that is not installed is not
  installed: the notice of a newer build recommends it on a second line with a button
  "Show", which opens the row in the preferences.
- GNOME Shell loads the new files only at the next login, so a row below the notice tells
  the user to log out and log in again. It shows while the active extension has a lower
  `VERSION` than the binary and the files on disk are the files of the binary, until the
  login or its "Dismiss". "Dismiss" writes the `VERSION` of the binary to the state file
  `extension-reminder-declined`.

## Considered Options

- Keep the click (ADR 0005 as it was): the user who installed the extension runs an
  old extension with a new kukka until a click that the user must remember.
- Write at each start when the files differ: also a start of an older kukka would write
  its older files, and a user who wants other files (`just ext-install` from another tree)
  would lose them at each start.
- Install the extension at the restart when it is not installed: that turns on code in
  the compositor without a click of the user.

## Consequences

- The running GNOME Shell keeps the old extension until the login. The restart of this
  run places the windows with it, so the places come back only as far as the old
  extension can (an extension older than `VERSION` 5 gives no workspaces and no order).
- A development build that changes the files but not `VERSION` gives no reminder: kukka
  sees only the `version` of the `Hello` of the running extension.
