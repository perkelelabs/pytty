//! Generates `docs/config.md` from the schema (checked by a test, so it stays current).

use std::fmt::Write as _;

use super::schema::{ConfigValue, OptionKind};
use super::{Config, color_schemes};

/// Defaults that differ per platform or follow another option, as the reference states them.
const PLATFORM_DEFAULTS: &[(&str, &str)] = &[
    ("font.size", "`13` on macOS, `11` on Windows and Linux"),
    ("hotkey.height", "`\"80%\"`; `\"100%\"` at `fullscreen`"),
    ("hotkey.width", "`\"80%\"`; `\"100%\"` at `fullscreen`"),
];

/// Notes under the table of a section: what a platform does not support.
const SECTION_NOTES: &[(&str, &str)] = &[
    (
        "hotkey",
        "`height` and `width` are a share of the screen as text with a `%` (`height = \"40%\"`) \
or a number of rows or columns (`width = 160`). Both apply at every position but \
`fullscreen`, and neither is ever more than the screen (its part without panels and docks): \
on a narrow screen a width of 160 columns becomes the width of the screen. A window that is \
smaller than the screen along its edge is at the centre of that edge. The number is the size \
of the whole window with its padding: with timestamps on, the times take 10 of the columns, \
and on Linux the tab bar, which shows with two tabs or more, takes rows from the terminal; \
the window keeps its size. The tab strip of Windows, which always shows, comes on top of \
the rows. pytty counts the rows and columns in the font of the hotkey window (its profile \
and zoom) at the scale of the screen where it opens.\n\n\
On Linux the desktop limits some options; the settings window says so on each row. On \
GNOME on Wayland, GNOME chooses where the window opens and on which screen: `position` sets \
only its shape (wide, tall, centred or full screen), and `screen`, `animation_ms` and \
`all_workspaces` have no effect, unless pytty's GNOME Shell extension is installed \
(Preferences > Window > GNOME Shell): then `position`, `screen` and `all_workspaces` work, \
and there is no animation: the hotkey window always shows and hides at once (`animation_ms` \
has no effect on GNOME). On KDE Plasma, Sway \
and Hyprland, `pointer` and `focused` both let the desktop choose the screen, and the window \
is on every workspace. On X11 every option works. Details: \
[linux.md](linux.md#quick-terminal-and-global-hotkey).",
    ),
    ("links", LINK_OPEN_NOTE),
];

/// The note of `[links]`.
const LINK_OPEN_NOTE: &str = r#"### `[[links.open]]`: the program that opens a link

Each `[[links.open]]` table is a rule. The first rule that matches a link selects what opens it
(ADR 0020). `[[links.rules]]` finds the text of a link and does not select a program, and a
command of `handlers` comes before these rules for the OSC 8 hyperlinks of its scheme. **Open
Configuration** uses `editor` and no rule.

| Field | Value |
|---|---|
| `name` | A name for the rule (optional) |
| `kind` | `web` (default), `folder`, `image`, `file_line`, `executable` or `file`. Each link has one kind; an executable file is also a `file` |
| `pattern` | The links of the kind that the rule is for; unset: all |
| `open` | `program` (default), `window` (the program in a new pytty window), `tab` (the program in a new pytty tab), `split_right` (a split pane to the right), `split_down` (a split pane below), `editor`, `file_manager` or `system` (the default application) |
| `program` | For `program`, `window`, `tab`, `split_right` and `split_down`: the command |
| `on_exit` | For `window`, `tab`, `split_right` and `split_down`: `close` (default), `stay` (keep open until Ctrl+D) or `shell` (start login shell below output) |

| `kind` | Links | Without a rule |
|---|---|---|
| `web` | `http` and `https` addresses | The browser of the system |
| `folder` | Folders | The file manager |
| `image` | Files with the extension png, jpg, jpeg, gif, webp, svg, bmp, tif, tiff, avif, heic, ico or jxl | The default application |
| `file_line` | Files with a line (`src/main.rs:12`), also images | `editor`, else the default application |
| `executable` | Files without a line that you can run, also without an extension. `env {path}` as the command runs the file itself | As `file` |
| `file` | All other files | `editor`, else the default application |

Patterns are globs: `*`, `?`, `[ab]`, `{a,b}`.

- A web address: upper and lower case are the same. In the host, `*` stays in the host; after
  it, `*` matches all characters. Thus `https://github.com/acme-*` matches
  `https://github.com/Acme-Labs/x/pull/1` and not `https://github.com/other/acme-x`, and
  `https://*.example.com/*` does not match `https://other.org/?q=https://x.example.com/`. Without
  `https://` or `http://` the pattern is for both, and without a path it is for all pages of the
  host (`https://example.com/` is only the front page). A port is a part of the host.
