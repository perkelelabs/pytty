# Every pytty has a copy of the spaces and shows the same machines

Status: accepted. Changes ADR 0037: the spaces of a machine are the same in each pytty. Changes
ADR 0039: the web version is a part of pytty, not a program of its own.

A user has pytty on several computers and on a phone, and opens a tab on one of them to continue
on another. It works like a Proxmox cluster without the quorum: any member shows the same content,
and there is no server in the middle.

## Decision

- `tyttyy` keeps the processes of its machine and knows nothing of tabs and spaces.
- pytty keeps the spaces, tabs and splits. Each pytty of the user (a member) has a full copy of
  those of all machines. A tab is a reference: the name of a machine and the id of a session.
- Members send each other their changes. A change made without a network is merged later: a member
  never waits for another one and there is no quorum. Of two changes of one thing the last wins.
- A member that joins gets the address of one other member. It learns the rest from that one.
- pytty shows itself in a window, on a web page (`[web]`), or both. A computer without a screen runs
  the same pytty without a window. Which tab a window or a browser shows is its own and is not sent.
- Members and `tyttyy` answer only in the tailnet, and only the devices of the same Tailscale user.
- What a member hears never ends a program. The pytty where the user closes a tab ends its session;
  the others only remove the tab. A session that runs and has no tab gets one.

## Considered Options

- The spaces in `tyttyy`, one copy for each machine. Rejected: a process manager would know what a
  tab is, and the tabs of a machine that sleeps would be gone.
- A server that knows the members or the spaces. Rejected: each member can tell the others itself,
  and a server would be one more thing that can fail, needs trust and must be updated.
- `pytty-web` next to pytty. Rejected: two programs with a state of their own on one computer show
  different tabs.
- A quorum. Rejected: a laptop without a network must still open tabs. It is safe without one,
  because a tab is only a reference and each process is on one machine.

## Consequences

- Two devices that are never awake at the same time need a third that is. One member that always
  runs, such as one on a server, is enough.
- A device that gets in can do everything: a program on it can reach the sessions of the machine. One
  login often has many servers, so each machine has a list of the devices that get in. It is one file
  that `tyttyy listen` and pytty both read (`~/.config/tyttyy/devices`), not a key of `[cluster]`: a machine
  without pytty needs it too, and a copy that pytty writes for `tyttyy` could be old. Without the file
  nobody gets in: a machine that the user forgot must not be open to all his servers.
- The list is of the machine and is not sent to the members: else one of them could let a device in
  everywhere.
