# A GNOME Shell extension places the hotkey window on GNOME Wayland

Status: accepted. ADR 0022 adds the terminal windows and replaces the UUID, the D-Bus names and
the contract. ADR 0027 lets the launch after a restart write the files of an installed
extension without a click.

On GNOME on Wayland an application cannot set the position of its window. pytty ships a
small GNOME Shell extension that runs in the compositor and moves only the hotkey window
of pytty, because each other method blurs the text, does not exist in Mutter or has a
side effect that blocks the use.

## Decision

- The extension (its UUID is in `apps/linux/gnome-shell-extension/metadata.json`) is a
  client of pytty. pytty is the D-Bus service: object `/com/perkelelabs/PyTTY/QuickTerminal`,
  interface `com.perkelelabs.PyTTY.QuickTerminal`, on the bus name that pytty has already. The
  Flatpak needs no new D-Bus permission and the extension needs no bus name.
- The extension moves a window only when the GTK application id, the window object path
  and the unique bus name are those of the pytty that owns the name.
- The files of the extension are in the pytty binary. pytty installs nothing without a
  click of the user in the preferences. The install writes the files to the extensions
  directory of the user and adds the UUID to `org.gnome.shell enabled-extensions`, in
  the Flatpak with a shell on the host.
- The extension does not change GNOME Shell code, makes no synchronous D-Bus call and
  guards each handler. For this reason there is no slide animation on GNOME.
- The frame rule is in the core (`hotkey_frame`). The JavaScript copy is checked against
  the shared table of cases.
- Without the extension, and on each other desktop, pytty sets only the shape of the
  window and the desktop chooses the position.

## Considered Options

- An XWayland window: Mutter 46 draws XWayland at scale 1, so the text is blurred on a
  screen with scale 1.5 or 2. The Flatpak would need the X11 socket.
- wlr-layer-shell: Mutter does not have it. pytty uses it on KDE, Sway and Hyprland.
- A portal or a D-Bus method of GNOME Shell: none places a window on GNOME 46 to 50.
- xdg-shell requests (positioner, transient parent, maximized, tiled, full screen on an
  output): each has a side effect that blocks the use.
- Publication on extensions.gnome.org: no logout after the install, but it needs an
  account and a review for each version. Not done.
- A change of GNOME Shell code to permit a slide: rejected, a fault there breaks the
  desktop session of the user.

## Consequences

- A new or updated extension loads only at the next login on Wayland. Each change of the
  extension costs the user one Update and one logout.
- The UUID, the D-Bus names and the contract version are an interface to files that stay
  on the machine of the user. They depend on the application id `com.perkelelabs.PyTTY`.
- Each GNOME release needs a check. `shell-version` lists a version only after a run or
  a read of the Shell source for that version.
