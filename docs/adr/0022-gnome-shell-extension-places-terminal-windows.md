# The GNOME Shell extension places the terminal windows, each with a home place

Status: accepted. Changes ADR 0005: the extension also places the terminal windows, and it
has a new UUID and new D-Bus names. Changes ADR 0001: the height and the width are in
contract 3. ADR 0026 adds the workspace, the minimized state and the order of the windows
to contract 3.

On GNOME on Wayland a window of pytty opened on the screen with the pointer, GNOME made
its size fit that screen and maximized a large window, so a restored window came back
with another size on another screen. The core now decides the screen, the size and the
position of each terminal window, and the GNOME Shell extension applies the decision,
because only code in the compositor can move a window or undo a maximize.

## Decision

- A terminal window has a home place and a temporary place: each a screen, a position on
  it, a size and a state. The session file has the two. The home place changes only while
  its screen is connected, whoever moves the window. While that screen is not connected,
  each change is a change of the temporary place. No code finds out who moved a window.
- A restored window opens at its home place. When the home screen is not connected, it
  opens at its temporary place, or with the default size on the screen with the pointer,
  centred with a cascade. A new window opens in that last way, and that place is its
  home. A frame is never larger than the work area, and a frame that was made smaller to
  fit does not change a saved home place.
- At each change of the monitors or of a work area, and when the extension starts or
  comes back, each window whose home screen is connected goes to its home place. A
  window that is there does not move, and a window that the user has in a grab does not
  move. So a window jumps home when its home screen connects, and what GNOME changes at
  such a moment is not saved. When the home screen disconnects, GNOME moves the window,
  and pytty does nothing.
- A place with a screen changes only by a report of the extension. While the extension
  is not active (the lock screen), the saved places do not change: the size from GTK and
  the screens from GDK have no common order. The state file
  `~/.local/state/pytty/gnome-extension` has the contract of the last greeting. When
  pytty starts on GNOME on Wayland with no such file and no greeting, and at each start
  on another desktop, the core forgets the screens of the saved places, and pytty saves
  sizes as it did before this decision.
- `restore.window_frame = "default"` makes each restored window a new window that keeps
  its state.
- A saved position is relative to its screen. The identity of a screen is its EDID vendor
  and product, then its serial, its origin in the arrangement and its connector. The
  connector alone is not an identity: a dock gives the same monitor a new connector. The
  core is the only part that compares identities. A target names the present connector,
  and the extension finds the Mutter monitor by the connector only: a GDK index is not a
  Mutter index.
- The rules are in the core (`window_placement`). pytty sets the size and the state of a
  window. The extension moves a window only when pytty gives it a target, and applies a
  target one time. It changes a size only to correct what GNOME changed. It needs no
  font. The two geometry rules that need the work area (fit, centred with a cascade) have
  a JavaScript copy, checked against the shared table of cases, as the hotkey frame.
- The extension moves a window that shows with `move_frame` and `move_resize_frame` with
  `user_op` true. For a window in the maximized or the full screen state it ends the
  state, moves the window and makes the state of the target, each step with a skipped
  effect, also when the window has that state on another screen. `move_to_monitor` is
  only for a maximized window before its first buffer. For full screen at the opening
  pytty asks GTK for the monitor (`fullscreen_on_monitor`).
- At a change of the monitors or of a work area the extension holds its reports. It reads
  the new state of the monitors, sends the list of the connected screens, and then the
  reports. Mutter moves the windows before it sends the signal, so pytty files a move
  that GNOME made at a disconnect under the temporary place, and ignores it for a window
  that goes home: pytty ignores each report of a window while its target waits. The
  extension confirms a target when the window has stayed at the frame and in the state of
  the target for 100 ms, and places it again, at most 3 times, when GNOME moves it back
  (GTK can take an older configure late); else it confirms after 500 ms.
- pytty shows a new terminal window after the extension says that it has the target, at
  most 250 ms after the activation at a cold start and at most 100 ms for a later window.
  It waits only while the extension is active or the state file says that it was there.
  At the limit the window shows, and while the extension is active it keeps its target:
  the extension then moves the window that shows. D-Bus and Wayland have no common order,
  and a target that comes after the window shows makes a visible jump.