- A file or a folder: a pattern without `/` is for the name (`*.md`). A pattern with `/` is for
  the full path and starts with `/`, `~/` (your home directory), a drive or a wildcard. In a
  path, `*` stays in one directory and `**` crosses directories. The case of the letters counts.

The command starts with the name or the path of a program. pytty gives it the arguments as
they are, and no shell reads them: quotes only keep the spaces of an argument. `{url}` is the
address; for files `{path}` is the full path, and `{line}` and `{column}` are the place in it
(1 when the link has none). Without `{url}` or `{path}` the link goes at the end. `editor` uses
`links.editor` (with `editor_in_terminal` in a tab, in the directory of its pane), and is the
default application when that is empty.

A new window has the size of the settings, also when you click in the hotkey window. A new tab or
split pane opens in the window that you click in; in a window of tmux (`tmux -CC`) both open a
tab of pytty, not a window of tmux. Each starts in the folder that you click, or in the folder of
the file; for a web address a window starts where new windows do and a tab or split pane in the
directory of its pane. With `on_exit = "close"` (the default) they close when the program ends
(`close_on_exit`), but stay open when it ends with an error less than 3 seconds after it starts,
before you type: then a line tells the exit status, and Ctrl+D closes the pane.
With `on_exit = "stay"` the pane always stays until Ctrl+D, and
with `on_exit = "shell"` your login shell starts below the output when the program ends. When a
program cannot start, pytty tells the reason.

A rule with a problem is not used: a bad pattern, a command that does not parse or is missing, a
placeholder or an `open` that does not fit the kind.

```toml
[[links.open]]
name = "Rust"
kind = "web"
pattern = "https://github.com/rust-lang/*"
open = "program"
program = "microsoft-edge {url}"

[[links.open]]
name = "Images"
kind = "image"
open = "program"
program = "eog {path}"

[[links.open]]
name = "Markdown"
kind = "file"
pattern = "*.md"
open = "window"
program = "glow -p {path}"

[[links.open]]
name = "Temp scripts"
kind = "file"
pattern = "/tmp/*.sh"
open = "split_down"
program = "bash {path}"
on_exit = "shell"
```"#;

const INTRO: &str = "# Configuration reference

<!-- Generated from the schema in crates/pytty-core/src/config.rs by the
     `config_reference_is_current` test; edit the schema, then run
     `PYTTY_BLESS=1 cargo test -p pytty-core config_reference`. -->

pytty reads one TOML file. Every option is optional: an empty file is the defaults. The file
is reloaded when saved. Settings windows edit the same file through the core, keeping your
comments and formatting.

| Platform | Config file | Colour schemes | State (never in the config) |
|---|---|---|---|
| macOS, Linux | `$XDG_CONFIG_HOME/pytty/config.toml` (default `~/.config/pytty/config.toml`) | `themes/` next to the config file | `$XDG_STATE_HOME/pytty` (default `~/.local/state/pytty`) |
| Windows | `%APPDATA%\\pytty\\config.toml` | `themes\\` next to the config file | `%LOCALAPPDATA%\\pytty` |

`PYTTY_CONFIG` names another config file. Inside Flatpak the host's config directory
(`$HOST_XDG_CONFIG_HOME`, else `~/.config`) is used, so the file and its path are the same
as a native install's. `~/.var/app/com.perkelelabs.PyTTY` holds only the private state and cache
of the Flatpak app, not the config.

Secrets do not belong here: the file is meant to be versioned and shared. pytty warns about
environment variables that look like credentials (`*_TOKEN`, `*_SECRET`, `*PASSWORD*`...).

pytty skips an entry that it cannot use and applies the rest of the file: an unknown key or
section, a value of the wrong type, a number out of its range, an invalid colour, shortcut,
scheme or profile name. A skipped option has its default value (in a profile: the general
setting), also after a reload when the file had a good value for it before. An item of
`[[triggers]]`, `[[links.rules]]`, `[[links.open]]` or the `when` rules of a profile with a
fault is skipped as a whole. A banner at the top of each terminal window shows the problems
with their lines and columns until the file has none, so typos never pass silently;
`pytty doctor` lists each one. Only a TOML syntax error (an unclosed quote or bracket, a key two
times) stops the whole file: at start pytty uses the defaults, and after a change the previous settings stay
in effect. The settings window can change options while the file has problems. A change
keeps the skipped entries of the other options as they are; the new value or the reset of
an option replaces the skipped entries in it.

