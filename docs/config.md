# Configuration reference

<!-- Generated from the schema in crates/pytty-core/src/config.rs by the
     `config_reference_is_current` test; edit the schema, then run
     `PYTTY_BLESS=1 cargo test -p pytty-core config_reference`. -->

pytty reads one TOML file. Every option is optional: an empty file is the defaults. The file
is reloaded when saved. Settings windows edit the same file through the core, keeping your
comments and formatting.

| Platform | Config file | Colour schemes | State (never in the config) |
|---|---|---|---|
| macOS, Linux | `$XDG_CONFIG_HOME/pytty/config.toml` (default `~/.config/pytty/config.toml`) | `themes/` next to the config file | `$XDG_STATE_HOME/pytty` (default `~/.local/state/pytty`) |
| Windows | `%APPDATA%\pytty\config.toml` | `themes\` next to the config file | `%LOCALAPPDATA%\pytty` |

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

## Top level

| Option | Type | Default | Description |
|---|---|---|---|
| `default_profile` | profile name | unset | Profile that new windows and tabs use. None: the general settings. |

## `[font]` Font

| Option | Type | Default | Description |
|---|---|---|---|
| `family` | font family | unset | Font family; unset uses the platform's monospace font. |
| `fallback` | list of strings | `[]` | Families tried in order for characters the main font lacks. |
| `size` | number, 4 to 72 | `13` on macOS, `11` on Windows and Linux | Size in points. |
| `weight` | integer, 100 to 900 | `400` | Weight of regular text, 100 (thin) to 900 (black); 400 is normal. |
| `bold_weight` | integer, 100 to 900 | `700` | Weight of bold text. |
| `ligatures` | bool | `true` | Use the font's programming ligatures. |
| `features` | list of strings | `[]` | Extra OpenType features, e.g. `"ss01"`, `"cv05=2"`, `"-zero"`. |
| `files` | list of strings | `[]` | Font files loaded before system fonts, so their families win; `~` is your home. |
| `line_height` | number, 0.5 to 3 | `1.0` | Multiplier on the font's natural line height. |
| `cell_width` | number, 0.5 to 3 | `1.0` | Multiplier on the cell width. |
| `builtin_box_drawing` | bool | `true` | Draw box drawing, block, braille and powerline characters so they join seamlessly. |
| `thicken` | bool | unset | Thicken glyph strokes (macOS font smoothing, emboldening elsewhere); unset follows the platform (macOS: the system's font smoothing setting; elsewhere off). |
| `bold_family` | font family | unset | Family for bold text; unset uses `family` (bold synthesized if it has none). |
| `italic_family` | font family | unset | Family for italic text; unset uses `family`. |
| `bold_italic_family` | font family | unset | Family for bold italic text; unset uses `italic_family`, then `bold_family`. |
| `variations` | list of strings | `[]` | Variable font axes for every style, e.g. `"wdth=87.5"`, `"CASL=1"`; weights come from `weight` and `bold_weight`. |

## `[window]` Window

| Option | Type | Default | Description |
|---|---|---|---|
| `columns` | integer, 10 to 1000 | `100` | Width of a new window in cells, also of a restored window when `[restore] window_frame` is `default`. |
| `rows` | integer, 4 to 500 | `30` | Height of a new window in cells, also of a restored window when `[restore] window_frame` is `default`. |
| `padding` | integer, 0 to 100 | `6` | Space around the grid, in points. |
| `opacity` | number, 0 to 1 | `1.0` | Background opacity, 0.0 (clear) to 1.0 (opaque). |
| `blur` | bool | `false` | Blur what shows through a translucent background (where the platform can). |
| `dim_inactive_panes` | number, 0 to 1 | `0.25` | Dim split panes other than the tab's focused one: a veil of the background colour at this opacity; 0.0 is off. |
| `confirm_close` | bool | `true` | Ask before closing a window with running programs. |
| `undo_close_seconds` | integer, 0 to 3600 | `10` | Seconds to keep a closed pane, tab or window running so Undo Close can bring it back; 0 turns undo off. |
| `tab_order` | `manual`, `attention` | `"manual"` | Keep tabs in manual order, or group them by their most urgent pane. Blocked tabs come first, followed by error, done, and the rest. Each group keeps its manual order. |
| `new_tab_split` | `off`, `right`, `down` | `"off"` | Start each new tab split into two panes, focusing the first pane. `off`: a single pane; `right`: two panes side by side; `down`: two panes stacked. |
| `new_tab_split_ratio` | number, 0.1 to 0.9 | `0.6` | Share of the tab given to the first pane when `new_tab_split` is enabled (0.6 is 60/40). |
| `pane_title_bars` | `split`, `always`, `never` | `"split"` | A title bar on each pane: drag it to move the pane, click its pin to show the pane in every tab. `split`: while a tab shows more than one pane. |
| `menu_bar` | `alt`, `always`, `never` | `"alt"` | Linux: when the menu bar (File, Edit, View, Profiles, Window, Help) shows. `alt`: a tap of the Alt key shows it over the top row, and the terminal keeps its size; `always`: it has its own row above the tabs; `never`: stays hidden and ignores Alt taps. |
| `tab_bar_buttons` | bool | `true` | Show the buttons in the tab bar (Show Spaces, New Space and New Tab on macOS and Linux; the New Tab and Settings buttons on Windows). |

## `[terminal]` Terminal

| Option | Type | Default | Description |
|---|---|---|---|
| `command` | list of strings | `[]` | The program that each new terminal starts, then its arguments, one in each item. Each argument goes to the program as it is: no shell splits it at spaces. Empty: your login shell. |
| `cwd` | string | unset | Starting directory; `~` is your home (the default). |
| `env` | table of strings | `{}` | Extra environment variables. Keep secrets out: use your shell profile or a keychain. |
| `scrollback_mb` | integer, 0 to 65536 | `64` | Scrollback memory budget per session, in MiB; 0 keeps no scrollback. |
| `cursor_style` | `block`, `bar`, `underline` | `"block"` | Cursor shape. |
| `cursor_blink` | bool | `false` | Blink the cursor. |
| `cursor_guide` | bool | `false` | Highlight the cursor's row (colour: `colors.cursor_guide`). |
| `timestamps` | bool | `false` | Show when each line was printed, in a column at the right of the pane: the terminal is 10 columns narrower. No times show while a full-screen program (vim, less, tmux) uses the alternate screen or while the pane is an agent pane. `toggle_timestamps` changes one pane. |
| `timestamp_repeat_mark` | bool | `true` | With timestamps: a line printed in the same second as the line above it shows two thin vertical lines (a ditto mark) in place of the same time, so you see where a burst of output ends. Off: such lines show nothing. |
| `option_as_alt` | `none`, `left`, `right`, `both` | `"none"` | macOS: which Option keys act as Alt/Meta instead of typing special characters. |
| `close_on_exit` | bool | `true` | Close a pane when its program ends. Your login shell or the command of the settings does not close its pane when it ends less than 3 seconds after it starts, before you type in it: the pane shows why it ended, and the command gives its place to your login shell. The program of a link also does not close its pane then, but only when it ends with an error. |
| `grapheme_clustering` | bool | `true` | Treat grapheme clusters (emoji sequences, combining marks) as one character (mode 2027). |
| `bold_is_bright` | bool | `false` | Bold text in colours 0-7 uses the bright variants. |
| `minimum_contrast` | number, 1 to 21 | `1.0` | Raise text to this WCAG contrast ratio against its background; 1.0 is off, 4.5 is AA. |
| `double_click_ms` | integer, 100 to 2000 | `500` | Milliseconds within which clicks count as double and triple clicks. |

## `[theme]` Theme

| Option | Type | Default | Description |
|---|---|---|---|
| `appearance` | `dark`, `light`, `system` | `"dark"` | Always use the dark or light scheme, or follow the system's light/dark appearance. |
| `dark` | scheme name | `"pytty-dark"` | Colour scheme in dark mode: a built-in name or a file in `themes/`. |
| `light` | scheme name | `"pytty-light"` | Colour scheme in light mode. |

## `[colors]` Colors

| Option | Type | Default | Description |
|---|---|---|---|
| `foreground` | colour | unset | Text colour. |
| `background` | colour | unset | Background colour. |
| `cursor` | colour | unset | Cursor colour; unset uses the colour of the text under it. |
| `cursor_text` | colour | unset | Text under a block cursor; unset uses the background. |
| `selection_foreground` | colour | unset | Selected text; unset keeps the text colour. |
| `selection_background` | colour | unset | Selection background; default `#1f3a5c` (dark) or `#b3d7ff` (light). |
| `palette` | list of colours | `[]` | The 16 ANSI colours (0-7 normal, 8-15 bright); fewer entries set a prefix. |
| `palette_overrides` | table | `{}` | Further palette entries by index, 0-255, e.g. `{ 208 = "#ff8700" }`. |
| `search_match` | colour | unset | Search matches. |
| `search_match_active` | colour | unset | The selected search match. |
| `badge` | colour | unset | Badge text; unset uses the foreground. |
| `cursor_guide` | colour | unset | The cursor guide (`terminal.cursor_guide`); default `#a6e8ff`. |

