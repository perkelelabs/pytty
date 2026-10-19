# Core API

How a frontend drives the shared core. Rust frontends (Windows, Linux) use `kukka-core`
directly; the Swift frontend goes through `kukka-ffi`, which wraps the same calls. Every
id is a plain `u64` (`id.get()`, `Id::from_raw`), every action has a stable string id,
and every snapshot is flat plain data, so the C ABI stays thin.

Crates, bottom up:

| Crate | Role |
|---|---|
| `kukka-pty` | PTY per platform: Unix (`posix_openpt` + `posix_spawn`, login shell, `TIOCSWINSZ`) and Windows ConPTY (sideloaded `conpty.dll`, kernel32 fallback) |
| `kukka-vt` | The terminal engine (libghostty-vt) behind kukka's own API: parsing, render state, input encoding, selection, search, OSC events |
| `kukka-core` | `Workspace` (windows, tabs, splits, actions, config), `Session` (one terminal), frame building, themes, shortcuts |
| `kukka-frame` | The plain-data `Frame` the core fills and the renderer draws |

## The frontend loop

```rust
use std::sync::Arc;
use kukka_core::{Notify, Workspace, WorkspaceEvent};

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
| `Workspace::new(config, notifier)` / `Workspace::load(path, notifier)` | Create; `load` reads the file (default location when `None`) and hot-reloads it. Both return diagnostics (unknown shortcuts, invalid colours, unreadable file). |
| `open_window(size)` | Window with one tab running the default profile. `size: Option<GridSize>`; `None` uses `[window] columns/rows`. Emits `WindowOpened` and `LayoutChanged`. |
| `windows()` | Open window ids. |
| `snapshot(window) -> WindowSnapshot` | The window as plain data (below). |
| `layout_rects(tab, area, gap) -> LayoutRects` | Pane and divider rectangles for a tab inside `area` (any unit), `gap` between panes. Zoomed tabs return only the focused pane. |
| `focused_pane(window)`, `window_of(pane)`, `pane_title(pane)` | Lookups. |
| `focus_pane(pane)` | Focus a pane (selects its tab). Clicks do this automatically through `mouse`. |
| `select_tab(window, tab)` | Select a tab (e.g. its tab button was clicked). |
| `move_tab_to(tab, Some(window) or None, index) -> Option<WindowId>` | Tab drag-reorder (same window), drag between windows, drag-out / "Move Tab to New Window" (`None` creates a window), "Merge All Windows" (move each tab). `index` is clamped; the moved tab becomes the destination's active tab and keeps its panes, splits and title. Emits `LayoutChanged` for both windows, `WindowOpened` for a new window and `WindowClosed` when the source lost its last tab. Returns the destination, `None` for an unknown tab or window. |
| `set_tab_title(tab, Some(title))` | User-set tab title; `None` follows the focused pane's title again. |
| `set_split_ratio(split, ratio)` | Divider drag. `DividerRect::ratio_at(x, y)` converts a pointer position. Clamped to 0.05..0.95. |
| `set_window_focused(window, focused)` | Forward native window focus (focus reports, hollow cursor). |
| `close_pane(pane)`, `close_window(window)` | Close and hang up; emptied tabs and windows close too (`WindowClosed`). |
| `set_appearance(Appearance::Light/Dark)` | Follow the system appearance; switches to `[light_theme]` when configured. |
| `session(pane) -> &Session` | The terminal behind a pane: rendering, resize, direct input. |
| `session_handle(pane) -> Arc<Session>` | The same session as a shared handle for a render thread (below). |

### Snapshot format

```rust
struct WindowSnapshot { id: WindowId, active_tab: usize, font_size: f32, tabs: Vec<TabSnapshot> }
struct TabSnapshot { id: TabId, title: String, focused: PaneId, zoomed: bool, nodes: Vec<LayoutNode> }
struct LayoutNode { parent: Option<u32>, kind: LayoutNodeKind }
enum LayoutNodeKind {
    Pane(PaneId),
    Split { id: SplitId, axis: Axis, ratio: f32, first: u32, second: u32 },
}
```

`nodes` is the split tree in pre-order: `nodes[0]` is the root, every split is followed by
its first subtree, then its second; `first`/`second`/`parent` are indices into `nodes`.
`Axis::Horizontal` puts the children side by side (vertical divider), `Axis::Vertical`
stacks them. `ratio` is the first child's share. The tab title is the user-set title or
the focused pane's terminal title.

`LayoutRects { panes: Vec<PaneRect { pane, rect }>, dividers: Vec<DividerRect { split, axis,
rect, split_rect }> }`: `rect` of a divider is the gap (hit testing, drawing),
`split_rect` the whole split (for `ratio_at`). Frontends either lay out native split views
from the snapshot's ratios or position pane views from `layout_rects`; both agree.

After the frontend sizes a pane view it calls `session.resize(GridSize { cols, rows,
cell_width, cell_height, padding_x, padding_y })` with its font metrics. New panes start
with an estimate (the source pane's size, halved for splits).

## Input

| Call | Does |
|---|---|
| `key(pane, &KeyEvent) -> bool` | Shortcut lookup first: a bound key performs its action (and its release is swallowed too); anything else is encoded for the terminal (kitty keyboard protocol, cursor/keypad modes, Option-as-Alt) and typing scrolls to the bottom. |
| `lookup_key(&KeyEvent) -> Option<Action>` | Just the lookup (e.g. to decide whether the IME may have a key). |
| `mouse(pane, &MouseEvent) -> MouseOutcome` | Reported to the program when it enabled mouse reporting (Shift overrides), otherwise selection (left button, double/triple click, Alt for block) and wheel scrolling (arrow keys on the alternate screen with DECSET 1007). A press focuses the pane. A finished selection emits `CopyToClipboard` for the Linux primary selection and, with `copy_on_select`, the clipboard. Returns `Reported`, `Selection`, `Scrolled` or `Ignored` (right/middle clicks: the frontend's context menu or primary paste). |
| `paste(pane, text) -> PasteOutcome` | Bracketed when the program asked, newlines as CR otherwise, unsafe control bytes stripped. With `confirm_paste` (default on) text that could run commands returns `NeedsConfirmation`: ask, then `paste_unchecked`. |
| `scroll(pane, delta_lines: f64) -> MouseOutcome` | Precise (trackpad) scrolling; negative scrolls up into history. Fractions accumulate per pane until a whole line is reached. Routed like wheel notches: wheel reports at the last pointer position when the program enabled mouse reporting, arrow keys on the alternate screen with DECSET 1007, otherwise the viewport scrolls. Convert pixel deltas with the pane's cell height. |
| `search(pane, needle) -> SearchStatus` | Literal, ASCII case-insensitive search of screen and scrollback; empty closes it. Matches are drawn as frame overlays. |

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

### Mouse events

`MouseEvent { action: Press | Release | Motion, button: Option<MouseButton>, mods, x, y }`,
with `x`/`y` in surface pixels from the pane's top-left corner (padding included), the
same units as `GridSize` cell sizes. Wheel notches are presses of `WheelUp`/`WheelDown`
(each scrolls three lines) or `WheelLeft`/`WheelRight` (only reported to programs).

## Actions

Every action has a stable id (the config-file spelling), an English title, its shortcuts
and a state:

```rust
ws.actions(target_pane) -> Vec<ActionInfo { action, id, title, shortcuts: Vec<KeyChord>, enabled, checked }>
ws.action_info(action, target_pane) -> ActionInfo
ws.perform_id("split:right", target_pane) -> Result<bool>   // or perform(Action, pane)
```

`perform` returns whether it did anything; results that need platform UI arrive as events.
`KeyChord::label(platform)` renders a shortcut (`⇧⌘T` on macOS, `Ctrl+Shift+T` elsewhere);
`KeyChord::key_name()` and `KeyChord::mods` give the parts for native menu key equivalents
(the key is the character it types, or a W3C code name such as `ArrowLeft` or `F11`).
`enabled` and `checked` reflect the target pane's state (a selection for `copy`, an open
search for `find_next`, a split tab for pane navigation, the zoom toggle, the selected
tab for `select_tab:N`).

| Id | Title | What happens |
|---|---|---|
| `new_window` | New Window | `WindowOpened`, new session |
| `new_tab` | New Tab | `LayoutChanged`; starts in the source pane's directory (OSC 7) |
| `split:right` `split:down` `split:left` `split:up` | Split Right... | `LayoutChanged`; new pane gets focus |
| `close_pane` `close_tab` `close_window` | Close Pane... | `LayoutChanged` / `WindowClosed` |
| `next_tab` `previous_tab` `move_tab:-1` `move_tab:1` | Next Tab... | `LayoutChanged` |
| `select_tab:1`...`select_tab:8`, `select_tab:0` (last) | Select Tab N | `LayoutChanged` |
| `focus_pane:left/right/up/down` `focus_next_pane` `focus_previous_pane` | Focus Pane Left... | `LayoutChanged` |
| `resize_pane:left/right/up/down` `equalize_panes` `toggle_zoom` | Move Divider Left... | `LayoutChanged` |
| `copy` | Copy | `CopyToClipboard` (disabled without a selection) |
| `paste` `paste_selection` | Paste... | `PasteRequested`; reply with `paste(pane, text)` |
| `select_all` | Select All | in the core |
| `find` | Find | `ShowFind`; the find bar calls `search` |
| `find_next` `find_previous` | Find Next... | `SearchUpdated` (next walks into older output) |
| `scroll_line_up/down` `scroll_page_up/down` `scroll_to_top/bottom` | Scroll... | in the core |
| `scroll_to_prompt:-1` `scroll_to_prompt:1` | Previous/Next Prompt | needs shell integration (OSC 133) |
| `clear_scrollback` | Clear Scrollback | at a prompt also clears the screen and has the shell redraw it |
| `reset_terminal` | Reset Terminal | RIS |
| `increase_font_size` `decrease_font_size` `reset_font_size` | Bigger... | `FontSizeChanged { window, points }` (per window, 6..72) |
| `toggle_fullscreen` | Toggle Full Screen | `ToggleFullscreen(window)` |
| `open_config` | Open Configuration | writes the template if missing, then `OpenConfig(path)` |
| `reload_config` | Reload Configuration | `ConfigReloaded` or `ConfigFailed` |
| `quit` | Quit | `Quit` (the frontend confirms and exits) |

Default shortcuts are Cmd-based on macOS (iTerm2 style: `cmd+t`, `cmd+d`, `cmd+shift+d`,
`cmd+alt+arrows`, `cmd+shift+up/down` for prompts, `cmd+1..9`) and Ctrl+Shift-based on
Windows and Linux (`ctrl+shift+t`, `ctrl+shift+o`/`e` to split, `ctrl+alt+arrows`,
`alt+1..9`, `f3`, `f11`), so plain Ctrl keys keep reaching the shell. The full tables are
`MAC_DEFAULTS` and `PC_DEFAULTS` in `crates/kukka-core/src/action.rs`; `[keybindings]` in
the config overrides them.

## Events

`poll_events() -> Vec<WorkspaceEvent>`:

| Event | Frontend does |
|---|---|
| `WindowOpened(id)` / `WindowClosed(id)` | Create / close the native window (quit after the last one where that is the platform norm). |
| `LayoutChanged(id)` | Re-read `snapshot(id)`, create views for new panes, drop views of closed ones, move focus. |
| `Pane { pane, event }` | Session events: `TitleChanged`, `CwdChanged(Cwd { path, host })`, `Bell`, `Notification { title, body }` (OSC 9/777), `Progress` (OSC 9;4), `ClipboardWrite { target, text }` (OSC 52, write only), `Semantic(SemanticMark)` (OSC 133 A/B/C/D), `ITerm2 { key, value }` (OSC 1337 pass-through), `ChildExited(ExitStatus)`. |
| `CopyToClipboard { text, target }` | Write the clipboard (`Standard`) or primary selection (`Primary`). |
| `PasteRequested { pane, target }` | Read that clipboard, call `paste(pane, text)`. |
| `ShowFind { pane }`, `SearchUpdated { pane, status }` | Show / update the find bar (`status.total_matches`, `status.selected`). |
| `FontSizeChanged { window, points }` | Re-rasterize, recompute grids, `resize` the panes. |
| `ToggleFullscreen(window)`, `OpenConfig(path)`, `Quit` | Platform actions. |
| `ConfigReloaded { warnings }`, `ConfigFailed(message)` | Show problems unobtrusively; the old config stays on failure. |

With `close_on_exit` (default on) a pane whose program exits is closed right after its
`ChildExited` event.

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

| Call | Does |
|---|---|
| `fill_frame(&mut Frame) -> Result<bool>` | Bring the pane's `Frame` up to date. Keep passing the same `Frame`: changed rows are rewritten and flagged `dirty`, the rest are untouched; `full_redraw` is set after resizes, scrolling, colour or theme changes. Colours are final (palette, bold-as-bright, inverse, faint, selection, minimum contrast). `cursor` is `None` when hidden or in the off blink phase; it is a hollow block while unfocused. `overlays` hold search matches and OSC 133 prompt marks (with exit status). `images`/`new_images`/`dropped_images` stay empty until inline images (M3). Returns whether anything visible changed. While the program holds rendering (synchronized output, DECSET 2026) the frame is left alone for up to one second. |
| `resize(GridSize)` | Reflow the grid and resize the PTY (SIGWINCH / ResizePseudoConsole). |
| `key`, `paste`, `paste_unchecked`, `mouse`, `write(bytes)` | Input (the workspace versions add shortcuts, focus and clipboard handling). |
| `focus(bool)`, `set_cursor_blink_on(bool)`, `cursor_blinking()` | Focus reports and the blink phase; run a blink timer only while `cursor_blinking()` is true. |
| `scroll(Scroll::Lines/Pages/Top/Bottom/Prompt(n))` | Viewport scrolling. |
| `scroll_lines(f64)` | Precise scrolling with wheel routing (what `Workspace::scroll` calls). |
| `needs_render()` | Something visible changed since the last `fill_frame`. |
| `close()` | Hang up and stop notifying while other handles live on (dropping the last handle does the same). |
| `select_all`, `clear_selection`, `has_selection`, `selected_text` | Selection; text is copied with soft wraps joined and trailing spaces trimmed. |
| `search`, `search_next(older)`, `search_status`, `search_active` | Search. |
| `hyperlink_at(x, y)` | OSC 8 link under a surface position (cells carry `Attrs::HYPERLINK`). |
| `title`, `cwd`, `child_pid`, `exit_status`, `hangup` | Session facts; dropping the session hangs up the child. |
| `set_theme(Theme)`, `clear_scrollback`, `reset` | Used by the workspace for config reloads and actions. |
| `poll_events` | The session's own events (the workspace drains these for you). |

## Configuration

One TOML file, everything optional, reloaded on save (editors that save by rename are
handled). Location: `$XDG_CONFIG_HOME/kukka/config.toml` (default
`~/.config/kukka/config.toml`) on macOS and Linux, `%APPDATA%\kukka\config.toml` on
Windows (`Config::default_path()`). Unknown keys are errors (typos do not pass silently);
invalid colours and shortcuts are warnings and keep the defaults. The commented template
(`crates/kukka-core/src/config_template.toml`, `config::TEMPLATE`) lists every option and
is written by the `open_config` action.

```toml
default_profile = "work"            # optional