The problems can be corrected without an edit of the file (Linux and Windows; macOS has the
C ABI only). The banner has the button of the fix of its first problem: **Remove** for an
entry that pytty does not use (an unknown key or section, a shortcut, a variable of `env` or
a colour of `palette_overrides` with a wrong value), and for a wrong value of an option the
words of the reset button of its row, **Reset to the Default** (in a profile: **Reset to the
General Setting**). Its second button is **Open Configuration** when the file has one
problem, and **Show Problems** when it has more: the Problems page of the settings window,
first in its sidebar while the file has problems, lists each problem in the words of the
banner, with its line, what its fix removes and the same button. A problem of an option
leads to the row of the option. A fix removes only the faulty entry, with the comment at the
end of its line; the comments and blank lines above it and the rest of the file stay. An
unknown section with settings and an item of `[[triggers]]`, `[[links.rules]]`,
`[[links.open]]` or `when` go as a whole, so pytty asks first and names the settings that go
(one typo in a trigger does not make the trigger worthless: to keep it, correct the line in the
file). A fix acts on the file as it is now, and only when the entry at that place is still the reported faulty one;
else it writes nothing and pytty reads the file again. A syntax error has no fix: the banner
offers Open Configuration.
";

const OUTRO: &str = "## Commands

`terminal.command` and the `command` of a profile are lists: the program, then its
arguments. An empty list starts your login shell. Each argument is one item, and the
program gets it as it is: no shell splits it at its spaces. Thus `[\"/bin/zsh\", \"-l\"]`
starts zsh with the argument `-l`, but `[\"/bin/zsh\", \"echo hi\"]` gives zsh the one
argument `echo hi`, which zsh reads as the name of a script file. To run a shell command,
give it to the shell's `-c`: `[\"/bin/zsh\", \"-c\", \"echo hi; exec zsh\"]`. The Linux
preferences call the items \"Path to command\", \"Argument 1\", \"Argument 2\"; the Windows
settings show the same names in the empty field, where commas separate the items. The
program is one of these:

- An absolute path, such as `/bin/zsh`.
- A path that starts with `~/`, your home directory.
- A name without a directory, such as `zsh`. pytty looks for it in the `PATH` that the pane
  gets (`terminal.env` and the `env` of the profile can set `PATH`). On Windows pytty looks
  as Windows does: it adds `.exe` to a name without an extension, then looks in the
  directory of pytty, its current directory, the system directories and its `PATH`.

A relative path with a directory, such as `bin/zsh`, gets a warning: new tabs and splits
start in the directory of the current pane, thus pytty does not always find the program.
Inside Flatpak the panes run on the host, so pytty looks for the program on the host, with
the `PATH` of the host.

When the program cannot start (the file does not exist, it is a directory, it is not
executable, or the name is not in `PATH`), the pane starts your login shell, and the config
problem banner (macOS, Linux) shows the program and the reason. pytty checks the programs
when it loads the file, and again when a pane cannot start one, so it also finds a program
that you remove later. The settings windows of Linux and Windows check the program (the
first item) before they write the command; they do not check the arguments. A program typed
with its arguments in the first item (`zsh -l`) is not found; these settings windows then
show how to write it as items (Linux: a \"Split into Arguments\" button, Windows: the
status line).

When a command of this file or your login shell ends less than 3 seconds after it starts,
before you type in its pane, pytty does not close the pane, also with `close_on_exit`:
that is a wrong command or argument, not an exit that you wanted. The pane keeps the output
of the program and adds a line that names the command and its exit status (or signal).
Then:

- A command of this file gives its place to your login shell, in the same pane, and the
  config problem banner names the command, its exit status and its last line of output.
  This applies at start, in new tabs and splits, in restored windows and after a reload.
  The banner line goes when the file has another command.
- Your login shell (no command, or in the place of one) stays ended, and Ctrl+D closes
  the pane. A pane that stays because `close_on_exit` is `false` does the same.

The program of a link (a rule of `links.open`, the editor) in a window or a tab also stays
ended, but only when it ends with an error: a viewer that ends with status 0 closes its pane.
A command that a script gives closes its pane as before. Typed
input decides first: a shell that you end with `exit` or Ctrl+D closes its pane, also
one second after it started. For your login shell and a command of this file the exit status
does not decide: `exit` gives the status of
the last command, and a program such as `true` ends with status 0 but leaves nothing to
see.

## Profiles

`[profiles.<name>]` tables are named overrides for new sessions; `default_profile` picks
the one new sessions use, `hotkey.profile` the one for the hotkey window. The Profiles page
of the settings window makes, edits, renames and deletes profiles in this file, with your
comments kept; you can also edit this file, or import the profiles of iTerm2 or Windows
Terminal (below). The settings windows show `default_profile` and `hotkey.profile` as a
list of the profiles of this file and \"None\" (unset). A name that is not a profile is a
warning, and the settings windows show it as missing.

