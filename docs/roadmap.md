# Roadmap

Each milestone ends with every platform building and the verification in
[architecture.md](architecture.md#verification) passing.

## M0: foundation
- Cargo workspace, `pytty-frame` contract between core and renderer
- `pytty-pty` (Unix + ConPTY), `pytty-vt` over libghostty-vt, `pytty-core` session with
  reader/writer threads, headless test harness
- `pytty-text` + `pytty-render` with offscreen golden tests
- `pytty-ffi` C ABI + XCFramework build script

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
- Programs outlive the app (`restore.processes`, `tyttyy` or the pty daemon `pytty-ptyd`): done on
  macOS and Linux, the Flatpak included. Known gaps: Windows (ConPTY; programs end with
  the app, also at Relaunch to Update), and on macOS a privacy prompt (TCC) of a program in the daemon was not observed
  (the responsible process is PyTTY, see docs/macos.md)
