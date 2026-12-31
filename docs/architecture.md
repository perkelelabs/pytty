# Architecture

pytty is a terminal emulator with iTerm2's essential features on macOS, Windows and Linux.
One shared Rust core does everything that is not platform UI; each OS gets a fully native
frontend. Decisions below were researched on 2026-10-19 (versions pinned at that date).

## Principles

- **The core is the product.** Terminal emulation, PTYs, rendering, text, config, keybindings,
  actions, layout model (windows/spaces/tabs/splits), search, shell integration, triggers: all core.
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
  pytty-pty      PTY: Unix (rustix posix_openpt + posix_spawn), Windows ConPTY (sideloaded conpty.dll, kernel32 fallback);
                 terminals owned by another process (the pty daemon, the Flatpak host agent)
  pytty-vt       Thin safe wrapper over libghostty-vt behind our own `Vt` API (swappable engine)
  pytty-core     Workspace (windows, tabs, splits, actions), sessions and IO threads, frame
                 building, keybindings, config with hot reload, themes, search, shell
                 integration (OSC 133/7/1337), inline images, tmux control mode, profiles,
                 triggers, broadcast input, copy mode, timestamps. API: core-api.md
  pytty-text     Fonts: discovery/fallback, shaping (harfrust), rasterizer trait
                 (CoreText / DirectWrite / swash), procedural sprites (box drawing etc.)
  pytty-render   wgpu renderer: cell grid -> instanced quads + glyph atlas; surface abstraction
  pytty-frame    The core <-> renderer contract: plain-data `Frame`, no locks, no GPU types;
                 `wire` has frames as bytes, for the browser
  pytty-ipc      Scripting socket (Unix socket / named pipe), versioned JSON lines: server and client
  pytty-cli      The `pytty` command line over pytty-ipc; the Windows and Linux binaries embed it
  pytty-web      The web page (web.md): HTTP and WebSocket on std threads, a view for each browser.
                 A frontend calls `Web::poll` in the place of `Workspace::poll_events`
  pytty-read     The conversation of a coding agent from its log and its screen, as messages for a
                 view (read.md); no UI and no web server
  pytty-version  The version that pytty shows to people (docs/building.md#version)
  pytty-ffi      C ABI over pytty-core + pytty-render for Swift (cbindgen -> include/pytty.h)
  pytty-ptyd     The pty daemon (macOS, Linux): owns the terminals and their programs so they
                 outlive the app (`[restore] processes`); see "The pty daemon" below
  pytty-host-agent  Flatpak only: runs terminals on the host (static musl, ADR 0018; see docs/linux.md)
third_party/
  libghostty-vt-sys  Vendored fork of the libghostty-rs -sys crate: Ghostty pin, MSVC cross-build patch
apps/
  macos          Swift 6 + AppKit, links PyTTYCore.xcframework built from pytty-ffi
  ios            Swift 6 + SwiftUI and UIKit, the same xcframework, and a Linux in QEMU (ios.md)
  windows        Rust + windows-rs: Win32, DWM Mica, custom tab strip, DirectComposition surface
  linux          Rust + gtk4-rs + libadwaita: AdwTabView, dmabuf texture + GtkGraphicsOffload
  headless       `pytty-headless`: the core and its web page without a window, for a server
  web            The page of pytty-web: `client` is the renderer as WebAssembly, `page` is
                 everything around the panes, `bindgen` a build tool
  windows-installer  `pytty-setup`: the Windows installer and uninstaller, one exe, per user
docs/            this documentation
```

Rust frontends (Windows, Linux) use the Rust API of `pytty-core` directly. Only Swift goes
through the C ABI.

## Stack (versions as of 2026-10-19)

| Concern | Choice | Notes |
|---|---|---|
| VT engine | `libghostty-vt` from libghostty-rs git `d2036ba` (Ghostty `3425025e`, 2026-10-04; MIT) | crates.io 0.2.2 pins a July Ghostty without search, notifications, progress, render hold and dirty-row iteration. Needs Zig 0.16. The -sys crate is vendored in `third_party/` so Windows MSVC builds cross-compile from macOS. API is unstable upstream: everything goes through `pytty-vt`. Fallback engine: `alacritty_terminal` 0.26. |
| PTY | own `pytty-pty` on `rustix` 1.1 / `windows` 0.62 | Do not use portable-pty's ConPTY flags: bit 0x8 now means GLYPH_WIDTH_GRAPHEMES. |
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
  nothing is queued; only what does not fit goes to the writer thread. Each write says whether
  the user or the terminal made it (`InputSource`), for `tyttyy` sessions with several clients.
- After parsing, the reader sets a coalesced dirty flag and fires the frontend's `wakeup`
  callback (at most once until the frontend acknowledges).
- **Rendering** happens on the frontend's vsync (CVDisplayLink / CADisplayLink, DComp,
  GdkFrameClock): lock, take a cheap snapshot of dirty rows, unlock, render outside the lock.
- Synchronized output (DECSET 2026) and frame throttling live in the core.

## The pty daemon

With `[restore] processes` (default on, macOS and Linux) the programs in the panes outlive
the app: a quit, a crash or an update of the app does not end them, and the next launch
shows them again. No tmux in between. The model is iTerm2's session restoration.

`tyttyy` keeps them when the app finds one (`Workspace::find_tyttyy`): the rpm, the deb, the
Flatpak and `pytty-headless` bring it in `libexec`. Each session is then a process of its own
(a holder), and an update of the package or Flatpak changes no running holder: new ones run
the new file.
The rest of this section is about `pytty-ptyd`, for an app that finds no `tyttyy`. Programs
that run in `pytty-ptyd` when an app with `tyttyy` starts move to `tyttyy` and run on
(`Workspace::migrate_sessions` does it for a running app). `tyttyy` gets the title, the
directory and the modes of each terminal, and the program is asked to repaint. The scrollback
from before the move is gone at the launch after it.

- **Who owns what.** `pytty-ptyd` opens every PTY and is the parent of the program in it.
  The app is its client: it asks for a terminal over a Unix socket and gets the PTY master
  descriptor back (`SCM_RIGHTS`), then reads, writes and resizes the terminal directly.
  Throughput and latency are those of a terminal the app opened itself; the daemon is not
  in the data path while an app is attached.
- **One protocol, two agents.** `pytty-pty`'s `remote` module holds the protocol, its
  client and the agent's side. The Flatpak host agent (`pytty-host-agent`) serves one client
  over a socket pair and hangs everything up when it leaves; the daemon (`daemon` module,
  `pytty-ptyd` binary) listens on a socket and keeps sessions. Frames are a `u32` length
  and a payload of tag, request number and fields, all little-endian.
- **Detached.** When the app goes away the daemon reads each terminal into a ring of the
  last 4 MiB, so a program never blocks on a terminal nobody reads. The next app attaches:
  it gets the descriptor again and the buffered output, which its reader returns before
  anything newer.
- **Screen state.** On a clean quit the app stops reading each terminal, takes the engine
  snapshot (screen, scrollback, modes) and hands it to the daemon with the detach. The
  daemon keeps it in memory only, never on disk, and returns it on attach; the app restores
  it and then parses the buffered output. The program continues and does not set its
  screen and modes again, so the restored terminal keeps them (`Vt::resume`; a new program
  below old contents gets `Vt::restore`, which sets them back to the defaults). After a
  crash there is no snapshot, and a snapshot from another engine version does not decode:
  the app attaches anyway, gives the terminal the modes of the program (next item), shows
  the buffered output and changes the terminal's size and back, so full-screen programs
  repaint (SIGWINCH).
- **Modes for a crash.** While the app is attached, it tells the daemon the modes of each
  terminal when they change (`Modes`, not answered): the alternate screen, the DEC modes
  of a fixed list (mouse reporting, bracketed paste, focus reports, cursor keys, autowrap
  and others) and the kitty keyboard flags, as escape sequences (`Vt::modes`,
  `Modes::to_sequences`). The core compares them after each piece of output that it parses
  and sends a report only for a change, about two for each shell command. The daemon keeps
  the last report for the life of the session and gives it back on attach. When no
  snapshot decodes, the app gives the report to the new terminal before the buffered
  output (`Vt::apply_modes`): a full-screen program comes back on the alternate screen,
  with no timestamp column, and its mouse and keys work. Its contents come back only when
  it repaints. The daemon does not parse the output itself: that needs a VT parser in the
  daemon and reads every byte two times.
- **What ends a program.** Closing its pane, tab or window (a hang-up, as always; on Linux
  the close button of the last window is a quit, as the app ends with it),
  `quit_and_end_programs`, a quit for the panes that are not saved (the hotkey window,
  `restore.skip`; the quit question names them), or turning `processes` off (sessions left from before are ended
  at the next launch). A client that says goodbye (`EndAll`, sent on every clean quit after
  the detaches) ends the sessions it still holds; one that just disappears leaves them
  running. Sessions that no saved pane names come back as tabs at the next launch, so
  nothing runs on unseen.
- **Where and who.** The socket is `ptyd-v<major>.sock` in the private state directory
  (0700; the socket 0600), and both ends check that the peer is the same user
  (`getpeereid` / `SO_PEERCRED`). A lock file next to it (`flock`) makes it one daemon per
  directory. Its errors go to `ptyd.log` there.
- **Lifetime.** The app starts it on demand with `posix_spawn` in its own session
  (`POSIX_SPAWN_SETSID`, no controlling terminal, `/` as directory, SIGHUP ignored), and it
  tells the app through a pipe when it listens. It exits when its last session ended and
  no client is connected (and after 10 s if no client ever came). A daemon that dies takes
  no program with it while an app is attached (the app holds the terminals too), but the
  exit statuses are lost: panes then close when their program's process is gone.
- **Versions.** A daemon started by an older build keeps serving after the app is
  updated. A connection starts with a hello carrying the protocol version; within a major
  version both sides tolerate unknown messages (an unknown request is answered with a
  failure, an unknown reply dropped) and extra fields (1.1 added `FindProgram`, the
  Flatpak's check of a command on the host; a 1.0 agent fails it, and the check says that
  it did not run. 1.2 added `PathKind`, which tells the Flatpak if a path of the host is a
  file, a folder or missing (ADR 0021); an older agent fails it, and paths are not links.
  1.3 added `Modes` and the modes in the attach reply; an older daemon fails the report,
  which nobody waits for, and its attach reply has no modes, so after a crash the app shows
  a full-screen program on the primary screen, as before. 1.4 added `ListDir`, which lists a
  folder of the host for Insert Path in the Flatpak, on a thread of the agent as `PathKind`
  is; an older agent fails it, and the list says that it needs a newer host agent.
  1.5 was retired (its request tag 15 and reply tag 14 stay reserved; an attach reply from
  a 1.5 daemon ignores trailing bytes after `modes`).
  1.6 added `ProcessCommand` (request tag 16, reply tag 15), which reads a host process's
  `argv`, executable path, and non-ephemeral environment diff against the host baseline so
  session restore preserves commands and environments without Flatpak sandbox contamination;
  an older agent fails it and pytty falls back to explicit launch metadata.
  1.7 added `Upgrade` (request tag 17, reply tag 16), next item; the client keeps the minor
  version of the hello and does not send it to an older daemon).
  1.11 added `ReadFile` (request tag 22, reply tag 21), which reads a small regular file of the
  host for the favicon of a space in the Flatpak, on a thread of the agent as `PathKind` is; an
  older agent fails it, and the space has no icon.
  An incompatible change bumps the
  major version, which is in the socket's name: the old daemon is then simply not found, a
  new one starts next to it, and the old one's programs keep running unseen until they end
  (logged once; they are not restored).
- **Replacement (ADR 0023).** At each launch, before the first attach, the app asks the
  daemon to replace itself with the daemon file of the app's build (`Upgrade`, with the
  path and the arguments). A daemon that runs that file (same device and inode) answers
  `current`. Else, when the app is its only client and no session is attached, it stops
  accepting and reading, writes its sessions (id, tag, pid, master descriptor, the kept
  output, snapshot, modes), the socket, the lock and the programs it still has to reap
  into a memory file, and runs `program --ptyd --resume-check` on it: only `resume-ok`
  and exit status 0 within 2 s let it go on. Then it runs `exec` on `program ... --resume-fd
  N` with the masters, the socket, the lock and the memory file open. The process id,
  the children, the lock and the scope stay; a client that connects meanwhile waits in
  the queue of the socket. On success the connection closes at the `exec` and the app
  connects again; on a failure the daemon goes on as before and answers with the reason.
  Linux only for now: the macOS daemon refuses the request. `pytty doctor` shows the
  daemon's pid, its protocol version and (Linux) its file.
- **Environment.** A program gets the environment of the app that asked for it, sent with
  the request, not the daemon's (which may be days older). Its login shell is that
  environment's `SHELL`.
- **Flatpak.** The daemon runs on the host, not in the sandbox: it is the host agent's
  `--ptyd` mode (the Flatpak has that one static binary for the host), started with
  `flatpak-spawn --host` without `--watch-bus`. With `--detach` the agent starts the daemon
  again as a process of its own (new session, same standard output and error, same
  `argv[0]`) and exits, so `flatpak-spawn` returns and the sandbox ends when the app quits;
  otherwise `flatpak-spawn` would wait as long as the daemon runs and keep the sandbox and
  its deployment. Its socket is in the app's state directory
  under `~/.var/app`, a path that is the same on the host and in the sandbox. The sandboxed
  app is then a client "from elsewhere", as with the host agent: process ids are the host's,
  so the foreground process comes from the daemon, and programs get the host's environment
  with the command's changes.
- **systemd.** On a systemd host the daemon moves itself into a transient scope of its own
  when it starts, and starts every program through its `--scope-exec` launcher, which puts
  the program in a scope of its own (`pytty-spawn-<uuid>.scope` in
  `app-com.perkelelabs.PyTTY.slice`, no `PartOf=`; `pytty-pty`'s `scope` module, shared with the
  host agent). Neither is in the control group of the app's unit or of the Flatpak session
  helper, so stopping those does not touch them. See [linux.md](linux.md) for what that
  means at quit, crash and logout.
- **Not on Windows** (ConPTY): programs end with the app there.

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