A rename changes the name also in `default_profile`, `hotkey.profile` and the `profile` of
`[[triggers]]`. A delete removes these entries when they name the profile, and the
triggers that run only in it. A profile name can be any text without a control character
or a space at the start or end, and two profiles cannot have names that differ only in
case. A name that is not a bare TOML key is quoted: `[profiles.\"My Work\"]`.

The settings outside `[profiles]` are a profile too. Its name is `Default`, and it has no
table. `default_profile`, `hotkey.profile` and the `profile` of a trigger can name it: with
`hotkey.profile = \"Default\"` the hotkey window uses the general settings also when
`default_profile` names another profile. A new profile cannot have the name `Default` or
`PyTTY Default`, in any case. When the file already has a table `[profiles.Default]`, which
an import from iTerm2 of an earlier version can make, the table keeps its name and the
built-in profile is `PyTTY Default`. An import does not change the general settings.

```toml
[profiles.work]
command = [\"/bin/bash\", \"-l\"]      # instead of terminal.command
cwd = \"~/work\"
env = { AWS_PROFILE = \"work\" }     # added to terminal.env
dark_theme = \"nord\"                # instead of theme.dark
light_theme = \"nord-light\"         # instead of theme.light
colors = { background = \"#101820\" } # over all other colours
font_family = \"Iosevka\"
font_size = 14.0                    # scaled by the zoom of the pane
font_weight = 500                   # instead of font.weight
font_bold_weight = 800              # instead of font.bold_weight
ligatures = false                   # instead of font.ligatures
font_features = [\"ss01\"]            # instead of font.features
font_variations = [\"wdth=87.5\"]     # instead of font.variations
line_height = 1.1                   # instead of font.line_height
cell_width = 1.0                    # instead of font.cell_width
badge = \"WORK\"                      # large translucent label in the pane
background_image = \"~/work.png\"     # instead of background.image
background_opacity = 0.3            # instead of background.opacity
background_fit = \"contain\"          # instead of background.fit
cursor_style = \"bar\"                # instead of terminal.cursor_style
cursor_blink = true                 # instead of terminal.cursor_blink
bold_is_bright = true               # instead of terminal.bold_is_bright
timestamps = true                   # instead of terminal.timestamps
option_as_alt = \"left\"              # instead of terminal.option_as_alt (macOS)
close_on_exit = false               # instead of terminal.close_on_exit
when = [{ host = \"*.corp.example.com\" }, { cwd = \"~/work/**\", command = \"*vim\" }]
```

