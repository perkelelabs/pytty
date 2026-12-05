# A resumed program starts through the command of its pane, after one key

Status: accepted.

A program can tell kukka how to start it again (OSC 7577, the Program Resume Protocol).
When the program is gone at the next launch, the pane shows one line from kukka: "nvim
notes.md was open here. Press Enter to start it again, or another key for a shell." Enter
starts the program with its arguments as data through the command that kukka started in
the pane before. The specification forbids a terminal to make shell text from an
argument, and users trust a program that comes back as they ask for it, so this is hard
to change later.

## Decision

- The arguments are never shell text. A pane whose command was zsh, bash, sh or dash
  starts that program again with the options it had, `-l` when kukka started it as a
  login shell, `-i` (so the same startup files run and set `PATH`) and `-c` with a fixed
  script: zsh `exec command -- "$@"`, the others `exec "$@"`. The reported arguments are
  the positional parameters. `command` and `exec` make sure that a function, an alias or
  a builtin with the name of the program does not run.
- kukka saves the command it started in each pane (program, arguments, login form) with
  the pane and does not guess. When that command is another shell (fish, nushell,
  PowerShell, cmd) or not a shell, the reported program is the first process of the pane.
- The line is kukka's text in the terminal of the pane: the waiting pane has no process.
  Keys go to the core as always, so no frontend needs new UI. A shortcut still runs its
  action.
- `restore.programs = "trusted"` starts a program of `restore.trusted_programs` without
  the line. `"off"` gives no pane a token.
- When the resumed program ends, the pane starts its usual shell in its place (as in
  ADR 0007).
- A prompt mark (OSC 133) never removes a record. It only makes kukka look whether the
  owner of each record still runs.

## Considered Options

- Type the quoted command at the first prompt of the new shell and let the user press
  Enter (the first answer to this question): typed text is shell text, the quoting of
  `cmd.exe` cannot hold every argument, a function named like the program runs instead of
  it, and a prompt mark has no token, so a line that kukka typed could reach a program
  that a startup file started.
- A banner with buttons and a file that the shell integration reads (Tecolot): no shell
  text, but a banner in three frontends, a change in five shell scripts and nothing for a
  shell without integration.
- Start the program as the first process with the environment of the app: no startup
  files, so on macOS a program of Homebrew is not found.

## Consequences

- The program is not a job of the shell: Ctrl+Z cannot stop it to a shell, and hooks
  of the prompt (direnv) do not run before it.
- The pane gets a new pane id when the program starts and again when its shell starts.
- A record is saved only at quit. After a crash or a power loss there is nothing to
  resume; at launch kukka removes the records from `session.toml`, so a program that
  crashed kukka does not start again.
