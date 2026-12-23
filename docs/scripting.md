# Scripting

pytty is scripted through the `pytty` command line, which talks to the running app over a
local socket. There is no Python runtime or plugin API: anything that can run a program or
write a line of JSON can drive it.

```sh
pytty list                                  # windows, tabs, panes (--json for scripts)
pytty activity                              # panes that need you, as JSON lines
pytty new-tab --cwd ~/src/pytty -- nvim     # program after `--`
pytty new-tab --env FOO=bar --unset BAZ -- cmd  # per-pane environment overrides
pytty new-space --name logs --cwd /var/log   # a space with one tab; prints the ids of space, tab and pane
pytty new-tab --space 7                     # a tab in the space with this id; the window keeps its space
pytty rename-space build                    # the space of this pane (or --space N); no argument follows the directory
pytty focus --space 7                       # show a space
pytty split --direction down -- htop
pytty send-text 'make test\n'               # typed into this pane (or the focused one)
pytty send-text --paste < notes.txt         # pasted (bracketed), from stdin
pytty set-title "deploy"                    # this pane's tab; no argument resets it
pytty set-pane-title "session"              # this pane's reported title; no argument resets it
pytty set-badge PROD                        # big translucent label; no argument removes it
pytty set-restore-command --pid $PPID -- nvim -S sess.vim  # override saved restore command (--clear resets)
pytty get-text --scrollback > log.txt
pytty set-config theme.dark dracula         # edits config.toml, keeping your comments
pytty set-config font.size --reset
pytty perform clear_scrollback              # any action id from core-api.md#actions
pytty focus --pane 12
pytty toggle-hotkey-window                  # also `pytty --toggle-quick-terminal`
pytty notify --title Build "finished"
pytty report --state done --app myagent     # state of the program in this pane, for a hook (never the focused pane)
pytty status                                # version and protocol of the running app
pytty diagnostics                           # memory, CPU, slow ops, stalls, per-pane stats (--json, --reset, --log)
pytty --version                             # version of this program, also without the app
pytty import iterm2 --dry-run               # iTerm2 settings into config.toml (config.md)
pytty import windows-terminal --dry-run     # Windows Terminal settings.json, the same way
pytty doctor                                # check config, fonts, shell integration, app, pty daemon, terminfo, GPU
```

`--pane N` takes ids from `pytty list`. Without it, a command acts on the pane it runs in
(every session gets `PYTTY_PANE`), else on the focused pane of the focused window. Only
`pytty report` does not use the focused pane: without `--pane` and `PYTTY_PANE` it fails
with "no pane: PYTTY_PANE is not set (use --pane)" and sends nothing, because a report to a
wrong pane is worse than none. For the same reason it does not use `PYTTY_PANE` in tmux
(when `TMUX` is set): there `PYTTY_PANE` is the pane where the tmux server started, which
can be another pane. In tmux it needs `--pane`. Relative `--cwd` directories are resolved by the CLI. Errors
go to stderr with exit status 1; usage errors exit with 2.

