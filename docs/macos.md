# macOS frontend

Swift 6 (strict concurrency, default `MainActor` isolation) + AppKit, macOS 14+. Lives in
`apps/macos`, a SwiftPM package that links the Rust core (`crates/kukka-ffi`) as
`KukkaCore.xcframework`; `scripts/bundle.sh` builds both and assembles `Kukka.app`.
Build commands are in [building.md](building.md#macos-app).

## Layout

```
apps/macos/
  Package.swift
  Sources/KukkaModel/     pure Swift, unit tested: the core's layout snapshot as Swift types
                          (PaneNode tree decoded from the flat pre-order array), ShellEscape
  Sources/Kukka/
    Core/                 Core: Swift wrapper over kukka.h (notify, events, snapshots, actions)
    App/                  AppDelegate, MainMenu, SecureInput, DebugAutomation
    Window/               TerminalWindows (core events -> AppKit), WindowGroup (one core
                          window), TabWindowController (one core tab = one NSWindow),
                          PaneContainerView + PaneSplitView
    Terminal/             TerminalView (+Keyboard, +Mouse, +Pasteboard)
    Hotkey/               GlobalHotKey (Carbon), HotkeyWindowController
  Tests/KukkaModelTests/  swift-testing
  Resources/              Info.plist template, entitlements, AppIcon.icns (generated once)
  scripts/                build-core.sh, bundle.sh, smoke.sh, make-icon.swift
crates/kukka-ffi/         the C ABI (src/), cbindgen.toml, include/kukka.h + module.modulemap
```

## The core owns behaviour

kukka-core owns windows, tabs, the split tree, focus, zoom, every action, keybindings and
config. The Swift side mirrors it and does platform work only:

- **Events drive the UI.** The core's notify callback (any thread) hops to the main queue.
  `Notify::Workspace` polls `kukka_app_poll_events`; a pane notification marks that pane's
  view for redraw and the poll happens after drawing (session events ride on pane
  notifications). `TerminalWindows` handles each event: `WINDOW_OPENED` creates a
  `WindowGroup`, `LAYOUT_CHANGED` / `TITLE_CHANGED` re-read `kukka_app_snapshot` and apply
  it, `COPY_TO_CLIPBOARD`, `PASTE_REQUESTED`, `FONT_SIZE_CHANGED`, `TOGGLE_FULLSCREEN`,
  `OPEN_CONFIG`, `QUIT` do the platform side.
- **Windows and tabs.** One core window = one native tab group; one core tab = one NSWindow
  (`TabWindowController`). `WindowGroup.apply` reconciles the snapshot: creates tab windows,
  keeps the native tab order equal to the core's (`addTabbedWindow` after the predecessor,
  `removeWindow` to move), selects the active tab, rebuilds the split view and moves focus
  to the core's focused pane. Tab windows and pane views live in `TerminalWindows` by core
  id, because tabs move between windows; after each event batch anything no core window
  shows any more is freed. A new window is sized from `kukka_app_initial_grid` (configured
  columns x rows times cell size plus padding) before any renderer exists.
- **Native gestures go back as core calls**: clicking a tab selects it, the tab close button
  and red button perform `close_tab`, the "+" button performs `new_tab`, key/resign forwards
  window focus (focus reports, hollow cursor). Tab drags, "Move Tab to New Window" and
  "Merge All Windows" change the native tab bars behind our back: KVO on every
  `NSWindowTabGroup.windows` (plus window-became-key) schedules a reconcile pass that finds
  the first difference (a tab alone in a new bar, a tab in another window's bar, a reordered
  bar) and calls `kukka_app_move_tab`; the resulting layout change brings everything in line.
- **Splits.** `PaneContainerView` builds nested `PaneSplitView`s from the tab's tree (only the
  focused pane while zoomed) and reuses the terminal views; a ratio-only change relayouts
  without rebuilding. Divider drags call `kukka_app_set_split_ratio`.
