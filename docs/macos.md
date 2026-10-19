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
- **Render threads + vsync.** Each pane has its own render thread with a run loop
  (`RenderThread`, `PaneRenderer`) on which its `NSView.displayLink(target:selector:)`
  (macOS 14+, follows the view's screen) fires, so heavy output or a slow drawable in one
  pane never delays another, and a busy main thread never delays output. The tick calls
  `kukka_surface_draw`, which does the pane's GPU work (creating the renderer, pending resize
  / font changes, fill + render through the session's `Arc<Session>` handle) and returns
  whether the pane still needs rendering: true while a program holds output with
  synchronized updates (DECSET 2026, used by zsh themes). Otherwise the link pauses until
  output wakes it: the core's notify callback wakes the pane's renderer directly from the
  PTY thread (`NotifyRouter`, coalesced), and the main thread only gets one batched hop for
  events. The renderers share one GPU device; device-level work is serialized inside
  kukka-render (docs/rendering.md, threading contract). Main-thread calls
  (`kukka_surface_resize`, `kukka_surface_set_font_size`) only record the change.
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

- **Notifications and attention** (`Attention.swift`). OSC 9 / 777 notifications and the
  bell post a `UNUserNotificationCenter` notification unless the pane is the one being
  looked at (app active, window key, pane focused); a watched pane's bell just beeps.
  Permission is requested on the first post, not at launch. While the app is inactive each
  notification bumps the Dock badge (cleared on activation) and bounces the Dock icon once.
  Clicking a notification focuses its pane, selects its tab and brings the window front.
  Banners also show while the app is active, for other panes. Long-command notifications
  wait for a core event (command finished with duration).
- **Progress** (OSC 9;4): each native tab shows its pane's progress as the tab's
  `accessoryView` (a small pie when determinate, a spinner when indeterminate, a red warning
  symbol on error); the Dock tile draws the app icon with a progress bar (average of the
  determinate panes, red on error).
- **Accessibility** (`TerminalView+Accessibility.swift`). Each pane is an `AXTextArea`
  ("terminal") whose value is the visible screen, one line per row (built from the rendered
  frame by `kukka_surface_text`); line ranges, insertion point (the cursor), selected
  range (the core's selection located on screen), frames of ranges and hit testing come from
  `AccessibleText` (KukkaModel). New output posts `valueChanged` at most four times a second
  while VoiceOver runs. A core accessibility text API (exact selection range, scrollback)
  is requested.
- **Translucent windows.** With `[window] opacity` below 1 the tab window becomes
  non-opaque with an `NSVisualEffectView` (behind-window blending) under the terminal; the
  renderer draws the background colour at that opacity on top. Updated on config reload.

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
- Find bar (`SHOW_FIND` beeps for now), long-command notifications, preedit drawn by the
  renderer, hotkey shortcut from the config, the Settings window (needs a core "set config
  key" API).

## Verifying (debug builds)

**Hard rule: test runs never take the keyboard.** The user works on the same Mac; a test
window that becomes key receives their real keystrokes. With `KUKKA_DEBUG_SCRIPT` set
(debug builds only) `FocusPolicy` makes the app an `.accessory` app before any window
exists, never calls `activate()`, shows windows with `orderFrontRegardless()` (never
`makeKeyAndOrderFront`), and exits with code 3 the moment the app becomes active. Input
comes only from the script (synthesized events sent to the window), never from real
events. `scripts/smoke.sh` also compares the frontmost app (`lsappinfo front`) before and
after the run and fails if it changed. Every code path that shows a window or activates
goes through `FocusPolicy`; never launch test runs with `open`.

The agent environment has no Screen Recording permission, so `screencapture` fails. Debug
builds accept `KUKKA_DEBUG_SCRIPT`, one step per line (`DebugAutomation.swift`): `core:<id>`
(perform a core action on the focused pane), `action:<selector>`, `type:<text>`, `enter`,
`ime:<text>` / `commit:<text>` (drive NSTextInputClient like an input method),
`drag:x1,y1,x2,y2`, `wheel:<lines>`, `native:tabout|merge|tofront` (native tab bar
gestures), `clip:<text>`, `pbdump:<file>`, `resize:<w>x<h>`, `wait:<s>`, `snapshot:<png>`
(the app captures its own window, no permission needed), `layout:<txt>` (core windows and
tabs next to the native tab order), `notifications:<txt>` (what would have been posted;
smoke runs never post), `ax:<txt>` (the focused pane's accessibility attributes),
`menu:<txt>`, `hotkey`, `quit`. `KUKKA_CONFIG=<file>` points the app at a test config
instead of `~/.config/kukka/config.toml` (never edit the user's config in tests). `scripts/smoke.sh`
runs a script file (or stdin) against the debug app:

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

No window is ever key in a smoke run: cursors draw hollow and menu items validate as
disabled.