`pytty report` is for a hook of an agent program: a hook has no terminal, so it cannot
write an OSC 7501 report. The command gives the same report: `--state` (`blocked`, `error`,
`done`, `working`, `idle`, or `clear` to remove the report), `--kind` (`permission`,
`question` or `auth`, only with `--state blocked`), `--app` (the name in the agents list)
and `--msg` (one line of plain text). It replaces the root record of the pane and has the
end rules of an OSC 7501 report (see [the user guide](user-guide.md#agents)). It prints
nothing. It fails with exit status 1 when the pane is closed, when the program of the pane
has ended (`pane 12 has no running program`: no prompt or program exit would end the
report), when pytty does not run, or when pytty refuses a value (an `--app` with a space, a
`--msg` with a control character).

`--space N` takes the id of a space from `pytty list`. The space commands (`new-space`,
`rename-space`, and `--space` of `new-tab` and `focus`) need an app that shows spaces. The
Linux and macOS apps show spaces. On Windows, pytty does not show spaces yet, so these
commands fail with "not available: this pytty does not show spaces yet". They also fail when the app that runs is an older build that
has no spaces (after an update, before you start pytty again): the CLI asks the app first,
because an older app does not read `--space`. The text of `pytty list` shows the spaces of
a window that has two or more:

```text
window 1 (focused)
  space 5: pytty
    tab 2 (active): nvim
      pane 12*: nvim [120x40, pid 4242] /home/me/src/pytty
  space 6 (active): logs
    tab 4 (active): tail
      pane 14*: tail [120x40, pid 4250] /var/log
```

`(active)` marks the space on screen, and in each space the tab that the space shows.

`pytty activity` prints the [activity list](core-api.md#activity-list) of the app, one JSON
object for each pane, in the order of the list: first the panes whose program waits for you,
then the ones that failed, finished or work, then the panes with desktop notifications that
you did not see. When no pane is in the list, it prints nothing. For example, to go to the
first one:

```sh
pytty activity | head -n 1 | jq '.pane' | xargs -r -I{} pytty focus --pane {}
```

The [version](building.md#version) of `pytty --version` is the one of the installed program;
`pytty status` gives the one of the app that runs, which is the older one after an update
until you start pytty again. In the Flatpak, start the commands with
`flatpak run com.perkelelabs.PyTTY`, for example `flatpak run com.perkelelabs.PyTTY status`. It finds the
app that runs when the two have the same `$XDG_RUNTIME_DIR` on the host, as in one desktop
session: Flatpak then gives them one runtime directory in the sandbox, where the socket is.

`pytty --toggle-quick-terminal` is an alias of `toggle-hotkey-window` that also starts pytty
with the hotkey window shown when it is not running (bind it as a desktop shortcut where
there is no global shortcuts portal). The Windows app has no console of its own; CLI output
is written to the console of the shell that ran it, which may print after its next prompt.

`pytty doctor` checks the setup and prints one line per finding: whether the config loads
(and every ignored entry with its line), the font pytty resolves and any common characters
no installed font has (box drawing, powerline, Nerd Font icons, emoji, CJK), whether shell
integration is active in the pane it runs in (the shell exports `PYTTY_SHELL_INTEGRATION`,
and the app reports whether prompts were seen), whether the app answers on its socket, the
pty daemon that keeps the programs of the panes (its process id, its protocol version and,
on Linux, its file; a note when it is older than this pytty and so cannot change to the
installed build), and `TERM` with its terminfo entry, and the GPU adapter the renderer would use (warning on a
software one). It exits with status 1 when something needs fixing.

A `startup.run` command can call the CLI as soon as the initial windows open. It runs
once per app launch, after session restore, and inherits `PYTTY_SOCKET` for this instance
when its scripting server is available.

## The binary

| Platform | `pytty` is |
|---|---|
| Linux, Windows | the app itself: `pytty` with a subcommand, `--help` or `--version` runs the CLI and exits, anything else starts the app (`pytty_cli::run(args)` at the top of `main`) |
| macOS | a separate binary (cargo target `pytty-cli`) in `PyTTY.app/Contents/Resources/bin/pytty`; the app's "Install Command Line Tool" menu item links it into your `PATH` (or `ln -s /Applications/PyTTY.app/Contents/Resources/bin/pytty /usr/local/bin/pytty`) |

## The socket

| Platform | Location |
|---|---|
| Linux | `$XDG_RUNTIME_DIR/pytty/ipc.sock` |
| macOS (and Linux without `XDG_RUNTIME_DIR`) | `~/.local/state/pytty/ipc.sock` (`$XDG_STATE_HOME/pytty`) |
| Windows | named pipe `\\.\pipe\pytty-<user>` |

`PYTTY_SOCKET` overrides it; the app sets it for every session, so the CLI inside a pane
always reaches the app that owns the pane. Only your user can connect: on Unix the socket
directory is mode 0700 and the socket 0600, and the server also checks the peer's user id;
on Windows the pipe's security descriptor grants access to its owner and SYSTEM only. A
second app instance does not displace a live server; a stale socket left by a crash is
replaced.

## Protocol (version 1)

JSON lines over the socket: one request object per line, one response line each, in order.

```json
{"v":1,"id":7,"cmd":"split","pane":3,"direction":"down","cwd":"/tmp","command":["htop"]}
{"v":1,"id":7,"ok":true,"result":{"pane":9}}
{"v":1,"id":8,"ok":false,"error":"no pane 99"}
```

`v` is the protocol version (other versions are refused with an error naming the supported
one); `id` is echoed back. Fields not listed are ignored. Pane, tab and window ids are the
numbers `list` returns; a missing `pane` means the focused pane of the focused window,
except in `report`, which needs `pane`.

| `cmd` | Fields | Result |
|---|---|---|
| `hello` | | `{version, protocol, pid, capabilities}`; `version` is a text for people ([version](building.md#version)), do not compare it. `capabilities` is a list of names: `"spaces"` when the app knows the space commands and the `space` fields below. An app from before the spaces sends no `capabilities`, and it ignores a `space` field: check the name before you send one |
| `list` | | `[{id, focused, sidebar, spaces: [{id, name, number, active, status?}], tabs: [{id, title, active, space, active_in_space, panes: [{id, title, focused, pinned?, cwd?, pid, columns, rows, profile?, badge?, prompt_marks, agent?, agent_state?}]}]}]`; each pinned member is listed under every tab of its window with `pinned: true`. Splitting one with `pytty split` adds the new pane to that group. See [Spaces in `list`](#spaces-in-list) for `sidebar`, `spaces`, `space` and `active_in_space`. `agent` and `agent_state` are only in a pane of the agents list (see [the user guide](user-guide.md#agents)): the name of the agent program, and `blocked`, `error`, `done`, `working`, `idle` or `unknown` |
| `activity` | | `[{pane, window, tab, space, group, title, subtitle, cwd?}]`, in the order of the activity list; `group` is `blocked`, `error`, `done`, `working` or `notifications`; `tab` and `space` (the id of the space of the tab) are `null` for a pinned pane; `subtitle` is the text of the list, with `~` for the home folder (`Needs you · Tab 3 · ~/src`; in a window with two or more spaces it names the space: `Needs you · Tab 3 of pytty · ~/src`); `cwd` is the full path. An app older than this command answers `bad request`, and an app from before the spaces sends no `space` |
| `new-window` | `cwd?`, `command?`, `profile?` | `{window, pane}` |
| `new-tab` | `pane?`, `space?`, `cwd?`, `command?`, `profile?` | `{space, tab, pane}`; the tab opens at the end of `space`, else of the space of `pane`, and is the active tab of that space. When that space is not on screen, the space on screen stays. The directory is that of `pane` without `cwd`. From a pane of tmux, tmux makes the tab without `space`, and the answer then has the tab on screen. With `space`, the tab is a tab of pytty |
| `new-space` | `pane?`, `name?`, `cwd?`, `command?`, `profile?` | `{space, tab, pane}`; a new space after the other spaces of the window of `pane`, on screen, with one tab. Without `name`, or with an empty one, the name follows the directory. A sidebar that the user hid (`toggle_sidebar`) shows again |
| `rename-space` | `pane?`, `space?`, `name` (`null` follows the directory) | `null`; the space with the id `space`, else the space of `pane` |
| `split` | `pane?`, `direction?` (`right` default, `down`, `left`, `up`), `cwd?`, `command?`, `profile?` | `{pane}` |
| `send-text` | `pane?`, `text`, `paste?` (bracketed paste instead of typing); only into that pane, also while it broadcasts input | `null` |
| `focus` | `pane?`, `space?` | `null`; selects the tab and the space of the pane and raises the window. With `space`: shows that space, with the focus in the pane that had it there |
| `set-title` | `pane?`, `title` (`null` follows the terminal title) | `null`; the pane can be in a space that is not on screen |
| `set-pane-title` | `pane?`, `title` (`null` follows the terminal title) | `null`; sets a per-pane reported title (shown in pane title bars, automatic tab titles, and the agents list) until cleared, superseded by an OSC title, prompt mark, reset, or program exit |
| `set-badge` | `pane?`, `badge` (`null` removes it, showing the profile's badge if any) | `null` |
| `set-restore-command` | `pane?`, `command?` (`null` or `[]` clears), `pid?` (optional owning process id; active while that process runs in the pane, including as a descendant of a foreground wrapper) | `null` |
| `get-text` | `pane?`, `scrollback?` | `{text}` |
| `get-config` | `key?` | `{key, value, default, title, help}`, or a list of them |
| `set-config` | `key`, `value` (JSON; `null` resets) | `null`; see [config.md](config.md) |
| `perform` | `pane?`, `action` (an action id) | `{performed}` |
| `toggle-hotkey-window` | | `null` |
| `notify` | `title?`, `body` | `null` |
| `report` | `pane`, `state` (`blocked`, `error`, `done`, `working`, `idle` or `clear`), `kind?` (`permission`, `question` or `auth`; only with `blocked`, else ignored), `app?` (1 to 32 letters, digits or `_.+-`), `msg?` (plain text, at most 2048 bytes, no control characters) | `null`; the root record of the pane, as an OSC 7501 report sets it. Errors: `no pane 12`, `pane 12 has no running program`, a text that names the value that is not valid (`app must have 1 to 32 letters, digits or the characters _.+-`), and `bad request: unknown variant` from an app older than this command |
| `diagnostics` | `reset?` | `{uptime_ms, process, window_count, tab_count, pane_count, active_ui_phase?, ops, recent_stalls, panes, log_path?}` |

Requests run on the app's UI thread between frames; a request waits at most 30 seconds for
it (e.g. while a modal dialog is open) before failing.

### Spaces in `list`

A window has one or more spaces, and each space owns its tabs. A window shows the tabs of
one space. Each window has one space until `new-space` or the `new_space` action makes a
second one.

The space commands and each `space` field of a request need a frontend that shows spaces.
Without one, they fail with an error that starts with `not available`, and
`perform new_space` gives `{"performed": false}`. The hotkey window has one space on each
platform.

- `tabs` of a window is one flat list with the tabs of all spaces, space by space. A script
  from before the spaces reads all tabs with no change.
- `active` of a tab is true for the tab on screen: one tab in each window.
- `active_in_space` is true for the active tab of each space: one tab in each space. The
  space shows that tab when it comes on screen.
- `space` of a tab is the `id` of its space in `spaces`.
- `spaces` of a window has the spaces in their order. `name` is the name for people: the
  name that the user gave, else the name of the git repository of the directory of the
  first tab, else the name of that directory, else `Space N`. `number` is the position of
  the space among the spaces of its machine in the window, from 1. `machine` is the name of
  its machine ([Machines](user-guide.md#machines)), and is not there for this computer. A change of the order (a drag of a row, Move Space Up)
  changes `number`, and `id` stays. `active` is true for the space on screen. `status` is
  the most urgent state of the panes of the space: `blocked`, `error`, `done`, `working`
  or `idle`, as `agent_state` of a pane. It is not there when no pane of the space reports
  a state.
- `sidebar` of a window is true when the window shows its sidebar: with two or more
  spaces, or after the Show Sidebar action (`toggle_sidebar`) showed it.
- The `id` of a space is new at each start of the app, as the ids of windows, tabs and
  panes are. After a restart, find a space by its `name` or its `number`.
- An app from before the spaces sends no `spaces`, no `space` and no `active_in_space`,
  and an app from before the sidebar sends no `sidebar`. An app from before the agents
  list sends no `status`.

## In a frontend

```rust
let ipc = pytty_ipc::Server::start(&mut ws)?;   // after Workspace::load; log errors
// On the UI thread, for every notification, before ws.poll_events():
for request in ipc.process(&mut ws) {
    match request {
        AppRequest::ToggleHotkeyWindow => hotkey_window.toggle(),
        AppRequest::Notify { title, body } => notify(&title, &body),
    }
}
```

Requests wake the UI thread through the workspace's notifier (`Notify::Workspace`), and
their effects arrive as ordinary workspace events (`LayoutChanged`, `ActivateWindow`,
`PaneAppearanceChanged`, `ConfigReloaded`...).

## Automatic profile switching

Profiles can switch on by themselves (the scripting-free way to make production shells
red). Each profile lists rules; a pane switches to the profile of the best matching rule
and back to its own profile when none matches:

```toml
[profiles.prod]
colors = { background = "#2b0b0b" }
badge = "PROD"
when = [{ host = "*.prod.example.com" }, { user = "root" }]

[profiles.notes]
dark_theme = "nord"
font_family = "iA Writer Mono S"
when = [{ cwd = "~/notes/**" }]
```

Every field set in a rule must match: `host` (case-insensitive), `user`, `cwd` (`*` within
one directory, `**` across, `dir/**` includes `dir`) and `command` (the foreground
program's name), all globs. Host beats user beats directory beats command, and rules with
more fields win. Rules are checked when the shell reports a new directory or host (OSC 7,
OSC 1337 `CurrentDir` / `RemoteHost`), when a command starts or ends (shell integration
marks) and when the title changes; `command` is the foreground process (the shell itself at
the prompt), `host` and `user` come from OSC 1337 `RemoteHost`, else the OSC 7 host.
Without a remote host the local host name and user are used. The profile's colours,
schemes, `font_family`, `font_size`, `badge` and `timestamps` apply to the pane; `command`,
`cwd` and `env` only matter when a session starts.
