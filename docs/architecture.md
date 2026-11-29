# Architecture

kukka is a terminal emulator with iTerm2's essential features on macOS, Windows and Linux.
One shared Rust core does everything that is not platform UI; each OS gets a fully native
frontend. Decisions below were researched on 2026-10-19 (versions pinned at that date).

## Principles

- **The core is the product.** Terminal emulation, PTYs, rendering, text, config, keybindings,
  actions, layout model (windows/tabs/splits), search, shell integration, triggers: all core.
  Behaviour is identical everywhere because it is literally the same code.
- **Frontends are thin and fully native.** Window chrome, tab bar, menus, settings UI,
  IME, accessibility, clipboard, drag and drop, notifications (the core keeps which ones a
  pane has and says when they go, ADR 0002), global hotkey. Nothing
  cross-platform-toolkit-ish (no Electron, no Qt-on-Mac, no custom-drawn fake widgets).
- **Native feel comes from chrome and input, not grid pixels.** The grid is drawn by one
  shared GPU renderer; glyph rasterization uses the platform rasterizer so text looks native.
- **Config is a text file.** Versionable, hot-reloaded, diffable. Native settings UIs edit
  the same file. (Fixes iTerm2's plist/prefs-UI problem.)
- **Fast by default.** No async runtime in the core (ADR 0019), no work on the UI thread that can block
  on a PTY, render on vsync only when dirty.

## Repository layout

```
crates/
  kukka-pty      PTY: Unix (rustix posix_openpt + posix_spawn), Windows ConPTY (sideloaded conpty.dll, kernel32 fallback)
  kukka-vt       Thin safe wrapper over libghostty-vt behind our own `Vt` API (swappable engine)
  kukka-core     Workspace (windows, tabs, splits, actions), sessions and IO threads, frame
                 building, keybindings, config with hot reload, themes, search, shell
                 integration (OSC 133/7/1337), inline images, tmux control mode, profiles,
                 triggers, broadcast input, copy mode, timestamps. API: core-api.md
  kukka-text     Fonts: discovery/fallback, shaping (harfrust), rasterizer trait
                 (CoreText / DirectWrite / swash), procedural sprites (box drawing etc.)
  kukka-render   wgpu renderer: cell grid -> instanced quads + glyph atlas; surface abstraction
  kukka-frame    The core <-> renderer contract: plain-data `Frame`, no locks, no GPU types
  kukka-ipc      Scripting socket (Unix socket / named pipe), versioned JSON lines: server and client
  kukka-cli      The `kukka` command line over kukka-ipc; the Windows and Linux binaries embed it
  kukka-ffi      C ABI over kukka-core + kukka-render for Swift (cbindgen -> include/kukka.h)
  kukka-host-agent  Flatpak only: runs terminals on the host (static musl, ADR 0018; see docs/linux.md)
third_party/
  libghostty-vt-sys  Vendored fork of the libghostty-rs -sys crate: Ghostty pin, MSVC cross-build patch
apps/
  macos          Swift 6 + AppKit, links KukkaCore.xcframework built from kukka-ffi
  windows        Rust + windows-rs: Win32, DWM Mica, custom tab strip, DirectComposition surface
  linux          Rust + gtk4-rs + libadwaita: AdwTabView, dmabuf texture + GtkGraphicsOffload
  windows-installer  `kukka-setup`: the Windows installer and uninstaller, one exe, per user
docs/            this documentation
```

Rust frontends (Windows, Linux) use the Rust API of `kukka-core` directly. Only Swift goes
through the C ABI.

## Stack (versions as of 2026-10-19)

| Concern | Choice | Notes |
|---|---|---|
| VT engine | `libghostty-vt` from libghostty-rs git `d2036ba` (Ghostty `3425025e`, 2026-10-04; MIT) | crates.io 0.2.2 pins a July Ghostty without search, notifications, progress, render hold and dirty-row iteration. Needs Zig 0.16. The -sys crate is vendored in `third_party/` so Windows MSVC builds cross-compile from macOS. API is unstable upstream: everything goes through `kukka-vt`. Fallback engine: `alacritty_terminal` 0.26. |
| PTY | own `kukka-pty` on `rustix` 1.1 / `windows` 0.62 | Do not use portable-pty's ConPTY flags: bit 0x8 now means GLYPH_WIDTH_GRAPHEMES. |
| GPU | `wgpu` 30 behind a narrow backend trait | On macOS the renderer acquires and presents `CAMetalLayer` drawables itself (fetched ahead on a helper thread) while wgpu renders into them; a full native Metal backend was evaluated 2026-10-19 and is not needed ([rendering.md](rendering.md#latency-and-live-resize-measured)). |
| Shaping | `harfrust` 0.14 | Same shaper on all platforms = identical ligatures. rustybuzz is archived. |
| Font parsing, COLRv1 | `skrifa` 0.48 / `read-fonts` | |
| Rasterization | CoreText (macOS), DirectWrite + Direct2D colour glyphs (Windows), `swash` 0.2 (Linux) | Behind `Rasterizer` trait. COLR v0/v1 on Linux via skrifa `ColorPainter` + `tiny-skia` 0.12 (swash has no COLRv1). Sprites (box drawing etc.) drawn with `tiny-skia`. Details: [rendering.md](rendering.md). |
| Font discovery | `fontique` 0.12 + per-platform per-codepoint fallback | CTFontCreateForString, IDWriteFontFallback::MapCharacters, FcFontSort. |
| Unicode | `unicode-segmentation`, `unicode-width`, mode 2027 | |
| Swift bridge | hand-designed C ABI + `cbindgen` 0.29 -> XCFramework -> SwiftPM binaryTarget | Same as Ghostty. Not UniFFI (partial Swift 6 support, ADR 0010). |
| Windows UI | `windows` 0.62 (Win32, DWM, DirectComposition, DirectWrite) | Verifiable from macOS via `cargo xwin`. WinUI 3 is not buildable from Rust/macOS (ADR 0013). |
| Linux UI | `gtk4` 0.11 + `libadwaita` 0.9 | Built and tested in Docker `fedora:44` (GTK 4.22, libadwaita 1.9). |

## Threading model

Per terminal session:

- **Reader thread** (blocking `read()` on the PTY): parses bytes into the VT state under a
  short `parking_lot::Mutex`. The lock is never held across `read()`.
- **Parser thread**: starts with the first output flood (a read of 1 KiB or more). The reader
  then only reads and hands the bytes over, and the parser parses them in slices, so frames
  and input get the lock in between. It ends after 10 s without a flood.
- **Writer thread**: drains an mpsc channel to the PTY so the UI never blocks on a full PTY
  buffer. On Unix, input is first written at once with a non-blocking `try_write` when
  nothing is queued; only what does not fit goes to the writer thread.
- After parsing, the reader sets a coalesced dirty flag and fires the frontend's `wakeup`
  callback (at most once until the frontend acknowledges).
- **Rendering** happens on the frontend's vsync (CVDisplayLink / CADisplayLink, DComp,
  GdkFrameClock): lock, take a cheap snapshot of dirty rows, unlock, render outside the lock.
- Synchronized output (DECSET 2026) and frame throttling live in the core.

## Surface hosting

| Platform | Surface handed to wgpu |
|---|---|
| macOS | layer-backed NSView whose `makeBackingLayer` returns a `CAMetalLayer`; the renderer presents its drawables itself (wgpu renders into them); frontend sets `contentsScale`. |
| Windows | HWND + DirectComposition visual (`CompositionVisual`), enables transparency + Mica; `desired_maximum_frame_latency = 1`. |
| Linux | wgpu Vulkan renders to an exportable VkImage (`SurfaceTarget::Dmabuf`, our own ash code), handed to `GdkDmabufTextureBuilder` inside `GtkGraphicsOffload`. Fallback: `Offscreen` + `GdkMemoryTexture`. Not GtkGLArea (ADR 0017). |

## Verification

- Core: `cargo test` with a headless harness (spawn a real shell, feed bytes, assert screen).
- Renderer: offscreen wgpu golden-image tests.
- macOS: `swift build` / `xcodebuild` plus screenshot smoke test.
- Windows: `cargo check` and `cargo xwin build --target x86_64-pc-windows-msvc` from macOS; runtime tests in CI.
- Linux: Docker `fedora:44` build; headless `weston --backend=headless` screenshot test.

See [building.md](building.md) for commands and [features.md](features.md) for scope.
