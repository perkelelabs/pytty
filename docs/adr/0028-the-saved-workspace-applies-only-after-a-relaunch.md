# The saved workspace of a window applies only after a relaunch

Status: accepted. Changes ADR 0026 for the workspace of a restored window.

ADR 0026 puts each restored window back on its saved workspace at each launch. GNOME
removes a dynamic workspace when its last window closes, and the later workspaces then get
lower numbers. Only a relaunch keeps the numbers (`Restarting`). After a quit the saved
numbers can name the wrong workspace, and a window can open on a workspace that the user
does not see. Now the core gives the saved workspace only when `session.toml` has the
restart flag; after a quit and a launch each window opens on the workspace in use.

## Decision

- `workspace` applies only after a relaunch, also in `[windows.away]`.
- `all_workspaces`, `minimized` and the order of the windows apply at each launch: the
  renumbering does not change them.
- The file keeps the workspace after a quit too, so that the next relaunch has it.

## Considered Options

- Keep the workspace at each launch (ADR 0026). Rejected: after a quit in the same GNOME
  session a window can come back on the workspace of another program, and after a login a
  window can open on a workspace that is not in use, with no focus. A second click on the
  icon then opens one more window.
- A `Restarting` signal also at a normal quit. Rejected: the workspaces then stay only for
  10 s, and a normal quit has no next launch that comes in that time.

## Consequences

- A user who puts pytty windows on several workspaces finds all of them on one workspace
  after a quit and a launch. The window order, the minimized state and the places stay.
