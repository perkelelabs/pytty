# A command of the config that cannot run gives its place to the login shell

Status: accepted. Enter no longer starts a held program again; only Ctrl+D acts on it.

A bad `terminal.command` or profile `command` closed the last window and ended the app
with no message. A pane whose config command cannot start, or ends less than 3 seconds
after its start with no input sent to it, now stays: the login shell runs in its place,
below the old output, with a notice.

## Decision

- Input decides before time: a program that got input ended because the user ended it.
  The exit status does not decide.
- The login shell runs in a new pane with a new pane id at the same place. A frontend
  keeps one session for each pane id, so the session of an id cannot change.
- A login shell that ends at once stays held (Enter starts it again, Ctrl+D closes).
- A command that a caller gives in `SpawnOptions::command` keeps the old behaviour.

## Considered Options

- A profile option close / restart / hold (GNOME Terminal): no answer for the first
  start with a bad command.
- A warning for a session shorter than 3 seconds (iTerm2): the session still closes.
- Keep the pane when the status is not 0 (Windows Terminal): `exit` returns the status
  of the last command, and a command such as `true` ends with 0.
- A check at config load only: the program can go away after the load.

## Consequences

- `close_on_exit = true` does not close such a pane.
- A pane id can change while its place in the tab stays.
