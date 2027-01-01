# Core API

How a frontend drives the shared core. Rust frontends (Windows, Linux) use `pytty-core`
directly; the Swift frontend goes through `pytty-ffi`, which wraps the same calls. Every
id is a plain `u64` (`id.get()`, `Id::from_raw`), every action has a stable string id,
and every snapshot is flat plain data, so the C ABI stays thin.

Crates, bottom up:

| Crate | Role |
|---|---|
| `pytty-pty` | PTY per platform: Unix (`posix_openpt` + `posix_spawn`, login shell, `TIOCSWINSZ`) and Windows ConPTY (sideloaded `conpty.dll`, kernel32 fallback) |
| `pytty-vt` | The terminal engine (libghostty-vt) behind pytty's own API: parsing, render state, input encoding, selection, search, OSC events |
| `pytty-core` | `Workspace` (windows, tabs, splits, actions, config), `Session` (one terminal), frame building, themes, shortcuts |
| `pytty-frame` | The plain-data `Frame` the core fills and the renderer draws |

## The frontend loop

```rust
use std::sync::Arc;
use pytty_core::{Notify, Workspace, WorkspaceEvent};

// 1. The notifier: called from any thread; only schedule work on the UI thread.
let notifier = Arc::new(move |what: Notify| ui_queue.post(what));
// 2. Load the config file (platform location) and watch it for changes.
let (mut ws, diagnostics) = Workspace::load(None, notifier);
// 3. Open the first window; the core starts the user's login shell in it.
let window = ws.open_window(None)?;

// 4. On the UI thread, for every notification (coalesce them per frame):
for event in ws.poll_events() {
    match event {
        WorkspaceEvent::WindowOpened(id) => { /* create the native window */ }
        WorkspaceEvent::LayoutChanged(id) => { /* re-read ws.snapshot(id), add/remove pane views */ }
        WorkspaceEvent::Pane { pane, event } => { /* title, bell, notification, OSC 52, exit */ }
        _ => { /* see "Events" below */ }
    }
}
// Notify::Pane(pane): redraw that pane:
let changed = ws.session(pane).unwrap().fill_frame(&mut frame_of_pane)?;
```

Rules:

- A `Workspace` lives on the UI thread. The notifier must never call back into it
  synchronously (it is also invoked from inside workspace calls); post to the UI loop.
- Notifications are coalesced: `Notify::Workspace` fires once until `poll_events`, each
  `Notify::Pane` once until that pane's `fill_frame` or `poll_events`. Missing one is
  impossible; spurious ones are harmless.
- Call `poll_events` on every notification (pane notifications may carry session events
  such as a title change). It also applies config reloads and closes exited panes.

## Windows, tabs and panes