- The extension has the UUID `pytty@perkelelabs.com` and the name "PyTTY Terminal
  Extensions". pytty serves one object `/com/perkelelabs/PyTTY/ShellExtension` with the
  interface `com.perkelelabs.PyTTY.ShellExtension` at contract 3, for the hotkey window and the
  terminal windows. The object of ADR 0005 and its contracts 1 and 2 are gone. There is
  no migration: pytty does not know the old UUID.
- The trust rule of ADR 0005 applies to each window that pytty lists.

## Considered Options

- One saved place for each window: after a quit with the dock away, the place on the
  laptop screen was the saved place, and the window did not come back to the large
  screen.
- A saved place for each set of connected screens: more data and more cases, and a new
  set of screens has no place.
- A rule that tells a move of the user from a move of GNOME: GNOME gives no such
  information, and another extension also moves windows.
- No jump when the home screen connects, only at the next start: the user wants the
  windows back at once.
- A target only when the home screen connects: a screen that connects with a low
  resolution first left the window small, and the smaller size became the home place.
- The size from GTK while the extension is away: a screen that sleeps behind the lock
  screen made the home size smaller.
- Keep the places with a screen on a desktop without the extension: no report comes
  there, so pytty would never save a size again.
- Cancel the target of a window that shows at the limit of the wait: the extension then
  reports the place that GNOME chose, and that place becomes the home place.
- `move_frame` with `user_op` false: Mutter keeps the screen where the window was made as
  its preferred screen, and moves the window back there at the next change of the
  monitors.
- `move_to_monitor` for a window that shows: GNOME plays a copy of its size change
  animation; with a skipped effect Mutter chooses the position, not the frame of the
  target; and a maximized window goes back at the next change of the monitors.
- xdg session management (Mutter 48 and later, GTK 4.22): not in GNOME 46 and 47, and the
  protocol is not stable.
- The `configure` signal of `MetaWindow` (Mutter 48 and later): it sets the first frame
  with no correction, but 46 and 47 do not have it, and two paths need two sets of tests.
- The extension decides from the saved data: the rules would be in JavaScript, and the
  other desktops and platforms would not have them.
- GDK as the source of the screens: it has no common order with the reports of the
  extension, and it has no serial.
- A second D-Bus interface for the terminal windows, with the object of ADR 0005 kept at
  contract 2: two versions and two greetings, and an old extension that is still
  installed would place the hotkey window at the same time as the new one.
- The old UUID with new files: no removal by the user, but the name of the UUID says
  "hotkey window". With one user, the removal costs one command.
- Code in pytty that removes the old extension: code for one user that stays in pytty for
  each later version.
- The connector as the identity of a screen: wrong after a dock gives a new number.
- A window exactly in the centre: each new window covers the one before.

## Consequences

- A window jumps when its home screen connects, also when the user arranged it on another
  screen meanwhile. A window that the user wants to keep on the laptop screen must be
  moved there while its home screen is connected.
- A window that the user moved or sized while the extension was away goes back to its
  home place when the extension comes back. A quit in that time saves the places that
  the extension reported last.
- Two starts in a row without the extension on GNOME, or one start on another desktop,
  lose the home places: the core forgets their screens.
- A window that the user has in a grab does not jump. The place where the user drops it
  is filed as each other move.
- A move by a key in the same turn of the main loop as a change of the monitors is not
  saved: the window goes back to its earlier home place. A program that answers a new
  size later than 500 ms after a change can make that size the home size.
- An extension with the old UUID that is still installed finds no object and does
  nothing. The user removes it with `just ext-uninstall hotkey-window@pytty.dev`, installs
  the new one from the preferences and logs in again. The consequence of ADR 0001 about an
  extension of contract 1 does not apply to it.
- A window that opens with another frame than its target (GNOME changed its size or
  maximizes it, or GTK draws it at another scale first) stays invisible until the frame
  is right, at most 500 ms, and shows with no open animation.
- pytty shows a window some milliseconds later while the extension is active. When the
  extension went away since the last run, one start waits for the limit. A window that
  shows at the limit while the extension is active jumps to its target.
- On other desktops and without the extension, the desktop places the windows and pytty
  sets the size and the state. macOS and Windows keep one place for each window.
- Mutter also brings a window back to a preferred screen, by the connector in 46 and 47
  and by the EDID from 48. The extension sets that screen when it moves a window
  (`user_op` true), so the two agree.
- Mutter 49 changed the functions that maximize a window and the time of its automatic
  maximize. The extension has code for the two forms. Each GNOME release needs the check
  of ADR 0005 for the functions of the terminal windows too.
