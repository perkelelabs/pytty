# Linux frontend

`apps/linux` (crate `kukka-linux`, installed binary `kukka`, app id `dev.kukka.Kukka`, same as
the macOS bundle id). Rust + `gtk4` 0.11 + `libadwaita` 0.9, targeting GTK 4.22 and
libadwaita 1.9 (Fedora 44 / GNOME 50). Build and verify with `scripts/linux.sh`; see
[building.md](building.md#linux-docker).

Status: phase 1 (native shell around a placeholder terminal). Phase 2 wires a real
`kukka-core` session and `kukka-render` renderer into each pane.

## Source layout

| File | What |
|---|---|
| `src/main.rs` | Entry point; non-Linux hosts get a stub `main` so `cargo build --workspace` works on macOS |
| `src/layout.rs` | Split tree of one tab (pure Rust, unit-tested anywhere). Interim until `kukka-core` ships the shared layout model |
| `src/bindings.rs` | Default shortcuts table (action, accels, title, section); feeds accels and the shortcuts dialog |
| `src/shell.rs` | POSIX quoting for dropped file paths |
| `src/ui/app.rs` | `KukkaApplication` (`AdwApplication` subclass): `app.*` actions, accels, quick terminal, interim settings properties |
| `src/ui/window.rs` | `KukkaWindow` (`AdwApplicationWindow`): header bar, tab bar, tab view, tab overview, toasts, `win.*` actions |
| `src/ui/tab.rs` | `TabContent` (`AdwBin`): one tab's layout + panes, rebuilt as a `GtkPaned` tree |
| `src/ui/terminal.rs` | `TerminalWidget` (custom `GtkWidget`): input, IME, clipboard, DnD, frame-clock redraw, texture snapshot |
| `src/ui/placeholder.rs` | Local echo stand-in for a session; deleted in phase 2 |
| `src/ui/preferences.rs` | `AdwPreferencesDialog` |
| `src/ui/hotkey.rs` | GlobalShortcuts portal client (ashpd) |
| `src/ui/debug.rs` | `KUKKA_DEBUG_ACTIONS` / `KUKKA_SCREENSHOT` test hooks |
| `data/` | Desktop file and scalable app icon |

GTK code is in `src/ui` behind `#[cfg(target_os = "linux")]`, and the GTK crates are
`[target.'cfg(target_os = "linux")'.dependencies]`.

## Widget tree

```
KukkaWindow (AdwApplicationWindow)
  AdwTabOverview                       Ctrl+Shift+A, "New Tab" button, live thumbnails
    AdwToolbarView
      AdwHeaderBar                     new-tab button | AdwWindowTitle | AdwTabButton, primary menu
      AdwTabBar                        autohides with one tab; drag tabs out to new windows
      AdwToastOverlay
        AdwTabView
          TabContent (AdwBin)          one per AdwTabPage; page title bound to focused pane title
            GtkPaned tree              built from layout::Layout
              GtkGraphicsOffload       one per pane
                TerminalWidget
```

Dialogs are libadwaita `AdwDialog`s (adaptive, attached to the window): `AdwPreferencesDialog`
(the 1.6+ replacement of `AdwPreferencesWindow`), `AdwShortcutsDialog` (1.8+, replaces the
deprecated `GtkShortcutsWindow`) and `AdwAboutDialog`. Light/dark follows the system through
`AdwStyleManager`; the preferences dialog can force either.

## Actions and keyboard

All commands are `GAction`s: `app.*` on `KukkaApplication`, `win.*` on `KukkaWindow`. Menus
(primary menu, terminal context menu, tab context menu), the shortcuts dialog and accelerators
all refer to the same actions. Defaults follow Linux terminal convention (Ctrl+Shift for
terminal commands so Ctrl+letter reaches the shell; same keys as Ghostty on Linux):

| Action | Keys |
|---|---|
| New window / tab | Ctrl+Shift+N / Ctrl+Shift+T |
| Split right / down | Ctrl+Shift+O / Ctrl+Shift+E |
| Close pane | Ctrl+Shift+W (closing the last pane closes the tab) |
| Zoom pane | Ctrl+Shift+Enter |
| Focus pane | Ctrl+Alt+Arrow (geometric neighbour) |
| Copy / paste / select all | Ctrl+Shift+C / Ctrl+Shift+V / Ctrl+Shift+S |
| Font zoom | Ctrl+Plus, Ctrl+Minus, Ctrl+0 |
| Tab overview | Ctrl+Shift+A |
| Preferences / shortcuts / quit | Ctrl+, / Ctrl+Shift+? / Ctrl+Shift+Q |
| Fullscreen | F11 |

Tab switching (Ctrl+PageUp/Down, Alt+1..9, Ctrl+Shift+PageUp/Down to move) is built into
`AdwTabView`. `bindings.rs` is the single table; it moves to `kukka-core` keybindings later.

Key event routing: GTK runs application accelerators in the capture phase before the focused
widget, so bound combos never reach the terminal. `TerminalWidget` handles the rest with an
`EventControllerKey` and feeds every key to its `GtkIMMulticontext` *manually*
(`filter_keypress`) instead of `set_im_context`. Text the IM commits *during* that call
belongs to the key event (phase 2: one key event carrying both keyval and text, as the kitty
protocol needs); commits outside it (async IBus, on-screen keyboards) are plain text input.
Preedit is drawn underlined at the cursor and the IM gets the cursor rectangle for its popup.

## Terminal widget

- **Redraw**: `queue_frame()` marks dirty and installs a one-shot tick callback if none is
  pending; the tick renders and removes itself. An idle terminal has no frame-clock work.
  The core's wakeup (reader thread) will marshal to the main loop and call `queue_frame`.
- **Drawing**: `snapshot` appends the renderer's `GdkTexture` covering the widget. Each pane
  sits in a `GtkGraphicsOffload`, so when the texture is a `GdkDmabufTexture` GTK can hand it
  to a compositor subsurface (no GL composition pass). Plan: interim `GdkMemoryTexture` from
  `kukka-render`'s offscreen target, then dmabuf export with `GdkDmabufTextureBuilder`.
  Until then the placeholder draws text with Pango.
- **Mouse**: `GestureClick` (focus; middle click pastes PRIMARY; right click opens a
  `GtkPopoverMenu` with copy/paste/split/close), `GestureDrag` (selection, published to
  PRIMARY on release), `EventControllerScroll` (scrollback; phase 2 lets the core choose
  between scrollback and mouse reporting).
- **Clipboard**: `GdkClipboard` for Ctrl+Shift+C/V, `primary_clipboard()` for X11-style
  selection. Bracketed paste and paste warnings are the core's job.
- **Drag and drop**: `GtkDropTarget` for `GdkFileList` (paths shell-quoted, space-separated)
  and plain text.
- **Dim inactive panes**: the tab marks its focused pane `active`; others get a veil. This is
  tracked by `TabContent`, not GTK `has-focus`, which only changes in active windows.
- **Accessibility**: role `GTK_ACCESSIBLE_ROLE_TERMINAL`.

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

## Split panes

`layout::Layout` is a binary tree (`Leaf(PaneId)` / `Split { axis, ratio, first, second }`)
with split, remove (collapses the parent), zoom and geometric neighbour lookup. `TabContent`
rebuilds the `GtkPaned` tree from it after every change, re-parenting the existing pane
widgets (terminals survive rebuilds). `GtkPaned` positions are pixels, so each paned applies
its model ratio on first allocation and writes user drags back into the model.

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
scripts/linux.sh test                                    # unit tests + desktop-file-validate
scripts/linux.sh screenshot window                       # build/linux/window.png
scripts/linux.sh screenshot splits                       # 2nd tab split 3 ways, left pane active
scripts/linux.sh screenshot prefs "" light               # presets: overview, prefs, shortcuts, about
scripts/linux.sh screenshot custom "win.split-down;app.about"   # any action list
```

`screenshot` starts `weston --backend=headless --shell=kiosk` (software rendering: lavapipe
Vulkan for GTK's default renderer), runs the debug build under `dbus-run-session` with
`KUKKA_DEBUG_ACTIONS` (`;`-separated detailed action names, run when the first window maps)
and `KUKKA_SCREENSHOT=<png>`: after 30 frames the app renders its window through
`GtkWidgetPaintable` + its own `GskRenderer` and quits. Dialogs are part of the window, so they
appear in the capture. Headless windows never become active, so cursors draw hollow.

## Phase 2 checklist

- One `kukka-core` `Session` per pane: write, resize (cols/rows from cell metrics), title,
  exit (close pane), bell/notifications (`GNotification` + `AdwToast`), scrollback, selection.
- Key encoding via the core (legacy, modifyOtherKeys, kitty incl. release events).
- One `kukka-render` renderer per pane: texture per frame, fractional scale from
  `GdkSurface::scale()` (GTK 4.12+), dmabuf export.
- Settings properties on `KukkaApplication` become `kukka-core` config reads/writes with hot
  reload; `bindings.rs` and `layout.rs` move to the core.
- Close confirmation (`AdwAlertDialog`) when a process is running.
