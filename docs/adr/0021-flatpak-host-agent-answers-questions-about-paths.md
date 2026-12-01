# In the Flatpak, the host agent answers questions about paths

Status: accepted. Extends ADR 0018.

A path in a terminal is a link only when it exists, and the sandbox of the Flatpak does
not have the files of the host. Thus `kukka-pty` asks the host agent if a path is missing,
a file or a folder (`PathKind`). The core asks on the UI thread while the pointer moves, so
it waits for 100 ms at most. Without an answer the text is not a link, and the core keeps
each answer for one second.

## Considered Options

- The permission `--filesystem=host:ro`: the sandbox gets all files of the user, and
  `/tmp`, `/usr` and `/etc` stay those of the sandbox, thus a path there gets a wrong
  answer.
- `flatpak-spawn --host` with `test` for each path: a new process on the host while the
  pointer moves.
- A lookup off the UI thread, which underlines the link when the answer comes: hover and
  click need a state for a link that is not known yet. The agent usually answers in less
  than 0.1 ms, so only a slow disk gets a benefit.

## Consequences

- The requests of a client run one after the other in the agent. A path lookup has a
  thread of its own, because a disk that hangs must not stop a new pane. At most 8 lookups
  run at one time, and the agent refuses the next one.
- There is no fallback to the file system of the sandbox while an agent runs. When the
  agent cannot start, the terminals run in the sandbox (ADR 0018), and then the files of
  the sandbox are the correct ones.
- Code that asks for a path of the terminal uses `kukka_pty::path_kind`, not `std::fs`.
