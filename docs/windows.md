# Windows frontend

`apps/windows` (crate `kukka-windows`, binary `kukka.exe`): Rust + `windows` 0.62 on plain
Win32, DWM and DirectComposition. No XAML, no WinUI (not buildable from Rust on macOS), no
child HWNDs. Build commands: [building.md](building.md#windows).

Status: **phase 1 done** (native shell, chrome, input plumbing; panes show placeholders).
Phase 2 wires `kukka-core` sessions and the `kukka-render` renderer into the pane visuals.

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
├── content  terminal-area background + split dividers (D2D surface)
│   └── pane visual per pane (phase 1: D2D placeholder surface)
└── chrome   tab strip + caption buttons (D2D surface)
```

One `Gpu` per process: D3D11 device (hardware, WARP fallback), Direct2D device, DComp
`IDCompositionDesktopDevice` created over the D2D device (so `IDCompositionSurface::BeginDraw`
returns an `ID2D1DeviceContext` directly), DirectWrite factory. Device loss
(`GetDeviceRemovedReason`) drops everything and every window rebuilds on its next paint.
Drawing happens on `WM_PAINT` and synchronously on `WM_SIZE` so live resize never shows stale
content. Text on the transparent strip uses grayscale antialiasing (ClearType needs an opaque
background).

Phase 2 renderer hookup: each pane's `Layer::visual` (`IDCompositionVisual2`, which is an
`IDCompositionVisual`) is handed to wgpu as `SurfaceTargetUnsafe::CompositionVisual`. wgpu's
DX12 backend creates a composition swap chain and calls `SetContent` on that visual but does
**not** commit (checked in `wgpu-hal/src/dx12/mod.rs`), so the frontend calls `Gpu::commit()`
after configuring the surface. Pane visuals are kept alive across tab switches (only detached),
so renderer surfaces survive.

## Input

| Area | Implementation |
|---|---|
| Keys | `WM_KEYDOWN`/`WM_SYSKEYDOWN` peek the `WM_CHAR`s `TranslateMessage` queued for the same key and fold them into one `KeyEvent { key, mods, altgr, text, scan_code, repeat }` (winit/Alacritty approach). Key identity is the layout's unshifted character (`MapVirtualKeyW(MAPVK_VK_TO_CHAR)`), so bindings follow the keyboard layout like Windows Terminal's. Control characters are stripped from `text`; the core's encoder derives them from key + mods |
| Dead keys | `WM_DEADCHAR` produces no event; the composed character arrives with the next key |
| AltGr | Windows reports it as LeftCtrl + RightAlt; detected and both dropped from `mods`, `altgr = true`, never matched as a shortcut |
| Alt as Meta | `Alt+x` arrives as `WM_SYSKEYDOWN` + `WM_SYSCHAR`; delivered as a key event with `mods.alt`. Lone Alt and F10 never enter menu mode. `Alt+F4` and `Alt+Space` stay native |
| Text without keys | `WM_CHAR` (surrogate pairs joined), `WM_UNICHAR` (answers `UNICODE_NOCHAR` with TRUE): emoji panel, `SendInput` unicode |
| IME | IMM32 (see decision below). `WM_IME_SETCONTEXT` clears `ISC_SHOWUICOMPOSITIONWINDOW` so we draw the preedit inline; `WM_IME_COMPOSITION` yields commit text and preedit; candidate window placed with `CFS_EXCLUDE` around the cursor cell; composition cancelled when focus moves to another pane or tab |
| Mouse | Client messages for tabs/panes, `SetCapture` while pressed, middle-click closes a tab, I-beam over panes |
| Wheel / touchpad | `WM_MOUSEWHEEL`/`WM_MOUSEHWHEEL` deltas accumulated (precision touchpads send fractions of 120) and scaled by `SPI_GETWHEELSCROLLLINES`/`CHARS` |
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

- **Normal**: `WS_OVERLAPPEDWINDOW`, taskbar button, caption buttons. `Ctrl+Shift+N` opens
  another; the process exits when the last normal window closes.
- **Dropdown (quake)**: `WS_POPUP` + `WS_EX_TOOLWINDOW` (no taskbar button), created on first
  hotkey press, docked to the top of the monitor under the pointer at 40% of the work-area
  height, hides on deactivation or close, no caption buttons, strip is not a drag area.
  Phase 1 skeleton: no slide animation and no bottom-edge resize yet.
- **Fullscreen** (`F11`, `Alt+Enter`): saves style and placement, switches to `WS_POPUP` over
  the monitor rect, hides the strip.

## Stopgaps until the core lands

- `src/layout.rs` is a tiny split tree; the real layout model is `kukka-core`'s.
- `src/keys.rs` `default_binding` holds Windows Terminal compatible defaults (`Ctrl+Shift+T/W/N/C/V`,
  `Ctrl+Tab`, `Ctrl+Alt+1..9`, `Alt+Shift+D/+/-`, `Alt+Arrows`, `F11`); bindings move to the core.
- Panes echo key/text/IME/paste/drop/scroll events as text so behaviour can be checked by eye.

## Source map

| File | Contents |
|---|---|
| `build/main.rs`, `build/res.rs`, `build/icon.rs` | `.res` writer (icon group, `RT_MANIFEST`, `VS_VERSIONINFO`), procedural icon, linker args (`kukka.res`, `/MANIFEST:NO`) |
| `resources/kukka.manifest` | PerMonitorV2, long paths, UTF-8 code page, segment heap, Common Controls 6, asInvoker |
| `src/chrome.rs`, `src/geometry.rs`, `src/layout.rs`, `src/keys.rs` | Platform-independent, tested with `cargo test -p kukka-windows` on any host |
| `src/win/app.rs` | Classes, shared GPU, window list, hotkey, message loop |
| `src/win/window.rs` | `Window`: state, actions, window procedure |
| `src/win/frame.rs` | DWM attributes, `WM_NCCALCSIZE`/`WM_NCHITTEST`, system menu |
| `src/win/compositor.rs` | D3D11/D2D/DComp devices, `Layer`, per-window visual tree |
| `src/win/paint.rs` | Tab strip, caption buttons, placeholders (Direct2D/DirectWrite) |
| `src/win/input.rs`, `ime.rs`, `clipboard.rs`, `dragdrop.rs`, `theme.rs` | As named |

## Verification without a Windows machine

- `cargo test -p kukka-windows` (any host): chrome layout/hit testing, split tree, bindings.
- `cargo clippy -p kukka-windows --target x86_64-pc-windows-msvc`: full type check of the Win32 code.
- `cargo xwin build --target x86_64-pc-windows-msvc -p kukka-windows` (and `aarch64-pc-windows-msvc`):
  links the real executable with `lld-link` against the Windows SDK.
- Resources: the `.exe` contains the icon group (8 PNG sizes, 16-256), version info and the
  manifest; check with any PE resource viewer.
- Wine smoke run (see [building.md](building.md#windows)): `KUKKA_SMOKE_EXIT_MS=<ms>` makes the
  app start without a GPU (Wine's DirectComposition returns `E_NOTIMPL`), create its window and
  quit after that many milliseconds with exit code 0. This exercises startup, OLE, class
  registration, the hotkey, window creation and the frame code, and logs every failed HRESULT.
  Known Wine 7.7 noise: `RegisterDragDrop` fails with `E_NOINTERFACE` (the same
  `#[implement(IDropTarget)]` pattern works on Windows, e.g. in Zed).
- Runtime behaviour (Mica, snap layouts, IME, rendering) needs a real Windows 11 machine or CI runner.

## Versions (2026-10-19)

`windows` 0.62.2 is the latest published umbrella crate. windows-rs moved its family to a
common 0.100.0 (2026-09-03, metadata generated straight from SDK headers), but the `windows`
and `windows-sys` umbrella crates have not been published at 0.100 yet; migrate when they are
(expect renamed modules: APIs grouped by header name, raw `HRESULT`s, fewer enum types).
`windows-numerics` stays at 0.3 to match `windows` 0.62.
