# User guide

How to use kukka day to day. Every option mentioned here is described in the
[configuration reference](config.md); the command line is in [scripting.md](scripting.md).

## Getting started

kukka keeps all settings in one TOML file, `~/.config/kukka/config.toml` on macOS and Linux
and `%APPDATA%\kukka\config.toml` on Windows. Open it with **Open Configuration** (in the
app menu, the command palette or the settings window); kukka writes a commented template the
first time. Changes apply as soon as you save. If a change does not load, a banner says
which line is wrong and the previous settings stay in effect.

If something does not work as expected, run `kukka doctor` in a kukka window: it checks the
config, fonts, shell integration and the terminal setup and says what to fix.

The settings window edits the same file and keeps your comments. From a shell:

```sh
kukka set-config font.size 14
kukka set-config theme.dark dracula
kukka set-config window.opacity --reset
```

## Default shortcuts

macOS shortcuts use Cmd, as in iTerm2. On Windows and Linux they use Ctrl+Shift (or Alt for
tab numbers), so plain Ctrl keys keep reaching the shell. Change any of them in
`[keybindings]`:

```toml
[keybindings]
"cmd+alt+t" = "new_tab"   # bind
"cmd+k" = "unbind"        # remove a default
```

The command palette lists every action with its shortcut and finds them by name.

With `window.tab_order = "attention"`, Cmd+1 through Cmd+9 (Alt+1 through Alt+9 on
Windows and Linux) select the first nine tabs in attention order. In manual order,
Cmd+9 and Alt+9 select the last tab.

<!-- shortcuts:begin (generated, see config/reference.rs) -->
| Action | macOS | Windows and Linux |
|---|---|---|
| New Window | `⌘N` | `Ctrl+Shift+N` |
| New Tab | `⌘T` | `Ctrl+Shift+T` |
| New Tab at Start | `⇧⌘T` | - |
| Split Right | `⌘D` | `Ctrl+Shift+O` |
| Split Down | `⇧⌘D` | `Ctrl+Shift+E` |
| Close Pane | `⌘W` | `Ctrl+Shift+W` |
| Close Tab | `⇧⌘W` | - |
| Close Window | `⌥⌘W` | `Ctrl+Shift+Q` |
| Next Tab | `⇧⌘]`, `⌘→` | `Ctrl+Page Down`, `Ctrl+Tab` |
| Previous Tab | `⇧⌘[`, `⌘←` | `Ctrl+Page Up`, `Ctrl+Shift+Tab` |
| Move Tab Left | - | `Ctrl+Shift+Page Up` |
| Move Tab Right | - | `Ctrl+Shift+Page Down` |
| Select Tab 1 | `⌘1` | `Alt+1` |
| Select Tab 2 | `⌘2` | `Alt+2` |
| Select Tab 3 | `⌘3` | `Alt+3` |
| Select Tab 4 | `⌘4` | `Alt+4` |
| Select Tab 5 | `⌘5` | `Alt+5` |
| Select Tab 6 | `⌘6` | `Alt+6` |
| Select Tab 7 | `⌘7` | `Alt+7` |
| Select Tab 8 | `⌘8` | `Alt+8` |
| Select Last Tab | `⌘9` | `Alt+9` |
| Focus Pane Left | `⌥⌘←` | `Ctrl+Alt+Left` |
| Focus Pane Right | `⌥⌘→` | `Ctrl+Alt+Right` |
| Focus Pane Up | `⌥⌘↑` | `Ctrl+Alt+Up` |
| Focus Pane Down | `⌥⌘↓` | `Ctrl+Alt+Down` |
| Next Pane | `⌘]` | `Ctrl+Shift+]` |
| Previous Pane | `⌘[` | `Ctrl+Shift+[` |
| Move Divider Left | `⌃⌘←` | `Ctrl+Alt+Shift+Left` |
| Move Divider Right | `⌃⌘→` | `Ctrl+Alt+Shift+Right` |
| Move Divider Up | `⌃⌘↑` | `Ctrl+Alt+Shift+Up` |
| Move Divider Down | `⌃⌘↓` | `Ctrl+Alt+Shift+Down` |
| Equalize Panes | `⌃⌘=` | `Ctrl+Alt+Shift+=` |
| Zoom Pane | `⇧⌘↩` | `Ctrl+Shift+Enter` |
| Show Pane in All Tabs | `⌥⌘P` | `Ctrl+Alt+Shift+P` |
| Broadcast Input to All Panes in Window | `⇧⌘I` | - |
| Broadcast Input to All Panes in Tab | `⌥⌘I` | - |
| Copy | `⌘C` | `Ctrl+Shift+C` |
| Paste | `⌘V` | `Ctrl+Shift+V` |
| Paste Selection | - | `Shift+Insert` |
| Select All | `⌘A` | `Ctrl+Shift+A` |
| Copy Mode | `⇧⌘C` | `Ctrl+Shift+Space` |
| Find | `⌘F` | `Ctrl+Shift+F` |
| Find Next | `⌘G` | `F3` |
| Find Previous | `⇧⌘G` | `Shift+F3` |
| Scroll Up One Line | `⌘↑` | `Ctrl+Shift+Up` |
| Scroll Down One Line | `⌘↓` | `Ctrl+Shift+Down` |
| Scroll Up One Page | `⇧⇞`, `⌘⇞` | `Shift+Page Up` |
| Scroll Down One Page | `⇧⇟`, `⌘⇟` | `Shift+Page Down` |
| Scroll to Top | `⌘↖` | `Ctrl+Shift+Home` |
| Scroll to Bottom | `⌘↘` | `Ctrl+Shift+End` |
| Previous Prompt | `⇧⌘↑` | `Ctrl+Shift+Z` |
| Next Prompt | `⇧⌘↓` | `Ctrl+Shift+X` |
| Select Output of Last Command | `⇧⌘A` | - |
| Clear Scrollback | `⌘K` | `Ctrl+Shift+K` |
| Bigger | `⌘=`, `⇧⌘=` | `Ctrl+=`, `Ctrl+Shift+=` |
| Smaller | `⌘-` | `Ctrl+-` |
| Actual Size | `⌘0` | `Ctrl+0` |
| Show Timestamps | `⇧⌘E` | - |
| Toggle Full Screen | `⌃⌘F`, `⌘↩` | `F11` |
| Open Configuration | `⌥⌘,` | `Ctrl+Alt+,` |
| Reload Configuration | `⇧⌘,` | `Ctrl+Shift+,` |
| Settings | `⌘,` | `Ctrl+,` |
| Keyboard Shortcuts | `⌘/` | `Ctrl+Shift+/` |
| Command Palette | `⇧⌘P` | `Ctrl+Shift+P` |
| Find in All Panes | `⇧⌘F` | `Ctrl+Alt+Shift+F` |
| Quit | `⌘Q` | - |
<!-- shortcuts:end -->