## `[dark_colors]` Dark Colors

| Option | Type | Default | Description |
|---|---|---|---|
| `foreground` | colour | unset | Text colour. |
| `background` | colour | unset | Background colour. |
| `cursor` | colour | unset | Cursor colour; unset uses the colour of the text under it. |
| `cursor_text` | colour | unset | Text under a block cursor; unset uses the background. |
| `selection_foreground` | colour | unset | Selected text; unset keeps the text colour. |
| `selection_background` | colour | unset | Selection background; default `#1f3a5c` (dark) or `#b3d7ff` (light). |
| `palette` | list of colours | `[]` | The 16 ANSI colours (0-7 normal, 8-15 bright); fewer entries set a prefix. |
| `palette_overrides` | table | `{}` | Further palette entries by index, 0-255, e.g. `{ 208 = "#ff8700" }`. |
| `search_match` | colour | unset | Search matches. |
| `search_match_active` | colour | unset | The selected search match. |
| `badge` | colour | unset | Badge text; unset uses the foreground. |
| `cursor_guide` | colour | unset | The cursor guide (`terminal.cursor_guide`); default `#a6e8ff`. |

## `[light_colors]` Light Colors

| Option | Type | Default | Description |
|---|---|---|---|
| `foreground` | colour | unset | Text colour. |
| `background` | colour | unset | Background colour. |
| `cursor` | colour | unset | Cursor colour; unset uses the colour of the text under it. |
| `cursor_text` | colour | unset | Text under a block cursor; unset uses the background. |
| `selection_foreground` | colour | unset | Selected text; unset keeps the text colour. |
| `selection_background` | colour | unset | Selection background; default `#1f3a5c` (dark) or `#b3d7ff` (light). |
| `palette` | list of colours | `[]` | The 16 ANSI colours (0-7 normal, 8-15 bright); fewer entries set a prefix. |
| `palette_overrides` | table | `{}` | Further palette entries by index, 0-255, e.g. `{ 208 = "#ff8700" }`. |
| `search_match` | colour | unset | Search matches. |
| `search_match_active` | colour | unset | The selected search match. |
| `badge` | colour | unset | Badge text; unset uses the foreground. |
| `cursor_guide` | colour | unset | The cursor guide (`terminal.cursor_guide`); default `#a6e8ff`. |

