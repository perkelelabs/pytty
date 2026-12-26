# The default shortcuts take `ctrl+f`, `ctrl+1` to `ctrl+9` and `alt` with arrows from the programs

Status: accepted. ADR 0036 adds primary-screen `ctrl+left` and `ctrl+right` word movement defaults on all three platforms. On 2026-12-11 the owner gave macOS the direct space chords, the planned
step for a second frontend that shows spaces (issue #51): they moved from `LINUX_DEFAULTS`
to `SPACE_DEFAULTS` (Linux and macOS). The owner also gave macOS the agent chords:
`MAC_DEFAULTS` got `alt+shift+up` and `alt+shift+down`, which programs on macOS no longer
get. When Windows got the sidebar with the spaces, it got the direct space chords too: `SPACE_DEFAULTS`
is now the same on each platform.

Before this decision, the default shortcuts of Windows and Linux used Ctrl+Shift, Alt with a
digit and function keys, so that all plain Ctrl keys went to the shell. To make spaces,
tabs, panes and agent panes reachable from the keyboard as in herdr, the defaults now take
some keys from the programs: the prefix key `ctrl+f` on each platform, `alt+shift+up` and
`alt+shift+down` on Windows and Linux, and on Linux `ctrl+1` to `ctrl+9`, `alt+up` and
`alt+down`.

## Decision

- `[keys] prefix` is `ctrl+f` by default on macOS, Windows and Linux. The prefix setting
  and the prefix table follow herdr. The chord is the choice of the owner, who uses
  `ctrl+f` as the herdr prefix; the default of herdr and of tmux is `ctrl+b`.
- The default prefix table (`PREFIX_DEFAULTS`) is the same on each platform: the table of
  herdr (`prefix+c` new tab, `prefix+n` / `prefix+p` tabs, `prefix+h` / `j` / `k` / `l`
  panes, `prefix+v` / `prefix+minus` splits, `prefix+z` zoom, `prefix+x` close, `prefix+w`
  navigation mode, `prefix+b` sidebar, the space actions), `prefix+1` to `prefix+9` for the
  spaces, and `prefix+a` / `prefix+shift+a` for the agent panes.
- `prefix+f` is `send_prefix`: it types `ctrl+f` in the program.
- `prefix+prefix` is `focus_last_pane`, not "send the prefix" as in tmux.
- The direct space chords (`ctrl+1` to `ctrl+9`, `alt+up`, `alt+down`, `ctrl+shift+s`,
  `ctrl+shift+b`) are in `LINUX_DEFAULTS` until the other frontends show spaces. The direct
  agent chords `alt+shift+down` and `alt+shift+up` are in `PC_DEFAULTS`.
- A user gets a key back with `prefix = ""` (all of the prefix table), with `"unbind"` for
  one key of the table or one direct chord, or with a shortcut of the config file on the
  key. An entry of the file on the prefix chord keeps the key, turns the prefix off and
  shows a problem with the fix "Turn the Prefix Off" (ADR 0029). An `"unbind"` entry on
  the prefix chord does not turn the prefix off; it shows a problem with the same fix.

## Considered Options

- No default prefix, as before. Rejected: the spaces, the agents list and navigation mode
  then have few keys or none by default, and a user of herdr must set the table again.
- A prefix with Ctrl+Shift (`ctrl+shift+f`). Rejected: Ctrl+Shift+F is Find on Windows and
  Linux, and a prefix with two modifiers is slow to press two times (`prefix+prefix`).
- `ctrl+b`, the default of tmux and herdr. Rejected: a tmux or a herdr with its default
  prefix in a pytty pane then gets its prefix only through `prefix+f`. With `ctrl+f`, only
  a user who sets that chord in tmux or herdr (as the owner does in herdr) has this cost.

## Consequences

- `ctrl+f` does not go to the program by default: cursor forward in a shell (Emacs keys),
  accept the suggestion in fish and zsh-autosuggestions, page down in less and Vim,
  `C-x C-f` in Emacs. On Linux and Windows, `alt+shift+up` and `alt+shift+down` do not go to
  the program. On Linux, `alt+up` and `alt+down` (fish, some editors) and `ctrl+1` to
  `ctrl+9` (`ctrl+2` to `ctrl+8` send old control codes) do not go to the program either.
- A config of an older pytty that binds `ctrl+f` shows a problem until the user takes the
  fix or changes the entry.
- Each frontend must show that a key sequence waits, and must send the second key past
  its input method (ADR 0029). Without this, a user of the default prefix sees nothing
  after `ctrl+f`, and an input method can take the second key.
- A later change of the default prefix is a second breaking change for each user. Do not
  change it to "repair" the old principle "plain Ctrl keys reach the shell".