## Profiles and automatic switching

A profile is a named set of overrides for new sessions: command, directory, environment,
colour schemes, font, badge. `default_profile` names the one new tabs use.

```toml
default_profile = "home"

[profiles.home]

[profiles.prod]
command = ["ssh", "prod.example.com"]
colors = { background = "#2b0b0b" }
badge = "PROD"
when = [{ host = "*.prod.example.com" }, { user = "root" }]
```

With `when` rules a pane switches to the profile by itself while a rule matches (its
colours, scheme, font and badge apply) and back when none does. Rules match the host and
user the shell reports, the working directory (`cwd = "~/work/**"`) and the program running
in the foreground (`command = "*vim"`). They need shell integration for host, user and
directory.

## Colours and appearance

`theme.appearance = "system"` follows the light or dark setting of your desktop and
switches live; `"dark"` or `"light"` forces one. `theme.dark` and `theme.light` name the
colour schemes: one of the built-in ones (listed in config.md), a `.toml` file in
`themes/` next to the config, or an iTerm2 `.itermcolors` file dropped there. `[colors]`,
`[dark_colors]` and `[light_colors]` adjust single colours on top.

## Shell integration

kukka loads its shell integration into zsh, bash 4.4 and newer, fish, nushell and
PowerShell automatically when it starts them. Nothing to install, and your dotfiles are
not changed. With it:

- Previous and next prompt jump between commands; prompts are marked in the scrollback,
  with each command's exit status.
- Long-running commands notify you when they finish (`notifications.long_command_seconds`,
  only while the pane is in the background by default).
- New tabs and splits open in the current directory, and profile switching rules see where
  you are.