- **Menus are core actions.** `MainMenu.swift` only decides placement; each item carries a
  core action id, its title and shortcut come from `kukka_app_actions` (so from the user's
  `[keybindings]`, refreshed on config reload), and validation asks
  `kukka_app_action_state` for the focused pane. Items dispatch `performCoreAction:` through
  the responder chain to the focused `TerminalView`; `AppDelegate` handles `new_window` and
  `quit` when no terminal is open. Key equivalents are not localized per layout
  (`allowsAutomaticKeyEquivalentLocalization = false`): the menu shows the shortcut as
  configured and the core does the layout-aware matching. Pure macOS items stay native:
  Services, Hide, Minimize, Zoom, Show Tab Bar / All Tabs, Secure Keyboard Entry, the
  hotkey window.

## TerminalView

- **Metal layer + renderer.** `makeBackingLayer` returns a `CAMetalLayer` (`framebufferOnly`,
  `contentsGravity = .topLeft` so live resize never stretches); `layerContentsRedrawPolicy =
  .never`. Once the view is in a window, `kukka_surface_new` creates the pane's renderer on
  that layer (physical pixels + `backingScaleFactor` + the window's font size), which also
  fits the terminal grid to the view. Size and scale changes call `kukka_surface_resize`;
  font size changes (core `FONT_SIZE_CHANGED`, config reload) call
  `kukka_surface_set_font_size`. The view is flipped, so positions sent to the core are
  top-left pixels.
- **Render thread + vsync.** Every pane's `NSView.displayLink(target:selector:)` (macOS 14+,
  follows the view's screen) is scheduled on one render thread with its own run loop
  (`RenderThread`, `PaneRenderer`), so a busy main thread never delays output. The tick
  calls `kukka_surface_draw`, which does all GPU work for the pane (creating the renderer,
  pending resize / font changes, fill + render through the session's `Arc<Session>` handle)
  and returns whether the pane still needs rendering: true while a program holds output with
  synchronized updates (DECSET 2026, used by zsh themes). Otherwise the link pauses until
  the next notify, which wakes it from the main thread: no idle redraws. All wgpu calls stay
  on the render thread because the renderers share one device, and configuring a surface
  from the main thread while the render thread submits work fails in wgpu ("Failed to wait
  for GPU to come idle"). Main-thread calls (`kukka_surface_resize`,
  `kukka_surface_set_font_size`) only record the change. 1M lines of `seq` take about 1 s.
- **Keyboard.** `keyDown` runs `interpretKeyEvents` so input methods see every key;
  `insertText` during keyDown accumulates committed text, `setMarkedText` holds the preedit.
  One `KukkaKeyEvent` per committed string goes to `kukka_app_key` (native keycode, mods with
  sides, consumed mods, text, unshifted character); the core maps the keycode, runs
  bindings and encodes. Keys that only committed a composition are not sent;
  `doCommand(by:)` is swallowed (no beeps); ctrl+Return and ctrl+/ are rescued in
  `performKeyEquivalent`. Command shortcuts go to the menu first; whatever it does not claim
  arrives in keyDown, where the core may still bind it (second chords such as cmd+shift+=).
  Same approach as Ghostty's `SurfaceView_AppKit.swift`.
- **IME preedit** is drawn as a native underlined label at the cursor cell
  (`kukka_surface_metrics`); the candidate window is placed with `firstRect` from the same
  cursor rectangle. The core's frame has no preedit yet.
- **Mouse.** Press/release/drag/move go to `kukka_app_mouse` (reporting, selection,
  focus-on-click); an `IGNORED` right click shows the context menu (core actions). Scrolling
  goes to `kukka_app_scroll` in lines (trackpad points divided by the cell height, wheel
  lines as they are); the core keeps the fractions and routes it like a wheel (programs
  with mouse reporting, arrow keys on the alternate screen, else the viewport).
- **Clipboard.** Copy and paste are core actions; the core answers with
  `COPY_TO_CLIPBOARD` / `PASTE_REQUESTED`. Pasted, dropped and Services text goes through
  `kukka_app_paste`; `NEEDS_CONFIRMATION` shows a sheet, then `paste_unchecked`. Dropped
  files become backslash-escaped paths plus a trailing space (`ShellEscape`, like
  Terminal.app).
- **Services as requestor**: the selection is offered to services (Look Up, Search with
  Google, ...) and service results are pasted.

## Other native pieces

- **Secure Keyboard Entry** (app menu) uses Carbon `EnableSecureEventInput`, released while
  the app is inactive so it never leaks to other apps; the choice persists in UserDefaults.
- **Hotkey window.** `GlobalHotKey` wraps Carbon `RegisterEventHotKey`: still the API to use on
  macOS 26 because it needs no Accessibility / Input Monitoring permission (CGEventTap and
  NSEvent global monitors do; Ghostty uses an event tap and must prompt). Since macOS 15 a
  hotkey needs a modifier besides Shift/Option. Default is ctrl+` until the config has a
  setting. The window is a borderless floating `NSPanel` on all Spaces and over full-screen
  apps, holding its own core window (active tab only); it slides down from the top of the
  screen under the pointer and away on focus loss, returning focus to the previous app.
- **Appearance.** The core's `[light_theme]` follows `NSApp.effectiveAppearance`.
- **Entitlements.** Not sandboxed. Hardened runtime with camera, microphone, contacts,
  calendars, location, photos and Apple Events entitlements plus usage strings: TCC attributes
  requests from programs run in the terminal to the app, and without these they are denied.

## Rust bridge (kukka-ffi)

- Hand-written C ABI: `extern "C"` functions, opaque handles (`KukkaApp` = the core
  `Workspace`, `KukkaSurface` = one pane's `Renderer` + `Frame`), plain `#[repr(C)]` data,
  C callbacks with a `userdata` pointer. Ids are the core's `u64`s (0 = none). Strings out
  are valid during a callback or owned (`kukka_string_free`). A panic aborts instead of
  unwinding into Swift. `KUKKA_ABI_VERSION` is checked at launch.
- cbindgen 0.29 (`crates/kukka-ffi/cbindgen.toml`) generates `include/kukka.h`; next to it,
  `module.modulemap` declares the Clang module `KukkaCore`.
- `scripts/build-core.sh` builds the static library per target with
  `MACOSX_DEPLOYMENT_TARGET=14.0`, combines the slices with `lipo` and wraps the result with
  `xcodebuild -create-xcframework` into `apps/macos/Frameworks/KukkaCore.xcframework`
  (git-ignored), consumed as a SwiftPM `binaryTarget`. The staticlib bundles every Rust
  dependency, including the Zig-built `libghostty-vt.a` (x86_64 cross-built by Zig with
  `-Dtarget=x86_64-macos-none`).

## Not done yet (needs core API)

- "New Kukka Window/Tab Here" Services and opening folders need a working-directory
  parameter for new windows and tabs; removed from Info.plist until then.
- Close confirmation for running programs (`[window] confirm_close`) needs a "has a running
  foreground program" query.
- Find bar (`SHOW_FIND` beeps for now), notifications (OSC 9/777), progress, preedit drawn
  by the renderer, hotkey shortcut from the config.

## Verifying (debug builds)

The agent environment has no Screen Recording permission, so `screencapture` fails. Debug
builds accept `KUKKA_DEBUG_SCRIPT`, one step per line (`DebugAutomation.swift`): `core:<id>`
(perform a core action on the focused pane), `action:<selector>`, `type:<text>`, `enter`,
`ime:<text>` / `commit:<text>` (drive NSTextInputClient like an input method),
`drag:x1,y1,x2,y2`, `wheel:<lines>`, `native:tabout|merge|tofront` (native tab bar
gestures), `clip:<text>`, `pbdump:<file>`, `resize:<w>x<h>`, `wait:<s>`, `snapshot:<png>`
(the app captures its own window, no permission needed), `layout:<txt>` (core windows and
tabs next to the native tab order), `menu:<txt>`, `hotkey`, `quit`. `scripts/smoke.sh` runs a script file (or stdin) against the debug app
without activating it, so it never takes the keyboard from whoever uses the machine
(`open` would activate it and real typing would land in the test shell):

```sh
apps/macos/scripts/smoke.sh - <<'EOF'
wait:1.5
type:printf '\e[1;31mred\e[0m 你好 🙂\n'
enter
wait:1
snapshot:/tmp/kukka.png
quit
EOF
```

Not activated means no key window: cursors draw hollow and menu items validate as disabled.
