# On macOS a program has the name of its file and the name that started it

Status: accepted. Extends ADR-0031 for the names of the programs on macOS.

On macOS `proc_name` gives the file that the kernel ran after it resolved the symlinks, and
it stays `node` when a program that node runs sets its title, so common installs of agent
programs did not match `[sidebar] agent_programs`. On macOS a name of the config
(`agent_programs`, `[restore] skip`) now matches when it is the `proc_name` or the name in
`argv[0]` (`KERN_PROCARGS2`, `ProcessInfo::names`; the last part when `argv[0]` is a path,
else all of it, because a title can have a `/` in its text), and `antigravity` is in the
default list.

## Considered Options

- Replace the name with the name of `argv[0]`, as Linux has it in `/proc/<pid>/comm`.
  Rejected: the parent gives `argv[0]`: `-zsh` for a login shell, `vi` for `vim`, any text
  as a title. The close prompt, `session.jobName` and the `command` of the profile rules
  would change for each program.
- Read `argv[0]` in each `foreground_process`. Rejected: most callers are on the UI thread
  and need only the pid or one name. `names()` asks the system only where a name of the
  config is matched: the worker of the agents list and the save of the session.
- Do the same on Linux. Not needed: `comm` keeps the name of the symlink that the shell ran
  and the title that node sets (`prctl(PR_SET_NAME)`), as a check in `fedora:44` showed.

## Consequences

- The installs that a check in macOS 26.6.2 measured, and the name that the agents list
  shows for them:

  | install | `proc_name` | `argv[0]` | shows |
  |---|---|---|---|
  | claude, official installer | `2.1.345` | `claude` | `claude` |
  | claude, npm | `claude.exe` | `claude` | `claude` |
  | codex, npm | `codex` | path of `codex` | `codex` |
  | opencode, official installer | `opencode` | `opencode` | `opencode` |
  | opencode, npm | `opencode.exe` | `opencode` | `opencode` |
  | pi, npm | `node` | `node`, then the title `pi` | `pi`, at the next read of the list (at most 2 s) |
  | agy, official installer | `agy` | `agy` | `agy` |
  | agy, Homebrew cask | `antigravity` | path of `antigravity` | `antigravity` |

- The close prompt, `session.jobName` and the `command` of the profile rules keep
  `proc_name`, so they show `2.1.345` for the claude of the installer.
- A process of another user (`sudo`) gives no `argv[0]`: only its `proc_name` matches.
- The parent chooses `argv[0]`: `exec -a claude …` or a symlink named `claude` to another
  program matches `claude` too. So `[restore] skip` can leave such a pane out of the save.
- The decision is hard to reverse: the configs of the users come to depend on a match of
  `argv[0]` (`skip = ["claude"]`, an own name in `agent_programs`), and a return to
  `proc_name` alone would silently stop these matches.
