# User guide

How to use pytty day to day. Every option mentioned here is described in the
[configuration reference](config.md); the command line is in [scripting.md](scripting.md).

## Getting started

pytty keeps all settings in one TOML file, `~/.config/pytty/config.toml` on macOS and Linux
and `%APPDATA%\pytty\config.toml` on Windows. Open it with **Open Configuration** (in the
app menu, the command palette or the settings window); pytty writes a commented template the
first time. Changes apply as soon as you save. When a line has a problem (a setting that
pytty does not know, or a value that it cannot use), pytty ignores only that line, uses the
default for it and applies all other settings. A banner at the top of each terminal window
says which lines are wrong and stays until you correct them. Its first button corrects the
first line: **Remove** removes a setting that pytty does not know, and **Reset to the
Default** removes a wrong value, so the default applies. When there are more lines, **Show
Problems** opens the Problems page of the settings window, which lists each line with the
same button; a click on a line that belongs to a setting shows that setting, where you can
choose another value. Before pytty removes a whole section or a trigger, it asks and names
the settings that go. **Open Configuration** opens the file, if you prefer to correct a line
there (on macOS this is the only way for now). Only when the file is not
valid TOML (for example a missing quote or bracket) does pytty read none of it: the banner
gives the line, and the previous settings stay in effect (at start, the defaults).

If something does not work as expected, run `pytty doctor` in a pytty window: it checks the
config, fonts, shell integration and the terminal setup and says what to fix. When you report
a problem, give the version: `pytty --version` prints it (in the Flatpak, outside pytty:
`flatpak run com.perkelelabs.PyTTY --version`). A release has a number such as `1.2.3`; a build of
another commit has the name of that commit, such as `git-4ec246b4f4`.

The settings window edits the same file and keeps your comments. From a shell:

```sh
pytty set-config font.size 14
pytty set-config theme.dark dracula
pytty set-config window.opacity --reset
```

To find a setting, type in the search field of the settings window. Each word must match,
and case does not matter. The settings come first:
those whose name has your words, then those whose section, key in the file
(`terminal.scrollback_mb`) or search keyword has them ("transparency" finds Opacity,
"quake" the hotkey window settings), then those whose help text has them, last the names
that have the letters of your words in their order. "scroll" gives Scrollback first, then
three session restore settings whose help mentions the scrollback. After the settings come
the pages whose name has each word: "keyboard" gives the Keyboard Shortcuts page, and on
Linux "appearance" gives the Appearance setting, then the Appearance page. The same words
give the same settings in the same order on macOS, Windows and Linux.

On Linux, the magnifying glass at the top of Preferences or Ctrl+F opens the search. Its
list also has the keyboard shortcuts, after the settings and before the pages, by the name
of the action or its id (`toggle_zoom`). The matched letters of a setting's name are bold,
and the last part also has New Profile, the fields of a profile and the GNOME Shell
Extension group. A click on a result shows its page with the focus on the row.

On Windows, the search field "Find a setting" is above the list of pages. Enter shows the
first result, Escape empties the field, and **Show setting** shows the page of the setting
with the focus on its control. The Keyboard Shortcuts page has a search field of its own,
"Find a shortcut", which lists the shortcuts in the same order as the Linux search.

On macOS, the search field is at the top of the sidebar of Settings, as in System Settings:
while it has text, the results take the place of the pages, and the matched letters of a
setting's name are bold. A click on a result shows its page at the setting. Down arrow or
Return goes to the first result, Up on the first result goes back to the field, and Escape
empties the field. The Keyboard Shortcuts page
has a search field of its own, which lists the shortcuts in the same order as the Linux
search.

New panes start your login shell. To start another program, set the command. On Linux, in
Preferences > Terminal > Command, "Path to command" is the program, for example
`/bin/zsh`. "Add Argument" adds "Argument 1", "Argument 2" and so on, for example `-l`.
Each argument goes to the program as it is: no shell splits it at its spaces, so put each
argument in its own row. On Windows the Command field of the settings takes the items
separated by commas (`pwsh.exe, -NoLogo`). On macOS, Settings > Terminal > Command has
the same rows as on Linux. In the file this is `terminal.command = ["/bin/zsh", "-l"]`.