## `[hotkey]` Hotkey Window

| Option | Type | Default | Description |
|---|---|---|---|
| `shortcut` | shortcut | `""` | Global shortcut that shows and hides the hotkey window; empty (the default) keeps the hotkey window off until you set one. |
| `position` | `top`, `bottom`, `left`, `right`, `center`, `fullscreen` | `"top"` | Screen edge it slides in from, or centred or full screen. |
| `screen` | `pointer`, `focused`, `primary` | `"pointer"` | Screen it appears on. |
| `height` | percentage, `"10%"` to `"100%"`, or rows, 1 to 1000 | `"80%"`; `"100%"` at `fullscreen` | A share of the screen in %, or a number of rows. Never more than the screen. |
| `width` | percentage, `"10%"` to `"100%"`, or columns, 1 to 1000 | `"80%"`; `"100%"` at `fullscreen` | A share of the screen in %, or a number of columns; timestamps take 10 of them. Never more than the screen. |
| `animation_ms` | integer, 0 to 1000 | `150` | Slide animation length in milliseconds; 0 turns it off: it shows and hides at once. |
| `hide_on_focus_loss` | bool | `true` | Hide it when another window gets focus. |
| `all_workspaces` | bool | `true` | Show it on every workspace / Space and over full-screen apps. Not on Windows yet. |
| `profile` | profile name | unset | Profile that the hotkey window uses. None: the default profile. |

`height` and `width` are a share of the screen as text with a `%` (`height = "40%"`) or a number of rows or columns (`width = 160`). Both apply at every position but `fullscreen`, and neither is ever more than the screen (its part without panels and docks): on a narrow screen a width of 160 columns becomes the width of the screen. A window that is smaller than the screen along its edge is at the centre of that edge. The number is the size of the whole window with its padding: with timestamps on, the times take 10 of the columns, and on Linux the tab bar, which shows with two tabs or more, takes rows from the terminal; the window keeps its size. The tab strip of Windows, which always shows, comes on top of the rows. pytty counts the rows and columns in the font of the hotkey window (its profile and zoom) at the scale of the screen where it opens.

On Linux the desktop limits some options; the settings window says so on each row. On GNOME on Wayland, GNOME chooses where the window opens and on which screen: `position` sets only its shape (wide, tall, centred or full screen), and `screen`, `animation_ms` and `all_workspaces` have no effect, unless pytty's GNOME Shell extension is installed (Preferences > Window > GNOME Shell): then `position`, `screen` and `all_workspaces` work, and there is no animation: the hotkey window always shows and hides at once (`animation_ms` has no effect on GNOME). On KDE Plasma, Sway and Hyprland, `pointer` and `focused` both let the desktop choose the screen, and the window is on every workspace. On X11 every option works. Details: [linux.md](linux.md#quick-terminal-and-global-hotkey).

## `[notifications]` Notifications

| Option | Type | Default | Description |
|---|---|---|---|
| `desktop` | bool | `true` | Show desktop notifications programs send (OSC 9, OSC 777). |
| `agent_finished` | bool | `false` | Notify when an agent finishes (OSC 7501 `done`). |
| `long_command_seconds` | integer, 0 to 86400 | `10` | Notify when a command that ran at least this many seconds finishes; 0 is off. Needs shell integration. |
| `only_when_unfocused` | bool | `true` | Only notify while the pane is not focused. |
| `bell` | `sound`, `visual`, `both`, `none` | `"sound"` | What the bell does. |
| `bell_attention` | bool | `true` | Ask for attention (bounce the Dock icon, flash the taskbar) when a background window rings. |