It never changes how your prompt looks (powerlevel10k, starship and similar keep working).
Programs you run directly and shells started with a script or `-c` are left alone, and so
is macOS's built-in bash 3.2 (install a newer bash, or use zsh). Turn it off with
`shell_integration.enabled = false`, or pick parts with `shell_integration.features`.

## Links and semantic history

Hold Cmd (macOS) or Ctrl (Windows, Linux) and point at text: URLs, email addresses and
file paths underline, and a click opens them. A path followed by `:line` or `:line:column`
opens there in your editor:

```toml
[links]
editor = "code --goto {path}:{line}:{column}"
# or a terminal editor in a new tab:
# editor = "nvim +{line} {path}"
# editor_in_terminal = true
```

Without an editor, files open with the system's default application. Add your own patterns
with `[[links.rules]]`, for example ticket numbers that open in a browser:

```toml
[[links.rules]]
name = "jira"
regex = '\b[A-Z]+-\d+\b'
url = "https://jira.example.com/browse/$0"
```

Double-click selects a word, triple-click a line, quadruple-click the link or pattern under
the pointer.

## Search

**Find** searches the pane's screen and its whole scrollback, highlighting every match. It
is literal and ignores case unless you type an uppercase letter; switch to regular
expressions in the find bar. **Find Next** and **Find Previous** move between matches.
**Find in All Panes** searches every pane of every window at once and jumps to a match in
any of them.

## Hotkey window

Press the hotkey (`ctrl+grave` by default, the key left of 1) from any app to slide a
terminal in from the top of the screen; press it again, or click elsewhere, to hide it.
Change it under `[hotkey]`: shortcut, screen edge, size, animation, whether it hides when
it loses focus, and the profile its sessions use. On Linux desktops without a global
shortcuts portal, bind `kukka --toggle-quick-terminal` as a custom shortcut in your
desktop's keyboard settings.

## Triggers

`[[triggers]]` match a regular expression against the output and act on it: highlight the
match, post a notification, send text, set a user variable or mark the line, optionally only
in one profile.

```toml
[[triggers]]
regex = 'error: (.*)'
action = "highlight"
color = "#5c1f1f"
```

Triggers run on their own thread and see every line, also during a flood (a big `cat`, a
build log scrolling by), without slowing the output down. Highlights land on the matching
text also after it scrolled into the scrollback. Lines on the alternate screen (vim, less)
are not matched.
Instant triggers (`instant = true`) also match a line that is still being written, such as a
`Password:` prompt waiting for input. Mistakes in a trigger are reported with their line
when the config loads.

## Inline images

Programs can show images with the iTerm2 (`imgcat`), kitty and sixel protocols, so tools
such as `imgcat`, `kitten icat`, `chafa` and `viu` work. Images scroll with the text and
use at most `images.memory_limit_mb` per screen (320 MiB by default, 0 turns them off).

## tmux

Run `tmux -CC` (also over ssh: `ssh host -t tmux -CC new -A -s main`) and tmux's windows
open as native tabs and its panes as splits, each with its history. Press Esc in the pane
that started it to detach.

## Copy mode

Select and copy with the keyboard: Copy Mode (`⇧⌘C`, elsewhere `Ctrl+Shift+Space`) puts a
cursor where you type, and vim keys move it over the screen and the history: `h` `j` `k`
`l`, words with `w` `b` `e`, `0` and `$` for the line, `gg` and `G` for the top and the
bottom, Ctrl-U and Ctrl-D by half a page, `[` and `]` between prompts, `/` to find and `n`
`N` for the matches. `v` selects text, `V` lines and Ctrl-V a block; `y` or Enter copies
and leaves copy mode, Escape or `q` leaves without copying.

## Timestamps

Show Timestamps (`⇧⌘E` on macOS, the command palette elsewhere) shows when each line was
written, beside it: the time of day for today's lines, with the weekday or the date for
older ones. Times are kept all along, so turning them on shows them for earlier output too.

## Moving panes

With more than one pane in a tab, each has a title bar. Drag a pane by its bar onto
another pane, in this tab, another tab or another window: the half of the pane you drop on
lights up, and the dragged pane takes that half. The pin in the bar shows the pane in every
tab (below). `window.pane_title_bars` shows the bars always or never.

## A pane in every tab

