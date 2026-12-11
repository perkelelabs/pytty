# The agents list shows programs by their name and their reported status

Status: accepted. ADR 0034 extends it: on macOS a name of the list also matches the name
that started the program (`argv[0]`), and `antigravity` is in the default list.

The agents list shows the panes of coding agents, so that the user can go from one agent pane
to the next. kukka finds such a pane from the name of its foreground program
(`[sidebar] agent_programs`, by default `claude`, `codex`, `agy`, `pi`, `opencode`) or from a
status that a program in the pane reports (OSC 7501 or OSC 21337, while the status exists).
kukka does not read the screen and does not install hooks into the agent programs.

## Decision

- An agent pane: its foreground program has a name of the list, or a program in it has an
  OSC 7501 record or an OSC 21337 status. OSC 9;4 progress alone does not make an agent
  pane, because each program can send it, a build tool too.
- The state of a row comes only from the reports: the groups of the activity list
  (OSC 7501 and OSC 9;4), plus `idle` (an OSC 7501 `idle` record) and `unknown`. A pane
  that only has a name of the list, or only an OSC 21337 status, has the state `unknown`.
- The rule "No AI features" of `CLAUDE.md` forbids content that kukka makes with a model.
  A list of programs by their name and by what they report about themselves is not such
  content: kukka sends nothing to a model and makes no text with one. So the agents list is
  permitted. Petrus Repo, who ordered this work, made this reading on 2026-12-09. The owner
  of the repository has not confirmed it yet.
- kukka does not change the agent programs. The documentation gives an example of a hook
  that sends OSC 7501; the user installs it.

## Considered Options

- Read the screen of the pane to find the state (a permission question, a spinner).
  Rejected: the text of each agent program changes with each release, a wrong match shows
  a wrong state, and Petrus Repo decided against it.
- Install hooks into the agent programs (for example Claude Code hooks) at the first start.
  Rejected: kukka would write into the configuration of other programs, and a hook of kukka
  would break when the program changes its hook format.
- A list of programs only, with no reports. Rejected: a program in ssh, tmux or a wrapper
  has the name of that program, and a report is the only way for such an agent program to show.

## Consequences

- The name is the name of the foreground process, with its limits. Linux keeps only the
  first 15 characters (`/proc/<pid>/comm`), so a longer name never matches there. A program
  that node runs has the name `node`, unless it sets its process title. On Windows the name
  is the direct child of the shell, so a program that the shell starts through a `.cmd`
  file has the name `cmd.exe`. A tmux pane has no local process. An agent program in
  ssh, tmux, herdr or a wrapper shows only through a report.
- No event tells kukka that the foreground program changed. A worker thread reads the names
  at events (OSC 133 marks, a title, a status) and every two seconds for the panes with no
  shell integration or with a running command. So a new agent pane can show up to two
  seconds late.
- An agent program that reports no state by itself has the state `unknown` until the user
  adds a hook, so the `priority` order needs hooks for such agent programs.