[font]
family = "JetBrains Mono"           # default: the platform's monospace font
size = 13.0
ligatures = true
line_height = 1.0

[window]
columns = 100
rows = 30
padding = 6                         # points around the grid
opacity = 1.0
confirm_close = true

[terminal]
command = []                        # empty: login shell
cwd = "~"
env = { EDITOR = "nvim" }
scrollback_mb = 64                  # memory budget per session
cursor_style = "block"              # block, bar, underline
cursor_blink = false
option_as_alt = "none"              # macOS: none, left, right, both
copy_on_select = false
close_on_exit = true
confirm_paste = true
bold_is_bright = false
minimum_contrast = 1.0              # WCAG ratio; 1.0 is off
double_click_ms = 500

[theme]                             # #rrggbb, #rgb, rgb:rr/gg/bb or X11 names
foreground = "#d8dbe2"
background = "#1c1e24"
cursor = "#d8dbe2"
selection_background = "#3e475c"
palette = ["#1d1f21", "#cc6666"]    # ANSI 0-15, a prefix is fine
palette_overrides = { 208 = "#ff8700" }

[light_theme]                       # layered over [theme] while the system is light
background = "#fafafa"

[profiles.work]                     # overrides for sessions of this profile
command = ["/bin/bash", "-l"]
cwd = "~/work"
env = { AWS_PROFILE = "work" }
theme = { background = "#101820" }

