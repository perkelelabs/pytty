# Windows frontend

`apps/windows` (crate `pytty-windows`, binary `pytty.exe`): Rust + `windows` 0.62 on plain
Win32, DWM and DirectComposition. No XAML, no WinUI (not buildable from Rust on macOS), no
child HWNDs. Build commands: [building.md](building.md#windows).

Status: the native shell mirrors `pytty-core` (windows, tabs, splits, actions, sessions) and
every pane is drawn by `pytty-render` into its own composition visual. Compile-, lint- and
link-verified from macOS plus a Wine smoke run; not yet run on real Windows.

## Look and feel

| Feature | How |
|---|---|
| Per-monitor DPI v2 | Manifest `dpiAwareness=PerMonitorV2`; layout in DIPs via `Scale`; `WM_DPICHANGED` applies the suggested rect and rebuilds text formats |
| Backdrop | `DWMWA_SYSTEMBACKDROP_TYPE` (Windows 11 22H2+, build 22621) from `[window]`: opaque terminal -> Mica Alt (`DWMSBT_TABBEDWINDOW`, Microsoft's recommendation for tabs in the title bar); `opacity < 1` with `blur` -> Acrylic (`DWMSBT_TRANSIENTWINDOW`, blurs what is behind); `opacity < 1` without blur -> none (see-through). Without a backdrop the strip is painted at the window opacity |
| Dark mode | `theme.appearance`: `system` follows the OS (`UISettings` foreground colour, the documented Win32 approach; re-read on `WM_SETTINGCHANGE("ImmersiveColorSet")` and reported to the core with `set_appearance`), `dark`/`light` force the chrome and terminal; `DWMWA_USE_IMMERSIVE_DARK_MODE` follows |
| Rounded corners | `DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND` (Windows 11); dropdown window is square |
| Tab strip in the title bar | Custom `WM_NCCALCSIZE` + `WM_NCHITTEST` (below); tabs drawn with Direct2D/DirectWrite in a DComp surface |
| Caption buttons | Drawn by us with Segoe Fluent Icons (Segoe MDL2 Assets on Windows 10), 46x40 DIP, red close hover, dimmed when inactive |
| Snap layouts flyout | `WM_NCHITTEST` returns `HTMAXBUTTON` over our maximize button |
| Aero Snap, shake, min/max animations, system menu | Native: window keeps `WS_OVERLAPPEDWINDOW`; right-click on the strip opens the system menu |
| Icon, version info, manifest | `build/` writes a `.res` file in pure Rust (no `rc.exe`/`llvm-rc`); icon is rendered procedurally, same design as macOS/Linux |

Tab strip geometry follows Windows Terminal / WinUI 3 TabView: 40 DIP strip, tabs 80-240 DIP
wide with an 8 DIP drag gap above them, selected tab merges into the terminal area (rounded top
corners plus bottom "ears"), separators between unselected tabs, `+` button, then at least
46 DIP of free drag space, a gear that opens the settings, and the caption buttons. Below the strip, the config problem
banner (40 DIP, the colours of a WinUI InfoBar with a warning) shows while the config has
problems, with the button of the fix of its first problem left of its second button (both
as wide as their labels). Below it comes the row of a newer installed build
([Relaunch to Update](#relaunch-to-update)). Layout and hit testing are pure Rust in `src/chrome.rs` and unit-tested on any
host.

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
├── content      sidebar, terminal background (config opacity) + split dividers (D2D surface)
│   └── panes    container
│       └── pane visual per pane: pytty-render's composition swap chain
│           └── overlay  inactive-pane dimming (D2D surface)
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
device and font collection inside `pytty-render`.

Render thread (`render.rs`): each pane's `Renderer`, `Frame` and `Workspace::session_handle`
live in a `SharedPane` (`Arc<Mutex<PaneRender>>`). The `pytty-render` thread draws every visible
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
| Startup | `Workspace::load(None, notifier)`, `set_appearance` from the system theme, `set_shows_spaces(true)`, `set_shows_machines(true)` (starts the connections to the `[[hosts]]`), `open_window(None)` |
| Notifier (any thread) | `PostMessage` to the message-only window: `WM_APP+1` (wParam 0 workspace, 1 pane + id) |
| Every notification | `poll_events()`; events are applied in `App::apply` |
| `WindowOpened` / `WindowClosed` | create / destroy the native window (the next `WindowOpened` after the hotkey becomes the dropdown) |
| `LayoutChanged`, `TitleChanged` | `snapshot(window)` drives the tab strip and title; `layout_rects(tab, content, 2 DIP, 24 DIP)` places pane visuals (collapsed zoomed siblings detach their visual so their PTY size stays intact); changed pane sizes call `renderer.resize` then `session.resize(GridSize)` from `grid_size_for` and `cell_size` |
| Pinned panes (`pin_pane`, Show Pane in All Tabs) | The core includes the pinned subtree and all its dividers in each tab's snapshot and `layout_rects`, including during zoom. Each member has one live view. Divider drags call `set_split_ratio`. The selected tab supplies the focus for dimming, the find bar and UIA. `WindowSnapshot.pinned` identifies members for pin buttons, drop targets and the selected tab's status dot. |
| Tab click / `+` / tab close / middle click | `select_tab`, `perform_id("new_tab")`, `perform_id("close_tab", tab.focused)` |
| Tab drag | past `SM_CXDRAG`/`SM_CYDRAG`: live reorder with `move_tab_to(tab, Some(this), slot)` while the pointer stays near the strip; released over another pytty window (`WindowFromPoint`) it joins that window at the drop position; released outside every pytty window it gets a new window under the pointer (`move_tab_to(tab, None, 0)`; not for a window's only tab) |
| Wheel / touchpad | `Workspace::scroll(pane, lines)` with `-delta / 120 * SPI_GETWHEELSCROLLLINES` (a page for `WHEEL_PAGESCROLL`); the core accumulates touchpad fractions and routes them |
| Spaces and machines | The [sidebar](#sidebar), read again when `agent_panes_revision()` changes (once in each `App::pump`) and at `LayoutChanged`. The views of the panes of all spaces stay alive (`spaces(window)`), so a change of the space rebuilds no renderer |
| `MachineUnreachable` | A task dialog: "<machine> does not answer", one at a time (a debug script only logs it) |
| `SidebarNavigation` | Ends the mode at once (`end_sidebar_navigation`): the sidebar does not show its selection yet |
| Divider drag | `DividerRect::ratio_at` -> `set_split_ratio` (size cursors over draggable 2 DIP gaps +-4 DIP; dividers outside the zoom root of a zoomed tab draw as lines and are not draggable; the dividers inside a split zoom root, from `zoom_pane_group`, stay draggable) |
| Keys | `Workspace::key(focused pane, KeyEvent)`: shortcuts (the core's `WINDOWS_DEFAULTS`, `SPACE_DEFAULTS` and `PC_DEFAULTS` plus `[keybindings]`) run actions, everything else is encoded for the terminal |
| Mouse | Pane title bars first ([below](#pane-title-bars)), then `Workspace::mouse(pane, MouseEvent)` in pane surface pixels; `Ignored` right click copies a selection or pastes (Windows console convention), middle click pastes |
| `CopyToClipboard`, OSC 52 `ClipboardWrite` | `CF_UNICODETEXT` |
| `PasteRequested`, drag and drop | Files (`CF_HDROP`) go to `send_files`, which copies them to the machine of a remote pane; for a pane of this computer their paths go to `dropped_paths`. Else the text goes to `Workspace::paste`; `NeedsConfirmation` asks with a warning message box, then `paste_unchecked`. Paste with only an image on the clipboard (the format `PNG`, else `CF_DIB` converted to PNG), such as a screenshot, gives it to `send_files` as `image.png`. `FilesReady` has the text to paste, and `FilesFailed` the reason for a task dialog. Windows has no primary selection, so Paste Selection (Shift+Insert) is the same as Paste |
| `PasteEscapedRequested` (Paste Escaped, Ctrl+Alt+Shift+V) | The clipboard (`CF_UNICODETEXT`, as for `PasteRequested`) to `paste_escaped(pane, text)`; `NeedsConfirmation(quoted)` asks in the message box of dropped files (`shell_quote::WARNING` and `preview(quoted)`), then `paste_unchecked(pane, quoted)` (`App::paste_quoted`) |
| `InsertPathReady` | An open Insert Path list of that pane reads its rows again ([below](#command-palette-shortcuts-find-in-all-panes-activity-list-insert-path)); ignored when the list is closed, shows another pane or the pane is gone |
| `FontSizeChanged`, `ConfigReloaded` | rebuild renderer fonts (`[font]` family, size, ligatures as `-calt -liga`, line height) and padding, re-grid |
| `UpdateInstalled` | The row of a newer installed build in each window, the dropdown too, and the item of the window menu ([Relaunch to Update](#relaunch-to-update)) |
| Config problems (`Workspace::load` diagnostics, `ConfigReloaded` warnings, `ConfigFailed`) | A banner in each window, the dropdown too, below the tab strip (also in fullscreen), from `ProblemBanner::of(ws.config_problems())` as on Linux: a warning icon, the first problem (`path:line:column: message`, cut with "...") and "(and N more)" for the others, the button of the fix of the first problem ("Remove", "Reset to the Default"; `ChromeHit::BannerFix`), and "Open Configuration" (`open_config`) for one problem or "Show Problems" (the Problems page of the settings) for more. A fix that removes settings without a fault asks first in a task dialog (`dialogs::confirm_fix`, Cancel is the default); a fix that finds the file changed shows the reason in a task dialog and writes nothing. It takes its 40 DIP from the panes, so the window keeps its size, as the Linux banner does; a new normal window adds it to the rows of `[window]`. Each problem also goes to the debug log. A load without problems removes it; after a `ConfigFailed` the problem of the file stays, because the core keeps it first in later warnings until a load succeeds |
| `ToggleFullscreen`, `OpenConfig`, `Quit` | fullscreen toggle; `ShellExecute open` (Notepad if `.toml` has no association; with `links.editor` set the core starts the editor instead); destroy all windows |
| `Bell` | `[notifications] bell`: `sound` plays the user's Default Beep (`MessageBeep`), `visual` flashes the pane (the core's `Frame::flash`, drawn by the renderer), `both`, `none`; `bell_attention` flashes the taskbar button when the window is in the background |
| `Notification` (OSC 9 / 777) | Toast when `notifications.desktop` is on, skipped while the pane is in view (`Workspace::pane_in_view`: its window has the keyboard focus, its tab is selected and it is the focused pane) if `only_when_unfocused` (below); clicking it calls `activate_pane`. Falls back to the taskbar flash |
| `WithdrawNotifications` | The toasts of a pane that came into view or closed leave the notification center (ADR 0002); `App::shutdown` removes the rest |
| `ClipboardWrite` (OSC 52) | Written to the clipboard (`clipboard.osc52_write` is applied by the core) |
| `ClipboardReadRequest` (OSC 52 read) | With `confirm` a task dialog asks first (Allow / Deny; Deny is the default, Esc denies); then `answer_clipboard_read` with the clipboard text, or `None` when refused (always `None` for the primary selection) |
| `OpenUrl`, `OpenFile` | `ShellExecute` of the address or the file. The core starts the program of a rule (`[[links.open]]`) and the editor (`links.editor`) |
| `ShowInFileManager` | `src/win/explorer.rs`, on a thread of its own with COM (the shell reads the folder, which can be slow on a network drive). A file: `SHOpenFolderAndSelectItems`, because the command line of `explorer.exe /select,` has quote rules of its own for spaces and commas. A folder, or a file that cannot be selected: `ShellExecuteEx` "open" of the folder, with a `\` at its end so that the shell does not run `folder.exe`. The shell shows its own message when the folder is not there |
| `ProgramFailed` (a program of a link did not start) | A task dialog: "Cannot start <program>" and the reason |
| `StatusChanged(PaneStatus)` | A dot on the tab icon for the pane that needs the user most (`attention()`): the program's OSC 21337 indicator colour, else blocked orange, error red, done green, working accent. A pinned pane counts for the selected tab's dot only, not for every tab (it is in view whichever tab is selected, as the core's `tab_showing` says; `tab_model::status_panes`); OSC 9;4 / OSC 7501 progress on the taskbar button |
| `CommandFinished` | Nothing of its own: long commands arrive as `Notification` (the core times them) |
| `Download { name, data }` (OSC 1337 File `inline=0`, `it2dl`) | Never saved silently: the system Save dialog (`IFileSaveDialog`) opens in Downloads with the sent name reduced to a plain file name; cancel discards it |
| `Ui { window, ui }` | `Preferences`: Settings window; `CommandPalette`, `Shortcuts`, `FindGlobally`, `Activity`: the palette (below); `ToggleHotkeyWindow`: the dropdown; `ConfirmClose(id)`: the close question (below); `BroadcastChooser(pane)`: the core's `broadcast_choices(pane)` as a popup menu (`TrackPopupMenu`) under the text cursor, check marks and grayed rows as the core says, the pick performed on the pane (the broadcast shortcut, Ctrl+Shift+I, held down); `InsertPath(pane)`: the Insert Path list at the text cursor ([below](#command-palette-shortcuts-find-in-all-panes-activity-list-insert-path)); anything newer is logged |
| `ActivateWindow` | Restore and `SetForegroundWindow` (shows the dropdown if hidden) |
| `PaneAppearanceChanged` | Re-read `pane_font_config(pane)` (renderers are re-fonted only when the font differs; every pane's renderer always gets its own profile's font) |
| Scripting (`pytty-ipc`) | `pytty_ipc::Server::start` after `Workspace::load` (named pipe `\\.\pipe\pytty-<user>`, owner + SYSTEM DACL); every pump first runs `server.process(ws)`, then `poll_events`; app requests: toggle the hotkey window, show a toast. `pytty.exe <subcommand>` is the CLI (`pytty_cli::run`, docs/scripting.md) |
| `Progress` (OSC 9;4) | `ITaskbarList3` progress state and value on the taskbar button |
| Focus | `set_window_focused`; caret blink timer at `GetCaretBlinkTime()` only while `cursor_blinking()` |
| Native close (`WM_CLOSE`) | The app collects the close requests of 100 ms and gives them to the core's `close_windows`: one window closes as with `close_window` (answered with `WindowClosed`); a request for every open window (the taskbar's "Close all windows" asks each one) is a `quit`, so all windows come back at the next launch. The batch is not verified on Windows |
| Closing with programs running | The core decides (`window.confirm_close`): its `close_pane` / `close_tab` / `close_window` / `quit` / `quit_and_end_programs` on busy targets emit `Ui { ui: ConfirmClose(id) }` instead of closing. The window shows a task dialog from `close_prompt(id)` (warning icon, heading, grouped foreground program names, Cancel as default) and answers `confirm_close(id, proceed)`. Native closes go through the same path: the close button and Alt+F4 perform `close_window`, the tab close button and middle click `close_tab`; a confirmed quit arrives as `Quit` and is not asked again |
| Session restore (`[restore]`) | At launch `restore_on_launch()`, else one new window; restored windows go back to `window_frame` (physical pixels, kept current with `set_window_frame` on `WM_WINDOWPOSCHANGED` while not maximized or full screen), then to `window_state` (`SW_SHOWMAXIMIZED`, or full screen; kept current with `set_window_state`, a minimized window keeps its state). With `restore.window_frame = "default"` the core gives no frame, and a restored window opens as a new one (the configured grid), maximized or full screen if it was. `save_on_quit()` on `Quit` (before the windows are destroyed), after the core closed the last normal window (the app ends with it; the core keeps that window for the save, so the close button restores like Quit), and at logoff or shutdown (`WM_ENDSESSION`, only when it is certain: a shutdown that another program stops saves nothing); all apply `[restore]` in the core. The save leaves the sessions of the cluster running, and the core polls nothing after it. The dropdown is marked with `set_hotkey_window` and never saved. Debug-script runs never restore |

## Input

| Area | Implementation |
|---|---|
| Keys | `WM_KEYDOWN`/`WM_SYSKEYDOWN` peek the `WM_CHAR`s `TranslateMessage` queued for the same key and fold them into one core `KeyEvent` (winit/Alacritty approach): `code` from the scan code (`KeyCode::from_windows_scancode`, `0xE0` prefix for extended keys, `MapVirtualKeyW(MAPVK_VK_TO_VSC_EX)` for synthesized input), `action` Press/Repeat (lParam bit 30)/Release, `unshifted` from `MapVirtualKeyW(MAPVK_VK_TO_CHAR)`, `consumed_mods` = Shift/Caps when they changed the character. `text` is never a control character; for Ctrl/Alt chords it is recomputed with `ToUnicode` on a keyboard state without Ctrl/Alt (flag `0x4` so dead-key state is untouched), because the core wants the text "before Ctrl/Alt". Releases are forwarded only for keys whose press reached the core (focus changes clear the set) |
| Modifiers | `GetKeyState` per side: `SHIFT/CTRL/ALT/SUPER`, the `*_RIGHT` bits, `CAPS_LOCK`/`NUM_LOCK` toggles (`src/keymap.rs`, unit-tested) |
| Dead keys | `WM_DEADCHAR` produces no event; the composed character arrives with the next key |
| AltGr | Windows reports it as LeftCtrl + RightAlt; detected and both dropped from `mods`, so AltGr characters are plain text and never match a shortcut |
| Alt as Meta | `Alt+x` arrives as `WM_SYSKEYDOWN` + `WM_SYSCHAR`; delivered with `ALT`, the core encodes ESC-prefix / kitty. Lone Alt and F10 never enter menu mode. `Alt+F4` and `Alt+Space` stay native |
| Text without keys | `WM_CHAR` (surrogate pairs joined), `WM_UNICHAR` (answers `UNICODE_NOCHAR` with TRUE): emoji panel, `SendInput` unicode; sent as `KeyEvent::text(KeyCode::Unidentified, ..)` |
| IME | IMM32 (see decision below). `WM_IME_SETCONTEXT` clears `ISC_SHOWUICOMPOSITIONWINDOW`; the preedit goes to the focused pane with `Session::set_preedit(text, caret byte offset)` (the IME's caret is converted from UTF-16 units) and the renderer draws `Frame::preedit` at the cursor; commit text goes to the terminal; composition and candidate windows are placed at the cursor cell from the last frame (`CFS_EXCLUDE`), and an open composition is cancelled (and cleared in the old pane) when focus moves to another pane or tab |
| Links | While Ctrl (`ws.link_modifier()`) is held, pointer motion and Ctrl going down or up call `set_hover(pane, cell)` so the link under the pointer is underlined; Ctrl-click calls `open_link` instead of selecting (`OpenUrl`, `OpenFile` or `ShowInFileManager` follows, or the core starts a program). The pointer follows `Session::mouse_shape()`: a hand over links, else the program's OSC 22 shape mapped to the system cursors, else the arrow while the program has mouse reporting on, else the I-beam |
| Mouse | `SetCapture` while a button is held so drags keep reporting; motion is sent with the held button; the pane's pointer over panes (see Links), size cursors over dividers. While `selection_autoscrolling` says a selection drag left the pane, `SetTimer` (`SELECTION_AUTOSCROLL_INTERVAL`) ticks `selection_autoscroll_tick` until it returns false; left button up and `WM_CAPTURECHANGED` kill it |
| Wheel / touchpad | `WM_MOUSEWHEEL` goes to `Workspace::scroll` as fractional lines (precision touchpads send fractions of 120); `WM_MOUSEHWHEEL` is accumulated into whole `WheelLeft/Right` notches for programs with mouse reporting |
| Clipboard | `CF_UNICODETEXT` with a short open retry (clipboard history and password managers hold it briefly) |
| Drag and drop | OLE `IDropTarget` (files via `CF_HDROP`, text via `CF_UNICODETEXT`) with the shell's `IDropTargetHelper` drag image; paths are quoted when they contain spaces |
| Key sequences | `PrefixPending` from the core shows the first key of a waiting key sequence before the title of the selected tab ("Ctrl+F … – pwsh", `labels::key_sequence_title`); the core keeps the wait and its rules ([core-api.md](core-api.md#key-sequences)). With an IME on, the IME gets the second key first: its commit ends the wait and goes to the program. The settings page "Keys" has the prefix row (`keys.prefix`, the same recorder as the hotkey; Backspace turns the prefix off). A shortcut row names its key sequences in its help and has "Remove the key sequence …" in its menu; a new shortcut on the prefix or on the first key of a sequence tells in the status line what it turns off, and so does a new prefix that takes the shortcut of an action |
| Global hotkey | `hotkey.shortcut` (core chord syntax; empty by default: no hotkey) -> `RegisterHotKey` on a message-only window, re-registered on config reload; `grave` is the physical key left of `1` (scan code 0x29) on every layout, other characters go through `VkKeyScanW`, named keys through their scan code (`src/win/hotkey.rs`). When another app owns the chord or the layout has no such key, the log and the status line of Settings say so |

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
- **Dropdown (hotkey window)**: `WS_POPUP` + `WS_EX_TOOLWINDOW` (no taskbar button), created
  on first hotkey press as its own core window, no caption buttons, strip is not a drag area.
  `[hotkey]` drives it (`src/dropdown.rs`, unit-tested): `position` top/bottom/left/right
  (docked to that edge of the work area), `center` or `fullscreen` (monitor rect); `screen`
  with the pointer, with the focused window, or primary; `height` and `width` a share of the
  work area or rows and columns (`dropdown::place` with `hotkey_lengths`: the cells of the
  font of the hotkey window at the DPI of that monitor, `GetDpiForMonitor`, with the padding,
  and the tab strip on top of the rows), never more than the work area and centred along the
  edge. It keeps that frame at `WM_DPICHANGED`. It
  slides in from its edge and out again over `animation_ms`: the window is positioned and laid
  out while hidden, the root visual is parked outside it, then a DComp cubic animation
  (ease-out in, ease-in out) runs on the compositor, so no UI-thread timer drives frames; the
  slide-out ends in a `SW_HIDE` timer. It has no Mica, so the part the content has not reached
  yet is transparent. `animation_ms = 0`, centred/full-screen positions, or "Show animations in
  Windows" off (`SPI_GETCLIENTAREAANIMATION`) just show and hide. `hide_on_focus_loss` hides it
  on deactivation (not when focus moves into its own find bar or palette), and when its find
  bar or palette loses the activation to another window (`refresh_active(true)` from the
  popup's `WA_INACTIVE`; `dropdown::hides_after_popup`). `WS_THICKFRAME` with an empty
  frame (`WM_NCCALCSIZE` returns the whole window) makes only the edge facing the screen centre
  a resize handle; the new size is written with `set_config` to `hotkey.height` (top, bottom)
  or `hotkey.width` (left, right), in the unit that the option has (`dropdown::resized`: a
  percentage, or the rows or columns that fit). It opens with `hotkey.profile`
  (`Workspace::open_hotkey_window`). Not yet: `all_workspaces` (virtual desktops).
- **Fullscreen** (core action `toggle_fullscreen`, `F11` by default): saves style and
  placement, switches to `WS_POPUP` over the monitor rect, hides the strip.

## Pane overlays

Each pane visual has one child visual drawn with Direct2D above the renderer's swap chain
(DComp draws children over a visual's content): when more than one pane is shown (a split tab,
or any tab next to a pinned pane) every pane but the focused one is
covered with its terminal background at `window.dim_inactive_panes` (0.25 by default; 0 is off).
While a pane is dragged by its title bar, the overlay also draws the part of the drop
highlight that lies over its terminal (below).
Otherwise the overlay's surface is released. Badges and the visual bell are not drawn here:
the core puts them in the frame (`Frame::badge`, `Frame::flash`) and pytty-render draws them.

## Pane title bars

When the active tab's `TabSnapshot::title_bars` is set (`window.pane_title_bars`: `split` by
default, `always`, `never`; the core decides), every pane on screen gets a 24 DIP strip at the
top of its `layout_rects` rectangle (`src/pane_bar.rs`: geometry, hit testing and the drag's
state, unit-tested on any host). The pane's visual, renderer and session get what is left
below it, so everything that measures the terminal (mouse cells, the find bar's position, IME
and UIA rectangles, overlays) uses the shrunken rectangle; a new window sized to
`columns`/`rows` adds the bar's height.

| Part | How |
|---|---|
| Drawing | In the content layer under the pane visuals (`paint::content`), with the tab strip's text format, icon font and palette on the terminal background: a tint, a 1 px line below (omitted on collapsed bars), the title in the focused / unfocused / inactive-window text colour (rotated -90 degrees on vertical collapsed strips). Redrawn with the chrome, so per-monitor DPI changes follow |
| Title | `Workspace::pane_title(pane)`, read on every chrome redraw; `TitleChanged` already invalidates the window |
| Pin button | Segoe Fluent Icons Pin (E718), or Pinned (E840) in the accent colour when `WindowSnapshot.pinned` contains the pane; hover and pressed backgrounds like the tab close button. A click (press and release on it) performs `pin_pane` on that pane. Not shown when `action_info(PinPane, pane)` is disabled (tmux panes), on vertical collapsed strips, or when the bar is too narrow |
| Click on the bar | Focuses the pane (`focus_pane`), or expands a collapsed strip into zoom on release (`BarClickTracker`); double-clicking a non-collapsed bar performs `toggle_zoom`. Right and middle clicks do nothing (the bar is chrome, not terminal; there is no context menu, as on the tab strip) |
| Drag | With mouse capture, after `SM_CXDRAG`/`SM_CYDRAG` of slop: the pane under the pointer shows the half the dragged pane would take (`PaneRect::drop_side`) in the accent colour at 35% (drawn in the content layer for the bar and in each pane's overlay for the terminal), the pointer is the move cursor over a target and the "no" cursor elsewhere. Release calls `move_pane(pane, target, side)`. No target on the pane itself or on any pinned member. Dragging a member out moves only that pane. Same window only |
| Cancel | Escape (not typed into the terminal), the window losing keyboard focus, or the dragged pane leaving the screen. A layout change under a resting pointer finds the target again |

## Find bar

`find` (`Ctrl+Shift+F`, core `ShowFind`) opens a Windows Terminal style search box at the top
right of the pane (`src/win/findbar.rs`): an Edit control with a "Find" cue banner, `.*`
(regex) and `Aa` (match case; off means the core's smart case) push-like toggles, a count
label ("3/17" for a selected match, "17 matches" before one is selected, "No results",
"Invalid" for a regex that does not compile; `labels.rs`, tested),
previous/next and close buttons with Segoe Fluent glyphs. Every edit or toggle calls
`Workspace::search_query`; Enter/F3 and the down arrow run `find_next` (towards older output),
Shift+Enter and the up arrow `find_previous`; Esc or close sends an empty query (removes the
highlights) and returns focus to the terminal. The field keeps its text: each `find` selects
all of it and searches again, also when the focus is in the field. There the Edit subclass
asks the window (`find_field_key`) if the key is the `find` shortcut; the field keeps the
other shortcuts, because some are its editing keys (Shift+Insert, Ctrl+Shift+End). The count
follows `SearchUpdated` and a 250 ms `search_status()` poll while the bar is open (output
keeps arriving). Highlights are frame overlays drawn by the renderer.

The bar is an overlay of its pane and never changes the grid size (ADR 0003). `find_layout.rs`
(tested on every host) places it 8 DIP from the top and right edges of the pane, 424 by 36
DIP, or the pane's width and height less the margins. The field takes what the other controls
leave; when it would get less than 100 DIP, controls hide in the order of the Linux find
panel: `Aa`, `.*`, the count, previous and next, close. `place_find` gives the pane the area
that the bar covers (`Session::set_search_cover`, physical pixels at the window's DPI), so
`find_next` scrolls a match clear of the bar; the cover goes when the bar closes or moves to
another pane. While `search_match_covered()` is true (the scrollback could not move the
match: a first screen, the alternate screen) the bar is translucent, 35 % opacity as on
Linux: it gets `WS_EX_LAYERED` with `SetLayeredWindowAttributes` only meanwhile, so the opaque
bar keeps its normal look. The window checks it after `SearchUpdated` (find next and previous
report after their scroll), on a new query, on each placement and with the 250 ms count poll
(a scroll by the user). The find action in another pane moves the bar there with its text and
clears the old pane's highlights; a focus move leaves it on its pane.

The terminal window has no GDI surface (`WS_EX_NOREDIRECTIONBITMAP`), so child controls would
be invisible: the bar is an owned popup that follows its pane (re-placed after every layout,
move and DPI change, hidden while the pane's tab is not selected or the dropdown is hidden).
The owner keeps its active title bar while focus is in its bar, and the dropdown does not hide
when focus moves into it. For the core the window also stays focused while its own find bar or
palette has the keyboard focus (`report_focus`: `WM_KILLFOCUS` to one of them is not reported,
`WM_APP_ACTIVE` reports when the focus leaves them for another app), so `pane_in_view` stays
true and a finished command posts no desktop toast for the pane in front of the user
(ADR 0002). Dark mode uses the `DarkMode_CFD` / `DarkMode_Explorer` control
themes (as Explorer and the file dialog do) plus `WM_CTLCOLOR*`; Win11 small rounded corners;
icon buttons get screen-reader names through MSAA dynamic annotation (`IAccPropServices`,
`findbar::set_accessible_names`); the Settings window names its two search fields and its
search result buttons the same way, and clears the names of the buttons before it destroys them.
Debug-script steps: `find <text>`, `findnext`, `findprev`, `findclose`; `shot` composites the
bar into the capture.

## Settings window

Rendered entirely from the core's schema (`ws.config().options()`; `src/win/settings.rs`, model
in `src/settings_model.rs`, unit-tested), so a new option shows up without frontend changes.
Windows 11 Settings layout with classic Win32 controls: a search field (below), a navigation
list of sections (owner-drawn list box with rounded selection and the accent pill; top-level
options are "General") and an
"Open config file" link (SysLink, with "Import from Windows Terminal..." below it when Windows
Terminal's settings exist) on the left; the section title and option cards (rounded,
title, help wrapped to as many lines as it needs with the card growing to fit, control on the right) in a scrolling page on the right; a status line
for errors. Controls by `OptionKind`: `Bool` checkbox, `Integer` edit + up-down (range from the
schema), `Float`/`Text` edit, `Shortcut` recorder button (below), `TextList` comma-separated edit, `Choice` drop-down
list (labels from the schema), `ColorScheme` drop-down of `color_schemes()` (built-in and
`themes\`), `Profile` drop-down of `config.profile_choices()` ("None", the profiles of the
config, a missing name as "(Missing)", which writes nothing) and a "Manage profiles" button
that shows the Profiles page; when there is no profile or it is missing, the help adds what
to do (`ProfileChoices::note`, in the error colour for a missing one), `FontFamily` editable
combo of the system's monospaced families (DirectWrite `IsMonospacedFont`), `Color` hex edit
+ swatch opening the system colour picker (`ChooseColorW`), `PercentOrCount` (Height and Width
of the hotkey window) a number edit + a drop-down of its unit ("%", "rows" or "columns"; the
empty field shows the default of the selected position, and another unit with a number in the
field writes that number in the new unit), `Environment` (`terminal.env`, the `env` of a
profile) a multi-line edit with one `NAME=value` on each line (`settings_model::env_text`,
`parse_env`: blank lines skipped, sorted by name; a line without `NAME=` is refused in the
status line; the core checks the names), written when the edit loses the focus. `ColorList`
and `Table` options have no row (`settings_model::sections` drops them: colours come from
schemes, the lists of link rules have their own pages). Empty fields mean "default" (cue banner shows it) and write `Unset`; an empty `TextList` field writes `Unset`, or `[]` when the default has items (`config::schema::list_value`); an empty `TextList` field without default items shows
what its items are (`ListLabels`: "Path to command, Argument 1, Argument 2" for
`terminal.command`, "Family 1, Family 2, Family 3" for `font.fallback`). Changes commit on
selection, click, Enter or leaving the field through `Workspace::set_config` (validated,
comments kept, applied at once); a rejected value shows the core's message and the field
reverts. A `terminal.command` with a new program (its first item;
`settings_model::program_to_check`) is written only after `Config::find_program` finds it,
on a worker thread that posts `WM_APP + 1` back to the window; else the status line says
why (``terminal.command: the program `x` is not in PATH (...)``), nothing is written and
the field keeps the text. A program typed with its arguments in the first item
(`pwsh -NoLogo`), whose first word is a program, gets how to write it: "Separate the
program and each argument with a comma: pwsh, -NoLogo" (`settings_model::program_problem`).
The status line shows the line of a command that cannot start or that ended right after
it started (the pane runs the default shell, see [config](config.md#commands)) when the
window opens and after each reload, unless the hotkey has a problem. `ConfigReloaded` refreshes every field
except the focused one (a profile drop-down also when focused: a selection can remove its
"(Missing)" entry); `ConfigFailed` shows the file's problem with line and column. Tab
navigation through `IsDialogMessageW` in the message loop; dark mode through the
`DarkMode_Explorer`/`DarkMode_CFD` control themes; per-monitor DPI rebuilds the page.

The Profiles page (after Terminal in the navigation list, `settings_model::profile_page`)
edits one profile at a time. Its first card is a drop-down of the profiles (the page edits
the selected one) with `config::PROFILES_DESCRIPTION` as help and a "New profile" button,
which makes a profile with a free name ("New Profile", "New Profile 2"...) through
`ws.create_profile` and focuses its name. The second card is the name: an edit that renames
the profile when it loses the focus or on Enter (`ws.rename_profile`; a name that
`Config::check_profile_name` refuses shows in the status line and the edit shows the old
name again), and "Delete…", a task dialog with `ProfileUses::delete_text` before
`ws.delete_profile`. Then the fields of `config.profile_options(name)` with the controls of
the other pages; they write `set_config("profiles.<name>.<field>", value)`. A field that the
profile does not set shows the general setting: an empty edit (cue banner "Not set:
<general value>"), the third state of a checkbox (`BS_AUTO3STATE`), or the first entry "Not
set (<general scheme>)" of a scheme drop-down; selecting these writes `Unset`. A change of
the profiles (also in the file) builds the page again; the rebuild is posted
(`WM_APP + 2`), so that no control is destroyed while it handles its own notification.
Not on Windows yet: Duplicate and the automatic switching rules (`when`), which are in the
file only.

The Triggers page and the Open Links / Link Rules selector on the Links page (`settings_model::entry_page`,
one list editor for all `EntryKind`s, everything from the core: `kind.fields()`,
`config.entries`, `entry_summary`, `check_entry`,
`ws.add_entry/set_entry/delete_entry/move_entry`) work like the Profiles page. The first card
is a drop-down of the entries (their `entry_summary` titles) with the list's description as
help (`kind.empty_text()` while the list is empty) and "New trigger" / "New link rule" /
"New rule", which makes an empty draft with the first field focused.
A saved entry has an "Order" card ("Move up", "Move down", disabled at the ends) and a
"Remove…" card (a task dialog before `ws.delete_entry`). Then one card for each field of the
entry that its `only_when` shows: text and regex fields are edits, colours edit + swatch,
choices drop-downs, switches checkboxes, the profile a drop-down of `profile_choices`, the
program of a rule of Open Links the control of the editor (below).
Changes of a saved entry are written when the field loses the focus or the choice changes
(`ws.set_entry`), only when `check_entry` finds no problem and the program is found
(`settings_model::entry_problems`). The rows get the new values before the reload
(`update_entry_rows`), so that their controls and the focus stay. While the user types, and after
each change, the help of a field with a problem shows the core's message in the error colour
(`Row::problem`). A choice that shows or hides fields builds the page again (the rebuild
keeps the scroll position, and the form's values stay in `Settings::entry` while they are
invalid). A draft is written by its "Add Trigger" / "Add Link Rule" / "Add Rule" button
(`ws.add_entry`);
with a problem it shows the problems instead. The page follows a change of the file
(`lists_changed`).

The search field above the navigation list ("Find a setting") searches with
`Config::search_options`, the ranking of all three platforms ([core API](core-api.md), "Search of
a settings window"). While the field has text, the navigation list selects nothing and the page
"Search results" ("No results" when nothing matches) has a card for each option that the core
finds, in its order: the title of the option, its page as the help, and a "Show setting"
button. After them comes a card for each page whose title has each word of the query (case
ignored; a `!not` word does not count, and at least one other word is needed), in the order
of the navigation list, with a "Show page" button: "keyboard" finds Keyboard Shortcuts
(`settings_model::search_rows`, keys `#found:<option key>` and `#page:<section>`; unit tests
check the order of the core). As on Linux, Link Rules and Open Links get no page card (the
core finds them as the options `links.rules` and `links.open`), nor does the Problems page,
which is there only while the config has problems. "Show setting" shows the page of the
option, scrolls to its card and focuses its control, as "Show setting" of the Problems page
does (`settings_model::page_of`: a field of a profile is on the Profiles page, `links.rules`
and `links.open` show the Links page with that rule list selected); "Show page" shows the page. Enter
in the field shows the first result. A screen reader calls each button by its label and the
title of its card ("Show setting: Scrollback (MiB)"). After "Show page", and after "Show
setting" of a list (`links.rules`), the navigation list has the focus. Each key press builds
the cards again. Another page (a click in the navigation list, a result, "Show Problems" of
the banner) empties the field; when the user empties it (Escape empties it too), the page from
before the search shows again. The characters of a title
that matched are not bold: the title of a card is a static label with one font. The settings
search finds no shortcuts: the Keyboard Shortcuts page has its own search field (below).

The Keyboard Shortcuts page (`settings_model::shortcut_rows`) has a search field at the top
("Find a shortcut") and a card for each action that `Workspace::search_shortcuts`
(`Config::search_shortcuts`) finds, in its order: the words in the title, then in the title or
the id ("font size" finds the three font size actions), the same order as on Linux and macOS;
an empty field lists every action, and Escape empties the field. Each key press builds the
cards again. The field is a child of the window, not of the page, so a new build of the cards
keeps its text and the focus, and a change of a shortcut keeps the scroll position. Each card
has the default in the help and a button that shows all its shortcuts, or "Off". The button
opens a menu (`shortcut_choices`): "Change <shortcut>…" and "Remove <shortcut>" for each
shortcut, "Add another shortcut…" (or "Set a shortcut…" without one) and "Revert to the
default" while the config changes the action. Change and Add record the next key press with the
recorder of the hotkey (Escape cancels, Backspace removes the shortcut being changed; a key
that types text without Ctrl, Alt or Win is refused). The first shortcut is changed with
`ws.set_shortcut`, another with `remove_shortcut` and `add_shortcut`; a shortcut that another
action had moves to this one, and the status line says so.

The sections `colors`, `dark_colors` and `light_colors` are no pages (`settings_model::sections`
drops the options of `config::is_color_override_section`; the Profiles page drops the `colors` of
the profile). When the config sets colours there, the Theme page (and the Profiles page, for the
colours of the profile) ends with one card for each, titled with the colour and its section, with
a "Remove" button (`settings_model::color_rows`, key `#color:<option key>`) that calls
`set_config(key, Unset)` and builds the page again. The list is built when the page is shown, so
a change of the file is seen at the next visit of the page.

The Problems page (`settings_model::problem_cards`, unit-tested) is first in the navigation
list, as "Problems (N)", only while the config has problems (`Workspace::config_problems`);
the window opens on the first other page, and "Show Problems" of the banner opens it. A card
per problem: the title says where the problem is and what its fix removes
(`ConfigProblem::subtitle`, "Line 5: `size = 40`"), the help is the problem in the words of
the banner, and the button is the fix ("Remove", "Reset to the Default"), else "Show
setting" for a problem of an option, else "Open config file". A problem with a fix and an
option also gets "Show setting", which selects the page of the option (a field of a profile:
the Profiles page with that profile), scrolls to its card and focuses its control. After
each reload the cards follow the problems; the rebuild is posted, as on the Profiles page,
and the page leaves the list with its last problem.

The `Shortcut` button (`hotkey.shortcut`) shows the shortcut (`Ctrl+``, or "Off"). A click
or Enter starts the recording: a subclass of the button asks for all keys (`WM_GETDLGCODE`,
so `IsDialogMessageW` passes Tab, Enter and Escape) and builds the key press as the terminal
does (`input::key_down`, then `KeyChord::from_key_event`). Escape cancels, Backspace or
Delete writes `""` (off), a modifier alone waits for the key, and a key that types text
without Ctrl, Alt or Win is refused in the status line. The status line then names the pytty
shortcut that the hotkey takes first, or why the hotkey does not work: `App::register_hotkey`
keeps the `RegisterHotKey` failure (another app owns the chord) or the missing key on this
layout, and the status line shows it while Settings is open.

A command (`settings_model::CommandRow`: the editor `links.editor`, and the program of a rule of
Open Links) has its own control: a wider card with the command edit and a button that shows the
current choice ("System Default" for the editor, "Choose" for a rule without a program, the name
of a known program, or "Custom" for a command that the user typed). The button opens a menu: the
known programs that are installed (found in `PATH` as `std::process::Command` finds them: VS Code
as `code.cmd`; or in their usual install directory), after System Default for the editor, and
"Choose Program..." (the shell's Open dialog). The editor has `pytty_core::editors`; a rule has
`pytty_core::link_programs` for its kind of link, so another kind gives another list. A known editor
also writes `links.editor_in_terminal` (on for a terminal editor, else removed); System Default
removes both. A known program of a rule also sets what opens the link ("Program", or "Program in
a new window" for a program of the terminal). A chosen file of a known program gets that program's
arguments, another file is quoted and keeps where it runs. A typed or chosen command whose
program is not found is not written: the status line (editor) or the help of the field (rule)
gives the reason (`editors::check_command`).

Opened by the core's `preferences` action (Ctrl+,) through `Ui { ui: Preferences }`, by the gear
in the tab strip (hidden with `window.tab_bar_buttons = false`), and from the window menu ("Settings", Alt+Space or right-click on the tab strip). Debug-script steps:
`settings`, `gear` (a click on that button), `shotsettings <png>`.

The window menu also has "New Window with Profile", "New Tab with Profile", "New Space",
"Show or Hide Sidebar", "Servers…" and "Activity" (the lists below) above "Settings". The first two are popup submenus with an item
per profile of the config, then "Manage profiles…" (the settings on the Profiles page),
alone without a profile. A right-click on the new-tab button (+) opens the list of "New
Tab with Profile", which ends with "Servers…" too. The items call
`ws.open_with_profile(Action::NewTab / NewWindow, focused pane, name)`, as the palette does.
The command ids (`profile_menu.rs`, unit-tested) are multiples of 16 below 0xF000, as
`WM_SYSCOMMAND` needs; a name has its `&` doubled (an access key otherwise) and is cut with
"…" after 40 characters. The window fills the submenus again on each `ConfigReloaded`.

## Sidebar

The machines, the spaces and the agents of a window at its left edge, below the tab strip and the banner
(which keep the full width). Not in the hotkey window. The core says when it shows
(`sidebar_shown`) and keeps its width (`sidebar_width`, in DIPs here); a window where the
panes would get less than 240 DIP shows it narrower. `src/sidebar.rs` has the layout and the hit testing
(unit-tested on any host), `src/win/window/sidebar.rs` the state and the mouse, and
`paint::sidebar` draws it into the content surface. `State::content_rect` starts after the
sidebar, so the rectangles of panes, dividers and title bars have its width in them already.

- Look: `sidebar_look()`, in the font and the size of the terminal. DirectWrite finds only
  installed fonts there: with a family that is only in `[font] files` the sidebar uses
  Cascadia Mono or Consolas.
- The machines list shows when `machines(window)` has rows; the spaces are those of the
  machine on screen. Both lists scroll together with the wheel.
- The agents list is below a divider and scrolls on its own. It shows the rows of
  `agents_list(window)`, so `[sidebar] agents_scope` and the order decide which agents and
  where: grouped has a heading row for each space (with `agents_scope = "all"` or
  `"window"`), priority a line between the agents that need the user and the others. A row
  has the state symbol, the place, the program and the title of the task on up to two lines
  (`SidebarFonts::title_lines` measures them); it is bold when the agent needs the user, and
  the row of the focused pane has the selection colour. With no agent it shows "no agents".
- A click on an agent calls `activate_pane`; on a heading row it does the same with the pane
  of its space. The label at the right of the heading `agents` (`AgentsSort::label`) runs
  `toggle_agents_sort`. A drag of the divider calls `set_sidebar_split`. Until then, the
  spaces have the share `SIDEBAR_SPLIT_DEFAULT` of the core.
- A click on a row calls `select_machine` or `select_space`, on + the action `new_space`. The
  click counts at the release, because a drag of a space row moves the space
  (`move_space_to`). A drag of the edge calls `set_sidebar_width`. Escape ends a drag.
- A tab dropped on a space row goes there (`move_tab_to_space`), also from another window.
  Only a row that takes the tab lights up.
- A drag of an agent row onto a space row does the same with the tab of the agent. A picture
  of the row follows below the pointer in the sidebar and the row dims. The spaces that do not take
  the tab (`move_tab_to_space_unavailable`) dim too, and over them the pointer is the
  not-allowed one. A drop in another window does nothing. A right-click on the row has
  "Move to Space" with the other spaces of the machine on screen, or one dimmed item with the reason.
  A heading row and a pinned pane, which is in no tab, have neither.
- Right-click on a space: Rename Space…, Move Tab Here, Move Up, Move Down, Close Space.
  Rename Space (also `Ui { ui: RenameSpace }`) asks in a small dialog
  (`src/win/name_dialog.rs`); an empty name follows the directory again.
- A session of "Servers…" opens in a space of its server, as a new tab with `--host` does.
- The Machines page of the settings (`MACHINES_PAGE`) edits `[[hosts]]` like the other lists.

## Command palette, shortcuts, Find in All Panes, activity list, servers, Insert Path

One popup (`src/win/palette.rs`): a search
field over an owner-drawn list, centred under the tab strip (Insert Path: at the text
cursor), closed by Esc or by clicking elsewhere; Up/Down move the selection, PgUp/PgDn by
the visible rows less one, Enter or a double-click runs it. Esc and Enter give the focus
back to the window; a click elsewhere does not take it back (that would undo a click on
another window, of pytty too). For screen readers the field is named by its grey text (Insert
Path: "Filter files and folders in <folder name>") and the list by what it lists ("Commands", "Keyboard shortcuts", "Panes with matches", "Panes",
"Servers and sessions", "Files and folders"); the list box keeps each row's text (`LBS_HASSTRINGS`: the title, then
", " and the detail).

- **Command palette** (`command_palette`, Ctrl+Shift+P): the core's `palette_items(query)`,
  re-queried on every keystroke (actions with their shortcut labels, open tabs, profiles,
  colour schemes, ranked by the core's fuzzy matcher); the `matched` characters of each title
  are drawn bold; Enter runs `run_palette_item(id)`. A disabled action (`enabled` false, last
  in the list) has its title in Fluent's disabled text colour and the reason (its subtitle)
  before its shortcut; the selection can move onto it, and Enter or a double-click does
  nothing and keeps the popup open.
- **Keyboard shortcuts** (`show_shortcuts`): every bound action with all its shortcuts, sorted,
  filtered with the core's `palette::filter_titles` (the palette's ranking).
- **Shortcuts Overlay** (`shortcuts_overlay.rs`, `show_shortcuts_overlay`, `prefix+?`): an
  owned Win32 popup sized to 80% of the monitor work area and centred, showing active
  keybindings from `ws.shortcuts_overlay()` grouped by menu in 3 to 4 balanced columns with
  vertical scrolling, a `Prefix only` checkbox and a top-right search field aligned to the
  third column (`/` focuses search). Escape or losing focus closes it.
- **Find in All Panes** (`find_globally`): each edit calls `search_all` (literal, smart case);
  rows are panes with matches (title, count, `+` while history is still searched, the
  newest match's preview line), refreshed on every `SearchUpdated` from `search_results()`;
  Enter calls `reveal_match(pane, 0)` (the core activates that window); Esc ends every
  search.
- **Activity list** (`show_activity`, no default shortcut; "Activity" in the window menu and
  in the command palette): the core's `activity_items(query)`, re-queried on every
  keystroke, one row of two lines per pane that needs the user (the title, then the group,
  the place and the directory). Enter runs `run_palette_item("pane:<id>")`, which goes to
  the pane; the row "No pane needs you" of an empty list is disabled. After each `pump`
  the app compares `activity_revision()` with the number of the last `pump`; when it
  changed, an open list reads its rows again (`Palette::reload`), and the selected pane
  stays selected.
- **Servers** ("Servers…" in the window menu and in the menu of the new-tab button): the rows of
  `server_rows(query)` ([core-api.md](core-api.md#servers)), two lines each. Opening the list
  calls `servers_start()`; Enter calls `pick_server_row(pick, focused pane)`. The popup stays
  open when the row connects to a server, and an open list reads its rows again when
  `servers_revision()` changed after a `pump`. An error to open the terminal shows in a dialog.
- **Insert Path** (`insert_path`, Ctrl+Alt+Shift+I; `Ui { ui: InsertPath(pane) }`): the
  files and folders of the folder of the pane's shell, to type one path at the cursor
  (`src/insert_path_model.rs`, unit-tested: the rows, the keys, the place). The window calls
  `insert_path_start(pane)`. An `Err` shows its text (`to_string()`) at the text cursor as a
  popup menu of one grayed row, which Esc or a click closes; while the window is in the
  background (a script asked) the text only goes to the log. Otherwise the popup opens under
  the text cursor of the pane (at the top-left corner of the pane while the cursor is
  hidden; 420 DIP wide, 8 rows; over the cursor when the work area of the monitor has no
  room under it), with the folder as the grey text of the empty field.
  The rows are `insert_path_items(pane, folder, query)`, asked again on every keystroke and
  on `InsertPathReady`: one disabled row "Loading…", the text of `Failed`, "No files or
  folders" or "No match", or the items (the matched characters bold, "Folder" at the right
  of a folder). Keys in the field: typed text filters; Tab or Right calls
  `insert_path_complete` (completing a file name into the filter with the caret at the end
  and keeping the list open, or going into a folder) and Left goes up to the parent folder
  (changing folder empties the field and renames it; with
  Shift, Ctrl or Alt held, Tab, Left and Right stay keys of the field, so Shift+Left
  selects and Ctrl+Left goes back a word); Enter calls `insert_path_commit(pane, folder\name)`, which
  types the path at the cursor and replaces nothing; `NeedsConfirmation(quoted)` asks in the
  message box of dropped files, then `paste_unchecked`. Esc, a click elsewhere, Enter, a
  command palette that opens in its place, and the end of the pane or its move to another
  window close the list with `insert_path_end(pane)`. Windows only: the folder
  is known only when the shell reports it with OSC 7 (PowerShell with the shell
  integration; ConPTY gives no folder of a process), so plain cmd.exe shows "Needs the
  folder of the shell"; `wsl` or `ssh` anywhere under the shell shows "Needs a shell on this
  machine", as does a host of another machine in OSC 7 or OSC 1337 RemoteHost. Insert Path
  and Paste Escaped are in the command palette and the shortcut list; the window menu has
  no Paste and lists neither.

## Accessibility (UI Automation)

`WM_GETOBJECT(UiaRootObjectId)` returns a non-agile `IRawElementProviderSimple` +
`ITextProvider` (`src/win/uia.rs`): a Document element named "Terminal" over the focused
pane's visible text (`Session::accessibility_text`, UTF-16 offsets). `ITextRangeProvider`
ranges are offsets into that text; character, word (with trailing spaces, as UIA expects),
line and document units come from `src/a11y_model.rs` (unit-tested); bounding rectangles
come from the grid position and cell size; `Select` calls `Session::select` (or clears for a
caret range); `GetSelection` returns the selection or the caret. When the render thread
reports a changed cursor or text in the focused pane, the window raises
`Text_TextChanged` (only if `content_generation()` moved) and `Text_TextSelectionChanged`,
and only while `UiaClientsAreListening()`. The tab strip and the other panes are not exposed
yet.

## Import from Windows Terminal

The counterpart of the macOS iTerm2 offer (`src/win/import.rs`, texts in `src/import_model.rs`,
tested). On first launch (no config file yet, `windows_terminal::Sources::detect()` finds a
`settings.json`, not declined before, no test run) a task dialog over the first window asks
"Import your Windows Terminal profiles, colours and key bindings?": a summary from the
`ImportPlan` (profiles by name, key bindings, triggers, link rules), "Show details" with the
settings left out (the first 12, one per line), and a "Show the exact changes" link that writes
the diff plus the full skipped table to `%TEMP%\pytty-windows-terminal-import.txt` and opens
it. Buttons: Import (the default), Not now (asked again next launch), Don't ask again.
Import or Don't ask again sets `HKCU\Software\PyTTY\WindowsTerminalImportDeclined`; Import
runs `plan.apply()` (the config watcher reloads) and confirms or shows the error. The Settings
link and the `import_settings` action ("Import Settings from Another Terminal...", in the
command palette; core sends `AppUi::ImportSettings`) run the same dialog over their window,
without the "Don't ask again" button, and show a failed plan ("nothing to import: ...")
instead of staying quiet. The CLI has the same import:
`pytty import windows-terminal [--dry-run]`.

## Toast notifications

Unpackaged and without the Windows App SDK (`src/win/notify.rs`). At startup the process takes
the AppUserModelID `PerkeleLabs.PyTTY` (`SetCurrentProcessExplicitAppUserModelID`, which also
groups its taskbar buttons) and registers it per user the way the Windows App SDK does for
unpackaged apps: `HKCU\Software\Classes\AppUserModelId\PerkeleLabs.PyTTY` with `DisplayName` and
`IconUri` (the embedded 256 px icon, copied to `%LOCALAPPDATA%\pytty\pytty.png`). No Start-menu
shortcut is needed (pytty-setup writes the same key and a shortcut carrying the same id, see
[Packaging](#packaging), so the zip works as well as an installed copy). Toasts go through WinRT `ToastNotificationManager::CreateToastNotifierWithId`
with a `ToastGeneric` title/body, in the group `pytty` with the tag
`pane-notification-<id>` of `Workspace::register_notification`, so each toast of a pane
stays until `WithdrawNotifications` removes it with
`ToastNotificationHistory::RemoveGroupedTagWithId` (tag, group and the AppUserModelID; not
tried on Windows yet). A `pytty notify` toast has the tag `pane-<focused pane>` and stays.
`ToastNotification::Activated` posts `WM_APP+4` to the window.

## ConPTY

`apps/windows/scripts/fetch-conpty.sh [triple] [profile]` puts `conpty.dll` and
`OpenConsole.exe` from the `Microsoft.Windows.Console.ConPTY` NuGet package (pinned version and
SHA-256, cached under `target/windows/conpty/`) next to `pytty.exe`. `pytty-pty` prefers that
sideloaded ConPTY (Windows Terminal's current one, grapheme-cluster widths) and falls back to
the kernel32 pseudo console. `conpty.dll` looks for `OpenConsole.exe` in its own directory
first (then `<arch>\OpenConsole.exe`), so both files sit flat next to the exe. Binaries are never
committed.

The program of a pane can be a batch file (`.cmd`, `.bat`) whose arguments come from the
terminal: a link in a rule of Open Links, a file for an editor in a tab. cmd.exe runs a batch file
and reads its command line as commands, so `pytty-pty` (`conpty.rs`) starts
`%SystemRoot%\System32\cmd.exe /e:ON /v:OFF /d /c` itself, with the quotes of
`std::process::Command` (CVE-2024-24576). The file that `CreateProcessW` gets decides, as a full
path without dots and spaces at its end (CVE-2024-43402). An argument with a line break for a
batch file, or with a NUL character for any program, fails the spawn. A batch file with plain
arguments (letters, digits and `#$*+-./:?@\_`) gets them without quotes. `/d` means that the
AutoRun commands of cmd.exe do not run. cmd.exe as the program that the user writes
(`cmd /c ...`) is not changed: there the arguments are commands, so do not put `{url}` or
`{path}` in such a command.

## Packaging

`apps/windows/packaging/package.ps1 -Target <triple>` turns a release build (plus
`fetch-conpty.sh <triple> release`) into `dist/pytty-setup-<version>-<x64|arm64>.exe`, the
installer, and `dist/pytty-<version>-<x64|arm64>.zip`, the same app portable. It runs on
Windows. In WSL, `just windows package` (`package.sh`) makes the installer, and
`just windows install` also installs it
([building](building.md#install-in-windows-from-wsl)). The two scripts get the files from
`apps/windows/packaging/stage.sh`, the only list of them (`package.ps1` runs it with the bash
of Git for Windows):

| File | What |
|---|---|
| `pytty.exe` | The app (release builds are GUI-subsystem) |
| `bin\pytty.exe` | The console CLI, built from `src/console.rs` (`pytty-console`): CLI subcommands run there, anything else starts `..\pytty.exe` with the same arguments and returns, like `code .`. Only `bin\` goes on PATH, so shells wait for `pytty list` and see its output, which a GUI binary gets neither of |
| `conpty.dll`, `OpenConsole.exe` | Sideloaded ConPTY |
| `web\` | The files of the web page ([web.md](web.md)), from `apps/web/build.sh target/windows/web` |
| `LICENSE.txt`, `licenses.md` | pytty's license and third-party notices |
| `build-info` | The version, the `git describe` output and a random text of this package ([building](building.md#version)) |
| `pytty-setup.exe` | Installed copies only: the uninstaller Apps & features runs, and the clean-up that pytty runs at its start ([below](#packaging)) |

The app takes `--cwd <dir>` (first window's shell starts there; no session restore) and
`--toggle-quick-terminal` (opens the hotkey window; the CLI forwards it when no pytty runs).
Parsing: `src/launch.rs` (clap, tested); `pytty_cli::run` sees the arguments first.

**pytty-setup** (`apps/windows-installer`, crate `pytty-setup`) is pytty's own installer,
written in Rust like the rest: one self-contained exe, per user and never elevated (`asInvoker`
in its manifest, which also keeps Windows' installer detection from elevating an exe whose name
contains "setup"). It installs into `%LOCALAPPDATA%\Programs\pytty` (or `--dir`; an upgrade
stays where the installed copy is) and adds, all under HKCU:

- the Start-menu shortcut `pytty.lnk` with `System.AppUserModel.ID = PerkeleLabs.PyTTY` (what the
  process adopts, so taskbar pins group with it);
- the toast registration `HKCU\Software\Classes\AppUserModelId\PerkeleLabs.PyTTY`, with the
  `DisplayName` and `IconUri` that `src/win/notify.rs` writes too;
- `bin\` at the end of the user PATH (`HKCU\Environment\Path`): the value keeps its type
  (REG_EXPAND_SZ) and the text of every other entry, and a `WM_SETTINGCHANGE` "Environment"
  broadcast lets Explorer hand new shells the new PATH;
- optionally (the dialog's checkbox, `--context-menu`, `--no-context-menu`; on for new
  installs, upgrades keep the current choice) "Open PyTTY here" on folder backgrounds, folders
  and drives: `HKCU\Software\Classes\{Directory\Background,Directory,Drive}\shell\pytty`, command
  `"<dir>\pytty.exe" --cwd "%V\."` (the `\.` stops a drive root's backslash from escaping the
  quote; `launch.rs` makes the path absolute, dropping it);
- the Apps & features entry `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\pytty`:
  `DisplayName`, `DisplayVersion`, `Publisher` (Perkele Labs), `DisplayIcon`,
  `InstallLocation`, `InstallDate`, `UninstallString`, `QuietUninstallString`, `URLInfoAbout`,
  `EstimatedSize`, `NoModify`, `NoRepair`, and `InstalledFiles`: the payload's paths, all an
  upgrade or the uninstaller may delete.

| Option | |
|---|---|
| `--quiet`, `-q`, `/S` | No windows: the exit code and `--log` report |
| `--dir <DIR>`, `/D=<DIR>` | Install folder. Must be new, empty, the registered install, or hold a `pytty.exe` (the swap moves whole folders); moving an install removes the old folder's files |
| `--context-menu`, `--no-context-menu` | "Open PyTTY here" on or off |
| `--close-running` | Close a running pytty first (quiet mode) |
| `--replace-running` | Install while pytty runs: it continues with the old version until it starts again. Not with `--close-running`. When `--dir` moves the install, a pytty must not run from the old folder |
| `--wait <SECONDS>` | Quiet mode: how long a running pytty may take to exit (5, or 60 with `--close-running`) |
| `--allow-downgrade` | Quiet mode: replace a newer installed version (the dialog asks instead) |
| `--launch` | Start pytty when done |
| `--uninstall` | Remove pytty; a build without a payload does this by default |
| `--clean-up` | Not in `--help`: delete the old versions next to this exe that no program uses. pytty runs it at its start |
| `--log <FILE>` | Append a timestamped log; setup also writes it to a redirected stderr |

Exit codes (a contract: the winget manifest maps them): 0 done, 1 failed (an install rolled
back), 2 bad command line, 3 cancelled, 4 pytty is running, 5 a newer pytty is installed,
6 another pytty-setup is running (a `Local\pytty-setup` mutex). It is a GUI-subsystem program,
so the shells of Windows do not wait for it: use `Start-Process -Wait` or `start /wait`. A
shell in WSL waits for it and gets the exit code. `--help` prints to
the console it was started from.

With `--replace-running` a running pytty can have a newer build on disk. It then shows the row
[Relaunch to Update](#relaunch-to-update). A pytty from before that function shows nothing: quit
it and start it again. Setup cannot know which one runs, so the log, the dialog and
`just windows install` name the two ways.

The window is one task dialog (the system's own dialog, Common Controls 6 and per-monitor DPI
aware, so it looks like the rest of Windows 11) that moves through its pages: what will happen,
with the context-menu checkbox; "Close pytty to continue" when it runs; progress; done, with
Launch pytty (started from the user's profile with a fresh environment block, so its shells
have the new PATH). The work runs on a thread that the dialog's timer polls. Setup logs every
page it shows (`page: Done`), which is what CI waits for when it drives the dialog.

**Payload.** The build script packs the staged files (`PYTTY_SETUP_STAGE=<dir>`, set by
`package.ps1` and `package.sh`) into the exe: a file table, one zstd frame with the files in table order, and a
SHA-256 of all of it, which setup checks before it reads anything else (layout:
`src/payload/format.rs`). Compression is zstd at level 19 with long-distance matching over a
window that spans the whole stream: `bin\pytty.exe` shares most of its code with `pytty.exe`,
and the window lets one compress against the other. Measured on the x64 release (41.9 MB):
zstd -19 alone 13.8 MB, with the long window 9.7 MB; xz -9e with the x86 BCJ filter 8.8 MB, 9 %
smaller but four times slower to decompress. Packing uses zstd's reference encoder (the `zstd`
crate, in the build script only, about 20 s); setup decodes with `ruzstd`, in pure Rust, so the
shipped exe has no C in it: 0.1 s for the x64 payload on an M-series core (C zstd takes a third
of that), and it checks the frame's checksum as well. The x64 installer is 11 MB: the 10 MB
payload and 1.2 MB of setup. Without `PYTTY_SETUP_STAGE` the payload is empty and the binary
only uninstalls: the two scripts build that first and stage it as `pytty-setup.exe`, so the
installed uninstaller is not a second copy of the payload.

**Upgrades and rollback.** Setup extracts into `<dir>.pytty-setup-new-<N>` next to the install
folder (the same volume, each file flushed to disk), renames the installed folder to the backup
`<dir>.pytty-setup-old-<N>` and the new one into its place, carries over the files in the old
folder that setup did not install (not in `InstalledFiles`), then writes the shortcut, the
registry and the PATH. Every step records its undo (the renames reversed, registry keys restored
from snapshots, the old shortcut and PATH value written back). Any failure, a panic included,
replays them, so a failed install leaves the previous version as it was.

**The backups.** Several can exist: an old pytty can still run from each of them.

- `<N>` is one more than the highest number that is there, so the highest number is the newest
  version. Setup accepts only the names that it makes (`src/folders.rs`), and the two names
  without a number of earlier setups. It never touches another folder.
- When an install is complete, setup writes the file `pytty-setup-done` into its backup. Without
  the file, a setup can still need the backup for its undo, or a setup stopped before the end.
- Setup deletes a backup only when no program uses a file in it: it opens each file exclusively
  and marks it for deletion, and one failure (an open file, a running exe, a loaded DLL) keeps
  them all. So an old pytty always has all its files.
- At its start, pytty runs its own `pytty-setup.exe --clean-up` when there is a backup
  (`src/old_versions.rs`, on a thread). While a backup stays, it tries again after 10 s and after
  60 s more, because a shell of the old pytty can still be at its end right after a relaunch. What
  stays then goes at the next start or setup. The clean-up deletes only backups with the file
  `pytty-setup-done`, and nothing while a setup runs. Each setup run also cleans up.
- A run that stopped halfway is finished by the next one. When the install folder is missing,
  the newest backup that has a `pytty.exe` is renamed back. When it is there, the files that
  setup did not install are first carried over from a backup without `pytty-setup-done`.

**A running pytty.** Setup looks for processes whose image lies in the install folder or in a
backup (pytty, the CLI, the ConPTY hosts). Windows keeps the path that a program started from,
also after one or more renames of the folder, so each old pytty is found. Without
`--replace-running`, pytty must not run. The dialog offers "Close pytty", which posts `WM_CLOSE`
to its windows (pytty saves its session and asks about tabs where programs still run) and goes
on once they have exited. Quiet, setup waits `--wait` and then fails with 4: it does not close a
terminal unasked, since winget may be running inside it. winget shows 4 as "close the
application and try again".

With `--replace-running`, setup does the same swap while pytty runs (ADR 0045). Windows cannot
overwrite or delete a running exe or a loaded DLL, but it can rename the folder that holds it.
The old pytty continues with the old files in the backup. Its new panes load the ConPTY that it
has in memory and start the `OpenConsole.exe` of the new version. The toast registration is
written without a delete, so the notifications of the old pytty work all the time.

**What stops the rename.** Windows refuses to rename the folder in these cases, measured on
Windows 11 x64. Setup tries again for 5 s, puts everything back and exits with 1:

| Cause | Windows error | What setup tells |
|---|---|---|
| A program has the folder as its working directory | 32 | The folder and the cause. Windows does not tell which program |
| A program has a file in the folder open | 5 | Also the names of the programs, from the Restart Manager |
| A program has a subfolder as its working directory or has it open | 5 | That a file or a subfolder is in use. Windows does not tell which program |

A program that only runs from the folder does not stop the rename, so setup leaves it out of
the names. Setup leaves the caller's working directory at once, and pytty leaves the install
folder at its start (a double click on `pytty.exe` starts it there).

Each message of a failed install has three parts (`src/message.rs`): what failed, what is
installed now, and how to correct it. If setup cannot put the old version back, the message gives
the folder that has it. The next install then puts it back first. The dialog, the log (the line
with `error:`) and `just windows install` show the same text.

**Uninstall.** `pytty-setup.exe --uninstall` (what Apps & features runs; `--quiet` for the
`QuietUninstallString` and winget) needs that no pytty runs, an old one included. It deletes the
backups first, then the recorded files all or nothing: each is opened
exclusively, then marked for deletion, and any failure (an open file, a running exe) unmarks the
rest. Then the shortcut, the verbs, the toast key, `HKCU\Software\PyTTY` (the app's own key,
`WindowsTerminalImportDeclined`) and the PATH entry; if one of those
fails, the uninstall entry and the uninstaller stay, so running it again finishes the job. The
running uninstaller then moves itself out of the folder with `self-replace` (a copy deletes it
once this process has exited, rustup's technique), the emptied folders go
(`%LOCALAPPDATA%\Programs` too when pytty was the last thing in it), and the uninstall entry
last. Settings and state (`%APPDATA%\pytty`, `%LOCALAPPDATA%\pytty`) stay, and so do files in
the folder that setup did not install.

**Why our own installer.** The WiX v7 toolset the MSI was built with comes under the Open
Source Maintenance Fee EULA (organisations with US$10,000 or more annual revenue that use it
for revenue-generating work must sponsor the WiX project). Our installer has no EULA, is small
(about 3,800 lines of Rust, a fifth of them the dialog, plus 1,400 lines of tests), is built
by the same cargo toolchain in the same job (no dotnet tool, no WiX version to track), cross-checks from macOS
with `cargo xwin`, and its logic is unit-tested on any host. Like rustup-init, it is one exe.
What an MSI would add if enterprise deployment ever matters: Group Policy and Intune or SCCM
line-of-business deployment, transforms (MST), per-machine installs, administrative installs,
Windows Installer's own repair and patching (MSP), and Windows tracking every file and registry
value. Intune and SCCM also deploy exe installers (as Win32 apps with the
`QuietUninstallString` and a detection rule on the uninstall key), so an MSI is only needed for
MSI-specific tooling; it would wrap the same files and keys (`pytty.wxs` is in git history,
commit 824efa5). MSIX would need a trusted signature to install at all, a different app
identity (a package family name instead of the AppUserModelID above) and a COM shell extension
for the folder verb.

**Signing hook.** Nothing is signed today. Set the repository secret `WINDOWS_SIGNTOOL_ARGS`
and `package.ps1` runs `signtool sign <those arguments>` on both `pytty.exe` files and the
uninstaller `pytty-setup.exe` (before they are zipped and packed) and on the installer
(`conpty.dll` and `OpenConsole.exe` keep Microsoft's signatures). Arguments are split on spaces,
so paths in them must not contain any. Publicly trusted code-signing keys must now live in
hardware or a cloud HSM (no exportable PFX), so the arguments name a provider. With Azure
Artifact Signing (formerly Trusted Signing), for example: `/fd SHA256 /tr
http://timestamp.acs.microsoft.com /td SHA256 /dlib <Azure.CodeSigning.Dlib.dll> /dmdf
<metadata.json>`, after an `azure/login` step and installing the signing client. Microsoft's
`azure/artifact-signing-action` does not run on Windows on ARM runners, hence the signtool
route.

**winget.** `apps/windows/packaging/winget/` is a draft manifest set (schema 1.12.0, what
winget-pkgs uses; validated against the schemas) for `PerkeleLabs.PyTTY`: `InstallerType: exe`, per
user, for x64 and arm64, with `--quiet`, `--dir "<INSTALLPATH>"` and `--log "<LOGPATH>"` as
its switches, the exit codes above mapped (`packageInUse`, `downgrade`, `cancelledByUser`,
`installInProgress`, `invalidParameter`), `ProductCode: pytty` (the uninstall entry's key) and
`AppsAndFeaturesEntries` (pytty, Perkele Labs) so winget recognises the installed app,
`Commands: pytty`, minimum Windows 10 2004 (the sideloaded ConPTY's). The URLs assume GitHub
release assets, which need a public repository, and the hashes are zeros until a release
(`package.ps1` prints the SHA-256 lines). Not submitted: publishing is the owner's call.

**CI** (`package` job in `windows.yml`, x64 and arm64, parallel to the tests): release build,
ConPTY, `package.ps1` (the uninstaller build, the zip, the installer build), the installer and
the zip as the `pytty-windows-<target>` artifact, then `test-install.ps1`: sentinel entries
(one with a `%variable%`) go into the user PATH; the dialog is driven with task dialog messages
(the pages are captured as `setup-welcome.png`, `setup-done.png` and, after a failure, `setup-failed.png`); the
files, shortcut target and AppUserModelID, toast key, verb commands, uninstall entry and PATH
(type and text) are checked; `pytty help` through PATH must reach `bin\`, and `build-info` must name its version; the full self-test
runs against the app the shortcut points to; the verb's `--cwd "<dir>\."` must start the shell
in that folder; with pytty running, `--quiet` must exit 4 and change nothing, and
`--quiet --close-running` must close it and replace the files while keeping a foreign file;
with `--replace-running`, two installs over a pytty with open panes must leave it and its panes
running, and it must open new ones, an install that fails (a locked shortcut, a shell in the
install folder, an open file) must leave everything as it was and say how to correct it, the
uninstaller must refuse while the old pytty runs, and the next pytty must remove the old
versions; then `test-relaunch.ps1` installs newer builds under a pytty and relaunches it
([Relaunch to Update](#relaunch-to-update));
the registered `QuietUninstallString` must remove everything, leave the PATH exactly as it was
and delete the uninstaller; last, an install into a folder with a space and without the context
menu, and its uninstall. Setup's logs, the captures and the self-test go to
`install-test-<target>`. The Win32 wrappers (registry snapshots, the all-or-nothing delete
against a running exe, the swap with stand-ins for a running pytty and each of its failures, the shortcut's AppUserModelID) have unit tests that the `windows` job's
`cargo test` runs.

## Relaunch to Update

After an install under a running pytty (`just windows install`, `pytty-setup --replace-running`),
each window, the hotkey window too, shows a row below the tab strip: the text of the core
(`Workspace::update_notice`), the check box "Do not show again for this version", "Dismiss" and
"Relaunch to Update". The core finds the new build about one minute after the install, or at once
when a pytty window becomes active ([core API](core-api.md#relaunch-to-update)). The sign is
another file (the file index) at the path of `pytty.exe`, and `build-info` next to it gives the
version. It is the same for the portable zip, when somebody replaces its folder. A build without
`build-info`, such as one from a source tree, shows the row without a version.

The row takes its height from the panes, as the config problem banner does, and it is below that
banner when the two show. It has one line when its parts fit, else the controls are on a second
line, and in a narrow window the buttons are on a third one (`src/chrome.rs`). Like the banner,
the row has no keyboard focus and no UIA elements. The same action is in the command palette and
in the window menu (Alt+Space) while a new build waits, also after "Dismiss".

The relaunch (`src/win/relaunch.rs`, ADR 0045) starts the installed build first and closes the old
windows only after it answered:

1. The core asks about the programs in the panes that end. Cancel keeps everything as it is.
2. The old process makes an event, `Local\pytty-relaunch-<process id>-<random number>`, and starts
   `pytty.exe` from its install path with `--relaunched-from <process id>-<random number>`. The new
   process gets the environment and the working directory of the old one, but none of its handles
   and none of its arguments. An argument, and not an environment variable, because the programs in
   the panes inherit the environment.
3. The new process opens the old process, sets the event, and waits for the end of the old process.
   It did not touch the scripting pipe, the session, the hotkey or the GPU yet.
4. The old process saves the session with the restart flag, closes its windows and ends.
5. The new process restores the windows, the tabs, the splits and the working directories, and
   shows the hotkey window if it was on the screen.

The programs in the panes end, shells in WSL too, because Windows has no pty daemon
([Not done yet](#not-done-yet)). The sessions that `tyttyy` keeps on a server stay.

When something fails:

| Failure | What happens |
|---|---|
| `pytty.exe` is not there, is not complete, or Windows does not start it | The old pytty stays with its windows and programs. A dialog tells the reason and how to correct it. pytty reads the header of the file before the start, because Windows shows a message of its own about a 16-bit program for a file that is not complete |
| The new process ends before it answers (an older build does not know the argument), or it does not answer in 30 s | The same. The old pytty ends a new process that does not answer |
| The session cannot be saved | The same. pytty tries this before it ends anything, and it ends the new process |
| The old process does not end in 20 s | The new process asks: Retry waits again. The text gives the process ID for Task Manager. With Cancel the new process ends, and the next start of pytty restores the windows |
| The argument is from an earlier relaunch, and Windows gave the process ID to another program | The event is not there, so the new process starts as usual and waits for nothing |

A second click while the new build starts does nothing. Later versions must keep the argument and
the name of the event, because the pytty from before the update uses them.

`just windows test-relaunch` runs the test of all this from WSL
(`scripts/test-relaunch.ps1`, also a part of the package job of CI). It opens windows on the
screen, which do not take the focus (a dialog gives it back at once), with settings, state and a scripting pipe of their own in
`%TEMP%`. It installs nothing. Each start of pytty writes the path of the notification icon into
`HKCU\Software\Classes\AppUserModelId\PerkeleLabs.PyTTY`, and the test puts the old value back. It
does not start while another pytty runs. The log and the pictures go to
`target/windows/relaunch-test`.

## Not done yet

- Programs do not outlive the app: `[restore] processes` has no effect on Windows, and
  quitting ends the programs in the panes as before (`quit_and_end_programs` is the same
  as `quit` here). The pty daemon (`pytty-ptyd`, [architecture](architecture.md#the-pty-daemon))
  passes PTY master descriptors over a Unix socket; a ConPTY belongs to the process that
  created it, so a Windows daemon would have to stay in the data path or hand over the
  pseudo console's pipes, which is not built.
- In the sidebar: navigation mode, a tab dropped on a machine or an agent, tooltips, and UIA
  elements for its rows.
- Keyboard focus and UIA elements for the config problem banner and for the row of a newer
  installed build. The palette and the window menu have Relaunch to Update.
- UIA elements for pane title bars and their pin buttons (like the tab strip, they are not
  exposed; `pin_pane` is reachable from the palette and its shortcut); dragging a pane to
  another window or onto a tab; a context menu on the bar.
- The Keyboard Shortcuts page cannot record a key sequence (add them in
  `[keybindings]`), and in fullscreen (no tab strip) no indicator shows a waiting key
  sequence.
- Tooltips on the find bar's buttons; colour list editing in Settings; a drag image while a tab is dragged out; toast clicks after pytty exited (needs a
  COM `CustomActivator`); UIA elements for the tab strip and non-focused panes;
  `all_workspaces`.

## Source map

| File | Contents |
|---|---|
| `scripts/fetch-conpty.sh` | Sideloaded ConPTY next to the exe |
| `scripts/self-test.ps1`, `scripts/run-logged.ps1` | CI self-test script; start pytty with its log in a file and wait |
| `scripts/test-relaunch.ps1`, `scripts/test-relaunch.sh` | Test of [Relaunch to Update](#relaunch-to-update) with a real pytty, and the same from WSL |
| `packaging/` | `stage.sh` (the list of the files), `package.ps1` (installer, zip, signing hook), `package.sh` (installer, in WSL), `test-install.ps1`, `winget/` draft; the installer itself is `apps/windows-installer` (crate `pytty-setup`, see [Packaging](#packaging)) |
| `src/old_versions.rs` | Leaves the install folder at the start, and starts the clean-up of old versions ([Packaging](#packaging)) |
| `src/launch.rs`, `src/console.rs` | App arguments (`--cwd`, `--toggle-quick-terminal`, and `--relaunched-from` of a relaunch); `bin\pytty.exe` console CLI |
| `build/main.rs`, `build/res.rs`, `build/icon.rs` | `.res` writer (icon group, `RT_MANIFEST`, `VS_VERSIONINFO`), procedural icon, linker args (`pytty.res`, `/MANIFEST:NO`) |
| `resources/pytty.manifest` | PerMonitorV2, long paths, UTF-8 code page, segment heap, Common Controls 6, asInvoker |
| `src/chrome.rs`, `src/geometry.rs`, `src/keymap.rs`, `src/dropdown.rs`, `src/find_layout.rs`, `src/labels.rs`, `src/settings_model.rs`, `src/a11y_model.rs`, `src/import_model.rs`, `src/insert_path_model.rs`, `src/tab_model.rs`, `src/pane_bar.rs`, `src/sidebar.rs` | Platform-independent, tested with `cargo test -p pytty-windows` on any host |
| `src/win/app.rs` | Workspace, notifier, event routing, classes, shared GPU, hotkey, message loop |
| `src/win/relaunch.rs` | Relaunch to Update: start the installed build, wait for the old process |
| `src/win/render.rs` | Render thread: shared pane state, compositor-clock pacing |
| `src/win/window/debug.rs`, `src/win/capture.rs` | `PYTTY_DEBUG_SCRIPT` self-test, window capture to PNG |
| `src/win/window.rs` | `Window`: mirrors one core window (tabs, pane views, renderers), input, window procedure |
| `src/win/window/sidebar.rs`, `src/win/name_dialog.rs` | The sidebar of a window and its mouse input; the dialog of Rename Space |
| `src/win/frame.rs` | DWM attributes, `WM_NCCALCSIZE`/`WM_NCHITTEST`, system menu |
| `src/win/compositor.rs` | D3D11/D2D/DComp devices, `Layer`, per-window visual tree |
| `src/win/paint.rs` | Tab strip (with status dots), caption buttons, dividers, pane title bars, pane overlays (Direct2D/DirectWrite) |
| `src/win/settings.rs`, `fonts.rs` | Settings window, monospaced font list |
| `src/win/findbar.rs`, `notify.rs`, `hotkey.rs` | Find bar, toasts, global hotkey chord |
| `src/win/dialogs.rs`, `import.rs` | Task dialogs (close confirmation, import offer, notices); Windows Terminal import |
| `src/win/palette.rs`, `uia.rs` | Command palette / shortcuts / Find in All Panes / activity list / Insert Path; UI Automation text provider |
| `src/win/input.rs`, `ime.rs`, `clipboard.rs`, `dragdrop.rs`, `theme.rs` | As named |

## Scripted self-test and CI

Every build accepts `PYTTY_DEBUG_SCRIPT` (one step per line, `src/win/window/debug.rs`), the
Windows counterpart of the macOS and Linux hooks: `do <action id>`, `type <text>` (`\n` Enter,
`\t` Tab, `\e` Escape, `\\` a backslash), `expect <text>` (waits up to 20 s for the focused
pane to show it, else the run fails), `expectlog <text>` (the same for a log line, not counting the script's own lines; scripts
log shell-integration marks, finished commands and bells), `select c1 r1 c2 r2`, `preedit <text>` / `commit <text>`, `resize <w> <h>`
(DIPs), `bar pin` (click the pin on the focused pane's title bar) and `bar move <side>` (drag
the focused pane by its title bar onto that side of the first other pane; the drop logs
`pane drop moved: ...`; both go through the real press, move and release handlers), `sidebar space <n>`, `sidebar machine <n>`, `sidebar agent <n>`, `sidebar new`, `sidebar sort`, `sidebar move <n> <m>`, `sidebar width <dip>`, `sidebar split <dip>`, `sidebar drag <n> <m>` (agent row to space row), `sidebar hold <n> <m>`, `sidebar cancel` and `sidebar tab <n>` (clicks and drags in the sidebar through the same handlers, and the active tab moved to space `n`; each change logs a line `sidebar width ... machines [...] spaces [...] agents <order> [...] split ...` for `expectlog`),
`update check`, `update notice <text>`, `update none`, `update decline`, `update dismiss` and
`update relaunch` (look for a newer installed build, wait for its row in each window or for no
row, and click its controls), `hotkeywindow` (show or hide the hotkey window), `waitfile <path>` (wait until the file is there), `settle` (until no visible pane has anything left to draw), `shot <png>` and `quit`.
`PYTTY_SCREENSHOT=<png>` adds a final settle, shot and quit. The process exits 1 when a step
failed. While a script runs, release builds print their log to stderr too
(`scripts/run-logged.ps1` starts either build with stderr in a file and waits for it), and
`PYTTY_DEBUG_LOG=<file>` gets it too. After Relaunch to Update, the new process restores the
windows and runs the script in `PYTTY_DEBUG_SCRIPT_2`. With `PYTTY_DEBUG_NO_ACTIVATE=1` the
windows of a script do not take the focus. Shots use `PrintWindow(PW_RENDERFULLCONTENT)`, which includes DirectComposition content,
cropped to the visible frame. With a script (or `PYTTY_SMOKE_EXIT_MS`) a missing GPU is logged
instead of fatal.

`.github/workflows/windows.yml` runs on `windows-latest` (x64) and `windows-11-arm`: Zig
0.16 via `mlugg/setup-zig` on x64; on arm64 the x86_64 Zig (pinned by SHA-256) under x64
emulation, because the native aarch64 Zig 0.16.0 crashes there. `Swatinem/rust-cache` caches
workspace crates too (the libghostty-vt build lives in a path crate's `OUT_DIR`); it and Zig's
global cache are saved even when a later step fails, so a red run still spares the next one
the engine build and the dependency downloads. `cargo test --workspace` runs natively (so
PTY tests use real ConPTY), the render goldens (compared with the committed ones in
`crates/pytty-render/tests/golden/windows/`; failing and missing scenes are uploaded as
`.actual.png` and `.diff.png` in the `golden-diffs-<target>` artifact), `pytty.exe`,
`fetch-conpty.sh`, then a self-test (`apps/windows/scripts/self-test.ps1`, also run against the
installed release app by the package job, see [Packaging](#packaging)) that types
`echo ('hel' + 'lo')` into the default shell, waits for `hello`, splits, repeats, pins the
split's right pane with the pin button on its title bar, opens a second tab, moves the focus
right into the pinned pane and expects its text there (`pytty-pinned.png`), unpins it with
the same button, drags it by its title bar to the left of the tab's other pane and expects
the drop in the log and that pane to its right (`pytty-moved.png`), opens the
find bar, opens Settings, and uploads the captures and the log. One step prints the app icon
inline with OSC 1337 File from pwsh (`pytty-image.png`), to see whether images survive ConPTY.
Another runs `cd C:\; pwsh -NoProfile -Command 'exit 3'` in the default pwsh (automatic shell
integration) and waits with `expectlog` for an OSC 133 prompt mark and `CommandFinished` with
exit status 3. In the split, `pytty set-badge CI` (the CLI, over IPC) sets a badge and
pwsh rings the bell for 1.5 s with `bell = "visual"` (a `PYTTY_CONFIG` file); one shot
(`pytty-badge-bell.png`) shows both. A "Check pwsh"
step prints which `pwsh` is on PATH, so the core's skip-if-missing pwsh integration test runs.
The app-level steps run even when the test step failed.

## Verification without a Windows machine

- `cargo test -p pytty-windows` (any host): chrome layout/hit testing, modifier mapping, which panes a tab's status dot speaks for (pinned pane), pane title bar geometry, hit testing and drag state.
- `cargo clippy -p pytty-windows --target x86_64-pc-windows-msvc`: full type check of the Win32 code.
- `cargo xwin build --target x86_64-pc-windows-msvc -p pytty-windows` (and `aarch64-pc-windows-msvc`):
  links the real executable with `lld-link` against the Windows SDK.
- Resources: the `.exe` contains the icon group (8 PNG sizes, 16-256), version info and the
  manifest; check with any PE resource viewer.
- Debug-script runs under Wine work too (steps, `shot`, exit codes), but the screen stays
  empty because Wine's ConPTY delivers no output, and Wine's `PrintWindow` leaves the find
  bar's child controls out. Wine shows real windows on the Mac desktop and can take focus,
  so do not run GUI scripts under Wine while someone is typing on that machine.
- Wine smoke run (see [building.md](building.md#windows)): `PYTTY_SMOKE_EXIT_MS=<ms>` makes the
  app start without a GPU (Wine's DirectComposition returns `E_NOTIMPL`), logs the first pane's
  screen and quits after that many milliseconds, exit code 0. Result with Wine 7.7: config
  loads, the workspace opens a window, the native window is created, the shell is spawned
  through the kernel32 pseudo console and exits at once with status 0 (Wine gives ConPTY
  clients no console handles, so no output arrives), `close_on_exit` closes the pane, the core
  sends `WindowClosed`, the app quits cleanly. (Result before 2026-11-23: now a login shell
  that ends at once keeps its pane with a notice, so the window stays until the smoke
  time ends; not run again.) With the sideloaded `conpty.dll` Wine fails the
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
`windows-numerics` stays at 0.3 and pytty-setup's `windows-registry` at 0.6 (windows-result 0.4,
windows-strings 0.5) to match `windows` 0.62.