| Call | Does |
|---|---|
| `Workspace::new(config, notifier)` / `Workspace::load(path, notifier)` | Create; `load` reads the file (default location when `None`) and hot-reloads it. Both return `Vec<ConfigDiagnostic>` (unknown shortcuts, invalid colours, unreadable file, with line and column). |
| `open_window(size)` | Window with one tab running the default profile. `size: Option<GridSize>`; `None` uses `[window] columns/rows`. Emits `WindowOpened` and `LayoutChanged`. |
| `windows()` | Open window ids. |
| `snapshot(window) -> WindowSnapshot` | The window as plain data (below): the tabs that it shows, which are the tabs of its active space. |
| `spaces(window) -> WindowSpaces` | All spaces of the window with their tabs as plain data (below), also the tabs that the window does not show. The palette, the activity list and scripting read it. Each window has one space until `new_space` makes a second one (ADR 0030). |
| `set_shows_spaces(shows)`, `shows_spaces() -> bool` | The frontend shows the spaces of a window: it has a control that selects a space. Call it one time at start, before a restore. Without it, each window has one space, because the tabs of a space that is not on screen would have no tab button: the space actions are not available (`Unavailable::NoSpaces`), `lookup_key` finds no shortcut of a space action (the key goes to the program), `palette_items`, `shortcuts` and `search_shortcuts` do not list the space actions, and a restore puts all tabs of a window into one space. The C ABI has `pytty_app_set_shows_spaces`. The Linux, macOS and Windows frontends call it. |
| `set_shows_machines(shows)`, `shows_machines() -> bool` | The frontend shows the machines above the spaces (ADR 0037). Call it one time at start, after `set_shows_spaces` and before a restore. It connects to the `[[hosts]]` and keeps the connections. A restore then gives each tab a space of its machine, also from a file of a frontend that showed no machines: a space with tabs of several machines becomes one space for each. Without it all spaces are spaces of this computer, `machines` is empty, and the machine actions are not in the lists of actions. |
| `machines(window) -> Vec<MachineRow { machine, name, active, link, state }>` | The machines list: this computer (`machine` is `None`, `name` its host name), the `[[hosts]]` in their order, then other machines that have a space. `link` is `Here`, `Connected`, `Connecting`, `Offline` (no answer) or `Refused` (the machine is there, but nothing listens or it closed the connection at once; only the transport `tcp` can tell); `state` is the most urgent `space_state`. Empty with no other machine and in the hotkey window. Read it again when `agent_panes_revision` changes. |
| `select_machine(window, Option<&str>) -> Result<bool>` | A click on a machine: shows the space of it that the window showed last, or makes one. An error, with the event `MachineUnreachable { window, machine }`, when it needs a new tab and the machine does not answer. |
| `new_space(pane, &SpawnOptions, name) -> Result<Option<OpenedTab { space, tab, pane }>>` | The `new_space` action with a result: a new space after the other spaces of the window of `pane`, on screen. Its one tab is the tab that `new_tab` makes (profile, `window.new_tab_split`), in the directory of `pane` when the options have none. From a pane of tmux it is a tab of pytty. `name` is the name of the user; `None` or an empty name follows the directory. `None` when the frontend does not show spaces, in the hotkey window, and when `pane` is gone. |
| `new_tab(pane, space: Option<SpaceId>, &SpawnOptions) -> Result<Option<OpenedTab>>` | A new tab at the end of `space` (default: the space of `pane`), in the directory of `pane` when the options have none. The tab becomes the active tab of its space, and the window shows the same space as before. `None` when `pane` or `space` is gone, and when `pane` shows tmux and no `space` is given (tmux makes the tab later). With a `space`, the tab is always a tab of pytty. |
| `rename_space(space, name: Option<String>) -> bool` | Set the name of a space. `None` or an empty name follows the directory again. The answer to `AppUi::RenameSpace`. |
| `select_space(space) -> bool`, `move_space_to(space, index) -> bool` | A row of a list of spaces: a click shows the space in its window, and a drag moves it among the spaces of its window (the window shows the same space as before). `false` when nothing changed. |
| `move_space_by(space, delta) -> bool`, `move_space_unavailable(space, delta) -> Option<Unavailable>` | Move Up and Move Down of a row: move the space by `delta` places among the spaces of its window (the window shows the same space as before). The reason: `OneSpace`, `FirstSpace` (`delta` below 0), `LastSpace` (above 0), `NoSpaces` or `HotkeyWindow` for the window, `NotNow` when the space is gone. `move_space:-1` and `move_space:1` give the same reason for the space on screen. |
| `move_tab_to_space(tab, space) -> bool` | Move a tab to the end of another space: the tab context menu, and a tab that the user drops on a row of a list of spaces. The tab can come from another window. It becomes the active tab there, and the window of the space shows the same space as before. A space left without tabs closes, and so does a window. Not for a tab of tmux. `move_tab_to` moves a tab to the space on screen of another window. |
| `move_tab_to_space_unavailable(tab, space) -> Option<Unavailable>` | Why `move_tab_to_space` cannot move the tab: `SameSpace`, `OtherMachine` (the space is on another machine), `TmuxTab`, `HotkeyWindow` or `NoSpaces` for the window of the space, `NotNow` when the tab or the space is gone. A drop target reads it before it accepts a tab, and a menu gives the reason. `move_tab_to_space:N` gives the same reason for the tab of the pane. |
| `space_showing(pane) -> Option<SpaceId>`, `tab_showing(pane) -> Option<TabId>`, `space_pane(space) -> Option<PaneId>`, `window_of_space(space) -> Option<WindowId>` | Lookups in all spaces: the space and the tab that show a pane (for a pinned pane: the ones on screen), the pane that gets the focus when a space shows (`activate_pane` with it shows the space and raises the window), and the window of a space. |
| `panes_of_space(space) -> Vec<PaneId>` | The panes of all tabs of a space, tab by tab, without the pinned panes: they show in each tab, but they are in no tab. The status of a space in a sidebar uses these panes, as the indicator of a tab uses the panes of the tab. Empty when the space is gone. |
| `move_tab_to_machine(tab, window, Option<&str>, Option<SpaceId>) -> bool` | A drop of a tab on a machine (ADR 0038): moves it to a space of that machine in `window`: the given one, else the one with the name of its space (a new one when there is none). It takes some seconds. The event `TabMove { window, tab, title, machine, state }` says `Started`, then `Done { space }` or `Failed(reason)`. The space on screen stays |
| `move_tab_to_machine_unavailable(tab, window, Option<&str>) -> Option<Unavailable>` | Why it cannot: `SameMachine`, `NoMoveCommand` (a program runs, and neither the `[[hosts]]` entry nor another member of the cluster has a move command), `Moving`, `TmuxTab`, `NoMachines`, `HotkeyWindow`, `NotNow` |
| `move_tab_to_machine_question(tab, Option<&str>) -> Option<String>` | Ask the user this before the move: an agent works, or a program is not an agent. `None`: no question, also without `window.confirm_close` |
| `space_name(window, space) -> Option<String>` | The name of a space for people (`SpaceSnapshot::name` has the same text): the name that the user gave (`custom_name`); else the name of the git repository of the directory of the space; else the name of that directory (`~` for the home folder); else `Space N`. The directory of a space is that of the focused pane of its first tab in the order of the user (not the attention order): the directory that the shell reported (OSC 7), else the one that the pane started in. The repository is the nearest directory, of that directory and its 9 parents, that has `.git`; a git worktree (`.git` is a file) gives the name of its own directory. The search ends before the home folder: a home folder that is a repository (dotfiles) does not give its name to the directories in it. The search runs on a thread through `pytty_pty::path_kind` (ADR 0021), the core keeps each answer and asks again when a read finds it older than 30 seconds. Until the first answer the name is the answer of the nearest parent directory that has one (so a `cd` in a repository keeps the name), else that of the directory. An answer that changes a name of a window with two or more spaces changes `spaces_revision()`; nothing shows the name of the one space of a window. A directory on another machine gives its last path component, with no search. |
| `sidebar_shown(window) -> bool` | Whether the window shows its sidebar (the list of its spaces): while [navigation mode](#navigation-mode) is on in the window, else the override of the `toggle_sidebar` action when the user set one, else what `[sidebar] show` says (`auto`: two or more spaces; `always`: also one space). Always `false` in the hotkey window and while the frontend does not show spaces. The session file keeps the override (`sidebar` of a window). `new_space` clears an override that hides the sidebar, so the new space shows in the sidebar; an override that shows it stays. A change of `[sidebar] show` clears each window's override and sends `LayoutChanged`. The `toggle_sidebar` action sends `LayoutChanged`, and its `ActionInfo::checked` is this value without navigation mode. |
| `sidebar_width(window) -> u32`, `set_sidebar_width(window, width) -> bool` | The width of the sidebar of a window in logical pixels (macOS: points). A new window has `[sidebar] width` (default `SIDEBAR_WIDTH`, 200). The frontend calls `set_sidebar_width` when the user drags the edge of the sidebar; the core puts the width in the limits `SIDEBAR_WIDTH_MIN` (140: a row still shows its icon, its number and some letters of its name) and `SIDEBAR_WIDTH_MAX` (960: wide windows can show long titles while leaving room for panes), so read `sidebar_width` for the width to show. A frontend can show a narrower sidebar in a narrow window and keep the width of the core (Linux leaves the panes 240 px). `false` when the width did not change. Dragging back to `[sidebar] width` clears the per-window override; the session file keeps `sidebar_width` when it differs from `[sidebar] width`. A change of `[sidebar] width` clears each window's override and sends `LayoutChanged`. The C ABI has `pytty_app_sidebar_width` and `pytty_app_set_sidebar_width`. The Linux, macOS and Windows frontends use them (macOS also leaves the panes 240 pt, and Windows 240 DIP). |
| `sidebar_look() -> SidebarLook` | The colours and the font of the sidebar, so that it looks like a part of the terminal. The sidebar looks like a new pane with no profile of its own: the colours come from `Config::theme(appearance, None)`, so they follow the colour scheme of the appearance and the colours of `default_profile`. The font is `[font]`, not the font of `default_profile`, and the zoom of a window does not change it. The colours: `background`, `foreground`, `dim` (text of less importance: the colour of faint text in the terminal, the foreground mixed half into the background), `selected` (the background of a selected row: the selection colour of the scheme, else the foreground mixed 20 % into the background), `selected_foreground` (the text of a selected row: the selection text colour of the scheme, else the foreground), and one colour for each `AgentPaneState` (`state_color(state)`): `blocked` and `error` are palette colour 1 (red), `done` is palette colour 3 (yellow), `working` is the foreground, `idle` is palette colour 12 (bright blue) mixed half with the foreground (a blue-grey) and `unknown` is `dim`. Each state colour and `dim` have a contrast ratio of at least `STATE_CONTRAST` (3:1) with `background`: a colour with less moves toward the foreground until it has 3:1 (`Rgb::ensure_contrast_toward`). When the foreground itself has less than 3:1, the colour moves toward black or white (`Rgb::ensure_contrast`). A light scheme thus gives a dark `working` colour. `font_family` is `[font] family` (`None`: the monospace font of the platform) and `font_size` is `[font] size`. It sends no event: read it again at `ConfigReloaded` and after `set_appearance`. The C ABI has `pytty_app_sidebar_look(app)`, which returns a `PyTTYSidebarLook` with the colours as 0xRRGGBB and the font size, `pytty_app_sidebar_font_family(app)`, which returns the family as an owned string (NULL: the monospace font of the platform; free it with `pytty_string_free`), and `pytty_app_sidebar_font_files(app, callback, userdata)`, which yields resolved `[font] files` paths. The Linux, macOS and Windows frontends use it. |
| `sidebar_split(window) -> Option<u32>`, `set_sidebar_split(window, share) -> bool` | The place of the divider between the spaces list and the agents list of the sidebar of a window: the share of the spaces list in the height of the sidebar, in parts of 1000. `None` until the user drags the divider: then the frontend shows the share `SIDEBAR_SPLIT_DEFAULT` (300), so that the divider stays in its place when the number of spaces changes. The frontend calls `set_sidebar_split` when the user drags the divider; the core puts the share in the limits `SIDEBAR_SPLIT_MIN` (100) and `SIDEBAR_SPLIT_MAX` (900), so read `sidebar_split` for the place to show. `None` puts the divider back to its place with no drag. `false` when the share did not change. Each window has its own divider; a new window has none. It is state of the window, not a setting: the session file keeps it (`sidebar_split` of a window, only when it is set). It sends no event. The C ABI has `pytty_app_sidebar_split` and `pytty_app_set_sidebar_split`, with 0 for none. All frontends with a sidebar use them. |
| `spaces_revision() -> u64` | A number that changes each time the list of the spaces of a window can change: a layout change (a space opens, closes, moves, shows or gets a name, and each change of its tabs and panes), a new directory of a pane (the name of a space follows it, and a `cd` sends no layout event), and the answer of a repository search. While a list of spaces shows, read `spaces(window)` again when the number is different after `poll_events` and the handling of its events, as for `activity_revision()`. The read does not wait for the PTY. |
| `layout_rects(tab, area, gap, strip) -> LayoutRects` | Pane and divider rectangles for a tab inside `area` (any unit), `gap` between panes and `strip` units for sibling panes collapsed by zoom. Zoomed tabs keep the panes outside the zoom root as thin strips (`PaneRect::collapsed = Some(axis)`) with non-draggable dividers (`DividerRect::draggable = false`); a split zoom root keeps its own layout and draggable dividers. The window's pinned subtree and all its dividers are part of every tab, zoomed or not. |
| `pinned_panes(window)`, `set_pane_pinned(pane, Some(true/false) or None)` | Members of the pinned group in visual order, and pinning, unpinning or toggling a pane (the `pin_pane` action). See [Pinned pane](#pinned-pane). |
| `focused_pane(window)`, `window_of(pane)`, `pane_title(pane)` | Lookups. |
| `pane_place(pane) -> Option<String>` | The place of a pane for people, as the activity list writes it: `Tab 3`, then ` of <space>` when its window has two or more spaces (the number of the tab in its space), then ` in window 2` when two or more windows are open; `Pinned` for a pinned pane. `None` when the pane is gone. A question about a pane names it with this text, because the pane can be in a tab or a space that does not show. |
| `focus_pane(pane)` | Focus a pane (selects its tab and its space). Clicks do this automatically through `mouse`. |
| `select_tab(window, tab)` | Select a tab (e.g. its tab button was clicked). A tab of another space shows with its space. |
| `set_tab_dragging(window, dragging)` | Hold automatic ordering during a native tab drag. Report the drop before clearing the hold, including when the tab crosses windows. Clear it on cancellation too. |
| `move_tab_to(tab, Some(window) or None, index) -> Option<WindowId>` | Tab drag-reorder (same window), drag between windows, drag-out / "Move Tab to New Window" (`None` creates a window), "Merge All Windows" (move each tab). `index` is clamped; the moved tab keeps its panes, splits and title. It becomes active except for moves within an attention-ordered window, which preserve selection. Emits `LayoutChanged` for both windows, `WindowOpened` for a new window and `WindowClosed` when the source lost its last tab. Returns the destination, `None` for an unknown tab or window. |
| `set_tab_favorite(tab, bool)`, `is_tab_favorite(tab)` | The mark of a favorite, on all computers of the cluster and after a restart; also `favorite` of `TabSnapshot` and `AgentPaneRow`. The palette has the favorites first among its tabs |
| `set_tab_title(tab, Some(title))` | User-set tab title; `None` follows the focused pane again (its directory basename first, then its terminal title, e.g. `pytty: agy`). `tab_custom_title(tab)` reads the user-set title (`None` when automatic). |
| `set_pane_reported_title(pane, Some(title))` | Per-pane dynamic title reported via IPC (`set-pane-title`), delegating to `Session::set_reported_title`; overrides the VT OSC title in `pane_title`, automatic tab titles, and the agents list until cleared (`None`), superseded by an OSC title, prompt mark, reset, or program exit. |
| `move_pane(pane, target, dir) -> bool` | A pane dragged by its title bar and dropped on `target`: it moves to the `dir` side of `target`, sharing its space. `PaneRect::drop_side(x, y)` turns the pointer position into `dir` (the nearest side). Works across tabs and windows (`LayoutChanged` for both, `WindowClosed` for a window left empty); a tab left empty closes. A pinned pane moved this way is unpinned; `false` for the same pane, a pinned target and panes of a tmux client. |
| `merge_tab(tab, target, dir) -> bool`, `can_merge_tab(tab, target) -> bool` | A tab becomes a split of another tab: all its panes move to the `dir` side of the pane `target` and keep their splits, the tab of `target` shows, and `tab` closes (also a space or a window left empty). `false` for a pane of the same tab, a pinned target, tmux, another machine, and a tab that moves to another machine. A drop target reads `can_merge_tab` first. |
| `file_link(pane, cell) -> Option<FileLink>`, `run_file_link(pane, &link)`, `edit_file_link(pane, &link)` | The context menu of a file in a terminal, without the rules of `[[links.open]]`. `FileLink::run` is the command that runs the file: itself when the user can execute it, `bash` for another `.sh` or `.bash` file, else `None`. It runs in a split pane below that stays. The editor is `links.editor`, else `Event::OpenFile` for the default application. |
| `set_split_ratio(split, ratio)` | Divider drag. `DividerRect::ratio_at(x, y)` converts a pointer position. Clamped to 0.05..0.95. |
| `set_window_focused(window, focused)` | Forward native window focus (focus reports, hollow cursor). |
| `close_pane(pane)`, `close_window(window)` | Close and hang up; emptied tabs and windows close too (`WindowClosed`). These never ask; the `close_*` actions and `quit` do (below). |
| `undo_close() -> bool`, `can_undo_close() -> bool` | Reopen the most recently closed pane, tab, space or window from `close_pane`, `close_tab`, `close_space` or `close_window` while `[window] undo_close_seconds` (default 10 s, 0 disables) has not elapsed, keeping its live session, scrollback and split position. Expired entries are reaped in `poll_events` (woken by a background timer thread, ADR 0019). |
| `close_request(id) -> Option<&CloseRequest { action, pane, busy }>`, `close_prompt(id) -> Option<ClosePrompt { action, heading, body, confirm }>`, `confirm_close(id, proceed)` | With `window.confirm_close` (default on), `close_pane`, `close_tab`, `close_space`, `close_window`, `quit` and `quit_and_end_programs` on panes where programs still run (`busy_panes`) emit `Ui { window, ui: AppUi::ConfirmClose(id) }` instead of closing. `close_prompt(id)` formats the heading, grouped running program names, consequence, and confirm label (noting `Quit (Keep Programs)` when `[restore] processes` is active); answer once with `confirm_close(id, true)` to close (a confirmed `quit` emits `Quit`, which needs no more asking) or `false` to keep everything. Unanswered requests beyond 16 are forgotten. |
| `busy_panes(PaneScope::All / Window(id) / Space(id) / Tab(id)) -> Vec<PaneId>` | Panes where a program other than the shell runs ("2 programs are still running" before closing a window, a space, a tab or quitting). A pinned pane is in the scope of its window, not of a space or a tab. |
| `set_appearance(Appearance::Light/Dark)` | Report the system appearance (at start and on change); panes switch between `theme.dark` and `theme.light` live. |
| `set_config(key, value)`, `font_config(window)` | Edit one option in the file and apply it; the renderer font for a window. See [Config](#config). |
| `reload_config() -> bool` | Load the config file and the schemes it names again and apply them (`ConfigReloaded` or `ConfigFailed`). Call it after a change to a scheme file in use: the watcher sees only the config file. `false` without a file. |
| `open_window_with(size, &SpawnOptions)`, `perform_with(action, pane, &SpawnOptions)` | Like `open_window` / `perform`, but `new_window`, `new_tab` and `split:*` start their session with `SpawnOptions { cwd, command, profile }` (scripting). Without `profile`, see [The profile of a new pane](#the-profile-of-a-new-pane). Sessions get `PYTTY_PANE` (their pane id) and whatever `set_session_env` added (`PYTTY_SOCKET`). |
| `activate_pane(pane)`, `focused_window()` | Focus a pane and emit `ActivateWindow`; the window with keyboard focus. |
| `last_pane(current) -> Option<PaneId>`, `set_focus_history_paused(paused)` | The focus history of the app: each pane that gets the keyboard focus by any path (key, click, `focus_pane`, `activate_pane`, window activation) goes in, in all windows and the hotkey window. The pane that a window activation (`set_window_focused`) records is provisional: the next focus change in that window replaces it, unless a key press (`key`) or a click (`mouse`) went to it first. So a click that activates a window records only the clicked pane. It keeps 16 panes, each once, and drops a pane that closes or waits for Undo Close. `last_pane` is the most recent other pane, where `focus_last_pane` goes. While paused, focus changes do not go in; the end of the pause records the pane with the keyboard focus then. A mode that moves the focus through panes the user only passes ([navigation mode](#navigation-mode) with `navigation_follows`) pauses it. When such a mode ends in another window, it gives the focus back to its first pane in the old window before the end of the pause: the old window keeps the keyboard focus until the other window comes to the front. |
| `sidebar_navigation(window) -> Option<SidebarNavigation>`, `end_sidebar_navigation()` | [Navigation mode](#navigation-mode): the selection while the mode is on in the window; end the mode where the window is now (a click on a row of the sidebar). |
| `agents_list(window) -> Vec<AgentsListRow>`, `agent_panes(window) -> Vec<AgentPaneRow>`, `agents_sort(window) -> AgentsSort`, `agent_pane(pane) -> Option<AgentPane>`, `space_state(window, space) -> Option<AgentPaneState>`, `agent_panes_revision()` | The agents list. See [Agents list](#agents-list). |
| `pane_in_view(pane)`, `register_notification(pane) -> Option<NotificationId>`, `take_notifications()` | Desktop notifications of a pane (ADR 0002). In view: its window has the keyboard focus (`set_window_focused`), its tab is selected and it is the focused pane; post a desktop notification only for a pane that is not in view. Before a post, `register_notification` gives the id to post it with (`None`: the pane is gone, post nothing); each notification has its own id. The core emits `WithdrawNotifications(ids)` when the pane gets the keyboard focus or closes. When the app ends, remove the ids of `take_notifications()`. |
| `window_profile(window) -> Option<&str>` | The profile of the new tabs of the window: the one that it was opened with. `None`: `default_profile`, and for the hotkey window `hotkey.profile`. |
| `pane_profile(pane)`, `effective_profile(pane)`, `pane_font_config(pane)`, `pane_badge(pane)`, `set_pane_badge(pane, badge)` | Per-pane profile (automatic switching, see [scripting.md](scripting.md#automatic-profile-switching)), the profile whose settings apply (`pane_profile`, else `default_profile`), the renderer font with that profile's family and size, and the badge to draw (set by scripting or by the program with OSC 1337 SetBadgeFormat, else the profile's). Changes emit `PaneAppearanceChanged { pane }`. Frames carry the badge themselves (`Frame::badge`), with iTerm2's interpolations filled in: `\(session.hostname)`, `\(session.username)`, `\(session.path)`, `\(session.name)` (the title), `\(session.jobName)`, `\(session.columns)`, `\(session.rows)` and `\(user.<variable>)`; unknown ones are empty. |
| `composer_open(pane)`, `set_composer_open(pane, open)`, `composer_draft(pane)`, `set_composer_draft(pane, text)`, `send_composer(pane, text, submit)` | Per-pane docked composer state and draft storage. `Action::ToggleComposer` emits `WorkspaceEvent::ToggleComposer { pane }`. `send_composer` normalizes line endings, writes the text as a bracketed paste when supported (yielding 50 ms on the PTY writer thread before Enter when `submit` is true), clears the draft, and closes the composer for that pane. |
| `session(pane) -> &Session` | The terminal behind a pane: rendering, resize, direct input. |
| `session_handle(pane) -> Arc<Session>` | The same session as a shared handle for a render thread (below). |

### Snapshot format

```rust
struct WindowSnapshot { id: WindowId, active_tab: usize, font_size: f32, pinned: Vec<PaneId>, tabs: Vec<TabSnapshot> }
struct WindowSpaces { id: WindowId, active_space: usize, spaces: Vec<SpaceSnapshot> }
struct SpaceSnapshot { id: SpaceId, machine: Option<String>, number: usize, name: String, custom_name: Option<String>, icon: Option<Arc<ProjectIcon>>, active_tab: usize, tabs: Vec<TabSnapshot> }
struct TabSnapshot { id: TabId, title: String, focused: PaneId, zoomed: bool, zoomed_pane: Option<PaneId>, zoomed_split: Option<SplitId>, title_bars: bool, nodes: Vec<LayoutNode> }
struct LayoutNode { parent: Option<u32>, kind: LayoutNodeKind }
enum LayoutNodeKind {
    Pane(PaneId),
    Split { id: SplitId, axis: Axis, ratio: f32, first: u32, second: u32 },
}
```

`SpaceSnapshot::icon` is the favicon of the project of the space (`ProjectIcon::Svg`, the file,
or `ProjectIcon::Pixels`, at most 64 by 64), when all its tabs are in one git repository that has
one; a space of two projects or of another machine has none. A thread searches `favicon.svg`,
`.png` and `.ico`, `icon.svg` and `.png` and `apple-touch-icon.png` in the repository and in
the usual folders of web projects (`public`, `static`, `src/app`, `apps/*/public`...), 4 levels
deep at most; the nearest one wins. The core keeps the answer for 5 minutes, and another icon
changes `spaces_revision()`. The core decodes the pixels; an SVG file has the content that the
repository gives it. Only a frontend with `set_shows_spaces(true)` gets icons.

`nodes` is the split tree in pre-order: `nodes[0]` is the root, every split is followed by
its first subtree, then its second; `first`/`second`/`parent` are indices into `nodes`.
`Axis::Horizontal` puts the children side by side (vertical divider), `Axis::Vertical`
stacks them. `ratio` is the first child's share. The tab title is the user-set title or
the focused pane's terminal title.

A zoomed tab (`zoomed`) shows its zoom root, a node of the split tree that holds the
focused pane of the tab: a pane, or a split (Zoom Pane Group, `zoom_pane_group`). The zoom
root keeps its own layout, and every subtree outside it collapses to thin strips.
`zoomed_pane` is the focused pane of the tab while zoomed (not always `focused`, which can
be a pinned pane); it is the zoom root when `zoomed_split` is `None`. `zoomed_split` is the
split that is the zoom root. The C form (`PyTTYTabSnapshot`) has the same fields, with 0
for none.

The C ABI gives the machines as `pytty_app_set_shows_machines`, `pytty_app_machines(app, window,
callback, userdata)`, `pytty_app_select_machine(app, window, machine)` (NULL: this computer) and
the event `PYTTY_EVENT_KIND_MACHINE_UNREACHABLE` (`text` is the machine). It has no call yet that
moves a tab to another machine.

The C ABI (`crates/pytty-ffi/src/spaces.rs`) gives the spaces as `pytty_app_spaces(app,
window)` (a `PyTTYWindowSpaces`, free with `pytty_spaces_free`; each `PyTTYSpaceSnapshot`
has its tabs as `PyTTYTabSnapshot`s, `custom_name` is NULL for a name that follows the
directory), `pytty_app_spaces_revision`, `pytty_app_sidebar_shown`,
`pytty_app_space_state` (a `PyTTYProgramState`, `NONE` for no state),
`pytty_app_panes_of_space`, `pytty_app_pane_place` (owned), `pytty_app_space_pane` and
`pytty_app_activate_pane`. The calls of a row: `pytty_app_select_space`,
`pytty_app_rename_space` (NULL or empty: the directory again), `pytty_app_move_space_by`,
`pytty_app_move_space_to` and `pytty_app_move_tab_to_space`; `pytty_app_move_space_unavailable`
and `pytty_app_move_tab_to_space_unavailable` give the reason as owned text, NULL when the
call can run. `PYTTY_UI_RENAME_SPACE` (the space in `count`) asks for the rename field,
`PYTTY_CLOSE_ACTION_SPACE` is the close question of a space, and
`pytty_program_state_title` gives a state in words ("Needs you"). `icon_kind` of a
`PyTTYSpaceSnapshot` is the kind of `SpaceSnapshot::icon` (`PYTTY_PROJECT_ICON_KIND_NONE`, `_SVG` or
`_PIXELS`), with `icon_bytes`, `icon_len`, `icon_width` and `icon_height`: valid until
`pytty_spaces_free`.

`LayoutRects { panes: Vec<PaneRect { pane, rect, collapsed }>, dividers: Vec<DividerRect {
split, axis, rect, split_rect, draggable }> }`: `rect` of a divider is the gap (hit
testing, drawing), `split_rect` the whole split (for `ratio_at`), and `draggable` is
`false` for the dividers outside the zoom root of a zoomed tab (the dividers inside a split
zoom root stay draggable). `collapsed` is `Some(Axis::Vertical)` for a
collapsed horizontal bar, `Some(Axis::Horizontal)` for a collapsed vertical strip, or
`None` for a full-size pane (queried directly via `pane_collapsed(pane)`). Frontends
either lay out native split views from the snapshot's ratios (and collapsed layout while
zoomed) or position pane views from `layout_rects`; both agree.

### Pane title bars

`TabSnapshot::title_bars` says whether each pane of the tab shows a title bar
(`window.pane_title_bars`: `split`, the default, while the tab has more than one pane on
screen, including zoomed split tabs and tabs next to a pinned pane; `always`; `never`).
The frontend draws the bar natively above the terminal, inside the pane's rectangle: the
pane's title (`pane_title`), a pin button that performs `pin_pane` (lit for each member of
`WindowSnapshot::pinned`, hidden when the action is disabled), double-click to perform
`toggle_zoom`, and the whole bar as the handle to drag the pane by. While zoomed, the panes
outside the zoom root hide their terminals (keeping their PTY sizes unchanged) and show a thin
strip (a horizontal bar or a rotated vertical strip) that expands into zoom when clicked.
While dragging, the pane under the pointer highlights the half the pane would take
(`PaneRect::drop_side`); the drop calls `move_pane`. A change of the option emits
`LayoutChanged`.

### Views and shared spaces

By default each window has its own spaces. From the first `open_view` on, or with `[cluster]`, all windows
except the hotkey window show one set of spaces. Each keeps its own active space, tab, focus and zoom,
and gets `LayoutChanged` when the set changes. The ids of panes, tabs, spaces and splits are the same in all.

| Call | Does |
|---|---|
| `open_view() -> Result<WindowId>` | A view for a browser. All calls with a `WindowId` work with it. It is not in `windows()`, is not saved and has no `WindowOpened`. It starts a terminal only when there is no tab at all. |
| `close_view(view)`, `is_view(window) -> bool` | The browser went away. No program ends. When the last tab closes, a view gets `WindowClosed` like a window. |
| `use_view(view)` | The user types or clicks there: call it before the input. What is said of a pane, tab or space alone acts there now, and its terminals get its sizes. `set_window_focused(view, true)` does the same. |
| `current_view() -> Option<WindowId>` | The one that the user used last. `None` when the windows have spaces of their own. |
| `set_view_size(view, pane, size)` | The room for `pane` in `view`. The session gets it while `view` is the last used one that shows the pane, else when it becomes that. A native window can go on to call `Session::resize`. |
| `set_windows_unseen()` | For a frontend without a screen (`pytty-headless`): its window keeps the tabs but gives no terminal a size. |

### Several pyttys

With `[cluster]` the shared set is that of all pyttys of the user ([cluster.md](cluster.md)). It starts at the end
of `restore_on_launch`, or when the setting changes, and then needs only `poll_events`. Tabs come and go
with `LayoutChanged` and never take the focus.

| Call | Does |
|---|---|
| `cluster_members() -> Vec<ClusterMember { name, address, connected }>` | The others. |
| `cluster_problem() -> Option<String>` | Why it does not work here, for people. |
| `cluster::owner(&Config) -> io::Result<String>` | Whose devices can connect. It asks Tailscale, so not on the UI thread. |
| `cluster::Tailscale::admit_address(ip, owner)` | Whether the device with this address can use this computer. |

An app that is a device of the tailnet itself (iPhone) also has these. Without a window at launch it gets
`WindowOpened` when the first tabs come. After the user closed the last window, `open_window` shows the
shared tabs again.

| Call | Does |
|---|---|
| `set_cluster_setup(ClusterSetup { listen, gate, dial, dir })` | How it reaches the others; before the restore. `Gate` says who gets in. |
| `set_cluster_found(name, address, peers)` | What it finds out later. |
| `cluster_accept(stream, address)` | A connection that it accepted and checked. |

### Pinned pane

Show Pane in All Tabs (`pin_pane`) docks a pane at a window edge. Splitting a docked
pane in any direction adds the new pane to the same pinned subtree and focuses it.

- **Where it goes.** The edge is the side of its split the pane was on (the right pane of
  a side-by-side split docks right, the lower pane of a stacked split docks at the bottom),
  with the share of the tab it had, at most half the window. A pane alone in its tab docks
  at the bottom with 30%. Its tab closes when it was the only pane; when it was the only
  pane of the only tab, a new shell takes its place.
- **Snapshot and geometry.** The outer split of every tab joins the tab's tree to the
  pinned subtree. The outer divider and all internal splits have the same IDs and ratios
  in every tab. `WindowSnapshot::pinned` lists the pinned leaves in visual order and is
  empty without a dock. FFI ABI 11 exposes this list as `pinned_panes` and `pinned_count`.
  `layout_rects` includes the entire dock. Native containers can instead use `pinned_rects`
  for the outer divider and allocations, then `pinned_group_rects` and `tab_rects` inside
  them. All divider drags call `set_split_ratio`.
- **Focus and zoom.** Pinning, unpinning and swapping groups never move the focus: the pane
  that had it keeps it, whether it moved or not. The active tab reports the focused member. Directional and cyclic
  navigation traverse the combined tree. Selecting a different tab resumes its own focus,
  and tab titles follow their own panes. Zoom fills the tab allocation and leaves the
  entire dock visible. Zoom is disabled on pinned members.
- **Pinning and moving.** Toggling any member returns the whole group to the active tab at
  its docked edge, preserving its splits. Pinning an outside pane
  returns the old group to that pane's tab. Dragging a member onto a tab pane moves just
  that member. Every pinned member refuses drops. Tmux panes refuse pinning.
- **Closing.** Closing a member collapses its split. Closing the last member removes the
  dock. Closing a tab from a pinned pane closes the displayed tab. When the last tab closes
  or moves out, the whole pinned subtree becomes the window's tab. Closing the window
  closes every member. Window and global busy-pane queries include the group, tab queries
  exclude it.
- **Broadcast and restore.** A broadcast group of tabs (or of all the window's tabs) has
  the pinned members only when asked (`broadcast_pinned`, `broadcast_window`); explicit
  pane groups can select them individually. Session restore
  preserves the dock edge, share, internal layout and each member's session state.
  Previously saved single-pane docks still restore.

After the frontend sizes a pane view it calls `session.resize(GridSize { cols, rows,
cell_width, cell_height, padding_x, padding_y })` with its font metrics: the cells that fit
the pane. While the pane shows [timestamps](#timestamps), the terminal grid
(`session.size()`, `Frame::cols`) has `TIMESTAMP_COLUMNS` fewer columns; `session.pane_size()`
gives the size the frontend gave. New panes start with an estimate (the source pane's
`pane_size()`, halved for splits).

## Input

| Call | Does |
|---|---|
| `key(pane, &KeyEvent) -> bool` | Shortcut lookup first: a bound key performs its action (and its release is swallowed too), on key repeats only when the action repeats ([Held shortcuts](#held-shortcuts)); anything else is encoded for the terminal (kitty keyboard protocol, cursor/keypad modes, Option-as-Alt). A key press or repeat that sends bytes to the program scrolls to the bottom and clears the selection. A modifier key alone and a key release do not clear the selection. Also typed into the rest of the pane's [broadcast group](#broadcast-input). In [copy mode](#copy-mode) keys move its cursor instead. In [navigation mode](#navigation-mode) a key sequence that waits gets its second key first, then the mode gets its keys; another key goes to the shortcuts, and without a shortcut it does nothing. |
| `lookup_key(&KeyEvent) -> Option<Action>` | Just the lookup of a shortcut of one chord. A shortcut of a space action is not found while the frontend does not show spaces (`set_shows_spaces`), so `key` sends the key to the program and `key_is_bound` is false. The action stays in the list of `actions` (for a menu), but not in `shortcuts`. In the hotkey window, which has one space, `key` and `key_held` also do not use a shortcut of a space action, and the program gets the key. `lookup_key` and `key_is_bound` get no pane and do not know this: after `key_is_bound`, give the key to `key` and use what it returns. |
| `key_is_bound(&KeyEvent) -> bool` | Whether a key press goes to `key` before the input method: it has a shortcut, it starts a [key sequence](#key-sequences), a key sequence waits for it, it repeats the held second key of a sequence, [navigation mode](#navigation-mode) is on, or it is the held key that ended navigation mode. |
| `held_key() -> Option<KeyCode>`, `held_key_released(code)` | The key that the core holds until its release (the second key of a sequence, the key that ended navigation mode): its repeats go to no program. A frontend must keep its repeats from a text field that its action opened (Rename Space, the palette, the settings search), and call `held_key_released` when the release comes to such a field. Linux and macOS do this; on Windows only Rename Space drops the repeats, and a held key can type in the other fields. |
| `prefix_pending() -> bool` / `pending_sequence_label() -> Option<String>` / `end_key_sequence()` | A [key sequence](#key-sequences) waits for its second key; the label of its first key (`Ctrl+F`, `⌃F`) for the indicator; end the wait with no action (call it before text goes to a pane past `key`, such as an input method commit that goes to `Session::key`). |
| `text_without_key(pane) -> bool` | Call it before text with no key goes to `pane` past `key` (an input method commit): it ends the wait of a key sequence, and is `false` while [navigation mode](#navigation-mode) is on in the window of the pane. Then the text must not go to the program. |
| `key_held(pane, &KeyEvent) -> bool` | For a frontend whose menus run shortcuts (macOS), asked before the menu sees a key repeat: `true` when the key is bound to an action that acts once per press. The core did what holding means and the event must go nowhere else ([Held shortcuts](#held-shortcuts)). `key` checks this itself. |
| `mouse(pane, &MouseEvent) -> MouseOutcome` | Reported to the program when it enabled mouse reporting (Shift overrides), otherwise selection (left button, double/triple click, Alt for block) and wheel scrolling (arrow keys on the alternate screen with DECSET 1007). A press of the left, middle or right button that is reported to the program clears the selection. A press focuses the pane. A finished selection emits `CopyToClipboard` for the Linux primary selection and, with `clipboard.copy_on_select`, the clipboard. Returns `Reported`, `Selection`, `Scrolled` or `Ignored` (right/middle clicks: the frontend's context menu or primary paste). |
| `paste(pane, text) -> PasteOutcome` | Bracketed when the program asked, newlines as CR otherwise, unsafe control bytes stripped; without bracketed paste any control character except tab (and DEL) needs confirmation. With `clipboard.confirm_paste` (default on) text that could run commands returns `NeedsConfirmation`: ask, then `paste_unchecked`. Also pasted into the rest of the pane's broadcast group; then it asks when the text could run commands in any of them. |
| `selection_autoscrolling(pane) -> bool` / `selection_autoscroll_tick(pane) -> Result<bool>` | Selection autoscroll (iTerm2, Ghostty): after a `Selection` outcome, `selection_autoscrolling` says whether the drag left the pointer above or below the pane. The frontend then calls `selection_autoscroll_tick` every `SELECTION_AUTOSCROLL_INTERVAL` (20 ms) on its UI thread until it returns `false`: each tick scrolls the view toward the pointer (20 lines a second per row the pointer is outside, so farther out is faster) and extends the selection to the pointer's column on the edge row of the new view. Ticks are needed because a pointer standing still outside sends no events. They stop when the button is up, the pointer is back inside, the screen has no scrollback (the alternate screen) or the pane is gone; frontends also stop the timer at the release. |
| `scroll(pane, delta_lines: f64) -> MouseOutcome` | Precise (trackpad) scrolling; negative scrolls up into history. Fractions accumulate per pane until a whole line is reached. Routed like wheel notches: wheel reports at the last pointer position when the program enabled mouse reporting, arrow keys on the alternate screen with DECSET 1007, otherwise the viewport scrolls. Convert pixel deltas with the pane's cell height (a frontend can scale them for the platform: Linux multiplies touchpad pixels by 2.5, as GTK does, when the session does not report the wheel, `Session::wheel_reported`). A scroll ends a glide. |
| `scroll_to_row(pane, row)` | The user dragged the scrollbar: `row` of the scrollback (0 is the oldest) is the first row that shows. |
| `scroll_glide_start(pane, lines_per_second) -> bool` / `scroll_glide_tick(pane, dt) -> Result<bool>` / `scroll_glide_stop(pane)` | The glide after the fingers lift from a touchpad, for a toolkit that gives only the velocity (GTK `decelerate`; the Linux frontend). macOS and Windows do not call them: the system sends its glide as scroll events. `scroll_glide_start` takes the velocity in lines per second (negative: up) and returns `false` below 4 lines per second. When it returns `true`, the frontend calls `scroll_glide_tick` with the time since the last call on each frame of its UI thread until it returns `false`. The velocity decreases as v0 * e^(-4t) (GTK's `GtkScrolledWindow`), so the glide moves v0 / 4 lines in total, at most 500, and each step is routed as `scroll` (the viewport, wheel reports with mouse reporting, as the momentum events of macOS, or arrow keys on the alternate screen with DECSET 1007). The glide ends when it slows below 4 lines per second, at the top or the bottom of the scrollback (with no fraction left), when mouse reporting turns on or off, after a `dt` longer than 250 ms (a hidden pane gets no frames), and at a `scroll`, a button press, a key press that sends bytes, a paste or a viewport scroll action. `scroll_glide_stop` ends it when the fingers touch the touchpad again. A pane that is gone gives `false`. |
| `search_query(pane, &SearchQuery) -> SearchStatus`, `search(pane, text)` | The find bar: regex or literal search of screen and scrollback with every match highlighted, see [Search](#search). |

### Key events

```rust
struct KeyEvent {
    action: KeyAction,        // Press, Repeat, Release
    code: KeyCode,            // physical key, W3C KeyboardEvent.code names
    mods: Mods,               // SHIFT CTRL ALT SUPER CAPS_LOCK NUM_LOCK (+ *_RIGHT sides)
    consumed_mods: Mods,      // modifiers the layout used to produce `text`
    text: Option<String>,     // what the key types, before Ctrl/Alt; never control chars
    unshifted: Option<char>,  // what the key types with no modifiers (logical key)
    composing: bool,          // IME pre-edit in progress
}
```

Physical codes from native key codes: `KeyCode::from_macos(NSEvent.keyCode)`,
`KeyCode::from_windows_scancode(scan | 0xe000 for extended)`, `KeyCode::from_xkb(keycode)`
(GTK/Wayland), `KeyCode::from_evdev`. `KeyEvent::text(code, mods, "a")` and
`KeyEvent::press(code, mods)` build simple events. Shortcuts match `unshifted` first, then
the physical key, then the US-layout letter of the physical key, so `cmd+t` keeps working
with a Cyrillic layout. Caps Lock and Num Lock never affect matching.

### Key sequences

A shortcut of `[keybindings]` can be two chords, one after the other (ADR 0029):
`"ctrl+g t"`, or `"prefix+t"` with the chord of `[keys] prefix`. `KeySequence { first,
second }` has two `SequenceKey`s (`Prefix` or `Chord(KeyChord)`); `Shortcut` parses a key
of `[keybindings]` as a chord or a sequence. `KeyBindings::prefix()` is the prefix in
effect (`None`: off, and the sequences of the prefix are off too). The default prefix is
`ctrl+f` on each platform (`config::DEFAULT_PREFIX`), with the default key sequences of
`action::PREFIX_DEFAULTS` (ADR 0033).

`key` keeps the waiting sequence. The press of a chord that starts a sequence emits
`PrefixPending { window, pane, pending: true }`; the frontend shows an indicator in
`window` (also when the tabs do not show) with `pending_sequence_label()`, until
`PrefixPending { pending: false }` for the same window (the pane can be gone by then).
While a sequence waits:

- The presses and repeats of modifier keys alone do not end the wait and go nowhere. The
  release of a key that went down before the wait goes to the program.
- Esc, with any modifier, ends the wait and does nothing. `KeyBindings::apply` refuses a
  sequence with Escape as its second key (`KeySequence::ends_with_escape`).
- The second press runs the action of the sequence, or with no action ends the wait and
  does nothing. Its repeats run an action that repeats again (`Action::repeats`) and go
  nowhere for other actions and with no action, until the release or the press of another
  key (not of a modifier); the releases of the two keys go nowhere. When the action gives
  the keyboard to another pane (a new tab, a closed pane, a new window, or a window that
  the action brings to the front: `ActivateWindow` of last pane or next agent, the hotkey
  window), a new press of the same key is a repeat too: a frontend whose terminal views
  keep their own held keys (Linux) sends the first repeat to the new view as a press. `key_is_bound` is `true` for it. An action that keeps the focused pane
  (Find gives the keyboard to a text field, which can get the release) does not hold a new
  press: the next press of the key in the terminal is a key again.
- An event with only text (`KeyCode::Unidentified`) ends the wait and goes to the program.
- A key for another pane, a mouse press, a paste, `set_window_focused(window, false)`, a
  change of the focused pane, a config reload and `perform` (menus, the palette, scripts)
  end the wait.
- Held-prefix cycling for `first_agent`: when `prefix` (or its modifier, such as `Ctrl` in
  `ctrl+f`) stays down while the user presses `first_agent`'s second key (default `space`,
  also matching `prefix+ctrl+space` when that chord has no separate binding), `key` keeps
  the prefix indicator on screen (`prefix_pending() == true`, moving `PrefixPending` across
  windows) and lets each further press of that second key repeat `first_agent` until the
  prefix key or modifier is released, another key is pressed, or focus leaves the cycle.
  `first_agent` also repeats while its second key stays held (`Action::repeats`).

`send_prefix` types the key event of the last press of the prefix (before the first
press: an event made from the chord, US layout) in the pane and its broadcast group. It is
unavailable (`Unavailable::NoPrefix`) with no prefix. Its default shortcut is `prefix+f`.

### Mouse events

`MouseEvent { action: Press | Release | Motion, button: Option<MouseButton>, mods, x, y }`,
with `x`/`y` in surface pixels from the pane's top-left corner (padding included), the
same units as `GridSize` cell sizes. Wheel notches are presses of `WheelUp`/`WheelDown`
(each scrolls three lines) or `WheelLeft`/`WheelRight` (only reported to programs).
Drags keep reporting outside the pane (negative or past the surface): that is what starts
selection autoscroll.

## Actions

Every action has a stable id (the config-file spelling), an English title, its shortcuts
and a state:

```rust
ws.actions(target_pane) -> Vec<ActionInfo { action, id, title, shortcuts: Vec<KeyChord>, sequences: Vec<KeySequence>, enabled, unavailable, checked }>
ws.action_info(action, target_pane) -> ActionInfo
ws.perform_id("split:right", target_pane) -> Result<bool>   // or perform(Action, pane)
```

`perform` returns whether it did anything; results that need platform UI arrive as events.

Shortcut editors (`crate::shortcuts`) change `[keybindings]` through the workspace:

```rust
ws.shortcuts() -> Vec<ShortcutInfo { action, id, title, chords, defaults, sequences, default_sequences }>  // is_overridden()
ws.search_shortcuts(query) -> Vec<ShortcutInfo>   // the search of a Keyboard Shortcuts page
ws.set_shortcut(action, Some(chord))?   // replace the shown chord; None: remove it
ws.revert_shortcut(action)?             // the defaults again
ws.add_shortcut(action, chord)?         // one more chord; it is the one that menus show
ws.remove_shortcut(action, chord)?      // take one chord away, the others stay
ws.shortcut_owner(&chord) -> Option<Action>   // conflict check
ws.chord_use(&chord) -> Option<ChordUse>      // Action(a), Send(s), Prefix or SequenceStart
ws.send_bindings() -> Vec<SendBindingInfo>    // active global send bindings + unbound defaults
ws.set_send_binding(shortcut, binding)?       // bind a chord or sequence to SendBinding
ws.remove_send_binding(shortcut)?             // remove custom or write "unbind" for default
ws.revert_send_binding(shortcut)?             // restore default or remove custom
ws.reset_send_bindings()?                     // revert send_* entries and default send unbinds
ws.profile_send_bindings_info(profile) -> Vec<SendBindingInfo>
ws.set_profile_send_binding(profile, chord, Option<SendBinding>)?  // None writes "unbind"
ws.remove_profile_send_binding(profile, chord)?
ws.reset_profile_send_bindings(profile)?
ws.has_custom_shortcuts() -> bool
ws.has_profile_keybindings() -> bool
ws.reset_keybindings(include_profiles)?       // clear [keybindings], reset prefix, optionally profiles
ws.reset_profile(name)?                       // clear profile overrides, when rules and keybindings
ws.reset_all_settings()?                      // rewrite config.toml from TEMPLATE (keeps themes/)
ws.key_is_bound_in(pane, &event) -> bool      // pane-aware bound check for IME bypass
ws.add_sequence(action, sequence)?      // one more key sequence (a prefix chord is written as `prefix`)
ws.remove_sequence(action, sequence)?   // take one key sequence away
ws.sequence_owner(&sequence) -> Option<Action> // conflict check, in any spelling
KeyChord::from_key_event(&event) -> Option<KeyChord>   // record a key press
chord.blocks_typing() -> bool           // a key that programs need (a letter, plain Enter)
```

`search_shortcuts(query)` (`Config::search_shortcuts(platform, query)`) gives the actions of
`shortcuts()` that match `query`, ranked as `search_options` ranks the options (see
[Search of a settings window](#search-of-a-settings-window)): first the actions that have
each word in the title, then in the title or the id (`toggle_zoom` for "Zoom Pane",
`increase_font_size` for "Make Text Bigger"), then the actions whose title matches as in
the palette (fuzzy: "Focus Pane Left" for "font"). Equal matches
keep the order of `Action::all`. The order does not depend on the platform, so that the
Keyboard Shortcuts pages of all platforms can list the same actions in the same order. An
empty query gives every action. A page that leaves out an action (Linux has no Import
Settings) removes it from the result and keeps the order of the others.

The shown chord is the first of `chords` (`KeyBindings::chord_for`, what menus show).
`[keybindings]` applies in file order, and a chord from the config comes before the
defaults, a later entry before an earlier one. `set_shortcut` replaces only the shown
chord: it removes the entries for it, writes `"unbind"` when it is a default chord, and
writes `"<chord>" = "<action>"` at the end of the table (also for a default chord of the
action), so the new chord is shown. The other chords of the action stay; an action that
had the chord loses only that chord (a move). `add_shortcut` gives the action one more
chord: it removes the entries for the chord (so another action loses it) and writes
`"<chord>" = "<action>"` at the end of the table, so the new chord is the shown one and the
other chords of the action, defaults too, stay; nothing happens when the action has the chord.
`remove_shortcut` removes the entries for the chord and writes `"unbind"` when it is a default
chord; nothing happens when the action does not have the chord. `revert_shortcut` removes the entries whose
value is the action and the entries of its default chords, so all defaults come back. Entries are found in any spelling (`Control+T` is
`ctrl+t`). Both write like `set_config` (comments kept, applied at once,
`ConfigReloaded`); `ConfigFile::set_keybindings(&[KeybindingEdit])` does the same without
a workspace, and `shortcuts::set_shortcut_edits` / `add_shortcut_edits` / `remove_shortcut_edits` /
`revert_shortcut_edits` compute the edits. The C ABI (`crates/pytty-ffi/src/shortcuts.rs`):
`pytty_app_shortcuts` (a `PyTTYShortcutInfo` for each action: id, title, the chords in effect
and the defaults as text such as `ctrl+shift+t`, `overridden`), `pytty_app_search_shortcuts`
(the same for the results of `search_shortcuts`), `pytty_app_shortcut_owner`,
`pytty_app_add_shortcut`, `pytty_app_remove_shortcut` and `pytty_app_revert_shortcut`.
`ShortcutInfo::sequences` lists the key sequences in config spelling (`prefix+t`), a
sequence of the prefix also while the prefix is off; `ActionInfo::sequences` lists only the
sequences that work now. `add_sequence` writes `"<sequence>" = "<action>"` at the end of the
table (another action loses the sequence); `remove_sequence` removes its entries and writes
`"unbind"` for a default sequence; `revert_shortcut` also brings the default sequences back.
A shortcut editor checks a new chord with `chord_use`: a shortcut on the prefix turns the
prefix off, and a shortcut on the first key of a sequence turns the sequence off (the config
problem names it). The C ABI has `PyTTYShortcutInfo::sequences` and `default_sequences`,
`pytty_app_chord_use`, `pytty_app_sequence_owner`, `pytty_app_sequence_label`,
`pytty_app_add_sequence`, `pytty_app_remove_sequence` and `pytty_shortcut_blocks_typing`
(`KeyChord::blocks_typing`: a first key of a sequence that the terminal needs); for input `pytty_app_key_is_bound`
(now `key_is_bound`), `pytty_app_prefix_pending`, `pytty_app_pending_sequence_label`,
`pytty_app_end_key_sequence`, `pytty_app_held_key` and `pytty_app_held_key_released` (with
the key code of the platform) and the event `PYTTY_EVENT_KIND_PREFIX_PENDING`. `from_key_event` gives `None` for a modifier key alone, a release, a composing key
and keys the syntax cannot write (keypad); a letter of a non-Latin layout gives the US
letter of its key.
`KeyChord::label(platform)` renders a shortcut (`⇧⌘T` on macOS, `Ctrl+Shift+T` elsewhere);
`KeyChord::key_name()` and `KeyChord::mods` give the parts for native menu key equivalents
(the key is the character it types, or a W3C code name such as `ArrowLeft` or `F11`).
`enabled` and `checked` reflect the target pane's state (a selection for `copy`, an open
search for `find_next`, a split tab for pane navigation, the zoom toggle, the selected
tab for `select_tab:N`). When `enabled` is false, `unavailable: Option<Unavailable>` tells
why (`OnePane`, `OneTab`, `NoSelection`, `PinnedPane` for `toggle_zoom` on a pinned pane,
`TmuxPane` for `pin_pane` on a tmux pane, `TmuxTab` for `zoom_pane_group` in a tmux tab...); its `to_string()` is a short English reason,
for example "Needs two or more panes". The space actions give `NoSpaces` ("Not available
yet") while the frontend does not show spaces, and `HotkeyWindow` in the hotkey window,
which has one space. While the frontend does not show spaces, the command palette and the
lists of the shortcut editors (`shortcuts`, `search_shortcuts`) leave the space actions
out, so that a user cannot give a shortcut to an action that cannot run. `actions` and
`MENU_BAR` keep them, and `perform` returns `false`.

| Id | Title | What happens |
|---|---|---|
| `new_window` | New Window | `WindowOpened`, new session |
| `new_tab` | New Tab | `LayoutChanged`; the tab goes last; starts in the source pane's directory (OSC 7) |
| `new_tab_at_start` | New Tab at Start | Like `new_tab`, but the tab goes first (macOS `cmd+shift+t`; tmux: `new-window -b -t :^`) |
| `split:right` `split:down` `split:left` `split:up` | Split Right... | `LayoutChanged`; new pane gets focus |
| `close_pane` `close_tab` `close_window` | Close Pane... | `LayoutChanged` / `WindowClosed`; asks first (`Ui { ui: AppUi::ConfirmClose(id) }`) when programs would end |
| `close_pane_now` | Close Pane Without Asking | Like `close_pane`, but never asks, also when a program still runs. Default `prefix+x` |
| `undo_close` | Undo Close | Reopen the last closed pane, tab or window within `window.undo_close_seconds` (`LayoutChanged` / `WindowOpened` + `ActivateWindow`); works even with no open pane (`PaneId(0)`). `cmd+z` on macOS, `ctrl+shift+alt+z` elsewhere |
| `next_tab` `previous_tab` `move_tab:-1` `move_tab:1` `move_tab_to_first` `move_tab_to_last` | Next Tab... | `LayoutChanged` |
| `select_tab:1`...`select_tab:9`, `select_tab:0` (last) | Select Tab N | `LayoutChanged` |
| `new_space` | New Space | `LayoutChanged`: a new space after the other spaces of the window, on screen, with the tab that `new_tab` makes. A sidebar that the user hid with `toggle_sidebar` shows again. It starts in the directory of the source pane. From a pane of tmux it is a tab of pytty |
| `close_space` | Close Space | Closes all tabs of the space of the pane (`LayoutChanged`), and the window shows the next space. It asks first (`AppUi::ConfirmClose`, "Close Space?") when programs would end, and `undo_close` brings the space back with its name, its position and its tabs. The last space closes its window, as `close_window` does. tmux closes its own tabs, and their space stays until tmux did: a tmux client that has all its tabs in the space detaches (`detach-client`, as for `close_window`, and tmux keeps running), and a client that also has tabs in another space gets `kill-window` for each tab of the space, as for `close_tab` |
| `next_space` `previous_space` `select_space:1`...`select_space:9` | Next Space... | `LayoutChanged`: the window shows another space, with the focus in its active tab. Next and previous wrap around. The numbers count the spaces of the machine on screen |
| `next_machine` `previous_machine` | Next Machine, Previous Machine | `select_machine` for the next row of `machines`, wrapping around. Disabled with `NoMachines` when there is no other machine. `prefix+m` / `prefix+shift+m` |
| `move_space:-1` `move_space:1` | Move Space Up / Down | `LayoutChanged`: the space on screen moves in the order of the spaces. Not past an end of the list (`FirstSpace`, `LastSpace`) |
| `rename_space` | Rename Space | `Ui { .., ui: AppUi::RenameSpace(space) }`: the frontend shows a text field and answers with `rename_space` |
| `move_tab_to_space:1`...`move_tab_to_space:9` | Move Tab to Space N | `LayoutChanged`: the tab of the pane moves to the end of space N and is its active tab. The window shows the same space as before. A space left without tabs closes. Not for a tab of tmux (`TmuxTab`) |
| `toggle_agents_sort` | Sort Agents by Priority | The agents list of the window of the pane changes between the orders `priority` and `spaces` (`agents_sort(window)`), whatever `[sidebar] agents_sort` says; checked while the window sorts by `priority`. It sends no event: `agent_panes_revision` changes. A space action (`NoSpaces`, `HotkeyWindow`) |
| `navigate_sidebar` | Navigate Sidebar | Starts [navigation mode](#navigation-mode) in the window of the pane (`SidebarNavigation`), or ends it as Esc does when it is on there (`ActionInfo::checked`). It shows the sidebar while the mode is on. A space action: not in the hotkey window, and only where the frontend shows spaces. `prefix+w` |
| `focus_pane:left/right/up/down` `focus_next_pane` `focus_previous_pane` | Focus Pane Left... | `LayoutChanged` |
| `focus_last_pane` | Last Focused Pane | The pane that had the focus before (`last_pane`), in any tab or window: a second use comes back. A pane of another window gets the focus as with `activate_pane` (`LayoutChanged`, `ActivateWindow`). Disabled with `NoLastPane` when no other open pane had the focus. `prefix+prefix` |
| `first_agent` | First Agent by Priority | Cycle through the agent panes in `priority` order, also when the list shows the `spaces` order (and across all windows when `agents_scope = "space"`). While any pane needs attention (`Blocked`, `Error`, `Done`), the cycle visits only attention panes and stops once the last `Done` pane clears or when the sole attention pane is `Blocked` or `Error` and already has focus; a fresh cycle with zero attention panes cycles through all agent panes. A focused `Done` pane does not count as an attention pane at the start of a cycle, so the action leaves it. Any other user action resets the cycle to the top. A pane of another window gets the focus as with `activate_pane` (`LayoutChanged`, `ActivateWindow`). Disabled with `NoAgentPane` when no candidate other than the focused pane exists. If `first_agent` lands on a `Done` pane, it keeps its `Done` place in the `priority` order after the result is seen until its program starts new work or the focus leaves it (see `agent_panes`), while `Blocked`, `Error`, `Working`, `Idle` and `Unknown` rows keep their order without jumping to the top. Repeats while held (`Action::repeats`), and supports held-prefix cycling. `prefix+space` |
| `next_agent` `previous_agent` | Next Agent, Previous Agent | The next (previous) pane of the agents list of the window of the pane (`agent_panes`), round the end of the list; from a pane that is not in the list, the first (last) row. A pane of another window gets the focus as with `activate_pane` (`LayoutChanged`, `ActivateWindow`). Disabled with `NoAgentPane` when no other pane is in the list. `prefix+a` / `prefix+shift+a`; also `alt+shift+down` / `alt+shift+up` |
| `resize_pane:left/right/up/down` `equalize_panes` | Resize Pane Left... | `LayoutChanged`. A resize of a split outside the zoom root, and `equalize_panes`, end the zoom |
| `toggle_zoom` | Zoom Pane | `LayoutChanged`: the pane is the zoom root, or, when it is the zoom root already, the zoom ends. With a split zoom root, the first use zooms the pane alone. Checked only while the pane is the zoom root |
| `zoom_pane_group` | Zoom Pane Group | `LayoutChanged`: the zoom root changes to its parent split (from the pane when the tab is not zoomed, or when the zoom root does not hold the pane); at the root of the tab the zoom ends. Never checked. Disabled for a pinned pane (`PinnedPane`), in a tmux tab (`TmuxTab`) and in a tab with one pane (`OnePane`). `cmd+shift+alt+enter` / `ctrl+shift+alt+enter` |
| `pin_pane` | Show Pane in All Tabs | `LayoutChanged`; toggles (checked on each pinned member), see [Pinned pane](#pinned-pane); `cmd+alt+p` / `ctrl+shift+alt+p` |
| `copy` | Copy | `CopyToClipboard` (disabled without a selection) |
| `copy_last_command` | Copy Last Command and Output | `CopyToClipboard` of the last command's prompt, command line and output (OSC 133; disabled until a command has run); `cmd+shift+l` on macOS, `ctrl+shift+l` elsewhere |
| `paste` `paste_selection` | Paste... | `PasteRequested`; reply with `paste(pane, text)` |
| `insert_path` | Insert Path | `Ui { .., ui: AppUi::InsertPath(pane) }`: the list at the cursor (see [Insert Path](#insert-path)), also when it says why there is none; `cmd+ctrl+i` / `ctrl+shift+alt+i` |
| `paste_escaped` | Paste Escaped | `PasteEscapedRequested`; reply with `paste_escaped(pane, text)`: the clipboard as one argument, quoted for the shell (see [Quoting of dropped paths](#quoting-of-dropped-paths)); `cmd+ctrl+v` / `ctrl+shift+alt+v` |
| `select_all` | Select All | in the core |
| `copy_mode` | Copy Mode | toggles [copy mode](#copy-mode); `cmd+shift+c` / `ctrl+shift+space` |
| `find` | Find | `ShowFind`; the find bar calls `search_query` |
| `find_next` `find_previous` | Find Next... | `SearchUpdated` (next walks into older output) |
| `open_link` | Open Link | opens the underlined link or a selection that is one (disabled otherwise): the core starts the program of a rule or the editor, else `Pane { event: OpenUrl / OpenFile / ShowInFileManager }` |
| `scroll_line_up/down` `scroll_page_up/down` `scroll_to_top/bottom` | Scroll... | in the core |
| `scroll_to_prompt:-1` `scroll_to_prompt:1` | Previous/Next Prompt | needs shell integration (OSC 133); in an agent pane: your messages |
| `select_last_output` | Select Output of Last Command | needs shell integration (OSC 133); `cmd+shift+o` on macOS, `ctrl+shift+o` elsewhere |
| `broadcast_toggle` | Broadcast Input | the panes of the tab on screen type together, or what the pane is part of stops; held down, its shortcut asks for the chooser (`AppUi::BroadcastChooser`); `LayoutChanged`; see [Broadcast input](#broadcast-input); `cmd+shift+i` on macOS, `ctrl+shift+i` elsewhere |
| `broadcast_all` `broadcast_window` `broadcast_tab` `broadcast_other_tabs` `broadcast_pinned` `broadcast_pane` `broadcast_source` | Broadcast Input to All Panes in All Windows... | toggles, `LayoutChanged`; see [Broadcast input](#broadcast-input); no default shortcuts |
| `broadcast_off` | Stop Broadcasting Input | `LayoutChanged` (disabled while the window does not broadcast) |
| `clear_scrollback` | Clear Scrollback | at a prompt also clears the screen and has the shell redraw it |
| `reset_terminal` | Reset Terminal | RIS |
| `send_prefix` | Send Prefix Key | types the prefix key in the program and its broadcast group (see [Key sequences](#key-sequences)); nothing while the pane is in copy mode; `prefix+f` |
| `increase_font_size` `decrease_font_size` `reset_font_size` | Make Text Bigger, Make Text Smaller, Make Text Normal Size | `PaneAppearanceChanged { pane }` (per pane, 6..72) |
| `toggle_timestamps` | Show Timestamps | per pane, see [Timestamps](#timestamps); `cmd+shift+e` on macOS, `ctrl+shift+e` elsewhere |
| `toggle_fullscreen` | Toggle Full Screen | `ToggleFullscreen(window)` |
| `open_config` | Open Configuration | writes the template if missing, then `OpenConfig(path)`, or with `links.editor` set the core starts the editor; `cmd+alt+,` / `ctrl+alt+,` |
| `preferences` | Settings | `Ui { window, ui: AppUi::Preferences }`: the native settings window; `cmd+,` / `ctrl+,` |
| `import_settings` | Import Settings from Another Terminal... | `Ui { .., ui: AppUi::ImportSettings }`: the frontend's importer (iTerm2 on macOS, Windows Terminal on Windows); enabled only when `import::iterm2::Sources::detect()` / `import::windows_terminal::Sources::detect()` finds something, never on Linux |
| `show_shortcuts` | Keyboard Shortcuts | `Ui { .., ui: AppUi::Shortcuts }`: list `actions(pane)` (Linux: the editable Keyboard Shortcuts page of the preferences); `cmd+/` / `ctrl+shift+/` |
| `show_shortcuts_overlay` | Shortcuts Overlay | `Ui { .., ui: AppUi::ShortcutsOverlay }`: centred multi-column reference over `shortcuts_overlay()`, filtered with `filter_shortcuts_overlay` and laid out with `overlay_column_count` and `layout_overlay_columns`; `prefix+?` |
| `command_palette` | Command Palette | `Ui { .., ui: AppUi::CommandPalette }`: list `palette_items(query)`, run with `run_palette_item` (see [Command palette](#command-palette)); `cmd+shift+p` / `ctrl+shift+p` |
| `find_globally` | Find in All Panes | `Ui { .., ui: AppUi::FindGlobally }`: a find field over `search_all`; `cmd+shift+f` / `ctrl+shift+alt+f` |
| `show_activity` | Activity | `Ui { .., ui: AppUi::Activity }`: the palette popup over `activity_items(query)` (see [Activity list](#activity-list)); no default shortcut |
| `toggle_hotkey_window` | Hotkey Window | `Ui { .., ui: AppUi::ToggleHotkeyWindow }`: show or hide it (for menus; the global shortcut itself is registered natively from `[hotkey]`) |
| `reload_config` | Reload Configuration | `ConfigReloaded` or `ConfigFailed` |
| `quit` | Quit | `Quit` (the frontend exits); asks first (`AppUi::ConfirmClose`) when programs still run anywhere |
| `relaunch_to_update` | Relaunch to Update | `Quit`, and `restarting()` is true: after the normal shutdown the frontend starts the installed build (see [Relaunch to Update](#relaunch-to-update)). Asks first only about the programs that the relaunch ends. Unavailable, and not in the palette, while no newer build is installed (`update_waits()`) |

Default shortcuts are Cmd-based on macOS (iTerm2 style: `cmd+t`, `cmd+d`, `cmd+shift+d`,
`cmd+left/right` for tabs, `cmd+alt+arrows`, `cmd+shift+up/down` for prompts, `cmd+1..9`)
and Ctrl+Shift-based on Windows and Linux (`ctrl+shift+t`, `ctrl+alt+arrows`, `alt+1..9`,
`f3`, `f11`), so most plain Ctrl keys reach the shell. The exceptions (ADR 0033) are the
default prefix `ctrl+f`, `alt+shift+up/down` for the agent panes, and `ctrl+1..9` and
`alt+up/down` for the spaces, on each platform. Linux uses
`super+d`/`super+shift+d` to split (Cmd+D on an Apple keyboard), `super+alt+left/right` for
tabs and `ctrl+super+arrows` to resize panes; menus show these first. Windows uses
`ctrl+shift+d` and `ctrl+shift+alt+d` to split, because the shell owns Win+D and
Ctrl+Win+arrows (virtual desktops). Each platform has the direct shortcuts of the
spaces: `ctrl+shift+s` (`new_space`), `alt+down` / `alt+up` (`next_space` /
`previous_space`), `ctrl+1..9` (`select_space:N`) and `ctrl+shift+b` (`toggle_sidebar`).
They are in `SPACE_DEFAULTS`, and they
take their keys from the programs only where the frontend shows spaces (`lookup_key`), and
not in the hotkey window (`key`). `increase_font_size` has `cmd+plus` / `ctrl+plus` first
(the `+` key, which needs no Shift on Nordic and German layouts), then `=` and `shift+=` for
US layouts. The full tables are `MAC_DEFAULTS`, `PC_DEFAULTS`, `LINUX_DEFAULTS`,
`WINDOWS_DEFAULTS` and `SPACE_DEFAULTS` (macOS uses `MAC_DEFAULTS`, then `SPACE_DEFAULTS`;
Windows uses `WINDOWS_DEFAULTS`, `SPACE_DEFAULTS`, then `PC_DEFAULTS`; Linux uses `LINUX_DEFAULTS`,
`SPACE_DEFAULTS`, then `PC_DEFAULTS`) in `crates/pytty-core/src/action.rs`, and
`PREFIX_DEFAULTS` for the key sequences of the prefix (the same on each platform);
`[keybindings]` in the config overrides them.

## Events

`poll_events() -> Vec<WorkspaceEvent>`:

| Event | Frontend does |
|---|---|
| `WindowOpened(id)` / `WindowClosed(id)` | Create / close the native window (quit after the last one where that is the platform norm). |
| `LayoutChanged(id)` | Re-read `snapshot(id)`, create views for new panes, drop views of closed ones, move focus. |
| `Pane { pane, event }` | Session events: `OpenUrl(url)` and `OpenFile { path, line, column, directory }` (open them with the default application of the system), `ShowInFileManager { path, directory }` (see [Links](#links-and-smart-selection)), `ProgramFailed { program, error }` (a program for this pane did not start: tell the user), `CommandFinished { exit_code, duration, command_line }`, `StatusChanged(PaneStatus)` (see [Shell integration](#shell-integration-and-program-status)), `TitleChanged`, `CwdChanged(Cwd { path, host })`, `Bell`, `Notification { title, body }` (OSC 9/777), `Progress` (OSC 9;4), `ClipboardWrite { target, text }` (OSC 52 write), `ClipboardReadRequest { target, confirm }` (OSC 52 read, see the Sessions table), `BadgeFormat(format)` (OSC 1337 SetBadgeFormat, decoded; empty removes the badge), `RemoteHostChanged(Option<RemoteHost { user, host }>)` (the machine the shell runs on changed), `Semantic(SemanticMark)` (OSC 133 A/B/C/D), `ITerm2 { key, value }` (OSC 1337 pass-through), `Download { name, data }` (a file the program sent with OSC 1337 File `inline=0`; ask before saving; none with `[images] downloads = "deny"`), `ChildExited(ExitStatus)`. |
| `CopyToClipboard { text, target }` | Write the clipboard (`Standard`) or primary selection (`Primary`). |
| `PasteRequested { pane, target }` | Read that clipboard, call `paste(pane, text)`. |
| `FilesReady { pane, text, confirm }`, `FilesFailed { pane, error }` | The answer to `send_files` (see [Quoting of dropped paths](#quoting-of-dropped-paths)). |
| `PasteEscapedRequested { pane }` | Read the clipboard (`Standard`), call `paste_escaped(pane, text)` (see [Quoting of dropped paths](#quoting-of-dropped-paths)). |
| `ShowFind { pane }`, `SearchUpdated { pane, status }` | Show / update the find bar (`status.total_matches`, `status.selected`, `status.complete`); for Find Globally re-read `search_results()`. |
| `ActivateWindow(window)` | Bring the window to the front and focus it (`reveal_match` jumped there). |
| `Ui { window, ui: AppUi }` | Show platform UI an action asked for (settings, shortcuts, command palette, global find, the [activity list](#activity-list); toggle the hotkey window; `ConfirmClose(id)`: ask before closing, see `confirm_close`; `BroadcastChooser(pane)`: a menu of `broadcast_choices(pane)` at the pane, see [Broadcast input](#broadcast-input); `InsertPath(pane)`: the list at the cursor of the pane, see [Insert Path](#insert-path); `RenameSpace(space)`: a text field for the name of the space, answered with `rename_space`) for that window. `AppUi` is `#[non_exhaustive]`: keep a fallback arm. |
| `FontSizeChanged { window, points }` | Re-rasterize, recompute grids, `resize` the panes. |
| `ToggleFullscreen(window)`, `OpenConfig(path)`, `Quit` | Platform actions. |
| `ConfigReloaded { warnings }`, `ConfigFailed(diagnostic)` | Re-read `ws.config()` (font, padding, window options); show problems in a non-modal banner (`ConfigDiagnostic` has line and column); the old config stays on failure. `ConfigReloaded` also comes without a reload when the warnings change (a command that cannot start, see [Problems](#problems)). |
| `PaneAppearanceChanged { pane }` | A pane's font zoom, profile or badge changed: re-read `pane_font_config(pane)` (re-rasterize if it differs) and `pane_badge(pane)`. Colours update by themselves. |
| `InsertPathReady { pane }` | The folder that the Insert Path list of the pane asked for is read: call `insert_path_items` again (see [Insert Path](#insert-path)). |
| `UpdateInstalled` | A newer build of pytty is installed, or the notice changed: show or hide the row of `update_notice()` in each terminal window, the hotkey window too, and update the menu item of `update_waits()` (see [Relaunch to Update](#relaunch-to-update)). |
| `PrefixPending { window, pane, pending }` | Show (`pending`) or hide the indicator of a waiting [key sequence](#key-sequences) in `window`, with `pending_sequence_label()`. |
| `SidebarNavigation(window)` | [Navigation mode](#navigation-mode) of the window started, ended or moved its selection: draw the selection of `sidebar_navigation(window)` again, and show or hide the sidebar as `sidebar_shown(window)` says. |
| `WithdrawNotifications(ids)` | Remove these desktop notifications (`register_notification`) from the desktop: their pane came into view or closed. An id that the user cleared already must be harmless. |

With `close_on_exit` (default on) a pane whose program exits is closed right after its
`ChildExited` event, unless the program ended at once: less than 3 s after its start
(`Session::lifetime`) and before any input went to it (`Session::had_input`: typing, a
paste, a mouse report, `Session::write`). Such a pane stays, with the output and a bold notice line
(`workspace/ended.rs`). A command of the config gives its place to the login shell: a new
pane in the same place of the tab (`Tab::replace_pane`, a `LayoutChanged`), below the
contents of the old one, and a config warning names the command (see [Problems](#problems)).
The login shell, and with `close_on_exit = false` any program, stays ended: `key` takes
Ctrl+D (close the pane) for it. No key starts the program again.
The program of a link (below, [Links](#links-and-smart-selection)) in a window or a tab stays ended
too, but only when it ended at once with an error. A command given through
`SpawnOptions::command` closes as before. Thus the pane id of a
pane can change after its `ChildExited`: frontends drop the views of panes that leave the
layout and make views for new ones, as for tmux.

Inactive-pane dimming is drawn by the frontend, not baked into frames: over every pane that
is not its tab's focused pane, a veil of the pane's background colour at opacity
`config.window.dim_inactive_panes` (0 is off). Re-check it on `LayoutChanged` and
`ConfigReloaded`.

## Shell integration

Prompt marks, jump to prompt, select output, command notifications, `CommandFinished` and
profile rules need the shell to report its prompts, commands and directory. pytty makes
zsh, bash 4.4+, fish, nushell and PowerShell do that by themselves: nothing to install, the
user's dotfiles untouched (`crates/pytty-core/src/shell_integration.rs`, scripts under
`shell_integration/`). The workspace calls `config.prepare_shell_integration(&mut
session_config)` right before each session starts; with `[shell_integration] enabled`
(default) it rewrites the command and environment of interactive shells only:

| Shell | How it is loaded |
|---|---|
| zsh | `ZDOTDIR` points at pytty's `.zshenv`, which restores `ZDOTDIR`, sources the user's `.zshenv` and loads the hooks; zsh then reads the user's `.zprofile`, `.zshrc`, `.zlogin` |
| bash 4.4+ | `bash --posix` with `ENV` set: the script leaves POSIX mode and runs the startup files bash would have (`/etc/profile` and `~/.bash_profile`/`~/.bash_login`/`~/.profile` for login shells, else `~/.bashrc`). macOS's `/bin/bash` 3.2 is left alone |
| fish | `vendor_conf.d` script through `XDG_DATA_DIRS` (restored at once); fish 4 emits OSC 133 itself, so only the directory and host are added |
| nushell | `nu --execute 'source ...'` after the user's config; turns on nushell's own OSC 133/7/2 and adds the host |
| PowerShell | `-NoExit -Command ". '...'"` after the profile; wraps `prompt` and `PSConsoleHostReadLine` |

A session on another machine (`tyttyy` with a host) has none of these files, and only that
machine knows its login shell. There `/bin/sh` runs `shell_integration/remote.sh`
(`shell_integration::prepare_remote`): the scripts come in the environment, are written once to
`~/.local/state/pytty/shell-integration/<hash>`, and zsh or bash 4.4+ starts with them. Another
shell, or a state directory that cannot be written, gives the shell without the integration.
A machine with Windows has no `/bin/sh`: it answers that the program does not start, and pytty
starts the shell of that machine without the integration.

The scripts emit `OSC 133;A` before and `133;B` after the prompt (zero-width, added after
themes such as powerlevel10k and starship build theirs), `133;P;k=r` before a right prompt
(zsh `RPROMPT`, nushell `PROMPT_COMMAND_RIGHT`, fish before 4; fish 4 strips it), so command
lines stop before it, `133;C` when a command starts (zsh adds `cmdline_url=<command line>`,
as fish 4 does, so a prompt redrawn on Enter, such as powerlevel10k's transient prompt, does
not hide the command line),
`133;D;<exit>` when it ends (only after a `C`, so an empty Enter reports nothing), OSC 7
`file://host/path`, OSC 1337 `CurrentDir` and `RemoteHost=user@host` at every prompt, and
OSC 2 titles (the directory at the prompt, the command while it runs, in zsh the command of
the resumed job for `fg` and `%1`), each per
`[shell_integration] features` (`marks`, `cwd`, `host`, `title`). They are compiled in and
written once per process to `<state dir>/shell-integration/<content hash>/` (private to the
user). Programs and shells given a script or `-c` (and so `tmux -CC`) are never touched.

## Importing from iTerm2

```rust
use pytty_core::import::iterm2;
let sources = iterm2::Sources::detect();          // iTerm2's plist and dynamic profiles, if present
if !sources.is_empty() { /* offer "Import from iTerm2" (e.g. on first launch) */ }
let plan = iterm2::plan(&sources, ws.config_path().unwrap())?;   // reads only; writes nothing
plan.diff();            // unified diff of config.toml + scheme files to be written
plan.skipped_table();   // what was not imported and why
plan.skipped;           // the same as data: Vec<Skipped { profile, setting, reason }>
plan.apply()?;          // writes themes/*.toml and config.toml; the watcher reloads it
```

`plan` maps every iTerm2 profile to `[profiles.<name>]` (font, cursor, Option as Alt, closing
on exit, command, directory, badge, switching rules), triggers, the default profile's smart
selection rules, key bindings and the hotkey window; see config.md "Importing from iTerm2".
Existing pytty profiles with the same name are left alone, and the result is validated before
anything is written. The CLI is `pytty import iterm2 [--dry-run]`.

An import does not change the general settings, which are the built-in profile. `Editor` in
`import.rs` has this rule for every importer: `set` writes only `default_profile` and
`hotkey.*`, and `leave` lists a setting that pytty has only for all profiles, with the value and
the page to set it on (nothing when the value is the same). `set_default_profile` keeps the
`default_profile` of the file. `name_beside_built_in` gives an imported profile with a name of
the built-in one the name of its terminal ("iTerm2 Default"). `add_profile` leaves out a field
with a value that pytty does not take.

Windows Terminal has the same shape, for the Windows frontend's first-launch offer:

```rust
use pytty_core::import::windows_terminal;
let sources = windows_terminal::Sources::detect(); // settings.json of the install used last
if !sources.is_empty() { /* offer "Import from Windows Terminal" */ }
let plan = windows_terminal::plan(&sources, ws.config_path().unwrap())?;
plan.keybindings;       // also: profiles, diff(), skipped_table(), skipped, apply()
```

It maps each visible profile, with `profiles.defaults` filled in, to `[profiles.<name>]`, key
bindings to `[keybindings]` and the quake window to `[hotkey]`; see config.md "Importing from Windows Terminal". `ImportPlan`, `Skipped` and
`ImportError` are shared (`pytty_core::import`). The CLI is `pytty import windows-terminal
[--settings FILE] [--dry-run]`.

## Triggers

`[[triggers]]` (config.md) run per session: `config.triggers_for(profile)` (`None`:
`default_profile`, else the built-in profile) goes into
`SessionConfig::triggers`, and `Session::set_triggers` replaces them on reload or when a
pane's profile changes (the workspace does both). A worker thread starts with the first
trigger.

- The reader thread copies each piece of output into a bounded buffer (32 MiB) under the
  terminal lock it already holds; it never waits for triggers. A worker turns the bytes back
  into lines itself (`triggers/stream.rs`: escape sequences dropped, CR, LF and backspace
  applied, the alternate screen left out) and matches every line with one `RegexSet` over
  all triggers, then runs only the matching triggers' regexes for captures. While output
  flows it takes the buffer every 4 ms instead of being woken per read.
- Notifications, `send_text` and user variables act from the stream. Highlights and marks
  are placed at most every 20 ms while output flows, or as soon as 1000 are waiting: the
  worker counts the screen rows the lines take, so it knows how far above the cursor a
  match is (`Vt::trigger_cursor_row`), looks for it on that row, then 16 rows around it,
  then (a program moved the cursor) in the last 500 rows (`Vt::trigger_screen_lines`). Highlights are tracked engine references
  (`Vt::add_trigger_highlight`), so they follow scrolling into the scrollback.
- `session.trigger_stats()` has `lines`, `fired`, `lost_bytes` (output the worker fell more
  than the buffer behind on) and `unplaced` (highlights and marks not found on the screen).
  `cat` of 100 MB with 20 triggers matches all 734,046 lines, places all 4,404 highlights
  and takes 1-2 % longer than without (`cargo run --release -p pytty-core --example
  trigger_throughput`; performance.md).
- Instant triggers also match the unfinished line once output pauses for 30 ms, and fire
  once per line.
- Actions: `highlight` adds a `TriggerHighlight` overlay (and recolours the text with
  `text_color`), `mark` a prompt-style gutter mark, `notify` an `Event::Notification` with an
  empty title, `send_text` writes to the program, `set_user_var` sets `session.user_var`.
  `$0`, `$1`... and `${name}` expand to the match and its groups. `TriggerHighlight`
  overlays do not show while the alternate screen is active.
- Triggers see output from when they are set: not what a pane showed before a reload, nor
  restored contents.

## Command palette

```rust
ws.palette_items(query) -> Vec<PaletteItem { id, title, subtitle, shortcut_label, kind, matched, enabled }>
ws.run_palette_item(&item.id) -> Result<bool, PaletteError>
```

One flat list of every action (with its shortcut label), open tab, profile and colour scheme
(makes it `theme.dark` or `theme.light`, per the scheme's background), so frontends only draw
a native list. Each profile of `Config::profile_names()` has two rows with the words of the
menus: "New Tab with Profile: work" and "New Window with Profile: work". `subtitle` is a human category: `Pane`,
`Tab`, `Window`, `View`, `Edit`, `Find`, `Terminal`, `Configuration`, `Application` for
actions; `Profile`; `Colour scheme, dark/light (current)`; the tab's position and directory.
A tab has one more row (id `pane:<id>`) for each pane of its splits that has no focus in it,
with the title of that pane (`pane_tab_title`).
The tab rows are the tabs of all spaces of all windows, also the tabs that a window does not
show; `run_palette_item` shows the space of the tab. The position is `Tab 3`, then the name
of the space when the window has two or more spaces (`Tab 3 of pytty`, with the number of
the tab in its space), then ` in window 2` when two or more windows are open.
The palette leaves out the space actions while the frontend does not show spaces
(`set_shows_spaces`). It also lists the actions that cannot run now, so that users see
that they exist:
`enabled` is false, the subtitle adds the reason (`Pane · Needs two or more panes`, from
`ActionInfo::unavailable`), and `run_palette_item` does nothing for them (`Ok(false)`).
Frontends draw these rows dimmed, let the selection move onto them, and keep the palette
open when one is chosen. Tabs, profiles and colour schemes are always enabled.
An empty query lists enabled actions, tabs, profiles and colour schemes in that order, then
the disabled actions; otherwise titles are ranked by the frizbee fuzzy matcher (fzf-like
scoring; space-separated words must all match; `'exact`, `^prefix`, `suffix$`, `!not`).
Below them come the tabs that have each word, as it is, in the title or in the names of their
machine and space or in their directory: `main pytty` finds the tabs of `pytty` on `main`.
Typo-tolerant matches (one typo per four query characters) are added, below the others,
only when fewer than three enabled items match exactly; disabled matches do not count, so
the enabled results are the same as without them. In every result, the enabled items come
first (in rank order) and the disabled ones after them (in rank order). `matched` holds the
character indices of `title` to embolden; for a non-empty query it is empty only for a tab that
its machine, space or directory found. Actions
run on the focused pane of the focused window; ids are `action:<id>`, `tab:<id>`,
`profile:<name>` (a tab), `profile-window:<name>` (a window), `scheme:<name>`, and `pane:<id>` for the rows of the
[activity list](#activity-list). Re-query on every keystroke; it takes microseconds.

For other lists (the Windows shortcut list) `palette::filter_titles(&titles, query)` gives the
indices of the matching titles, best first, by the same ranking (all indices for an empty
query). The search of a settings window uses `search_options` and `search_shortcuts`, which
also search other texts ([Search of a settings window](#search-of-a-settings-window)).

The two items of a profile and the menus "New Tab with Profile" and "New Window with Profile"
call the same `ws.open_with_profile(action, target, name)`: `Action::NewTab` opens a tab
after the pane `target`, `Action::NewWindow` a window, both with
`SpawnOptions { profile: Some(name), .. }`; without `target` a window. It gives `Ok(false)`
and opens nothing for a profile that the config does not have (a menu from before a
rename or a delete) and for other actions. `name` can be the built-in profile
([Profiles](#profiles)). A menu lists `ws.config().profiles` again on
each `ConfigReloaded`. The C ABI call is `pytty_app_open_with_profile(app, "new_tab" |
"new_window", pane, name)` (pane 0: a window).

## Menu bar layout

```rust
pytty_core::menu_bar::MENU_BAR: &[Menu { title, sections: &[&[Item]] }]
Item::Action { id, title: Option<&str> } | Item::Submenu(Menu) | Item::Slot(Slot)
```

The menu bar as plain data, for a frontend that builds a native menu bar (Linux:
`menus::menu_bar`): File, Edit, View, Profiles, Window, Help, in the order of the macOS
menu bar, with the items of the macOS app menu where GNOME apps have them (Settings, Open
Configuration and Reload Configuration in Edit, Quit in File, About in Help). An item is
a core action id (`split:right`; `title` replaces the action's title where the submenu
already names the subject: "On" in Broadcast Input), a submenu, or a slot that the
frontend fills (`NewTabProfiles`, `NewWindowProfiles`, `ManageProfiles`, `ColorSchemes`,
`MenuBar`, `About`). Each action of `Action::all` is in it once: a core test fails for a
new action without a place and for an id that does not parse. A frontend can leave out
an action that has no effect there, from the bar and from its palette (Linux:
`import_settings`).

## Activity list

The activity list shows, in the palette popup, each pane of all windows that needs the user,
failed, finished or works, or that has desktop notifications that the user did not see. The
action `show_activity` (no default shortcut) asks for it with
`Ui { window, ui: AppUi::Activity }`.

```rust
ws.activity() -> Vec<ActivityEntry { pane, window, tab, space, group, title, place, cwd }>
ws.activity_items(query) -> Vec<PaletteItem>   // the rows of the popup, ids `pane:<id>`
ws.run_palette_item("pane:12")                 // go to the pane
ws.activity_revision() -> u64                  // changes when the list can change
```

- A pane is in the list when a program in it reports a state (OSC 7501), when it shows
  progress (OSC 9;4), or when it has desktop notifications that are still on the desktop
  (`register_notification`, ADR 0002). Each pane is in one group, the first that applies:
  `NeedsYou` (`blocked`), `Failed` (`error`, or OSC 9;4 progress in the error state),
  `Finished` (`done`), `Working` (`working`, or OSC 9;4 progress in another state, also
  paused), `Notifications`. A program that reports only `idle` does not put its pane in the
  list.
- The groups `NeedsYou`, `Failed` and `Finished` come from the ranking of
  `window.tab_order = "attention"`, with one difference: that ranking does not use OSC 9;4
  progress, so a pane with progress in the error state and no `error` record is `Failed` in
  the list, but the tab bar does not move its tab to the front. The list follows the tab
  indicator, which shows such a pane as failed. In a group, the order is window by window,
  the spaces of a window in their order, the tabs of a space in the order of the tab bar,
  the panes of a tab in layout order, and the pinned panes of a window after its tabs.
- `title` is the title of the record that needs the user most, else its message, else the
  title of the pane. `place` is `Tab 3`, `Tab 3 in window 2` (with two or more windows) or
  `Pinned`, the same text as the tab rows of the palette. In a window with two or more
  spaces it names the space, and the number is the number of the tab in its space:
  `Tab 3 of pytty`, `Tab 3 of pytty in window 2`. `tab` and `space` (a `SpaceId`) are `None`
  for a pinned pane.
  `ActivityEntry::subtitle()` gives the group, the place and the directory that the shell
  reports (OSC 7), with `~` for the home folder: `Needs you · Tab 3 · ~/src`. `cwd` is the
  full path. `ActivityGroup::id()` is `blocked`, `error`, `done`, `working` or
  `notifications`, for scripts.
- `activity_items(query)` gives the entries as palette rows: `PaletteKind::Pane`, the id
  `pane:<id>`, the subtitle above. A query filters and ranks the titles as `palette_items`
  does. When no pane is in the list, the result is one disabled row "No pane needs you" with
  an empty id, for every query.
- `run_palette_item("pane:<id>")` selects the tab of the pane, gives the pane the focus and
  sends `ActivateWindow(window)`, as `reveal_match` does. It gives `Ok(false)` for a pane that
  closed. When the window has the keyboard focus, the notifications of the pane go
  (`WithdrawNotifications`), and the pane leaves the `Notifications` group.
- While the popup shows, read the list again when `activity_revision()` is different after
  `poll_events` and the handling of its events. The number changes when `poll_events` gives
  an event that can change the list (`StatusChanged`, `TitleChanged` or `CwdChanged` of a
  pane, `LayoutChanged`, `WindowOpened`, `WindowClosed`, `WithdrawNotifications`), and when
  `register_notification` adds a notification. A frontend that registers notifications
  while it handles the events sees that change in the same comparison.

The C ABI (`crates/pytty-ffi/src/features.rs`) has the same contract: `SHOW_UI` with
`PYTTY_UI_ACTIVITY` asks for the popup. `pytty_app_activity_items(app, query, callback,
userdata)` gives the rows as `PyTTYPaletteItem`s (kind `PYTTY_PALETTE_KIND_PANE`), and
`pytty_app_run_palette_item` goes to the pane. While the popup shows, compare
`pytty_app_activity_revision(app)` after `pytty_app_poll_events` and the handling of its
events, and read the rows again when it is different.

## Servers

The server list shows the machines whose `tyttyy` keeps terminal sessions, and the sessions
there. Only the Windows app has a menu item for it now.

```rust
ws.servers_start()                       // the list opens: read ~/.ssh/config, ask connected servers
ws.server_rows(query) -> Vec<ServerRow { title, subtitle, matched, pick }>
ws.pick_server_row(&pick, pane)          // do what the row says; a new tab goes to the window of `pane`
ws.servers_revision() -> u64             // changes when the rows can change
```

- The servers are the `[[hosts]]` of the config, then the hosts of `~/.ssh/config` without
  patterns and without those with `User git`; `Include` files are not read.
- `ServerPick::Connect(host)` connects on a worker thread (`ssh` can take seconds) and reads the
  sessions; the row says "Connecting…", then its sessions follow, or the reason of the failure. A
  lost connection connects again with `TyttyyConnection::reconnect`, so its panes go on.
- `ServerPick::Session { host, id }` goes to the pane that shows the session, else opens it in a
  new tab, and takes the writer role when another client has it. `ServerPick::NewSession(host)`
  starts the login shell there. `ServerPick::Nothing` is a row that only tells something.
- On Windows a session of a server gets no command or directory of the local config: they are
  for this machine. `ssh` runs with `BatchMode=yes`, because the app has no
  terminal for its questions; the end of its error output is the reason of a failure.
- `close_windows` of the last window is a quit while it shows a session of a server that quitting
  keeps (`[restore] processes`).

## Agents list

The agents list shows the agent panes of the space on screen, of all windows, or of one window: the panes of agent
programs and of the programs that report their state (ADR 0031). Next Agent and Previous
Agent go through it, and `pytty list --json` gives the agent program of each agent pane.

```rust
ws.agents_list(window) -> Vec<AgentsListRow>  // Heading(AgentsHeading { window, space, title }) or Agent(row)
ws.agent_panes(window) -> Vec<AgentPaneRow { pane, window, space, tab, heading, title, place, agent }>
ws.agents_sort(window) -> AgentsSort
ws.agent_pane(pane) -> Option<AgentPane { name, state, label }> // .icon() -> AgentIcon { id(), svg() }
ws.pane_state(pane) -> Option<AgentPaneState>
ws.space_state(window, space) -> Option<AgentPaneState>
ws.agent_panes_revision() -> u64   // changes when the list can change
```

- A pane is an agent pane while one of these is true: the name of its foreground program is
  in `[sidebar] agent_programs` (by default `claude`, `codex`, `agy`, `antigravity`, `pi`,
  `opencode`; names match as `[restore] skip` matches them: exactly, on Windows with no
  case and an optional `.exe`, and on macOS each name of `ProcessInfo::names` (ADR 0034));
  a program in it has an OSC 7501 record; a program in it has an OSC 21337 status (a
  label or an indicator). OSC 9;4 progress alone does not make an
  agent pane. A record lives as long as the protocol says (see
  [Shell integration and program status](#shell-integration-and-program-status)): `working`, `blocked` and `idle` end at the next
  prompt, `done` when the user goes to the pane or acts in it, `error` when the user types. An OSC 21337 status
  stays until the program clears it, as in iTerm2. A seen `done` does not make an agent
  pane: only a program of the list shows Idle after it (see `pane_state` below).
- `AgentPaneState` is `Blocked`, `Error`, `Done`, `Working` (the groups of the activity
  list, so OSC 9;4 progress counts), `Idle` (an OSC 7501 `idle` record or a seen result,
  and nothing more urgent) or `Unknown` (no OSC 7501 record, no progress and no result:
  a pane of a program of the list, or with only an OSC 21337 status). `id()` gives `blocked`, `error`, `done`,
  `working`, `idle` or `unknown` for scripts; `title()` gives the texts of the activity
  list and "Idle", "Unknown". The order of the values is the order of `priority`.
  `needs_attention()` is true for `Blocked`, `Error` and `Done`: a frontend shows such a
  row in bold. `symbol()` is the symbol at the left edge of a row, as in herdr: `×`
  Blocked, `!` Error, `✓` Done, `●` Working, `○` Idle, `·` Unknown.
- `AgentPane::name` is the name of the list that the program has (the spelling of the
  list, not of the process), else the `app` of the OSC 7501 record that needs the user
  most, else the foreground program, else the title of the pane. `label` is the OSC 21337
  label.
- `agents_sort(window)` is the order of the agents list of a window: the order that the
  user chose there with the `toggle_agents_sort` action ("Sort Agents by Priority",
  checked while the window sorts by `priority`), else `[sidebar] agents_sort`. A change of
  the setting clears the choice of each window, so the last change wins. A choice that is
  the same as the setting is no choice: the action back to the order of the setting
  clears it, and a restore drops a saved choice that is the same as the setting (the
  setting changed while pytty was closed). The session file keeps the choice
  (`agents_sort` of a window, only when it is set). The action changes
  `agent_panes_revision`. The C ABI has `pytty_app_agents_sort(app, window)`.
  `AgentsSort::label()` is the text of the sort label of the agents list: `grouped` or
  `priority`, the title of the value in the settings window in lower case. The C ABI
  has `pytty_agents_sort_label(sort)` (a static string, never free it).
- `agent_panes(window)` lists the agent panes of the active space and the pinned panes of
  `window` (`[sidebar] agents_scope = "space"`, the default), of all windows (`"all"`), or of
  `window` (`"window"`). With `"space"` no row names the space and `agents_list` has no heading
  row for it, `first_agent` looks in all windows, and a frontend that shows no spaces gets
  `"all"`. With the order `spaces` (default) it is
  window by window, the spaces of a window in their order, the tabs of a space in the
  order of the tab bar, the panes of a tab in layout order, and the pinned panes of a
  window after its tabs. `priority` orders by state first, and in each state the pane
  whose work began or ended last is first. A result that the user saw keeps the time of its
  end. The time goes when the agent of the pane ends.
  `session.toml` keeps the times (`agent_since`, with `agent_state`), so the order is the
  same after a restart; panes with no known time come last, in the order of `spaces`. A
  `Done` pane whose result was just seen via `first_agent`, or ended through an action of the
  user in the focused pane, keeps its `Done` sort key in the `priority` list (staying below
  `Blocked` and `Error` and above `Working`) until its program starts new work, enters
  another active state, another pane or window gets the focus, or it closes. `first_agent`
  itself ignores this held row and tracks a consecutive priority cycle so repeated presses move
  through all panes that need attention (`Blocked`, `Error`, `Done`) before wrapping around,
  stopping when the last `Done` pane clears until another user action resets the cycle. `place` is where the pane is: `<tab number> <tab title>` or `Pinned` (the tab
  number is the number in its space); before it `<space> · ` when the window has two or
  more spaces, and before that `Window <number> · ` when two or more normal windows are
  open (so only with `agents_scope = "all"`). The hotkey window keeps its number then.
  The parts follow the place texts of the palette and the activity list. `heading` is the
  location or tab label of the row and `title` is the optional task title (`None` when the
  pane has no distinct task title). Redundant program titles are suppressed in both orders:
  empty titles, titles matching `agent.name` (case-insensitive), and `Claude Code` when
  `agent.name` is `claude`. In the order `priority`, rows in the current `window` omit the
  window prefix; rows in another normal window (when two or more normal windows are open
  with `agents_scope = "all"`) use `Win <number> - `, and rows in the hotkey window use
  `Hotkey Window - `. With two or more spaces or another window, `heading` uses a compact
  location: `<space> <tab number>` (for example `Beacon 2`, `Win 1 - pytty 1`), `Tab <tab
  number>` when another window has one space (`Win 1 - Tab 1`, `Hotkey Window - Tab 1`), or
  `Pinned` (`Pinned`, `Win 1 - Pinned`, `Hotkey Window - Pinned`). In that mode, `title` is
  the non-redundant program title, or falls back to the tab name (or pinned pane title)
  when it is not redundant with `agent.name` and does not match the shown space name
  (case-insensitive); otherwise `title` is `None`. With one space in the current window,
  `heading` is `<tab number> <tab name>` (or `Tab <tab number>` when a distinct `title`
  exists and `<tab name>` repeats `agent.name`), and `title` is the non-redundant program
  title or `None`. In the order `spaces`, a heading row names the space and the window, so
  `heading` is `<tab number> <tab name>` (the user-set tab title or the directory basename,
  or the title alone without a directory) and `title` is the non-redundant program title of
  the pane when it adds something beyond the tab name (`None` without one, and `None` for a
  pinned pane, whose `heading` is its title).
  `accessible_label` always has `place`. `space` and `tab` are `None` for a pinned pane.
- `agents_list(window)` is the list as the frontends show it, so the three frontends show
  the same rows. In the order `priority` it has the rows of `agent_panes`. In the order
  `spaces` (Grouped) it has a heading row (`AgentsListRow::Heading`) before the rows of
  each space, and before the pinned panes of each window. A space with no agent pane has
  no heading row. `AgentsHeading::title` is the name of the space, or `Pinned`, with
  `Window <number> · ` before it when the rows name their windows; the space of the hotkey
  window is `Hotkey Window`. `space` is `None` for the pinned panes, and under that
  heading the first line of a pinned pane is its title. A heading row is not an agent pane: Next Agent and navigation mode
  skip it, and a click on it shows its space (`activate_pane` with `space_pane`).
- `pane_state(pane)` is the state of a pane, also of a pane that is not an agent pane;
  `None` when the pane is not open. `agent_pane` and `space_state` use it. The first match
  gives the state: a `blocked` record; an `error` record or OSC 9;4 error; a `done` record
  or a result that the user did not see; a `working` record or OSC 9;4 progress; an `idle`
  record or a seen result; else `Unknown`. For each pane the core keeps whether a program
  finished and whether the user saw the result. A `done` record sets it, new work (a
  `working` record or progress) clears it, and it ends at the next prompt (OSC 133 A) and
  when the name of the foreground program stops matching `agent_programs`. It counts only
  while the foreground program matches `agent_programs`: a pane that only reports keeps
  its reports alone, so it leaves the list when the user sees its result.
- The user sees a result when the pane comes into view by the rule of ADR 0002 (its window
  has the keyboard focus, its tab is selected and it is the focused pane of the tab), or
  when the user types in the pane. Then the `done` records of the pane end, and the tab
  indicator, the activity list and `tab_order = "attention"` change with them. `error`
  records stay until the user types. A modifier key alone and a key release are not typing.
- A `done` report that comes while the pane is in view stays, because the user can look away
  from the screen: `poll_events` gives the `StatusChanged` with the `done` record. It ends
  when the user acts in the pane in view: a key press, `text_without_key`, a paste that goes
  to the program, `send_composer`, a mouse press or a wheel event (also when the program gets
  it), `open_link`, `scroll`, `scroll_to_row`, a `scroll_*` action and copy mode. It also ends when the
  focus goes to another pane, when another window of pytty gets the focus
  (`set_window_focused(window, true)`), and when its window gets the focus back. The loss of
  the focus alone ends nothing, and neither does `set_window_focused(window, true)` for a
  window that has the focus. Such a result does not move the tab with
  `tab_order = "attention"`. A result that came without the focus stays when another window
  gets the focus.
- While navigation mode moves the focus through panes (`navigation_follows`), no pane is
  seen, as the focus history pauses: the pane where the mode ends is seen. A result that came
  in the pane where the mode started ends when the mode ends in another pane.
  A `tyttyy` session keeps the last report, so pytty tells it that the result was seen
  (`idle` while the program runs, `clear` after it ended). An attach takes the state from
  the session, not from the old output: a seen result does not come back at the next launch.
  The session tells its other clients too, so the result ends in each pytty that shows it. A
  pytty that had no connection reads the state when it connects again.
- `space_state(window, space)` is the status of a space: the most urgent `AgentPaneState`
  of the panes of `panes_of_space(space)`, also of the panes that are not agent panes, with
  no `Unknown`. A pinned pane is in no space, so it gives no state. `None` when no pane of
  the space reports a state. `pytty list --json` gives it as `status` of a space.
- A read never asks the PTY. The core keeps the foreground program of each pane, and a
  worker thread reads it (ADR 0019): at once for a new pane and at an OSC 133 mark, a title
  or a status of the pane, and every 2 s for a pane with no shell integration or with a
  running command. On macOS a read gives two names (`ProcessInfo::names`): `proc_name`,
  the file that the kernel ran after it resolved the symlinks (`2.1.345` for the `claude`
  of the installer, `node` for `pi`), and the name in `argv[0]` (`KERN_PROCARGS2`:
  `claude`, the title `pi`; the last part only of a path). Windows reads the direct child of the shell
  (`foreground_command_process`), not the end of the chain, which can be a tool that the
  agent program started. The worker posts a `Notify::Workspace` when a name changes. Each read is
  counted as `pty.foreground_process` in `diagnostics()`. An empty `agent_programs` stops
  the reads.
- Read the list again when `agent_panes_revision()` is different after `poll_events` and
  the handling of its events. It changes when the activity revision changes for an event,
  when the foreground program of a pane changes, when `[sidebar]` changes, and when
  `spaces_revision()` changes (a row names its space).
- The sidebars of Linux and macOS show the rows and read them again when this number
  changes. Their space rows take their status from `space_state`, so a space row, the
  agents list and `pytty list --json` agree ([linux.md](linux.md#agents-list),
  [macos.md](macos.md)).
- The C ABI: `pytty_app_agents_list(app, window, callback, userdata)` gives a
  `PyTTYAgentPaneRow` for each row of `agents_list` as the sidebar shows them, with the
  `heading` and the `title` of the order (`title` is NULL for none), and with `kind`
  (`PYTTY_AGENT_ROW_KIND_AGENT` or `PYTTY_AGENT_ROW_KIND_HEADING`; a heading row has `pane`
  0, its title in `heading` and `accessible_label`, and `PYTTY_PROGRAM_STATE_NONE`). A row
  has the fields of `AgentPaneRow`, the `name`, `state` and `label` of the agent, and the
  texts of a row from the core: `subtitle` (`AgentPane::subtitle`), `state_text`
  (`AgentPane::state_text`) and `accessible_label` (`AgentPaneRow::accessible_label`). Its
  `icon` is a `PyTTYAgentIcon` (`_OTHER` for a heading row): `pytty_agent_icon_svg(icon)` gives
  the SVG file as a static string, `pytty_app_sidebar_agent_icon_color(app, icon)` its colour.
  `pytty_app_agent_panes_revision` gives `agent_panes_revision()`. The field `attention` is
  `needs_attention()` of the state (`false` for a heading row): show the row in bold. The
  state `Unknown` is `PYTTY_PROGRAM_STATE_UNKNOWN`. `pytty_program_state_symbol(state)`
  gives the symbol of a state (`symbol()`) as a static string: never free it. It is NULL for
  `PYTTY_PROGRAM_STATE_NONE`, as `pytty_program_state_title` is. The worker can change the
  number in `pytty_app_poll_events` with no event: compare it after each poll, also one with
  no events.

## Navigation mode

The keyboard selects a row of the sidebar of a window: a space of the spaces list or a
pane of the agents list (ADR 0032). The action `navigate_sidebar` starts the mode. The mode
is in the core, as [copy mode](#copy-mode) is: the core keeps the selection, and `key` gives
the keys of the mode to the mode, after a key sequence that waits and before the shortcuts
and the program. The keyboard focus stays in the terminal; the sidebar of the frontend never
gets it. When another control has the keyboard as the mode starts (a button), the frontend
gives the keyboard to the terminal of the focused pane: the mode needs the release of each
key to tell a new press from a held key.

```rust
ws.sidebar_navigation(window) -> Option<SidebarNavigation { item, row }>
// item: SidebarItem::Space(SpaceId), AgentPane(PaneId) or Machine(row of `machines`)
// row: the index in `spaces(window).spaces` or in `agents_list(window)` (heading rows included)
ws.end_sidebar_navigation()
```

| Keys | Do |
|---|---|
| Up, Down, `k`, `j` (also `K`, `J`) | The row before or after in the list of the selection; the agents list skips its heading rows. A press after the release of the key wraps at the ends: after the last row, the first row; before the first row, the last row. A held key moves on and stops at the ends. A key is held when the event is a repeat, and also when it is a press with no release since the last press of the key: on Linux the first repeat in another terminal view is a press. In a list of one row the selection stays |
| Tab, Shift+Tab | From the spaces list to the first agent row of the agents list; from the agents list to the space on screen. Nothing while the agents list is empty. A held Tab goes to the other list one time |
| Enter | Go to the selected space or agent pane and end the mode. A pane of another window gets the focus as with `activate_pane` (`ActivateWindow`) |
| `1` to `9` | Go to the space with this number and end the mode. Nothing when the window has fewer spaces |
| Esc, Ctrl+[ | End the mode; with `navigation_follows` the window shows the space and the pane where the mode started again |

- Shortcuts and key sequences run while the mode is on. Their action ends the mode where
  the window is (`perform`); the shortcut of `navigate_sidebar` ends it as Esc does. While
  a key sequence waits, its second key goes to the sequence, also `j` or a digit. Shift
  with a key of the mode is that key: a shortcut on Shift+Enter or Shift+Down does not run
  while the mode is on. Other keys do nothing: the program does not get them, nor the
  releases of the keys that the mode took. Text with no key (an input method) does nothing
  too: the frontend asks `text_without_key` first. On a layout with no Latin letters, use
  the arrows: `k` and `j` are the characters that the key types. `key_is_bound` is `true`
  for each key while the mode is on, so the keys go to the core before an input method.
- A key of the mode that ends it (Enter, a digit, Esc), and the shortcut of
  `navigate_sidebar`, do not go to a program while the user holds them: `key` swallows the
  repeats and each press of the key before its release, or until a press of another
  key. Such a press is the first repeat in a frontend whose terminal views keep their own
  held keys, after the focus went to another view. `key_is_bound` is `true` for the key.
  These keys keep the keyboard in a terminal, so their release comes back to `key`. Another
  shortcut is not held: it can give the keyboard to a text field (Find), which then gets
  the release.
- The mode starts with the space on screen selected. The sidebar shows while the mode is
  on (`sidebar_shown`), also in a window with one space; the override of `toggle_sidebar`
  does not change. `SidebarNavigation(window)` comes at the start, at each move of the
  selection and at the end.
- The selection is a space or a pane, not a row number. When the selected row leaves its
  list (a space closes, a pane leaves the agents list), the selection is the row at its
  place, or the last row; when the agents list is empty, the space on screen. The core
  then sends `SidebarNavigation` from `poll_events`, and with `navigation_follows` the
  window shows the new selection.
- `[sidebar] navigation_follows` (off by default): the window shows each selected space,
  or the space and the tab of each selected agent pane with the focus in it, while the
  selection moves. An agent pane of another window shows only at Enter: the mode does not
  bring a window to the front for a row that the user only passes. The focus history is
  paused while the mode is on (`set_focus_history_paused`), so only the pane where the mode
  ends goes in, and Esc leaves the history as it was. A tab or a split that the selection
  passed keeps the pane that it showed last.
- The mode ends where the window is now, with no return, at a mouse press in a pane, at an
  action from a shortcut, a menu, the palette or a script (`perform`), at a key in a pane of
  another window (the key then goes on as usual), when the window loses the keyboard focus,
  and at `end_sidebar_navigation`. It also ends when the space on screen or the focused
  pane of the window changes and the mode did not change them: a click on a tab
  (`select_tab`), `focus_pane` or `activate_pane` from a script, a pane that closes. A
  report of tmux for a pane that the mode gave the focus (the late answer to its
  `select-window`) changes nothing while the mode is on. It ends with its window.
- The frontend draws the selection and tells it to the screen reader, because a screen
  reader does not read the selection of a list that has no keyboard focus. Linux: see
  [linux.md](linux.md#navigation-mode). macOS draws the frame of the selection on the space
  and agent rows, scrolls it into view and tells each new row to VoiceOver with an
  announcement ([macos.md](macos.md)). The
  sidebar of Windows does not show the selection yet, so the frontend ends the mode at once. The C ABI has the event `PYTTY_EVENT_KIND_SIDEBAR_NAVIGATION`,
  `pytty_app_sidebar_navigation(app, window)` (a `PyTTYSidebarNavigation`: `on`, the
  `kind` of the row, the `id` of its space or pane or the index of its machine, and `row`) and
  `pytty_app_end_sidebar_navigation`.

## Quoting of dropped paths

```rust
ws.dropped_paths(pane, paths) -> DroppedPaths { text, confirm }
```

What a frontend types for files dropped on a pane (all frontends call it; the C ABI is
`pytty_app_dropped_paths(app, pane, paths, count, &confirm)`, free the text with
`pytty_string_free`). A path that is not valid Unicode is skipped by the frontend: another
name would reach the shell. `text` has each path quoted for the shell that reads it, joined
with spaces; a trailing space is the frontend's choice. When `confirm` is set, ask before
typing: the dialog says `shell_quote::WARNING` (C ABI `pytty_dropped_paths_warning`) and
shows `shell_quote::preview(text)` (`pytty_text_preview`: control characters as `^A`, `\r`,
`\n`, a long text cut in the middle); on yes call `paste_unchecked`, otherwise `paste`. The
same `preview` belongs in the dialog of every other `NeedsConfirmation`. `confirm` is set
when a path has a control character (in any mode: Ctrl-A, Ctrl-K and CR in a file name edit
a shell line). On Windows it is also set for `$`, a backtick, `%`, `!`, `&`, `^`, `'`, `"`,
`|`, `<`, `>` and U+2018 to U+201F in a path, whatever shell was detected: the detection
can be wrong, and cmd reads `|`, `<` and `>` in the single quotes of the other shells.

```rust
ws.send_files(pane, files) -> bool   // FileToSend::Path(path) | Data { name, data }
```

A path of this computer means nothing to a program on another machine. For a pane of a remote
`tyttyy` host, `send_files` copies the files there, at most 100 MB each and no folders. `Data`
is for bytes that are in no file, such as an image on the clipboard, and also works in a pane
of this computer. The files go to `pasted/` in the state directory of pytty on the machine
of the pane, readable only by the user, and those older than 30 days are removed at the next
one. The copy goes through a short-lived session of the `tyttyy` connection
(`TyttyyConnection::put_file`, or `put_file_from` for data in parts), so it needs no other login, but `sh`, `head`, `mktemp` and
`base64` on the machine. The answer is an event: `FilesReady { pane, text, confirm }` has the
quoted paths with a space at the end, to paste as `DroppedPaths`, and `FilesFailed { pane,
error }` typed nothing. `false` means that there is nothing to copy: use `dropped_paths`. The C
ABI is `pytty_app_send_files` and `pytty_app_send_data`. The macOS and Windows apps call it. A
program behind an `ssh` that runs in a pane is not found: such a pane is on this computer.

```rust
ws.paste_escaped(pane, text) -> Result<QuotedPaste>   // Pasted | NeedsConfirmation(quoted)
```

Paste Escaped (`paste_escaped`, `PasteEscapedRequested`) types the clipboard as one argument:
`text` quoted as one dropped path (`dropped_paths(pane, [text])`), the same rules for each
shell. When no confirmation is needed the core pastes it (`paste`) and gives `Pasted`.
Otherwise nothing is typed and `NeedsConfirmation` has the quoted text: show
`shell_quote::WARNING` and `preview(quoted)`, and on yes call `paste_unchecked(pane, quoted)`.
One line ending at the end of the text (`\n` or `\r\n`, which a copy often takes with the
text) is dropped first; any other control character asks first. Empty text types nothing.
The C ABI is `pytty_app_paste_escaped(app, pane, text, len)`:
NULL when it pasted, else the quoted text to confirm (free with `pytty_string_free`); the
event is `PYTTY_EVENT_KIND_PASTE_ESCAPED_REQUESTED`. Clipboard text can hold what a path
cannot: a `"` ends the quotes of cmd, and cmd reads `<`, `>` and `|` (on Windows they ask
first, see above; the cmd quoting puts them in double quotes).

- macOS and Linux: POSIX (sh, bash, zsh, fish). Safe words stay as they are, anything else
  goes in single quotes. Nothing that fish reads as an escape stays inside the quotes: `'`
  is `'\''` and `\` is `'\\'`. A word that starts with `=` is quoted (zsh expands it).
- Windows: `Shell::detect` guesses the shell and only picks the quoting. ConPTY has no
  foreground group, so `foreground_process` follows the newest child of each process, and
  `descendants` lists the whole tree: `wsl` or `ssh` anywhere in it means POSIX, else the
  foreground program decides. `cmd.exe`: double quotes around a path
  with white space or a special character (`<`, `>` and `|` too). `powershell.exe`,
  `pwsh.exe`: single quotes, where nothing expands; `'` and the curly quotes U+2018 to
  U+201B are doubled. `wsl.exe`, `ssh.exe`, `bash.exe` and other POSIX shells: the POSIX
  rule (the path is not translated: `C:\x` stays a Windows path inside WSL). Any other
  program: double quotes.
- Without bracketed paste a control character other than tab needs confirmation in
  `paste` too (`paste_is_safe`).

## Insert Path

The action `insert_path` asks for a list at the cursor of a pane
(`Ui { window, ui: AppUi::InsertPath(pane) }`), also when the pane has no folder for it. The
user picks a file or a folder of the shell's folder with the keyboard, and the core types its
path at the cursor, quoted for the shell. It replaces nothing: the word at the cursor stays.

```rust
ws.insert_path_start(pane) -> Result<InsertPath { directory }, Unavailable>
ws.insert_path_items(pane, &directory, query) -> PathList       // Loading | Ready(items) | Failed(text)
ws.insert_path_complete(&directory, query, selected) -> PathCompletion // None | Query(text) | Folder(path)
ws.insert_path_commit(pane, &path) -> Result<QuotedPaste>        // see Quoting of dropped paths
ws.insert_path_end(pane)                                         // the list closed
// items: Vec<PathItem { name, kind: Folder | File, matched }>
```

- `insert_path_start` gives the folder of the shell: the folder that it reports (OSC 7), else
  the folder of the program in front or of the shell (macOS, Linux). `Err` tells why there is
  no list; show its `to_string()` at the cursor: `RemoteFolder` ("Needs a shell on this
  machine") or `NoFolder` ("Needs the folder of the shell"). `RemoteFolder` comes for a host
  that is not this machine in OSC 7 or OSC 1337 RemoteHost, and from a guess by the names of
  the programs: `ssh` or `mosh-client` in front, or `wsl` anywhere under the shell on
  Windows (as `Shell::detect` looks). Their remote shell often reports nothing, so the folder
  that the local shell reported is old. The guess misses other forms, such as `sudo ssh`,
  `autossh` or `gcloud compute ssh`. The start asks for the program in front once, which in
  the Flatpak is a short request to the host agent, as for the profile rules. Each start
  forgets the folders read before.
- The action state (`ActionInfo::unavailable`, for menus and the palette) uses only what
  the terminal reported, with no process queries, because the palette asks it on each key
  press: `RemoteFolder` for a host in OSC 7 or OSC 1337 RemoteHost, else enabled. In a pane
  with `ssh` but no shell integration the action is enabled, and the list shows the reason
  from `insert_path_start`.
- `insert_path_items` gives the items of `directory` that match `query`: folders first (a link
  to a folder is a folder), then the files, each by name with no difference for case; a
  query ranks the names as `palette_items` ranks titles, and equal matches keep that order.
  Names that start with a dot only when the query starts with a dot. `MAX_PATH_ITEMS` (500)
  at most; a name that is not valid Unicode is left out (another name would reach the shell).
  `matched` holds the character indices of `name` to embolden. The first call for a folder
  gives `Loading` and starts to read it on a worker thread (`pytty_pty::list_dir`; in the
  Flatpak the host agent reads the folder of the host, protocol 1.4 `ListDir`). When the read
  is done, `poll_events` gives `InsertPathReady { pane }`: call `insert_path_items` again.
  After that the call only filters, so call it on every keystroke. `Failed` has a text to
  show: "The list is not available: " and the system's error for a folder that cannot be
  read, or "The list needs a newer host agent (pytty-host-agent)." from a host agent older
  than protocol 1.4. The core keeps one folder, the last one asked for: a late result of
  another folder is dropped.
- `insert_path_end(pane)`: call it when the list of the pane closes. It forgets the folder,
  so the next list reads it again.
- `insert_path_complete(&directory, query, selected)` decides what Tab or Right does in the
  list (`PathCompletion::None`, `Query(text)` to replace the filter and keep the list open, or
  `Folder(path)` to enter that folder with an empty filter). It matches from the start of the
  name like a shell (exact case first, then case-insensitive; dot-names only when `query`
  starts with a dot): a single prefix match completes a file's name into the filter or enters
  a folder; multiple prefix matches extend `query` to their longest common prefix when longer,
  or enter a selected folder whose name already matches `query`. When `query` is empty, the
  user moved the selection off the first row (`selected > 0`), or no name starts with `query`
  (a fuzzy filter), it acts on the selected row. It never commits a path: only Enter inserts.
- Keys of the list (frontend): typed text is the query, Tab or Right calls
  `insert_path_complete(&directory, query, selected)` (completing a file name into the filter
  with the caret at the end, or entering a folder), Left goes up (`directory.parent()`), Enter
  inserts (`insert_path_commit(pane, directory.join(name))`), Escape closes.
- `insert_path_commit` types the path relative to the folder of the shell when it is in that
  folder (`.` for the folder itself, `./` first for a name that starts with `-`, which a
  program reads as an option), else in full, quoted as `dropped_paths` quotes one path
  (see [Quoting of dropped paths](#quoting-of-dropped-paths)): `Pasted`, or
  `NeedsConfirmation(quoted)` with nothing typed (a control character in the name; on Windows
  also the characters that a shell can expand in quotes): show `shell_quote::WARNING` and
  `preview(quoted)`, and on yes call `paste_unchecked(pane, quoted)`. A path that is not
  valid Unicode types nothing.
- Threading: the UI thread never waits for a disk or the agent for the list. Each read of a
  folder has a thread (`pytty-insert-path`). On a disk that hangs the thread stays until the
  disk answers, and the list stays `Loading`; Escape closes it (`insert_path_end`), and
  another folder starts another read.

The C ABI: `PYTTY_UI_INSERT_PATH` (with `pane`) asks for the list, and
`PYTTY_EVENT_KIND_INSERT_PATH_READY` says that a folder is read.
`pytty_app_insert_path_start(app, pane, &reason)` gives the folder (owned), or NULL and the
reason (owned; `reason` can be NULL). `pytty_app_insert_path_end(app, pane)` when the list
closes. `pytty_app_insert_path_items(app, pane, directory, query, callback,
userdata, &failure)` gives `PYTTY_PATH_LIST_LOADING`, `_READY` (each `PyTTYPathItem { name,
folder, matched, matched_count }` went to the callback) or `_FAILED` (`failure`, owned; `failure` can be NULL).
`pytty_app_insert_path_complete(app, directory, query, selected, &text)` gives
`PYTTY_PATH_COMPLETION_NONE`, `_QUERY` (new filter text in `text`, owned) or `_FOLDER` (folder
path in `text`, owned; `text` can be NULL).
`pytty_app_insert_path_commit(app, pane, path)` gives NULL when it typed the path, else the
quoted text to confirm (owned), as `pytty_app_paste_escaped` does.

## Search

The find bar searches one pane's screen and its whole scrollback:

```rust
let query = SearchQuery { pattern: r"error \d+".into(), regex: true, case: SearchCase::Smart };
let status = ws.search_query(pane, &query)?;   // ws.search(pane, "text"): literal, smart case
```

- Call `search_query` on every edit of the find field. An empty pattern closes the search
  and removes the highlights.
- `regex: false` matches the text literally; `true` takes a Rust `regex` pattern (linear
  time, so no backreferences or lookaround). An invalid pattern returns
  `Error::Vt(pytty_vt::Error::InvalidPattern(message))` for the bar to show; the previous
  search stays. `query.validate()` checks a pattern without searching.
- `SearchCase::Smart` (default) ignores case unless the pattern has an uppercase letter;
  `Sensitive` and `Insensitive` force it. Case folding is Unicode-aware.
- Matches continue across soft wraps (a long line the terminal wrapped), not across line
  breaks; `^` and `$` anchor at the ends of the logical line. Wide characters and grapheme
  clusters map to their cells.
- Every match is highlighted: `fill_frame` adds one overlay per visible match and row,
  `OverlayKind::SearchMatch` in `[theme] search_match` and `ActiveSearchMatch` in
  `search_match_active` for the selected one.
- `find_next` (`cmd+g`, `f3`) selects the next match towards older output, starting at
  the bottom of the viewport; `find_previous` (`cmd+shift+g`, `shift+f3`) goes towards
  newer output. Both wrap around and scroll the match into view. Past the matches found so
  far they search on first, so they never wrap early. `Session::search_next(older)` does
  the same; `Session::search_select(index)` selects a match by index.
- `SearchStatus { total_matches, selected, complete, truncated }`: `selected` counts from
  the newest match (0 is the newest), so the bar can show "selected + 1 of total".
  `complete` is false while older history is still being searched (the count grows).
  `truncated` means there were more than 100 000 matches and only the newest 100 000 are
  kept.
- Every change of a pane's status (new output, background progress, find next/previous)
  arrives as `WorkspaceEvent::SearchUpdated { pane, status }` (session level:
  `Event::SearchUpdated`, only the latest is queued). `session.search_status()` reads it
  on demand.
- The find panel is an overlay of the top right corner of the pane that it searches and
  never changes the grid size (ADR 0003). While it shows, give the pane the area that it
  covers: `session.set_search_cover(Some(SearchCover { left, bottom }))`, in device pixels
  from the top left corner of the pane's surface (the panel hides what is right of `left`
  and above `bottom`; the timestamp column is part of the surface); `None` when it closes.
  The core turns it into cells with the pane's cell size and padding; a cell that the
  panel covers in part counts as covered. `find_next`, `find_previous` and
  `search_select` then scroll a selected match that has a cell under the panel so that it
  shows on the first row below the panel (a match out of view goes to the middle row, or
  below the panel if that is lower). Where the scrollback does not permit it (the first
  screen of output, the alternate screen) the match stays under the panel:
  `session.search_match_covered()` is true while the selected match shows under the
  panel; make the panel translucent meanwhile (check it after each rendered frame, the
  viewport can move).

How it stays off the hot path: starting a search covers the screen and the newest 2 000
rows of history at once (about a millisecond, so a short scrollback is complete
immediately). The rest of the history is searched on a worker thread per session, newest
first, in steps of 2 000 rows that each hold the terminal lock about a millisecond and then
hand it to the reader and renderer. After that, frames only search what can have changed:
new output and the active screen, which programs redraw in place; the history never
changes. Matches follow old scrollback being dropped, and the selected match stays
selected. After a flood of output with nothing rendered (more than 10 000 rows), the search
starts over in the background instead of catching up in one go. A full search of 100 000
rows takes 25 to 50 ms of worker time (Apple M5 Pro, release build, idle to heavily
loaded). The engine's own
search (libghostty) is not used: it is literal only and cannot match across soft wraps.

### Find Globally

```rust
let results: Vec<PaneMatches> = ws.search_all(&query)?;   // every pane of every window
ws.reveal_match(results[0].pane, 0)?;                     // jump to its newest match
```

- `search_all` starts the query in every pane, in window, tab and split order, and returns
  at once: `PaneMatches { pane, tab, window, match_count, complete, first_match_preview }`.
  An invalid regex is an error and changes nothing; an empty pattern ends every search.
- The panes search their history in the background; on `SearchUpdated` re-read
  `ws.search_results()` (every pane with an active search, same shape).
- `first_match_preview: Option<MatchPreview { text, range }>` is the newest match's
  logical line, cut to 40 characters of context on each side and trimmed; `range` is the
  match in `text`, in bytes. `session.search_preview(index)` gives any other match.
- `reveal_match(pane, index)` selects the pane's tab, focuses the pane, emits
  `ActivateWindow(window)` and selects match `index` (0 is the newest), scrolled into view.

## Links and smart selection

What the text under the pointer means: an OSC 8 hyperlink, else the first smart selection
rule with a match covering the cell, tried in order: configured rules, then the built-in
`url` (`http(s)`, `ftp`, `sftp`, `ssh`, `git`, `file`, `mailto:`, `www.`; trailing
sentence punctuation and unbalanced closing brackets dropped), `email`, `file` (a path with
optional `:line` or `:line:column`, absolute, `~/`, or relative to the directory the shell
reported with OSC 7, on a local host and only when the file exists), `domain` (a web
address without its scheme, such as `kakka.yle.fi` or `example.com:8080/docs`, opened with
`https://`: only with a known top-level domain, and with one that is also a file extension or
a usual name in code only before a path, so `docs.rs/regex` and not `main.rs`), `git_hash`, `ipv4`, `ipv6`. Rules match
the logical line, so a link wrapped over several rows is one link. So is an address that a program broke itself at
the right edge, when the next row goes on with a part of an address.

For file rules, an absent host, `localhost`, a loopback address, and the machine's full
or short hostname count as local. An unqualified machine name also matches its `.local`
name. Host comparisons ignore ASCII case and a trailing dot. A plain OSC 1337
`CurrentDir` updates the path and keeps the last OSC 7 host.

A `file://` address (an OSC 8 hyperlink, a `url` match or the result of a URL template) is
a file target when it names no host or a local one, its decoded path exists and the shell
is not in a remote directory; a `:line` or `:line:column` at its end counts. Any other
`file://` address is a URL.

`pytty_pty::path_kind` tells if a path exists: the host agent in the Flatpak, which gets
100 ms, and the file system elsewhere. The core keeps each answer for one second, because a
hover asks on each pointer motion. Without an answer, the text is not a file link.

```rust
let modifier = ws.link_modifier();                  // Cmd on macOS, Ctrl elsewhere
// pointer motion: underline links only while the modifier is held
let hit: Option<Hit> = ws.set_hover(pane, held.then_some(cell));
// a click with the modifier held opens instead of selecting
if held && ws.open_link(pane, Some(cell)) { /* do not pass the click to ws.mouse */ }
```

- `Hit { text, start, end, target: Option<LinkTarget>, rule }`: `start`/`end` are the
  first and last cell in screen coordinates (`ScreenPoint { col, row }`, rows from the top
  of the scrollback, so they stay valid while scrolling; `session.to_viewport(p)`
  converts). A configured OSC 8 link has `LinkTarget::Handler(argv)`. Other targets are
  `LinkTarget::Url(String)` or `LinkTarget::File { path, line,
  column, directory }` (`directory`: the path is a folder); `None` for select-only matches. `rule` is the rule name, `osc8` for
  hyperlinks.
- `ws.hit_test(pane, cell)` answers without side effects (context menus, tooltips).
- `ws.set_hover(pane, Some(cell))` underlines the openable link there: its cells carry
  `Attrs::HOVERED_LINK` in the next frames; `None` (or hovering another pane) removes it.
  `session.mouse_shape()` is then `MouseShape::Pointer`; otherwise it is what the program
  asked for with OSC 22, else `MouseShape::Default` (the arrow) while the program has mouse
  reporting on, else `MouseShape::Text` (the I-beam).
- `ws.open_link(pane, Some(cell))`, or the `open_link` action (link under the pointer, else
  a selection that is a URL or an existing file), opens the link. The core runs configured
  OSC 8 handlers and asks `config.open_with` for the others
  (`workspace/link_opening.rs`, in the next `poll_events`). It starts the program of a rule and
  the editor itself. A frontend gets an event of the pane (`WorkspaceEvent::Pane`) only for what
  needs the platform, and reads no link option of the config:

| Event | Frontend does |
|---|---|
| `OpenUrl(url)` | Open the address with the default application of the system (the browser for a web address) |
| `OpenFile { path, line, column, directory }` | Open the file or the folder with its default application of the system. `path` is absolute; `line` and `column` are for an application that can use them |
| `ShowInFileManager { path, directory }` | `directory`: show the folder `path`. Else: show the folder of the file `path` with the file selected |
| `ProgramFailed { program, error }` | Tell the user "Cannot start `program`: `error`". `error` is a short reason without a period at the end. C ABI: `PYTTY_EVENT_KIND_PROGRAM_FAILED` (`title` is the program, `text` the reason) |
| `WorkspaceEvent::WindowOpened`, `LayoutChanged` | As always: the program of a rule can run in a new window or tab |

- A window of a rule has the size of the config. A tab opens in the window of the pane, also in a
  window of tmux's, where it is a tab of pytty (`perform_with(NewTab)` asks tmux for a window and
  drops the command). Both start in the folder of the link. The editor in a tab
  (`links.editor_in_terminal`) starts in the directory of the pane.
- `session.start_program(argv)` starts a program of the user outside the terminal (the core
  uses it for handlers, rules and the editor; a frontend can use it for a program of the
  system): on the host in the Flatpak, directly elsewhere. It does not
  wait. `Event::ProgramFailed { program, error }` follows when the program cannot start, and
  on Linux and macOS also when it ends with an error in the first 3 s.
- Clicks: double selects a word, triple a line, quadruple the smart selection match under
  the pointer (any rule, also git hashes and addresses), or the non-whitespace token when
  no rule matches.
- `session.select(start, end, block)` selects viewport cells; `session.cell_at(x, y)`
  converts surface pixels to a cell.
- `SessionConfig::link_rules: Arc<LinkRules>`: `LinkRules::with_defaults(extra)` puts
  configured `LinkRule { name, regex, action }` rules first; `LinkAction` is `Url`,
  `Email`, `File`, `Template(url)` (`$0` the match, `$1`... its groups, e.g. issue
  numbers to a tracker URL) or `Select`. `session.set_link_rules` swaps them on reload.

## Shell integration and program status

With shell integration (OSC 133 `A`/`B`/`C`/`D`, as iTerm2, kitty, Ghostty and WezTerm
scripts send) the core knows where prompts, commands and their output are:

- Prompt rows carry an `OverlayKind::PromptMark { success }` overlay (`None` while the
  command runs, then whether it exited 0). `scroll_to_prompt:-1/1` jump between prompts.
  The marks and the jumps use only the prompts of the active screen (normal or alternate).
  In an agent pane that draws on the whole screen, the jumps go to the messages of the user:
  the core turns the mouse wheel for the program and reads its screen (`message_jump.rs`),
  until a message is at the top, or the user scrolls, clicks or types. When the agent prints
  its conversation on the normal screen, the core finds the messages in the scrollback.
  The workspace hides prompt mark overlays while a pane is an agent pane (some agent
  programs draw their interface on the normal screen), and restores them when it ends.
- `Event::Semantic(mark)` passes every mark on.
- `Event::CommandFinished { exit_code, duration, command_line }` follows `D`: `duration`
  runs from `C`, `command_line` is the text between the end of the prompt (`B`) and the
  output (soft wraps joined; `None` without `B`).
- Long commands are announced: a command that ran at least
  `SessionConfig::notify_long_commands` (config `notifications.long_command_seconds`, 0
  turns it off) also posts an `Event::Notification { title: command line, body: "Failed
  with exit status 2 after 2 min 13 s" }`, with `notify_only_unfocused` (config
  `notifications.only_when_unfocused`) only while the pane has no keyboard focus
  (`Session::focus`). Frontends show `Notification` events and need no timing of their
  own. `Session::set_command_notifications` changes it on reload.
- `session.select_command_output(Some(cell))` selects the output of the command at a cell,
  `None` (and the `select_last_output` action) the last command's.
- `session.has_last_command()` and `session.last_command_text()` (and the
  `copy_last_command` action) read the last executed command's prompt, command line and
  output together without changing the selection.

Programs report their own state, the "which pane waits for me" of agent workflows:

- OSC 7501, the Program Status Protocol (revision 0.4): records with `state` (`idle`,
  `working`, `done`, `blocked` with a `kind`: `permission`, `question`, `auth`, `error`),
  `progress`, `app`, `title`, `msg`, and `id` paths for several records. Reports are
  validated as the specification says (limits, base64, no control characters) and feature
  detection (`OSC 7501 ; ?`) is answered. `working`, `blocked` and `idle` end at the next
  prompt or when the program exits. `done` stays until the user goes to
  the pane, acts in it or leaves it (see [Agents list](#agents-list)). `error`
  stays until the user types in the pane.
- `session.report_status(ProgramStatusReport::new(state, kind, app, msg)?)` gives a report
  that does not come from the terminal (`pytty report`, for a hook of an agent program).
  `ProgramStatusReport::new` has the checks of an OSC 7501 report, with `msg` as plain
  text, and gives an error that names the field that is not valid. The report replaces
  the root record, and the same end rules apply.
- OSC 21337, iTerm2's session status: `status` (a label), `indicator` (dot colour),
  `status-color`, `detail`.
- OSC 9;4 progress, also as `Event::Progress`.

`Event::StatusChanged(PaneStatus)` carries the whole state after every change (only the
latest is queued); `session.status()` reads it. `PaneStatus { records: Vec<ProgramRecord {
id, state, kind, progress, app, title, msg }>, label, label_color, indicator, detail,
progress }`, root record first; a record without `app` takes its nearest ancestor's.
`status.attention()` is the record that needs the user most (blocked, then error, done,
working, idle): what a tab indicator or the [activity list](#activity-list) shows. OSC 9 and OSC 777
notifications stay `Event::Notification`.

## Session restore

The workspace can be saved on quit and opened again at the next launch, kept apart from the
config in the state directory (`default_state_dir()`: `$XDG_STATE_HOME/pytty`, by default
`~/.local/state/pytty`, on macOS and Linux; `%LOCALAPPDATA%\pytty` on Windows):

```rust
// launch: the last session when `[restore] enabled` (default on)
let restored = ws.restore_on_launch()?;
if restored.is_empty() { ws.open_window(None)?; }
for window in restored {
    /* WindowOpened follows; place it at ws.window_frame(window), then show it as
       ws.window_state(window) says (Normal, Maximized, Fullscreen). Linux asks
       ws.window_opening(window) instead (see "Window places") */
}
ws.finish_startup()?; // once the initial windows and the scripting server are ready
// whenever a window moves or resizes while it is shown normally (Linux reports it with
// ws.report_window_place instead, see "Window places")
ws.set_window_frame(window, WindowFrame { x, y, width, height });
// whenever it is maximized, made full screen or shown normally again
ws.set_window_state(window, WindowState::Maximized);
// the hotkey window is never saved; open it with `hotkey.profile` (also for its new tabs)
let hotkey = ws.open_hotkey_window()?; // or ws.set_hotkey_window(window) for one made before
// the desktop asks several windows to close at once (GNOME dock "Quit", Windows taskbar
// "Close all windows"): every open window at once is a quit, else each one closes
ws.close_windows(&[first, second])?;
// quit, and when the app ends because its last window closed: with each terminal's screen
// and scrollback when `[restore] contents` (default off); with restore off, a saved
// session is removed instead
ws.save_on_quit()?;
```

`save_session(dir, contents)` and `restore_session(dir)` do the same for any directory,
regardless of `restore.enabled`. Saving checks `restore.skip` against the foreground
program before recording a pane or capturing its contents.

Which windows are saved:

- Every open window, except the hotkey window and windows with only tmux tabs.
- With none of them open: the last window that `close_window` closed (the close button,
  Close Window, also after `confirm_close`). `close_window` keeps it, with its contents,
  just before its sessions hang up; the open windows replace it, and a window that ends
  through `close_pane` (`exit`, Close Tab) forgets it. This is for Linux and Windows,
  where the app ends with its last window: call `save_on_quit()` after that window closed.
  On macOS the app stays open, so nothing is kept and only the windows open at quit are
  saved.
- A cancelled close (`confirm_close(id, false)`) changes nothing.
- `close_windows(windows)` tells "the user closed a window" from "the desktop quits the
  app": some desktops quit an app by asking each of its windows to close. Give it the
  close requests that arrive together. When they are every open saved window, and more than
  one, it performs `quit` (one `ConfirmClose` for all running programs, then `Quit`, and all
  windows are saved); otherwise it performs `close_window` on each one. Closing the last
  window (every open window, the hotkey window included) is a `quit` too where the app
  ends with it (not on macOS) and quitting keeps programs (`[restore] processes` with a
  daemon, not after `end_programs_on_quit()`): its programs run on and come back, and
  `quit` asks only about the ones it ends.

- `session.toml` holds the windows in the order of their focus (`set_window_focused`: the
  window that had the focus last is the last one, windows that never had it come first; a
  restore opens them in this order, so the stack order comes back on each desktop), each
  with its home place (normal frame, state and screen, and the workspace, `all_workspaces`
  and `minimized` where the desktop gives them), the temporary place, font size, active
  tab (see "Window places"), their
  tabs (title, zoom: `zoomed`, and `zoom_levels`, the number of splits from the focused
  pane up to the zoom root) and each tab's split tree in pre-order with every pane's directory
  (`working_directory()`), profile, focus, and (when `restore.commands` is on) its saved
  command, executable fallback, and non-ephemeral environment diff (see "Command and
  environment restore"). Restored panes restart their saved command and environment when
  their daemon process is gone, or their profile's shell in that directory.
- `session.toml` keeps the tabs of all spaces of a window in one flat list (ADR 0030):
  `[[windows.tabs]]`, space by space, and `active_tab` of the window is the index of the
  tab on screen in that list. The spaces are added keys: `[[windows.spaces]]` (`name`, and
  `active_tab` among the tabs of the space), `space` in each tab (an index of the spaces),
  `active_space`, `sidebar` (`true` or `false`: the sidebar is shown or hidden whatever
  the number of spaces), `sidebar_width` (the width that the user set; a restore puts a
  width out of the limits back in them), `sidebar_split` (the divider that the user
  set, in parts of 1000; a restore puts a share out of the limits back in them) and
  `agents_sort` (`"spaces"` or `"priority"`: the order of the agents list that the user
  chose in the window). `profile` of a window is the profile of its new tabs
  (`window_profile`). The keys are absent when they are zero or none, and a window with
  one space that has no name has no `spaces`: its file has the form of a file from before
  the spaces. A file with no `spaces` restores as one space. A frontend that does not
  show spaces (`set_shows_spaces`) also gets all tabs of a window in one space, and its
  next save has no spaces. An older pytty ignores the added keys: it opens all tabs of a
  window in one list and loses the spaces at its next save. A space with no saved tab
  (only tabs of tmux, or only panes that `restore.skip` names) is not in the file.
- With contents, each pane's terminal is saved as an engine snapshot (`pane-N.snapshot`)
  and restored above the new shell: screen and scrollback as they were, the modes the old
  program set back to defaults (alternate screen left, no mouse reporting or bracketed
  paste, plain keys). The snapshot format carries no compatibility guarantee across engine
  versions; one that does not decode is left out. Saving without contents removes old
  snapshots.
- A missing, unreadable or incompatible (other `version`) file restores nothing.
- `Session::snapshot()` and `Session::spawn_restored(config, wakeup, snapshot)` do the same
  for a single session.

### Window places

Where pytty can place its windows (GNOME on Wayland with pytty's GNOME Shell extension), a
terminal window has two saved places, each a `window_placement::WindowPlace` (a screen or
none, the frame of the normal state, a state; and from the extension the index of its
`workspace`, `all_workspaces` and `minimized`, which are absent elsewhere): its home place, where it belongs, and its
temporary place, where it was while its home screen was not connected. With a screen
(`WindowScreen`: connector, EDID vendor, product and serial, origin and size in the
arrangement in logical pixels, scale), the position of the frame is from the top left
corner of that screen. `set_window_frame`, `set_window_state`, `window_frame` and
`window_state` read and write the home place: macOS and Windows use only them, so their
home place never has a screen. The rules are pure functions in `window_placement`; the
workspace keeps the places, the connected screens and the targets. No C ABI function yet
(ADR 0010).

```rust
// the connected screens: from the extension after its greeting, after each change of the
// monitors and after each change of a work area, also when the list is the same; without
// it, the toolkit's monitors. Returns each window that waits for a target, with it.
let targets: Vec<(WindowId, WindowTarget)> = ws.set_screens(screens);
// at launch, before the windows open: when the extension was not there in the run before,
// and at each launch on a desktop where no extension can place windows
ws.forget_screens();
// a window opens: where (size and state; screen and position for the extension)
let place = ws.window_opening(window).unwrap();
// ... or the extension places it: the same place, and the window waits for it as its target
let target: WindowTarget = ws.wait_for_target(window).unwrap(); // target.place, target.stack
ws.cancel_window_target(window); // shown before the extension had the target
let target = ws.window_target(window); // what the extension has to do with the window
// a change of a window, from the extension or the toolkit
ws.report_window_place(window, PlaceReport::Shell {
    connector, state, frame, placed, workspace, all_workspaces, minimized,
});
ws.report_window_place(window, PlaceReport::Size { width, height });
ws.report_window_place(window, PlaceReport::State(state));
ws.report_window_place(window, PlaceReport::Minimized(minimized)); // a toolkit that knows
let (home, away) = (ws.window_home(window), ws.window_away(window));
```

- Opening: the home place when its screen is connected, else the temporary place when its
  screen is connected, else `WindowPlace::default()` (the default size in the normal
  state, no screen). A home place without a screen (a new window, a file of an older
  pytty, a window that was never placed) is the opening as it is: its size and state. A
  place with a screen names the connected screen with its present connector, and the
  window goes to the position of the frame on it. A place without a screen opens on the
  screen with the pointer, centred with a cascade, with the size of its frame, or with
  `window.columns` x `window.rows` when it has no frame. Each frame is fitted into the
  work area of its screen.
- A `WindowTarget` is a place and, for a restored window that opens, its `Stack`: its
  `order` in the file (from 0) and `focus` for the last window, which had the focus last.
  The extension raises the restored windows of a workspace from the smallest order and
  activates the `focus` window. Only the target of an opening has the workspace,
  `all_workspaces` and `minimized` of the place; a target of a window that shows (its home
  place at a list of screens) has none of them, so the window keeps its workspace and its
  minimized state.
- Targets live in the core, one at most for each window; a frontend reads them with
  `window_target` and does not keep its own. `wait_for_target` adds one (the opening of a
  window that the extension places), `set_screens` replaces or cancels each one, and a
  report with `placed` (the extension's confirmation) or `cancel_window_target` ends one.
  At a list of screens, a window that waits for its opening gets the opening on the new
  screens; every other terminal window gets its home place when its home screen is
  connected (also when it is there already: the extension confirms at once) and no target
  when it is not. The hotkey window never gets one. A frontend that has no extension
  ignores the targets that `set_screens` returns: only reports of the extension look at
  them.
- `report_window_place` files a report. A report of the toolkit (`Size`, `State`,
  `Minimized`) changes only a home place without a screen, and a size keeps the position.
  A report of the extension sets the workspace, `all_workspaces` and `minimized` of the
  place that it changes (none and false from an extension older than these keys). A report
  of the extension (`Shell`: the connector of the window's screen, its state, the frame in the
  normal state from the top left corner of that screen; a window that GNOME tiled is
  `Normal` with no frame) follows the first rule that applies:
  1. The window waits for a target and the report is not its confirmation: nothing.
  2. A confirmation, and the home screen is connected: only the workspace,
     `all_workspaces` and `minimized` of the home place (the user can change them while
     the target is in work; GNOME 46 sends the screens again when a workspace comes). A
     frame that the extension made smaller to fit a work area never becomes the home place.
  3. A confirmation, and the home screen is not connected: the temporary place.
  4. The home place has no screen: the home place.
  5. The home screen is connected: the home place, also on another screen, which is the
     home screen from then on.
  6. The home screen is not connected: the temporary place.

  A report on a connector that is not in the last list changes no place; a confirmation
  still ends the target. A report without a frame keeps the frame of the place.
- A screen is connected when `window_placement::find_screen` finds it in the last list:
  the screens with the same EDID vendor and product (any connector), or without them the
  same connector and size; of several equal monitors the one with the same serial, the
  same origin, the same connector, or the first.
- `window_placement::fit` and `window_placement::centred` (with a cascade of
  `CASCADE_STEP`) are the two rules that need the work area, which only the extension
  knows. The extension has a JavaScript copy, checked against the shared cases in
  `crates/pytty-core/src/window_placement/cases.json`.
- In `session.toml` the home screen is `[windows.screen]` and the temporary place is
  `[windows.away]` with its own `frame` and `screen`. An older pytty ignores the two tables
  and restores the size and the state of the home place. The keys `workspace`,
  `all_workspaces` and `minimized` of a window (and of `[windows.away]`) are absent when
  they are none or false; an older pytty ignores them. `forget_screens` also forgets the
  workspace and `all_workspaces`, and keeps `minimized`. A restore applies the saved
  workspace only when the file has the restart flag (ADR 0028): after a quit GNOME can
  remove an empty workspace and renumber the later ones, so the window opens on the
  workspace in use. `all_workspaces`, `minimized` and the order apply at each launch. With
  `restore.window_frame = "default"` a restored window opens on the workspace in use, not
  on all workspaces, and keeps `minimized`; after a relaunch it gets its workspace.

### Programs that outlive the app

With `[restore] processes` (default on, macOS and Linux) the programs themselves come back,
not new shells: panes run as sessions of the daemon `pytty-ptyd`
([architecture](architecture.md#the-pty-daemon)) instead of as children of the app.

```rust
// once, before the first window: where the daemon is installed (None: programs end with
// the app, as on Windows and in a development build without it)
if let Some(program) = Workspace::find_process_daemon() {
    ws.enable_process_daemon(program);
}
```

- `find_process_daemon()` looks at `PYTTY_PTYD`, then for `pytty-ptyd` next to the app's
  executable, in `../Helpers` (a macOS bundle) and in `../libexec` (Linux packages).
  `enable_process_daemon_in(program, dir)` names the state directory itself. Inside a
  Flatpak sandbox it is `/app/libexec/pytty-host-agent`, which `pytty-pty` starts on the
  host in its daemon mode.
- The daemon is started when the first pane needs it. When it cannot be reached (logged,
  retried after 30 s) panes run as children of the app.
- `save_on_quit()` leaves the program of every saved pane running: `Session::detach()` stops
  the pane's reader, gives the daemon the terminal's snapshot (kept in memory there, whatever
  `restore.contents` says) and returns the session id, which `session.toml` records as the
  pane's `process`. Programs of panes that are not saved (`restore.skip`, tmux) are hung up.
  The workspace is finished afterwards: call it once, on the way out.
- `restore_on_launch()` attaches each saved pane to its session when the daemon still has
  it (`Session::attach(config, wakeup, id)`: the snapshot, then what the program wrote
  meanwhile, then live output). The snapshot keeps the screen and the modes of the program
  (`Vt::resume`): a program on the alternate screen stays there, and its mouse reporting,
  bracketed paste and keyboard modes stay on. The grid keeps the size the program has. The
  pane adds the timestamp column only when the program is not on the alternate screen.
  Other panes start a new shell as before. Sessions of the daemon that no saved pane names
  (the app crashed, or the saved session was lost) are shown as new tabs: nothing runs on
  unseen. After a crash there is no snapshot, and a snapshot from another engine version
  does not decode. Then the screen and the modes of the program come back from the last
  report of the app to the daemon (`child.report_modes`), but not the contents: the
  program gets a size change and back (SIGWINCH) to repaint.
- With `processes` off (or `enabled` off), sessions a previous run left in the daemon are
  hung up at launch.
- `quit` asks (`ConfirmClose`) only about the programs that quitting ends, so with every
  busy pane in the daemon it asks nothing. `quit_and_end_programs`
  (`Action::QuitAndEndPrograms`) quits and ends them all, and asks about every busy pane;
  `end_programs_on_quit()` makes the next quit do that without asking (scripted test runs).
  That quit also saves no command for the next launch to start again: see "Command and
  environment restore".
- `session.daemon_session()` tells whether a pane's program would be left running.
- `restore_on_launch()` first asks the daemon to replace itself with the daemon file of
  this build (`Daemon::upgrade`, ADR 0023), before the first attach, and logs the result:
  `current`, replaced (same pid, connected again), or why not (an older daemon, another
  client).

### Relaunch to Update

A package manager or an app store can replace the files of pytty while it runs. The core
sees this and tells the frontend, which shows a row with the button "Relaunch to Update"
in each terminal window. Not on Windows: there setup does not replace a running pytty.

```rust
// once, at start, after enable_process_daemon
ws.watch_installed_build(pytty_version::VERSION);
// when the app becomes active (optional): look now, without the wait of 10 s
ws.check_installed_build();
```

- A thread of the core looks one time each minute. The sign of a new build is a new file
  (another inode) at the path of the app's executable or of the daemon, or in a Flatpak
  the file `/app/.updated`. The core waits until the files stay the same for 10 s, then
  reads the `build-info` file of the installed build ([building](building.md#version)):
  `../share/pytty/build-info` from the executable (`../Resources/build-info` in a macOS
  bundle), or in a Flatpak the file of the installed deployment on the host, through
  `flatpak-spawn --host`.
- When the running build is a release, an installed release is newer when its semver
  precedence is higher. An installed development build is newer too, except the tree of
  the tag of the running release with changes (`v<a>-0-g<commit>-dirty`). A running
  development build sees each new build as newer. A build without `build-info` is newer.
  The rule is `update::notice_due`.
- The result comes as `WorkspaceEvent::UpdateInstalled` from `poll_events`, one time for
  each newer build, and also when the row or the menu item must go: the installed build is
  not newer any more. `update_notice()` gives the row: `text`, `version`, and the labels in
  `UpdateNotice::RELAUNCH`, `DISMISS` and `DECLINE` (the check box "Do not show again for
  this version"). The text tells if the programs in the panes keep running.
- `dismiss_update_notice(never_again)` hides the row in every window for this run. With
  `never_again` the build is declined: the state file `update-declined` (in the state
  directory, `write_state`) keeps its version, or "version build" for a build that is not
  a release, and its row never comes again. The row of the next build comes.
- `update_waits()` stays true after a dismiss: the menu item Relaunch to Update stays.

The button of the row and the menu item run `relaunch_to_update` (`Action::RelaunchToUpdate`):
the quit path with these differences.

- It asks (`ConfirmClose`, heading "Relaunch to Update?") only about the programs that the
  relaunch ends: the panes of `restore.skip`, and every pane without a daemon. The programs
  of the hotkey window stay too.
- Then it looks at the installed files again. When they changed after the notice (a
  package manager works now), it does not quit: the row goes (`UpdateInstalled`), and it
  comes again when the files stay the same for 10 s.
- `save_on_quit()` writes `restart = true` in `session.toml`, also with `[restore] enabled`
  off, and the hotkey window as the table `hotkey`, with `shown` from
  `set_hotkey_window_shown(shown)`: call it when the hotkey window shows and hides.
- `restarting()` is true after the action. The frontend reads it after its normal shutdown
  and starts the new build: on Linux an `execv` of the same program with
  `PYTTY_RESTARTED=1` in the environment; in a Flatpak the `Spawn` of the portal
  `org.freedesktop.portal.Flatpak` with flag 2 (the latest version) after `ui::run()`
  returned; on macOS a helper that opens the bundle when the app is gone.
- The next launch (`restore_on_launch()`, `restarted()` is true) restores the windows with
  their last frames and their workspaces, also with `window_frame = "default"` or
  `[restore] enabled` off. With
  `enabled` off it then removes the file, so the restart comes back one time only. The first
  checkpoint writes the file again without the flag and the hotkey window. An older pytty
  ignores both keys.
- The hotkey window comes back with its programs and its screens, but with no
  `WindowOpened`: it waits for the hotkey. `open_hotkey_window()` gives it, with its
  `WindowOpened`, at the first press; later presses make a new one as before. Until then
  `waiting_hotkey_window()` gives its id (a script that activates it opens it). When it was on
  the screen at the restart, `hotkey_was_shown()` is true after the restore: show it as the
  hotkey does. It waits also when `hotkey.shortcut` is empty: a desktop shortcut that runs
  the toggle command (Sway `bindsym`), the desktop action, the scripting request
  `ToggleHotkeyWindow` and the action `toggle_hotkey_window` show it. When a press of the
  hotkey before the restore opened a hotkey window, its programs become tabs of the first
  window: the frontend has that one. A quit before the first
  press ends its programs, as for each hotkey window.

The C ABI: `PYTTY_EVENT_KIND_UPDATE_INSTALLED`, `pytty_app_watch_installed_build`,
`pytty_app_check_installed_build`, `pytty_app_update_notice` (a `PyTTYUpdateNotice` to a
callback, no call when there is no row), `pytty_app_dismiss_update_notice`,
`pytty_app_update_waits`, `pytty_app_restarting`, `pytty_app_restarted`,
`pytty_app_set_hotkey_window_shown`, `pytty_app_hotkey_was_shown`,
`pytty_app_waiting_hotkey_window` (0: none), and `PYTTY_CLOSE_ACTION_RELAUNCH_TO_UPDATE` in a
`PyTTYCloseRequest`. The minimized state and Space / workspace of a window:
`pytty_app_set_window_minimized` (`PlaceReport::Minimized`), `pytty_app_window_minimized`,
`pytty_app_set_window_workspace` (`PlaceReport::Workspace`), and `pytty_app_window_workspace`
(the home place; workspace applies only after a relaunch, ADR 0028).

### Command and environment restore

When `restore.commands` is enabled (the default), pytty saves how each pane and its running
foreground program were started (`argv`, executable path, and environment changes relative
to the host baseline) in the private `session.toml` state file, both on quit and in debounced
background checkpoints while running. Frontends need nothing extra.

- **Explicit launch specs.** `SpawnOptions` carries `command`, `env`, and `env_remove`
  (also exposed via IPC `Spawn` and CLI `--env KEY=VALUE` / `--unset KEY`). Panes started
  with a custom command or custom environment remember those pre-shell-integration launch
  values so restoring never drops them back to a bare login shell with default environment.
- **Live process inspection.** For interactive shell panes with a foreground child running,
  pytty reads the foreground process's `argv`, executable path, and environment from the OS
  (`PtyMaster::process_command`: Linux `/proc/<pid>/{cmdline,environ,exe}`, via
  `pytty-host-agent` / `pytty-ptyd` protocol 1.6 in Flatpak; macOS `sysctl KERN_PROCARGS2`;
  Windows PEB `RTL_USER_PROCESS_PARAMETERS`). Ephemeral boot/session/terminal variables
  (`WAYLAND_DISPLAY`, `DISPLAY`, `DBUS_SESSION_BUS_ADDRESS`, `SSH_AUTH_SOCK`,
  `XDG_RUNTIME_DIR`, `PYTTY_*`, `SHLVL`, `PWD`, etc.) are omitted so restored panes inherit
  fresh desktop session sockets while keeping per-pane variables like `CLAUDE_CONFIG_DIR`,
  `XDG_CONFIG_HOME`, `HOME`, `PATH`, and `VIRTUAL_ENV`.
- **Explicit restore overrides.** Stateful programs (or external hooks) whose resume
  command differs from their initial `argv` can call `Workspace::set_pane_restore_command`
  (IPC `set-restore-command` / CLI `pytty set-restore-command [--pid PID] -- <argv...>`)
  to override the saved `command` for a pane while keeping its captured `cwd` and
  environment diff. When `pid` is given, the override applies only while that process is
  still the pane's live root or foreground process (and is preserved across `pytty-ptyd`
  re-attaches until the process ends; after a fresh respawn, the stale pre-reboot override
  is dropped because the respawned process already carries the saved `argv`).
- **Background live checkpoints.** Live checkpointing snapshots layout metadata and clones
  each pane's `Arc<Session>` on the UI thread, then queries live processes off the UI thread
  on the `session-checkpoint` worker with a 500 ms deadline.
- **Safety and fallback.** Foreground commands whose basename matches `restore.skip_commands`
  (destructive, one-shot, or privilege-escalation tools) are not restarted; panes explicitly
  launched with a custom command still come back. When a restored foreground command cannot
  start or later exits, the pane falls back to its usual shell (with its saved launch
  environment and directory).
- **Ended programs stay ended.** After `quit_and_end_programs` (`end_programs_on_quit()`),
  each pane saves only its launch environment, and its launch command when that is a
  shell: no foreground command, custom command or `set-restore-command` override. The next
  launch starts the shells.

## Inline images

Programs can show images with any of the three common protocols. Frames carry them as
`Frame::images` (placements), `new_images` (pixels the renderer does not have yet) and
`dropped_images` (uploads to free); see [rendering.md](rendering.md) for how they are drawn.

| Protocol | Sequences | What pytty does |
|---|---|---|
| kitty graphics | `ESC _ G ... ESC \` | The engine's implementation: transmission (direct, file, temporary file, shared memory; PNG, RGB, RGBA, gray, zlib), placement at the cursor or relative to another, deletion, queries, `z`, source rectangles, `c`/`r` scaling, sub-cell offsets. |
| iTerm2 files | `OSC 1337 ; File=args : base64 ST`, or `MultipartFile=args`, `FilePart=base64`..., `FileEnd` | `inline=1` shows PNG, JPEG, GIF (first frame), WebP, BMP, TIFF and ICO. `width`/`height` in cells, `Npx`, `N%` of the grid or `auto`; given both ways with `preserveAspectRatio` (default) the image fits inside that box. Too wide for the rest of the row, it is scaled down to fit. The cursor ends right of the image on its last row, as in iTerm2. `inline=0` (`it2dl`) sends `Event::Download { name, data }`: ask before saving it. |
| sixel | `DCS P1;P2;P3 q ... ST` | Square pixels, `P2=1` keeps undrawn pixels transparent. The screen scrolls far enough to show the whole image and the cursor ends on the row of the last sixel band at the image's left edge (VT340). DA1 reports sixel support (feature 4); XTSMGRAPHICS answers 256 colour registers and the screen's size in pixels (at most 10000 a side). |

- All three live in the engine's kitty image storage, one per screen (primary and
  alternate). A placement is pinned to its rows: it scrolls with the text, keeps its
  place through reflow on resize (and its pixel size; kitty placements scaled with `c`/`r`
  follow the cell size), is cleared with the screen (ED 2) and leaves with the scrollback.
- Memory: `SessionConfig::image_memory` bytes per screen (default
  `DEFAULT_IMAGE_MEMORY`, 320 MiB, as kitty and Ghostty); when it runs out the oldest
  images go. `Session::set_image_memory(bytes)` changes it on reload. 0 turns inline images
  off: kitty commands are refused, files and sixel data ignored, DA1 stops reporting sixel.
- iTerm2 and sixel images are drawn under text (`z = -1`), as text written over them in
  those protocols replaces the image, and a new one deletes the earlier iTerm2 or sixel
  images it overlaps (a sixel animation drawn in place, a preview redrawn).
- The PTY reader decodes iTerm2 files and sixel data without holding the terminal lock:
  `Vt::feed_until` stops after the sequence (`Stop::Image`), `InlineImage::prepare()` decodes and
  scales (downscaling with Lanczos3 to the drawn size, which also keeps less in memory;
  larger than natural size is left to the renderer, over whole cells), and
  `Vt::place_image` hands the pixels to the engine as a kitty image and moves the cursor.
  `Vt::feed` does all three in one call. Sources up to 20000 pixels a side decode, and
  decoding may allocate at most the image budget; stored images are at most 10000 pixels
  a side.
- Frames list the visible placements bottom to top (`z`, then older first), with
  `offset`, `size` and `source` in the cell grid's device pixels. An image's id identifies
  its pixels for the whole process: changed pixels (a kitty retransmission, the next
  animation frame) get a new id and the old one is dropped. Pixels are sent the first time
  an image is on screen; uploads are dropped when an image has no placement left, and
  beyond 128 MiB of uploads per pane the ones off screen are dropped (and sent again when
  they come back). A new `Frame` (a new renderer) gets every visible image again.
- Not yet: kitty Unicode placeholders (`U=1`) and animation playback, animated GIFs (the
  first frame shows), sixel display mode (DECSDM). Text written
  over an image does not erase it; programs that need that use kitty deletion or clear the
  screen. Whether image sequences from Windows console programs get through ConPTY is not
  tested yet.

## tmux integration

Run `tmux -CC` in a pane, locally or over ssh (`ssh host -t tmux -CC new -A -s main`), and
tmux's windows open as the tabs of a new window, its panes as splits, each with its history
and screen as tmux has them. The pane that ran it (the gateway) shows a note and takes no
typing; Esc in it detaches. Frontends need nothing new: the window arrives as
`WindowOpened` with its tabs like any other.

- tmux owns the layout: tabs and splits follow its `%layout-change`, `%window-add`,
  `%window-close` and `%window-renamed` (tab titles; with tmux 3.2 and later a
  `refresh-client -B` subscription keeps tmux renaming windows after their programs within
  a second). The selected tab and focused pane follow tmux's, and focusing a pane here makes
  it tmux's active pane and window. A zoomed tmux window shows as a zoomed tab.
- Actions on a tmux pane are asked of tmux: `new_tab` (`new-window`), `split:*`
  (`split-window`), `close_pane` (`kill-pane`), `close_tab` (`kill-window`),
  `resize_pane:*`, `equalize_panes` and `toggle_zoom` (`resize-pane -Z`;
  `zoom_pane_group` is disabled, because tmux zooms one pane only); a divider drag
  (`set_split_ratio`) resizes the panes before it (`resize-pane -x/-y`), and renaming a tab
  renames its window. `close_window`, closing the window natively
  (`Workspace::close_window`) and closing the gateway pane detach; tmux keeps running.
  `close_space` detaches a client that has all its tabs in the space, and for another
  client it kills the tmux windows of the space. (A
  control client that is hung up instead can leave the tmux server stuck reading its
  terminal; the gateway is hung up only if it is still there 3 s after `detach-client`.)
- Typing, pastes and mouse and focus reports reach the program through `send-keys` (raw
  bytes with `-H` on tmux 3.0a and later). tmux answers its programs' queries itself, and
  takes the screen-style window names (`ESC k` name `ESC \`) programs send it, which never
  reach the pane as text.
- Sizes: tmux decides each pane's grid. On attaching, pytty asks for the size new windows
  have here (`[window] columns` and `rows`), so the window opens at it. `Session::resize`
  on a tmux pane records the room its view has and takes the cell metrics; the workspace
  asks tmux to make the selected tmux tab that big (`refresh-client -C`, borders counted, its
  status line learned from the layouts it gets back), and the panes take the sizes of the
  layout tmux sends. A view and its grid can differ by a cell, unless the frontend lays a
  tmux tab out from `Workspace::tmux_cells(tab) -> Option<TmuxCells { cols, rows, panes:
  Vec<(PaneId, CellRect)> }>`: each pane's cells as tmux has them, with one-cell borders
  between them (draw the dividers there; dragging them still works through
  `set_split_ratio`). Then views and tmux's panes match exactly and no resize follows a
  split.
- Flow control (tmux 3.2 and later): `pause-after=10`. A pane pytty falls ten seconds
  behind is paused by tmux (`%pause`); pytty then shows what the pane shows now and lets
  its output go on, skipping what came meanwhile.
- tmux panes have no local process: `Session::child_pid()` is 0, `foreground_process()`
  `None`, and they are left out of saved sessions.
- Not yet: tmux's copy mode, per-window sizes, and reconnecting when the gateway's
  connection drops.

## Broadcast input

As iTerm2's Broadcast Input: what is typed or pasted in a pane of a window's broadcast
group goes to every pane of the group, each encoding keys for its own program (cursor key
modes, kitty keyboard protocol). A pane outside the group types only into itself.
Shortcuts run once, on their own pane; mouse input and scripted text (`pytty send-text`)
go only to the pane they address, and tmux gateways get no broadcast input.

```rust
ws.perform(Action::BroadcastToggle, pane)?;  // the actions toggle
ws.broadcast(window) -> Option<&Broadcast>
// Window { pinned } | Tabs { tabs: Vec<TabId>, pinned } | Panes(Vec<PaneId>)
// Broadcast::tab(tab): one tab, no pinned panes; Broadcast::WINDOW: all tabs and the pinned
ws.set_broadcast(window, Some(Broadcast::Panes(vec![a, b]))) -> bool
ws.set_broadcast_all(true) -> bool           // every pane of every window, over the groups
ws.set_broadcast_source(Some(pane)) -> bool  // only `pane` sends to its group
ws.broadcast_all() -> bool, ws.broadcast_source() -> Option<PaneId>
ws.is_broadcasting(pane) -> bool             // in a group (Frame::broadcast)
ws.broadcast_choices(pane) -> Vec<Option<ActionInfo>>  // the chooser's rows; None: separator
```

A window's group is a set of its tabs (`Tabs`, or all of them: `Window`), each with or
without the window's pinned panes (`pinned`), or a set of chosen panes (`Panes`). A pinned
pane belongs to no tab, so a group of tabs reaches it only with `pinned`; it then types
into the pinned panes and the tab on screen (when that tab is in the group).

- `broadcast_toggle` (the shortcut): in a pane that is in no group, the panes of its tab
  type together: `Broadcast::tab(tab)`, so no other tab and no pinned pane gets anything.
  In a pane that is in a group (of any kind, all windows included) it does what
  `broadcast_off` does. In a pinned pane it starts the tab on screen with the pinned
  panes, or the pane would be left out of its own group. Held down, the shortcut asks for
  the chooser, see below.
- `broadcast_other_tabs`: the other tabs of the window join the group (`Tabs` becomes
  `Window`) or leave it to the pane's tab; without a group it starts all tabs. The pinned
  panes stay as they are.
- `broadcast_pinned`: the pinned panes join the group of tabs or leave it; without one it
  starts the pane's tab with them. Disabled when the window has no pinned panes (unless
  they are in the group, to take them out).
- `broadcast_all`: every pane of every window types together, also in windows, tabs and
  splits opened later. It goes over the windows' own groups, which apply again when it is
  turned off.
- `broadcast_window`: every pane of the window, pinned panes too (`Broadcast::WINDOW`),
  also tabs and splits opened later.
- `broadcast_tab`: every pane of the pane's tab. Each tab toggled on is a group of its own:
  typing in one tab reaches only that tab's panes. A wider group narrows to the tab,
  without the pinned panes.
- `broadcast_pane`: the pane in or out of a group of chosen panes. A window or tab group
  turns into its panes first, so "all but this one" is `broadcast_tab`, then
  `broadcast_pane` on the one. Started on a pane that is not focused (a context menu), the
  focused pane joins too.
- `broadcast_source`: the pane becomes its group's only sender (in a pane without a group,
  its tab's group starts too). Typing in the other panes of the group stays in each, so
  one can be fixed up by hand while the source keeps typing into all. Again on the source
  lets every pane send. One pane is the source at a time.
- `broadcast_off` ends what the pane's window takes part in: its group, all windows, a
  source in it. A window has one kind of group at a time; another kind replaces it.
- Pastes ask (`NeedsConfirmation`) when the text could run commands in any pane of the
  group, and go nowhere until `paste_unchecked`.
- Panes in the group have `Frame::broadcast` set, and pytty-render stripes them (as iTerm2
  does). Changes emit `LayoutChanged(window)`; check the menu items with
  `action_info(action, pane).checked`. Closed or moved-away panes and tabs leave the group,
  and a group with none left ends. A pane pinned out of a tab leaves the tab's group and
  one unpinned into a tab joins it; with `pinned` set the pinned panes are in it whichever
  they are. Groups are not saved with sessions (a restored window broadcasts nothing).

**The chooser.** Holding the shortcut of `broadcast_toggle` emits
`Ui { window, ui: AppUi::BroadcastChooser(pane) }`: show `ws.broadcast_choices(pane)` as a
native menu at the pane's cursor and perform the picked row's `id` on the pane
(`perform_id`). The core decides the rows, their titles and their state (`checked`: in
effect now, `enabled`); a frontend adds nothing of its own. The rows, top to bottom:
`broadcast_tab`, `broadcast_other_tabs`, `broadcast_pinned`, `broadcast_all`, a separator,
`broadcast_source`, a separator, `broadcast_off`. The two "also" rows are independent of
each other.

### Held shortcuts

A key repeat of a bound key performs the action again only when `Action::repeats()`:

| Repeats while held | Acts once per press |
|---|---|
| `focus_pane:*`, `focus_next_pane`, `focus_previous_pane`, `first_agent`, `resize_pane:*`, `move_tab:*`, `move_space:*`, `paste_selection`, `find_next`, `find_previous`, `scroll_line_*`, `scroll_page_*`, `scroll_to_prompt:*`, `send_prefix`, `increase_font_size`, `decrease_font_size` | everything else: `select_tab:*`, `next_tab`, `previous_tab`, `paste`, new and close (window, tab, pane), `split:*`, every toggle (`toggle_zoom`, `pin_pane`, `broadcast_*`, `copy_mode`, `toggle_timestamps`, `toggle_fullscreen`), `scroll_to_top`, `scroll_to_bottom`, `reset_font_size`, the windows an action opens (settings, palette, find) |

The rule: stepping within what is on screen repeats; a held key must not flip a toggle
back and forth, open a row of tabs, run through the tabs, paste again and again, or keep
selecting the tab that is selected. `key` swallows the
repeats of the second column (they count as used). Where the platform's menu bar runs
shortcuts itself (macOS), the frontend asks `key_held` before the menu sees a repeat and
drops the event on `true`, so the menu neither runs the action again nor highlights.

How a held `broadcast_toggle` is detected: by its first key repeat. The core has no timers,
and on macOS a key-up never reaches a view while Command is down, so "released after a
while" cannot be observed there; key repeats arrive on every platform, after the delay
the user set for key repeat in the system. The press toggles at once (a short press must
not wait for a timeout), the first repeat asks for the chooser and later repeats do
nothing. When the press turned broadcasting off, the first repeat brings back what it
ended (group, all windows, source) before asking: holding never turns broadcasting off,
it opens the chooser over the state that was (or over the tab's group the press started).
A repeat without a press of the toggle before it (the key came up in between) asks for
nothing.

## Copy mode

Selecting with the keyboard, as iTerm2's Copy Mode, tmux's copy mode and Alacritty's vi
mode: `copy_mode` (or `Session::enter_copy_mode`) puts a cursor at the terminal cursor, and
`Workspace::key` hands keys to it instead of the program (shortcuts still run). Its cursor
is the frame's `cursor` (a steady block; the program's cursor is hidden meanwhile, `None`
while scrolled out of view), its selection the usual one. The program keeps running; the
cursor stays on its text as output scrolls it.

| Keys | Do |
|---|---|
| `h` `j` `k` `l`, arrows | Move; `j` and `k` keep the column across shorter rows. Counts: `5j` |
| `w` `b` `e`, `W` `B` `E` | Next word, word start, word end (capitals: words between blanks); on to other lines |
| `0` `^` `$`, Home, End | Line start, first non-blank, last non-blank (soft-wrapped rows are one line) |
| `H` `M` `L` | Top, middle, bottom of the view |
| `gg` `G` | Oldest line of the history, the terminal cursor's line |
| Ctrl-U Ctrl-D, Ctrl-B Ctrl-F, Page Up/Down | Half a page, a page (the view scrolls along) |
| Ctrl-Y Ctrl-E | Scroll a row, the cursor stays in view |
| `[` `]` | Previous, next shell prompt (OSC 133) |
| `/` `?`, `n` `N` | `ShowFind { pane }` for the find bar; then its matches, older and newer |
| `v`, `V`, Ctrl-V | Select characters, lines, a block (again: stop selecting); `o` goes to the other end |
| `y`, Enter | Copy the selection (`CopyToClipboard`, on Linux also the primary selection) and end; Enter without one ends |
| Escape | Drop the selection, or end; `q` and Ctrl-C end |

Other keys are swallowed. Shortcuts come before copy mode. A key of the table does not
start a [key sequence](#key-sequences) while copy mode is on
(`pytty_vt::is_copy_mode_command`): with the prefix `ctrl+f`, Ctrl-F is a page down there.
Another first key of a sequence (Ctrl-G of `ctrl+g t`) starts the wait as usual, and so
does each first key in [navigation mode](#navigation-mode), which takes the keys before
copy mode. Send Prefix Key types nothing while the pane is in copy mode. Input that goes to
the program while copy mode is on (a key from the broadcast group, a reported mouse press)
does not clear the selection. Pasting ends copy mode, as does the program switching between
the normal and the alternate screen.
`Session::copy_mode()` tells whether it is on (also the `checked` state of the action);
`Vt::copy_mode_cursor()` gives its position.

## Timestamps

As iTerm2's View > Show Timestamps: pytty-vt notes when output went over each row of the
normal screen (not the alternate one), always, so turning timestamps on shows them for the
history too. Rows written in the same second share one tracked position, so this costs about
30 ns per PTY read whatever the output (`cargo run --release -p pytty-vt --example
feed_throughput`). Positions follow their rows as the history scrolls, is trimmed, cleared
or reflows; a row the cursor came back to (a progress bar, a redraw) takes the newer time.
Rows restored from a snapshot (`Vt::restore`, `Vt::resume`) have no time; output after the
restore has. When the snapshot is on the alternate screen (`Vt::resume`), the times start
when the program goes back to the primary screen, at the row of the cursor.

```rust
session.set_timestamps(true);                // the workspace sets it, see below
session.row_timestamps() -> Vec<(u16, String)>   // visible rows: (viewport row, local time)
vt.row_times() -> Vec<(u16, i64)>             // the same in unix seconds
config.timestamps(profile) -> bool            // the profile's `timestamps`, else terminal.timestamps
```

The workspace decides per pane: after `toggle_timestamps` in a pane, the toggled state until
the pane closes; else `Config::timestamps` for the pane's profile (`SessionConfig::timestamps`
when it starts). It applies a change at once: on a config reload (`set_config`, a file edit)
and when automatic switching changes the pane's profile.

While a pane shows them, the pane gives `pytty_frame::TIMESTAMP_COLUMNS` (10) columns at
its right to a timestamp column: the terminal grid is that much narrower, and the program
gets the normal size change (SIGWINCH) when they turn on or off. The column shows only on
the normal screen of a pane at least 20 columns wide that runs a program of its own: on the
alternate screen a full-screen program gets the whole width again, and the panes of tmux
windows (tmux control mode), whose size tmux decides, show no times. `fill_frame` applies
the change (the timestamps state, the switch of screens), so a pane that is not drawn
keeps its grid until it is.

The frames of such a pane carry the times in `Frame::timestamps`: a dimmed foreground, the
visible rows that have a time, and `repeat_mark` (`terminal.timestamp_repeat_mark`).
pytty-render draws each in the timestamp column, right-aligned and smaller than the
terminal text. A time that repeats the row above is left out: with `repeat_mark`, a ditto
mark shows in its place ([rendering.md](rendering.md#frame-contract-as-the-renderer-reads-it)).

Times read `14:03:59` today, `Mon 14:03` during the past week and `2026-10-12` before
(local time zone, jiff): at most `TIMESTAMP_MAX_CHARS` (10) characters, so they fit the
column.

## Rendering on another thread

Frames can be built on a display-link / vsync thread so rendering never waits for the UI
thread:

```rust
let handle: Arc<Session> = ws.session_handle(pane).unwrap();   // UI thread
// render thread, every refresh:
if handle.needs_render() {
    if handle.fill_frame(&mut frame)? { renderer.draw(&frame); }
}
```

- `fill_frame` holds the terminal lock only while it captures what changed (a copy of
  the dirty rows' state); resolving colours and building the frame happen without it, so
  the PTY reader keeps parsing. It shares no lock with input calls except a tiny
  focus/blink read, so key and mouse handling on the UI thread never wait for a render.
- `needs_render()` is set by anything visible (output, scrolling, selection, resize,
  focus, blink, theme) and cleared by `fill_frame`; it stays set during a synchronized
  output hold so the frame catches up when the hold ends or times out. `Notify::Pane` keeps
  working for frontends that render on the UI thread.
- Use one `Frame` per pane, filled from one thread at a time (dirty tracking is per
  session).
- When a pane closes, its session is hung up and stops notifying even if a render thread
  still holds the handle; the handle can keep drawing the last frame until dropped.

## Sessions and frames

A `Session` is one terminal: child process on a PTY, terminal state, and three threads
(blocking reader that parses under a short lock, writer draining a channel, child
waiter). It is `Send + Sync`; every method takes `&self`. The workspace creates them; use
`Session::spawn(SessionConfig, wakeup)` directly only for embedding a single terminal.

Scrollback memory is bounded by `SessionConfig::scrollback_bytes` (config
`terminal.scrollback_mb`, 64 MiB per session by default): beyond it the oldest history is
dropped. On top of that, one thread for the whole process compresses the scrollback of
sessions that have had no output for 10 seconds, a bounded step at a time with the
terminal handed to the reader and renderer in between; compressed history reads back
transparently (scrolling, search, selection), so it costs less memory for the same
history. Nothing is spilled to disk.

Sessions start with grapheme clustering (mode 2027) on (`SessionConfig::grapheme_clustering`):
an emoji ZWJ sequence, a flag or an emoji with VS16 takes one cell of its cluster width, as in
Ghostty, iTerm2 and ConPTY's grapheme mode. It stays on after resets; a program can turn it
off until the next one.

| Call | Does |
|---|---|
| `fill_frame(&mut Frame) -> Result<bool>` | Bring the pane's `Frame` up to date. Keep passing the same `Frame`: changed rows are rewritten and flagged `dirty`, the rest are untouched; `full_redraw` is set after resizes, scrolling, colour or theme changes. Colours are final (palette, bold-as-bright, inverse, faint, selection, minimum contrast). `cursor` is `None` when hidden or in the off blink phase; it is a hollow block while unfocused. `overlays` hold search matches and OSC 133 prompt marks (with exit status). `images`, `new_images` and `dropped_images` are the [inline images](#inline-images) (and the background image's pixels). `badge`, `flash` (the visual bell, fading over 200 ms; frames keep reporting a change and `needs_render()` stays set until it is back at 0), `background_image` and the `CursorGuide` overlay (`[terminal] cursor_guide`) are filled from the session's settings below; text under translucent fills keeps its minimum contrast against what the fill leaves (`Rgb::over`). Returns whether anything visible changed. While the program holds rendering (synchronized output, DECSET 2026) the frame is left alone for up to one second. |
| `resize(GridSize)` | The pane's size: reflow the grid and resize the PTY (SIGWINCH / ResizePseudoConsole). The grid is `TIMESTAMP_COLUMNS` narrower while the pane shows its timestamp column. |
| `size()`, `pane_size()` | The terminal grid (what the program sees), and the pane's size as given to `resize`. |
| `key`, `paste`, `paste_unchecked`, `mouse`, `write(bytes)` | Input (the workspace versions add shortcuts, focus, clipboard handling, broadcast input and copy mode). `paste_is_safe(text)` tells whether `paste` would take it without asking. |
| `enter_copy_mode`, `exit_copy_mode`, `copy_mode`, `copy_mode_key(&KeyEvent) -> Option<CopyModeKey>` | [Copy mode](#copy-mode); `copy_mode_key` is `None` when it is off. |
| `set_timestamps(bool)`, `timestamps()`, `row_timestamps()` | [Timestamps](#timestamps) beside the rows. |
| `set_prompt_marks(bool)`, `prompt_marks()` | Show or hide `OverlayKind::PromptMark` overlays in the left gutter (on by default; the workspace turns them off while a pane is an agent pane). |
| `set_timestamp_repeat_mark(bool)` | The ditto mark on rows that repeat the time above (`terminal.timestamp_repeat_mark`; the workspace sets it at each config reload). |
| `focus(bool)`, `set_cursor_blink_on(bool)`, `cursor_blinking()`, `cursor_blink_epoch()` | Focus reports and the blink phase; run a blink timer only while `cursor_blinking()` is true, and restart it (showing the cursor) whenever `cursor_blink_epoch()` changes (typing, focus, or visible cursor movement). |
| `set_preedit(Some((text, caret)))` | Input method composition, drawn by the renderer at the cursor (underlined, over the cells) from `Frame::preedit { text, cursor_byte, col, row, fg, bg }`; `caret` is a byte offset into `text`; `None` when composition ends. |
| `colors() -> TermColors` | The colours in effect (`foreground`, `background`, `cursor`, `palette`): the theme's unless the program changed them (OSC 10/11/12/4); for tinting window chrome. |
| `mouse_shape()` | The pointer to show: a hand over an underlined link, else what the program asked for (OSC 22), else the arrow while the program has mouse reporting on, else the I-beam. |
| `scroll(Scroll::Lines/Pages/Top/Bottom/Prompt(n))` | Viewport scrolling. |
| `scroll_lines(f64)` | Precise scrolling with wheel routing (what `Workspace::scroll` calls). |
| `wheel_reported()` | The program gets the wheel as mouse reports (it enabled mouse reporting): it chooses its own scroll speed, so a frontend does not scale touchpad motion for it. |
| `is_full_screen()` | The program is on the alternate screen, as an editor or a pager. |
| `scroll_glide_start(f64)`, `scroll_glide_tick(Duration)`, `scroll_glide_stop()` | The glide after the fingers lift from a touchpad (what the `Workspace` glide functions call). |
| `needs_render()` | Something visible changed since the last `fill_frame`. |
| `close()` | Hang up and stop notifying while other handles live on (dropping the last handle does the same). |
| `select_all`, `clear_selection`, `has_selection`, `selected_text` | Selection; text is copied with soft wraps joined and trailing spaces trimmed. |
| `answer_clipboard_read(target, Some(text) / None)` | Answer an OSC 52 clipboard read (`Event::ClipboardReadRequest { target, confirm }`): read that clipboard (with `confirm`, after asking the user) and send its text, or refuse with `None` (nothing is sent). Only requests the program made are answered, each once. The policy is `SessionConfig::clipboard_read` (config `clipboard.osc52_read`: `ask` by default, `allow`, `deny`: no request events); `set_clipboard_read` changes it on reload. |
| `set_image_memory(bytes)` | The inline image budget per screen; 0 turns images off. See [Inline images](#inline-images). |
| `set_downloads(DownloadPolicy)` | `Ask` (default): files programs send arrive as `Event::Download`; `Deny`: dropped (`SessionConfig::downloads`, config `[images] downloads`). |
| `set_visual_bell(bool)` | Flash the pane on a bell through `Frame::flash` (`SessionConfig::visual_bell`, config `notifications.bell = "visual"` or `"both"`). |
| `set_badge(Option<String>)` | The badge text, interpolations filled in (the workspace does this from `pane_badge`, again whenever the host, directory, title, job or user variables change); colour, opacity and corner come from the theme (`[colors] badge`, `[badge]`). |
| `set_background(Option<config::BackgroundImage>)` | The picture under the text (`Config::background_image(profile)`, set by the workspace). Each file is decoded once per process off the calling thread, scaled to at most 4096 px, under one image id shared by every pane; a changed file gets a new id. |
| `user_var(name)` | A variable the program set with OSC 1337 SetUserVar (badges read them as `\(user.name)`). |
| `set_clipboard_write(bool)` | Whether OSC 52 writes become `ClipboardWrite` events (`SessionConfig::clipboard_write`, config `clipboard.osc52_write`); refused writes are dropped in the core. |
| `remote_host() -> Option<RemoteHost { user, host }>` | The machine (and user) the shell reports it runs on: OSC 1337 RemoteHost (`user@host`), or the host of an OSC 7 directory on another machine; `RemoteHost::is_local()`. Changes arrive as `Event::RemoteHostChanged`. |
| `select(start, end, block)`, `selection() -> Option<SelectionRange { start, end, block }>` | Set and read the selection in viewport cells (`selection` is cut to the viewport, `None` when out of view): accessibility selection APIs (ITextRangeProvider::Select, setSelectedTextRange, AT-SPI). |
| `accessibility_text() -> AccessibilityText` | The viewport for screen readers: `text` (one line per row, trailing blanks left out except up to the cursor), `line_starts`, `cursor` and `selection` as offsets in Unicode scalar values (AT-SPI) and the same in UTF-16 units (`line_starts_utf16`, `cursor_utf16`, `selection_utf16`: NSAccessibility, UI Automation). Computed on demand. |
| `content_generation() -> u64` | Changes whenever the visible text may have changed (output, resize, reset, scrolling): compare after frames to post UIA TextChanged or NSAccessibility value-changed notifications. |
| `search_query`, `search`, `search_next(older)`, `search_status`, `search_active`, `set_search_cover`, `search_match_covered` | [Search](#search). |
| `hyperlink_at(x, y)` | OSC 8 link under a surface position (cells carry `Attrs::HYPERLINK`). |
| `title`, `cwd`, `child_pid`, `exit_status`, `hangup` | Session facts; dropping the session hangs up the child. |
| `foreground_process() -> Option<ProcessInfo { pid, name }>` | The program in front: on Unix the leader of the terminal's foreground process group, on Windows the newest process at the end of the chain started under the shell; the shell itself when nothing else runs. `ProcessInfo::names()` adds on macOS the name in `argv[0]` (the last part of a path) when it is another name (it asks the system); the agents list and `[restore] skip` match each name. |
| `is_busy()` | A program other than the shell runs (in front, or a command the shell reported started with OSC 133 `C` and not finished): confirm before closing. |
| `working_directory()` | Where the pane is: the OSC 7 directory when its host is this machine (empty, `localhost` or this host's name), else the foreground process's or the shell's working directory (macOS, Linux; Windows has only OSC 7 and OSC 9;9). New tabs and splits start here. |
| `set_theme(Theme)`, `clear_scrollback`, `reset` | Used by the workspace for config reloads and actions. |
| `compress_scrollback()` | Compress the scrollback now (on a low-memory warning); idle sessions are compressed in the background anyway, see below. |
| `poll_events` | The session's own events (the workspace drains these for you). |

## Config

One TOML file, everything optional, reloaded on save. Every option, its type, default and
help is in [config.md](config.md), which is generated from the schema. Location:
`Config::default_path()` (`~/.config/pytty/config.toml` on macOS and Linux,
`%APPDATA%\pytty\config.toml` on Windows); colour scheme files in `themes/` next to it
(`Config::themes_dir(path)`); state such as session restore and recent searches goes in
`Config::state_dir()`, never in the config; `config::read_state(name)` and
`config::write_state(name, value)` read and write one small private file there (0600, a
`None` value removes it), such as the GNOME Shell extension's contract of the last run.
The commented template
(`crates/pytty-core/src/config_template.toml`, `config::TEMPLATE`) is written by the
`open_config` action and by the first `set_config`.

### Schema for settings UIs

Native settings windows render from data, so nothing is hardcoded in a frontend:

```rust
ws.config().options() -> Vec<ConfigOption {
    key: String,                  // "font.size"; top-level keys have no dot
    section: &str,                // "font" (the category; "" for top level)
    section_title: &str,          // "Font"
    title: &str,                  // "Size"
    help: String,                 // one line
    kind: OptionKind,             // what control to show
    default: ConfigValue,
    value: ConfigValue,           // current
}>
Config::schema()                  // the same with defaults as values
ws.config().option("font.size")   // one option
```

`OptionKind`: `Bool`, `Integer { min, max }`, `Float { min, max }`, `Text`,
`Choice(&[Choice { value, label }])`, `Color`, `FontFamily`, `Shortcut`, `ColorScheme`
(offer `config::color_schemes(Some(&themes_dir))`: name, title, light/dark, built-in, file),
`Profile` (the name of a `[profiles.<name>]` table: offer `config.profile_choices(&value)`,
see below), `TextList`, `ColorList` (the 16 ANSI colours), `Environment` (environment
variables: `terminal.env` and the `env` of a profile; the value is a `Table` of names and
values, written as an inline table; names are not empty and have no `=` or control
character), `Table` (edited in the file only) and `PercentOrCount { unit }` (`hotkey.height`
and `hotkey.width`: a `Text` such as `"40%"`, 10 to 100, a share of the screen, or an
`Integer` of `unit`, "rows" or "columns", 1 to 1000; `PercentOrCount::from_value` reads
it; the default follows `hotkey.position`, see "Hotkey window" below).
`ConfigValue`: `Unset` (absent from the file), `Bool`, `Integer(i64)`, `Float(f64)`,
`Text`, `List(Vec<String>)`, `Table(Vec<(String, ConfigValue)>)`; `ConfigValue::parse("14")`
reads a TOML literal for string-only bridges (`{ EDITOR = "vim" }` is a `Table`). A table
value can be any value (`links.handlers` maps a scheme to a list); for a table of strings
such as environment variables use `ConfigValue::variables(pairs)` and `as_variables()`.

A `Profile` option (`default_profile`, `hotkey.profile`) is a choice, never free text: a
name that is not a profile only causes a warning. `config.profile_choices(&option.value)`
gives `ProfileChoices { profiles, missing, selected }`: `labels()` are "None", the profile
names (sorted) and last "<name> (Missing)" when the value names no profile; `value(entry)`
is what selecting an entry writes (`Unset` for "None", the name of a profile, `None` for
the missing entry: write nothing); `note()` tells in one short paragraph what to do when
there is no profile or the profile is missing, and sends the user to the Profiles page of
the settings window (show it below the drop-down, with a way to that page). Profiles are
made on that page (see "Profiles" below), in the file, or by an import from iTerm2 or
Windows Terminal. The C ABI gives the same entries as `choices` of a
`PYTTY_OPTION_KIND_PROFILE` option (value `""` for "None"), with `note` and `missing`.

Sections are declared with the `section!` macro in `config.rs`, which emits the serde
struct, its `Default` and its schema from one declaration, so they cannot drift; tests
check that every option round-trips through `set_config`, appears in the template, and that
`config.md` is current.

### Search of a settings window

```rust
ws.config().search_options(query) -> Vec<OptionMatch { key, section, section_title, title, matched }>
```

Settings windows search their options with this function, so that the same query gives
the same options in the same order on each platform. Nothing in it depends on the platform or on
the values of the config. The order:

1. The options that have each word of the query in the title (frizbee; space-separated
   words must all match; `'exact`, `^prefix`, `suffix$`, `!not`).
2. The options that have each word in the title, the section title, the key or a search
   keyword.
3. The options that have each word in one of these or in the help text.
4. The options whose title matches as `palette_items` matches titles (fuzzy: the letters
   of each word in their order).
5. Only when no option matches in 1 to 4: typo-tolerant title matches (one typo per four
   characters, as the palette).

In steps 1 to 3 a word must be in the text as it is (`'word`), because a fuzzy match in a
long help text finds the letters of most short words. The fuzzy title matches come after
them because they are often noise: "Light scheme" has the letters of "theme", "Focus Pane
Left" those of "font". The palette adds typo-tolerant matches below three matches; the
search does not, because that adds unrelated options to a short list of good results
("Skip foreground programs" for "font size"). `^` anchors on the start of the title; `$` on
the end of the title, the key or the help text (the last text of the step). `!not` only
removes options: it works only together with a positive word, and a query of only `!` words
gives nothing. Case never matters, also not for the score: the query and the texts are
matched in lower case, so "Scroll" finds what "scroll" finds and "link" ranks "Open Links"
(a word start) above "Blinking cursor". The search keywords (`KEYWORDS` in
`crates/pytty-core/src/config/search.rs`) are words that users type for an option or a
section and that its texts do not have: "transparency" and "transparent" find Opacity,
"spacing" Line height, "margins" Padding, "quake" and "dropdown" the Hotkey Window options,
"colors" and "colours" the Theme options, and "spaces" and "agents" the Sidebar options. A word finds a keyword that contains it, so
"color" finds "colors". Equal matches keep the schema order. `matched` holds
the character indices of `title` to embolden; it is empty when only the section title, the
key, a keyword or the help text has the words. An empty query gives every
option that the search can find, in schema order. "scroll" finds `terminal.scrollback_mb`,
then `restore.contents`, `restore.processes` and `restore.skip`, whose help texts have the
word.

The search leaves out the options that no settings window has a row for: the colour
overrides (`is_color_override_section`) and the tables that only the file edits
(`links.handlers`). It finds `links.rules` and `links.open`: their rows live inline on the
Links page. A frontend that has no row for a result removes it and keeps the
order of the others. It takes about 50 µs for the default config: search on every
keystroke. `search_options` and `search_shortcuts` use only the first 200 characters of the
query (`palette::MAX_QUERY_CHARS`), so a long pasted text does not slow each key press.

The settings windows of macOS, Windows and Linux share one canonical page grouping and order
(`SETTINGS_PAGES` in `crates/pytty-core/src/config/pages.rs`, exposed to macOS via
`pytty_settings_pages`): General, Appearance (followed by Color Schemes on Linux), Window,
Sidebar, Terminal, Profiles, Keyboard Shortcuts (hosting `keys.prefix`), Hotkey Window,
Notifications (with Badge), Links (with Open Links and Link Rules inline), and Triggers. They
list search results in this order: the
options of `search_options`; on Linux the shortcuts of `search_shortcuts` (macOS and Windows
search the shortcuts in a field of their Keyboard Shortcuts page, in the same order); then, in
sidebar order, a row for each page of the window whose title has each word of the query
that does not start with `!`, as a substring, case ignored. `'`, `^` and `$` stay in the words, so
"'appearance" finds the option Appearance but not the page; a query of only `!` words gives
no page row. The Problems page gets no page row, because it is there only
while the config has problems.

The C ABI (`crates/pytty-ffi/src/config.rs`): `pytty_app_search_options(app, query,
callback, userdata)` calls `callback` with a `PyTTYOptionMatch` (`key`, `section`,
`section_title`, `title`, `matched`, `matched_count`) for each result, in order.
`pytty_app_search_shortcuts(app, query, callback, userdata)` gives the results of
`search_shortcuts` as `pytty_app_shortcuts` gives all actions.

### Editing

```rust
ws.set_config("font.size", 14.0)?;                    // f64, i64, bool, &str, Vec<String>
ws.set_config("theme.dark", "dracula")?;
ws.set_config("window.opacity", ConfigValue::Unset)?; // back to the default
```

The value is validated against the schema (type, range, choice, colour, shortcut, existing
scheme, existing profile); nothing is written otherwise (`ConfigError::Invalid { key,
message }`, or `Parse` if the file has a syntax error now). Entries of the file that pytty
skips ([Problems](#problems)) do not stop a write and stay as they are, but for those of
the option that the write replaces. The
edit goes through `toml_edit`, so the user's comments, ordering and formatting stay; a
replaced value keeps its trailing comment. A missing file is created from the template.
The write is atomic (temporary file and rename, permissions kept, symlinks followed so a
dotfiles link survives). The new config applies immediately (`ConfigReloaded` follows) and
the watcher skips the write, so there is no reload loop. `ConfigFile` offers the same
without a workspace (`load`, `set`, `watch`, `create_if_missing`).

### Profiles

A settings window makes and edits profiles through the core, with the same writer as
`set_config` (comments kept, a file with a syntax error is not written, entries that pytty
skips stay):

```rust
config::PROFILES_DESCRIPTION                     // what a profile is, for the page's top
config.check_profile_name("My Work", None)?;     // Err("A profile with this name exists")
ws.create_profile("My Work")?;                   // empty [profiles."My Work"] after the last profile
ws.duplicate_profile("My Work", "My Work Copy")?;
ws.rename_profile("My Work", "Office")?;         // also default_profile, hotkey.profile, triggers
ws.delete_profile("Office")?;                    // removes those references and its triggers
ws.config().profile_options("work")              // the fields as Vec<ConfigOption>
ws.set_config("profiles.work.font_size", 16.0)?; // a field; ConfigValue::Unset removes it
ws.set_profile_rules("work", &[ProfileRule { host: Some("*.prod".into()), ..Default::default() }])?;
ws.config().profile_uses("work")                 // ProfileUses { default, hotkey, triggers, rules }
```

`Config::check_profile_name(name, renaming)` refuses an empty name, a space at the start or
end, a control character, the name of another profile in any case (`renaming` is the
profile being renamed, so a change of case is allowed), and the two names of the built-in
profile. Every other name is valid: the
file quotes a name that is not a bare TOML key (`[profiles."My Work"]`). The `ConfigFile`
methods (`create_profile`, `duplicate_profile`, `rename_profile`, `delete_profile`,
`set_profile_rules`) check the name again and fail with `ConfigError::Invalid`.

The built-in profile is the general settings with a name. It is not in `Config::profiles`:

| Call | What it gives |
|---|---|
| `config.built_in_profile()` | Its name: `Default`, or `PyTTY Default` while the file has a table `Default` in any case |
| `config.is_built_in_profile(name)` | `PyTTY Default` always is, `Default` only while no table has it. The case does not matter |
| `config.has_profile(name)` | A table or the built-in profile: what `default_profile`, `hotkey.profile`, a trigger, a window and a tab can name |
| `config.profile_names()` | The built-in profile, then the tables in their order, for a list |
| `config.profile(Some(name))` | `None` for the built-in profile: it changes no setting |

A pane with the profile `None` follows `default_profile`. A pane with the built-in profile has
the general settings also when `default_profile` names another one. pytty does not use a
hand-written table `PyTTY Default`, and a config warning says so.

#### The profile of a new pane

`open_window_with` gives `SpawnOptions::profile` to the window, and each new pane gets its
profile from the first row that applies:

| New pane | Profile |
|---|---|
| With `SpawnOptions::profile` (the menus, the palette, `--profile`) | That profile, for this pane only |
| A split | The profile that the split pane was started with, also when it is `None`. A profile that a `when` rule applied does not count |
| A tab of the hotkey window | `hotkey.profile` |
| Another tab, both panes of `window.new_tab_split`, and the shell that stays after a pin | `window_profile(window)`, when the config has this profile |
| Other panes | `None`: `default_profile`, else the general settings |

- A new window from a window with a profile does not get that profile.
- A tab that becomes a window gives it the profile of its focused pane. A tab that moves to
  a window that exists keeps its profile and does not change the window.
- Windows that show the same tabs have a profile each. The window where the user opens the
  tab decides.
- A profile with a `command` runs it in each of these panes, and the directory comes from the
  pane in focus.

#### Edits of the file

- Create and duplicate put the new table after the last profile; when it is the last table
  of the file, below the comments that end the file (they belong to the table above).
  Duplicate copies the settings and the `when` rules, not the triggers.
- Rename keeps the table in its place with its comments, and changes `default_profile`,
  `hotkey.profile` and the `profile` of `[[triggers]]` that name the old name. A change of
  case only is allowed.
- Delete removes the table, `default_profile` and `hotkey.profile` when they name it, and
  the triggers that run only in it (they cannot run without it). Comments above the table
  stay in the file (above the next table).
- The workspace methods also give the open panes and windows of the profile the new name,
  or the default profile after a delete, then apply the config (`ConfigReloaded`). The
  panes and windows that Undo Close can bring back follow too.

`Config::profile_options(name)` gives each field of the profile (all but `when`) as a
`ConfigOption` with the key `profiles.<name>.<field>` (`profiles."My Work".cwd`,
`profiles.work.colors.background`), so `Config::option(key)`, `set_config(key, value)` and
`pytty_app_config_get` / `pytty_app_set_config` work with it;
`config::split_profile_key(key)` gives back the profile name and the field (`("My Work",
"command")`), so no frontend parses the quotes. Its `section` is the group to
show it in (`startup`: command, cwd, env; `appearance`: dark_theme, light_theme,
font_family, font_size, font_weight, font_bold_weight, ligatures, font_features,
font_variations, line_height, cell_width, badge, background_image, background_opacity,
background_fit, cursor_style, cursor_blink, bold_is_bright, timestamps; `behavior`:
option_as_alt, close_on_exit; `colors`: the colours of `[colors]`). The command, the
directory, the environment, the cursor and Option as Alt go to a session when it starts
(`Config::session_config`), as the general ones do: a change applies to new panes. `value` is what the profile sets (`Unset` when nothing, also for an empty
table or colour list); `default` is what applies when the profile does not set the field:
the value in effect of the general option (`theme.dark` for `dark_theme`, `font.size` for
`font_size`), or `Unset` (badge, env, colours). `help` ends with "Not set: ..." when the
profile does not set the field (the help of `env` tells instead that its variables are
added to the general ones). A field of a profile that does not exist fails with
"no profile named `x`".

`ProfileRule::check()` tells why a rule of `when` cannot apply (no field, or a pattern that
is not valid); `set_profile_rules` refuses such a rule with the key
`profiles.<name>.when.<index>.<field>`. `ProfileUses::summary()` is a short text for a list
of profiles ("Default profile, hotkey window, switches automatically, 2 triggers"), and
`delete_text()` the body of the question before a delete.

The C ABI gives the same to Swift (`crates/pytty-ffi/src/profiles.rs`):
`pytty_profiles_description`, `pytty_app_profiles` (name and summary of each profile),
`pytty_app_profile_options` (the fields as `PyTTYConfigOption`, written with
`pytty_app_set_config`), `pytty_app_check_profile_name` (NULL or why not),
`pytty_app_create_profile`, `pytty_app_duplicate_profile`, `pytty_app_rename_profile`,
`pytty_app_delete_profile` (false and an owned message on failure),
`pytty_app_profile_delete_text`, `pytty_app_profile_rules` and
`pytty_app_set_profile_rules` (`PyTTYProfileRule`, NULL for a field that a rule does not
set). `PYTTY_OPTION_KIND_PERCENT_OR_COUNT` is the last value of `PyTTYOptionKind`, so the
others keep their numbers; its `min` and `max` are the limits of the number and `unit` (the
last field of `PyTTYConfigOption`) names what it counts.

### Triggers and link rules as entries

A settings window lists and edits `[[triggers]]`, `[[links.rules]]` and `[[links.open]]` as
entries, with one code path for all lists (`config/entries.rs`). An `EntryKind` (`Trigger`,
`LinkRule`, `LinkOpen`) describes the list; an entry is `EntryValues = Vec<Option<String>>`, one
text value for each field of `kind.fields()` (`None`: not set; a switch is `"true"`). A frontend
builds its form from the fields and needs no code for each kind.

```rust
kind.title() / description() / add_label() / noun() / empty_text()   // the texts of the list
kind.fields() -> &[EntryField { key, title, help, kind, choices, default, only_when }]
config.entries(kind) -> Vec<EntryValues>            // the list, in file order
config.entry_summary(kind, &values) -> (title, subtitle)   // "error: (.*)", "Highlight"; "*.md",
                                                    // "Other file: Glow (Markdown) in a new window"
config.check_entry(kind, &values) -> Vec<FieldProblem { field, message }>
config::check_regex("(") -> Some("Invalid regex: unclosed group")   // also "The regex is empty"
ws.add_entry(kind, &values)?        // at the end of the list
ws.set_entry(kind, index, &values)? // change an entry
ws.delete_entry(kind, index)?
ws.move_entry(kind, from, to)?      // the entries between move by one
```

- `EntryFieldKind` says what the user edits: `Text`, `Regex` (check it while typing with
  `check_regex`), `Color` (`#rrggbb` or a name), `Choice` (one of `choices`; `default` applies
  when the value is `None`, so a form that has the default selected passes `None`, and
  `config.entries` gives `None` for it), `Bool`, `Profile` (a profile name or `None` for all),
  `Program` (a command that starts a program: see `pytty_core::link_programs` under
  [Links](#links-and-semantic-history)). `only_when: Some((field, values))` says that a field
  matters only while another field has one of the values (the colour of a trigger only for
  `highlight`): the form hides it, and the core ignores its value when it is hidden.
- The `text` of a trigger is shown and taken with backslash escapes: the form shows a line
  break as `\n`, a carriage return as `\r`, a tab as `\t` and a backslash as `\\`, and the
  core turns them back before it writes (`hunter2\n` becomes `text = "hunter2\n"`), so a
  basic user can type a Return. Another backslash stays as typed. The help of the field says so.
- Triggers have `regex`, `action` (highlight, notify, send_text, set_user_var, mark), `color`,
  `text_color`, `text`, `var`, `instant` and `profile`; link rules have `name`, `regex`,
  `url` and `action` (select, url, email, file); the rules of Open Links
  (`LinkOpen`) have `name`, `kind` (web, folder, image, file_line, executable, file), `pattern`, `open`
  (program, window, tab, editor, file_manager, system) and `program`, which shows only for
  `open` program, window and tab. `LinkKind::from_value` turns the value of `kind` (`None`: the
  default `web`) into the kind for `link_programs`. `check_entry` does not look for the program:
  a settings window writes the rule only when `editors::check_command` finds it.
- `check_entry` is what the config would say about the entry, with the profiles of the
  config: a regex that is empty or does not compile, a colour that is no colour, `send_text`
  without `text`, `set_user_var` without `var`, a profile that does not exist, a link rule
  with `url` and `action`, a rule of Open Links with a bad pattern, without its program, or with
  a command, a placeholder or an `open` that does not fit. The edits refuse an entry with a
  problem: `ConfigError::Invalid` with the key `triggers.<index>.<field>`
  (`links.rules.<index>.<field>`, `links.open.<index>.<field>`); nothing is written.
- An `index` is the place in `config.entries(kind)`. The items that pytty skips (ADR 0004)
  are not in that list and stay in the file as written; the writer finds the right item of the
  file. The order of the file is the order of the list: triggers all run in that order, and
  the first link rule and the first rule of Open Links that matches wins.
- The writes are `ConfigFile::add_entry`, `set_entry`, `delete_entry` and `move_entry`, which
  the workspace methods call and then apply the config (`ConfigReloaded`), like
  `set_profile_rules`. They keep the comments of the file: a changed field keeps the comment
  after its value, a moved entry takes the comments above it with it, a removed entry leaves
  its comments in the file (above the next table), a new entry goes after the last entry
  of the list (below the comments that end the file) and a missing list is made. A list
  that the file writes as `triggers = [{ ... }]` is edited as such.

The C ABI gives the same to Swift (`crates/pytty-ffi/src/entries.rs`; `kind` is
`PYTTY_ENTRY_TRIGGER`, `PYTTY_ENTRY_LINK_RULE`, `PYTTY_ENTRY_LINK_OPEN` or
`PYTTY_ENTRY_MACHINE`; an entry is an array of `count` strings with NULL for a value that is not set): `pytty_entry_text(kind, which)`
(0 title, 1 description, 2 add label, 3 noun, 4 empty text; owned), `pytty_entry_fields` (one
`PyTTYEntryField` for each field), `pytty_app_entries` (a `PyTTYEntry` for each entry: the
values, the title and subtitle, and its first problem or NULL), `pytty_app_entry_summary`
(title and subtitle of a draft), `pytty_app_check_entry` (calls back for each problem of a
draft, returns true when there is none), `pytty_check_regex` (NULL or why not; owned),
`pytty_app_add_entry`, `pytty_app_set_entry`, `pytty_app_delete_entry` and
`pytty_app_move_entry` (false and an owned message on failure).

### Problems

Config errors never crash. `Config::parse` (and `ConfigFile::load`, `Config::load`) fails
only on a TOML syntax error (`ConfigError::Parse`). Each other entry that pytty cannot use is
skipped and the rest of the file applies (ADR 0004, `config/check.rs`): an unknown key or
section, a value of the wrong type, a number outside the range of its option, a value that
the kind of its option does not take (`PercentOrCount`). The skipped option has its default
(a field of a profile: the general setting), also when the previous file had a good value
for it. An item of `[[triggers]]`, `[[links.rules]]`, `[[links.open]]` or
`profiles.<name>.when` with a fault is skipped as a whole. `config.load_problems()` lists the
skipped entries in file order, with messages for a person who does not know TOML (``unknown setting `size` in [hotkey]: pytty
ignores it; use height and width in its place``, ``` `size` in [font] must be a number from 4
to 72, not "big": pytty uses the default ```); `config.is_set(key)` is true for a skipped
value, so a reset button can remove it (C ABI: `pytty_app_config_is_set`).
`config::is_color_override_section(section)` tells whether an option's `section` is
`colors`, `dark_colors` or `light_colors` (also for the `colors` of a profile); a settings
window shows no page of them and lists only the options that the file sets (C ABI
`pytty_config_is_color_override_section`).
`ConfigFile::set` and the other writes work while the file has skipped entries and keep them
as written; a new value or a reset of an option replaces the skipped entries in it. The
importers refuse a result with a skipped entry that the file did not have before.

`ConfigFailed(ConfigDiagnostic)` means the file did not load (a syntax error, or it cannot
be read) and the previous config stays in effect; until a load succeeds, the problem stays
the first line of the warnings of each later `ConfigReloaded`.
`ConfigReloaded { warnings: Vec<ConfigDiagnostic> }` lists the entries that were skipped:
first `load_problems()`, then invalid colours, unknown shortcuts or actions, missing schemes
or profiles, secret-looking environment variables, and commands that cannot start.
`ConfigDiagnostic { message, key, path, line, column }` points at
the offending key (1-based line and column); its `Display` is `path:line:column: message`.
`key` is a dotted TOML key, written as the option keys are: a part that is not a bare key
is quoted (`profiles."My Work".command`, `keybindings."cmd+t"`), so a settings row finds
the problem of its option by its key.
Show a non-modal banner and clear it on a `ConfigReloaded` without warnings. A file can have
very many problems: show the first ones and a count of the rest (Linux and Windows show the
first line and "(and N more)"), and log all of them.
`Workspace::load` returns the startup diagnostics; `config.diagnostics(platform)` computes
them for any config. A watcher that cannot start adds "config hot reload is off: ..." as
the last warning.

The core also decides what the user can do about each problem without the file
(`config/problems.rs`), so every frontend shows the same buttons with the same words.
`ws.config_problems() -> Vec<ConfigProblem>` gives the problems of the last
`ConfigReloaded` in banner order; while the file has a syntax error, only that error (pytty
reads none of the file, the other warnings are of an older text). A `ConfigProblem` has the
`diagnostic`; `text()` (the banner line, also its identity in the C ABI); `title()` (the
message with a capital letter, for a problem list); `subtitle()` ("Line 5: `size = 40`":
where it is and what its fix removes); `option` (the key of the option that it is about,
or of the option that holds it: `terminal.env` for `terminal.env.A`); and `fix`, for an
entry that pytty skips (`config.problem(diagnostic)` builds it from the check). A
`ProblemFix` has its button `label` ("Remove" for an unknown key or section or for an entry
that is not an option; for a wrong value of an option the words of the reset button of its
row, "Reset to the Default", in a profile "Reset to the General Setting"; `resets()` tells
which), a `description` for the tooltip (``Remove `size = 40` from [hotkey]``), the short
`target`, and `confirm: Option<FixConfirmation>` (`heading`, `body`, `accept`) when
settings without a fault go too: an unknown section with settings, an item of a list of
tables with more than its faulty setting. Ask first then. `ProblemBanner::of(&problems)`
gives the banner: `text` (the first problem and "(and N more)"), the `fix` of the first
problem, and `more`, `BannerMore::OpenConfiguration` for one problem or
`BannerMore::ShowProblems` (open the problem list of the settings) for more, with
`label()`. `ws.fix_config_problem(&fix)` removes the entry from the file
(`ConfigFile::fix`), as it is now: only when the file still has that faulty entry at that
place (the same keys, an item of a list by its index in the file, and the same value). Else
it returns `ConfigError::Changed`, writes nothing and loads the file again. The comment at
the end of the line of the entry goes with it; the comments and blank lines above it go
above the next entry, so they and the rest of the file stay. A success applies the file
like `set_config` (`ConfigReloaded` follows). C ABI: `pytty_app_config_problems`,
`pytty_app_config_banner`, `pytty_app_fix_config_problem` (by the text of the problem).

A command that cannot start never stops a window from opening. After each config load the
workspace checks the program of `terminal.command` and of each profile's `command` on a
worker thread (`workspace/command_check.rs`; in Flatpak the host agent answers); a pane
whose command does not start runs the login shell instead (`spawn_pane`), also in restored
sessions, new tabs and splits. Both add a warning at the entry, for example
``program `/no/such` does not exist; panes start your login shell instead``, and send
`ConfigReloaded` again without a reload when the warnings change. Commands given through
`SpawnOptions::command` (scripting, the program of a link) are not replaced: their error
goes to the caller. Settings windows check a new program before they write it:
`config.find_program(profile, program) -> Result<PathBuf, ProgramError>` (`None`: the
default profile) blocks, so call it on a worker thread with a clone of the config; `~/` is
the home directory, a bare name is looked up in the `PATH` that the pane gets, a relative
path with a directory is `ProgramError::Relative`. `config::COMMAND_OPTIONS` lists the
list options whose first item is a program. `ProgramError` (`Empty`, `Relative`,
`NotFound`, `NotInPath(path)`, `Directory`, `NotExecutable`, `Unchecked(reason)`) displays
as the end of "the program ...".

A command of the config that starts but ends at once (see [Events](#events)) gets a
warning at its entry too, for example
``command `/bin/zsh "echo toinen"` ended right after it started (exit status 127, last output `zsh: can't open input file: echo toinen`); panes start your login shell instead``.
The line stays while the config has the same command (program and arguments) and goes
with the next config change that gives another one. `ws.config_warnings_shown()` returns
the warnings of the last `ConfigReloaded`, for a settings window that shows the problem of
an option at its row (`ConfigDiagnostic::key`).

Settings UIs write a list option with `config::schema::list_value(items, &option.default)`
(C ABI `pytty_list_value(items, count, default_literal)`, a TOML literal or empty): items
trimmed, empty items left out, no items remove the key (`Unset`), unless the default has
items, then `[]`, because without the key the default items apply again. A UI must not
decide this itself. They title the items of a list option with
`config::schema::ListLabels::of(key)`: `title(index)` ("Path to command", "Argument 1" for
`terminal.command` and `profiles.<name>.command`; "Family 1", "Feature 1" for the font and
feature lists; "Item 1" for others) and `add(count)` for the button that adds one ("Add Path
to Command" for an empty command, "Add Argument"). `config::split_command_line(text)` splits
a program typed with its arguments (`zsh -l`) into items, or `None` for one word or text
with quotes or backslashes; settings windows offer it when the whole text is not a program
but its first word is.

### Fonts

`ws.font_config(window) -> pytty_text::FontConfig` (the type `pytty_render` re-exports)
maps `[font]` once for every frontend, at the window's current size:
`renderer.set_font(ws.font_config(window))`. `config.font_config(points)` does the same for
any size. Family, fallbacks, weights, OpenType features (ligatures off adds `-calt -liga`),
font files, line height, cell width, built-in box drawing and stroke thickening all map.

### Appearance and colour schemes

Frontends report the system appearance with `set_appearance(Appearance::Light/Dark)` on
start and whenever it changes. `theme.appearance` (`dark` by default, `light`, or `system`
to follow the OS) chooses which one applies;
`config.appearance(system)` is the effective one (use it for window chrome). Colours are
layered: the scheme named by `theme.dark` or `theme.light` (or the profile's `dark_theme` /
`light_theme`), then `[colors]`, then `[dark_colors]` or `[light_colors]`, then the
profile's `colors`. Switching appearance re-themes every pane live.

Schemes: 21 built-in (`config::builtin_scheme(name)`, listed in config.md), or files in the
themes directory: pytty TOML (the keys of `[colors]`) or iTerm2 `.itermcolors` (presets
with "(Light)"/"(Dark)" colours use the matching variant). Migration helpers:
`config::import_itermcolors(bytes) -> ColorScheme { colors, light }` converts a preset, and
`config::import_scheme(path, &themes_dir) -> Vec<String>` writes it as TOML scheme files and
returns the names to set (`<name>`, plus `<name>-light` for dual presets). Sessions get the resolved `Theme` via `config.theme(system_appearance, profile)`;
`config.appearance_theme(appearance, profile)` gives the theme of one appearance whatever
`theme.appearance` says (a preview of both schemes in use), and
`config.preview_theme(appearance, profile, scheme_override, themes_dir)` substitutes another
scheme name while keeping the active `[colors]` layers, contrast and bold settings (for live
hover previews in a picker). `Theme::preview() -> ThemePreview` resolves all preview text,
ANSI, bold ANSI, selection, cursor and 16 raw swatch colours using the frame builder's rules
so every frontend renders the same preview.

Scheme editors: `config::load_color_schemes(themes_dir) -> Vec<(SchemeInfo, ColorScheme)>`
is `color_schemes` with the colours of each scheme, and reads each file one time. A name
resolves as in the config: `<name>.toml`, else `<name>.itermcolors`, else the built-in
scheme. When that file does not load, the name is not in the list. Of a `ColorScheme`,
`variant(appearance) -> &ColorLayer` is what the file sets, and `theme(appearance) ->
Theme` is the colours of that variant alone over pytty's defaults (no `[colors]`
overrides). `config::scheme_colors(name, themes_dir, appearance) -> ColorLayer` and
`config::scheme_theme(...) -> Theme` do the same for one scheme by name.
`config::SchemeColor` names one colour of a scheme (`Foreground`, `Background`, `Cursor`,
`CursorText`, `Selection`, `SelectionText`, `Ansi(0..16)`): `written(&colors)` is what the
file sets, `resolve(&theme)` is the colour as drawn on plain text. The `Theme` methods
`text_index` (bold is bright), `selected`, `cursor_colors` and `ensure_contrast`
(`minimum_contrast`) hold the rules that the frame builder uses. A scheme theme has the
default `minimum_contrast` of 1.0 (off): set it from the config for a preview.
`config::create_scheme(&themes_dir, name, &colors)` writes a new `<name>.toml` and refuses
a name that `config::check_new_scheme` refuses: a built-in name, any `<name>.toml` /
`<name>.itermcolors` file, readable or not, or a Windows device name on every platform
(`CON`, `PRN`, `AUX`, `NUL`, `CONIN$`, `CONOUT$`, `COM1`-`COM9`, `LPT1`-`LPT9` and the forms
with ¹ ² ³, in any case, also before a dot: `nul.x`). When the write fails, no part of the
file stays. `config::save_scheme` replaces `<name>.toml`, `config::set_scheme_color(&themes_dir,
name, SchemeColor::Ansi(3), rgb)` changes one colour of it, and `config::delete_scheme`
removes the file that `color_schemes` lists (`<name>.toml`, else `<name>.itermcolors`).
`config::check_scheme_name(name)` accepts the same names on every platform: not empty, no
leading dot, no control character and none of `/ \ : < > " | ? *`. `color_schemes` leaves
out files with other names. Device names pass this check, so an existing `aux.toml` still
loads on Linux and macOS. `config.uses_scheme(name)` tells whether `theme.dark`,
`theme.light` or the `dark_theme` / `light_theme` of a profile names the scheme.
`config.profiles_using_scheme(name) -> Vec<&str>` gives the names of the profiles that name
it, in the order of `profiles`. The config reads these schemes when it loads, so after a
change to such a file call `Workspace::reload_config`. The TOML format holds one variant, so a copy of an iTerm2
preset with light and dark colours keeps one of them.

### Links and semantic history

`[[links.rules]]` add smart selection rules (`name`, `regex`, then `url` with `$0`/`$1`...
for a URL template, or `action` = `select`/`url`/`email`/`file`), tried before the built-in
ones; `config.link_rules()` compiles them once and new sessions get them through
`session_config`, existing panes on reload. Invalid regexes are warnings.
`config.editor_command(path, line, column)` gives
the `links.editor` command with `{path}`, `{line}`, `{column}` filled in, or `None` for the
system's handler. The core runs it, in a new tab with `links.editor_in_terminal`, otherwise as a
detached process. The `open_config` action uses the editor and no rule; without an editor it
sends `WorkspaceEvent::OpenConfig(path)` for the system's handler.

`pytty_core::editors` is for the editor chooser of a settings window.
`known_editors(platform)` is the table of known editors (name, programs to look for,
arguments, terminal editor or not). `editor_programs(platform)` lists the programs to look
for (`~/` expanded), and `installed_editors(platform, state)` gives an
`EditorChoice { name, command, in_terminal }` for each editor whose program `state` finds
(`ProgramState::Found`). `program_state(program, path)` finds a program in a `PATH` value
of this process; a frontend in a sandbox asks the host. `check_command(command, state)`
gives the reason why a `links.editor` value cannot run: a quote that is not closed, or a
program that is missing or cannot run. `editor_for_program(platform, path)` turns a program
that the user chose into the command of the known editor of that name (or of that macOS app
bundle), and `program_command(path)` quotes any other program.

`[[links.open]]` selects what opens a link (`config/link_open.rs`, ADR 0020, the rules and
patterns are in [config.md](config.md#linksopen-the-program-that-opens-a-link)).
`config.open_with(&item)` gives the answer for one link:

```rust
OpenItem::Address(uri)                                       // each URI; only http and https have rules
OpenItem::File { path, line, column, directory }             // `path` is absolute

OpenWith::System                                             // the default application of the system
OpenWith::FileManager                                        // show the folder, or the file in its folder
OpenWith::Editor { argv }                                    // `links.editor`
OpenWith::Command { argv, place: OpenPlace::{Detached, Window, Tab} }
```

The first rule that matches wins, else the default of the kind: the file manager for a folder,
`links.editor` (in a tab with `links.editor_in_terminal`) for a file that is no image, else the
system. `argv` is for the program, not for a shell. The rules compile once for each config. A rule
with a problem is not used, and the problem is one of `config.diagnostics`. The
`Handler` of an OSC 8 hyperlink (`links.handlers`) comes before `open_with`. Only the workspace
calls `open_with` (see [Links](#links-and-smart-selection)).

`pytty_core::link_programs` is for the `Program` field of a rule. `known_programs(platform, kind)`
is the table of known programs for a `LinkKind` (browsers, image viewers, programs of the terminal
for files). `programs_to_find`, `installed_programs(platform, kind, state)` and
`program_for_path(platform, kind, path)` are as for editors and give a
`ProgramChoice { name, command, place }`: `command` is the `program` of the rule and
`choice.open()` its `open` (`window` for a program of the terminal). `chosen_command(platform,
path)` is the command for a chosen program that is not known (`open -a` for a macOS app), and
`editors::check_command` checks that the program of a command exists. `describe_command(platform,
kind, command)` is the command for a person, as `config.entry_summary` shows it: the name of a known
program ("Microsoft Edge"), else the command without its placeholders. The C ABI
(`crates/pytty-ffi/src/link_programs.rs`; `kind` is the value of the field, NULL for its default):
`pytty_installed_link_programs(kind, callback, userdata)` gives a `PyTTYLinkProgram { name, command,
open }` for each known program that is installed, `pytty_link_program_for_path(kind, program,
callback, userdata)` gives one for a program or an app that the user chose (`name` is NULL when it
is not known; `open` is NULL when the form keeps its value), and `pytty_editor_problem` is
`check_command`.

### Sections

`[font]`, `[window]` (incl. `opacity`, `blur`, `padding`), `[terminal]`, `[theme]`,
`[colors]` / `[dark_colors]` / `[light_colors]`, `[hotkey]` (`shortcut`, `position`,
`screen`, `height`, `width`, `animation_ms`, `hide_on_focus_loss`, `all_workspaces`,
`profile`), `[notifications]` (`desktop`, `long_command_seconds`, `only_when_unfocused`,
`bell`, `bell_attention`), `[clipboard]` (`copy_on_select`, `confirm_paste`, `osc52_read` =
`ask`/`deny`/`allow`, `osc52_write`), `[profiles.<name>]` and `[keybindings]`. The hotkey,
notification and OSC 52 options are read by frontends and the session code from
`ws.config()`.

Shortcut syntax: modifiers `shift`, `ctrl`/`control`, `alt`/`opt`/`option`,
`super`/`cmd`/`command`/`win`, joined with `+`, then a key: a character as typed without
Shift (`cmd+shift+]`, not `cmd+}`), or `enter`, `tab`, `escape`, `backspace`, `delete`,
`insert`, `home`, `end`, `page_up`, `page_down`, `up`, `down`, `left`, `right`, `space`,
`plus`, `minus`, `equal`, `comma`, `period`, `slash`, `backslash`, `bracket_left`,
`bracket_right`, `grave`/`backquote` (the backtick key), `f1`...`f24`.

Other access: `Config::load(path)`, `Config::parse(text, path)`, `Config::from_toml(text)`,
`config.keybindings(platform)`, `config.session_config(profile, appearance, size)`.

### Hotkey window

`hotkey.height` and `hotkey.width` are a share of the screen or a number of rows and
columns; not set, they follow `position` (`HotkeyPosition::default_size`,
`HotkeyConfig::height_in_effect`). `hotkey_frame::hotkey_lengths(&config.hotkey, cells)`
makes them `Length::Share` or `Length::Pixels`: `cells` (`Cells`) has the cell size of
`ws.hotkey_font_config(window)` (the font of `hotkey.profile`, else of `default_profile`, at the window's zoom) at the
scale of the target screen, from `pytty_render::cell_metrics`, and what the window adds
(the padding on both sides, a tab strip that always shows). `hotkey_frame(position, height,
width, work, screen)` gives the frame: never more than the work area, centred along its
edge. Linux, Windows and the GNOME Shell extension (`frame.js`) use it; the shared cases are
in `crates/pytty-core/src/hotkey_frame/cases.json`. `pytty_app_hotkey_frame` gives the
whole frame to macOS (points, origin at the top left), which `HotkeyWindowController` uses
through `Core.hotkeyFrame`. ADR 0001 has the reasons.

## Pure layout model

`layout::Tab`, `layout::Space` and `layout::WindowLayout` are the data structures behind the
workspace and usable on their own: `split(target, dir, new)`, `close(pane)`, `focus`,
`neighbor(dir)`, `focus_direction(dir)`, `focus_next(forward)`, `resize(dir, amount)`,
`set_ratio(split, ratio)`, `equalize()`, `toggle_zoom()`, `toggle_zoom_pane(pane)`,
`zoom_pane_group(pane)`, `zoom_root()`, `zoom_levels()`, `rects(area, gap, strip)`,
`collapsed_axis(pane)`, `snapshot(title)`; and per window `add_tab`, `close_tab`,
`close_pane`, `select_tab_number`, `cycle_tab`, `move_tab`. The pinned subtree
(`layout::Pinned`) lives in `WindowLayout`. It supports `pin(pane, replacement)`, `unpin()`,
`pinned()`, and window-level `focus(pane)`, `focused()`, `rects(tab, area, gap, strip)`,
`snapshot(tab, title)`, `neighbor`, `focus_direction`, `focus_next`, `resize`, `set_ratio`,
`toggle_zoom`, `toggle_zoom_pane` and `zoom_pane_group` that take it into account.

A window has one space or more (`WindowLayout { spaces, active_space, pinned }`, ADR 0030).
A `Space { id, name, tabs, active }` owns its tabs, and its `SpaceId` is unique in the app.
The window shows the tabs of the active space: `tabs()`, `active_index()` and `active_tab()`
are for that space, and `all_tabs()` and `tab_count()` are for all spaces. A function that
takes a tab (`TabRef`) takes an index of `tabs()`, or a `TabPlace { space, tab }` for a tab
of any space. The functions that find a pane or a tab search all spaces: `contains(pane)`,
`panes()`, `tab_of(pane)` (the place of the tab whose tree holds a pane, none for pinned
members), `tab_index(id)`, `place_showing(pane)` (the tab that a pane is seen in: the tab
on screen for a pinned member) and `focus(pane)`, which also selects the space.
`tab_showing(pane)` gives `place_showing` as an index of `tabs()`, and none for a pane of
another space. `select_tab(tab)` shows a tab and its space. `insert_tab(tab, ...)` and
`select_tab_in_space(tab)` change the active tab of a space and keep the space on screen.
A space with no tabs closes: the last tab of the last space leaves the layout empty
(`is_empty()`), or makes the pinned subtree the tab of the window. `insert_space(index,
space)` and `select_space(index)` are the space operations of this model. No action uses
them yet: each window has one space.
Directional focus picks, among panes on that side that overlap the focused one, the
closest, then the one sharing the longest edge. The zoom root (`ZoomRoot::Pane` or
`ZoomRoot::Split`) always holds the focused pane. Focusing a pane inside the zoom root keeps
it; focusing a pane outside it makes that pane the zoom root. A split of a pane in the zoom
root keeps the zoom (a split of the zoom root pane makes the new split the zoom root); a
split of a pane outside it ends the zoom. A close keeps the zoom unless the closed pane is
the zoom root; when the split of the zoom root goes away, the child that stays is the zoom
root. A resize of a split in the zoom root keeps the zoom; a resize outside it, equalizing
and docking the pinned pane end it.

## Engine (`pytty-vt`)

`Vt` is pytty's terminal engine API; only `pytty-vt` touches libghostty-vt, pinned to
libghostty-rs `d2036ba` (Ghostty `3425025e`, 2026-10-04) through the vendored
`third_party/libghostty-vt-sys` (see its README). It covers: VT parsing with reflow on
resize, render state with per-row dirty tracking (two-phase: `begin_render` under the
lock, `finish` without it), scrollback with a byte budget, viewport scrolling including
prompt jumps (OSC 133 marks tracked as the content moves), selection gestures (click,
double/triple click, drag, block), search (regex or literal, all matches kept and
followed incrementally), key encoding (legacy, modifyOtherKeys,
kitty keyboard protocol), mouse encoding (X10/UTF-8/SGR/SGR-pixels, all tracking modes),
focus reports, paste encoding and safety, OSC 8 hyperlinks, synchronized output, replies
to DA1/2/3, DSR, XTVERSION, XTWINOPS size reports, colour-scheme reports, and events for
title, working directory, bell, OSC 9/777 notifications, OSC 9;4 progress, OSC 52 and
OSC 1337 Copy writes, OSC 133 marks with the command line read off the screen, OSC 7501
and OSC 21337 status reports and OSC 1337 pass-through. `default_palette()` and
`parse_color()` expose Ghostty's palette and colour syntax.

## PTY (`pytty-pty`)

`spawn(&Command, PtySize) -> Pty { reader, writer, master, child }`; each part can live on
its own thread. `master.foreground_process(&child)` names the program in front
(`tcgetpgrp` on the master; on Windows a ToolHelp walk of the processes under the shell),
`process_cwd(pid)` reads a process's directory (macOS `proc_pidinfo`, Linux `/proc`,
Windows PEB), `master.process_cwd(pid, deadline)` reads it with a deadline in Flatpak,
`master.process_command(pid, deadline)` reads a process's `argv`, executable path, and
non-ephemeral environment diff against the host baseline (Linux `/proc`, via host agent /
daemon protocol 1.6 in Flatpak; macOS `KERN_PROCARGS2`; Windows PEB), and
`hostname()` tells local OSC 7 directories from remote ones. Unix: `posix_openpt` with `IUTF8` (retried when macOS's PTY number
allocation races with other processes), and the child is started with
`posix_spawn` (`POSIX_SPAWN_SETSID`, signal dispositions and mask reset, only the PTY
inherited on macOS), opening the slave as its stdin. On Linux that makes the PTY its
controlling terminal; macOS runs the file actions before `SETSID`, so the child there is a
tiny exec helper (`helper/ctty_exec.c`) that does `TIOCSCTTY` and execs the program. The
helper is embedded and written once to a private `$TMPDIR/pytty-<uid>/`; an app bundle
calls `pytty_pty::set_ctty_helper(path)` once before the first spawn to use its own signed
copy (`PyTTY.app/Contents/Helpers/pytty-ctty-exec`) and never write one. Not `fork`: forking the multithreaded app process can kill the child on macOS
(libSystem's atfork handlers abort when another thread is initialising a library). The
default command is the login shell (`$SHELL`, else the password database, started with a
leading dash). Before the spawn the program is found as `posix_spawnp` would, but in the
`PATH` of the child's environment (a path with a `/` as it is); a program that is not found
fails the spawn with a `ProgramError` inside the `io::Error`. `find_program(&Command) ->
Result<PathBuf, ProgramError>` gives the same answer without a spawn (Windows: as
`CreateProcessW` looks, `.exe` added, `PATHEXT` for the file types; in Flatpak the host
agent's `FindProgram` request). `path_kind(&Path) -> io::Result<PathKind>` tells what the
programs in the terminals see at a path: `Missing`, `File` or `Folder` (in Flatpak the host
agent's `PathKind` request, with a limit of 100 ms). `list_dir(&Path) ->
io::Result<Vec<(OsString, PathKind)>>` gives the names in a folder as those programs see
it, each with its `PathKind` at the end of its links (`Missing` for a link to nothing), in
the order of the file system and `MAX_LIST_ENTRIES` (100 000) at most; in Flatpak the host
agent's `ListDir` request (`ErrorKind::Unsupported` from an agent before protocol 1.4). It
waits for the disk and the agent with no limit: call it on a worker thread.
`read_file(&Path, max) -> io::Result<Vec<u8>>` gives the content of a regular file of at most
`max` bytes in the same way (the `ReadFile` request, protocol 1.11).
`spawn_on_host(argv, failed)` starts a program outside the terminal: in Flatpak with `flatpak-spawn --host`, elsewhere as
`spawn_detached` does. `failed` gets the reason, on another thread, when the program ends with an
error in the first 3 s (not on Windows, where the exit status does not tell). The environment gets
`TERM=xterm-256color`, `COLORTERM=truecolor`, `TERM_PROGRAM=pytty` and
`TERM_PROGRAM_VERSION`. `Child::wait` blocks without reaping first, so `hangup` (SIGHUP to
the process group) can never signal a recycled pid. Windows: ConPTY from a sideloaded
`conpty.dll` (with `OpenConsole.exe`) next to the executable when present, which also gets
`PSEUDOCONSOLE_GLYPH_WIDTH_GRAPHEMES` (0x08, current value from microsoft/terminal
`conpty-static.h`); otherwise kernel32's pseudo console with no flags. Default shell:
`pwsh.exe` on `PATH`, else Windows PowerShell, else `%COMSPEC%`. The program is found before the
spawn, in the directories where `CreateProcessW` looks, and `CreateProcessW` gets its full
path. The arguments of a `.cmd` or `.bat` file, which cmd.exe runs, are quoted for cmd.exe, so
text in them (`&`, `|`, `%VAR%`, `"`) cannot run a command (see
[windows.md](windows.md#conpty)).

Terminals can also live in another process (Unix): `Daemon::connect(dir, program)` reaches
the persistent daemon `pytty-ptyd` for a private state directory (starting it when none
runs), and `daemon.spawn(&Command, PtySize)` returns the same `Pty`, whose master descriptor
came over the daemon's socket. The program gets the caller's environment, not the
daemon's. `child.session()` is its `SessionId`; `child.stop_reading()` and
`child.detach(snapshot)` leave it running without a client,
`child.report_modes(sequences)` gives the daemon the modes of the terminal for an attach
after a crash (the core sends them when they change), `daemon.attach(id)` returns
`Attached { pty, snapshot, size, truncated, modes }` with a reader that yields what was
written meanwhile first, `daemon.sessions()` lists what nobody is attached to,
`daemon.hangup(id)` ends such a session and `daemon.end_sessions()` hangs up everything
this connection is attached to (a connection that just closes leaves its sessions
running). `daemon.protocol()` is the daemon's protocol version from its hello,
`daemon.can_upgrade()` says whether that version knows `Upgrade` (1.7 or later), and
`daemon.upgrade(dir, program)` asks it to replace itself with `program` and keep its
sessions: `Upgrade::Current` (it runs that file), `Upgrade::Replaced` (its connections
closed: connect again), or an error (`Unsupported` from a daemon older than protocol 1.7;
an error of another kind with the reason of the daemon otherwise: another client, an
attached session, a failed check, or on macOS each request until the macOS `exec` is in
place). The protocol (`remote.rs`) is shared with the Flatpak host agent; see
[architecture](architecture.md#the-pty-daemon). On Windows every `Daemon` call fails or
returns nothing.

## Known gaps

- macOS starts the login shell directly, not through `login(1)` (no utmp entry or
  "Last login" line).
- ConPTY runtime behaviour is tested only in Windows CI (`.github/workflows/windows.yml`):
  Wine does not give ConPTY clients their console handles, and lacks directory change
  notifications for the config watcher.
