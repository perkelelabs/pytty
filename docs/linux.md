# Linux frontend

`apps/linux` (crate `kukka-linux`, installed binary `kukka`, app id `dev.kukka.Kukka`, same as
the macOS bundle id). Rust + `gtk4` 0.11 + `libadwaita` 0.9, targeting GTK 4.22 and
libadwaita 1.9 (Fedora 44 / GNOME 50), driving `kukka-core` and `kukka-render`. Build and
verify with `scripts/linux.sh`; see [building.md](building.md#linux-docker).

## Principle: the core is the only model

The frontend keeps no layout, action or keybinding state of its own. `kukka_core::Workspace`
(owned by `KukkaApplication`) holds windows, tabs, splits, focus, actions, shortcuts and
config; GTK mirrors it:

- Every user gesture goes to the core (`key`, `mouse`, `scroll`, `perform_id`,
  `select_tab`, `move_tab_to`, `set_split_ratio`, `close_window`...).
- The core's notifier hops to the main loop (`MainContext::spawn_with_priority`, never
  synchronous), marks the pane dirty and drains `poll_events`; `LayoutChanged` re-reads
  `snapshot(window)` and `KukkaWindow::sync` reconciles pages and panes.
- Workspace access goes through `app::with_ws(|ws| ...)` (a `RefCell` borrow). Never call
  GTK inside it: GTK can re-enter our handlers. Collect, return, then act.

## Source layout

| File | What |
|---|---|
| `src/main.rs` | Entry point; non-Linux hosts get a stub `main` so `cargo build --workspace` works on macOS |
| `src/shell.rs` | POSIX quoting for dropped file paths |
| `src/a11y_text.rs` | Accessible-text math: screen text, offsets, word/line boundaries, minimal diffs |
| `src/ui/app.rs` | `KukkaApplication`: owns the `Workspace`, notifier, event pump, window/pane registries, clipboard and paste confirmation, notifications, progress, config diagnostics, quick terminal (layer-shell) |
| `src/ui/window.rs` | `KukkaWindow`: header bar, `AdwTabBar`/`AdwTabView`/`AdwTabOverview` mirroring core tabs, regex find bar, toasts, `win.do('<core action>')` |
| `src/ui/tab.rs` | `TabContent`: one core tab; places its panes and dividers at `Workspace::tab_rects` |
| `src/ui/pinned.rs` | `PinnedSplit`: the window's content area; places the shared group at `Workspace::pinned_rects`, the tab view in the rest |
| `src/ui/pane.rs` | `PaneView`: one pane's view (title bar with pin button and drag handle, terminal in a `GtkGraphicsOffload`), drop target for dragged panes |
| `src/ui/split.rs` | `Divider` (line + grip, drags set split ratios) and the allocation maths, shared by the two |
| `src/ui/terminal.rs` | `TerminalWidget`: one pane; keys through the IME, mouse, scroll, drop, frame-clock rendering, pre-edit |
| `src/ui/render.rs` | `PaneRenderer`: `kukka-render` dmabuf target into `GdkDmabufTexture`, offscreen + `GdkMemoryTexture` fallback |
| `src/ui/keys.rs` | GDK key event to core `KeyEvent`; core `KeyChord` to GTK accelerator strings (display only) |
| `src/ui/menus.rs` | Primary, terminal and tab menus built from core action ids, titles and shortcuts |
| `src/ui/preferences.rs` | `AdwPreferencesDialog` generated from the config schema |
| `src/ui/hotkey.rs` | GlobalShortcuts portal client (ashpd) |
| `src/ui/debug.rs` | `KUKKA_DEBUG_SCRIPT` / `KUKKA_SCREENSHOT` scripted test hooks |
| `screenshots/*.steps` | Scripts for `scripts/linux.sh screenshot <name>` |
| `../../docker/a11y-check.py` | AT-SPI check run from the `a11y` preset |
| `data/` | Desktop file and scalable app icon |

## Widget tree

```
KukkaWindow (AdwApplicationWindow)            one per core WindowId
  AdwTabOverview                               live thumbnails, "New Tab" -> core new_tab
    AdwToolbarView
      AdwHeaderBar                             new tab | AdwWindowTitle (active tab title) | AdwTabButton, primary menu
      AdwTabBar                                autohides with one tab; drag to reorder, between windows, or out
      GtkSearchBar                             find: entry, "n of m", regex and case toggles, previous/next
      AdwToastOverlay
        PinnedSplit                            tab view + the window's pinned pane, at pinned_rects
          AdwTabView                           pages mirror core tabs; its own shortcuts are disabled
            TabContent                         one per core TabId
              PaneView                           one per core PaneId of the tab, at tab_rects
              GtkSeparator + grip                one per split, drag -> set_split_ratio
          TabContent                           the pinned group and its internal dividers
          GtkSeparator + grip                  between it and the tabs, drag -> set_split_ratio

PaneView (GtkOverlay; the overlay is the drop highlight)
  GtkBox (vertical)
    GtkCenterBox .kukka-pane-title           title bar, while TabSnapshot::title_bars: title | pin
    GtkGraphicsOffload > TerminalWidget
```

