# The extension also keeps the workspace and the order of the terminal windows

Status: accepted. Extends ADR 0022: new keys in contract 3, no new contract. ADR 0028 changes
it: the saved workspace applies only after a relaunch.

A restart of pytty (an update) closes each window and opens it again. Before this, a
restored window came back on the workspace in use, not minimized, and in the order in
which GTK mapped it. Only code in the compositor can read and set a workspace, so the
GNOME Shell extension (`VERSION` 5) now reports the workspace and the minimized state of
each terminal window, and puts a restored window on its workspace, minimized and in its
order before it shows.

## Decision

- `WindowFrame` gets `workspace` (the index; absent for a window on all workspaces),
  `all_workspaces` and `minimized`. The core saves them in the place that the report
  changes; `session.toml` has them as keys of a window. A window that is on all
  workspaces only because GNOME has workspaces only on the primary screen reports
  `all_workspaces` false.
- The core saves the windows in the order of their last focus. A target of a window that
  has not shown gets `workspace`, `all_workspaces`, `minimized`, and for a restored window
  `order` (its place in the file) and `focus` (the window that had the focus last). The
  extension applies the workspace (`change_workspace_by_index` with the append flag) and
  the minimized state before the first buffer, raises the restored windows of a workspace
  in their order at each map, and activates the `focus` window when it shows on the
  workspace in use. A target of a window that shows has none of these keys: pytty does
  not move a window between workspaces.
- pytty shows such a window with `gtk_widget_set_visible`, not `gtk_window_present`, when
  the extension has `VERSION` 5 or later: the XDG activation of `present` takes GNOME to
  the workspace of the window, unminimizes it and raises it (spike S6 of issue #43).
- A window that is minimized or on another workspace does not map. The extension places
  it at its first size and confirms it with no map.
- A new signal `Restarting` (pytty to the extension) comes before the windows close. The
  extension calls `Main.wm.keepWorkspaceAlive` for 10 s for each workspace with a
  terminal window, so that dynamic workspaces do not go away and the saved numbers stay
  correct.

## Considered Options

- Contract 4. Rejected: a new contract makes an extension of `VERSION` 4 useless until
  the next login. With new keys an old extension ignores them and the new signal, and
  places the windows as before; only the workspace and the order are lost until the
  user logs in again.
- The workspace as a name, or as the windows that share it. Rejected: GNOME workspaces
  have no names, and a group needs the same numbers to come back in the same order. The
  index with `keepWorkspaceAlive` is correct for a restart; after a logout GNOME starts
  with new workspaces, and the append flag adds the missing ones at the end.

## Consequences

- Mutter adds one workspace when the index is not there, not all the workspaces up to
  it, and GNOME removes the empty ones between. A window saved on workspace 3 of 4 can
  come back on workspace 1 after a login.
- `keepWorkspaceAlive` keeps a workspace for 10 s from `Restarting`. A restart that takes
  longer loses the empty workspaces, as before.
- The keys stay in `session.toml` when the extension goes: `forget_screens` forgets the
  workspace and keeps the minimized state, which a frontend can also give on another
  desktop (`PlaceReport::Minimized`).
