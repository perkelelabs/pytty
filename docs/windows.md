# Windows frontend

`apps/windows` (crate `kukka-windows`, binary `kukka.exe`): Rust + `windows` 0.62 on plain
Win32, DWM and DirectComposition. No XAML, no WinUI (not buildable from Rust on macOS), no
child HWNDs. Build commands: [building.md](building.md#windows).

Status: the native shell mirrors `kukka-core` (windows, tabs, splits, actions, sessions) and
every pane is drawn by `kukka-render` into its own composition visual. Compile-, lint- and
link-verified from macOS plus a Wine smoke run; not yet run on real Windows.

## Look and feel

| Feature | How |
|---|---|
| Per-monitor DPI v2 | Manifest `dpiAwareness=PerMonitorV2`; layout in DIPs via `Scale`; `WM_DPICHANGED` applies the suggested rect and rebuilds text formats |
| Mica Alt backdrop | `DWMWA_SYSTEMBACKDROP_TYPE = DWMSBT_TABBEDWINDOW` (Microsoft's recommendation for tabs in the title bar), Windows 11 22H2+ (build 22621). Older: solid strip colour |
| Dark mode | `DWMWA_USE_IMMERSIVE_DARK_MODE` from `UISettings` foreground colour (documented Win32 approach); re-read on `WM_SETTINGCHANGE("ImmersiveColorSet")` |
| Rounded corners | `DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND` (Windows 11); dropdown window is square |
| Tab strip in the title bar | Custom `WM_NCCALCSIZE` + `WM_NCHITTEST` (below); tabs drawn with Direct2D/DirectWrite in a DComp surface |
| Caption buttons | Drawn by us with Segoe Fluent Icons (Segoe MDL2 Assets on Windows 10), 46x40 DIP, red close hover, dimmed when inactive |
| Snap layouts flyout | `WM_NCHITTEST` returns `HTMAXBUTTON` over our maximize button |
| Aero Snap, shake, min/max animations, system menu | Native: window keeps `WS_OVERLAPPEDWINDOW`; right-click on the strip opens the system menu |
| Icon, version info, manifest | `build/` writes a `.res` file in pure Rust (no `rc.exe`/`llvm-rc`); icon is rendered procedurally, same design as macOS/Linux |

Tab strip geometry follows Windows Terminal / WinUI 3 TabView: 40 DIP strip, tabs 80-240 DIP
wide with an 8 DIP drag gap above them, selected tab merges into the terminal area (rounded top
corners plus bottom "ears"), separators between unselected tabs, `+` button, then at least
46 DIP of free drag space before the caption buttons. Layout and hit testing are pure Rust in
`src/chrome.rs` and unit-tested on any host.

## Non-client area (the important trick)

Same technique as Windows Terminal (`src/cascadia/WindowsTerminal/NonClientIslandWindow.cpp`)
and Zed (`crates/gpui_windows/src/events.rs`):

1. `WM_NCCALCSIZE`: call `DefWindowProc`, then restore the original `top`. Left, right and
   bottom keep the native (invisible) resize borders; the caption becomes client area. When
   maximized, push `top` down by the resize band (`SM_CXPADDEDBORDER + SM_CYSIZEFRAME`) because
   a maximized window hangs its borders off-screen, and leave 2 px for an auto-hide taskbar.
2. `WM_NCHITTEST`: `DefWindowProc` first (side/bottom borders); then the top resize band gives
   `HTTOP`/`HTTOPLEFT`/`HTTOPRIGHT` when not maximized; caption buttons give
   `HTMINBUTTON`/`HTMAXBUTTON`/`HTCLOSE`; empty strip gives `HTCAPTION` (drag, double-click
   maximize, Aero Snap); tabs and the `+` button are `HTCLIENT`.
3. Because the buttons are non-client, their hover/press come as `WM_NCMOUSEMOVE`,
   `WM_NCLBUTTONDOWN/UP` (we swallow these so `DefWindowProc` never runs its classic button
   tracking) and `WM_NCMOUSELEAVE` (via `TrackMouseEvent(TME_LEAVE | TME_NONCLIENT)`).
4. `WM_NCACTIVATE` is forwarded with `lParam = -1` so no classic frame is repainted.
5. The `NonRudeHWND` window property keeps the taskbar visible (a captionless window can be
   mistaken for a fullscreen app; see Raymond Chen, 2025-05-22).

## Composition and rendering

Windows use `WS_EX_NOREDIRECTIONBITMAP`: no GDI surface at all; everything on screen is a
DirectComposition visual and transparent pixels show the DWM backdrop (this is how Zed does
Mica too; no `DwmExtendFrameIntoClientArea` needed).

```text
root visual (IDCompositionTarget for the HWND)
├── content      terminal background (config opacity) + split dividers (D2D surface)
│   ├── panes    container
│   │   └── pane visual per pane: kukka-render's composition swap chain
│   └── overlay  IME preedit at the cursor (D2D surface)
└── chrome       tab strip + caption buttons (D2D surface; selected tab uses the pane background)
```

One `Gpu` per process: D3D11 device (hardware, WARP fallback), Direct2D device, DComp
`IDCompositionDesktopDevice` created over the D2D device (so `IDCompositionSurface::BeginDraw`
returns an `ID2D1DeviceContext` directly), DirectWrite factory. Device loss
(`GetDeviceRemovedReason`) drops everything and every window rebuilds on its next paint.
Drawing happens on `WM_PAINT` and synchronously on `WM_SIZE` so live resize never shows stale
content. Text on the transparent strip uses grayscale antialiasing (ClearType needs an opaque
background).

Panes: each pane's visual (`IDCompositionVisual2`, which is an `IDCompositionVisual`) goes to
`Renderer::new(SurfaceTarget::Windows(WindowsTarget::composition_visual(ptr)), ..)`. wgpu's DX12
backend creates a composition swap chain and calls `SetContent` on the visual but does **not**
commit, so the window calls `Gpu::commit()` right after. Visuals of panes in other tabs are only
detached, so their renderers and swap chains survive tab switches. All renderers share one wgpu
device and font collection inside `kukka-render`.

Render thread (`render.rs`): each pane's `Renderer`, `Frame` and `Workspace::session_handle`
live in a `SharedPane` (`Arc<Mutex<PaneRender>>`). The `kukka-render` thread draws every visible
pane whose `Session::needs_render()` is set (`fill_frame`, then `render` if it changed), so
output never waits for the UI thread and input never waits for a frame. The core's notifier
wakes it directly from the PTY reader threads; the UI wakes it after input, focus, blink or
layout changes. Pacing: the first frame after idle is drawn at once (lowest typing latency);
while panes keep changing it waits for the compositor clock (`DwmFlush`, falling back to the
refresh interval from `DwmGetCompositionTimingInfo` when DWM returns early) between frames, and
it sleeps on a condition variable as soon as a frame finds nothing to draw. The UI thread
creates, resizes and re-fonts renderers under the same lock, and during live resize draws
synchronously inside `WM_SIZE`. When the cursor cell or background of a pane changes, the
render thread posts `WM_APP+3` so the window can move the IME windows and recolour the selected
tab.

## Mirroring the core

| Native | Core |
|---|---|
| Startup | `Workspace::load(None, notifier)`, `set_appearance` from the system theme, `open_window(None)` |
| Notifier (any thread) | `PostMessage` to the message-only window: `WM_APP+1` (wParam 0 workspace, 1 pane + id) |
| Every notification | `poll_events()`; events are applied in `App::apply` |
| `WindowOpened` / `WindowClosed` | create / destroy the native window (the next `WindowOpened` after the hotkey becomes the dropdown) |
| `LayoutChanged`, `TitleChanged` | `snapshot(window)` drives the tab strip and title; `layout_rects(tab, content, 2 DIP)` places pane visuals; changed pane sizes call `renderer.resize` then `session.resize(GridSize)` from `grid_size_for` and `cell_size` |
| Tab click / `+` / tab close / middle click | `select_tab`, `perform_id("new_tab")`, `perform_id("close_tab", tab.focused)` |
| Tab drag | past `SM_CXDRAG`/`SM_CYDRAG`: live reorder with `move_tab_to(tab, Some(this), slot)` while the pointer stays near the strip; released over another kukka window (`WindowFromPoint`) it joins that window at the drop position; released outside every kukka window it gets a new window under the pointer (`move_tab_to(tab, None, 0)`; not for a window's only tab) |
| Wheel / touchpad | `Workspace::scroll(pane, lines)` with `-delta / 120 * SPI_GETWHEELSCROLLLINES` (a page for `WHEEL_PAGESCROLL`); the core accumulates touchpad fractions and routes them |
| Divider drag | `DividerRect::ratio_at` -> `set_split_ratio` (size cursors over the 2 DIP gap +-4 DIP) |
| Keys | `Workspace::key(focused pane, KeyEvent)`: shortcuts (the core's `PC_DEFAULTS` plus `[keybindings]`) run actions, everything else is encoded for the terminal |
| Mouse | `Workspace::mouse(pane, MouseEvent)` in pane surface pixels; `Ignored` right click copies a selection or pastes (Windows console convention), middle click pastes |
| `CopyToClipboard`, OSC 52 `ClipboardWrite` | `CF_UNICODETEXT` |
| `PasteRequested`, drag and drop | `Workspace::paste`; `NeedsConfirmation` asks with a warning message box, then `paste_unchecked` |
| `FontSizeChanged`, `ConfigReloaded` | rebuild renderer fonts (`[font]` family, size, ligatures as `-calt -liga`, line height) and padding, re-grid |
| `ToggleFullscreen`, `OpenConfig`, `Quit` | fullscreen toggle; `ShellExecute open` (Notepad if `.toml` has no association); destroy all windows |
| `Bell`, `Notification` | `FlashWindowEx` on the taskbar button while unfocused |
| `Progress` (OSC 9;4) | `ITaskbarList3` progress state and value on the taskbar button |
| Focus | `set_window_focused`; caret blink timer at `GetCaretBlinkTime()` only while `cursor_blinking()` |
| Native close (`WM_CLOSE`) | `close_window`, which answers with `WindowClosed` |

## Input

| Area | Implementation |
|---|---|
| Keys | `WM_KEYDOWN`/`WM_SYSKEYDOWN` peek the `WM_CHAR`s `TranslateMessage` queued for the same key and fold them into one core `KeyEvent` (winit/Alacritty approach): `code` from the scan code (`KeyCode::from_windows_scancode`, `0xE0` prefix for extended keys, `MapVirtualKeyW(MAPVK_VK_TO_VSC_EX)` for synthesized input), `action` Press/Repeat (lParam bit 30)/Release, `unshifted` from `MapVirtualKeyW(MAPVK_VK_TO_CHAR)`, `consumed_mods` = Shift/Caps when they changed the character. `text` is never a control character; for Ctrl/Alt chords it is recomputed with `ToUnicode` on a keyboard state without Ctrl/Alt (flag `0x4` so dead-key state is untouched), because the core wants the text "before Ctrl/Alt". Releases are forwarded only for keys whose press reached the core (focus changes clear the set) |
| Modifiers | `GetKeyState` per side: `SHIFT/CTRL/ALT/SUPER`, the `*_RIGHT` bits, `CAPS_LOCK`/`NUM_LOCK` toggles (`src/keymap.rs`, unit-tested) |
| Dead keys | `WM_DEADCHAR` produces no event; the composed character arrives with the next key |
| AltGr | Windows reports it as LeftCtrl + RightAlt; detected and both dropped from `mods`, so AltGr characters are plain text and never match a shortcut |
| Alt as Meta | `Alt+x` arrives as `WM_SYSKEYDOWN` + `WM_SYSCHAR`; delivered with `ALT`, the core encodes ESC-prefix / kitty. Lone Alt and F10 never enter menu mode. `Alt+F4` and `Alt+Space` stay native |
| Text without keys | `WM_CHAR` (surrogate pairs joined), `WM_UNICHAR` (answers `UNICODE_NOCHAR` with TRUE): emoji panel, `SendInput` unicode; sent as `KeyEvent::text(KeyCode::Unidentified, ..)` |
| IME | IMM32 (see decision below). `WM_IME_SETCONTEXT` clears `ISC_SHOWUICOMPOSITIONWINDOW`; the preedit is drawn by us in the overlay visual at the cursor cell (terminal font via DirectWrite, underline, IME caret); commit text goes to the terminal; composition and candidate windows are placed at the cursor cell from the last frame (`CFS_EXCLUDE`), and an open composition is cancelled when focus moves to another pane or tab |
| Mouse | `SetCapture` while a button is held so drags keep reporting; motion is sent with the held button; I-beam over panes, size cursors over dividers |
| Wheel / touchpad | `WM_MOUSEWHEEL` goes to `Workspace::scroll` as fractional lines (precision touchpads send fractions of 120); `WM_MOUSEHWHEEL` is accumulated into whole `WheelLeft/Right` notches for programs with mouse reporting |
| Clipboard | `CF_UNICODETEXT` with a short open retry (clipboard history and password managers hold it briefly) |
| Drag and drop | OLE `IDropTarget` (files via `CF_HDROP`, text via `CF_UNICODETEXT`) with the shell's `IDropTargetHelper` drag image; paths are quoted when they contain spaces |
| Global hotkey | `RegisterHotKey(Win+Alt+<key left of 1>)` on a message-only window; the key is resolved from scan code 0x29 so it is the same physical key on every layout (Win+` is taken by Windows Terminal) |

### IME decision: IMM32, not TSF

Windows Terminal implements a full TSF text store (`src/tsf`). We use IMM32 because on Windows
10/11 IMM32 is served by the TSF-backed CUAS bridge, so all modern IMEs (Japanese, Chinese,
Korean, Vietnamese, the emoji panel) work, and it is what Zed, Alacritty, WezTerm and winit
ship. A TSF store would add reconversion and richer composition attributes for considerable
code; revisit only if users hit gaps.

## Windows

- **Normal**: `WS_OVERLAPPEDWINDOW`, taskbar button, caption buttons. The first window is sized
  to `[window] columns x rows` once its first renderer knows the cell size (clamped to the work
  area). `new_window` opens another; the process exits when the last normal window closes.
- **Dropdown (quake)**: `WS_POPUP` + `WS_EX_TOOLWINDOW` (no taskbar button), created on first
  hotkey press as its own core window, docked to the top of the monitor under the pointer at
  40% of the work-area height, hides on deactivation or close, no caption buttons, strip is
  not a drag area. Not yet: slide animation, bottom-edge resize, configurable hotkey.
- **Fullscreen** (core action `toggle_fullscreen`, `F11` by default): saves style and
  placement, switches to `WS_POPUP` over the monitor rect, hides the strip.

## ConPTY

`apps/windows/scripts/fetch-conpty.sh [triple] [profile]` puts `conpty.dll` and
`OpenConsole.exe` from the `Microsoft.Windows.Console.ConPTY` NuGet package (pinned version and
SHA-256, cached under `target/windows/conpty/`) next to `kukka.exe`. `kukka-pty` prefers that
sideloaded ConPTY (Windows Terminal's current one, grapheme-cluster widths) and falls back to
the kernel32 pseudo console. `conpty.dll` looks for `OpenConsole.exe` in its own directory
first (then `<arch>\OpenConsole.exe`), so both files sit flat next to the exe. Binaries are never
committed.

## Not done yet

- Find bar (`ShowFind` is logged), toast notifications (need an AppUserModelID from an
  installed shortcut; OSC 9/777 flash the taskbar for now), `confirm_close`, the dropdown's
  slide animation and resize, mouse pointer shapes requested by programs (OSC 22), UI Automation,
  a drag image while a tab is dragged out.
- The IME preedit overlay goes away once `Frame::preedit` lands (the renderer will draw it).

## Source map

| File | Contents |
|---|---|
| `scripts/fetch-conpty.sh` | Sideloaded ConPTY next to the exe |
| `build/main.rs`, `build/res.rs`, `build/icon.rs` | `.res` writer (icon group, `RT_MANIFEST`, `VS_VERSIONINFO`), procedural icon, linker args (`kukka.res`, `/MANIFEST:NO`) |
| `resources/kukka.manifest` | PerMonitorV2, long paths, UTF-8 code page, segment heap, Common Controls 6, asInvoker |
| `src/chrome.rs`, `src/geometry.rs`, `src/keymap.rs` | Platform-independent, tested with `cargo test -p kukka-windows` on any host |
| `src/win/app.rs` | Workspace, notifier, event routing, classes, shared GPU, hotkey, message loop |
| `src/win/render.rs` | Render thread: shared pane state, compositor-clock pacing |
| `src/win/window.rs` | `Window`: mirrors one core window (tabs, pane views, renderers), input, window procedure |
| `src/win/frame.rs` | DWM attributes, `WM_NCCALCSIZE`/`WM_NCHITTEST`, system menu |
| `src/win/compositor.rs` | D3D11/D2D/DComp devices, `Layer`, per-window visual tree |
| `src/win/paint.rs` | Tab strip, caption buttons, dividers, IME preedit (Direct2D/DirectWrite) |
| `src/win/input.rs`, `ime.rs`, `clipboard.rs`, `dragdrop.rs`, `theme.rs` | As named |

## Verification without a Windows machine

- `cargo test -p kukka-windows` (any host): chrome layout/hit testing, modifier mapping.
- `cargo clippy -p kukka-windows --target x86_64-pc-windows-msvc`: full type check of the Win32 code.
- `cargo xwin build --target x86_64-pc-windows-msvc -p kukka-windows` (and `aarch64-pc-windows-msvc`):
  links the real executable with `lld-link` against the Windows SDK.
- Resources: the `.exe` contains the icon group (8 PNG sizes, 16-256), version info and the
  manifest; check with any PE resource viewer.
- Wine smoke run (see [building.md](building.md#windows)): `KUKKA_SMOKE_EXIT_MS=<ms>` makes the
  app start without a GPU (Wine's DirectComposition returns `E_NOTIMPL`), logs the first pane's
  screen and quits after that many milliseconds, exit code 0. Result with Wine 7.7: config
  loads, the workspace opens a window, the native window is created, the shell is spawned
  through the kernel32 pseudo console and exits at once with status 0 (Wine gives ConPTY
  clients no console handles, so no output arrives), `close_on_exit` closes the pane, the core
  sends `WindowClosed`, the app quits cleanly. With the sideloaded `conpty.dll` Wine fails the
  spawn with `STATUS_INVALID_PARAMETER`; the app shows its error box and exits. Also Wine-only:
  `RegisterDragDrop` fails with `E_NOINTERFACE` (the same `#[implement(IDropTarget)]` pattern
  works on Windows, e.g. in Zed), and `windows::core::Error::new` aborts (Wine lacks
  `RoOriginateErrorW`), so the app never constructs errors that way.
- Runtime behaviour (Mica, snap layouts, IME, rendering, ConPTY I/O) needs a real Windows 11
  machine or CI runner.

## Versions (2026-10-19)

`windows` 0.62.2 is the latest published umbrella crate. windows-rs moved its family to a
common 0.100.0 (2026-09-03, metadata generated straight from SDK headers), but the `windows`
and `windows-sys` umbrella crates have not been published at 0.100 yet; migrate when they are
(expect renamed modules: APIs grouped by header name, raw `HRESULT`s, fewer enum types).
`windows-numerics` stays at 0.3 to match `windows` 0.62.
