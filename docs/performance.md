# Performance

Speed is the main reason people leave iTerm2, so it is measured, not assumed. Run
`apps/macos/scripts/bench.sh` (macOS; `--no-build` reuses the last bench build). It drives
the release-optimized `bench` build of Kukka.app through `DebugAutomation` in no-focus smoke
mode (it never takes the keyboard) and writes everything to `target/macos/bench/<time>/`.

## What it measures

| Phase | How |
|---|---|
| Throughput | `/usr/bin/time -p cat` of a 100 MB file of shell-like lines with 256-colour and truecolour SGR (generated once, deterministic), then `seq 1 5000000`, typed into the shell. `cat` returns when the PTY has taken all output, i.e. the terminal has parsed all but the last PTY buffer. |
| PTY floor | The same two commands under `script -q /dev/null ... > /dev/null`: a PTY with no terminal emulator. No terminal can beat it. |
| Render cost | `RenderStats` (automation builds only) times every display-link tick on the render thread: thread CPU time and wall time of `kukka_surface_draw` (fill frame + render + present). |
| Thread load | `sample` of the whole process for 3 s during `seq`: share of main-thread and PTY-reader samples not waiting, and samples the render thread spent blocked in `-[CAMetalLayer nextDrawable]`. |
| Memory | Physical footprint (Activity Monitor's "Memory") and resident size after `seq 1 1000000` in 1 pane, then in each of 4 panes; right after the output and 6 s later. |
| Idle CPU | 4 idle panes with `cursor_blink = true` and core focus on (blinking), CPU time over 10 s from `ps`. |
| 4 busy panes | `seq 1 3000000` in 4 panes at once: per-pane tick counts and **frame interval** (time between a pane's consecutive presents while it keeps rendering: its frame rate as the user sees it). |

`BENCH_PHASES=AD` runs a subset. `KUKKA_SHARED_RENDER_THREAD=1` (automation builds) puts all
panes on one render thread instead of one each, for A/B runs.

## Results

2026-10-19, Apple M5 Pro, macOS 26.4.1, 120 Hz display, default config (64 MB scrollback
per pane), bench build at the end of macOS phase 2. Three runs on a machine that was also
running other builds, so throughput varies; ranges are shown.

| | Kukka | PTY floor |
|---|---|---|
| `cat` 100 MB ANSI | 1.35 to 2.9 s | 1.0 to 1.1 s |
| `seq 1 5000000` | 4.2 to 6.2 s | 4.6 to 4.8 s |

- **Throughput is bounded by the PTY.** During `seq` the PTY reader thread waits in `read()`
  65 to 70 % of the time; libghostty-vt parsing (`ghostty_terminal_vt_write`,
  `printSliceFill`, `PageList.grow`) is the rest. `seq` writes one line per syscall to a
  terminal, so it measures the kernel PTY more than the emulator.
- **Render cost per frame: 0.55 to 0.75 ms CPU (p50), p99 under 1.7 ms**, at the display rate
  (about 112 to 120 ticks per second during output). Rendering never runs when nothing
  changed.
- **Main thread stays light**: 15 to 19 % of samples not waiting during `seq`, spent in
  coalesced notification batches (event polling, blink timer bookkeeping). Rendering and GPU
  work happen on the render thread; output wakes the renderer without going through the
  main thread (`NotifyRouter`).
- **Memory**: 24 to 34 MB footprint at start. 1M lines in 1 pane: 106 MB settled (64 MB of
  it is the scrollback, exactly the configured budget). 4 panes with 1M lines each: 277 MB
  settled (4 x 64 MB scrollback). Right after heavy output the footprint is about 150 MB
  higher; that is GPU memory ("owned physical footprint (graphics)" in `footprint`) that the
  system reclaims within about 5 s.
- **Idle CPU with 4 blinking panes: 0.2 to 0.3 %.**

Comparison with iTerm2 and Ghostty is not part of the script: iTerm2 was the user's active
terminal and Ghostty is not installed, and running them would take keyboard focus. Their
numbers can be added by hand with the same commands and the same data file.

## Triggers do not slow output

iTerm2 turns off its fast output path when triggers are configured. kukka's reader only
copies output into a buffer for the trigger worker, which strips escape sequences and
matches every line on its own thread, without the terminal lock; highlights are placed in
batches (core-api.md, Triggers). `cargo run --release -p kukka-core --example
trigger_throughput -- 100 11` times `cat` of the 100 MB benchmark file (734,046 lines, one in
500 matching a trigger) in a headless session with no triggers and with 20 typical ones,
interleaved, and checks the worker matched every line:

| 2026-10-20, Apple M5 Pro, median of 11 | time | lines matched | highlights placed |
|---|---|---|---|
| no triggers | 0.85 s | | |
| 20 triggers | 0.86 s (+1.4 %) | 100 % | 4,404 of 4,404 |

Waking the worker for every PTY read cost 25 %: it now polls every 4 ms while output flows.
An earlier design that read lines from the terminal under its lock kept the time but saw
only 1 % of the lines of a flood.

## One render thread per pane

All panes used to share one render thread, so panes with heavy output could wait for each
other's drawables. Each pane now has its own render thread (kukka-render serializes the
shared device internally). Interleaved A/B runs of the 4-busy-panes phase
(`KUKKA_SHARED_RENDER_THREAD=1` vs default) on 2026-10-19 18:10:

| | shared thread | one per pane |
|---|---|---|
| frame interval p50 | 8.35 ms | 8.35 to 8.5 ms |
| frame interval p99 | 24 to 27 ms | 19.5 to 50 ms |
| frame interval max | 46 to 51 ms | 38 to 77 ms |

Both keep every pane at the display rate (120 Hz) at the median. The tails are
inconclusive: the machine had a load average of 50 to 60 (another app at 765 % CPU plus
parallel Rust builds), and `seq` itself took 2 to 3 times its quiet-machine time. Re-run on
a quiet machine before drawing conclusions from p99/max.

## Known costs (reported to render)

- **The render thread mostly waits for a drawable.** About half to two thirds of its samples
  are in `-[CAMetalLayer nextDrawable]` (2 drawables, FIFO): each tick waits for the
  compositor to release the previous frame. With one pane that is just vsync pacing. All
  panes share one render thread, so several panes with heavy output wait for each other's
  drawables (wall time p99 22 to 26 ms, max 30 to 97 ms). Per-pane render threads would fix
  it, but the renderers share one wgpu device and configuring a surface while another thread
  submits fails in wgpu, so this needs a render-side answer (non-blocking acquire, or safe
  per-surface threading).
- **Transient GPU memory during sustained output** (+150 MB for about 5 s), consistent with
  per-frame staging allocations; a reused staging buffer would avoid it.

## Changes made because of these numbers

- Output notifications wake the pane's renderer directly from the core's thread; the main
  thread gets one coalesced batch per run-loop turn instead of one hop per PTY read (main
  thread samples during `seq` dropped from about 20 % in notification handling to about
  15 % overall).
- The VoiceOver check (`isVoiceOverEnabled` hashes strings in CoreFoundation) runs at most
  four times a second instead of on every output notification.
- All GPU work for a pane happens inside its render-thread tick, so resizes and font changes
  on the main thread only record the change.
