# The pty daemon replaces itself with exec

Status: accepted.

A pty daemon lives as long as one of its programs lives, so an old daemon with its faults
and its missing requests can stay for weeks after an update. At each launch, before the
first attach, the app asks the daemon to change to the daemon file of the app's build
(`Upgrade`, protocol 1.7). The daemon writes its sessions into a memory file, keeps the
PTY masters, the listening socket and the lock open, and runs `exec` on the new file. The
process id stays, so the daemon stays the parent of each program and gets each exit
status.

## Decision

- The daemon compares the device and inode of its own file (`/proc/self/exe`) with those
  of the requested file. The same file gives the reply `current`. It does not compare
  versions: the rule is "run the daemon file of the app that uses me", and the check
  below makes each direction safe.
- It refuses while another client is connected or a session is attached. The app asks
  before its first attach, when it is the one client.
- Freeze: no connection is accepted (a client that connects waits in the queue of the
  socket for the new image), each drain stops and gives its ring, and nothing reaps a
  child, so no exit status goes to a thread that the `exec` ends.
- The new binary checks the state first: `program --ptyd --resume-check` with the
  memory file as its standard input must print `resume-ok` and exit with 0, within 2 s.
  A binary older than this feature ignores the argument, so the exit status alone does
  not tell. When the check or the `exec` fails, the drains start again with their rings
  and nothing is lost.
- The new image (`--resume-fd N`) takes the lock and the socket from the state, makes
  each session again (the child from its pid, a drain that starts with the saved ring,
  the snapshot, the modes), and reaps the programs that were hung up and not gone yet.
- The state format (`kukka-pty`'s `remote/state.rs`) is a contract of its own, beside the
  wire protocol and `session.toml`: a daemon reads each format from 1 to its own and
  refuses a newer one. The layout of `Upgrade` never changes, so that a client of a later
  major version can still send it to a 1.7 daemon.
- macOS: the daemon refuses `Upgrade` until the `posix_spawn` form of the `exec`
  (`POSIX_SPAWN_SETEXEC`) is in place; the app goes on with the old daemon.

## Considered Options

- A small parent that never changes, with the daemon as its child: the parent must start
  the programs, so it has the code that changes most (the spawn rules, the scope
  launcher). Today's daemon is that small parent already.
- Hand the masters to a new daemon process with `SCM_RIGHTS`: the new process is not the
  parent, so exit statuses are lost and panes close only when a poll sees that the pid
  is gone. Two processes need the lock and the scope at the same time.
- A subreaper (`PR_SET_CHILD_SUBREAPER`): orphans go to an ancestor of the process that
  died, and a daemon that starts later is not an ancestor. macOS has none.
- The old app asks at its quit: it must guess the path of the new build, and a start by
  hand never replaces the daemon.

## Consequences

- A new binary that passes the check and then fails after the `exec` takes all sessions
  with it: the masters close and the programs get a hang-up. The check reads the same
  bytes, and the new image drops single sessions that it cannot make again, not the
  table.
- The rings and the snapshots are in the memory of the daemon four times while it writes
  the state (the frozen rings and the snapshots of the sessions, the state, its encoded
  bytes, the memory file), and three times through the check and the `exec`. The check
  process reads and decodes the state: two more copies. All of them count in the control
  group of the daemon. Example: 20 sessions with a full ring of 4 MiB are a peak of about
  320 MiB in the daemon and 160 MiB in the check.
- A daemon older than protocol 1.7 answers `Upgrade` with "unknown request" (the app does
  not send it to one that said an older minor version in its hello) and stays until its
  last program ends. `kukka doctor` and the log say so; the app shows nothing.
