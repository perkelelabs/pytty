# Navigation mode is a mode of the core

Status: accepted.

Navigation mode (`navigate_sidebar`) lets the keyboard select a space or an agent pane in
the sidebar of a window. The mode is in the core, as copy mode is: the core keeps the
selection and gets the keys of the mode in `Workspace::key` before the program does. The
sidebar of the frontend never gets the keyboard focus. The reason: one behaviour on three
platforms, and `CLAUDE.md` says that the frontends stay thin.

## Decision

- The core keeps the selection (`Workspace::sidebar_navigation`), the keys of the mode, the
  setting `[sidebar] navigation_follows`, the return to the first pane at Esc, and the
  pause of the focus history while the selection moves through panes.
- The keyboard focus stays in the terminal. The frontend sends each key to
  `Workspace::key` while the mode is on (`Workspace::key_is_bound`), and the core sends
  `WorkspaceEvent::SidebarNavigation` when the selection changes.
- The frontend draws the selection. It also tells the selection to the screen reader,
  because a screen reader does not read the selection of a list that has no keyboard focus.

## Considered Options

- Give the keyboard focus to the native sidebar list. The platform then gives the
  accessibility of the list. Rejected: each frontend would write the rules of the mode
  again (the keys, the setting that follows the selection, the return to the first pane,
  the panes that the focus history must not record), and the core would need a "do not
  record" call for each of them.

## Consequences

- A screen reader hears the selection only from the announcement of the frontend, not
  from the list. Each frontend must make this announcement.
- The keys of the mode are fixed in the core. A setting for them, as herdr has
  (`navigate_workspace_up`), is a change of the core only.
