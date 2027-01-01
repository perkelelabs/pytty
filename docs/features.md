# Features and scope

Scope is iTerm2's essential features (iTerm2 3.7.6, 2026-10-15) minus its known problems,
on macOS, Windows and Linux. Tiers drive milestone order (see [roadmap.md](roadmap.md)).

## P0: daily-driver replacement

- Tabs, split panes (horizontal/vertical, zoom of a pane or of its pane group with the
  rest as thin strips, keyboard navigation, dim inactive pane,
  undo close for panes, tabs and windows within `window.undo_close_seconds`, Last Focused
  Pane goes back to the pane before in any tab or window)
- A tab as a split of another tab: drag it onto a pane, or use Move to Split in its context
  menu (Linux)
- Hotkey window (global shortcut, dropdown/quake style), reliable on every OS
- Profiles: made, edited, renamed, reset and deleted on the Profiles page of the settings
  or in the text config; automatic reload on file change; per-profile send-to-terminal
  keybindings (`[profiles.<name>.keybindings]`); the settings windows select the
  default and hotkey profile from the profiles of the file
- Send-to-terminal keybindings (`send_escape:`, `send_text:`, `send_hex:` with optional
  `primary:` scope), global and per-profile, with primary-screen `Ctrl+Left`/`Ctrl+Right`
  word movement by default, iTerm2 `GlobalKeyMap`/`Keyboard Map` and Windows Terminal
  `sendInput` import, and scoped Reset to Defaults actions in Settings
- Search: regex, highlight all matches, jump between matches, search across tabs
- Selection autoscroll: dragging a selection above or below a pane scrolls the history,
  faster the farther out the pointer is, and the selection follows
- Touchpad scrolling with a glide after the fingers lift, also in programs with mouse
  reporting: on Linux pytty makes it, at the speed of GTK applications; on macOS and
  Windows the system makes it
- Smart selection (regex rules), Cmd/Ctrl-click URLs (also `example.com` without
  `https://`), OSC 8 hyperlinks,
  semantic history (`path:line` opens in the configured editor, chosen in Settings from the
  installed editors or as a checked custom command; it also opens the config file)
- Rules that select the program for each kind of link, such as a browser for some web addresses or
  a viewer for images: Open Links on the Links page of the settings, with the installed programs to
  select from (`[[links.open]]` in the config file); folders open in the file manager
- Executable files as a kind of link of these rules, to run them in a pane. The context menu
  of a file link has Run in Split Pane and Open in Text Editor (Linux)
- Shell integration: OSC 133 A/B/C/D (+ iTerm2 `aid=`, `k=`), jump to previous/next prompt,
  select command output, copy last command and output, exit status marks; OSC 7 and
  OSC 1337 CurrentDir/RemoteHost
- Notifications: OSC 9, OSC 777, bell, "long command finished"; OSC 9;4 progress
- Truecolor, ligatures, emoji, minimum contrast, light/dark dual-mode colours
- Mouse reporting, Option/Alt-as-Meta, kitty keyboard protocol, bracketed paste, and a
  warning before a multi-line paste into a program that has not turned it on, OSC 52
  clipboard (write allowed, read asks)
- Window/session restore: the windows open at quit come back (also "Quit" in the GNOME dock
  and "Close all windows" in the Windows taskbar, which ask each window to close), with
  their size and maximized or full screen state, and on their screen at their place on
  macOS, Windows and GNOME on Wayland with pytty's GNOME Shell extension (a home place, and
  a temporary place while the home screen is not connected; with the extension also their
  minimized state, stack order and focus, and after Relaunch to Update their workspace).
  `restore.window_frame` set to
  `default` opens them with the default size. On Linux and Windows the app ends with its
  last window; when the user closes that window, it comes back too. A window closed while
  others stay open, the hotkey window and a window that ends with its last pane (`exit`,
  Close Tab) do not come back. `restore.skip` omits panes by foreground program when
  saving: a surviving split expands into the empty space, empty tabs and windows
  disappear, and a pinned group left alone in a window becomes a regular tab. If the
  active tab is omitted, the next surviving tab in manual order is selected, or the last one
- Programs outlive the app (`restore.processes`, on by default; macOS and Linux): quitting,
  a crash or an update leaves the programs in the panes running in a small daemon
  (`pytty-ptyd`), and the next launch shows them again with their screens, without tmux.
  Closing a pane, tab or window ends its programs as always (on Linux the close
  button of the last window quits, so they run on); `quit_and_end_programs` quits and ends them all. On
  Linux, also in the Flatpak, the daemon and each program run in systemd scopes of their
  own. Windows ends programs with the app.
