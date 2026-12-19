# In the Flatpak, an agent on the host runs the terminals

Status: accepted. ADR 0021 adds the questions about paths.

A shell inside the Flatpak sandbox does not see the programs, the process ids and the
working directories of the host. Inside Flatpak, `pytty-pty` starts `pytty-host-agent`
on the host one time with `flatpak-spawn --host`. The agent opens each PTY, starts each
shell and sends the PTY file descriptor back, and it answers the questions about host
processes (foreground process, working directory, login shell, exit status). The agent
is a static musl binary, so it needs no loader and no library of the host.

## Considered Options

- Run the shells in the sandbox: kept as the fallback when the agent cannot start.
- One `HostCommand` call (the D-Bus API behind `flatpak-spawn --host`) for each shell,
  with a PTY that the sandbox opens, as Ghostty and Tilix do: the call gives a
  controlling terminal, the host pid, signals and the exit status. But the sandbox
  cannot read `/proc` of the host, so each question about the foreground process or the
  working directory is one more process on the host. Tilix ships a helper on the host
  for these questions. The systemd scope of each pane also needs code on the host before
  `exec`. `pytty-pty` would need a D-Bus client.
- The `flatpak-spawn` program for each shell: it opens no PTY and does not pass a
  resize on.
- A glibc agent with old symbol versions (`libc-compat` of Ptyxis): does not run on
  hosts with musl or without the standard loader (Alpine, postmarketOS, NixOS; Ptyxis
  runs its agent in the sandbox there) and has symbol versions for x86_64 only.
- A glibc agent from the Flatpak runtime: the glibc of the runtime is newer than the
  glibc of many hosts, and the agent runs outside the sandbox.

## Consequences

- The Flatpak needs the permission `--talk-name=org.freedesktop.Flatpak`, which lets the
  app run each program on the host. The GNOME shortcut code and the install of the GNOME
  Shell extension use the same permission.
- The build has a second target with a pinned musl `rust-std`, which must match the
  rustc of the Flatpak SDK extension.
- musl does not load NSS modules. Without `SHELL` in its environment, the agent finds
  the login shell only in `/etc/passwd`.
- The agent is one process for all panes. Its environment is the environment of the
  Flatpak session helper, not the environment of the app.