`when` switches panes to the profile automatically while a rule matches and back when none
does: every field set in a rule must match (`host`, `user`, `cwd`, `command`; globs). The
profile's colours, schemes, font, badge, background image, timestamps, bold colours, closing
on exit and per-profile keybindings then apply to the pane. The command, the directory, the
environment, the cursor and Option as Alt apply only to a pane that starts with the profile,
and a change of them in the file applies to new panes. Details in
[scripting.md](scripting.md#automatic-profile-switching).

`[profiles.<name>.keybindings]` overrides or unbinds send-to-terminal keybindings for panes
using that profile (single chords only; `send_escape:`, `send_text:`, `send_hex:` with
optional `primary:`, or `unbind`; see [Keybindings](#keybindings)).

```toml
[profiles.legacy.keybindings]
\"ctrl+left\" = \"unbind\"
\"alt+backspace\" = \"send_hex:1b 7f\"
```

## Triggers

`[[triggers]]` match a regular expression (Rust `regex` syntax) against each logical output
line (soft wraps joined) and act on it. Triggers run off the output fast path.

```toml
[[triggers]]
regex = 'error: (.*)'
action = \"highlight\"        # highlight | notify | send_text | set_user_var | mark
color = \"#5c1f1f\"           # highlight: background of the match (default: search colour)
text_color = \"white\"        # highlight: text colour of the match (default: unchanged)
text = \"$1\"                 # notify: body; send_text: text; set_user_var: value ($0, $1..)
var = \"status\"              # set_user_var: variable name
instant = false             # also match a line while it is still being printed
profile = \"prod\"            # only in panes using this profile (automatic switching too)
```

Invalid regexes, colours and missing fields are warnings with the line and column; the
trigger is skipped. Fields the action does not use are reported too. A settings window adds,
changes, removes and reorders the triggers (the Triggers page of the Linux preferences) and
writes the file with the comments kept ([core-api.md](core-api.md#triggers-and-link-rules-as-entries)).

## Other machines

pytty can show the terminals of other machines that run `tyttyy`. A terminal there continues when
pytty quits or the network goes away. Each `[[hosts]]` entry is a machine in the machines list of
the sidebar:

```toml
[[hosts]]
name = \"main\"
transport = [\"koppi\", \"connect\", \"main\"]
move_command = [\"koppi-sync\", \"move\"]
```

| Key | Default | Meaning |
|---|---|---|
| `name` | | The name in the machines list, and for `pytty new-tab --host` |
| `transport` | `[\"ssh\", \"<name>\", \"tyttyy\", \"serve\"]` | The command that connects its stdin and stdout to `tyttyy serve` on the machine. `[\"unix\", \"<path>\"]` connects to a Unix socket instead (macOS, Linux, iOS), and `[\"tcp\", \"<machine>:9092\"]` to a `tyttyy listen` in the tailnet, without ssh ([cluster.md](cluster.md)) |
| `move_command` | | The command of this computer that moves the programs of a tab to the machine and back. Without it, only a tab with no program can move |
| `udp` | `true` | Change to UDP after the SSH handshake. Not used with `transport` |
| `predictive_echo_ms` | `50` | Show typed text before the machine echoes it, from this latency |

On a slow connection typed text and deletions show at once, underlined, until the machine answers, as in mosh. This
works where the program is known to echo what you type at the cursor: at a prompt after its first command, in the
field of an agent, or in the insert mode of an editor. A password never shows. After Tab, Enter or an arrow key the
next text waits for the answer, because only the machine knows the line then.

- Each machine has its own spaces. A new tab, split, space or window starts on the machine on
  screen. A tab with a command or a directory of its own starts on this computer.
- When the machine does not answer, no terminal opens, and pytty says so.
- When the connection ends, pytty connects again until the machine answers, and then sends what
  you typed in the meantime. Restored panes wait for the machine in the same way.

### The move command

A program cannot move while it runs. When the user moves a tab to another machine, pytty starts
the move command on this computer. The command ends the programs of the tab, brings their files to
the other machine, and says how each one continues there. It gets one JSON object on stdin:

```json
{\"from\": null, \"to\": \"main\", \"panes\": [
  {\"pid\": 4242, \"session\": \"1a2b\", \"cwd\": \"/home/me/site\", \"command\": [\"claude\"]}]}
```

- `from` and `to` are names of `[[hosts]]`, and `null` is this computer. Between two other machines,
  pytty uses the command of `to`.
- Without a command here, another pytty of the [cluster](cluster.md#moves) that has one does the move.
- `pid` is the first process of the pane, on the machine of the pane, or `null` when it ended. `session` is its `tyttyy`
  session or `null`. `cwd` can be `null`. `command` is empty when only a shell runs, and always for a
  pane of another machine.

The answer on stdout has an item for each pane, in the same order:

```json
{\"panes\": [{\"cwd\": \"/home/me/site\", \"command\": [\"claude\", \"--resume\", \"0eb3\"]}]}
```

With no `command`, a shell starts in `cwd`. A shell also starts when the command ends. When the move
is not possible, the command exits with a status that is not 0, and pytty shows the last line of
its stderr. If it ended programs before that, it can print the answer with `back` in the place of
`command`: the commands that continue the programs where they were.

## Importing from iTerm2

`pytty import iterm2` reads iTerm2's preferences
(`~/Library/Preferences/com.googlecode.iterm2.plist`) and dynamic profiles
(`~/Library/Application Support/iTerm2/DynamicProfiles`) and writes them into this file,
keeping your comments; `--dry-run` prints the diff instead, `--plist`, `--dynamic-profiles`
and `--config` pick other files. iTerm2's files are only read.

- Every profile becomes `[profiles.<name>]`: font family and size, ligatures and spacing,
  cursor, Option-as-Alt, closing on exit, command, working directory, badge and automatic
  profile switching rules (`when`). A profile with the name `Default` becomes
  `[profiles.\"iTerm2 Default\"]`, because `Default` is the built-in profile.
- The default profile becomes `default_profile`, when this file does not have it yet.
- The general settings do not change. Transparency and blur, window size, bell, copy on
  select, confirm quit and the undo time are for all profiles in pytty: the list at the end
  names the value and the page of the settings window to set it on.
- The smart selection rules of the default profile that open a URL or file become
  `[[links.rules]]`.
- Triggers (highlight, notification, send text, mark) become `[[triggers]]`, scoped to their
  profile.
- `GlobalKeyMap` entries that send escape sequences, text, or hex bytes (or ignore a pytty
  default) become `[keybindings]`, and each profile's `Keyboard Map` becomes
  `[profiles.<name>.keybindings]` (dropping profile entries shadowed by `GlobalKeyMap`).
- The hotkey window profile becomes `[hotkey]`.

Key bindings, the hotkey window, link rules and the triggers of the default profile apply to
all profiles of pytty. Everything else is listed at the end, with the reason. Fonts are stored
by PostScript name in iTerm2; check the guessed family names the report mentions.

## Importing from Windows Terminal

`pytty import windows-terminal` reads Windows Terminal's `settings.json` (comments and
trailing commas allowed) from the install used last: the Store package
(`%LOCALAPPDATA%\\Packages\\Microsoft.WindowsTerminal_8wekyb3d8bbwe\\LocalState`, also Preview
and Canary) or an unpackaged install (`%LOCALAPPDATA%\\Microsoft\\Windows Terminal`).
`--settings` picks another file, `--dry-run` prints the diff, `--config` picks the pytty
file. `settings.json` is only read.

- Every visible profile becomes `[profiles.<name>]` with what it sets and what it gets from
  `profiles.defaults`; its own settings win. These are the command line, starting directory
  (`%USERPROFILE%` as `~`, other `%VARIABLES%` expanded), environment, font face, size,
  weight, features and axes, colour scheme (light and dark pairs too), colour overrides,
  cursor shape, bright bold text, background image and closing on exit. Schemes are written to
  `themes/wt-<name>.toml`, the built-in ones (Campbell, One Half Dark...) included. WSL and
  PowerShell profiles that Windows Terminal generates get `wsl.exe -d <name>` and `pwsh.exe`.
- A profile with the name `Default` becomes `[profiles.\"Windows Terminal Default\"]`, because
  `Default` is the built-in profile.
- The default profile becomes `default_profile`, when this file does not have it yet.
- The general settings do not change. Opacity and acrylic, padding, bell, window size, copy on
  select, confirm close and the light/dark theme are for all profiles in pytty: the list at the
  end names the value and the page of the settings window to set it on.
- Key bindings (`actions` and `keybindings`, also the 1.21 form with ids) whose command
  pytty has — including `sendInput` — become `[keybindings]`, unbound keys `\"unbind\"`.
- The quake window (`quakeMode` or `globalSummon` of `_quake`) becomes `[hotkey]`: its key,
  at the top, half the screen, its dropdown duration, monitor and desktop.

Key bindings and the hotkey window apply to all profiles of pytty. Everything else is listed at
the end, with the reason. Only what `settings.json` says is imported: a scheme or quake key you never set stays pytty's default.

## Keybindings

`[keybindings]` maps shortcuts to action ids, layered over the platform defaults (Cmd on
macOS, Ctrl+Shift elsewhere, with the exceptions of ADR 0033: the prefix `ctrl+f`, the
agent chords `alt+shift+up` and `alt+shift+down`, and the space chords
`ctrl+1` to `ctrl+9`, `alt+up`, `alt+down`, `ctrl+shift+s` and `ctrl+shift+b`);
`\"unbind\"` removes a default. Shortcut syntax and the action list are in
[core-api.md](core-api.md#actions).

Entries apply in file order (ADR 0009). Menus show the shortcut from the last entry of an action,
before its defaults. To give an action more than one shortcut, add more entries.

A shortcut can also be a key sequence of two keys, one after the other (ADR 0029):
`\"ctrl+g t\"` is Ctrl+G, then T. `prefix` in a sequence is the key of `[keys] prefix`:
`\"prefix+c\"` is the same as `\"<prefix> c\"`, and `\"prefix+prefix\"` is the prefix two
times. A change of the prefix moves all these sequences, and with no prefix they are off.
After the first key pytty waits for the second key with no time limit; Esc or a key with no
sequence ends the wait and does nothing, so Escape cannot be a second key. A key that starts a sequence is not a shortcut
alone: a default shortcut on it gives way to the sequence, and an entry of the file wins over
a sequence that starts with its key (the sequence is off, and pytty reports it). An entry on
the prefix key itself turns the prefix off, and the problem has the fix \"Turn the Prefix
Off\". `\"unbind\"` on the prefix key does not turn the prefix off: pytty reports it, with the
same fix. `send_prefix` sends the prefix key to the program.

The Keyboard Shortcuts page of the Linux preferences edits this table. A new shortcut
replaces only the shortcut that the action shows: it writes `\"<shortcut>\" = \"<action>\"`
at the end of the table, and `\"unbind\"` when the old shortcut is a default. The other
shortcuts of the action stay. Adding another shortcut writes the entry at the end of the table
and keeps all shortcuts of the action, so the added one is the one that menus show; removing
one shortcut removes its entries, and writes `\"unbind\"` when it is a default. A shortcut that
another action has moves to the action. Revert removes the entries of the action, so all its
defaults apply again. Comments in the file stay.

```toml
[keybindings]
\"cmd+alt+t\" = \"new_tab\"
\"cmd+k\" = \"unbind\"
\"ctrl+left\" = \"primary:send_escape:b\"
\"alt+backspace\" = \"send_hex:1b 7f\"
\"ctrl+shift+g\" = 'send_text:git status\\r'
```

### Send-to-terminal keybindings

A keybinding value can send bytes directly to the terminal instead of running an app action
(ADR 0036):

- `send_escape:<value>` sends `0x1b` (`ESC`) followed by the literal UTF-8 bytes of `<value>`
  (no backslash unescaping).
- `send_text:<value>` sends UTF-8 bytes after decoding `\\n`, `\\r`, `\\t`, `\\e`, `\\0`, `\\xHH`,
  and `\\\\`. Single-quoted TOML strings (`'send_text:git status\\r'`) avoid doubling
  backslashes.
- `send_hex:<value>` sends space-separated hex bytes (`1b 62` or `0x1b 0x62`, case-insensitive).
- Prefixing any of the three with `primary:` restricts the binding to the primary screen
  while kitty keyboard flags are off (full-screen TUI programs and kitty-protocol programs
  receive the standard encoded key instead).

By default on all three platforms, `\"ctrl+left\" = \"primary:send_escape:b\"` and
`\"ctrl+right\" = \"primary:send_escape:f\"` move by word in shells and readline programs over
SSH without remote shell configuration. Write `\"ctrl+left\" = \"unbind\"` (globally or in
`[profiles.<name>.keybindings]`) or remove it in Settings to disable it.

Precedence for a key press in a pane: (1) global app shortcuts and key sequences in
`[keybindings]`, (2) per-profile `[profiles.<name>.keybindings]` (send bindings or `unbind`),
(3) global send bindings in `[keybindings]`, (4) platform default send bindings.

Settings windows include three scoped reset buttons: **Reset Keybindings to Defaults**
(Keyboard Shortcuts page, with an optional checkbox to also clear per-profile keybindings,
plus a section-level **Reset Send Bindings**), **Reset Profile to General Settings**
(Profiles page), and **Reset All Settings to Defaults** (Terminal page; replaces
`config.toml` with defaults and keeps custom colour schemes in `themes/`).

Broadcast input has one default shortcut: `cmd+shift+i` (`ctrl+shift+i` on Windows and
Linux) is `broadcast_toggle`, the panes of the tab on screen; held down it opens the
chooser of wider scopes. `broadcast_window` and `broadcast_tab`, which had `cmd+shift+i`
and `cmd+alt+i` before, have no default and can be bound:

```toml
[keybindings]
\"cmd+alt+i\" = \"broadcast_tab\"
\"cmd+ctrl+i\" = \"broadcast_window\"
```

## Colour schemes and appearance

A user changes colours through colour schemes, so no settings window has a page for
`[colors]`, `[dark_colors]` and `[light_colors]` (nor for the `colors` of a profile). The
rule is in the core: `config::is_color_override_section(section)` (C ABI
`pytty_config_is_color_override_section`); the three sections stay in the file. A colour
that the file sets wins over the scheme, so each settings window lists the colours that the
file sets (an option of these sections whose value is not its default) with a Remove button,
which calls `set_config(key, Unset)`.

Colours are layered: the scheme for the current appearance (`theme.dark` or
`theme.light`), then `[colors]`, then `[dark_colors]` or `[light_colors]`, then the
profile's `colors`. By default pytty uses the dark appearance (`theme.appearance = \"dark\"`);
with `theme.appearance = \"system\"` the terminal follows the OS light/dark setting and
switches live.

A scheme name is a built-in scheme or a file in the themes directory: `<name>.toml` with
the keys of `[colors]`, or an iTerm2 `<name>.itermcolors` preset (presets with separate
light and dark colours use the matching variant). A file named like a built-in scheme
replaces it. Settings windows can import `.itermcolors` files, converting them to TOML.

Built-in schemes:

";

/// The reference as Markdown.
pub fn markdown() -> String {
    let mut out = String::from(INTRO);
    let mut section = None;
    for option in Config::schema() {
        if section != Some(option.section) {
            write_note(&mut out, section);
            section = Some(option.section);
            let header = if option.section.is_empty() {
                "Top level".to_owned()
            } else {
                format!("`[{}]` {}", option.section, option.section_title)
            };
            let _ = write!(
                out,
                "\n## {header}\n\n| Option | Type | Default | Description |\n|---|---|---|---|\n"
            );
        }
        let field = option.key.rsplit('.').next().unwrap_or(&option.key);
        let default = PLATFORM_DEFAULTS
            .iter()
            .find(|(key, _)| *key == option.key)
            .map_or_else(
                || default_text(&option.default),
                |(_, text)| (*text).to_owned(),
            );
        let _ = writeln!(
            out,
            "| `{field}` | {} | {default} | {} |",
            kind_text(option.kind),
            option.help.replace('|', "\\|")
        );
    }
    write_note(&mut out, section);
    out.push('\n');
    out.push_str(OUTRO);
    for scheme in color_schemes(None) {
        let appearance = match scheme.appearance {
            super::Appearance::Dark => "dark",
            super::Appearance::Light => "light",
        };
        let _ = writeln!(out, "- `{}`: {} ({appearance})", scheme.name, scheme.title);
    }
    out
}

/// The note of `section` ([`SECTION_NOTES`]) after its table, if it has one.
fn write_note(out: &mut String, section: Option<&str>) {
    if let Some((_, note)) = SECTION_NOTES.iter().find(|(s, _)| Some(*s) == section) {
        let _ = write!(out, "\n{note}\n");
    }
}

fn default_text(value: &ConfigValue) -> String {
    match value {
        ConfigValue::Unset => "unset".to_owned(),
        ConfigValue::List(items) if items.is_empty() => "`[]`".to_owned(),
        ConfigValue::Table(pairs) if pairs.is_empty() => "`{}`".to_owned(),
        other => code(&other.to_string()),
    }
}

/// Inline code, fenced so a backtick inside (e.g. `ctrl+\``) survives.
fn code(text: &str) -> String {
    if text.contains('`') {
        format!("`` {text} ``")
    } else {
        format!("`{text}`")
    }
}

fn kind_text(kind: OptionKind) -> String {
    match kind {
        OptionKind::Bool => "bool".into(),
        OptionKind::Integer { min, max } => format!("integer, {min} to {max}"),
        OptionKind::Float { min, max } => format!("number, {min} to {max}"),
        OptionKind::Text => "string".into(),
        OptionKind::Choice(choices) => {
            let values: Vec<String> = choices.iter().map(|c| format!("`{}`", c.value)).collect();
            values.join(", ")
        }
        OptionKind::Color => "colour".into(),
        OptionKind::FontFamily => "font family".into(),
        OptionKind::Shortcut => "shortcut".into(),
        OptionKind::ColorScheme => "scheme name".into(),
        OptionKind::Profile => "profile name".into(),
        OptionKind::TextList => "list of strings".into(),
        OptionKind::ColorList => "list of colours".into(),
        OptionKind::Table => "table".into(),
        OptionKind::Environment => "table of strings".into(),
        OptionKind::PercentOrCount { unit } => format!(
            "percentage, `\"{}%\"` to `\"{}%\"`, or {unit}, {} to {}",
            super::schema::PERCENTS.start(),
            super::schema::PERCENTS.end(),
            super::schema::COUNTS.start(),
            super::schema::COUNTS.end()
        ),
    }
}

/// The default shortcuts per platform as a Markdown table, from the core's action table
/// (`docs/user-guide.md` embeds it between markers). The last column is the default key
/// sequences of the prefix, the same on each platform.
pub fn shortcuts_markdown() -> String {
    use crate::action::{Action, KeyBindings, Platform};
    let platforms = [Platform::MacOs, Platform::Windows, Platform::Linux];
    let bindings: Vec<KeyBindings> = platforms
        .iter()
        .map(|p| KeyBindings::defaults(*p))
        .collect();
    let rows: Vec<(String, [String; 4])> = Action::all()
        .into_iter()
        .map(|action| {
            let cell = |i: usize| {
                let labels: Vec<String> = bindings[i]
                    .chords_for(action)
                    .iter()
                    .map(|chord| format!("`{}`", chord.label(platforms[i])))
                    .collect();
                labels.join(", ")
            };
            let sequences: Vec<String> = bindings[0]
                .sequences_for(action)
                .iter()
                .map(|sequence| format!("`{sequence}`"))
                .collect();
            (
                action.title(),
                [cell(0), cell(1), cell(2), sequences.join(", ")],
            )
        })
        .filter(|(_, cells)| cells.iter().any(|c| !c.is_empty()))
        .collect();
    let same_pc = rows.iter().all(|(_, c)| c[1] == c[2]);
    let mut out = String::new();
    if same_pc {
        out.push_str("| Action | macOS | Windows and Linux | Prefix table |\n|---|---|---|---|\n");
    } else {
        out.push_str(
            "| Action | macOS | Windows | Linux | Prefix table |\n|---|---|---|---|---|\n",
        );
    }
    for (title, [mac, win, linux, prefix]) in rows {
        let dash = |c: String| if c.is_empty() { "-".to_owned() } else { c };
        if same_pc {
            let _ = writeln!(
                out,
                "| {title} | {} | {} | {} |",
                dash(mac),
                dash(win),
                dash(prefix)
            );
        } else {
            let _ = writeln!(
                out,
                "| {title} | {} | {} | {} | {} |",
                dash(mac),
                dash(win),
                dash(linux),
                dash(prefix)
            );
        }
    }
    out
}