- Relaunch to Update (Linux, Windows and macOS): when a package, the Flatpak or an
  installer replaces pytty while it runs, each window, the hotkey window too, shows a row
  with "Relaunch to Update", "Dismiss" and "Do not show again for this version", and the
  menu has Relaunch to Update while the new build waits. The relaunch quits and starts the
  new build at once: the windows come back with their places, the programs in the panes
  keep running (not those of `restore.skip`), and the hotkey window comes back with its
  programs, on the screen if it was there. On GNOME it also updates an installed pytty
  GNOME Shell extension, which starts at the next login. On Windows the menu is the window menu,
  and the programs in the panes end, WSL shells too: pytty asks first when programs run. The
  windows, the tabs and the working directories come back.
- Command and environment restore (`restore.commands`, on by default): when a pane's
  daemon process is gone (for example after a reboot), pytty restarts panes with their
  saved command (`argv`), working directory, and non-ephemeral environment changes
  (captured from explicit launch options or the live OS process: Linux `/proc`, macOS
  `KERN_PROCARGS2`, Windows PEB), so multiple sessions in the same directory keep separate
  environments and configs. Destructive/one-shot foreground commands in
  `restore.skip_commands` are skipped, and exiting a restored foreground program drops
  back to the pane's usual shell; after `quit_and_end_programs` the ended programs do not
  start again
- Large scrollback with bounded memory (compressed and/or spilled to disk), never unbounded RAM

## P1: beloved, differentiating

- tmux `-CC` control mode: tmux windows/panes as native tabs/splits (cross-platform is a
  differentiator: only iTerm2 has it today)
- Inline images: OSC 1337 File/MultipartFile (imgcat), kitty graphics, sixel
- Triggers: regex on output -> highlight / notify / send text / set user var. Must not
  slow down the fast path (iTerm2 disables its fast path when triggers exist)
- Copy mode (vim-style keyboard selection), paste history, advanced paste, per-pane docked multi-line composer (`toggle_composer`)
- Instant replay and timestamps
- Broadcast input (incl. asymmetric source). The shortcut covers the panes of the tab on
  screen only; held down it opens a chooser to add the window's other tabs and its pinned
  panes (independently), all windows, a single source, or stop
- Held shortcuts act once per press unless they step through something (scrolling, moving
  a divider, font size, next match): a held `cmd+2` selects once and flashes no menu
- Show Pane in All Tabs docks a pane at a window edge. Split it to keep a group of
  terminals visible together across tabs
- Badges (OSC 1337 SetBadgeFormat), captured output, annotations
- Automatic profile switching (host / user / directory)
- Command palette / open quickly
- Folding command output blocks
- Session status for agent workflows: OSC 9;4, OSC 7501, OSC 21337 ("which session waits for me").
  With `window.tab_order = "attention"`, numbered shortcuts (Cmd+1 through Cmd+9 on macOS)
  reach blocked tabs first, then errors, then unseen completions. Each tab uses its most
  urgent OSC 7501 record across all its panes. The pinned panes count in every tab of the
  window. A completion clears when you go to its pane. One that comes in the focused pane
  does not move the tab, and clears when you act in the pane or leave it.
  Typing in a pane clears its errors. Groups keep your manual
  order, including moves made while grouping is on. Regrouping waits until a drag ends
  and preserves the selected tab. Session restore uses the manual order. The default is
  `"manual"`. The activity list (`show_activity`, in the command palette and in the menus,
  no default shortcut) shows the panes of all windows that need you, failed, finished or
  work, or that have desktop notifications that you did not see; Enter goes to the pane.
  `pytty activity` prints it for scripts.
  Agent panes: the panes of agent programs (`claude`, `codex`, `agy`, `antigravity`, `pi`,
  `opencode` and the names in `[sidebar] agent_programs`) and the panes whose program
  reports a state (OSC 7501, OSC 21337). Next Agent and Previous Agent (Alt+Shift+Down and
  Alt+Shift+Up, ⌥⇧↓ and ⌥⇧↑ on macOS) go through those of the agents list (by default of the
  space on screen), and First Agent by Priority (Ctrl+F, Space) cycles through the agent
  panes in priority order across all windows (triage panes that need you first, with
  held-prefix and held-Space repeat); `pytty list --json`
  gives the agent program of each agent pane. pytty does not read the screen (ADR 0031).
  The state of an agent pane: Needs you, Failed, Finished, Working, Idle or Unknown. A
  finished agent pane shows Idle after you went to it, or acted in it when it had the focus. A hook of an agent program, which has
  no terminal, reports the state with `pytty report`.
