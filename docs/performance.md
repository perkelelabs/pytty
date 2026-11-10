# Performance

Speed is the main reason people leave iTerm2, so it is measured, not assumed. Run
`apps/macos/scripts/bench.sh` (macOS; `--no-build` reuses the last bench build). It drives
the release-optimized `bench` build of Kukka.app through `DebugAutomation` in no-focus smoke
mode (it never takes the keyboard) and writes everything to `target/macos/bench/<time>/`.
GUI runs happen in the Tart VM: `apps/macos/scripts/vm.sh bench` (results in
`target/macos/vm/<time>-bench/`). VM numbers are relative only (paravirtualized GPU, no
presented times): compare builds in the VM, measure absolute numbers on real hardware only
with the user's OK ([macOS](macos.md#gui-runs-in-the-vm)).
On Linux, `scripts/linux.sh bench` runs the same phases in Docker ([Linux](#linux)).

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

## Line timestamps are kept for free

The times behind Show Timestamps are recorded for every read of output, shown or not. Rows
written in the same second share one tracked position, so the work per read is a clock read
and a few engine lookups near the cursor: `cargo run --release -p kukka-vt --example
feed_throughput` feeds 100 MB of coloured lines through `Vt::feed` in 64 KiB chunks (239 MB/s
on an Apple M5 Pro, 2026-10-20) and times that bookkeeping alone: 30 ns per chunk, 0.01 % of
its parse time. Positions are counted from the active area: counting from the top of the
history made it 140 ns.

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
  compositor to release the previous frame. With one pane that is just vsync pacing. Fixed
  since: drawables are fetched ahead on a helper thread and every pane has its own render
  thread ([rendering.md](rendering.md#macos-surfacetargetmetallayer)).
- **Transient GPU memory during sustained output** (+150 MB for about 5 s), consistent with
  per-frame staging allocations. Fixed since: uploads go through a persistent staging ring,
  which small frames shrink again ([Renderer](#renderer)).

## Changes made because of these numbers

- Output notifications wake the pane's renderer directly from the core's thread; the main
  thread gets one coalesced batch per run-loop turn instead of one hop per PTY read (main
  thread samples during `seq` dropped from about 20 % in notification handling to about
  15 % overall).
- The VoiceOver check (`isVoiceOverEnabled` hashes strings in CoreFoundation) runs at most
  four times a second instead of on every output notification.
- All GPU work for a pane happens inside its render-thread tick, so resizes and font changes
  on the main thread only record the change.

## Renderer

The renderer's own costs, from its examples (commands in [building.md](building.md#renderer)),
on an Apple M5 Pro, macOS 26.4, release builds, 2026-11-07. The machine was shared with other
builds (load average 13 to 60), so the previous version (before) and this one (after) ran
interleaved: ranges over 5 runs on the quietest stretch, or medians of 8 (ranges in
brackets); "at load 40" marks medians taken while other builds saturated the machine.

### Launch and new panes

`startup`: a fresh process per run, panes drawing into windowless `CAMetalLayer`s (the app's
path, no window), warm system shader cache unless noted.

| | Before | After |
|---|---|---|
| First font set (`Fonts::new`) | 20 to 23 ms (650 ms median at load 40): fontique scans every system font (it reads every font file on macOS) | 5.3 to 5.7 ms (27 ms at load 40): CoreText finds the configured family; no scan |
| First `Renderer::new`, fonts already found | 4.9 to 5.3 ms; 345 ms to 1.4 s the first time a new build runs (cold Metal shader cache) | 4.7 to 5.5 ms (the same device and pipeline work) |
| Critical path to the first frame (`warm_up` running while the window is made) | 28 to 31 ms: fonts, `Renderer::new` and the first frame all on it | `Renderer::new` 0.2 ms + first frame 1.4 to 1.7 ms (mostly Core Animation allocating the first drawable); the warm-up itself took 11 to 13 ms on its threads |
| Second pane: `Renderer::new` + first frame | 1.7 to 2.0 + 0.8 to 1.0 ms (pipelines compiled again, its glyphs rasterized again) | 0.1 to 0.2 + 0.3 to 0.5 ms |

On a busy machine (load 40 to 60, medians of 8) the difference grows: the critical path was
fonts 233 ms + `Renderer::new` 101 ms + first frame 57 ms before, and is `Renderer::new`
0.4 ms + first frame 3.2 ms after warm-up (which itself took 39 ms); a second pane went from
44 + 22 ms to 0.3 + 0.9 ms.

What changed: fonts are found by family in the platform's database (fontique's scan only as a
last resort); `warm_up` creates the device, compiles every pipeline and rasterizes and uploads
ASCII on background threads at launch, and the window device stays for the process; pipelines,
layouts and samplers exist once per device and output format instead of once per pane (on
Metal each pipeline stage is its own MSL compile: a pane compiled 10, now the first renderer
compiles 4 and the rest on first use, or the warm-up all of them); one font set and glyph
atlas per font and scale serves every pane, so a new pane rasterizes nothing that another one
already shows.

### Frames

`frame_png --scene busy --bench 300`: 200x60 cells of code at 2x (3232x1892 px, offscreen),
CPU time per `render` (building, uploading, encoding, submitting) and heap allocations per
frame, wgpu's included.

| | Before: mean, p99 | After: mean, p99 |
|---|---|---|
| New content in every row (heavy output) | 355 µs, 666 µs; 421 allocations | 247 µs, 553 µs; 73 allocations |
| Scrolling by a line (every row moves, one is new) | 354 µs, 490 µs; 420 allocations | 94 µs, 142 µs (103 to 254); 72 allocations |
| One changed row (typing) | 42 µs, 87 µs; 73 allocations | 42 µs, 84 µs; 72 allocations |
| Cursor move | 45 µs, 108 µs; 73 allocations | 38 µs, 60 µs; 72 allocations |

The renderer's own CPU side makes no heap allocation in steady-state frames
(`src/alloc_tests.rs`); the remaining 72 per frame are wgpu's and Metal's (encoder, render
pass, submission, buffer mapping). What changed: rows are matched by content, so scrolled
rows move (their quads are relative to the row, in a GPU slot of their own, drawn at the row
the vertex range names) instead of being shaped and uploaded again; consecutive slots and
background rows go up in one copy each instead of two copies per row (each costs microseconds
of Metal blit encoding); a direct-mapped cache of recent glyphs sits in front of the atlas's
hash map; runs are shaped from an iterator instead of a vector per row, and timestamps, the IME
composition, badges and GPU error scopes reuse their memory.

### Memory

`gpu_memory()`: a 200x60-cell pane at 2x holds 25 MB (24.5 MB of it the frame it renders into)
after small frames and 26 to 27 MB right after a burst of full redraws: the upload buffers a
burst makes are sized to its frames (1 MB each), and the first small frame (typing, a cursor
blink, scrolling) lets them go. Before, the ring doubled its buffers up to 4 MB (about 8 MB in
all) and kept them until the pane closed. `Renderer::trim()` lets them go at once (a hidden
or idle pane). The glyph atlas (2.1 MB for code in one font) is shared by every pane with that
font; before, each pane had its own (2 MB to start, more with emoji or CJK). In a window the
two drawables dominate: 8 bytes per pixel, 118 MB at 5K.

### Live resize

`resize_bench`: 2560x1440 to 5120x2880 px (5K) in 120 steps, a full screen of code built anew
for each grid size. CPU per step 0.64 to 0.75 ms (before 0.80 to 0.88 ms), well inside the
8.3 ms of a 120 Hz refresh; on the GPU a 5K frame takes about 0.9 ms (offscreen median; other
GPU users on the machine make the tail long). Without a window Core Animation hands out new
drawables only about 60 times a second, so the wall time per step there (16.5 ms, before and
after) is not the app's. Whether a large window shows strips while resizing at 120 Hz needs a
window on a large display (`window_bench resize`, macOS VM): not measured here; the renderer
part of each step is the CPU time above, and the frontend draws it inside the resize's Core
Animation transaction ([rendering.md](rendering.md#latency-and-live-resize-measured)).

## Linux

`scripts/linux.sh bench` builds the release app in the Docker image (Fedora 44) and runs
`docker/bench.sh`: the same phases as on macOS through the Linux step scripts
(`apps/linux/src/ui/debug.rs`), each phase in a fresh launch, results in
`build/linux/bench/<time>/results.txt`. Differences from the macOS script:

- **Rendering is software**: lavapipe (Vulkan) for the panes and llvmpipe for GTK, on all
  CPU cores of the colima VM. Frame times and memory are CPU-bound and **not representative
  of a GPU**; throughput and the PTY comparison are.
- **Frame time** is the UI-thread time per rendered frame of a pane (`fill_frame`, render,
  wait for the GPU, texture handoff to GTK), recorded by the step engine (`stats` step).
  **Frame interval** is the time between a pane's consecutive frames while it keeps rendering.
- **PTY floor**: `script -qc "<command>" /dev/null > /dev/null` (util-linux).
- **Memory** is RSS and PSS from `/proc`; with software rendering that includes what would be
  GPU memory.
- **Idle CPU** needs keyboard focus for the blinking cursor: headless weston and sway have no
  keyboard, so `COMPOSITOR=x11` (Xvfb) is the session that measures it.
- No profiler phase (`sample` on macOS).

The 100 MB input comes from `scripts/bench-data.py` (the same bytes as the macOS file).

### Results

2026-10-20, colima VM on an Apple M5 Pro (14 CPUs, aarch64), Fedora 44 container, release
build, default config (64 MB scrollback per pane). Headless weston, then Xvfb:

| | weston | X11 | PTY floor |
|---|---|---|---|
| `cat` 100 MB ANSI | 1.03 s | 1.01 s | 0.52 to 0.60 s |
| `seq 1 5000000` | 0.86 s | 0.84 s | 0.67 s |
| frame time during `cat`, p50 / p99 | 2.4 / 2.9 ms | 2.3 / 3.0 ms | |
| frame interval during output, p50 / p99 | 16.6 to 16.8 / 19 ms | 16.7 / 17 to 19 ms | |
| 4 panes, `seq 1 3000000` each at once | 0.47 to 0.48 s each | 0.46 to 0.47 s each | |
| 4 panes: frame time p50 / p99 | 1.1 / 2.6 ms | 0.8 / 1.2 ms | |
| 4 panes: frame interval p50 / p99 | 16.7 / 19.8 ms | 16.7 / 127 ms | |
| idle CPU, 4 panes, blinking cursor | (no focus: no blink) 0.1 % | 0.7 to 1.4 % | |

- **Every pane keeps the display rate during output** (60 Hz frame clock: 16.7 ms median
  interval), one pane or four. The one X11 p99 of 127 ms was a single pause of one pane
  during the 4-pane run.
- **Throughput is about 1.3x the PTY floor for `seq`** and 1.7 to 2x for `cat` of the
  coloured file (the parser's share; the Linux PTY floor is much lower than macOS's, where
  the PTY dominates).
- **Idle**: a blinking cursor costs 17 frames in 10 s at about 1 ms each; the rest of the
  0.7 to 1.4 % is GTK compositing the window in software (llvmpipe).
- **Memory**: 1M lines in one pane add 64 to 66 MB (the 64 MB scrollback budget), four
  panes with 1M lines each add 264 to 280 MB (4 x 64 MB), the same as on macOS, and nothing
  is released or grows after the output stops. The baseline is the software renderer's:
  RSS 500 to 520 MB at start, about 390 MB of it anonymous. The process has three llvmpipe
  contexts with one rasterizer thread per core each (107 threads in all), and glibc gives
  busy threads their own malloc arenas. Anonymous memory at start (debug build):
  `MALLOC_ARENA_MAX=2` 194 MB, `LP_NUM_THREADS=0` (no rasterizer threads) 240 MB, both
  192 MB, both plus `GSK_RENDERER=cairo` 152 MB. A real GPU driver has none of these
  threads, so measure the baseline on hardware before acting on it
  (`scripts/linux.sh` passes both variables through).

The bench found one bug: starting the cursor blink timer panicked (`RefCell` borrowed in a
`match` scrutinee while an arm replaced it), which the renderer's panic containment turned
into a renderer restart on every blink. Fixed in `TerminalWidget::update_blink`.