If pytty cannot start the program (for example, the path is wrong), the pane starts your
login shell, and on macOS and Linux the banner tells why. If the program ends right after
it starts (for example, an argument that the program does not accept), the pane keeps its
output, a line under it names the command and its exit status, and the pane runs your login
shell. The banner, and on Linux the Command row of the preferences, show the command, its
exit status and its last line of output. Thus a wrong command never stops pytty from
opening a window. A program that you end yourself (`exit`, Ctrl+D) closes its pane as
before. The settings window checks the program before it saves the command, and shows the
problem on the row (Linux) or in its status line (Windows). A program typed together with
its arguments (`zsh -l`) is not a program: Linux offers "Split into Arguments", Windows
tells how to write it. In the Flatpak, the program runs on the host: give its path on the
host. The [configuration reference](config.md#commands) tells how pytty finds a program and
what happens when a program ends at once.

When your login shell is bash and one of its startup files (such as `~/.bashrc`) starts zsh,
that zsh also gets pytty's shell integration. This needs bash 4.4 or newer. If the startup
file sets `ZDOTDIR` before it starts zsh, zsh gets no integration: set the command to zsh
instead.

With `close_on_exit = false` (Terminal > Close on exit), a pane stays when its program
ends, with a line that tells how it ended. Ctrl+D closes the pane.

## Default shortcuts

macOS shortcuts use Cmd, as in iTerm2. On Windows and Linux they use Ctrl+Shift (or Alt for
tab numbers), so most plain Ctrl keys reach the shell. Ctrl+F does not: on each platform it
is the [prefix key](#key-sequences-and-the-prefix-key). Ctrl+1
through Ctrl+9, Alt+Up and Alt+Down (⌃1 to ⌃9, ⌥↑ and ⌥↓ on macOS) go to the
[spaces](#spaces). On Linux, Super+D and
Super+Shift+D also split, as Cmd+D does on macOS, and Super+Alt+Left/Right switch tabs.
Ubuntu and KDE use Super+D to show the desktop: [Linux](linux.md#actions-keyboard-and-menus)
tells how to free it. On Linux, Preferences > Keyboard Shortcuts (`Ctrl+Shift+/`) changes
a shortcut with a key press, shows the GNOME shortcuts that use the same keys and can
remove them from GNOME. The plus button of a row adds another shortcut to the action, and
the cross at a shortcut removes it. On macOS, Settings > Keyboard Shortcuts (`⌘/`) lists every
action with all its shortcuts: "Add Shortcut" records one more (the last one added is shown
in the menus), the cross at a shortcut removes it, and "Revert" brings the defaults back. A
shortcut that another action has moves here after a question. On Windows, Settings > Keyboard Shortcuts has a button
for each action: it opens a menu to change or remove each shortcut, add another one (the
button records the next key press), or revert to the default. Or change any shortcut in
`[keybindings]`:

```toml
[keybindings]
"cmd+alt+t" = "new_tab"   # bind
"cmd+k" = "unbind"        # remove a default
"ctrl+left" = "send_escape:b"            # send ESC b in every screen
"alt+backspace" = "send_hex:1b 7f"       # send raw hex bytes
"ctrl+shift+g" = 'send_text:git status\r' # send text with escapes
```

By default on all platforms, `Ctrl+Left` and `Ctrl+Right` send `ESC b` and `ESC f` on the
primary screen (when alternate screen and kitty keyboard flags are off), so word movement
works over SSH without remote shell bindings. In full-screen programs (`vim`, `nano`,
`btop`) they pass through as standard arrow sequences. Edit or add global send bindings in
Settings > Keyboard Shortcuts > Send to Terminal (and per-profile overrides in Settings >
Profiles > Send to Terminal). Check **Only on primary screen** (`primary:` prefix in
`config.toml`) to restrict a binding to the primary screen, or uncheck it to apply it inside
remote `tmux` as well.

To restore defaults after edits or an import, Settings provides **Reset Keybindings to
Defaults** (Keyboard Shortcuts, with an option to also reset per-profile keybindings),
**Reset Profile to General Settings** (Profiles), and **Reset All Settings to Defaults**
(Terminal > Configuration File; keeps custom colour schemes in `themes/`).

The command palette lists every action with its shortcut and finds them by name. An action
that cannot run now (for example Zoom Pane in a tab with one pane) is dimmed, comes after
the other results and tells what it needs ("Needs two or more panes").

`Ctrl++` (`⌘+` on macOS) is Ctrl with the key that types `+`. On Finnish, Swedish,
Norwegian, Danish and German keyboards that key needs no Shift. On a US keyboard it is
Shift+=, thus `Ctrl+=` and `Ctrl+Shift+=` also make the text bigger.

With `window.tab_order = "attention"`, Cmd+1 through Cmd+9 (Alt+1 through Alt+9 on
Windows and Linux) select the first nine tabs in attention order. In manual order,
Cmd+9 and Alt+9 select the last tab.

### Key sequences and the prefix key

A shortcut can also be a key sequence: two keys, one after the other, as in tmux. After
the first key, pytty waits for the second key with no time limit, and shows the first key
in the window (Linux and macOS: at the top right of the terminal area; Windows: before the
title of the selected tab). On Linux and macOS the second key does not go to an input
method, so a key sequence works also while a Japanese, Chinese or Korean input source is
on. Escape, or a key with no key sequence, ends the wait and does nothing:
Escape cannot be the second key of a sequence. A mouse click, a paste or a change of the
focus also ends the wait. A key sequence of an action with no other shortcut shows in the
command palette, and on Linux also in the menus.

The prefix key (`[keys] prefix`) starts the key sequences of the "Prefix table" column
below. It is Ctrl+F on each platform. The prefix table follows herdr, but the prefix of
herdr and tmux is Ctrl+B by default, so a tmux or herdr in a pane keeps its prefix. Ctrl+F,
then C opens a tab, Ctrl+F two times goes to the [last focused
pane](#last-focused-pane), and Ctrl+F, then ? opens the Shortcuts Overlay (a centred
multi-column reference of all active shortcuts grouped by menu; Esc closes it). The program in the pane does not get Ctrl+F. In a shell, Ctrl+F
moves the cursor forward; in fish and with zsh-autosuggestions, it accepts the suggestion;
in less and Vim, it goes one page down; in Emacs, `C-x C-f` opens a file. To send Ctrl+F to
the program, press Ctrl+F, then F (Send Prefix Key, also in the command palette and in the
Edit menu).

To turn the prefix off, so that Ctrl+F goes to the program again: open Settings > Keyboard
Shortcuts (Preferences > Keyboard Shortcuts on Linux), click Prefix key and press Backspace
(Delete on macOS). Or write `prefix = ""` in the config file. The
key sequences of the prefix are then off. `"ctrl+f" = "unbind"` in `[keybindings]` does
not turn the prefix off: pytty reports it, and the button "Turn the Prefix Off" of the
problem writes `prefix = ""`. To
keep the prefix but give one key of its table back, or to set another prefix key:

```toml
[keys]
prefix = "ctrl+b"           # another prefix key; "" turns the prefix off

[keybindings]
"prefix+x" = "unbind"       # Ctrl+B, then X does nothing
"prefix+t" = "copy"         # Ctrl+B, then T
"ctrl+g t" = "new_tab"      # a key sequence without the prefix
```

A sequence of the prefix moves with the prefix: a new prefix key keeps all these key
sequences. The prefix key and the first key of a key sequence are not shortcuts alone. If
the config file gives the prefix key to an action (for example a config from an older
pytty with `"ctrl+f" = "find"`), the action keeps it and the prefix is off; the problem
banner has the button "Turn the Prefix Off", which writes `prefix = ""`. While the pane is
in copy mode, Send Prefix Key does nothing. On Linux, the "Add a Key Sequence" button of an
action on the Keyboard Shortcuts page records a key sequence, and on macOS the "Add
Sequence" button: press the first key, then the second key. On Windows, add key sequences
in the config file.

<!-- shortcuts:begin (generated, see config/reference.rs) -->
| Action | macOS | Windows | Linux | Prefix table |
|---|---|---|---|---|
| New Window | `⌘N` | `Ctrl+Shift+N` | `Ctrl+Shift+N` | - |
| New Tab | `⌘T` | `Ctrl+Shift+T` | `Ctrl+Shift+T` | `prefix+c` |
| New Tab at Start | `⇧⌘T` | - | - | - |
| Split Right | `⌘D` | `Ctrl+Shift+D` | `Super+D` | `prefix+v` |
| Split Down | `⇧⌘D` | `Ctrl+Alt+Shift+D` | `Shift+Super+D` | `prefix+minus` |
| Close Pane | `⌘W` | `Ctrl+Shift+W` | `Ctrl+Shift+W` | - |
| Close Pane Without Asking | - | - | - | `prefix+x` |
| Close Tab | `⇧⌘W` | - | - | - |
| Close Window | `⌥⌘W` | `Ctrl+Shift+Q` | `Ctrl+Shift+Q` | - |
| Undo Close | `⌘Z` | `Ctrl+Alt+Shift+Z` | `Ctrl+Alt+Shift+Z` | - |
| Next Tab | `⇧⌘]`, `⌘→` | `Ctrl+Page Down`, `Ctrl+Tab` | `Alt+Super+Right`, `Ctrl+Page Down`, `Ctrl+Tab` | `prefix+n` |
| Previous Tab | `⇧⌘[`, `⌘←` | `Ctrl+Page Up`, `Ctrl+Shift+Tab` | `Alt+Super+Left`, `Ctrl+Page Up`, `Ctrl+Shift+Tab` | `prefix+p` |
| Move Tab Left | - | `Ctrl+Shift+Page Up` | `Ctrl+Shift+Page Up` | - |
| Move Tab Right | - | `Ctrl+Shift+Page Down` | `Ctrl+Shift+Page Down` | - |
| Select Tab 1 | `⌘1` | `Alt+1` | `Alt+1` | - |
| Select Tab 2 | `⌘2` | `Alt+2` | `Alt+2` | - |
| Select Tab 3 | `⌘3` | `Alt+3` | `Alt+3` | - |
| Select Tab 4 | `⌘4` | `Alt+4` | `Alt+4` | - |
| Select Tab 5 | `⌘5` | `Alt+5` | `Alt+5` | - |
| Select Tab 6 | `⌘6` | `Alt+6` | `Alt+6` | - |
| Select Tab 7 | `⌘7` | `Alt+7` | `Alt+7` | - |
| Select Tab 8 | `⌘8` | `Alt+8` | `Alt+8` | - |
| Select Last Tab | `⌘9` | `Alt+9` | `Alt+9` | - |
| New Space | `⌃⇧S` | `Ctrl+Shift+S` | `Ctrl+Shift+S` | `prefix+shift+n` |
| Close Space | - | - | - | `prefix+shift+d` |
| Rename Space | - | - | - | `prefix+shift+w` |
| Next Space | `⌥↓` | `Alt+Down` | `Alt+Down` | - |
| Previous Space | `⌥↑` | `Alt+Up` | `Alt+Up` | - |
| Next Machine | - | - | - | `prefix+m` |
| Previous Machine | - | - | - | `prefix+shift+m` |
| Select Space 1 | `⌃1` | `Ctrl+1` | `Ctrl+1` | `prefix+1` |
| Select Space 2 | `⌃2` | `Ctrl+2` | `Ctrl+2` | `prefix+2` |
| Select Space 3 | `⌃3` | `Ctrl+3` | `Ctrl+3` | `prefix+3` |
| Select Space 4 | `⌃4` | `Ctrl+4` | `Ctrl+4` | `prefix+4` |
| Select Space 5 | `⌃5` | `Ctrl+5` | `Ctrl+5` | `prefix+5` |
| Select Space 6 | `⌃6` | `Ctrl+6` | `Ctrl+6` | `prefix+6` |
| Select Space 7 | `⌃7` | `Ctrl+7` | `Ctrl+7` | `prefix+7` |
| Select Space 8 | `⌃8` | `Ctrl+8` | `Ctrl+8` | `prefix+8` |
| Select Space 9 | `⌃9` | `Ctrl+9` | `Ctrl+9` | `prefix+9` |
| Move Tab to Space 1 | - | - | - | `prefix+ctrl+1` |
| Move Tab to Space 2 | - | - | - | `prefix+ctrl+2` |
| Move Tab to Space 3 | - | - | - | `prefix+ctrl+3` |
| Move Tab to Space 4 | - | - | - | `prefix+ctrl+4` |
| Move Tab to Space 5 | - | - | - | `prefix+ctrl+5` |
| Move Tab to Space 6 | - | - | - | `prefix+ctrl+6` |
| Move Tab to Space 7 | - | - | - | `prefix+ctrl+7` |
| Move Tab to Space 8 | - | - | - | `prefix+ctrl+8` |
| Move Tab to Space 9 | - | - | - | `prefix+ctrl+9` |
| Show Sidebar | `⌃⇧B` | `Ctrl+Shift+B` | `Ctrl+Shift+B` | `prefix+b` |
| Navigate Sidebar | - | - | - | `prefix+w` |
| Focus Pane Left | `⌥⌘←` | `Ctrl+Alt+Left` | `Ctrl+Alt+Left` | `prefix+h` |
| Focus Pane Right | `⌥⌘→` | `Ctrl+Alt+Right` | `Ctrl+Alt+Right` | `prefix+l` |
| Focus Pane Up | `⌥⌘↑` | `Ctrl+Alt+Up` | `Ctrl+Alt+Up` | `prefix+k` |
| Focus Pane Down | `⌥⌘↓` | `Ctrl+Alt+Down` | `Ctrl+Alt+Down` | `prefix+j` |
| Next Pane | `⌘]` | `Ctrl+Shift+]` | `Ctrl+Shift+]` | - |
| Previous Pane | `⌘[` | `Ctrl+Shift+[` | `Ctrl+Shift+[` | - |
| Last Focused Pane | - | - | - | `prefix+prefix` |
| First Agent by Priority | - | - | - | `prefix+space` |
| Next Agent | `⌥⇧↓` | `Alt+Shift+Down` | `Alt+Shift+Down` | `prefix+a` |
| Previous Agent | `⌥⇧↑` | `Alt+Shift+Up` | `Alt+Shift+Up` | `prefix+shift+a` |
| Resize Pane Left | `⌃⌘←` | `Ctrl+Alt+Shift+Left` | `Ctrl+Super+Left`, `Ctrl+Alt+Shift+Left` | - |
| Resize Pane Right | `⌃⌘→` | `Ctrl+Alt+Shift+Right` | `Ctrl+Super+Right`, `Ctrl+Alt+Shift+Right` | - |
| Resize Pane Up | `⌃⌘↑` | `Ctrl+Alt+Shift+Up` | `Ctrl+Super+Up`, `Ctrl+Alt+Shift+Up` | - |
| Resize Pane Down | `⌃⌘↓` | `Ctrl+Alt+Shift+Down` | `Ctrl+Super+Down`, `Ctrl+Alt+Shift+Down` | - |
| Equalize Panes | `⌃⌘=` | `Ctrl+Alt+Shift+=` | `Ctrl+Alt+Shift+=` | - |
| Zoom Pane | `⇧⌘↩` | `Ctrl+Shift+Enter` | `Ctrl+Shift+Enter` | `prefix+z` |
| Zoom Pane Group | `⌥⇧⌘↩` | `Ctrl+Alt+Shift+Enter` | `Ctrl+Alt+Shift+Enter` | - |
| Show Pane in All Tabs | `⌥⌘P` | `Ctrl+Alt+Shift+P` | `Ctrl+Alt+Shift+P` | - |
| Broadcast Input | `⇧⌘I` | `Ctrl+Shift+I` | `Ctrl+Shift+I` | - |
| Copy | `⌘C` | `Ctrl+Shift+C` | `Ctrl+Shift+C` | - |
| Copy Last Command and Output | `⇧⌘L` | `Ctrl+Shift+L` | `Ctrl+Shift+L` | - |
| Paste | `⌘V` | `Ctrl+Shift+V` | `Ctrl+Shift+V` | - |
| Paste Selection | - | `Shift+Insert` | `Shift+Insert` | - |
| Paste Escaped | `⌃⌘V` | `Ctrl+Alt+Shift+V` | `Ctrl+Alt+Shift+V` | - |
| Insert Path | `⌃⌘I` | `Ctrl+Alt+Shift+I` | `Ctrl+Alt+Shift+I` | - |
| Composer | `⇧⌘.` | `Ctrl+Shift+.` | `Ctrl+Shift+.` | - |
| Select All | `⌘A` | `Ctrl+Shift+A` | `Ctrl+Shift+A` | - |
| Copy Mode | `⇧⌘C` | `Ctrl+Shift+Space` | `Ctrl+Shift+Space` | - |
| Find | `⌘F` | `Ctrl+Shift+F` | `Ctrl+Shift+F` | - |
| Find Next | `⌘G` | `F3` | `F3` | - |
| Find Previous | `⇧⌘G` | `Shift+F3` | `Shift+F3` | - |
| Scroll Up One Line | `⌘↑` | `Ctrl+Shift+Up` | `Ctrl+Shift+Up` | - |
| Scroll Down One Line | `⌘↓` | `Ctrl+Shift+Down` | `Ctrl+Shift+Down` | - |
| Scroll Up One Page | `⇧⇞`, `⌘⇞` | `Shift+Page Up` | `Shift+Page Up` | - |
| Scroll Down One Page | `⇧⇟`, `⌘⇟` | `Shift+Page Down` | `Shift+Page Down` | - |
| Scroll to Top | `⌘↖` | `Ctrl+Shift+Home` | `Ctrl+Shift+Home` | - |
| Scroll to Bottom | `⌘↘` | `Ctrl+Shift+End` | `Ctrl+Shift+End` | - |
| Previous Prompt | `⇧⌘↑` | `Ctrl+Shift+Z` | `Ctrl+Shift+Z` | - |
| Next Prompt | `⇧⌘↓` | `Ctrl+Shift+X` | `Ctrl+Shift+X` | - |
| Select Output of Last Command | `⇧⌘O` | `Ctrl+Shift+O` | `Ctrl+Shift+O` | - |
| Clear Scrollback | `⌘K` | `Ctrl+Shift+K` | `Ctrl+Shift+K` | - |
| Send Prefix Key | - | - | - | `prefix+f` |
| Make Text Bigger | `⌘+`, `⌘=`, `⇧⌘=` | `Ctrl++`, `Ctrl+=`, `Ctrl+Shift+=` | `Ctrl++`, `Ctrl+=`, `Ctrl+Shift+=` | - |
| Make Text Smaller | `⌘-` | `Ctrl+-` | `Ctrl+-` | - |
| Make Text Normal Size | `⌘0` | `Ctrl+0` | `Ctrl+0` | - |
| Show Timestamps | `⇧⌘E` | `Ctrl+Shift+E` | `Ctrl+Shift+E` | - |
| Toggle Full Screen | `⌃⌘F`, `⌘↩` | `F11` | `F11` | - |
| Open Configuration | `⌥⌘,` | `Ctrl+Alt+,` | `Ctrl+Alt+,` | - |
| Reload Configuration | `⇧⌘,` | `Ctrl+Shift+,` | `Ctrl+Shift+,` | - |
| Settings | `⌘,` | `Ctrl+,` | `Ctrl+,` | - |
| Keyboard Shortcuts | `⌘/` | `Ctrl+Shift+/` | `Ctrl+Shift+/` | - |
| Shortcuts Overlay | - | - | - | `prefix+?` |
| Command Palette | `⇧⌘P` | `Ctrl+Shift+P` | `Ctrl+Shift+P` | - |
| Find in All Panes | `⇧⌘F` | `Ctrl+Alt+Shift+F` | `Ctrl+Alt+Shift+F` | - |
| Quit | `⌘Q` | - | - | - |
<!-- shortcuts:end -->

## The top of a window on Linux

One row at the top of the window has the window controls and the buttons. At the left are
the Show Spaces button (it shows and hides the sidebar), a button for a new space and a
button for a new tab. At the right are a button with the number of tabs (it shows all tabs)
and the main menu (the button with three lines). Between them is the title of the window, or
the tabs when the window has two tabs or more. When the tabs do not fit, the mouse wheel scrolls them. The selected tab is in view
when a window opens or comes back, and at the end of full screen.

To move the window, drag its title, the empty space to the right of the tabs, or one of
the buttons. To move a tab, drag it: in the row, to another window, or out of the window.
On Linux, a tab can also become a split of another tab ([Moving and zooming
panes](#moving-and-zooming-panes)).

Full screen hides the row. The keyboard shortcuts, the command palette (`Ctrl+Shift+P`) and
the right-click menu of a pane still work. To end full screen and show the row again, press
the shortcut of Toggle Full Screen (`F11`), or right-click in a pane and select Toggle Full
Screen.

## The menu bar on Linux

Tap the Alt key (press it and release it, with no other key between) to show the menu bar:
File, Edit, View, Profiles, Window and Help. It shows over the top row with File open. Each
action of the command palette is in it, with its shortcut. Use the arrow keys and Enter, or
the mouse. Right and Left open the next and the previous menu (from Help, Right goes to
File), also while the mouse pointer rests on the bar. When a menu is open, a move of the
pointer onto another title opens its menu. A click on a title opens its menu, and a click
on the bar keeps a menu open. Escape, another tap of Alt, a click outside the menu and the
bar, or a selected item closes the bar, and the keys go where they went before the tap: to
the pane, or to the find field. The terminal keeps its size, so the programs in it see no
change.

Alt with another key (for example Alt+B in the shell), Alt with a click, and AltGr still go
to the program in the pane. F10 opens the main menu, as before. A tap of Alt does not show
the bar while a dialog, the Insert Path list or the tab overview is open.

## Multi-line Composer

Press `Ctrl+Shift+.` on Linux or Windows (`Cmd+Shift+.` on macOS), or choose Composer from the
Edit menu or command palette, to open a multi-line message editor docked at the bottom
inside the focused pane. Opening the Composer pushes only that pane's terminal upward so no
terminal rows are covered and sibling splits keep their full height, while you can scroll
the terminal above and keep keyboard focus in the Composer. Each pane keeps its own open
state and draft text when you switch tabs or close the panel with Escape.

In the Composer:

- `Enter` inserts a new line.
- `Ctrl+Enter` (`Cmd+Enter` on macOS) or **Send** sends the text to the pane, presses Enter,
  clears the draft, and closes the Composer.
- `Alt+Enter` (`Option+Enter` on macOS) or **Paste** inserts the text without pressing Enter,
  clears the draft, and closes the Composer.
- `Escape` or the close button closes the Composer and preserves the draft for that pane.

To show the bar all the time, select Menu Bar in the View menu or in the main menu, or set
Settings > Appearance > "Menu bar" to "Always" (`window.menu_bar = "always"`). The bar then
has its own row above the tabs, the terminal area is smaller by the height of that row,
and F10 opens File. Full screen hides the bar as it hides the top row; a tap of Alt shows
it over the terminal. To turn the menu bar and Alt taps off completely, set "Menu bar" to
"Never" (`window.menu_bar = "never"`). The hotkey window has no menu bar. Only the Linux
version has a menu bar.

## Profiles and automatic switching

A profile is a named set of settings, such as a command, a directory, environment
variables, colour schemes, a font or a badge, that replaces the general settings in the
panes that use it. A setting that a profile does not set uses the general setting. A profile
can also set the cursor, the weight and the spacing of the font, the background image, Option
as Alt and whether a pane closes when its program ends. The opacity, the padding and the size
of a window and the bell are general settings only. A change of the command, the directory, the
environment, the cursor or Option as Alt applies to new panes.

Make and edit profiles on the Profiles page of the settings window (Linux; Windows and
macOS below):

1. Open Settings > Profiles and click "New Profile". Type a name: the dialog tells at once
   when a name cannot be used (empty, or the name of another profile in any case). Any
   other text is a valid name, also with spaces.
2. The page of the new profile opens. Each row shows the setting in effect. A row that the
   profile does not set says "Not set: uses the general setting" (an empty text field says
   "(not set)"). Change a row to set it for this profile. The reset button (the arrow at
   the end of the row) removes the setting from the profile again.
3. "Automatic Switching" adds rules that switch a pane to the profile by itself (see
   below). "Rename…", "Duplicate…" and "Delete" are at the top of the page.

On Windows, Settings > Profiles edits one profile at a time: select it in "Profile", or
click "New profile". Type in "Name" to rename it; "Delete…" asks first. An empty field, a
checkbox in its third state and "Not set" in a list mean that the profile does not
set the setting. "Environment" is a box with one `NAME=value` on each line. Duplicate and
the automatic switching rules of a profile are in the config file on Windows.

On macOS, Settings > Profiles has a picker of the profiles with "New Profile…",
"Rename…", "Duplicate…" and "Delete…", and the settings of the selected profile. "Reset"
removes a setting from the profile. The environment variables of a profile have rows ("Add
Variable", `NAME=value`); "Automatic Switching" adds rules (host, user, directory, program) that
switch a pane to the profile by itself.

A profile is used in these places:

- Settings > Terminal > General > "Default profile" (Windows: Settings > General): the
  profile of new windows and tabs. "None" uses the general settings.
- Settings > Hotkey Window > "Profile": the profile of the hotkey window and of its new tabs.
  "None" uses the default profile. Another profile here applies at once to the open tabs of
  the hotkey window that used the old one (their programs keep running).
- The menu: "New Window with Profile" and "New Tab with Profile" list the profiles, and
  "Manage Profiles" opens the Profiles page. On macOS they are in the Shell menu; on Linux
  in the main menu (the button with three lines) and in the Profiles menu of the menu bar,
  which lists the profiles for a new tab; on Windows in the window menu
  (Alt+Space, or a right-click on the tab strip), and a right-click on the new-tab button
  (+) lists the profiles for a new tab.
- The command palette has two rows for each profile: "New Tab with Profile: work" and "New
  Window with Profile: work". Type the name of the profile, or words such as "window with
  profile", to find them. The first profile there is "Default": the general settings, also
  when "Default profile" names another profile.
- The rules of a profile switch a pane to it automatically.

A window keeps the profile that you select for it:

- Each new tab of a window that you open with "New Window with Profile" has the same profile.
  When the profile has a command, for example `ssh prod`, each new tab runs it.
- "New Tab with Profile" selects the profile of one tab. The next new tab has the profile of
  the window again.
- A split has the profile of the pane that it splits.
- A new window has the default profile, also when you open it from a window with another one.
- Restored windows and the windows of Undo Close keep their profile.

The two drop-downs only select a profile. When there is no profile, or the file names a
profile that does not exist, their text tells what to do, and "Manage Profiles" opens the
Profiles page. A missing profile shows as "(Missing)" and a banner shows the problem (on
Linux and macOS): select "None" or a profile, or create a profile with that name.

A rename also changes the name in "Default profile", in the hotkey window and in the
triggers that run only in the profile, and the open windows and panes keep the profile. A
delete asks first and tells what else changes: "Default profile" and the hotkey window go
back to "None", the triggers that run only in the profile are removed, and the open windows
and panes of the profile use the default profile.

In the config file a profile is a `[profiles.<name>]` table, and the page writes there,
with your comments kept:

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
colours, scheme, font, badge and timestamps apply) and back when none does. Rules match the
host and user the shell reports, the working directory (`cwd = "~/work/**"`) and the program
running in the foreground (`command = "*vim"`). They need shell integration for host, user
and directory. On the page of a profile, "Automatic Switching" > "Add Rule" adds a rule
with these four fields; an empty field matches everything.

The page does not edit the 16 ANSI colours of a profile: choose its colour schemes, or
duplicate a scheme on the Color Schemes page and edit the copy. When the file sets single
colours of a profile (`colors = { ... }`), a row of the page names them and removes them.

## Colours and appearance

pytty uses the dark appearance by default (`theme.appearance = "dark"`). Set `"light"` for
the light appearance, or `"system"` to follow the light or dark setting of your desktop and
switch live. `theme.dark` and `theme.light` name the
colour schemes: one of the built-in ones (listed in config.md), a `.toml` file in
`themes/` next to the config, or an iTerm2 `.itermcolors` file dropped there. `[colors]`,
`[dark_colors]` and `[light_colors]` adjust single colours on top. The settings window has
no page for them: it lists the colours that the file sets, with a Remove button each, because
such a colour wins over the colour scheme that you choose.

## Shell integration

pytty loads its shell integration into zsh, bash 4.4 and newer, fish, nushell and
PowerShell automatically when it starts them. Nothing to install, and your dotfiles are
not changed. With it:

- Previous and next prompt jump between commands; prompts are marked in the scrollback,
  with each command's exit status. Prompt marks hide while a pane runs an agent program
  (programs in `sidebar.agent_programs`, or programs that report their state with OSC 7501
  or OSC 21337), because some agent programs draw their interface on the normal screen.
  Copy Last Command and Output (`⇧⌘L`, elsewhere `Ctrl+Shift+L`) copies the last command's
  prompt, command line and output to the clipboard.
- Long-running commands notify you when they finish (`notifications.long_command_seconds`,
  only while the pane is in the background by default). The notification goes away from
  the desktop when you look at its pane, and a click on it shows the pane.
- New tabs and splits open in the current directory, and profile switching rules see where
  you are.

It never changes how your prompt looks (powerlevel10k, starship and similar keep working).
Programs you run directly and shells started with a script or `-c` are left alone, and so
is macOS's built-in bash 3.2 (install a newer bash, or use zsh). On
[other machines](#machines) zsh and bash get it too: pytty sends its scripts when a session
starts and writes them there to `~/.local/state/pytty/shell-integration`. Other shells there
start without it. A new tab or split there starts in the current directory only for the login
shell, zsh and bash. Turn it off with
`shell_integration.enabled = false`, or pick parts with `shell_integration.features`.

## Links and semantic history

Hold Cmd (macOS) or Ctrl (Windows, Linux) and point at text: URLs, email addresses and
file paths underline, and a click opens them. A path followed by `:line` or `:line:column`
opens there in your editor. An address such as `file:///home/me/notes.md` opens as that file
when the file is on this computer:

```toml
[links]
editor = "code --goto {path}:{line}:{column}"
# or a terminal editor in a new tab:
# editor = "nvim +{line} {path}"
# editor_in_terminal = true
```

Without an editor, files open with the system's default application. Folders open in the file
manager and images in their default application, also with an editor. A terminal editor starts in
the directory of the pane that you click in. The editor also
opens the config file (**Open Configuration**, and the edit button next to the file in
Settings); without one, the system's default application for `.toml` files opens it.
pytty does not read `$EDITOR`.

In Settings, **Editor** (Links > Links) is a list: **System Default**, the editors
that pytty finds on your computer (each with the command that opens the file at the line
and column), and **Custom Command**. A known terminal editor, for example Neovim, also turns
on **Editor runs in a tab**. For a custom command, type it or choose the program with the
file chooser: a chosen program of a known editor gets the arguments of that editor, and a
path with spaces gets quotes. A command whose program pytty cannot find or run is not saved,
and Settings tells why. A command without `{path}` gets the path at the end, so
`editor = "code"` opens the file, but not at its line.

### Links to servers on another machine

A development server in a tab of another machine prints an address such as `http://127.0.0.1:1234`. When you open that
link, pytty opens port 1234 of that machine on this computer, and your browser shows the page. The port is the same when it is
free here, else the address in the browser has another port. It closes when you close the tab. The other machine must
have `tyttyy` with protocol 1.3 or later.

### Open Links: the program that opens a link

A link opens as usual without a rule: a web address in the browser of the system, a folder in the
file manager, an image in its default application, and another file in the editor, or in its
default application when no editor is set. **Open Links** on the **Links** page of Settings
(Preferences on Linux) selects another program for some links.

Some web pages in Microsoft Edge, and all other pages in the browser of the system:

1. Click **Add Rule** (Windows: **New rule**).
2. **Kind of link**: Web address.
3. **Only links that match**: `https://github.com/rust-lang/*`. The `*` stands for any text.
4. **Open with**: Program.
5. **Program**: Microsoft Edge.
6. Click **Save** (Windows: **Add Rule**).

Markdown files in Glow, in a new pytty window that closes when Glow ends:

1. Click **Add Rule** (Windows: **New rule**).
2. **Kind of link**: Other file.
3. **Only links that match**: `*.md`.
4. **Open with**: Program in a new window.
5. **Program**: Glow (Markdown).
6. Click **Save** (Windows: **Add Rule**).

The **Program** list has the programs that pytty finds on your computer for this kind of link. For
another program, choose its file, or type a command. A program that pytty cannot find is not saved,
and Settings tells why. The first rule that matches a link wins, so move a rule up to put it before
another. Remove asks first. A program from the list also sets **Open with**: a program of the
terminal such as Glow opens in a new pytty window. (On Linux a tab that you selected stays.)

The kinds of link are: **Web address**, **Folder**, **Image** (by the extension of the file), **File
with a line number** (such as `main.rs:12`), **Executable file** (a file that you can run, also without
an extension) and **Other file**. **Open with** can also be a pane
to the right or below, the editor (for a file or a folder), the file manager or the default of the
system. A new window, tab or split pane starts in the folder of the file and closes when the program
ends by default (**When the program ends**: `close`), or stays open when it ends with an error right
after it starts (Ctrl+D closes it). Set **When the program ends**
to `stay` to always keep the output open, or `shell` to start your login shell below the output.

Without a rule, a click never runs a file. To run each executable file in a pane below, add a rule
with the kind **Executable file** and the program **Run the file**. A rule for `*.sh` does not match a
script without an extension, but this rule does.

On Linux, right-click a file in a terminal to choose each time: **Run in Split Pane** (for an
executable file or a shell script; the pane stays open until Ctrl+D) or **Open in Text Editor**. When
the program in the pane uses the mouse, hold Ctrl and right-click.

In the file the rules are `[[links.open]]`:

```toml
# Some web pages in another browser. The other pages open in the browser of the system.
[[links.open]]
name = "Rust"
kind = "web"
pattern = "https://github.com/rust-lang/*"
open = "program"
program = "microsoft-edge {url}"

# Images in an image viewer.
[[links.open]]
name = "Images"
kind = "image"
open = "program"
program = "eog {path}"

# Markdown files in Glow, in a new pytty window that closes when Glow ends.
[[links.open]]
name = "Markdown"
kind = "file"
pattern = "*.md"
open = "window"
program = "glow -p {path}"
```

`kind` is `web`, `folder`, `image`, `file_line`, `executable` or `file`. `open` is `program`, `window`, `tab`,
`split_right` or `split_down` (the program in a new pytty window, tab or split pane), `editor`,
`file_manager` or `system`. `on_exit` is `close` (default), `stay` or `shell` for `window`, `tab`,
`split_right` and `split_down`. The patterns and placeholders are in
[config.md](config.md#linksopen-the-program-that-opens-a-link).

### Link Rules: your own links

Add your own patterns, for example ticket numbers that open in a browser: on Linux in
Preferences > Link Rules, on Windows in Settings > Link Rules ("New link rule": a name, a
regular expression and the address to open, where `$0` is the match), on macOS in Settings >
Link Rules (the same list as Triggers), or in the file with
`[[links.rules]]`. The first rule that
matches wins, so move a rule up to put it before another:

```toml
[[links.rules]]
name = "jira"
regex = '\b[A-Z]+-\d+\b'
url = "https://jira.example.com/browse/$0"
```

Double-click selects a word, triple-click a line, quadruple-click the link or pattern under
the pointer, or the whitespace-bounded text when no rule matches.

## Search

**Find** searches the pane's screen and its whole scrollback, highlighting every match. It
is literal and ignores case unless you type an uppercase letter; switch to regular
expressions in the find panel. **Find Next** and **Find Previous** move between matches.
**Find in All Panes** searches every pane of every window at once and jumps to a match in
any of them.

The find panel shows at the top right corner of the pane that it searches, over the
terminal: the terminal keeps its size, so the program in it is not disturbed. Escape
closes it. The find panel opens with the last search text selected, so typing replaces
it. When the selected match is under the panel, the view scrolls so that the match shows
below the panel; on the first screen of output, where the view cannot scroll, the panel
becomes translucent while the match is under it; and in a narrow pane the panel gets
narrower and shows fewer buttons. With splits, the panel stays
on its pane when you click another pane; **Find** in the other pane searches that pane.

## Activity list

The activity list shows the panes of all windows that need you. To open it, select
**Activity** in the Window menu on macOS, in the main menu on Linux or in the window menu
on Windows (Alt+Space, or a right-click on the tab strip). It is also in the command
palette. It has no default shortcut: give it one in the keyboard shortcut settings, or
bind `show_activity` in `[keybindings]`.

The list has these groups, in this order:

- **Needs you**: the program waits for you, for example for a permission or an answer.
- **Failed**: the program reported an error, or its progress shows an error.
- **Finished**: the program reported that it is done, and you did not go to the pane or act
  in it after that.
- **Working**: the program reported that it works, or it shows progress.
- **Notifications**: the pane sent desktop notifications that are still on the desktop.

A pane is in the list only when its program reports its state (OSC 7501, or OSC 9;4
progress) or sends a desktop notification. Each row shows the title, then the group, the
tab, the space (when the window has two or more spaces), the window (when two or more
windows are open) and the directory. Type to filter the rows. Enter goes to the pane:
pytty selects its tab, brings its window to the front and gives the pane the focus. While
the list shows, it changes when a pane changes. When no pane is in the list, it shows "No
pane needs you".

Scripts get the same list with `pytty activity` (see [scripting.md](scripting.md)).

## Servers (Windows)

Programs can run in terminals on a server, for example a Claude Code that works on while your
computer sleeps. The server needs [tyttyy](https://github.com/perkelelabs/tyttyy), which keeps
the terminals (Linux or macOS), and `ssh` must reach it with a key.

Select **Servers…** in the window menu (Alt+Space, or a right-click on the tab strip) or in
the menu of the new-tab button (right-click on +). The list shows the hosts of
`~/.ssh/config` and the `[[hosts]]` of the config file. Select a server to connect. Its
sessions then come in the list, with their title, program and folder:

- Select a session to open it in a new tab. If a tab shows it already, pytty goes there. If
  another computer uses it, you get the keyboard.
- **New terminal on** a server starts your login shell there in a new tab.

When you quit pytty, or close its last window, the programs on the server run on, and the tabs
come back at the next launch (`processes` in `[restore]`, on by default). To close only a tab
or a pane ends its program on the server too.

When the connection breaks, for example after your computer slept, the pane stops. Open
**Servers…** and select the server: it connects again, and the pane goes on.

pytty has no place to type a password or to accept the key of a new server. Use a key without
a passphrase or the Windows ssh-agent, and connect once with `ssh` to a new server. When a
connection fails, the row of the server shows the reason.

## Agents

pytty keeps a list of the panes where an agent program runs, the agent panes. **Next Agent**
(Ctrl+F, then A; also Alt+Shift+Down, ⌥⇧↓ on macOS) and **Previous Agent** (Ctrl+F,
then Shift+A; also Alt+Shift+Up, ⌥⇧↑ on macOS) go to the next or previous agent pane, also
in another window. **First Agent by Priority** (Ctrl+F, then Space) goes to the agent pane
that is first in the Priority order (needs you, failed, finished, then the others), also
when the list shows the Grouped order or `Agents of = This space`. Press it again to cycle
through the remaining panes in priority order: while any pane needs attention (Needs you,
Failed or Finished), the cycle visits only those panes, marks each Finished pane as seen,
and stops when the last Finished pane clears (or when the only pane that needs attention
is Needs you or Failed and already has the focus). When no pane needs attention at the start of a fresh cycle, it
cycles through all agent panes. A Finished pane that has the focus does not count here, so
the action leaves it for the next agent pane. Any other key, click or action resets the
cycle to the top.
You can press Ctrl+F, then Space repeatedly, hold Ctrl+F (or hold Ctrl after tapping F, or
hold a single-key prefix) and tap Space repeatedly, or hold Space down to repeat; while the
prefix or its modifier stays held, the prefix indicator remains visible on screen and
follows focus across windows until you release it. They are in the command palette, in the Window menu on macOS and in the
Window menu of the menu bar on Linux.

Programs in the terminal do not get Alt+Shift+Down and Alt+Shift+Up, also when no agent
pane is open. To give the keys back to the programs, remove the two
shortcuts in the keyboard shortcut settings, or add `"alt+shift+down" = "unbind"` and
`"alt+shift+up" = "unbind"` to `[keybindings]`.

A pane is an agent pane when one of these is true:

- The name of the program that runs in it is in the list of agent programs. The default
  list is `claude`, `codex`, `agy`, `antigravity`, `pi` and `opencode`. To add a name, edit
  **Agent programs** in the settings window (on the page Sidebar), or `agent_programs` in
  `[sidebar]`. On macOS the name that started the program
  is enough: `claude` also when it is a link to a file `2.1.345`.
- A program in it reports its state (OSC 7501) or a status (OSC 21337), while the report
  stays: a report of work, of a question or of `idle` ends at the next prompt, a report of
  a result when you see it (see below), a report of an error when you type in the pane.
  An OSC 21337 status stays until the program removes it.

### Questions of an agent in a koppi

An agent that runs in a [koppi](https://github.com/perkelelabs/koppi) asks before it reaches more than its project. On Linux
the question shows as a card over its terminal, with **Allow**, **Always Allow** (it goes to the `koppi.toml` of the project)
and **Do Not Allow**. For a command, the card has all of the command, and there is no Always Allow. The pane is *Needs you* in the
sidebar, and you get a notification when the pane is not in view. The conversation view has the same cards. The session needs
`tyttyy` 1.7 or later; `koppi allow` works too.

### More about agent panes

Progress alone (OSC 9;4, for example of a build tool) does not make an agent pane. pytty
does not read the screen of a pane.

The agents list is in the sidebar, below the spaces, so it shows when
the sidebar shows: with two or more spaces, or after Show Sidebar. With no agent pane it
shows "no agents". Each row has the state symbol of the pane, its location or tab name, and
the name of the agent program. In the Grouped order, the first line shows the tab name and
agent program (`1 cluster-beacon · claude`) with a separate task title wrapped to at most two
lines below. When pytty does not know the directory of the pane (for example without shell
integration), the first line shows `Tab <N>` in place of the tab name. In the Priority order, rows in the current window omit the window prefix and
other windows use `Win <N> - ` (`Win 1 - Tab 2`, `Win 1 - pytty 1`, `Win 1 - Pinned`).
Priority puts the task title on top (wrapped to at most two lines) with a
compact dim location and program line below (`tennesee 1 · claude`); when a pane has no
distinct task title, the row collapses to one line with the location on the left and the dim
program name on the right, and a subtle horizontal divider separates rows that need your
attention (Needs you, Failed, Finished) from other rows. In the Grouped order, except with
Agents of = This space, a heading row with the name of the space (and of the window) comes before the rows of each space. The
heading of the hotkey window is Hotkey Window. Under the heading Pinned, a row shows the
title of its pinned pane. The row of the focused agent pane of the window has the same
highlight as the current space (none when the focused pane is not an agent pane). Click a row
to go to its pane, also in a space that does not show, in another window or in the hotkey
window. Click a heading row to show its space. Right-click a row to move its tab
with "Move to Space", or drag the row onto a space. On Linux, the menu also has "Move to Machine" when there are
other machines.

On Linux and macOS, each row also has the icon of its agent program (Claude, Codex, Antigravity, Pi,
OpenCode, Gemini, Cursor or Copilot; a terminal for another program).

The state of an agent pane comes from its reports: Needs you, Failed, Finished, Working,
Idle, or Unknown when the program reports no state. The symbols are `×` (Needs you, red),
`!` (Failed, red), `✓` (Finished, yellow), `●` (Working, in the text colour), `○` (Idle,
blue-grey) and `·` (Unknown, dim), and the first line of a row that needs you (Needs you,
Failed, Finished) is bold. **Order of agents** (`agents_sort`) puts the list in the order of
the windows, spaces and tabs (Grouped, `spaces`, the default) or puts the panes that need
you first (Priority, `priority`): Needs you, then Failed, Finished, Working and Idle, and in each
of these the one whose work began or ended last. A finished pane leaves the top when you look
at it: then its place among the idle ones is by the time when it finished. But when you go to a
finished pane with First Agent by Priority, or when the agent finishes while you are in its
pane and you then act in the pane, it keeps its Finished position (below Needs you and
Failed, above Working) until you send something and the agent starts to work, or until you
go to another pane. Cycling between Needs you, Failed, or Working panes moves only the
selection and keeps the list
order unchanged. **Sort Agents by Priority** (`toggle_agents_sort`) changes
the order of the list of one window only. The label at the right of the `agents` heading
shows the order of the window (`grouped` or `priority`): click it to change the order. Sort
Agents by Priority is also in the main menu on Linux, in the View menu of the menu bar and
in the command palette. The window keeps this choice, also after a restart, until you change
Order of agents. When you change Order of agents while pytty is closed, all windows use the
new order after the restart. **Agents of** (`agents_scope`) selects the agent
panes of the space on screen (This space, the default), of all windows or of the window. With
This space, the symbol of a space or a machine shows that an agent there needs you, and First
Agent by Priority goes to the first one, in any space, machine or window.

When a result ends: a result (Finished) ends when you go to its pane, also when you come
back from another application to the window where the pane has the keyboard focus. A
result that comes while you are in the pane stays until you act, because you can look at
another screen then. It ends when you type, paste, click or scroll in the pane, use copy
mode there, or go to another pane, tab, space or window. A modifier key alone (such as
the Alt of Alt+Tab) and a change to another application do not end it. Then the pane of
an agent program shows Idle until the program starts new work or ends. A pane that is an
agent pane only through the report leaves the list. The tab indicator and the activity
list show the result until it ends. A failure (Failed) stays until you type in the pane,
and a modifier key alone does not end it. In navigation mode with **Show the selection
while navigating**, a result stays in the panes that you only move through: it ends in
the pane where you end the mode. A result that came in the pane where you started stays
when you go back there with Esc. Text from a script (`pytty send-text`) does not end a
result. When more than one of your devices shows the same `tyttyy` session, a result that
you see on one of them ends on the others too.

The name of the program has limits:

- On Linux the system keeps only the first 15 characters of the name of a program, so a
  longer name in the list never matches. A program that node runs has the name `node`,
  unless it changes its process title.
- On Windows the name is the program that the shell started. A program that the shell
  starts through a `.cmd` file has the name `cmd.exe`.
- A program in ssh, tmux, herdr or another wrapper has the name of that program. A tmux
  pane of `tmux -CC` has no program on this machine. Such a pane is an agent pane only
  when it reports its state.
- pytty usually finds a new program at once in a shell with shell integration, else in at
  most two seconds.

Claude Code reports its state by itself, so it needs no hook. An agent program that does
not report its state can report it with a hook: a command that the program runs at an
event, for example when it finishes its work. A hook has no terminal, so it cannot write
the report to the terminal. Use `pytty report` in the hook. It sends the report to the pane
in `PYTTY_PANE`, which pytty sets for each program in a pane. pytty does not install hooks:
add them yourself. For example, a hook that the program runs when it finishes its work:

```sh
pytty report --state done --app myagent
```

The states are `working`, `blocked` (with `--kind permission`, `question` or `auth`),
`done`, `error`, `idle` and `clear`, which removes the report. `--app` is the name in the
list, and `--msg` is one line of text for the activity list. Each report replaces the
report before it, also a report that the program wrote to the terminal. The end rules
above apply: `working`, `blocked` and `idle` end at the next prompt of the shell or when
the program ends, so `pytty report --state working` that you type at a prompt with shell
integration ends at once. In herdr in a pytty pane, all programs have the same
`PYTTY_PANE`, so their reports replace one report. In tmux, `PYTTY_PANE` is the pane where
the tmux server started, and that can be another pane. So in tmux (when `TMUX` is set),
`pytty report` does not use `PYTTY_PANE`: give the pane with `--pane`.

Test the hook command in a shell of the pane first. `pytty report` exits with status 1 when
it has no pane (`PYTTY_PANE` is not set because the program does not run in a pytty pane,
or the program runs in tmux and the command has no `--pane`), when pytty does not run, when
the pane is closed or when the program of the pane has ended, and with 2 for an incorrect
option. Some programs, for example
Claude Code, give a special meaning to exit status 2 of a hook. See
[scripting.md](scripting.md) for all options. A program that writes to its terminal can
send the same report as an OSC 7501 sequence (see
[core-api.md](core-api.md#shell-integration-and-program-status)).

Scripts get the agent program of each agent pane and its state with `pytty list --json` (see
[scripting.md](scripting.md)).

## Hotkey window

The hotkey window is off until you record a shortcut (for example `ctrl+grave`, the key
left of 1; set `shortcut` under `[hotkey]`). Press the hotkey from any app to slide a
terminal in from the top of the screen; press it again, or click elsewhere, to hide it.
Change it in Settings > Hotkey Window: shortcut, screen edge, height and width, animation,
whether it hides when it loses focus, and the profile its sessions use. To change the
shortcut in Settings, click the Shortcut row (Linux, Windows) or its button (macOS) and
press the new keys: Escape cancels, Backspace turns the hotkey off. Settings tells you when
the hotkey does not work, for example when another app has the same keys.

Height and Width are each a share of the screen in percent, or a number of rows (Height)
or columns (Width): select the unit next to the number. A width in columns keeps the length
of a line the same on each screen; on a screen that is too narrow for it, the window is as
wide as the screen. A window that is narrower than the screen is at the centre of its edge.
When you do not set them (the reset arrow on Linux, Reset on macOS, an empty field on
Windows), the window is 80 % of the screen in both directions; at Full Screen it fills the
screen. The number is the size of the whole window: with timestamps on, the times take 10
of the columns, and on Linux a second tab adds the tab bar, which takes rows from the
terminal. In the config file the keys are `height` and `width` under `[hotkey]`:
`height = "50%"` or `height = 30`, `width = "80%"` or `width = 160`.

To keep timestamps out of the hotkey window while the other windows show them, make a
profile on the Profiles page, set its Timestamps to off, and select that profile in Hotkey
Window > Profile.

On Linux, pytty registers the hotkey through the desktop's global shortcuts portal (GNOME
48 and later, KDE Plasma, Hyprland), which can ask you to confirm it. On older GNOME (for
example Ubuntu 24.04) the hotkey is not active until you record one: then pytty adds it as
a custom shortcut "pytty Hotkey Window" in Settings > Keyboard > Custom Shortcuts. To
remove it, turn the hotkey off in pytty (Backspace in the recorder) or click Revert. On
other desktops, bind the command in Settings > Hotkey Window > Toggle Command
(`pytty --toggle-quick-terminal`, or `flatpak run com.perkelelabs.PyTTY --toggle-quick-terminal`
for the Flatpak) as a custom shortcut in your desktop's keyboard settings.

On Linux the desktop decides how much of the placement pytty can do. Settings says so under
each option that has no effect on your desktop.

- **X11** (any desktop): every option works. The window opens at the chosen edge of the
  chosen screen and slides in, but not from an edge where another screen is.
- **KDE Plasma, Sway, Hyprland**: the window opens at the chosen edge and slides in, but
  not from an edge where another screen is. It is
  on every workspace. With "Screen with Pointer" or "Screen with Focused Window",
  the desktop chooses the screen.
- **GNOME on Wayland**: GNOME chooses where a new window opens, on the screen with the
  pointer, so the position sets only the shape of the window: wide for Top and Bottom, tall
  for Left and Right, smaller for Center, or the whole screen for Full Screen. The
  animation and "On all workspaces" have no effect: GNOME animates the window and opens it
  on the workspace in use.
- **GNOME on Wayland with the pytty extension**: pytty has a small extension for GNOME
  Shell, "PyTTY Terminal Extensions". It puts the hotkey window at the chosen edge of the
  chosen screen, above other windows and on every workspace if you want, and it puts each
  other window of pytty back on its screen (see "Session restore and privacy"). The row
  "GNOME Shell Extension" in Preferences > Window > GNOME Shell has an Install button.
  While the hotkey window is enabled and the extension is not active, the Hotkey Window
  page has a row with a Show button that opens that row. After Install, log out and log in
  again once: GNOME starts a new extension only at login. The row then says "The extension
  places the windows of pytty." There is no animation: the hotkey window always shows and
  hides at once, regardless of the Animation setting.
  Remove takes the extension away again; you can also turn
  it off in GNOME's Extensions app. pytty installs nothing by itself, and the extension
  does nothing on other desktops. Relaunch to Update updates an installed extension (see
  "Relaunch to Update"). If you build pytty from its source, `just install` also
  installs or updates the extension (see [building](building.md)).

To turn the slide off, set Animation to 0: the row shows "Off", and the window shows and
hides at once. On GNOME without the extension, GNOME still plays its own animation.

On Linux a change in Settings applies at once, also to a hotkey window that is open.

## Triggers

Triggers match a regular expression against the output and act on it: highlight the
match, post a notification, send text, set a user variable or mark the line, optionally only
in one profile. On Linux, Preferences > Triggers adds, changes, reorders and removes them (a
form with the regular expression, the action and the fields of the action; Save writes the
file with your comments kept, and a mistake in the regular expression shows at once). On
Windows, Settings > Triggers does the same: pick a trigger in the list or click "New
trigger", fill in the form (a change is written when you leave the field, "Add trigger"
writes a new one, "Move up" and "Move down" reorder, "Remove…" asks first). On macOS,
Settings > Triggers lists them with Move Up, Move Down, Edit (a sheet with the form; Save
is off while the core finds a problem) and Remove (asks first). In the file they
are `[[triggers]]`:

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

With the Flatpak on a systemd host, a program that leaves its pane keeps running after you
close the pane, for example a tmux server, a herdr server or a `nohup` daemon. It also keeps
running after you log out, but only when linger is on: run `loginctl enable-linger` once.
The shell of the pane always ends at logout, as in every terminal.

## Insert Path and Paste Escaped

**Insert Path** (`⌃⌘I`, elsewhere `Ctrl+Shift+Alt+I`) opens a small list of the files and
folders of the shell's folder at the cursor. Type to filter the list, and Up and Down select
a row. Tab or Right completes from the start of the name like a shell — extending the filter
to the longest common prefix of matching names, filling in a file's full name while keeping
the list open, or going into a folder — and Left goes up to the folder above it: in the
filter, Left and Right never move the text cursor. With a modifier key held (such as Shift),
they edit the filter as in any text field. Only Enter, or a double click on a row, types the
path of the row at the cursor (a click only selects it), quoted for the shell,
so that a name with a space, a quote or a `$` reaches the program as one argument. The
path is relative to the shell's folder when it is in that folder, and full otherwise; a
name that starts with `-` gets `./` first, so that a program does not read it as an
option. Insert Path only types: the text at the cursor stays. Escape closes the list.
Names that start with a dot show when the filter starts with a dot.

The list needs the folder of the shell, on this machine. When the shell runs on another
machine (in `ssh`, or a shell that reports another host), it says "Needs a shell on this
machine". On macOS and Linux pytty asks the system for the folder of a local shell when the
shell does not report it. On Windows only the shell can report its folder, with [shell
integration](#shell-integration) (OSC 7): in a shell that reports none, such as plain
`cmd.exe`, the list says "Needs the folder of the shell".

When there is no list, a note at the cursor says why. Escape, Enter or Space closes it, and
any other key closes it and goes on to the pane, so that nothing you type is lost. On
Windows the note is a menu, which Escape or a click closes.

**Paste Escaped** (`⌃⌘V`, elsewhere `Ctrl+Shift+Alt+V`) pastes the text of the clipboard
as one argument, quoted for the shell. One line ending at the end of the text, which a copy
often takes with it, is left out. On macOS, files copied in Finder are their names on the
clipboard, so Paste Escaped types their names; Paste (`⌘V`) and drag and drop type their
paths, quoted.

When the quoted text has a character that a shell may run as a command, such as a line
break, a tab or another control character, both type nothing and ask first, in the same
dialog as for dropped files, which shows the quoted text. Both are in the command palette,
in the Edit menu on macOS and in the Edit menu of the menu bar on Linux, and on Linux also
in the right-click menu of a pane.

## Copy mode

Select and copy with the keyboard: Copy Mode (`⇧⌘C`, elsewhere `Ctrl+Shift+Space`) puts a
cursor where you type, and vim keys move it over the screen and the history: `h` `j` `k`
`l`, words with `w` `b` `e`, `0` and `$` for the line, `gg` and `G` for the top and the
bottom, Ctrl-U and Ctrl-D by half a page, `[` and `]` between prompts, `/` to find and `n`
`N` for the matches. `v` selects text, `V` lines and Ctrl-V a block; `y` or Enter copies
and leaves copy mode, Escape or `q` leaves without copying. In copy mode these keys come
before a key sequence: with the default prefix `ctrl+f`, Ctrl-F still goes down one page.
So when the prefix is a copy mode key (`ctrl+f`, `ctrl+b`), leave copy mode first to start
a key sequence. In navigation mode the prefix starts its key sequence also when the pane is
in copy mode.

## Timestamps

pytty can show when each line was written, in a column at the right of the pane: the time
of day for today's lines (`14:03:59`), the weekday and the minute for the past week
(`Mon 14:03`), and the date before that (`2026-10-12`). The times are smaller and dimmer
than the text and never cover it: while they show, the pane gives 10 columns to them, so
the terminal is 10 columns narrower and the program in it gets the new size. A burst of
output shows its time once, on its first line. The lines under it that were printed in
the same second show two thin vertical lines (a ditto mark, as in iTerm2) in place of the
same time, so you see where the burst ends. Times are kept all along, so turning them on
shows them for earlier output too.

- `terminal.timestamps` (the Timestamps switch in the Terminal preferences) turns them on in
  all panes. A change applies at once to the open panes and to new ones. A profile's
  `timestamps` replaces the option in the panes that use the profile.
- Show Timestamps (`⇧⌘E`, elsewhere `Ctrl+Shift+E`) turns them on or off in one pane. That
  pane then keeps its own state when the option changes, until it closes.
- `terminal.timestamp_repeat_mark` (the Timestamp repeat mark switch in the Terminal
  preferences, on by default) turns the ditto mark off: the lines with a repeated time
  then show nothing. It applies to all panes at once.

Times show only on the normal screen. A full-screen program, for example vim, less or a
terminal multiplexer such as tmux, uses the alternate screen and draws it again and again,
so its lines get no times: while it runs, the pane shows none and the program gets the
whole width. Agent panes (programs in `sidebar.agent_programs`, or programs that report
their state with OSC 7501 or OSC 21337) also show no times by default, because some agent
programs draw their interface on the normal screen; Show Timestamps (`toggle_timestamps`)
still turns them on in one pane. The lines before and after these programs keep their times. A pane narrower than 20
columns shows no times. The panes of tmux windows (tmux control mode) show none either:
tmux sets their size, so no room is free for the column. A pager that does not switch to
the alternate screen draws its pages on the normal screen, so they get times like any
output: `less` with `-X` (for example `LESS=-RFX`), and the programs that use `less` as
their pager, such as `bat` and `glow`. Without `-X` (`LESS=-RF` is enough with less 530 or
later), less uses the alternate screen, shows no times and gives the screen back when it
quits. Shell integration is not necessary. Lines restored from the last session (`restore.contents`) have no time,
because pytty does not know when they were written.

A new window has the configured size (Columns and Rows in the preferences, `window.columns`
and `window.rows`) whether or not it shows times; the times then take their 10 columns from
the configured columns.

## Spaces

A space is a group of tabs in a window, for example one space for each project. A window
shows the tabs of one space at a time, and the other spaces keep their tabs and their
programs. A space has the name that you give it. Without one, its name is the name of the
git repository of its first tab, or the name of the directory.

A window with two or more spaces shows a sidebar at its left edge. Each
row of the sidebar is a space: the state symbol when a program in the space reports a status
(the same symbols as in the agents list; see [Agents](#agents)), the number of the space
(1 to 9) and its name. On Linux and macOS, the favicon of the project shows before the name, when all
tabs of the space are in one git repository on this computer that has one (`favicon.svg`,
`favicon.png` or `favicon.ico`, for example in `public` or `static`). On macOS, an SVG favicon does
not show. Click a row to show its space.
Right-click a row for Rename Space…, Move Up, Move Down and Close Space. Drag a row to
change the order of the spaces. With the keyboard, use Move Space Up and Move Space Down
in the Window menu of the menu bar (on Linux, press Alt to show the bar) or in the command
palette. On Linux, to move a tab to another space, right-click the tab and select the
space in "Move to Space", drag the tab onto the row of the space (even when the space has
a single tab, since the tab bar stays visible), or use Move Tab to Space in the Window menu
of the menu bar or in the command palette. The tab can also come from the tab bar
of another window. While you drag, the rows that cannot take the tab are dim, and the row under
the pointer has the accent colour: the tab goes there when you drop it. A tab that you drop
beside the rows goes back to its place. On macOS, you can also drag a tab from a tab bar onto a space row in the sidebar
(of the same window or another window), or right-click a space row and choose Move Tab Here,
in addition to Move Tab to Space in the Window menu and the command palette. On Linux and
macOS, the Show Spaces button (the sidebar icon), the New Space button and the New Tab button
sit at the left end of the top row (on macOS, after the window controls in the title bar).
Turn off **Show tab bar buttons** (`window.tab_bar_buttons = false`) in Settings > Window to
hide them. On Windows, the + button beside the `spaces` heading of the sidebar and **New
Space** in the window menu (Alt+Space, or a right-click on the tab strip) make a space, and
**Show or Hide Sidebar** in the same menu shows the sidebar also in a window with one space.
On Windows you can also drag a tab onto a space row, of the same window or of another one,
and a right-click on a row has Move Tab Here too. The row of an agent works the same: drag it
onto a space row, or right-click it and choose Move to Space, to move the tab of the agent.

Show Spaces shows and hides the sidebar, also in a window with one space,
and stays pressed while the sidebar shows. New Space is also in the main menu on Linux and in
the Window menu of the menu bar, with the other space actions.
The Keyboard Shortcuts page of the settings has a Spaces section.

The agents list is below the spaces (see [Agents](#agents)).

The sidebar looks like a part of the terminal: it has the background, the
text colour and the font (family and size of `[font]`) of the terminal, and each space is
one line of text. The colours follow the colour scheme of the terminal for the appearance in
use (with `default_profile`, the scheme of that profile) and change when the appearance
changes. The text has the size of the terminal text: the text scale of the desktop and a
zoom of the font of a window do not change it.

The sidebar makes the panes of the window narrower, so the programs in them get a
resize when the second space opens and when the last but one space closes.

To change the width of the sidebar, drag the line at its right edge. The width is
between 140 and 960 pixels (points on macOS). Each window keeps its own width, also after
a restart. A new window starts with the default width from `[sidebar] width` (200 pixels
by default). In a narrow window, the
sidebar shows narrower, so that the panes keep at least 240 pixels. It gets its width again when you
make the window wider. To show the sidebar even with a single space, set `[sidebar] show = "always"`
in the config file or **Show** on the Sidebar settings page.

A line divides the spaces from the agents list. When you have not moved it, the spaces have 30% of
the height, and the line does not move when you add or close a space. Drag it up or down to give
more room to one list. Each list keeps its heading and two rows, and a list with more rows than its
room scrolls. On Linux, macOS and the web page, double-click the line to put it back to this place.
Each window keeps its own place of the line, also after a restart; a new window starts
with the line at this place. After a drag, the line keeps its part of the height
when the window gets taller or shorter. In navigation mode, the selected row scrolls
into view.

On Windows, Navigate Sidebar does nothing yet.

The shortcuts of the table above (`Ctrl+Shift+S`, `Alt+Down`,
`Alt+Up`, `Ctrl+1` through `Ctrl+9` and `Ctrl+Shift+B`; on macOS `⌃⇧S`, `⌥↓`, `⌥↑`, `⌃1`
through `⌃9` and `⌃⇧B`) go to pytty, not to the program in the pane. To give
one of these keys back to your programs, remove its shortcut in the keyboard shortcut
settings, or write `"unbind"` for it in `[keybindings]`:

```toml
[keybindings]
"alt+down" = "unbind"
"alt+up" = "unbind"
```

The actions do this:

- **New Space** opens a space after the other spaces of the window and shows it. The
  space has one new tab, which starts in the directory of the pane that had the focus.
- **Next Space**, **Previous Space** and **Select Space 1** through **Select Space 9**
  show another space of the window.
- **Move Space Up** and **Move Space Down** change the order of the spaces. Move Space Up
  is not available for the first space, and Move Space Down is not available for the last
  space.
- **Rename Space** asks for a name. An empty name follows the directory again.
- **Move Tab to Space 1** through **Move Tab to Space 9** move the tab to another space
  of the window. The window keeps the space that it shows. A tab of tmux does not move.
  The order of the spaces and the tabs that moved come back after a restart.
- **Close Space** closes all tabs of the space. When programs still run in them, pytty
  asks first. Undo Close brings the space back with its name, its position and its tabs.
  When all tabs of a tmux session (`tmux -CC`) are in the space, pytty detaches from
  tmux, as Close Window does: the session and its programs continue. When the session
  also has tabs in another space, its tabs in the closed space close as with Close Tab,
  and tmux ends the programs in them.
- A space closes when its last tab closes or moves out. The last space closes its window.
- **Show Sidebar** shows or hides the list of the spaces of the window. The Show Spaces
  button does the same. Without it, the list shows when the window has two or more spaces, or
  when you added a machine.
  The choice stays with the window, also after a restart. New Space shows a sidebar that you
  hid, so that you see the new space.
- **Navigate Sidebar** lets you select a space or an agent pane with the keyboard (see
  [Navigation mode](#navigation-mode)).

The hotkey window has one space and no space actions. The program in its pane gets the
keys of the space shortcuts.

Scripts have `pytty new-space`, `pytty rename-space`, `pytty new-tab --space` and
`pytty focus --space`, and `pytty list` shows the spaces of each window (see
[scripting.md](scripting.md)).

### Favorite tabs

Mark a tab that you need often: right-click the tab and use "Favorite", or right-click its row in the agents list
and use "Add to Favorites" (Linux). On the iPhone, hold a tab, or swipe its row in Machines to the right. A favorite has a star, it
comes first among the tabs of the command palette, and the iPhone shows it at the top of Machines. The mark is
the same on all your computers that share tabs. macOS and Windows show favorites only in the command palette.

### Machines

pytty can show the terminals of other computers that run
`tyttyy`. Add them on the Machines page of the settings
(`[[hosts]]`, see [config.md](config.md#other-machines)). The sidebar then has a list of the
machines above the spaces: this computer first, then the others.

Each machine has its own spaces, and the spaces list shows those of the selected machine.

- Click a machine to show the space that you used last there. A machine with no space gets
  one, with a terminal in your home folder on that machine.
- New tabs, splits, spaces and windows start on the selected machine. `Ctrl+1` to `Ctrl+9`,
  Next Space and Move Space count its spaces only.
- On Linux, to move a tab to another machine, drag it onto the machine. A row of the agents list moves its
  tab in the same way. The tab goes to the space with the same name, and pytty makes the space when
  the machine has none. A tab of a space that you gave no name goes to the space that you used last
  there. "Move to Space" in the menu of the tab lists the spaces of all machines, to choose one. For a row of
  the agents list, right-click it and use "Move to Machine".
- On the iPhone, hold a tab in the tab bar or in Machines and use "Move to Machine". For a tab with an agent, one of your
  computers with a move command must be on.
- A program does not move while it runs. A tab with a shell gets a new shell in the same folder. For a
  tab with a program, the machine needs a
  [move command](config.md#the-move-command) (on the Machines page of the settings): it ends the
  program here and continues it there. An agent such as Claude continues its conversation. pytty asks
  first when an agent works at the moment, or when the program is not an agent. When the move fails, the
  tab stays, and pytty says why.
- The symbol of a machine is the most urgent state of its spaces. The agents list shows the
  agents of the selected space. With **Agents of** set to all windows it shows those of all
  machines, with the name of the machine: `main: website`.
- When you update from a version with no machines list, a space with tabs of several machines
  becomes one space for each machine.
- A machine that does not answer shows `offline`, and `refused` when it is there but does not let pytty in. No terminal opens there, and pytty tries
  again until it answers. Its open terminals wait, and then continue where they were.
- **Next Machine** (Ctrl+F, then M) and **Previous Machine** (Ctrl+F, then Shift+M) go
  through the list.

A command from a script (`pytty new-tab -- <command>`, or with `--cwd`) starts on this
computer. Use `--host <name>` for another machine.

### Navigation mode

Navigate Sidebar starts navigation mode: the sidebar shows, also in a window with one
space, and its space on screen is selected. The keyboard focus stays in the terminal, but
the program in the pane does not get your keys until the mode ends.

- **Up** and **Down**, or **k** and **j**, move the selection. At the end of the list, a
  new press goes to the other end; a held key stops at the end. The selection does not
  stop on a heading row of the agents list. With a keyboard layout that has no Latin
  letters, use the arrows.
- **Tab** goes from the spaces to the agents list, then to the machines (when the list
  shows), and back to the spaces.
- **Enter** goes to the selected space, agent pane or machine, also in another window, and ends the
  mode.
- **1** through **9** go to the space with that number and end the mode.
- **Escape** ends the mode and goes back to the pane where it started.

Keyboard shortcuts work while the mode is on: a shortcut ends the mode, and the shortcut
of Navigate Sidebar ends it as Escape does. Other keys and the text of an input method do
nothing. A click in a pane, on a tab or on a row of the sidebar, a menu item and the
command palette also end the mode, and the window stays as it is. When you hold Enter, a digit
or Escape to end the mode, the program in the pane where you go does not get it.

By default the window changes only at Enter. With **Show the selection while navigating**
in the settings window (`navigation_follows` in `[sidebar]`), the window shows each space
or agent pane while the selection moves, and Escape shows the first pane again. A machine shows
only at Enter. An agent
pane of another window shows only at Enter. Last Focused Pane does not go to the panes
that the mode only passed. A tab or a split that the selection passed keeps the pane that
it showed last.

The default shortcut of Navigate Sidebar is the key sequence Ctrl+F, then W
(`prefix+w`). Change it in the keyboard shortcut settings (Spaces section), or bind
`navigate_sidebar` in `[keybindings]`. It is also in the View
menu of the menu bar and in the command palette. A screen reader reads each selected row.

## Last focused pane

Last Focused Pane goes back to the pane that had the focus before, in any tab or window,
also in the hotkey window. Use it again to come back: it changes between two panes. When
the pane that had the focus before is closed, it goes to the pane before that one. A click
that brings a window to the front records only the pane that you click. It is in the
command palette, in the Window menu on macOS and in the Window menu of the menu bar on
Linux. Its default shortcut is the prefix key two times: Ctrl+F, Ctrl+F (`prefix+prefix`).
Change it in the keyboard shortcut settings, or bind `focus_last_pane` in `[keybindings]`.
The import from Windows Terminal gives it the
shortcut of `moveFocus` with the direction `previous`.

## Moving and zooming panes

With more than one pane in a tab, each pane has a title bar. To move a pane, drag its bar
onto another pane, in this tab, in another tab or in another window. The half of the pane
that you drop on lights up, and the dragged pane goes into that half. The pin in the bar
shows the pane in every tab (below). `window.pane_title_bars` shows the bars always or
never.

On Linux, to make a tab a split of another tab, right-click the tab and select Move to
Split > To the Right of or Below, and then the other tab. Or use the mouse: drag the tab
down onto a pane, or show the other tab and drag the row of an agent from the sidebar onto
a pane. The half that lights up is the place. A tab with more panes keeps its splits, and
its programs run on. A tab of tmux or of another machine cannot move this way.

To make one pane large, double-click its title bar, or use Zoom Pane (`⇧⌘↩` on macOS,
`Ctrl+Shift+Enter` elsewhere). The other panes of the tab stay visible as thin strips:
their title bars for stacked panes, or narrow strips for side-by-side panes. Their
programs keep their size. To zoom a different pane, click its strip or move the focus to
it. To show all panes again, double-click the title bar of the zoomed pane, or use Zoom
Pane again.

A pane group is the panes of the split that holds the focused pane. For example, a tab has
pane 1 and pane 2 side by side, and pane 3 below them. The pane group of pane 1 is pane 1
and pane 2. Zoom Pane Group (`⌥⇧⌘↩` on macOS, `Ctrl+Alt+Shift+Enter` elsewhere) zooms the
pane group: pane 1 and pane 2 stay side by side, and pane 3 becomes a thin strip. Use Zoom
Pane Group again to zoom the next larger pane group, the split that holds the zoomed
group. When the next larger group is the full tab, all panes show again. Zoom Pane after
Zoom Pane Group zooms the focused pane alone. Zoom Pane Group is in the View menu, the
command palette, the main menu on Linux and the right-click menu of a pane (Linux and
macOS). It is not available for a pinned pane or in a tmux tab, because tmux zooms one
pane only.

While a tab is zoomed:

- When you split a zoomed pane, the new pane is in the zoom too. Thus, after a split of a
  pane that is zoomed alone, the zoom shows the pane and the new pane. A split of a pane in
  a thin strip shows all panes again.
- You can move the focus between the zoomed panes, and drag the dividers between them. The
  zoom stays.
- When you close a pane, the zoom stays. When you close the pane that is zoomed alone, the
  zoom and the focus move to the pane that gets the focus after a close (below). All panes
  show again when after the close the zoom contains all the panes of the tab. For example,
  zoom the group of panes 1 and 2 in a tab with three panes, then close pane 3.
- When you move the pane that is zoomed alone to another place, or show it in every tab,
  all panes show again.
- Zoom Pane has a check mark only when the focused pane is zoomed alone.

When you close the focused pane, the focus moves to a pane next to it, in the part of the
split that gets its space. When more than one of these panes touches the closed pane, the
one with the longest shared edge gets the focus. If the edges are equal, it is the left or
top one. The same occurs when the program of the pane ends.

A pane group is not the same as the group of pinned panes in the next section.

## A pane in every tab

Show Pane in All Tabs (`⌥⌘P`, elsewhere `Ctrl+Alt+Shift+P`) keeps one pane in view whichever
tab you are in: start `ping 1.1.1.1`, a log tail or a monitor in a pane, pin it, and it
docks at the edge of the window where it was (the bottom for a pane alone in its tab) while
the tabs change beside it. Split the pinned pane to keep another terminal alongside it in every tab.
Drag a divider inside the pinned group to resize its panes, or the divider beside the tabs to
resize the whole group. You can move focus through the group with the usual pane shortcuts.

Click the pin on any member to return the whole group to the current tab with its layout
intact. Pinning a different pane swaps it with the group. Closing a member or dragging
it onto a tab pane takes just that member out. Pinned panes refuse drops. Closing the
last tab leaves the group as the window's tab. Session restore brings a pinned group
back at the same edge with its splits.

## Broadcast input

Type into many panes at once, as with iTerm2's Broadcast Input. `⇧⌘I` (`Ctrl+Shift+I` on
Windows and Linux) turns it on for the panes of the tab on screen, and off again; other
tabs and panes shown in all tabs get nothing. Hold the shortcut down and a menu opens at
the cursor to widen it: also the other tabs of the window, also the pinned panes (each on
its own), all windows, only from this pane, or stop. The menu shows what is in effect.
The same choices are in Edit > Broadcast Input and the command palette, with Broadcast
Input to This Pane to choose panes one by one. Typing and pasting in any
pane of the group then reaches all of it, which red stripes mark; the same action again,
or Stop Broadcasting Input, ends it. Broadcast Input Only From This Pane makes one pane the
sender: typing in the others then stays in each. Pastes that could run commands ask once
for the whole group. `pytty send-text` still types only into the pane it names.

## Scripting

The `pytty` command controls the running app: open windows, tabs and splits with a
directory or command, type or paste text, read a pane's text, set titles and badges, change
settings and send notifications.

```sh
pytty new-tab --cwd ~/src -- nvim
pytty split --direction down -- htop
pytty send-text 'make test\n'
pytty get-text --scrollback > log.txt
```

See [scripting.md](scripting.md) for every command and the JSON protocol underneath.

## Web page

With **Settings > Web Page** on, pytty is also a page in the browser, for a phone or another computer
of yours: the same machines, spaces, tabs and agents, at the same time as the windows. It answers
only on this computer, and Tailscale brings it to your devices. [web.md](web.md) has the set-up, who gets
in, the touches of the phone, and `pytty-headless` for a computer without a screen.

## Migrating from iTerm2

```sh
pytty import iterm2 --dry-run   # show what would change
pytty import iterm2             # write it
```

This brings over your iTerm2 profiles (font, cursor, Option as Alt, closing on exit, command,
directory, badge, automatic switching rules), triggers, smart selection rules that open links,
key bindings and the hotkey window. iTerm2's own files are only read.

The import adds profiles and does not change your general settings. The default profile of iTerm2
becomes the profile of new windows, when you have not selected one yet. To use the settings that
pytty had before the import, select "None" in "Default profile". An iTerm2 profile with the name
"Default" becomes "iTerm2 Default", because "Default" is the name of the general settings.

Transparency, blur, the window size, the bell, copy on select and the question at quit are for
all profiles in pytty. The import does not set them. The list at the end names each one that is
different from yours, with the value and the page of the settings window where you can set it. It
also names everything else that is not imported, with the reason. On macOS the settings window
offers the import on first launch when it finds iTerm2's preferences.

## Migrating from Windows Terminal

```sh
pytty import windows-terminal --dry-run   # show what would change
pytty import windows-terminal             # write it
```

This brings over your Windows Terminal profiles (command line, starting directory,
environment, font, colour schemes, cursor, background image, closing on exit), key bindings
pytty has an action for, and the quake window as pytty's hotkey window. What you set for all
profiles in Windows Terminal (`profiles.defaults`) goes into each imported profile.
`settings.json` is only read.

The import adds profiles and does not change your general settings, as the import from iTerm2
above. Opacity, acrylic, padding, the bell, the window size, copy on select and the light or dark
theme are for all profiles in pytty: the list of what is not imported names the value and the
page of the settings window where you can set it.

## Session restore and privacy

pytty reopens your windows, tabs, splits and their directories at the next launch
(`restore.enabled`), with the size and the place of each window, and maximized or full
screen if it was:

- Quit (pytty's menu or shortcut, "Quit" in the GNOME dock or app menu, "Close all windows"
  in the Windows taskbar, "Quit" in the macOS Dock, also logout and shutdown): every window
  that is open comes back. When programs still run, pytty asks one question for all
  windows; Cancel keeps all of them open.
- On Linux and Windows pytty ends when you close its last window. That window comes back,
  also when you closed it with its close button and confirmed the question about running
  programs. If you cancel the question, nothing closes.
- A window that you close while other windows stay open does not come back.
- A window that ends with its last tab or pane (`exit`, Close Tab) does not come back.
- The hotkey window does not come back: the hotkey opens a new one. After Relaunch to
  Update (below) it comes back with its programs.
- On macOS pytty stays open when you close its last window, so only the windows open when
  you quit come back.

The size and the place of a window:

- A window that comes back gets the size it had, and it is maximized or full screen again
  if it was. On the same display its normal size stays the same over any number of quits
  and launches.
- **Restored windows** in the Session Restore settings (General > Session Restore;
  `restore.window_frame`) changes that: **Default size** opens each window that comes back
  as a new window, with the Columns and Rows of the Window settings. A maximized or full
  screen window stays maximized or full screen. **Last size and position** is the default.
- A new window (New Window, or a launch with nothing to restore) gets the Columns and Rows
  of the Window settings (Window; `window.columns`, `window.rows`), at
  the scale of its display.
- macOS and Windows put a restored window back where it was.
- On GNOME on Wayland with the pytty extension (see "Hotkey window"), each window has a
  home place: a display, a place on it, a size and a state. While the home display is
  connected, the home place follows each change of the window, also a move to another
  display, which is then the home display. A window comes back at its home place. When its
  home display is not connected (the dock is away), it comes back where it was while that
  display was away (its temporary place), or as a new window. A new window opens in the
  centre of the display under the pointer, each next one a step lower and to the right,
  and that display is its home. A window is never larger than the free area of its
  display, and a window that pytty makes smaller to fit keeps its larger home size.
- With the extension, a window also comes back minimized if it was minimized, and on all
  workspaces if it was there. The windows come back in the order of their last focus: the
  window that you used last is on top and gets the focus again. After Relaunch to Update
  (below) each window also comes back on its workspace. After a quit the windows open on
  the workspace in use: GNOME removes a workspace when its last window closes, so the
  numbers of the workspaces can change. The extension of an older pytty gives the places
  only.
- While pytty runs, a window jumps to its home place when its home display connects, also
  when you put it on another display meanwhile. It also goes back there when another
  display or a panel changes, so what GNOME changes then is not kept. A window that you
  drag at that moment stays where you drop it, and that place is its home. To keep a window
  on the laptop display, move it there while its home display is connected.
- While the extension is off (GNOME turns it off on the lock screen), the saved places do
  not change. When it is on again, each window goes to its home place.
- Without the extension, and on other Linux desktops, the desktop places each window; on
  Wayland no program can choose its position. GNOME opens a window on the display under the
  pointer, at a free place or near the top left corner. If the saved size is larger than
  that display, the window gets smaller and keeps the smaller size. GNOME maximizes a new
  window that covers more than 80 % of the free area of the display (GNOME setting
  `org.gnome.mutter auto-maximize`). A launch on another desktop, or the second launch in a
  row without the extension on GNOME, forgets the home places.

It does not save what was on screen unless you turn on
`restore.contents`: scrollback often holds passwords or tokens a command printed, so keeping
it on disk is your choice. Restored state lives in a directory only your user can read
(`~/.local/state/pytty`, `%LOCALAPPDATA%\pytty` on Windows), never in the config file.

On macOS and Linux the programs in your panes also keep running when you quit pytty, when
it crashes and when you update it (`restore.processes`, on by default): the next launch
shows the same shells and programs where they were, with their screens. A small helper
(`tyttyy`, or `pytty-ptyd` where there is none) holds them meanwhile; it keeps each screen and the end of what the programs
print in memory, never on disk, and exits when the last program has ended. Closing a
pane, tab or window ends its programs as always; on Linux, where pytty ends with its last
window, the close button of that window is a quit and keeps them (Close Window, its
shortcut and `exit` still end them). When this is active, the menu labels Quit as **Quit
(Keep Programs)** and shows **Quit and End Programs** (`quit_and_end_programs`; on Linux
in the main menu and in File of the menu bar, on macOS in the app menu, and in the command
palette) to quit and end everything; to always end programs with the app, set
`restore.processes = false`. Restarting the computer ends them, and so does logging out
on macOS. On Linux (the Flatpak included) they survive a logout when your user's systemd
manager keeps running: run `loginctl enable-linger` once if you want that.

### Terminals opened elsewhere

With **Show terminals opened elsewhere** (`restore.show_new_sessions`, off by default) a terminal
that starts in pytty on another computer, or on its [web page](web.md), gets a tab here too. This
is for the `tyttyy` sessions of this computer and of the `[[hosts]]`, also for those that run when
pytty starts. The tab opens in the background, with the other terminals of its machine.

- Both places show one terminal. To close the tab, or to select **Quit and End Programs**, ends
  its program in both. A normal quit does not.
- A terminal has one size: that of the place where it was used last.
- It works only when programs keep running after a quit (`restore.processes`).

### The same tabs on each computer

With **Share tabs between computers** (`[cluster]`, off by default) pytty shows the same machines, spaces, tabs
and splits on all your computers. Open a tab on one and go on with it on another. A computer can be off:
its tabs stay in the list, and what you change meanwhile gets there when it is back.

1. Install [Tailscale](https://tailscale.com) and `tyttyy` on each computer, with the same Tailscale user.
2. On each one, bring the two ports to your tailnet, and start `tyttyy listen`:

   ```sh
   tailscale serve --bg --tcp=9091 --proxy-protocol=2 tcp://127.0.0.1:9091
   tailscale serve --bg --tcp=9092 --proxy-protocol=2 tcp://127.0.0.1:9092
   ```
3. On each one, list the devices that can use its terminals, one name in each line of
   `~/.config/tyttyy/devices` ([the list](cluster.md#the-list-of-devices)). **Without the list no device can
   connect.** The names are those of `tailscale status`:

   ```
   laptop
   phone
   ```
4. Turn it on in Settings > Shared Tabs, and write the name of one other computer in **Connect with**. The
   computers tell each other about the rest.

- A device in the list has your shell on that computer, so do not list what does not need it, such as your servers.
  Another user of Tailscale never gets in. When a device is refused, the log of pytty has the line to add.
- Each computer has its own tab on the screen. A new tab from another one opens in the background.
- To close a tab ends its programs for all. Quitting pytty ends nothing.
- The hotkey window, pinned panes and tmux tabs stay on their own computer.
- All windows of pytty show the same tabs then, and one of them comes back at the next launch.

### Relaunch to Update

When a package update, the Flatpak or an installer replaces pytty while it runs (Linux;
the macOS app follows), each window, the hotkey window too, shows a row: "New version
v<version> is installed." or "New build (<version>) is installed.", with three controls:

- **Relaunch to Update** quits pytty and starts the new build at once. pytty asks first
  only about the programs that the relaunch ends: the panes of `restore.skip`, and all
  panes when `restore.processes` is off. Each window comes back with its size and place,
  also when you set Restored windows to Default size or turned session restore off. The
  hotkey window comes back with its programs, on the screen if it was there, else at the
  next press of the hotkey or of your shortcut for the Toggle Command. With the GNOME Shell extension the windows also come back on
  their workspaces, minimized if they were, in their order.
- **Dismiss** hides the row in all windows until pytty starts again. The menu item
  Relaunch to Update stays (in the main menu above Quit, and in the pytty menu of the menu
  bar).
- **Do not show again for this version**, then Dismiss: the row does not come again for
  this version. A newer version shows it again.

The row takes its height from the panes, so a program in a pane gets one size change when
the row shows and one when it goes.

On GNOME the relaunch also updates the pytty GNOME Shell extension when you installed it,
also when you turned it off (it stays off). GNOME starts the new extension only at the next
login, so a second row asks you to log out and log in again; its Dismiss hides it for this
version of the extension. When the extension is not installed, the row of the update has a
second line that recommends it, with a button Show that opens its row in the preferences.
pytty installs the extension only when you click Install there.

On Windows there is no row: setup does not replace a running pytty.

### Commands and environments that come back

When a pane's process is no longer running at the next launch (for example after a
restart of the computer), pytty does not blindly open a bare login shell with the default
environment. With **Restore running commands** (`restore.commands`, on by default):

- Panes launched with a custom command or custom environment (via a profile, `pytty
  new-tab --env KEY=VALUE -- ...`, or `pytty split`) come back with that same command and
  environment.
- Interactive shell panes running a foreground program (such as an editor, `ssh`, or a
  CLI tool started with custom environment variables) restart that command in its working
  directory with its non-ephemeral environment changes intact, so separate sessions in
  the same directory keep their own configuration variables. When the restored foreground
  program ends, the pane starts its usual shell.
- Stateful programs or hooks whose resume arguments differ from their initial command line
  can also override a pane's saved command with `pytty set-restore-command [--pid PID] --
  <command...>` (keeping the pane's working directory and environment diff intact; scoped to
  that process when `--pid` is given).
- Ephemeral boot and desktop variables (`WAYLAND_DISPLAY`, `DISPLAY`,
  `DBUS_SESSION_BUS_ADDRESS`, `SSH_AUTH_SOCK`, `XDG_RUNTIME_DIR`, `PYTTY_*`, `SHLVL`,
  `PWD`, etc.) are never saved, so restored programs pick up the new desktop session.
- Destructive and one-shot foreground commands listed in **Skip commands on restore**
  (`restore.skip_commands`, such as `rm`, `sudo`, `reboot`, `git`, `cargo`) are not
  restarted automatically; panes explicitly launched with a custom command still come
  back.
- After **Quit and End Programs** nothing comes back that it ended: no foreground
  program, no custom command and no `set-restore-command` override. The panes come back
  with their working directories, their launch environments and their shells.
- Saved commands and environments are stored only in `session.toml` inside pytty's
  private per-user state directory (0700 directory, 0600 file on macOS and Linux), never
  in `config.toml`, and are checkpointed in the background while pytty runs so they
  survive crashes too. Panes omitted by `restore.skip` are not saved.

Programs can read the clipboard through OSC 52 only after you allow it
(`clipboard.osc52_read = "ask"`, or `"deny"`); writing to it is allowed by default
(`clipboard.osc52_write`). pytty asks before it pastes text with line breaks into a
program that would run each line at once (`clipboard.confirm_paste`). zsh, fish and most
editors turn on bracketed paste and take the text without running it, so pytty does not
ask there. Files a program sends for download (iTerm2's `it2dl`) are never saved without
asking (`images.downloads`). The clipboard question and the Save Download dialog name the
tab of the program, for example "Tab 1 of logs", because the program can be in a tab or a
space that does not show. The config warns about environment variables that look like
secrets: keep tokens in your shell profile or a keychain instead.
