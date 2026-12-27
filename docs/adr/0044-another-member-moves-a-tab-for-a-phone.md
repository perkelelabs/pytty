# Another member moves a tab for a phone

Status: accepted. Extends ADR 0038 and ADR 0041.

A phone cannot start programs, so it has no move command (ADR 0038), and no tab with an agent could move from it. The
command, with its paths and its access to both machines, is in the config of a computer of the user. So a member of the
cluster that has a command does the move when another member asks, and that member is told how it ended.

## Considered Options

- The move command on the machine of the tab, started through `tyttyy`. Rejected: that machine often does not have the
  command or the access to the other one, and `tyttyy` would run programs that the user did not start in a terminal.
- A copy of the commands in the shared state. Rejected: a command is one of a computer, and a member would run commands that
  another one wrote.

## Consequences

- A member can start the move command of another one. It gives no new right: a member can type in each terminal already.
- The question before the move is asked where the user is, not on the computer that does it.
- A computer with a move command must be awake for a move from the phone.