- Spaces: a level of groups of tabs in a window, for example one space for each project
  (ADR 0030). A space has a name that the user gives, or the name of its git repository or
  directory. A sidebar at the left edge of the window shows the spaces, with the
  status of each space, when the window has two or more spaces (or always with
  `[sidebar] show = "always"`, or after Show Sidebar).
  On Linux and macOS, a space whose tabs are all in one git repository shows the favicon of that
  project (not an SVG favicon on macOS), and each row of the agents list the icon of its agent
  program.
  A drag of its edge changes its width (140 to 960 px; default from `[sidebar] width`,
  200 px); each window keeps its width after a restart.
  A drag of a row or Move Up and Move Down change the order of the spaces. A tab moves to
  another space with Move Tab to Space, by dragging a tab onto a space row,
  with "Move to Space" in the context menu of a tab (Linux) or of an agent row, by dragging an agent row
  onto a space row, or with "Move Tab Here" in a space
  row's context menu (macOS and Windows).
  A machines list above the spaces shows this computer and the other machines of
  `[[hosts]]` that run `tyttyy`. Each machine has its own spaces, and new tabs start on the
  machine on screen (ADR 0037). On Linux, a tab dropped on a machine, or sent with "Move to Machine"
  in the context menu of an agent row, moves there, and its agents
  continue their conversations (ADR 0038). The iPhone app has it in the menu of a tab.
  Below the spaces, the sidebar shows the agents list: one row for each agent pane, with
  its state, its place (on Linux the title of the tab has its own line in the priority
  order) and the name of its program, grouped under a heading row for each
  space or with the panes that need you first (for each window with Sort Agents by
  Priority); a click goes to the pane. On Linux the sidebar has the colours and the font
  of the terminal, compact rows, a state symbol in the colour of the state and a bold row
  for an agent that needs you, as the sidebar of herdr. Navigation
  mode (`navigate_sidebar`) selects a space or an agent pane of the sidebar with the
  keyboard (ADR 0032). Windows does not have navigation mode yet.
- Scripting via a small CLI + local IPC (no Python runtime download)

## P2: nice to have

Status bar, session notes, tab groups and pinning, SSH integration (file transfer),
password manager, background image, cursor guide, session archives, OSC 1337 SetUserVar.

## Deliberately out

- AI chat / AI orchestration / companion relays: none, not even as an opt-out. *Talk* of the iPhone app
  reads the messages of the agent that the user runs aloud, and types what the user says into its message, with the
  voice and the dictation of iOS on the device. It asks no model and answers nothing itself.
- Embedded web browser, Touch Bar, Toolbelt bloat, Python runtime

## Designed-out iTerm2 problems

| iTerm2 problem | pytty answer |
|---|---|
| Slow output, latency with big scrollback or triggers | Ghostty-grade VT engine, render on vsync only when dirty, triggers run off the hot path |
| Unbounded memory (100 GB reports) | Scrollback has a byte budget; old pages compressed or spilled to disk |
| Binary plist settings, not versionable, leak history/tokens | One TOML file (+ includes), secrets never stored in it, state kept separately |
| Overwhelming settings UI | Small native settings UI for common options; everything else is text with docs |
| RCE via response sequences, SSH integration writing to remote `/tmp` | Response sequences off unless safe; no auto-installed remote helpers; fuzzing in CI |
| macOS only | Same core everywhere, native frontends per OS |

## De-facto escape sequences the core must implement

OSC 1337 File / MultipartFile / CurrentDir / Copy / SetUserVar / SetBadgeFormat (parse all
keys, implement these), OSC 9 and 9;4 (disambiguate from ConEmu OSC 9;n), OSC 133 with
iTerm2 extensions, OSC 7, OSC 8, OSC 52, OSC 777, kitty keyboard and graphics, sixel,
DECSET 2026 synchronized output, mode 2027 grapheme clustering.
Watch: OSC 1337 Capabilities, OSC 21337, OSC 7501.
