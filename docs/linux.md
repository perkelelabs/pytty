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
| `src/ui/app.rs` | `KukkaApplication`: owns the `Workspace`, notifier, event pump, window/pane registries, clipboard and paste confirmation, notifications, quick terminal |
| `src/ui/window.rs` | `KukkaWindow`: header bar, `AdwTabBar`/`AdwTabView`/`AdwTabOverview` mirroring core tabs, regex find bar, toasts, `win.do('<core action>')` |
| `src/ui/tab.rs` | `TabContent`: one core tab; places panes and dividers at `Workspace::layout_rects`, divider drags set split ratios |
| `src/ui/terminal.rs` | `TerminalWidget`: one pane; keys through the IME, mouse, scroll, drop, frame-clock rendering, pre-edit |
| `src/ui/render.rs` | `PaneRenderer`: `kukka-render` dmabuf target into `GdkDmabufTexture`, offscreen + `GdkMemoryTexture` fallback |
| `src/ui/keys.rs` | GDK key event to core `KeyEvent`; core `KeyChord` to GTK accelerator strings (display only) |
| `src/ui/menus.rs` | Primary, terminal and tab menus built from core action ids, titles and shortcuts |
| `src/ui/preferences.rs` | `AdwPreferencesDialog`: colour scheme, quick terminal, open the config file |
| `src/ui/hotkey.rs` | GlobalShortcuts portal client (ashpd) |
| `src/ui/debug.rs` | `KUKKA_DEBUG_SCRIPT` / `KUKKA_SCREENSHOT` scripted test hooks |
| `screenshots/*.steps` | Scripts for `scripts/linux.sh screenshot <name>` |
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
        AdwTabView                             pages mirror core tabs; its own shortcuts are disabled
          TabContent                           one per core TabId
            GtkGraphicsOffload > TerminalWidget    one per core PaneId, at layout_rects
            GtkSeparator + grip                    one per split, drag -> set_split_ratio
```

Dialogs are `AdwDialog`s: `AdwPreferencesDialog`, `AdwShortcutsDialog` (generated from
`ws.actions()` and their core shortcuts) and `AdwAboutDialog`. Light/dark follows
`AdwStyleManager` and is forwarded with `set_appearance`, so `[light_theme]` applies.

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
  on `ConfigReloaded`. Frontend-only items: Preferences, Keyboard Shortcuts, About, Move to
  New Window, the tab overview button.

## Terminal pane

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
- **Mouse.** A legacy event controller forwards press, release and motion in surface
  pixels to `Workspace::mouse` (selection, click counting, reporting, focus). `Ignored`
  right clicks open the context menu, middle clicks paste the primary selection.
- **Scroll.** Touchpad pixels / cell height and wheel notches x 3 go to
  `Workspace::scroll` as fractional lines; the core routes them (scrollback, mouse
  reporting, alternate-screen arrows).
- **Clipboard.** `CopyToClipboard` / OSC 52 writes set the clipboard or primary
  selection; `PasteRequested` reads it and calls `paste`; `NeedsConfirmation` shows an
  `AdwAlertDialog` before `paste_unchecked`. Dropped files are shell-quoted and pasted.
- **Dim inactive panes.** Panes other than the tab's focused one get a 40 % background veil
  (frontend-side until the core has a setting).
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
   Enable it in Preferences > Quick Terminal; status shows the bound trigger or the error.
2. **Fallback everywhere** (Sway, X11 WMs, or portal disabled): `kukka --toggle-quick-terminal`
   forwards the `app.toggle-quick-terminal` action to the running instance over D-Bus
   (GApplication), so it can be bound as a custom shortcut in any desktop. The desktop file
   also exposes it as a jump-list action.
3. **Drop-down placement**: Wayland gives clients no window positioning. A real quake-style
   panel needs `wlr-layer-shell` (via `gtk4-layer-shell`), which KDE, wlroots compositors and
   Hyprland support but **GNOME/Mutter does not**. Ghostty documents the same limitation.
   Current state: the quick terminal is a normal window (1100x420) that toggles shown/hidden;
   next step is a layer-shell surface anchored to the top edge where the protocol exists
   (`gtk4-layer-shell` crate 0.8, needs `gtk4-layer-shell-devel`), keeping the plain window
   on GNOME and X11.

## Verification

```
scripts/linux.sh test                        # unit tests (workspace) + desktop-file-validate
scripts/linux.sh screenshot tour             # acceptance tour -> build/linux/tour-*.png
scripts/linux.sh screenshot splits           # second tab split three ways, left pane focused
scripts/linux.sh screenshot find             # regex search with highlights and "n of m"
scripts/linux.sh screenshot prefs "" light   # presets: apps/linux/screenshots/*.steps
```

`screenshot` starts headless weston (desktop shell, so windows can be resized), runs the
debug build under `dbus-run-session` with `KUKKA_DEBUG_SCRIPT` (the preset's steps) and
`KUKKA_SCREENSHOT=build/linux/<name>.png`. Steps (`ui/debug.rs`): `do <core action>`,
`gaction <app.x>`, `type <text>` (`\n` is Enter), `expect <text>` (waits for screen
content), `select c1 r1 c2 r2` (mouse drag through the core), `preedit` / `commit` (IME),
`find` / `find-regex`, `resize w h`, `shot <name>`. Screenshots wait until no pane has a
frame pending, then render the window through `GtkWidgetPaintable`, so dialogs are included.

The `tour` preset covers the phase 2 acceptance criteria: a real login shell, `printf
'\e[1;31mred\e[0m 你好 🙂\n'` (bold red, CJK, colour emoji), a split, `seq 1 200` scrolled
back a page, a mouse selection copied and pasted at the prompt, IME pre-edit, a second
tab, and a window resize with reflow.

## Known gaps

- Rendering runs on the UI thread's frame clock; `session_handle` + `needs_render` allow a
  render thread later if profiling asks for it.
- Close confirmation for running programs (`[window] confirm_close`) is not wired yet.
- No hyperlink hover/open (OSC 8, Ctrl+click) or pointer shapes requested by programs yet.
- Fractional scaling follows `GdkSurface::scale()` but has only been verified at scale 1
  (headless weston).