### Pane title bars

`window.pane_title_bars` (`split`, `always`, `never`) is the core's: `TabSnapshot::title_bars`
says whether the panes of a tab show their bar (the pinned pane follows the active tab), and
every sync applies it. The bar is inside the pane's rectangle, so the terminal gets the rest
and the session resizes with it.

- **Title**: `pane_title`, refreshed on `TitleChanged`; dimmed with the pane.
- **Pin button** (`view-pin-symbolic`, flat toggle): performs `pin_pane` on its pane. It is
  lit and shown as `action_info(PinPane, pane)` says (`checked`, `enabled`).
- **Click** focuses the pane (`focus_pane`); **right click** focuses it and opens a menu
  (Zoom, Show Pane in All Tabs with their check marks, Close Pane).
- **Drag** moves the pane: a `GtkDragSource` on the bar carries the pane id as a private
  boxed type (`KukkaPaneDrag`, so only panes of this process take it, in any window), and
  every `PaneView` is a `GtkDropTarget`. While hovering, the half nearest the pointer
  (`PaneRect::drop_side`) is highlighted; the drop calls `move_pane`. The pane itself and
  the pinned pane show no highlight and refuse the drop (the core refuses them too).
  Hovering a tab in the tab bar selects it (`AdwTabBar` extra drop target), to drop on a
  pane of another tab.

### Pinned pane

The pinned subtree shares the window with the native tab view. Splitting a pinned pane
adds a terminal and a draggable divider to that subtree in every tab.

- `PinnedSplit` allocates the shared group, outer divider and tab view using
  `Workspace::pinned_rects`. Each page lays out its own subtree with `tab_rects`.
  The group's `TabContent` uses `pinned_group_rects` for its panes and internal dividers.
- The group stays in place across tab switches and beside a zoomed tab pane. The tab
  overview's thumbnails contain the tabs' own panes.
- Pinning, swapping and unpinning transfer the existing pane views between containers.
  Dragging a pinned member out moves its view. The group refuses drops.
- Keyboard focus and dimming follow the focused member. Pinned members follow the
  active tab's title bar setting. As with a single pinned pane, their status is visible
  in the dock and does not mark any tab in the Linux tab bar.

Dialogs are `AdwDialog`s: `AdwPreferencesDialog`, `AdwShortcutsDialog` (generated from
`ws.actions()` and their core shortcuts) and `AdwAboutDialog`.

## Configuration

- **Preferences are generated from the schema.** `ws.config().options()` lists every option
  with its section, title, help, kind, default and value; `preferences.rs` only decides which
  sections go on which page (Appearance, Terminal, Hotkey Window, Other) and maps each
  `OptionKind` to a row: `Bool` to `AdwSwitchRow`, `Integer`/`Float` to `AdwSpinRow`,
  `Choice` and `ColorScheme` (from `color_schemes`) to `AdwComboRow`, `Color` to a
  `GtkColorDialogButton`, `FontFamily` to a monospace-filtered `GtkFontDialogButton`,
  `Text`/`Shortcut`/`TextList` to `AdwEntryRow`; colour lists and tables are edited in
  the file. Every edit is `ws.set_config(key, value)`: validated, written with the user's
  comments kept, applied at once (`ConfigReloaded`). Errors show as a toast in the dialog.