[keybindings]                       # "shortcut" = "action id"; "unbind" removes a default
"cmd+shift+t" = "new_tab"
"cmd+k" = "unbind"
```

Shortcut syntax: modifiers `shift`, `ctrl`/`control`, `alt`/`opt`/`option`,
`super`/`cmd`/`command`/`win`, joined with `+`, then a key: a character as typed without
Shift (`cmd+shift+]`, not `cmd+}`), or `enter`, `tab`, `escape`, `backspace`, `delete`,
`insert`, `home`, `end`, `page_up`, `page_down`, `up`, `down`, `left`, `right`, `space`,
`plus`, `minus`, `equal`, `comma`, `period`, `slash`, `backslash`, `bracket_left`,
`bracket_right`, `f1`...`f24`.

Programmatic access: `Config::load(path)`, `Config::from_toml(text)`,
`config.theme(appearance, profile)`, `config.keybindings(platform)`,
`config.session_config(profile, appearance, size)`, `ConfigWatcher::watch(path, callback)`.

## Pure layout model

`layout::Tab` and `layout::WindowLayout` are the data structures behind the workspace and
usable on their own: `split(target, dir, new)`, `close(pane)`, `focus`, `neighbor(dir)`,
`focus_direction(dir)`, `focus_next(forward)`, `resize(dir, amount)`, `set_ratio(split,
ratio)`, `equalize()`, `toggle_zoom()`, `rects(area, gap)`, `snapshot(title)`; and per
window `add_tab`, `close_tab`, `close_pane`, `select_tab_number`, `cycle_tab`, `move_tab`.
Directional focus picks, among panes on that side that overlap the focused one, the
closest, then the one sharing the longest edge. Focusing another pane unzooms.

## Engine (`kukka-vt`)

`Vt` is kukka's terminal engine API; only `kukka-vt` touches libghostty-vt, pinned to
libghostty-rs `d2036ba` (Ghostty `3425025e`, 2026-10-04) through the vendored
`third_party/libghostty-vt-sys` (see its README). It covers: VT parsing with reflow on
resize, render state with per-row dirty tracking (two-phase: `begin_render` under the
lock, `finish` without it), scrollback with a byte budget, viewport scrolling including
prompt jumps (OSC 133 marks tracked as the content moves), selection gestures (click,
double/triple click, drag, block), literal search, key encoding (legacy, modifyOtherKeys,
kitty keyboard protocol), mouse encoding (X10/UTF-8/SGR/SGR-pixels, all tracking modes),
focus reports, paste encoding and safety, OSC 8 hyperlinks, synchronized output, replies
to DA1/2/3, DSR, XTVERSION, XTWINOPS size reports, colour-scheme reports, and events for
title, working directory, bell, OSC 9/777 notifications, OSC 9;4 progress, OSC 52 and
OSC 1337 Copy writes, OSC 133 marks and OSC 1337 pass-through. `default_palette()` and
`parse_color()` expose Ghostty's palette and colour syntax.

## PTY (`kukka-pty`)

`spawn(&Command, PtySize) -> Pty { reader, writer, master, child }`; each part can live on
its own thread. Unix: `posix_openpt` with `IUTF8`, and the child is started with
`posix_spawn` (`POSIX_SPAWN_SETSID`, signal dispositions and mask reset, only the PTY
inherited on macOS), opening the slave as its stdin so the PTY becomes its controlling
terminal. Not `fork`: forking the multithreaded app process can kill the child on macOS
(libSystem's atfork handlers abort when another thread is initialising a library). The
default command is the login shell (`$SHELL`, else the password database, started with a
leading dash); the environment gets
`TERM=xterm-256color`, `COLORTERM=truecolor`, `TERM_PROGRAM=kukka` and
`TERM_PROGRAM_VERSION`. `Child::wait` blocks without reaping first, so `hangup` (SIGHUP to
the process group) can never signal a recycled pid. Windows: ConPTY from a sideloaded
`conpty.dll` (with `OpenConsole.exe`) next to the executable when present, which also gets
`PSEUDOCONSOLE_GLYPH_WIDTH_GRAPHEMES` (0x08, current value from microsoft/terminal
`conpty-static.h`); otherwise kernel32's pseudo console with no flags. Default shell:
`pwsh.exe` on `PATH`, else Windows PowerShell, else `%COMSPEC%`.

## Known gaps (M0)

- Search is literal (libghostty search); regex search is not implemented yet.
- OSC 52 clipboard reads are ignored (writes are reported); the "read asks" flow is M2.
- Inline images (OSC 1337 File, kitty graphics, sixel) are M3; OSC 1337 payloads over
  64 KiB are dropped by the event sniffer until then.
- Idle scrollback compression is not scheduled yet (the byte budget bounds memory).
- macOS starts the login shell directly, not through `login(1)` (no utmp entry or
  "Last login" line).
- ConPTY is compile- and link-checked from macOS; runtime tests need real Windows (Wine
  does not give ConPTY clients their console handles, and lacks directory change
  notifications for the config watcher).