Show Pane in All Tabs (`⌥⌘P`, elsewhere `Ctrl+Alt+Shift+P`) keeps one pane in view whichever
tab you are in: start `ping 1.1.1.1`, a log tail or a monitor in a pane, pin it, and it
docks at the edge of the window where it was (the bottom for a pane alone in its tab) while
the tabs change beside it. Split the pinned pane to keep another terminal alongside it in every tab.
Drag a divider inside the group to resize its panes, or the divider beside the tabs to
resize the whole group. You can move focus through the group with the usual pane shortcuts.

Click the pin on any member to return the whole group to the current tab with its layout
intact. Pinning a different pane swaps it with the group. Closing a member or dragging
it onto a tab pane takes just that member out. Pinned panes refuse drops. Closing the
last tab leaves the group as the window's tab. Session restore brings a pinned group
back at the same edge with its splits.

## Broadcast input

Type into many panes at once, as with iTerm2's Broadcast Input: Broadcast Input to All
Panes in Window (`⇧⌘I`), in Tab (`⌥⌘I`) or in All Windows, or Broadcast Input to This Pane
to choose panes one by one (from the command palette elsewhere). Typing and pasting in any
pane of the group then reaches all of it, which red stripes mark; the same action again,
or Stop Broadcasting Input, ends it. Broadcast Input Only From This Pane makes one pane the
sender: typing in the others then stays in each. Pastes that could run commands ask once
for the whole group. `kukka send-text` still types only into the pane it names.

## Scripting

The `kukka` command controls the running app: open windows, tabs and splits with a
directory or command, type or paste text, read a pane's text, set titles and badges, change
settings and send notifications.

```sh
kukka new-tab --cwd ~/src -- nvim
kukka split --direction down -- htop
kukka send-text 'make test\n'
kukka get-text --scrollback > log.txt
```

See [scripting.md](scripting.md) for every command and the JSON protocol underneath.

## Migrating from iTerm2

```sh
kukka import iterm2 --dry-run   # show what would change
kukka import iterm2             # write it
```

This brings over your iTerm2 profiles (font, colours, command, directory, badge, automatic
switching rules), triggers, smart selection rules that open links, the hotkey window and
the settings kukka has in common with iTerm2. iTerm2's own files are only read. Anything
that could not be carried over is listed at the end with the reason. On macOS the settings
window offers the import on first launch when it finds iTerm2's preferences.

## Migrating from Windows Terminal

```sh
kukka import windows-terminal --dry-run   # show what would change
kukka import windows-terminal             # write it
```

This brings over your Windows Terminal profiles (command line, starting directory,
environment, font, colour schemes), the defaults all profiles share, key bindings kukka has
an action for, the quake window as kukka's hotkey window, and opacity, acrylic, cursor,
padding and bell. `settings.json` is only read; anything left out is listed with the
reason.

## Session restore and privacy

kukka reopens your windows, tabs, splits and their directories at the next launch
(`restore.enabled`). It does not save what was on screen unless you turn on
`restore.contents`: scrollback often holds passwords or tokens a command printed, so keeping
it on disk is your choice. Restored state lives in a directory only your user can read
(`~/.local/state/kukka`, `%LOCALAPPDATA%\kukka` on Windows), never in the config file.

On macOS and Linux the programs in your panes also keep running when you quit kukka, when
it crashes and when you update it (`restore.processes`, on by default): the next launch
shows the same shells and programs where they were, with their screens. A small helper
(`kukka-ptyd`) holds them meanwhile; it keeps each screen and the end of what the programs
print in memory, never on disk, and exits when the last program has ended. Closing a
pane, tab or window ends its programs as always. To quit and end everything, use Quit and
End Programs (`quit_and_end_programs`); to always end programs with the app, set
`restore.processes = false`. Restarting the computer ends them, and so does logging out
on macOS. On Linux (the Flatpak included) they survive a logout when your user's systemd
manager keeps running: run `loginctl enable-linger` once if you want that.

Programs can read the clipboard through OSC 52 only after you allow it
(`clipboard.osc52_read = "ask"`, or `"deny"`); writing to it is allowed by default
(`clipboard.osc52_write`). Pasting text that could run commands asks first
(`clipboard.confirm_paste`). Files a program sends for download (iTerm2's `it2dl`) are
never saved without asking (`images.downloads`). The config warns about environment
variables that look like secrets: keep tokens in your shell profile or a keychain instead.