## `[clipboard]` Clipboard

| Option | Type | Default | Description |
|---|---|---|---|
| `copy_on_select` | bool | `true` | Copy selected text as soon as it is selected (Linux always fills the primary selection too). |
| `confirm_paste` | bool | `true` | Ask before a multi-line paste that the program would run at once. zsh, fish and most editors take a paste as text, so pytty does not ask there. |
| `osc52_read` | `ask`, `deny`, `allow` | `"ask"` | Programs reading the clipboard through OSC 52. |
| `osc52_write` | bool | `true` | Let programs write the clipboard through OSC 52 (e.g. copying in remote vim or tmux). |

## `[links]` Links

| Option | Type | Default | Description |
|---|---|---|---|
| `editor` | string | `""` | Command that opens the config file and the files that you click, but not folders and images: `{path}`, `{line}` and `{column}` are filled in; empty uses the default application of the system. A rule of `links.open` can select another program for a file that you click. |
| `editor_in_terminal` | bool | `false` | Run the editor in a new tab (for terminal editors such as vim). |
| `handlers` | table | `{}` | Detached commands for OSC 8 hyperlinks, keyed by lowercase URI scheme, e.g. `{ issue = ["tracker", "open", "{url}"] }`. Each argument keeps its spacing. `{url}` expands to the original URI in arguments only. With no placeholder the URI is appended. |
| `rules` | table | `{}` | Extra `[[links.rules]]` (name, regex, then url or action), tried before the built-in ones. The file action checks the local disk only when the last OSC 7 directory is local or no host was reported. OSC 8 links work on any host. |
| `open` | table | `{}` | `[[links.open]]` rules (name, kind, pattern, open, program): the first one that matches a link selects what opens it. |

