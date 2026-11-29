# Roadmap

Each milestone ends with every platform building and the verification in
[architecture.md](architecture.md#verification) passing.

## M0: foundation
- Cargo workspace, `kukka-frame` contract between core and renderer
- `kukka-pty` (Unix + ConPTY), `kukka-vt` over libghostty-vt, `kukka-core` session with
  reader/writer threads, headless test harness
- `kukka-text` + `kukka-render` with offscreen golden tests
- `kukka-ffi` C ABI + XCFramework build script

## M1: one terminal per window, on all three OSes
- Typing, rendering, resize/reflow, scrollback, selection + copy, paste, mouse reporting,
  IME, HiDPI, config file with hot reload

## M2: P0 complete
- Tabs, splits, search, shell integration marks, smart selection/URLs, notifications,
  hotkey window, session restore, bounded scrollback

## M3: P1
- tmux -CC, inline images (OSC 1337, kitty, sixel), triggers, copy mode, broadcast input,
  instant replay, badges, command palette, CLI/IPC scripting

## M4: P2 and polish
- Programs outlive the app (`restore.processes`, the pty daemon `kukka-ptyd`): done on
  macOS and Linux, the Flatpak included. Known gaps: Windows (ConPTY; programs end with
  the app), and on macOS a privacy prompt (TCC) of a program in the daemon was not observed
  (the responsible process is Kukka, see docs/macos.md)
