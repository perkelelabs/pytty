# On macOS, children start with posix_spawn, never with fork

Status: accepted.

The app has many threads. A fork copies only the calling thread, and the child then runs
the atfork handlers of libSystem with the library state of the other threads as it was
at that moment. On macOS the child was killed (SIGKILL) before `exec` when another
thread was in the initialization of a system library. Which library it was is not
recorded: the notes name libnotify and the CoreFoundation state of FSEvents as examples.
`pytty-pty` starts each terminal child with `posix_spawn` in a new session, which runs
no code of the app in the child. On macOS a small exec helper claims the controlling
terminal and then runs the program, because macOS runs the file actions of
`posix_spawn` before it starts the session.

## Considered Options

- `fork` through `std::process::Command` with `pre_exec` (the first implementation), or
  `forkpty`: the fault above. It depends on timing, so a test cannot exclude it.
- `posix_spawn` without a helper: works on Linux, where glibc starts the session before
  the file actions. On macOS the session has no controlling terminal, and Ctrl-C and
  job control do not reach the program.

## Consequences

- The macOS helper is a second executable in the app bundle, built by `build.rs` and
  signed with the app.
- A `std::process::Command` with `pre_exec` uses fork. Do not use `pre_exec` in code
  that runs on macOS.
- The rule does not apply to code that runs only on Linux. The Flatpak code starts
  `flatpak-spawn` with a fork (`pre_exec` in `crates/pytty-pty/src/flatpak.rs`).