### `[[links.open]]`: the program that opens a link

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
```

## `[badge]` Badge

| Option | Type | Default | Description |
|---|---|---|---|
| `opacity` | number, 0 to 1 | `0.25` | Badge opacity, 0.0 to 1.0 (its colour is `colors.badge`). |
| `position` | `top-right`, `top-left`, `bottom-right`, `bottom-left` | `"top-right"` | Corner it sits in. |

## `[background]` Background Image

| Option | Type | Default | Description |
|---|---|---|---|
| `image` | string | unset | Image file (PNG, JPEG...) under the text; `~` is your home. Unset: none. |
| `opacity` | number, 0 to 1 | `0.5` | How much the image covers the background colour, 0.0 to 1.0 (window opacity applies on top). |
| `fit` | `cover`, `contain`, `stretch`, `tile` | `"cover"` | How the image fills the pane. |

## `[startup]` Startup

| Option | Type | Default | Description |
|---|---|---|---|
| `run` | list of strings | `[]` | Program and arguments to run detached once after the initial windows are ready, including session restore. Empty disables it. A bare program is found on the app's PATH. The command gets the app's scripting socket when available. |

## `[restore]` Session Restore

| Option | Type | Default | Description |
|---|---|---|---|
| `enabled` | bool | `true` | Reopen the windows of the last session at launch, with their tabs, splits, directories and maximized or full screen state, and with the size and place that `window_frame` gives them: the windows open at quit, or the last window you closed when pytty ended with it (saved in the private state directory, never in the config). |
| `window_frame` | `last`, `default` | `"last"` | Where a restored window opens. `last`: with the size that it had, and on its screen at its place where the desktop permits. `default`: as a new window, with the Columns and Rows of the Window settings. A maximized or full screen window keeps that state. |
| `contents` | bool | `false` | Also restore each terminal's screen and scrollback. Off by default: scrollback can hold secrets, and it is stored unencrypted in the state directory (private to you: 0700 directory and 0600 files on macOS and Linux, your per-user folder on Windows). |
| `processes` | bool | `true` | Keep the programs in the panes running when the app quits, crashes or is updated, and show them again at the next launch (macOS and Linux, on Windows only the terminals on a server; needs `enabled`). Uses the standalone `tyttyy` backend when installed and falls back to the bundled `pytty-ptyd` daemon; while no app runs it keeps the end of each program's output (4 MiB) and the terminal's screen and scrollback. Closing a pane, tab or window ends its programs as always, except the close button (or Alt+F4) of the last window on Linux and Windows, which quits as Quit does when programs run on; `quit_and_end_programs` quits and ends them all. Off: programs end with the app. |
| `show_new_sessions` | bool | `false` | Show a terminal that starts somewhere else, for example in the web version or in pytty on another computer, as a new tab here too: each running `tyttyy` session of this computer and of the `[[hosts]]` that no pane shows gets a tab, without a change of what is on screen. pytty connects to all `[[hosts]]` at launch. The tab shows the same terminal, so closing it ends the program for all. Needs `enabled` and `processes`: without them, quitting would end the terminals of the others. It is always on with `[cluster]`. |
| `skip` | list of strings | `[]` | Omit panes running these foreground program names at save time, including their scrollback. Names match exactly (on Windows, case and a final `.exe` are optional). On macOS a program has two names, and either one matches: the name of the file that runs (`2.1.345` for the `claude` of the installer, `node` for `pi`) and the name that started it (`argv[0]`: `claude`, or the title that `pi` sets). An unknown foreground program is kept. |
| `commands` | bool | `true` | Restart each pane's command and environment when its process is no longer running (for example after a restart of the computer). Both panes started with a custom command or environment and foreground programs running inside a shell are saved unencrypted in the private state directory (0700 directory and 0600 files on macOS and Linux, your per-user folder on Windows) with their non-ephemeral environment changes. Turn this off if you do not want command lines or per-pane environment variables saved to disk. Commands listed in `skip_commands` are not restarted, and neither are the programs that `quit_and_end_programs` ended. |
| `skip_commands` | list of strings | `["rm", "rmdir", "mv", "cp", "dd", "mkfs", "shred", "wipefs", "fdisk", "parted", "kill", "killall", "pkill", "reboot", "poweroff", "shutdown", "halt", "sudo", "su", "doas", "passwd", "chmod", "chown", "git", "cargo", "rustc", "just", "make", "cmake", "ninja", "npm", "pnpm", "yarn", "pip", "pip3", "uv", "dnf", "apt", "apt-get", "pacman", "rpm", "flatpak", "podman", "docker", "systemctl", "time", "nice", "nohup", "timeout", "xargs", "watch", "strace", "ltrace", "clear", "exit", "logout"]` | Foreground command names that are not restarted by `commands` (destructive, one-shot, or privilege-escalation tools). Names match the command basename (on Windows, case and `.exe` are optional). Panes explicitly launched with a custom command still come back. |

## `[shell_integration]` Shell Integration

| Option | Type | Default | Description |
|---|---|---|---|
| `enabled` | bool | `true` | Load pytty's integration into zsh, bash 4.4+, fish, nushell and PowerShell automatically (nothing to install). On other machines: zsh and bash. |
| `features` | list of strings | `["marks", "cwd", "host", "title"]` | What shells report: `marks` (prompts and commands), `cwd` (directory), `host` (user@host), `title`. |

## `[images]` Images

| Option | Type | Default | Description |
|---|---|---|---|
| `memory_limit_mb` | integer, 0 to 65536 | `320` | Memory for inline images per screen, in MiB; the oldest are dropped when it runs out. 0 turns inline images off. |
| `downloads` | `ask`, `deny` | `"ask"` | Files programs send to download: `ask` before saving, or `deny` them. |

## `[keys]` Keys

| Option | Type | Default | Description |
|---|---|---|---|
| `prefix` | shortcut | `"ctrl+f"` | A key that starts key sequences, as in tmux and herdr: `prefix+a` in `[keybindings]` means this key, then `a`. pytty waits for the second key with no time limit; Esc cancels. The prefix key does not go to the program: `prefix+f` types it there. Empty: no prefix, the `prefix+` sequences are off, and the key goes to the program. |

## `[sidebar]` Sidebar

| Option | Type | Default | Description |
|---|---|---|---|
| `show` | `auto`, `always` | `"auto"` | When a window shows its sidebar by default. `auto`: with two or more spaces; `always`: also with one space. Show Sidebar (`toggle_sidebar`) overrides one window, until this setting changes. |
| `width` | integer, 140 to 960 | `200` | Default width of the sidebar in logical pixels (points on macOS), 140 to 960. Dragging the edge changes one window, until this setting changes. |
| `agents_scope` | `space`, `all`, `window` | `"space"` | The agent panes of the `space` on screen, of `all` windows, or of the `window`. Next Agent and Previous Agent follow it. First Agent by Priority looks in all windows with `space` too. |
| `agents_sort` | `spaces`, `priority` | `"spaces"` | `spaces` (Grouped): the order of the windows, spaces and tabs, with a heading row for each space. `priority` (Priority): needs you, failed, finished, working, idle, unknown, and in each of these the newest work first (to look at a result does not count). Sort Agents by Priority (`toggle_agents_sort`) changes the order of one window, until this setting changes. |
| `agent_programs` | list of strings | `["claude", "codex", "agy", "antigravity", "pi", "opencode"]` | Foreground program names that make a pane an agent pane. A pane whose program reports its state (OSC 7501) or a status (OSC 21337) is an agent pane also without its name here. Names match exactly (on Windows, case and a final `.exe` are optional), and on macOS the name of the file that runs or the name that started the program (the `claude` of the installer runs a file `2.1.345`; the Homebrew cask of `agy` runs `antigravity`). Linux keeps only the first 15 characters of a program name, so a longer name never matches there. Empty: only the reports make agent panes. |
| `navigation_follows` | bool | `false` | In navigation mode (`navigate_sidebar`), show each space and agent pane while the selection moves; Esc goes back to the pane where the mode started. Off: the window changes only at Enter. An agent pane of another window shows only at Enter. |

## `[cluster]` Shared Tabs

| Option | Type | Default | Description |
|---|---|---|---|
| `enabled` | bool | `false` | Show the same machines, spaces and tabs as pytty on your other computers and your phone. They connect through Tailscale. Each one keeps its own tab on screen. A terminal that runs with no tab gets one, quitting pytty ends no program, and closing a tab ends its programs for all. Only the devices in `~/.config/tyttyy/devices` can connect to this computer: without that list, none. Needs `tyttyy` on each computer. How to set it up: docs/cluster.md. |
| `name` | string | `""` | The name of this computer on the others. Give each one its own name, and keep it: the terminals are known by it. Empty: the host name. |
| `owner` | string | `""` | The Tailscale login of the only user who can connect. Empty: the login of this computer. |
| `peers` | list of strings | `[]` | Tailscale names of your other computers. One is enough: pytty learns about all others from it. |

## `[web]` Web Page

| Option | Type | Default | Description |
|---|---|---|---|
| `enabled` | bool | `false` | Show this pytty as a web page, for a phone or another computer. It answers only on this computer, at `127.0.0.1`; `tailscale serve` brings it to your other devices. Only your devices in the file `~/.config/tyttyy/devices` get in, because the page is a shell on this computer: docs/web.md. |
| `port` | integer, 1 to 65535 | `9090` | The port of the web page. |
| `link_ports` | string | `""` | Ports for links to servers on this computer and on the other machines, such as `9001-9008`: a link to `http://127.0.0.1:3000` in a terminal then opens in the browser through one of them. `tailscale serve` must bring out each one with the same number. Empty: such links do not open. |
| `agent` | string | `""` | The command of the New Agent button of the page, such as `claude`. It runs in your shell on the machine that the page shows. Empty: no button. |

