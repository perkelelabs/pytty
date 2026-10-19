# macOS frontend

Swift 6 (strict concurrency, default `MainActor` isolation) + AppKit, macOS 14+. Lives in
`apps/macos`, a SwiftPM package; `scripts/bundle.sh` turns the executable into `Kukka.app`.
Build commands are in [building.md](building.md#macos-app).

## Layout

```
apps/macos/
  Package.swift
  Sources/KukkaModel/     pure Swift, unit tested: PaneTree (split layout), KeyEvent + Key
                          (W3C codes, macOS keycode table), mouse/scroll events, ShellEscape
  Sources/Kukka/
    App/                  AppDelegate, MainMenu, SecureInput, ServiceProvider, DebugAutomation
    Window/               TerminalWindowController (one native tab), PaneContainerView + PaneSplitView
    Terminal/             TerminalView (+Keyboard, +Mouse, +Pasteboard)
    Surface/              TerminalSurface protocol, PlaceholderSurface
    Hotkey/               GlobalHotKey (Carbon), HotkeyWindowController
  Tests/KukkaModelTests/  swift-testing
  Resources/              Info.plist template, entitlements, AppIcon.icns (generated once)
  scripts/                bundle.sh, make-icon.swift
```

## Design

- **TerminalView is glue only.** It turns AppKit events into the neutral `KeyEvent`,
  `MouseButtonEvent`, `ScrollEvent` from `KukkaModel` and hands them to a `TerminalSurface`.
  The surface (session + renderer behind `kukka-ffi`) decides encoding, keybindings, selection,
  mouse reporting. `PlaceholderSurface` stands in until the core is linked: it clears the Metal
  layer on vsync and echoes input, so the whole event and vsync path is exercised.
- **Metal layer.** `makeBackingLayer` returns a `CAMetalLayer` (`framebufferOnly`,
  `contentsGravity = .topLeft` so live resize never stretches). `layerContentsRedrawPolicy =
  .never`: AppKit never draws. `viewDidChangeBackingProperties` sets `contentsScale` from the
  window's `backingScaleFactor`; the surface gets the size in physical pixels plus the scale.
  The view is flipped, so all positions handed to the core are top-left pixels.
- **Vsync.** `NSView.displayLink(target:selector:)` (macOS 14+) gives a `CADisplayLink` that
  follows the view's screen. It pauses itself when the surface has nothing new and the
  surface's wakeup (`surfaceNeedsDisplay`) unpauses it: no idle redraws.
- **Layout is model-driven.** Each tab owns a `PaneTree` (binary split tree + focus + zoom);
  `PaneContainerView` rebuilds the view hierarchy from it, reusing the terminal views so layers
  and sessions survive. Divider drags write ratios back into the model. Pane navigation is
  geometric (neighbour with the largest shared edge). In phase 2 the tree mirrors the core's
  layout model instead of being owned here.
- **Tabs are native NSWindow tabs** (`tabbingIdentifier`, `addTabbedWindow`,
  `newWindowForTab:` for the "+" button). One `TerminalWindowController` per tab.
- **Keyboard.** `keyDown` runs `interpretKeyEvents` so input methods see every key;
  `insertText` during keyDown accumulates committed text, `setMarkedText` drives the preedit.
  One `KeyEvent` per committed string goes to the surface; keys that only committed a
  composition are not sent. `doCommand(by:)` is swallowed (no beeps). Option-as-alt: the
  surface returns the translation modifiers, and the view asks AppKit for characters with
  those. Cmd shortcuts go to the menu first; unclaimed ones arrive in keyDown and are passed on
  with the super modifier. ctrl+Return and ctrl+/ are rescued from AppKit in
  `performKeyEquivalent`. Same approach as Ghostty's `SurfaceView_AppKit.swift`.
- **Paste and drop.** Files become backslash-escaped paths (`ShellEscape`, like Terminal.app),
  dropped paths get a trailing space; everything goes through `surface.paste` so the core's
  bracketed paste and paste warnings apply.
- **Services.** As a requestor the view offers its selection to services (Look Up, Search
  with Google, ...). As a provider, Info.plist declares "New Kukka Window Here" / "New Kukka
  Tab Here" for folders (Finder > Services); folders dropped on the Dock icon open a window.
- **Secure Keyboard Entry** (app menu) uses Carbon `EnableSecureEventInput`, released while
  the app is inactive so it never leaks to other apps; the choice persists in UserDefaults.
- **Hotkey window.** `GlobalHotKey` wraps Carbon `RegisterEventHotKey`: still the API to use on
  macOS 26 because it needs no Accessibility / Input Monitoring permission (CGEventTap and
  NSEvent global monitors do; Ghostty uses an event tap and must prompt). Since macOS 15 a
  hotkey needs a modifier besides Shift/Option. Default is ctrl+` until the config provides
  one. The window is a non-activating floating `NSPanel` on all Spaces and over full-screen
  apps; it slides down from the top of the screen under the pointer and slides away on focus
  loss, returning focus to the previous app.
- **Entitlements.** Not sandboxed. Hardened runtime with camera, microphone, contacts,
  calendars, location, photos and Apple Events entitlements plus usage strings: TCC attributes
  requests from programs run in the terminal to the app, and without these they are denied.
- **Menus** are built in code (`MainMenu.swift`) and dispatched through the responder chain:
  TerminalView (copy/paste/font size/clear) then TerminalWindowController (splits, panes,
  zoom) then NSWindow (tabs, full screen) then AppDelegate (new window/tab, hotkey, secure
  input). AppKit localizes shortcuts to the keyboard layout (e.g. cmd+] shows as cmd+ä on a
  Finnish layout). Find items are present but disabled until core search lands.

## Verifying (debug builds)

The agent environment has no Screen Recording permission, so `screencapture` fails. Debug
builds instead accept `KUKKA_DEBUG_SCRIPT`, semicolon-separated steps run after launch
(`DebugAutomation.swift`): `action:<selector>` (through the responder chain, like a menu),
`type:<text>`, `snapshot:<png>` (the app captures its own window, no permission needed),
`menu:<txt>` (dump of the menu bar with shortcuts and enabled state), `hotkey`, `quit`.

```sh
open -W --env "KUKKA_DEBUG_SCRIPT=action:splitRight:;type:hi;snapshot:/tmp/k.png;quit" \
  target/macos/app/debug/Kukka.app
```

Launch through `open` so the app activates; the bare binary starts without a key window.

## Rust core bridge (kukka-ffi)

- `crates/kukka-ffi` is a hand-written C ABI: `extern "C"` functions, opaque handles, plain
  `#[repr(C)]` data, C callbacks with a `userdata` pointer. A panic in an `extern "C"`
  function aborts instead of unwinding into Swift.
- cbindgen 0.29 (`crates/kukka-ffi/cbindgen.toml`) generates `include/kukka.h`; next to it,
  `module.modulemap` declares the Clang module `KukkaCore`.
- `apps/macos/scripts/build-core.sh` builds the static library per target with
  `MACOSX_DEPLOYMENT_TARGET=14.0`, combines the slices with `lipo` and wraps the result with
  `xcodebuild -create-xcframework` into `apps/macos/Frameworks/KukkaCore.xcframework`
  (git-ignored). `Package.swift` consumes it as a `binaryTarget`; Swift does `import KukkaCore`.
- The staticlib bundles every Rust dependency, including the Zig-built `libghostty-vt.a`
  that `libghostty-vt-sys` links statically. The x86_64 slice comes from Zig cross-building
  with `-Dtarget=x86_64-macos-none`. Checked 2026-10-19 with a probe crate: both slices hold
  libghostty-vt, link at deployment target 14.0 without warnings, and run (x86_64 under
  Rosetta). rustc only links crates that are actually referenced, so libghostty-vt shows up
  in `libkukka_ffi.a` once kukka-ffi calls into kukka-vt.
- At launch `Core.checkABI()` compares `kukka_abi_version()` with the header's
  `KUKKA_ABI_VERSION` and stops if they differ.
- Callbacks: `MainThreadCallback` (`Sources/Kukka/Core/Core.swift`) provides a
  `nonisolated` C trampoline that hops to the main queue. The Swift object is the
  `userdata` and must outlive every call. Debug step `ffi-ping` tests it from a Rust thread.

Next: a `CoreSurface` implements `TerminalSurface` on the session and renderer handles and
replaces `PlaceholderSurfaceFactory`.

## Core owns layout and actions (phase 2 rule)

kukka-core owns the window / tab / split-tree layout model and the Action + keybinding
model, so all three OSes behave the same. The Swift side is a thin mirror:

- `PaneTree`'s split, remove, neighbour, zoom and ratio logic goes away. Views are rebuilt
  from layout snapshots the core sends through kukka-ffi. Divider drags and focus clicks
  become core calls.
- Menu items keep their native titles and positions, but each one dispatches a core Action.
  Shortcuts and enabled/checked state come from the core keybinding config, not from
  `MainMenu.swift` literals.
- What stays native: the views, NSWindow tabs, menus as UI, IME, pasteboard, Services,
  secure input, the hotkey registration API and window animation.
