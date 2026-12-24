# Each machine has its own spaces, and the machine on screen is that of the space on screen

Status: accepted. Extends ADR 0030 with a level above the space. ADR 0038 moves a tab to another
machine.

A pane can run on another machine through `tyttyy` (`[[hosts]]`). A program cannot move from
one machine to another, but the user moves tabs between spaces all the time, because the
spaces are lists of priority. So the machine is a level above the space: a space belongs to
one machine, all its new tabs start there, and the spaces list shows the spaces of one
machine.

## Decision

- `Space` has the machine (`None`: this computer). The window has no "selected machine": the
  machine on screen is that of the active space. A jump to a pane (agents list, notification,
  palette) changes the machine with no extra step.
- `WindowLayout::spaces` stays one flat list. The numbers, the order, `next_space` and
  `move_space` count only the spaces of the same machine.
- A tab does not move to a space of another machine (`Unavailable::OtherMachine`).
- A new tab, split, space or window starts on the machine on screen. A request with a command
  or a directory and no host starts on this computer, because the program that sends it means
  its own files. It goes to a space of this computer.
- When a machine does not answer, no terminal opens. A terminal of this computer in its place
  would look like one of the machine.
- Each level selects what the next one shows: the machine the spaces, and the space the
  agents (`[sidebar] agents_scope = "space"`). The symbols of the machines and of the spaces
  show where an agent that is not in the list needs the user, and First Agent by Priority
  goes to it.
- Only a frontend that calls `Workspace::set_shows_machines` has spaces of other machines
  (Linux). On the others, `pytty new-tab --host` makes a tab in any space, as before.

## Considered Options

- A default machine for new tabs as a setting. Rejected: nothing in the window shows where a
  new tab starts, and one space gets tabs of two machines.
- A default machine for each space. Rejected: the user drags tabs between spaces, and then
  the machine of a tab and that of its space are different.
- A window for each machine. Rejected: the sidebar of one window must show what needs
  the user on all machines.

## Consequences

- `session.toml` has the key `machine` in `[[windows.spaces]]`, and a window with one space
  of another machine writes `spaces` too. An older pytty ignores the key, and shows the
  spaces of all machines in one list.
- A machine that is not in the config any more stays in the list while it has a space.