## `[agent_commands]` Agent Commands

| Option | Type | Default | Description |
|---|---|---|---|
| `claude` | list of strings | `["/clear", "/resume", "/model", "/remote-control"]` | The commands behind the `/` button of a conversation with Claude Code, in the order of the menu. An entry can be any text, also a message; a tap sends it at once. Empty: only the way to edit them. |
| `codex` | list of strings | `["/clear", "/resume", "/model", "/status"]` | The same for Codex. |
| `antigravity` | list of strings | `["/clear", "/resume", "/model", "/usage"]` | The same for Antigravity. |

## Commands

`terminal.command` and the `command` of a profile are lists: the program, then its
arguments. An empty list starts your login shell. Each argument is one item, and the
program gets it as it is: no shell splits it at its spaces. Thus `["/bin/zsh", "-l"]`
starts zsh with the argument `-l`, but `["/bin/zsh", "echo hi"]` gives zsh the one
argument `echo hi`, which zsh reads as the name of a script file. To run a shell command,
give it to the shell's `-c`: `["/bin/zsh", "-c", "echo hi; exec zsh"]`. The Linux
preferences call the items "Path to command", "Argument 1", "Argument 2"; the Windows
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
show how to write it as items (Linux: a "Split into Arguments" button, Windows: the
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
list of the profiles of this file and "None" (unset). A name that is not a profile is a
warning, and the settings windows show it as missing.

A rename changes the name also in `default_profile`, `hotkey.profile` and the `profile` of
`[[triggers]]`. A delete removes these entries when they name the profile, and the
triggers that run only in it. A profile name can be any text without a control character
or a space at the start or end, and two profiles cannot have names that differ only in
case. A name that is not a bare TOML key is quoted: `[profiles."My Work"]`.

The settings outside `[profiles]` are a profile too. Its name is `Default`, and it has no
table. `default_profile`, `hotkey.profile` and the `profile` of a trigger can name it: with
`hotkey.profile = "Default"` the hotkey window uses the general settings also when
`default_profile` names another profile. A new profile cannot have the name `Default` or
`PyTTY Default`, in any case. When the file already has a table `[profiles.Default]`, which
an import from iTerm2 of an earlier version can make, the table keeps its name and the
built-in profile is `PyTTY Default`. An import does not change the general settings.

```toml
[profiles.work]
command = ["/bin/bash", "-l"]      # instead of terminal.command
cwd = "~/work"
env = { AWS_PROFILE = "work" }     # added to terminal.env
dark_theme = "nord"                # instead of theme.dark
light_theme = "nord-light"         # instead of theme.light
colors = { background = "#101820" } # over all other colours
font_family = "Iosevka"
font_size = 14.0                    # scaled by the zoom of the pane
font_weight = 500                   # instead of font.weight
font_bold_weight = 800              # instead of font.bold_weight
ligatures = false                   # instead of font.ligatures
font_features = ["ss01"]            # instead of font.features
font_variations = ["wdth=87.5"]     # instead of font.variations
line_height = 1.1                   # instead of font.line_height
cell_width = 1.0                    # instead of font.cell_width
badge = "WORK"                      # large translucent label in the pane
background_image = "~/work.png"     # instead of background.image
background_opacity = 0.3            # instead of background.opacity
background_fit = "contain"          # instead of background.fit
cursor_style = "bar"                # instead of terminal.cursor_style
cursor_blink = true                 # instead of terminal.cursor_blink
bold_is_bright = true               # instead of terminal.bold_is_bright
timestamps = true                   # instead of terminal.timestamps
option_as_alt = "left"              # instead of terminal.option_as_alt (macOS)
close_on_exit = false               # instead of terminal.close_on_exit
when = [{ host = "*.corp.example.com" }, { cwd = "~/work/**", command = "*vim" }]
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
"ctrl+left" = "unbind"
"alt+backspace" = "send_hex:1b 7f"
```

## Triggers

`[[triggers]]` match a regular expression (Rust `regex` syntax) against each logical output
line (soft wraps joined) and act on it. Triggers run off the output fast path.

```toml
[[triggers]]
regex = 'error: (.*)'
action = "highlight"        # highlight | notify | send_text | set_user_var | mark
color = "#5c1f1f"           # highlight: background of the match (default: search colour)
text_color = "white"        # highlight: text colour of the match (default: unchanged)
text = "$1"                 # notify: body; send_text: text; set_user_var: value ($0, $1..)
var = "status"              # set_user_var: variable name
instant = false             # also match a line while it is still being printed
profile = "prod"            # only in panes using this profile (automatic switching too)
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
name = "main"
transport = ["koppi", "connect", "main"]
move_command = ["koppi-sync", "move"]
```

| Key | Default | Meaning |
|---|---|---|
| `name` | | The name in the machines list, and for `pytty new-tab --host` |
| `transport` | `["ssh", "<name>", "tyttyy", "serve"]` | The command that connects its stdin and stdout to `tyttyy serve` on the machine. `["unix", "<path>"]` connects to a Unix socket instead (macOS, Linux, iOS), and `["tcp", "<machine>:9092"]` to a `tyttyy listen` in the tailnet, without ssh ([cluster.md](cluster.md)) |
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
{"from": null, "to": "main", "panes": [
  {"pid": 4242, "session": "1a2b", "cwd": "/home/me/site", "command": ["claude"]}]}
```

- `from` and `to` are names of `[[hosts]]`, and `null` is this computer. Between two other machines,
  pytty uses the command of `to`.
- Without a command here, another pytty of the [cluster](cluster.md#moves) that has one does the move.
- `pid` is the first process of the pane, on the machine of the pane, or `null` when it ended. `session` is its `tyttyy`
  session or `null`. `cwd` can be `null`. `command` is empty when only a shell runs, and always for a
  pane of another machine.

The answer on stdout has an item for each pane, in the same order:

```json
{"panes": [{"cwd": "/home/me/site", "command": ["claude", "--resume", "0eb3"]}]}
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
  `[profiles."iTerm2 Default"]`, because `Default` is the built-in profile.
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
(`%LOCALAPPDATA%\Packages\Microsoft.WindowsTerminal_8wekyb3d8bbwe\LocalState`, also Preview
and Canary) or an unpackaged install (`%LOCALAPPDATA%\Microsoft\Windows Terminal`).
`--settings` picks another file, `--dry-run` prints the diff, `--config` picks the pytty
file. `settings.json` is only read.

- Every visible profile becomes `[profiles.<name>]` with what it sets and what it gets from
  `profiles.defaults`; its own settings win. These are the command line, starting directory
  (`%USERPROFILE%` as `~`, other `%VARIABLES%` expanded), environment, font face, size,
  weight, features and axes, colour scheme (light and dark pairs too), colour overrides,
  cursor shape, bright bold text, background image and closing on exit. Schemes are written to
  `themes/wt-<name>.toml`, the built-in ones (Campbell, One Half Dark...) included. WSL and
  PowerShell profiles that Windows Terminal generates get `wsl.exe -d <name>` and `pwsh.exe`.
- A profile with the name `Default` becomes `[profiles."Windows Terminal Default"]`, because
  `Default` is the built-in profile.
- The default profile becomes `default_profile`, when this file does not have it yet.
- The general settings do not change. Opacity and acrylic, padding, bell, window size, copy on
  select, confirm close and the light/dark theme are for all profiles in pytty: the list at the
  end names the value and the page of the settings window to set it on.
- Key bindings (`actions` and `keybindings`, also the 1.21 form with ids) whose command
  pytty has — including `sendInput` — become `[keybindings]`, unbound keys `"unbind"`.
- The quake window (`quakeMode` or `globalSummon` of `_quake`) becomes `[hotkey]`: its key,
  at the top, half the screen, its dropdown duration, monitor and desktop.

Key bindings and the hotkey window apply to all profiles of pytty. Everything else is listed at
the end, with the reason. Only what `settings.json` says is imported: a scheme or quake key you never set stays pytty's default.

## Keybindings

`[keybindings]` maps shortcuts to action ids, layered over the platform defaults (Cmd on
macOS, Ctrl+Shift elsewhere, with the exceptions of ADR 0033: the prefix `ctrl+f`, the
agent chords `alt+shift+up` and `alt+shift+down`, and the space chords
`ctrl+1` to `ctrl+9`, `alt+up`, `alt+down`, `ctrl+shift+s` and `ctrl+shift+b`);
`"unbind"` removes a default. Shortcut syntax and the action list are in
[core-api.md](core-api.md#actions).

Entries apply in file order (ADR 0009). Menus show the shortcut from the last entry of an action,
before its defaults. To give an action more than one shortcut, add more entries.

A shortcut can also be a key sequence of two keys, one after the other (ADR 0029):
`"ctrl+g t"` is Ctrl+G, then T. `prefix` in a sequence is the key of `[keys] prefix`:
`"prefix+c"` is the same as `"<prefix> c"`, and `"prefix+prefix"` is the prefix two
times. A change of the prefix moves all these sequences, and with no prefix they are off.
After the first key pytty waits for the second key with no time limit; Esc or a key with no
sequence ends the wait and does nothing, so Escape cannot be a second key. A key that starts a sequence is not a shortcut
alone: a default shortcut on it gives way to the sequence, and an entry of the file wins over
a sequence that starts with its key (the sequence is off, and pytty reports it). An entry on
the prefix key itself turns the prefix off, and the problem has the fix "Turn the Prefix
Off". `"unbind"` on the prefix key does not turn the prefix off: pytty reports it, with the
same fix. `send_prefix` sends the prefix key to the program.

The Keyboard Shortcuts page of the Linux preferences edits this table. A new shortcut
replaces only the shortcut that the action shows: it writes `"<shortcut>" = "<action>"`
at the end of the table, and `"unbind"` when the old shortcut is a default. The other
shortcuts of the action stay. Adding another shortcut writes the entry at the end of the table
and keeps all shortcuts of the action, so the added one is the one that menus show; removing
one shortcut removes its entries, and writes `"unbind"` when it is a default. A shortcut that
another action has moves to the action. Revert removes the entries of the action, so all its
defaults apply again. Comments in the file stay.

```toml
[keybindings]
"cmd+alt+t" = "new_tab"
"cmd+k" = "unbind"
"ctrl+left" = "primary:send_escape:b"
"alt+backspace" = "send_hex:1b 7f"
"ctrl+shift+g" = 'send_text:git status\r'
```

### Send-to-terminal keybindings

A keybinding value can send bytes directly to the terminal instead of running an app action
(ADR 0036):

- `send_escape:<value>` sends `0x1b` (`ESC`) followed by the literal UTF-8 bytes of `<value>`
  (no backslash unescaping).
- `send_text:<value>` sends UTF-8 bytes after decoding `\n`, `\r`, `\t`, `\e`, `\0`, `\xHH`,
  and `\\`. Single-quoted TOML strings (`'send_text:git status\r'`) avoid doubling
  backslashes.
- `send_hex:<value>` sends space-separated hex bytes (`1b 62` or `0x1b 0x62`, case-insensitive).
- Prefixing any of the three with `primary:` restricts the binding to the primary screen
  while kitty keyboard flags are off (full-screen TUI programs and kitty-protocol programs
  receive the standard encoded key instead).

By default on all three platforms, `"ctrl+left" = "primary:send_escape:b"` and
`"ctrl+right" = "primary:send_escape:f"` move by word in shells and readline programs over
SSH without remote shell configuration. Write `"ctrl+left" = "unbind"` (globally or in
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
"cmd+alt+i" = "broadcast_tab"
"cmd+ctrl+i" = "broadcast_window"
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
profile's `colors`. By default pytty uses the dark appearance (`theme.appearance = "dark"`);
with `theme.appearance = "system"` the terminal follows the OS light/dark setting and
switches live.

A scheme name is a built-in scheme or a file in the themes directory: `<name>.toml` with
the keys of `[colors]`, or an iTerm2 `<name>.itermcolors` preset (presets with separate
light and dark colours use the matching variant). A file named like a built-in scheme
replaces it. Settings windows can import `.itermcolors` files, converting them to TOML.

Built-in schemes:

- `pytty-dark`: PyTTY Dark (dark)
- `pytty-light`: PyTTY Light (light)
- `catppuccin-mocha`: Catppuccin Mocha (dark)
- `catppuccin-latte`: Catppuccin Latte (light)
- `dracula`: Dracula (dark)
- `github-dark`: GitHub Dark (dark)
- `github-light`: GitHub Light (light)
- `gruvbox-dark`: Gruvbox Dark (dark)
- `gruvbox-light`: Gruvbox Light (light)
- `nord`: Nord (dark)
- `nord-light`: Nord Light (light)
- `one-dark`: One Dark (dark)
- `one-light`: One Light (light)
- `rose-pine`: Rose Pine (dark)
- `rose-pine-dawn`: Rose Pine Dawn (light)
- `solarized-dark`: Solarized Dark (dark)
- `solarized-light`: Solarized Light (light)
- `tokyo-night`: Tokyo Night (dark)
- `tokyo-night-day`: Tokyo Night Day (light)
- `tomorrow-night`: Tomorrow Night (dark)
- `tomorrow`: Tomorrow (light)