- **Problems** (`Workspace::load` diagnostics, `ConfigReloaded` warnings, `ConfigFailed`)
  show as an `AdwBanner` in every window (`path:line:column: message`, "Open
  Configuration" runs `open_config`) and clear on the next clean load.
- **Fonts**: `ws.font_config(window)`; the frontend has no font mapping of its own.
- **Appearance**: `theme.appearance` drives `AdwStyleManager` (system, force dark, force
  light) for the chrome; while it follows the system, `notify::dark` feeds
  `set_appearance`, so the core picks `theme.dark` or `theme.light` live.
- **Window**: `window.opacity` below 1 makes the window background transparent (CSS class
  `kukka-translucent`) so the renderer's translucent background shows through.
  `window.blur` is not available to GTK clients (KDE's blur protocol is not exposed; GNOME
  has none).
- **Notifications** (`[notifications]`): OSC 9/777 notifications and the core's own
  long-command notices (it times OSC 133 `C` to `D` and posts a `Notification`) become a
  `GNotification` when the pane is not in view (window inactive or another pane focused), a
  toast otherwise unless `only_when_unfocused`. `bell` plays the system bell
  (`gtk_widget_error_bell`), flashes the pane, both or neither; `bell_attention` sends a
  notification for bells in background panes (GTK 4 has no urgency hint).
- **Tab status** (`StatusChanged`, `Progress`): each tab shows its most urgent pane status
  from `session.status()`: blocked (question icon), error or failed progress (error icon),
  done (check mark), working or OSC 9;4 progress (spinner, percentage as tooltip); the
  record's app, title and message are the tooltip. Blocked, error and done tabs ask for
  attention (`AdwTabPage:needs-attention`) until selected. The average determinate progress
  also goes to `com.canonical.Unity.LauncherEntry.Update` on the session bus
  (`application://dev.kukka.Kukka.desktop`), which Dash to Dock, Ubuntu Dock and KDE's
  task manager show on the app icon.
- **Clipboard** (`[clipboard]`): the core enforces `osc52_write`, `copy_on_select` and
  `confirm_paste`. OSC 52 reads arrive as `ClipboardReadRequest { target, confirm }`; with
  `confirm` (`osc52_read = "ask"`) an `AdwAlertDialog` asks first, then the clipboard text
  (or nothing on Deny) goes back through `answer_clipboard_read`.
- **Closing with programs running** (`window.confirm_close`): every close goes through the
  core: the `close_pane` / `close_tab` / `close_window` / `quit` actions, the window close
  button (`close_window`) and tab close buttons (`close_tab`). On busy targets the core emits
  `AppUi::ConfirmClose(id)`; the app reads `close_request(id)`, names the programs
  (`foreground_process`), asks with an `AdwAlertDialog` ("2 programs are still running:
  sleep, vim") and answers `confirm_close(id, proceed)`. A confirmed quit arrives as `Quit`
  and is not asked again.
- **Session restore**: the first activation calls the core's `restore_on_launch()` (it
  checks `[restore]`) and, if windows came back, sizes them from `window_frame` (Wayland gives
  clients no position); otherwise it opens a new window. Window size changes go to
  `set_window_frame`; `shutdown` calls `save_on_quit()`.
- **Programs outlive the app** (`[restore] processes`, default on; the model is in
  [architecture](architecture.md#the-pty-daemon)): at startup the app enables the pty
  daemon the core finds (`Workspace::find_process_daemon`: `kukka-ptyd` next to the
  executable in a build tree, `/usr/libexec/kukka-ptyd` from the packages, or
  `KUKKA_PTYD`). Panes then run in the daemon and quitting leaves their programs running;
  the next launch attaches to them. The daemon's socket, lock and log are in the state
  directory (`~/.local/state/kukka/ptyd-v1.sock`, `ptyd-v1.lock`, `ptyd.log`).
  `quit_and_end_programs` is in the command palette and can be bound. Without the daemon
  binary (a bare `cargo build -p kukka-linux`) programs end with the app. Scripted runs
  (`KUKKA_DEBUG_SCRIPT`) end the programs when they quit unless the script has a
  `keep-programs` step. In the Flatpak the daemon is the host agent's `--ptyd` mode on the
  host (below, "The pty daemon and systemd").
- **Downloads** (`Event::Download { name, data }`, OSC 1337 File `inline=0`): never saved
  silently. A `GtkFileDialog` save dialog opens in Downloads with the program's file name
  (last path component only); cancelling discards the data.
- **Inline images** (OSC 1337 `inline=1`, kitty graphics, sixel) arrive in the `Frame` and
  are drawn by the renderer; the frontend has no image code.
## Accessibility

`TerminalWidget` has the `terminal` role and implements `GtkAccessibleText` (GTK 4.14+)
over the core's `Session::accessibility_text()`: the viewport text, the cursor and the
selection as character offsets. AT-SPI clients (Orca, Accerciser) read it by range,
character, word and line (`a11y_text.rs`, unit-tested). After frames, at most every 250 ms,
the widget reports one replaced range (the minimal diff, usually appended output), caret
moves and selection changes, so screen readers hear only what changed.

## Scripting socket

`KukkaApplication` starts `kukka_ipc::Server` after `Workspace::load` (if another instance
owns the socket it logs and carries on) and drains it at the start of every event pump,
before `poll_events`; `AppRequest::ToggleHotkeyWindow` toggles the quick terminal and
`AppRequest::Notify` sends a `GNotification`. The installed `kukka` binary is also the CLI
(`kukka_cli::run` in `main.rs`, docs/scripting.md); `kukka --toggle-quick-terminal` uses the
socket when an instance is running and falls back to GApplication activation otherwise.

## Tabs and windows

| Gesture | Core call |
|---|---|
| Click a tab | `select_tab` |
| Close button / tab menu "Close" | `close_tab` (the page closes when the core says so) |
| Drag to reorder | `move_tab_to(tab, Some(this window), index)` |
| Drop on another window's tab bar | `page-attached` there: `move_tab_to(tab, Some(that window), index)` |
| Drag out / "Move to New Window" | a pending `KukkaWindow` receives the page, calls `move_tab_to(tab, None, 0)` and adopts the window id the core returns |
| Overview "New Tab" | `new_tab`, then the pump runs synchronously to return the new page |
| Window close button | `close_window` |

Moving pages keeps their `TabContent` and terminal views (renderer, frame, IME state).

## Actions, keyboard and menus

- **Shortcuts are the core's.** `TerminalWidget` turns each GDK key event into a core
  `KeyEvent` (`KeyCode::from_xkb`, modifiers, consumed modifiers, unshifted character from
  `gdk_display_translate_key`, press/repeat/release) and calls `Workspace::key`, which runs
  bound actions and encodes everything else (legacy, kitty keyboard protocol). GTK gets no
  accelerators; a window-level key controller does the same lookup when focus is outside a
  terminal (header bar buttons). Defaults are Ctrl+Shift based; `[keybindings]` overrides.
- **Input method.** Bound keys (`lookup_key`) never reach the IME. Other keys go through
  `GtkIMMulticontext::filter_keypress` first: text committed during it becomes the key
  event's `text`; filtered keys without a commit are composing (dead keys, pre-edit) and stop
  there; asynchronous commits are written as text. Pre-edit is drawn underlined at the
  core's cursor cell, which is also the IME candidate-window position.
- **Menus** (`menus.rs`) list core action ids; items activate `win.do('<id>')` with the
  core's title and show its shortcut as a display-only `accel` attribute. They are rebuilt
  on `ConfigReloaded`. Preferences (`ctrl+,`), Keyboard Shortcuts, Command Palette, Find in
  All Panes and Toggle Hotkey Window are core actions that come back as
  `WorkspaceEvent::Ui`; the frontend only shows the UI. Toggles (`menus::TOGGLES`:
  `toggle_zoom`, `pin_pane`) are stateful window actions (`win.toggle-zoom`, `win.pin-pane`)
  that perform the core action; every sync sets their check mark and sensitivity from
  `action_info` for the focused pane. Frontend-only items: About, Move to
  New Window, the tab overview button.
- **Command palette** (`palette.rs`, Ctrl+Shift+P): the core's `palette_items(query)`
  (enabled actions, open tabs, profiles, colour schemes; fuzzy-ranked by the core) in a
  `GtkListView`, re-queried on every keystroke. Matched characters (`matched`) are bold,
  shortcuts are keycaps in the core's `shortcut_label` order (Ctrl+Shift+O); Up/Down move
  the selection from the search field, Enter or a click runs `run_palette_item`.
- **Find in All Panes** (`global_find.rs`): `search_all` on every edit (after the search
  delay), one row per pane with its match count and the newest match in context (bold);
  activating a row calls `reveal_match`. `SearchUpdated` refreshes the rows from
  `search_results()` while panes search their history.
## Terminal pane

- **Crash containment.** The frame tick runs rendering under `catch_unwind`: a panic there
  (for example a wgpu validation error) would otherwise unwind into GTK and abort the whole
  app. A failed pane logs, gets a fresh renderer (twice at most), then keeps its last frame.
- **Rendering.** Each pane has a `Session` handle (`session_handle`) and its own
  `PaneRenderer`. `Notify::Pane` calls `queue_frame()`, which installs a one-shot frame
  clock tick; the tick resizes if needed, calls `fill_frame` only when `needs_render()`,
  renders, and swaps the texture. Idle panes cost nothing.
- **Textures.** Preferred: the renderer's dmabuf target, wrapped in a `GdkDmabufTexture`
  (AB24, LINEAR, premultiplied) whose release callback returns the buffer through a queue
  drained before the next render; the pane sits in `GtkGraphicsOffload`. Fallback
  (`KUKKA_RENDER=offscreen`, or the driver cannot export, e.g. no `/dev/udmabuf`):
  offscreen render + `read_pixels` into a `GdkMemoryTexture`.
- **Size and scale.** Device pixels = allocation x `GdkSurface::scale()` (fractional,
  updated on `notify::scale`). The renderer computes the grid (`grid_size_for`, padding from
  `[window] padding`), and `Session::resize` gets cols, rows, cell size and padding. Font
  family, ligatures and line height come from `[font]`, the size from the window snapshot
  (`FontSizeChanged` re-rasterizes).
- **Drawing 1:1.** The texture is device-sized, so each texel must land on one device
  pixel. At fractional scales a pane's origin can fall between device pixels (a 46 px header
  at 1.25 puts it at 57.5), so `device_aligned_rect` snaps the origin down to the device grid
  (`compute_point` to the native plus `surface_transform`) and sizes the rect as texture /
  scale. It is drawn with plain `append_texture`: `append_scaled_texture(.., Nearest, ..)`
  makes GSK render the node into a logical-size offscreen at any scale but 1 and upscale
  that, which blurs text and drops hairlines (box drawing). See Verification for the check.
- **Mouse.** A legacy event controller forwards press, release and motion in surface
  pixels to `Workspace::mouse` (selection, click counting, reporting, focus). `Ignored`
  right clicks open the context menu, middle clicks paste the primary selection.
- **Links.** While the link modifier (`ws.link_modifier()`, Ctrl) is held, motion calls
  `set_hover(pane, cell)` so the link under the pointer is underlined (pressing or
  releasing Ctrl updates it in place); Ctrl-click calls `open_link` instead of selecting.
  `OpenUrl` goes to `GtkUriLauncher`; `OpenFile { path, line, column }` runs
  `config.editor_command` (in a new tab with `links.editor_in_terminal`, through
  `perform_with(NewTab, SpawnOptions { command })`), or `GtkFileLauncher` when no editor is
  set. The pointer follows `session.mouse_shape()` (a hand over links, OSC 22 shapes).
- **Scroll.** Touchpad pixels / cell height and wheel notches x 3 go to
  `Workspace::scroll` as fractional lines; the core routes them (scrollback, mouse
  reporting, alternate-screen arrows).
- **Clipboard.** `CopyToClipboard` / OSC 52 writes set the clipboard or primary
  selection; `PasteRequested` reads it and calls `paste`; `NeedsConfirmation` shows an
  `AdwAlertDialog` before `paste_unchecked`. Dropped files are shell-quoted and pasted.
- **Dim inactive panes.** Panes other than the focused one (the pinned pane included) get
  a background veil of `window.dim_inactive_panes` opacity (0 turns it off).
- **Per-pane appearance.** `PaneAppearanceChanged` (automatic profile switching, `kukka
  set-badge`) re-reads `ws.pane_font_config(pane)` for the renderer. Badges and the visual
  bell are drawn by the renderer from the frame; the frontend only plays the bell sound.
- **Cursor blink** runs a 600 ms timer only while the pane has focus and
  `cursor_blinking()` is true.
- **Find** (`ShowFind`): `search_query` on every edit with the regex and case toggles;
  invalid patterns show the error; the count refreshes from `search_status()` after each
  rendered frame of the searched pane.

## Texture path findings (2026-10-19, Docker fedora:44, Mesa 26.2.4 lavapipe)

Probed with a throwaway program (wgpu 30.0.1 + ash 0.38 + gtk4 0.11.5) under headless weston:

- **wgpu headless on lavapipe works**: Vulkan adapter "llvmpipe", offscreen render + buffer
  readback of a 64x32 RGBA8 target in about 1 ms.
- **dmabuf export needs `/dev/udmabuf` and `/dev/dma_heap/system`** in the container. Without
  them lavapipe reports LINEAR RGBA8 `DMA_BUF` memory as importable only. The colima VM kernel
  has both, so `scripts/linux.sh` passes them by default (`KUKKA_NO_DMABUF=1` disables). With
  them: wgpu enables `VK_KHR_external_memory_fd` itself, `VULKAN_EXTERNAL_MEMORY_DMA_BUF`
  (import) becomes available, and exporting works.
- **Export recipe that works**: ash `VkImage` R8G8B8A8_UNORM, `LINEAR` tiling,
  `ExternalMemoryImageCreateInfo(DMA_BUF)`, dedicated `ExportMemoryAllocateInfo(DMA_BUF)`
  allocation, `vkGetMemoryFdKHR`, offset/stride from `vkGetImageSubresourceLayout`; wrap with
  `hal::vulkan::Device::texture_from_raw(.., TextureMemory::External)` +
  `wgpu::Device::create_texture_from_hal`, render into it with ordinary wgpu passes. wgpu 30
  only has dmabuf *import* (needs `VK_EXT_image_drm_format_modifier`), so export stays ours.
  Real GPUs should prefer an optimal-tiling image with a DRM modifier
  (`VK_EXT_image_drm_format_modifier`) negotiated against `gdk_display_get_dmabuf_formats()`.
- **GTK side works**: GDK advertises 160 dmabuf formats including `AB24` (ABGR8888, i.e.
  Vulkan RGBA8) with the LINEAR modifier; `GdkDmabufTextureBuilder` builds the texture and its
  pixels match (GL and Vulkan GSK renderers, and cairo via the mmap downloader).
- **Offload**: inside `GtkGraphicsOffload` GTK creates the subsurface, and with
  `GDK_DEBUG=force-offload` it attaches the dmabuf texture to it. With default heuristics it
  composited instead in this setup (probably because the test texture was scaled 64x32 to
  1024x640). This still needs checking on real hardware with 1:1 textures.
- **Interim `GdkMemoryTexture` path** (until export lands, and as the fallback when the
  driver cannot export): render to a wgpu texture, `copy_texture_to_buffer` into one of 2-3
  persistent `MAP_READ` staging buffers (row pitch is 256-aligned, pass it as the stride; no
  repacking), map and wrap the bytes in `glib::Bytes`, build with `GdkMemoryTextureBuilder`.
  Use `set_update_texture(previous)` + `set_update_region(dirty rows)` (GTK 4.16+) so GTK
  uploads only the damaged rows (`Frame` already carries per-row dirty flags). Format:
  `R8g8b8a8Premultiplied` for `Rgba8Unorm` (premultiplied matters once `background_opacity`
  is below 1). Map after the GPU finishes (`device.poll`) on the frame tick; the copy is
  milliseconds on lavapipe for a full window.

## Quick terminal and global hotkey

Research (2026-10): a global hotkey on Linux has two halves, with different support.

1. **Triggering from anywhere**: the xdg-desktop-portal **GlobalShortcuts** portal (v2).
   Supported by GNOME 48+, KDE Plasma 5.27+, Hyprland (with xdg-desktop-portal-hyprland).
   Not supported by wlroots compositors (Sway, river: xdg-desktop-portal-wlr has no
   implementation). The app proposes a trigger (we suggest F12); the desktop shows an approval
   dialog and owns the final binding, which the user changes in desktop settings (or through
   `ConfigureShortcuts`, portal v2). `Activated` carries an `activation_token` we pass to
   `gtk_window_set_startup_id` so Wayland focus-stealing prevention lets the window take focus.
   The trigger is `hotkey.shortcut` (default `ctrl+grave`, converted to the XDG format,
   e.g. `CTRL+grave`); the session is re-created when it changes, and an empty shortcut
   turns it off. Preferences > Hotkey Window shows the portal status.
2. **Fallback everywhere** (Sway, X11 WMs, or portal disabled): `kukka --toggle-quick-terminal`
   asks the running instance over the scripting socket (or starts kukka showing the quick
   terminal), so it can be bound as a custom shortcut in any desktop. The desktop file also
   exposes it as a jump-list action (`app.toggle-quick-terminal` over D-Bus).
3. **Drop-down placement**: Wayland gives clients no window positioning, so a quake-style
   panel needs `wlr-layer-shell`, which KDE, wlroots compositors and Hyprland support but
   **GNOME/Mutter does not** (Ghostty documents the same limitation). Where
   `gtk_layer_is_supported()` (`gtk4-layer-shell` 0.8 over the C library 1.3), the quick
   terminal is a layer surface on the top layer, keyboard on demand, anchored per
   `hotkey.position` (an edge spanning the screen, centred, or full screen) and sized by
   `hotkey.size` percent of the monitor; `hotkey.screen = primary` pins it to the first
   monitor, `pointer`/`focused` leave it to the compositor. Elsewhere (GNOME, X11) it is a
   plain window of the same size, placed by the window manager (GTK 4 cannot position
   windows on X11 either). On X11 the layer-shell probe is skipped: gtk4-layer-shell asserts
   on a non-Wayland display. `hide_on_focus_loss` hides it on deactivation everywhere.
   `animation_ms` and `all_workspaces` need compositor support we do not have yet.

## X11

GTK picks X11 when there is no Wayland display (or with `GDK_BACKEND=x11`); nothing in kukka
is Wayland-only except the layer-shell quick terminal. Verified (2026-10-20) with
`COMPOSITOR=x11 scripts/linux.sh screenshot x11`: Xvfb + openbox, GTK's GL renderer over
EGL (llvmpipe), and the pane still gets the dmabuf texture path.

- **Keyboard**: real X key events from `xdotool` reach the shell.
- **Clipboard**: a selection copied in kukka reads back through `xclip` from both CLIPBOARD
  and PRIMARY; text another X client owns pastes into the pane.
- **Input method**: ibus (GTK 4's ibus module, sync mode) with the Hangul engine; the
  pre-edit is drawn at the cursor, and Return commits the last syllable and then runs the
  line. ibus commits a finished pre-edit *during* `filter_keypress` of a key it does not
  take, so that text goes to the shell before the key (`TerminalWidget::on_key`).
- **Hotkey fallback**: an openbox key binding (Ctrl+grave) runs `kukka
  --toggle-quick-terminal`: the first press shows the quick terminal (plain window, 45 %
  of the screen high, focused), the second hides it.

## Packaging and Flatpak

Native packages and the Flatpak are built by `scripts/linux.sh package` (see
[building.md](building.md#linux-packages)). App id `dev.kukka.Kukka` everywhere; the desktop
file is `DBusActivatable`, so desktop actions arrive as the app's `new-window` and
`toggle-quick-terminal` GActions.

**Flatpak** (`apps/linux/flatpak/dev.kukka.Kukka.yml`, GNOME 51 runtime, offline build from
`cargo-sources.json` and Ghostty's `zig-packages.json` at the pinned commit): a terminal in a
sandbox must run the user's shell on the host. kukka follows Ptyxis: `kukka-pty`'s
`flatpak` module starts `kukka-host-agent` on the host (`flatpak-spawn --host --watch-bus
--forward-fd=3 <app-path>/libexec/kukka-host-agent --socket-fd=3`, `app-path` from
`/.flatpak-info`), which opens the PTYs and spawns the shells there with the native Unix
code and passes each PTY master back with `SCM_RIGHTS`. Reading, writing and resizing then
use the descriptor directly; foreground process, process working directory, the default
shell and exit statuses come from the agent, because host PIDs are invisible in the
sandbox. The agent is a static musl binary, so it runs against any host's libc. If it does
not say hello within 3 s, terminals run inside the sandbox. Finish args: `--device=dri`,
`--device=all` (host PTYs), Wayland/X11, `--talk-name=org.freedesktop.Flatpak`
(`flatpak-spawn --host`) and `--filesystem=xdg-config/kukka:create` (the host's config; the
core prefers `$HOST_XDG_CONFIG_HOME` in Flatpak). `KUKKA_PTY_NATIVE=1` forces in-sandbox
terminals, `KUKKA_HOST_AGENT` overrides the agent path.

### The pty daemon and systemd

With `[restore] processes` the programs of the panes belong to the pty daemon
([architecture](architecture.md#the-pty-daemon)), in the native packages and in the
Flatpak. Where they live decides what a quit, a crash and a logout do to them:

| | Native (deb, rpm, build tree) | Flatpak |
|---|---|---|
| The daemon is | `/usr/libexec/kukka-ptyd` | `<app-path>/libexec/kukka-host-agent --ptyd`, on the host |
| Started by | the app (`posix_spawn`, own session) | the app through `flatpak-spawn --host`, without `--watch-bus` |
| Starts in the control group of | the app's unit (`app-*.scope`, or `dbus-...dev.kukka.Kukka@N.service` when D-Bus activated) | `flatpak-session-helper.service` |
| Socket | `~/.local/state/kukka/ptyd-v1.sock` | `~/.var/app/dev.kukka.Kukka/.local/state/kukka/ptyd-v1.sock` (the same path in the sandbox) |

Both starting places are wrong for something that must outlive the app: systemd kills what
is left in a service's control group when the service stops (a D-Bus activated kukka is
one, and so is the session helper, which is `PartOf=graphical-session.target` and stops at
logout). So on a systemd host (`/run/systemd/system` exists):

- **The daemon** asks the user manager for a transient scope holding itself
  (`kukka-spawn-<uuid>.scope`, description "Kukka terminal: kukka-ptyd", in
  `app-dev.kukka.Kukka.slice`) before it listens, and waits at most 500 ms for it.
- **Each program** starts through the daemon's `--scope-exec` launcher (the same code as
  the host agent's, `kukka-pty`'s `scope` module), which gets a `kukka-spawn-<uuid>.scope`
  of its own in the same slice and then execs the program. One scope per pane also means
  `systemd-oomd` ends one pane, not all of them, and one drop-in for the slice limits them
  all.
- The scopes have no `PartOf=`. If the user manager does not answer, the daemon or the
  program stays in the control group it started in; nothing fails because of a scope.

What then happens to a pane's program:

| Event | The program |
|---|---|
| Quit (`quit`) | keeps running in its scope; the next launch attaches to it |
| `quit_and_end_programs`, closing its pane | is hung up |
| The app crashes or is killed, its unit is stopped | keeps running; the next launch shows it |
| The app is updated (package or Flatpak) | keeps running under the old daemon, which serves the new app while the protocol's major version is the same |
| Logout | keeps running if the user's systemd manager does: with `loginctl enable-linger`, or while another session of the user is open. Otherwise the manager stops after the last session ends and takes every scope with it, the shells too |
| Host without systemd | daemon and programs stay in the session they started in; logout does to them what it does to any background process (`KillUserProcesses`) |

This was decided deliberately: a program in the daemon follows the rule the Flatpak's pane
scopes already set for a detached tmux server (it survives the logout when linger is on),
and it now applies to the pane's shell too, which is the point of `processes`. The native
packages get the same protection as the Flatpak. A daemon without linger does not survive
the user manager; kukka does not turn linger on for the user.

Tested: the launcher's argument form (`kukka-pty`), the launcher itself without a user
manager and, where one answers, the scope it lands in
(`crates/kukka-host-agent/tests/scope_exec.rs`, which skips that case in Docker), and the
daemon end to end without systemd (`crates/kukka-ptyd/tests`, in the container).
`docker/flatpak-test.sh` runs the installed Flatpak twice: the second launch must show the
first one's shell. Not tested: the scopes under a real user manager, and a logout.

Build notes: Flathub's `rust-stable` extension (rustc 1.98.0) ships no musl standard
library, so the manifest adds the matching official `rust-std` musl archive (sha256-pinned,
bump it with the extension) as the agent's sysroot; the app itself builds with the plain
extension.

### Before publishing

Open items for a Flathub (or other public) release; `flatpak-builder-lint` reports all of
them, everything else lints clean. Deferred while the repository is private.

- **App id domain**: `dev.kukka.Kukka` implies `kukka.dev`, which must be reachable and
  verifiable by Flathub; otherwise the id becomes `io.github.matti.kukka` (and the macOS
  bundle id, desktop file, D-Bus names and icons follow).
- **Flathub exceptions**: `--talk-name=org.freedesktop.Flatpak` (shells on the host; Ptyxis
  and Ghostty have the same exception) and `--filesystem=xdg-config/kukka:create` (the host's
  config file).
- **Screenshots**: the AppStream metainfo needs `<screenshots>` with publicly hosted images.
- **Release metadata**: maintainer contact for the deb (left out on purpose so far).

## Verification

```
scripts/linux.sh test                        # unit tests (workspace) + desktop-file-validate
scripts/linux.sh screenshot tour             # acceptance tour -> build/linux/tour-*.png
scripts/linux.sh screenshot splits           # second tab split three ways, left pane focused
scripts/linux.sh screenshot pinned           # pin_pane through tabs, focus, zoom, swap, unpin; `panes` prints each step
scripts/linux.sh screenshot pane-bars        # title bars only with >1 pane in view, pin button, pane move (`move-pane` = the drop's code path)
scripts/linux.sh screenshot find             # regex search with highlights and "n of m"
scripts/linux.sh screenshot prefs "" light   # schema-generated preferences (light style)
scripts/linux.sh screenshot config-error     # broken config -> banner, old config stays
scripts/linux.sh screenshot progress         # OSC 9;4 tab spinner + build/linux/progress-dbus.txt
GTK_A11Y=atspi scripts/linux.sh screenshot a11y      # pyatspi reads the terminal (docker/a11y-check.py)
COMPOSITOR=sway scripts/linux.sh screenshot quick    # layer-shell quick terminal, build/linux/quick-output.png
scripts/linux.sh screenshot links            # Ctrl-hover underline; Ctrl-click runs links.editor
scripts/linux.sh screenshot palette          # command palette filtered by "split"
scripts/linux.sh screenshot global-find      # Find in All Panes across two tabs
scripts/linux.sh screenshot busy             # close_pane on `sleep` -> busy-ask.png, then closed
scripts/linux.sh screenshot busy-quit        # quit with two programs -> one confirmation
scripts/linux.sh screenshot osc52            # OSC 52 read -> permission prompt
scripts/linux.sh screenshot status           # failed progress in a background tab
scripts/linux.sh screenshot restore          # quit, relaunch: restore-relaunch.png has the tabs back
scripts/linux.sh screenshot processes        # quit, relaunch: the same shell and program carry on
scripts/linux.sh screenshot images           # OSC 1337 and kitty PNGs (apps/linux/screenshots/make-png.py)
COMPOSITOR=sway scripts/linux.sh screenshot download # OSC 1337 inline=0 -> save dialog (download-output.png)
scripts/linux.sh screenshot ipc              # CLI over the socket: badge, dimming, hotkey toggle
COMPOSITOR=sway KUKKA_SCALE=1.25 scripts/linux.sh screenshot scale  # HiDPI, see below
COMPOSITOR=x11 scripts/linux.sh screenshot x11  # Xvfb + openbox: keys, X selections, ibus, hotkey (## X11)
scripts/linux.sh bench                       # release build, performance phases (docs/performance.md#linux)
```

**Scaling** (2026-10-20, sway headless, `output scale` 1, 1.25, 1.5, 2): GTK uses
`wp_fractional_scale_v1` + `wp_viewport` (at 1.25: 1650x1050 buffer for a 1320x840
surface), so the window is rendered at the device scale, not upscaled. The `scale` preset
prints text, CJK, emoji, box drawing and shades plus `stty size`, captures the output with
`grim` (`build/linux/scale-<scale>.png`) and saves the pane texture
(`build/linux/scale-texture.png`). The captured pane matches the texture pixel for pixel at
1 and 2, within 3/255 at 1.25 and within 15/255 on glyph edges at 1.5 (lavapipe); box
lines stay one device pixel wide and solid. Padding stays about 7 logical px at every scale
and the grid fills the pane (`stty size`: 52x176 at 1, 40x144 at 1.25, 32x121 at 1.5,
23x87 at 2 in a 1600x1000 output).

`screenshot` starts headless weston (desktop shell, so windows can be resized; no
layer-shell, like GNOME), with `COMPOSITOR=sway` headless sway (wlroots, layer-shell;
`grim` captures the whole output), or with `COMPOSITOR=x11` Xvfb and openbox
(`GDK_BACKEND=x11`, `GTK_IM_MODULE=ibus`; `xwd -root` captures the screen), runs the
debug build under `dbus-run-session` with `KUKKA_DEBUG_SCRIPT` (the preset's steps) and
`KUKKA_SCREENSHOT=build/linux/<name>.png`. Steps (`ui/debug.rs`): `do <core action>`,
`gaction <app.x>`, `type <text>` (`\n` is Enter), `expect <text>` (waits for screen
content), `select c1 r1 c2 r2` (mouse drag through the core), `preedit` / `commit` (IME),
`find` / `find-regex`, `resize w h`, `exec <shell command>`, `save-texture <path>` (the
focused pane's texture as PNG), `expect-windows <n>`,
`windows`, `hover c r` / `ctrl-click c r`, `dialog-text <text>`, `dialog-response <id>`,
`shot <name>`, `keep-programs` (quitting leaves the programs running in the pty daemon;
without it a scripted run ends them). A
`<name>.steps2` file runs a second launch in the same container (session restore). Screenshots wait until no pane has a
frame pending, then render the window through `GtkWidgetPaintable`, so dialogs are included.

The `tour` preset covers the phase 2 acceptance criteria: a real login shell, `printf
'\e[1;31mred\e[0m 你好 🙂\n'` (bold red, CJK, colour emoji), a split, `seq 1 200` scrolled
back a page, a mouse selection copied and pasted at the prompt, IME pre-edit, a second
tab, and a window resize with reflow.

## Known gaps

- Rendering runs on the UI thread's frame clock; `session_handle` + `needs_render` allow a
  render thread later if profiling asks for it.
- Session restore cannot place windows: Wayland lets clients choose only their size.
- The pty daemon's systemd scopes and its Flatpak path (`flatpak-spawn --host` to the
  agent's `--ptyd` mode, the socket under `~/.var/app`) have not been run on a real
  systemd host with a logout; the container has no user manager. See "The pty daemon and
  systemd" for what is tested.
- No scripted GUI check asserts that programs outlive the app: `expect` steps do not fail
  a run. The daemon and the core's use of it are tested on Linux by `cargo test`
  (`crates/kukka-ptyd/tests`), and `scripts/linux.sh screenshot processes` shows it.
- Scaling has been verified on headless sway with the software renderer only; real GPUs
  and GNOME's fractional scaling remain to be checked.
