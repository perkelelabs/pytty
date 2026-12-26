# Performance

Speed is the main reason people leave iTerm2, so it is measured, not assumed. Run
`apps/macos/scripts/bench.sh` (macOS; `--no-build` reuses the last bench build). It drives
the release-optimized `bench` build of PyTTY.app through `DebugAutomation` in no-focus smoke
mode (it never takes the keyboard) and writes everything to `target/macos/bench/<time>/`.
GUI runs happen in the Tart VM: `just macos bench` or `apps/macos/scripts/vm.sh bench`
(results in `target/macos/vm/<time>-bench/`). VM numbers are relative only
(paravirtualized GPU, no presented times): compare builds in the VM, measure absolute
numbers on real hardware only with the user's OK ([macOS](macos.md#gui-runs-in-the-vm)).
On Linux, `just linux bench` (`scripts/linux.sh bench`) runs the same phases in Docker
([Linux](#linux)).

## What it measures

| Phase | How |
|---|---|
| Throughput | `/usr/bin/time -p cat` of a 100 MB file of shell-like lines with 256-colour and truecolour SGR (generated once, deterministic), then `seq 1 5000000`, typed into the shell. `cat` returns when the PTY has taken all output, i.e. the terminal has parsed all but the last PTY buffer. |
| PTY floor | The same two commands under `script -q /dev/null ... > /dev/null`: a PTY with no terminal emulator. It is the reference for the times of the terminal, not a strict lower bound (see [vtebench](#vtebench)). |
| Render cost | `RenderStats` (automation builds only) times every display-link tick on the render thread: thread CPU time and wall time of `pytty_surface_draw` (fill frame + render + present). |
| Thread load | `sample` of the whole process for 3 s during `seq`: share of main-thread and PTY-reader samples not waiting, and samples the render thread spent blocked in `-[CAMetalLayer nextDrawable]`. |
| Memory | Physical footprint (Activity Monitor's "Memory") and resident size after `seq 1 1000000` in 1 pane, then in each of 4 panes; right after the output and 6 s later. |
| Idle CPU | 4 idle panes with `cursor_blink = true` and core focus on (blinking), CPU time over 10 s from `ps`. |
| 4 busy panes | `seq 1 3000000` in 4 panes at once: per-pane tick counts and **frame interval** (time between a pane's consecutive presents while it keeps rendering: its frame rate as the user sees it). |
| vtebench | Phase V: the 12 default workloads of [vtebench](#vtebench) in one pane of 100 by 37 cells, and on the PTY floor. `just macos bench-vtebench` runs only this phase. |

`BENCH_PHASES=AD` runs a subset. `PYTTY_SHARED_RENDER_THREAD=1` (automation builds) puts all
panes on one render thread instead of one each, for A/B runs.

## Results

2026-10-19, Apple M5 Pro, macOS 26.4.1, 120 Hz display, default config (64 MB scrollback
per pane), bench build at the end of macOS phase 2. Three runs on a machine that was also
running other builds, so throughput varies; ranges are shown.

| | PyTTY | PTY floor |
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

iTerm2 turns off its fast output path when triggers are configured. pytty's reader only
copies output into a buffer for the trigger worker, which strips escape sequences and
matches every line on its own thread, without the terminal lock; highlights are placed in
batches (core-api.md, Triggers). `cargo run --release -p pytty-core --example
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
and a few engine lookups near the cursor: `cargo run --release -p pytty-vt --example
feed_throughput` feeds 100 MB of coloured lines through `Vt::feed` in 64 KiB chunks (239 MB/s
on an Apple M5 Pro, 2026-10-20) and times that bookkeeping alone: 30 ns per chunk, 0.01 % of
its parse time. Positions are counted from the active area: counting from the top of the
history made it 140 ns.

## One render thread per pane

All panes used to share one render thread, so panes with heavy output could wait for each
other's drawables. Each pane now has its own render thread (pytty-render serializes the
shared device internally). Interleaved A/B runs of the 4-busy-panes phase
(`PYTTY_SHARED_RENDER_THREAD=1` vs default) on 2026-10-19 18:10:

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

`just linux bench` (`scripts/linux.sh bench`) builds the release app in the Docker image
(Fedora 44) and runs `docker/bench.sh`: the same phases as on macOS through the Linux step
scripts (`apps/linux/src/ui/debug.rs`), and phase V ([vtebench](#vtebench)), each phase in a
fresh launch, results in `build/linux/bench/<time>/results.txt`. Differences from the macOS
script:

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

Until 2026-12-04 all launches of one run used the same state directory, so each phase
reopened the panes that the phase before it had at quit (session restore, on by default):
phase C ran with 7 panes (the 4 of phase B and its 3 splits) and phase D with 10 (the 7 of
phase C and its 3 splits), not with the 4 panes that the table says. Each launch now has a
new state directory. It is not known if the results above have this fault.

### tyttyy and pytty-ptyd

`BENCH_KEEPER=ptyd just linux bench` measures without tyttyy, the default is with it.
2026-12-26, Intel Core Ultra 5 325 (8 CPUs, x86_64), Fedora 44 container, headless weston,
tyttyy 97c69f3, phase A, three runs of each in turn:

| | tyttyy | ptyd | PTY floor |
|---|---|---|---|
| `cat` 100 MB ANSI | 1.46 to 1.66 s | 1.00 to 1.02 s | 0.60 to 0.62 s |
| `seq 1 5000000` | 1.47 to 1.49 s | 1.52 to 1.58 s | 1.58 to 1.71 s |

tyttyy is about 1.5x slower for a large `cat`: its holder reads the output and sends it through
`tyttyy serve` to the app, and ptyd gives the app the PTY itself. `seq`, where the PTY is the
limit, shows no difference.

## vtebench

[vtebench](https://github.com/alacritty/vtebench) measures how fast a terminal reads from
the PTY. It writes each workload to its output, the pane, and records how long the write
blocks. It does not measure the frame rate or the latency (its README says so). Other
terminals can run the same workloads, so its numbers compare terminals on one machine.

`just linux bench-vtebench` runs it as phase V of `docker/bench.sh`, and `just linux bench`
runs it after the other phases. The table is in `build/linux/bench/<time>/results.txt`, the
samples are in `vtebench.dat` and `vtebench-floor.dat` of the same directory.

- `scripts/vtebench.sh build` gets vtebench at the commit that the script pins, with git, and
  builds it with cargo into the target volume (`/target/bench/vtebench`), before the first
  phase. The first run needs the network: without it the build fails, and the bench stops
  after the `cat` and `seq` floor and before phase A, with no `results.txt`. The source
  does not go into the repository.
- The 12 default workloads run with the default options of vtebench: one warmup, samples of
  at least 1 MiB, one pass of 10 s for each workload. The phase takes about 2 minutes, and
  the floor takes the same again. The table that Tecolot publishes is the median of three
  passes of 3 s for each workload: another method, so compare the two tables with care.
- One pane of 100 by 37 cells (`[window] columns` and `rows`), the size of the vtebench
  table that Tecolot publishes. `results.txt` shows the size that the shell got
  (`stty size`). The workloads read the size with `tput ... < $tty`, but
  `scrolling_top_region` sets its scroll region with a plain `tput lines`. vtebench runs it
  with no terminal, so `tput` gives 24, and the region is rows 2 to 24 of the 37, in pytty
  and on the floor alike.
- For each workload the table gives the mean time to write one sample in ms (lower is
  better), the 90th percentile, the standard deviation and the number of samples, then the
  sum of the means. vtebench records whole milliseconds.
- The PTY floor is the same run under `script(1)`: a PTY with no terminal emulator, with the
  `TERM` of a pytty pane (the workloads ask `tput` for the size of the terminal). It is not
  a lower bound: `script(1)` reads the PTY and copies the output itself, and pytty was
  faster than it in one run (run 1 on the AMD Ryzen machine below, in the five `y\n`
  workloads).

On macOS, `just macos bench-vtebench` runs it as phase V of `apps/macos/scripts/bench.sh` in
the Tart VM, and `just macos bench` runs it after the other phases (`--no-build` reuses the
last bench build of the app). `vm.sh` builds vtebench on the host into
`target/macos/vtebench` and copies it to the guest ([macOS](macos.md#gui-runs-in-the-vm)).
If that build fails, the bench stops before the first phase, with no `results.txt`. The
table is in the `results.txt` of the run (`target/macos/vm/<time>-bench/bench/<time>/`).
The rest is as on Linux, with two differences:

- vtebench runs each workload with stdout a pipe. The `tput` of macOS (ncurses 6.0) then
  answers 80 by 24, also with stdin on the tty. So the bench runs vtebench and the floor
  with `COLUMNS=100 LINES=37` in the environment, and `tput` answers 100 by 37.
  `results.txt` records what `tput` answers the workloads without and with these. With
  them, the plain `tput lines` of `scrolling_top_region` gives 37 too: its region is rows 2
  to 37, not 2 to 24 as on Linux.
- macOS `ps -o tty=` prints the tty name with a trailing space, and `/bin/sh` does not split
  a redirect word, so the `tput ... < /dev/$(ps -o tty= -p $$)` of the workloads fails.
  `scripts/vtebench.sh build` on macOS trims the space (`| tr -d " "`). Without that,
  `cursor_motion` and `light_cells` print nothing and vtebench leaves them out.

### Results

There is one subsection for each machine. **The numbers are relative only**: compare them
with other numbers of the same machine. The table of Tecolot (macOS on a Mac Studio M3
Ultra) does not compare with them: other hardware, and for Linux another operating system
and PTY. Compare terminals on the same machine at the same time.

#### Linux on AMD Ryzen AI Max+ PRO 395

2026-12-04, AMD Ryzen AI Max+ PRO 395 (16 cores, 32 CPUs), 125 GiB memory, a laptop,
Linux 6.17.0-1033-oem, rootless podman 4.9.3, Fedora 44 container, headless weston,
release build of `203a1aa`. Five runs of `just linux bench-vtebench`: runs 1 and 2 one
directly after the other, runs 3 to 5 each after a pause of 3 minutes. Each run measured
pytty first and then the floor. AC power and the ACPI platform profile `performance` are
recorded for runs 3 to 5 only. Runs 1 and 2 have no such record, and in the pytty part of
run 1 the battery supplied the power for 44 s (20:12:41 to 20:13:25, 57.7 W, in the
battery history of upower). No other container ran: `docker ps` showed none before and
after each run, and in runs 3 to 5 a sample each 5 s found no other container cgroup. The
CPU time outside the bench container was at most 1.5 of the 32 CPUs (from `/proc/stat`
and the cgroup of the container, each 15 s in runs 1 and 2, each 5 s in runs 3 to 5).
The intervals in which a container started or stopped are not counted, because the CPU
time of the container is not known for them. This time includes the other processes and
the kernel threads, also the kernel work for the PTY of the bench.

Sum of the means, in ms:

| Run | Start | pytty | PTY floor |
|---|---|---|---|
| 1 | 20:11 | 868.96 | 905.82 |
| 2 | 20:16 | 1292.65 | 904.50 |
| 3 | 22:36 | 1166.95 | 897.77 |
| 4 | 22:43 | 1275.53 | 894.56 |
| 5 | 22:50 | 1263.47 | 892.24 |

Mean time to write one sample, in ms: the median of the five runs, and the range from the
lowest to the highest run:

| Workload | pytty, median | pytty, range | PTY floor, median | PTY floor, range |
|---|---|---|---|---|
| `cursor_motion` | 9.93 | 5.78 to 10.88 | 1.17 | 1.14 to 1.29 |
| `dense_cells` | 18.83 | 11.47 to 22.40 | 3.02 | 2.95 to 3.05 |
| `light_cells` | 2.10 | 1.12 to 2.15 | 0.98 | 0.97 to 0.98 |
| `medium_cells` | 8.89 | 5.26 to 9.36 | 2.01 | 2.00 to 2.02 |
| `scrolling` | 211.75 | 162.75 to 255.52 | 175.44 | 171.22 to 179.04 |
| `scrolling_bottom_region` | 223.80 | 165.92 to 280.58 | 176.28 | 174.59 to 181.11 |
| `scrolling_bottom_small_region` | 229.55 | 169.10 to 245.73 | 176.67 | 174.86 to 180.66 |
| `scrolling_fullscreen` | 20.28 | 11.71 to 21.51 | 4.85 | 4.83 to 4.94 |
| `scrolling_top_region` | 229.64 | 162.06 to 263.03 | 177.07 | 176.02 to 179.16 |
| `scrolling_top_small_region` | 255.50 | 165.11 to 258.62 | 175.58 | 172.24 to 180.96 |
| `sync_medium_cells` | 4.77 | 4.65 to 4.96 | 2.01 | 2.00 to 2.01 |
| `unicode` | 1.16 | 1.10 to 1.27 | 1.00 | 1.00 to 1.01 |

- **The floor repeats, pytty does not.** The five floor sums are 892.24 to 905.82 ms.
  The pytty sum is 868.96 ms in run 1 and 1166.95 to 1292.65 ms in runs 2 to 5. In runs 2
  to 5 the workloads took 1.2 to 2.0 times as long as in run 1, but not
  `sync_medium_cells` and `unicode` (1.0 to 1.15 times) and not `scrolling_fullscreen` in
  run 4 (0.8 times). The cause is not known. One difference of run 1 is in the records:
  for 44 s of its pytty part the battery supplied the power. This is a record, not a
  cause: the workloads of run 1 before and after these 44 s were also fast (from the
  time of each workload, an estimate).
- **Clock and temperature (runs 3 to 5).** These runs also recorded the CPU clock, the
  temperature and the power each 5 s. The sampler did not record which workload ran: the
  samples were put to the workloads by time (about two samples of 5 s for each workload,
  an estimate). The clock is the highest `scaling_cur_freq` of the 32 CPUs, not the
  clock of the CPU that ran pytty. The slow workloads did not come with a lower clock or
  a higher temperature: in them the highest clock was 4.6 to 5.0 GHz and Tctl 63 to
  76 °C, in `sync_medium_cells` and `unicode` 4.5 to 4.8 GHz and 81 to 99 °C. These two
  are the last workloads of the pytty part, so their higher temperature can be the heat
  of the workloads before them. This compares records only and does not show a cause,
  and run 1 has no such record. Compare pytty numbers over several runs, not from one
  run.
- **The five workloads that write only `y\n`** (`scrolling` and the four `*_region` ones:
  524,288 line feeds in each sample) take 171 to 181 ms on the floor in all five runs.
  pytty took 162 to 169 ms in run 1, less than the floor, and 201 to 281 ms in runs 2 to
  5. So the floor is not a lower bound for these workloads. They are most of the sum, so
  compare the other workloads one by one, not the sum.
- **On the other seven workloads pytty takes more time than the floor in all five runs.**
  `cursor_motion` has the highest ratio in each run (4.5 to 8.8 times: a cursor move
  before each character), and `dense_cells` the second highest (3.9 to 7.3 times: two
  colours, bold, italic and underline in each cell). `unicode` is the nearest to the
  floor (1.1 to 1.3 times), and `sync_medium_cells` takes 2.3 to 2.5 times the floor in
  each run.

#### Linux in a colima VM on Apple M5 Pro

2026-12-04, MacBook Pro (Mac17,8), Apple M5 Pro (18 cores: 6 Super, 12 Performance), 48 GB
memory, macOS 27.2.1. The bench ran in a colima 0.10.3 VM (vz, 14 CPUs, 16 GiB, aarch64,
Ubuntu 24.04, Linux 6.8.0), with the same Fedora 44 container, headless weston and app
code (`203a1aa`) as on the machine above. One run of `just linux bench-vtebench`, phase V
from 20:19 to 20:23 EET. No other build, test, VM run or bench ran on the Mac (a check each
30 s): Docker Desktop was shut down, and the Tart VM was booted but idle (0.0 % CPU). The
load average of the Mac was 4.2 to 7.7 on its 18 cores while phase V ran. Mean time to
write one sample, in ms:

| Workload | pytty | PTY floor |
|---|---|---|
| `cursor_motion` | 7.55 | 5.90 |
| `dense_cells` | 12.56 | 9.12 |
| `light_cells` | 4.75 | 3.71 |
| `medium_cells` | 4.72 | 3.65 |
| `scrolling` | 87.14 | 77.91 |
| `scrolling_bottom_region` | 92.64 | 77.77 |
| `scrolling_bottom_small_region` | 92.02 | 77.88 |
| `scrolling_fullscreen` | 9.27 | 6.15 |
| `scrolling_top_region` | 92.29 | 77.51 |
| `scrolling_top_small_region` | 92.51 | 77.84 |
| `sync_medium_cells` | 4.09 | 3.94 |
| `unicode` | 3.88 | 3.92 |
| Sum | 503.42 | 425.30 |

- It is one run, so it does not show how much the numbers change from run to run. On the
  machine above, the pytty numbers changed much between runs.
- **pytty takes more time than the floor in 11 of the 12 workloads.** `unicode` is the
  same as the floor (3.88 against 3.92 ms).
- **The five workloads that write only `y\n`** take 77.5 to 77.9 ms on the floor and 87.1
  to 92.6 ms in pytty (1.12 to 1.19 times the floor). So in this run pytty is slower than
  the floor on them. In run 1 on the machine above, pytty was faster than the floor.
- **On the other seven workloads pytty takes 0.99 to 1.51 times the floor**: the most on
  `scrolling_fullscreen` (1.51 times) and `dense_cells` (1.38 times). `sync_medium_cells`
  (1.04 times) and `unicode` (0.99 times) are near the floor.
- The VM, the CPU architecture (aarch64) and the kernel are not the same as on the
  machine above, so do not compare the times of the two machines.

#### macOS on Apple M5 Pro

2026-12-04, MacBook Pro (Mac17,8), Apple M5 Pro (18 cores: 6 Super, 12 Performance), 48 GB
memory, macOS 27.2.1, the bench build of the app code `203a1aa`. One run of phase V on the
host, from 22:24 to 22:28 EET:
`PYTTY_ALLOW_HOST_GUI=1 BENCH_PHASES=V apps/macos/scripts/bench.sh --no-build`. No other
build, test, VM run or bench ran on the Mac (a check each 30 s): Docker Desktop was shut
down, and colima and the Tart VM were stopped. The load average of the Mac was 1.8 to 3.8
on its 18 cores. Mean time to write one sample, in ms:

| Workload | pytty | PTY floor |
|---|---|---|
| `cursor_motion` | 10.38 | 7.06 |
| `dense_cells` | 16.11 | 12.74 |
| `light_cells` | 6.44 | 6.71 |
| `medium_cells` | 6.33 | 5.00 |
| `scrolling` | 18.29 | 9.02 |
| `scrolling_bottom_region` | 12.09 | 9.02 |
| `scrolling_bottom_small_region` | 11.56 | 9.02 |
| `scrolling_fullscreen` | 6.01 | 6.26 |
| `scrolling_top_region` | 11.82 | 9.04 |
| `scrolling_top_small_region` | 11.40 | 9.02 |
| `sync_medium_cells` | 6.42 | 5.01 |
| `unicode` | 6.21 | 7.29 |
| Sum | 123.06 | 95.19 |

- It is one run, so it does not show how much the numbers change from run to run.
- **pytty takes 1.29 times the floor in the sum**, and more time than the floor in 9 of
  the 12 workloads.
- **Most of the difference is in the five workloads that write only `y\n`**: 20.0 of the
  27.9 ms. They take 9.0 ms on the floor. pytty takes 11.4 to 12.1 ms on the four
  `*_region` ones (1.26 to 1.34 times the floor) and 18.29 ms on `scrolling` (2.03 times,
  with the highest standard deviation of the run, 3.65 ms).
- **On the other seven workloads pytty takes 0.85 to 1.47 times the floor**: the most on
  `cursor_motion` (1.47 times), and 1.26 to 1.28 times on `dense_cells`, `medium_cells` and
  `sync_medium_cells`. pytty is faster than the floor on `unicode` (0.85 times),
  `light_cells` and `scrolling_fullscreen` (0.96 times).

#### macOS in a Tart VM on Apple M5 Pro

2026-12-04, the Tart VM `pytty-vm` (6 CPUs, 12 GiB, [macOS](macos.md#gui-runs-in-the-vm)) on
the Mac above, with the same bench build. One run of
`just macos bench-vtebench --no-build` at 22:19 EET, just before the host run. As in that
run, no other job ran, and Docker Desktop and colima were off. VM numbers are relative
only: compare builds in the VM. Mean time to write one sample, in ms:

| Workload | pytty | PTY floor |
|---|---|---|
| `cursor_motion` | 23.90 | 22.76 |
| `dense_cells` | 38.33 | 36.59 |
| `light_cells` | 14.25 | 13.91 |
| `medium_cells` | 15.09 | 14.12 |
| `scrolling` | 22.62 | 21.84 |
| `scrolling_bottom_region` | 23.01 | 21.86 |
| `scrolling_bottom_small_region` | 23.03 | 21.87 |
| `scrolling_fullscreen` | 14.95 | 14.55 |
| `scrolling_top_region` | 23.03 | 21.86 |
| `scrolling_top_small_region` | 23.09 | 21.85 |
| `sync_medium_cells` | 15.91 | 14.95 |
| `unicode` | 15.00 | 14.85 |
| Sum | 252.21 | 241.01 |

- It is one run. Two earlier runs of the branch, while Docker Desktop ran on the Mac, gave
  1.03 and 1.12 times the floor in the sum.
- **pytty takes 1.01 to 1.07 times the floor in all 12 workloads**, and 1.05 times in the
  sum.
- In the VM the floor itself is slow: 241.01 ms, against 95.19 ms on the host of the same
  Mac. And pytty takes 11.2 ms more than the floor in the sum, against 27.9 ms on the
  host. Probably the time to make the bytes decides the result in the VM more than the
  terminal does, so the VM shows little of the difference between pytty and the floor.
  Compare pytty with the floor on the host.

### Ghostty in the Docker image

Not tried: the comparison with Ghostty is done by hand on real hardware. What the
documentation and the packages say (2026-12-04):

- The Fedora 44 repositories have no `ghostty` package (`dnf repoquery` in the image).
  Ghostty documents the COPR repository `scottames/ghostty`, Terra, a Snap and an AppImage.
- Ghostty 1.2 needs OpenGL 4.3, GTK 4.14 and libadwaita 1.5 (its release notes). The image
  has GTK 4.22, libadwaita 1.9 and Mesa 26.2, and the llvmpipe driver of Mesa supports
  OpenGL 4.3 to 4.6 (Mesa `docs/features.txt`). So Ghostty can probably run in the image,
  from a repository outside Fedora, with software rendering.
- In the container both terminals draw with the CPU, so a comparison there also measures
  their software renderers. Its numbers are relative only, as the numbers above.

