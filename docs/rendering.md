# Rendering

The grid is drawn by one shared GPU renderer (`crates/kukka-render`) on top of a text stack
(`crates/kukka-text`). The renderer consumes `kukka_frame::Frame` (see
[architecture.md](architecture.md)) and knows nothing about terminal semantics: colours,
selection, inverse and faint are already resolved by the core. Build and test commands:
[building.md](building.md#renderer).

## Public API

```rust
use kukka_render::{FontConfig, Padding, Renderer, SurfaceTarget};

kukka_render::warm_up(&font, scale_factor);                      // at launch, before any window
let metrics = kukka_render::cell_metrics(&font, scale_factor)?;  // size the first window
let mut renderer = Renderer::new(target, (width_px, height_px), scale_factor, font)?;
renderer.set_padding(Padding::uniform(8.0));                     // logical px
let (cols, rows) = renderer.grid_size_for(width_px, height_px); // tell the core
renderer.render(&frame)?;                                        // on vsync, only when dirty
renderer.resize(width_px, height_px, scale_factor)?;             // live resize, DPI change
renderer.set_font(new_font_config)?;                             // config reload, zoom
let (cell_w, cell_h) = renderer.cell_size();                     // device px
```

| Item | Notes |
|---|---|
| `warm_up(&font, scale_factor)` | Starts, on two background threads, what the first renderer in a window would otherwise do on the critical path to the first frame: the window GPU device with every pipeline compiled (Metal compiles one library per shader stage and pipeline: 5 ms with a warm system shader cache, 350 ms to 1.4 s after each new build of the app, when that cache is cold), and the font set for `font` at `scale_factor` with printable ASCII (regular and bold) rasterized and uploaded. Renderers created meanwhile wait for the work in progress instead of repeating it. Call it first thing at launch, again with the configured font once the config is loaded (the GPU part is then a no-op), and drop the returned `WarmUp` (`wait()` waits, for tests and benchmarks). The window device stays for the rest of the process. |
| `cell_metrics(&font, scale_factor)` | The `CellMetrics` a renderer drawing `font` in a window will have, from the shared font set (the warm-up's, waiting for it if need be): for sizing a window before it has a renderer. |
| `Renderer::new(target, size_px, scale_factor, font)` | Sizes are device pixels. Without warm-up the first renderer in a window pays font discovery (about 5 ms) and the device and pipelines (5 ms, or the cold shader cache above); after it, or for any later pane, about 0.2 ms plus surface setup. |
| `resize(w, h, scale)` | Records the size; the surface is reconfigured at the next `render()`, so `resize` never waits for the GPU (call it freely during live resize). A new `scale` switches to the font set at the new pixel size. |
| `set_font(FontConfig)` | Switches to the font set of the new font (shared with the renderers drawing it, discovered if none does) and redraws everything. |
| `set_padding(Padding)`, `grid_size_for(w, h)` | Padding in logical px. The grid starts at the top-left padding; leftover pixels right and below take the padding colour. |
| `cell_size()`, `metrics()` | Integer `CellMetrics`: cell size, baseline, underline and strikethrough position and thickness, box line width. |
| `render(&Frame)` | Rebuilds and uploads only changed rows; rows that moved (scrolling) are drawn from what they were built into. Presents (or, for dmabufs, finishes) the frame. Returns without drawing when the window is occluded; `occluded()` then tells that nothing was presented (not owed: the frontend redraws when the window shows). On macOS it waits for a free drawable (fetched ahead, so rarely; at most a second); when none comes the frame is skipped and `starved()` is true until a frame is presented, so the caller renders it again (the layer shows the older frame meanwhile). Waits over 100 ms and skipped frames are logged. |
| `stats() -> FrameStats` | What the last frame did: rows built, rows moved, glyphs rasterized. |
| `trim()` | Lets go of the memory a burst of output grew, for a pane that went idle or is hidden: the upload buffers and, for dmabufs, the free buffers but one spare. Frames uploading little (typing, cursor blinks, scrolling) let go of upload buffers by themselves. |
| `drop_spare()` | Dmabuf target: lets go of the spare that `trim()` keeps, for a pane idle for long (the Linux app calls it after 30 s). Only the buffers GTK holds and the current frame stay. The next frame creates a buffer again. Other targets: does nothing. |
| `gpu_memory() -> GpuMemory` | Bytes of GPU memory: the pane's own (the frames it renders into, row and overlay buffers, cell backgrounds, upload buffers) and the glyph atlas it shares. Dmabufs count the buffers that exist. |
| `gpu_allocations()` | GPU buffers and textures created so far. Constant in steady state: per-frame uploads go through persistent staging buffers. |
| `read_pixels()` | Offscreen target only: sRGB RGBA8, straight alpha. |
| `dmabuf()`, `release_dmabuf(id)` | Dmabuf target only, see below. |
| `trace_next_present(f)` (macOS) | Calls `f` with the host time (seconds, `CACurrentMediaTime`'s clock) at which the next frame this renderer presents reached the display: Metal's `presentedTime`, 0 for a layer outside any window. For input latency measurements (keypress to photon). |
| `adapter_info() -> AdapterInfo` | The GPU a renderer in a window would use (Metal, Direct3D 12, Vulkan; else the offscreen fallback), without creating a device or surface: name, API, whether it is a software rasterizer, driver. Displays as "Apple M5 Pro (Metal)" or "llvmpipe (LLVM 22.1.8, 128 bits) (Vulkan, software)". For `kukka doctor`. |

Use one `Renderer` per terminal surface (pane). Renderers share what does not depend on the
pane: the GPU device (one for windows, one for offscreen targets), its bind group layouts,
samplers and pipelines (compiled once per output format; the image pipelines and those for
images under cell backgrounds on first use, or by the warm-up), and, per font configuration
and scale, one font set (faces, fallback, shaping cache) with its glyph atlas
(`src/text.rs`). A pane split off another one starts with every glyph it shows rasterized
and on the GPU, and any number of panes hold one atlas texture. Renderers lock the font set
while they build rows and upload new glyphs in a submission of their own before unlocking, so
another pane never draws a glyph that is not in the texture yet; after a device change the
atlas starts over. The font set a window used last stays while no renderer uses it, so a
window opened after the last one closed finds its glyphs.

**GPU errors.** wgpu panics on errors nobody captures, so every `render` and `read_pixels`
collects its GPU errors (validation, out of memory,
internal) in error scopes, and the shared device logs any other error instead of panicking.
A frame that hits one returns `RenderError::Gpu`; a lost device (driver reset, GPU
removed) makes the next frame return `RenderError::DeviceLost`. Either way the renderer
starts over by itself at the next frame: a new backend, on a new device if the old one is
lost, glyphs rasterized and rows built again. Images are gone until sent again, so after
such an error give the renderer a new `Frame` (`Frame::default()`): the core then sends
everything again, images included. Recreating the renderer is not needed. If no device can be
created, every frame fails with `DeviceLost` and the next one tries again.

**Threading contract.** `Renderer` is `Send` but not `Sync`:

- One renderer is used by one thread at a time; move it to a render thread, or wrap it in
  a mutex if two threads must reach it.
- Different renderers may be used from different threads at the same time, for example the
  UI thread resizing and drawing pane A during live resize while a render thread draws pane B.
  Device-level work (surface configure, submit, present, GPU waits) is serialized inside the
  shared device context; `render()` may wait for another pane's submission (microseconds),
  never for another pane's drawable.
- `resize()` does no GPU work; the new size is applied by the next `render()` on whichever
  thread renders. (wgpu's `Surface::configure`, used on Windows, waits for the whole device to
  go idle and panics if another thread submits meanwhile; this is why configuring is deferred
  and serialized.)
- Give each pane its own render thread, as macOS does: `render` may wait for that
  pane's drawable (rarely, as drawables are fetched ahead), and only that pane waits.
  Windows has one render thread for all panes; Linux renders on the UI thread, on the
  frame clock.
- The GPU may lag at most one frame behind a renderer: after it submits a frame, `render`
  waits until the GPU is done with the frame before. Window targets present with a frame
  latency of one already (two drawables on macOS, the swap chain on Windows; on Linux,
  dmabufs wait for their own frame), so for them this wait returns at once. Only offscreen
  rendering, which nothing else paces, waits there. The glyph atlas's uploads have the same
  bound.

Frame cost (`frame_png --scene busy --bench`, 200x60 cells at 2x) and startup: see
[performance.md](performance.md#renderer). Steady-state frames make no heap allocation on the
CPU side (`src/alloc_tests.rs`); what remains per frame (about 72) is wgpu's and Metal's own
(encoder, render pass, submission). The first frame of a new font size also rasterizes its
glyphs (about 50 ms for a full screen).

**Uploads.** Everything a frame writes (changed rows, cell backgrounds, new glyphs, uniforms,
overlay quads) is copied into persistent, mapped staging buffers and from there to its target
in the frame's command buffer. A staging buffer is mapped again and reused when the renderer
waits for the frame that used it (see above), not as soon as the GPU is done: the ring holds
the buffers of two frames, the one in flight and the one being built, however fast the GPU
is, so the buffers that frames create do not depend on GPU timing. New ones hold what their
frame uploads (256 KB at least, 4 MB at most), and a frame uploading less than 128 KB lets
the larger ones go that a burst of full redraws made (about 2 MB at 200x60). Consecutive row
slots go up in one copy, the backgrounds of consecutive rows (and short gaps between them) in
another: every copy costs microseconds of Metal blit encoding.
wgpu's `Queue::write_buffer` and `write_texture` create a staging buffer per call: about 120
per full redraw, which under sustained output kept hundreds of MB to gigabytes of graphics
memory in flight until Metal reclaimed it seconds later. Steady-state frames create no GPU
memory (`tests/allocations.rs`); only one-off uploads (inline images) still go through wgpu's
staging.

`FontConfig` (all fields have defaults): `families` (priority list: the first one available
draws the text, the others supply characters it lacks before the platform fallback, for
example `["JetBrains Mono", "Symbols Nerd Font Mono"]`; empty means SF Mono, Menlo on macOS,
Cascadia Mono, Consolas on Windows, fontconfig's `monospace` on Linux),
`size` in points (macOS: 1 pt = 1 logical px; Windows and Linux: 96 dpi), `weight` and
`bold_weight`, `features` (HarfBuzz syntax: `"-calt"` disables ligatures, `"ss01"`,
`"cv05=2"`), `font_files` (extra font files or directories, registered once per process),
`line_height` and `cell_width` multipliers, `builtin_sprites` (procedural box drawing and
friends, default on), `thicken` (macOS font smoothing, slight emboldening on Linux; `None`
follows the platform: on macOS the system's font smoothing setting, elsewhere off),
`bold_family`, `italic_family` and `bold_italic_family` (drawn instead of the first of
`families` for that style; bold italic falls back to the italic, then the bold family), and
`variations` (variable font axes for the configured families, `"wdth=87.5"`; weight comes
from `weight` and `bold_weight`). `kukka_text::family_for_postscript_name` turns PostScript
names (iTerm2's font settings: `"JetBrainsMono-Bold"`) into installed family names
(CoreText, DirectWrite font sets, fontconfig); SF Mono's fonts answer "SF Mono".

## Surface targets

### macOS: `SurfaceTarget::MetalLayer`

```rust
let target = SurfaceTarget::MetalLayer(unsafe { kukka_render::MetalLayer::new(ca_metal_layer) });
```

- The frontend owns the `CAMetalLayer` (from `makeBackingLayer`), keeps its `contentsScale`
  and bounds current, and passes physical size and scale to `new` and `resize`. The layer must
  outlive the renderer.
- No wgpu surface: the renderer configures the layer itself (`BGRA8Unorm` drawables rendered
  through an sRGB view, drawable size, `maximumDrawableCount = 2` for a frame latency of one,
  colour space sRGB because terminal colours are sRGB and an unmanaged layer oversaturates them
  on P3 displays). wgpu renders into each drawable's texture (`create_texture_from_hal`), and
  the renderer presents it on wgpu's Metal queue, as wgpu's surface would.
- Drawables are fetched ahead on a helper thread per renderer. `nextDrawable` blocks until
  Core Animation frees a drawable, which with wgpu's surface kept a render thread serving four
  busy panes waiting through nearly the whole refresh interval (below); now the render thread
  usually finds a drawable ready. Metal's presented handlers cannot
  tell when a drawable is free: Core Animation frees it 6 to 16 ms before the handler of the
  frame replacing it runs.
- Display sync off (`displaySyncEnabled = false`, wgpu's `Immediate`): a frame goes to the
  window server as soon as the GPU is done instead of waiting for the next vblank, so a
  keystroke's frame is on screen about 10 ms sooner (measurements below). Windows are
  composited, so it does not tear. Rendering is not throttled to the refresh rate, so render
  from a display link (the frontends do).
- The layer's background colour follows the frame's background (clear for translucent frames).
  Where the drawable does not reach, such as the strip a growing window gains before the frame
  for its new size arrives, the layer shows the terminal background, like padding.
- `layer.opaque` follows `Frame::background_opacity`: below 1.0 the layer turns non-opaque
  (pixels are premultiplied). The window must be non-opaque as well.
- `presentsWithTransaction` is the frontend's to set (live resize, below); the renderer reads
  it at every present.

#### Latency and live resize, measured

`window_bench` (command in [building.md](building.md#renderer)) on an M-series MacBook Pro with
a 120 Hz ProMotion display, 800x500 pt window at 2x (ranges over several runs):

| Measurement | Result |
|---|---|
| `render()` of a typing frame (one dirty row) including drawable acquire, submit and present | 0.26 ms (p95 0.29 ms); 0.33-0.38 ms through wgpu's surface |
| Four panes rendered from one thread at 120 Hz, every row changing every frame, time per tick | wgpu's surface (`Fifo`): p50 8.3 ms, max 17-21 ms, the thread waiting in `nextDrawable` nearly the whole refresh. Drawables fetched ahead: p50 0.7-0.9 ms, p95 2.4-7.9 ms |
| Commit to on screen for a lone frame (keystroke pace), from Metal's presented time | median: `Immediate` 9-12 ms, `Fifo` 20-21 ms, `presentsWithTransaction` 22-24 ms; p95 21-25 ms in all three |
| Back-to-back full redraws | `Fifo` 8.3 ms apart, `Immediate` about 7 ms, drawables fetched ahead about 6 ms |
| Window grows; its frame follows on the next display refresh (a render thread driven by a display link) | a strip without content is visible in 8 to 17 of 20 steps; with the backdrop above it shows the terminal background instead |
| Window grows; its frame is drawn synchronously inside the same Core Animation transaction (`presentsWithTransaction`) | a gap in 0 or 1 of 20 steps |

Rendering stays wgpu; only acquiring and presenting drawables is native. A native Metal
backend would present through the same calls into the same display pipeline, so it would not
improve latency or resize further.

Resizing without the content lagging a frame behind needs the frontend to draw synchronously
during live resize (the renderer reads the layer's flag at every present):

1. `viewWillStartLiveResize`: `layer.presentsWithTransaction = true`.
2. `setFrameSize` while `inLiveResize`: `resize` and `render` on the main thread. A pane's
   renderer and its render thread must not draw at the same time.
3. `viewDidEndLiveResize`: set the flag back to `false` and call `CATransaction.flush()` before
   the render thread presents again: frames presented while that change is not yet committed
   are dropped (seen in `window_bench`). wgpu PR #9828 (draft) adds a signal for when the last
   transaction-presented drawable is on screen, which matters when the surface is reconfigured
   right after live resize ends (egui saw the window jump in size).

### Windows: `SurfaceTarget::Windows`

```rust
let target = SurfaceTarget::Windows(unsafe { WindowsTarget::composition_visual(visual) });
```

- **Composition visual**: an `IDCompositionVisual*` per pane. wgpu (DX12)
  creates a composition swap chain and calls `SetContent` but does **not** commit: call
  `IDCompositionDevice::Commit()` once after `Renderer::new`. Visuals keep a fixed
  premultiplied alpha mode, so the swap chain is never recreated and needs no further commits
  (resizes use `ResizeBuffers`). Transparent pixels show Mica.
- Present mode `Mailbox` (flip-discard, sync interval 0 without tearing: the newest frame shows
  at the next vblank) with a frame latency of 1.

### Linux: `SurfaceTarget::Dmabuf`

```rust
renderer.render(&frame)?;
if let Some(d) = renderer.dmabuf() {
    // GdkDmabufTextureBuilder: fourcc d.fourcc, modifier d.modifier, one plane:
    // fd d.fd, stride d.stride, offset d.offset, size d.width x d.height, premultiplied.
    // When GTK releases the texture: renderer.release_dmabuf(d.id)
}
```

- Frames are rendered into exportable Vulkan images: `R8G8B8A8_SRGB` in the LINEAR layout,
  dedicated `DMA_BUF` memory (host-visible where the driver has it), fourcc `AB24`
  (`DRM_FORMAT_ABGR8888`: bytes R, G, B, A in memory; the constant
  `kukka_render::DMABUF_FOURCC`), modifier LINEAR (`DMABUF_MODIFIER`). Where the device has
  `VK_EXT_image_drm_format_modifier` (radv), the image has DRM modifier tiling with the
  LINEAR modifier, and `d.modifier` is the modifier the driver reports for the image. Else
  (for example lavapipe in the fedora:44 container) the image has plain LINEAR tiling. radv
  exports dmabufs only with modifier tiling. wgpu-hal owns the image and memory; the fd
  stays owned by the renderer (dup it if GTK should keep its own).
- `dmabuf()` reserves the returned buffer until `release_dmabuf(id)`; frames never fetched are
  recycled.
- The pool of buffers grows only when no buffer is free. GTK shows one frame while the next
  is rendered, so a pane that renders now and then needs two. A burst of output (a slow
  compositor holds more frames) grows the pool to four at most; when GTK holds all four, the
  oldest one it holds is replaced (a warning in the log). Each frame uses the first free
  buffer, so the last ones are used only under pressure. A free buffer not rendered into for
  120 frames goes (2 s at 60 Hz), `trim()` keeps one free buffer only, and `drop_spare()`
  keeps no free buffer. A buffer that stays in rotation is never freed and made again, so
  the pool does not grow and shrink at each burst. The 120 frames are not critical: a
  full-screen buffer took 0.0 to 0.1 ms to create on Linux (measured 2026-11-23). Debug logs
  show each growth (with the time to create the buffer) and each shrink with the count.
- `render()` waits for the GPU before returning, so the dmabuf holds finished pixels (no
  implicit-sync fence is exported yet).
- `Renderer::new` fails when the driver cannot export dmabufs (for example lavapipe in a
  container without `/dev/udmabuf`); the error gives the reason for both tilings. Fall back
  to `Offscreen` + `read_pixels()` + `GdkMemoryTexture`.
- Real GPUs could use optimal tiling with a DRM modifier negotiated against
  `gdk_display_get_dmabuf_formats()`; see [linux.md](linux.md#texture-path-findings).

### Offscreen

`SurfaceTarget::Offscreen` renders into an `Rgba8UnormSrgb` texture; `read_pixels()` copies it
back. Used by golden tests and `frame_png`; works on software adapters (lavapipe, WARP).

## Frame contract as the renderer reads it

- Rows are cached with their cells. A row whose content arrives (`Row::dirty`, every row
  with `Frame::full_redraw`) takes over the previous frame's cached row with the same cells if
  there is one (its own index, then the shift the previous match had, then rows with the same
  fingerprint of sampled cells), so when output or the view scrolls, rows move instead of
  being built again; otherwise it is built. A cached row is also built again when the glyph
  atlas changed, the background colour or opacity changed, or the cursor entered or left it.
  Clean rows may arrive with empty `cells`: the renderer keeps its own copy.
- `Cell::text` is one grapheme cluster; `CellWidth::Spacer` cells draw no text (their
  background still draws).
- `background_opacity` applies to cells whose background equals `Frame::background` and to the
  padding.
- Cursor: `Block` draws below text and recolours the glyph under it with `text_color`;
  `HollowBlock`, `Bar` and `Underline` draw above text. `None` hides it; ligatures keep
  splitting at the last cursor position so they do not flicker while the cursor blinks.
- Overlays: search matches, trigger highlights and the cursor guide are translucent fills
  below text (the core picks colours, `OverlayKind::fill_alpha` gives the opacity, and
  `Rgb::over` the colour left under the text, which the core raises the text's minimum
  contrast against). The cursor guide (`OverlayKind::CursorGuide`, iTerm2's) spans the whole
  pane width, padding included. Prompt marks are a bar in the left padding (column 0 without
  padding).
- Badge (`Frame::badge`, iTerm2's): the text in the terminal font's bold face (emoji and
  icons through the usual fallback), as large as fits half the pane's width and a fifth of
  its height (4 to 100 pt), 10 px from the edges of its corner, lines aligned to that side,
  in `color` at `alpha`, over the backgrounds and under the text. It is rasterized into a
  texture 10 % larger than needed and drawn scaled down until the size it should have leaves
  that band, so live resizing redraws the texture only every ~10-20 %.
- Timestamps (`Frame::timestamps`, iTerm2's Show Timestamps with its "Next to contents"
  style): the pane gives `TIMESTAMP_COLUMNS` (10) columns right of the grid to a timestamp
  column, so the core makes the grid that much narrower while the pane shows times, and no
  time covers a cell. Each row's time, as the core formats it (at most
  `TIMESTAMP_MAX_CHARS`, 10 characters), is drawn right-aligned in that column, on the
  row's baseline, in the terminal font at 80 % of its size: more for small fonts, so that
  the text is at least 9 logical px, but at most 90 %, so that the longest time leaves a
  column free next to the grid. The glyphs at that size are rasterized into the shared
  atlas under keys of their own. The column has the background of the padding. A row with
  the same time as the row right above it gets none, so a burst of output shows one time.
  With `Timestamps::repeat_mark` it gets iTerm2's ditto mark instead: two vertical lines in
  the time's colour, the height of the row, each one logical px wide (rounded to whole
  device px, at least 1) and one apart, at half the alpha of that colour, centred 4 small
  cells from the right edge (under the middle of a time of day such as `14:03:59`).
  The marks of consecutive rows join into two thin lines down the burst.
- Broadcast input (`Frame::broadcast`): diagonal red stripes over the whole pane, padding
  included, under highlights, the cursor and the text (iTerm2 stripes such panes red). Each
  stripe is half a cell high, anti-aliased, at 9 % opacity.
- Visual bell (`Frame::flash`, animated by the core): the whole pane, padding included, under
  white (black on light backgrounds) at `flash` x 10 %, over everything else. Fills blend in
  linear light, so on dark backgrounds that is about as bright as a 25 % white flash blended
  in sRGB (the frontends' earlier flashes).
- Background image (`Frame::background_image`): drawn by the background pass over the default
  background colour at `opacity`, in the padding and in cells with the default background,
  never under cells with a background of their own; `background_opacity` applies to the
  mixed result. `Contain` and `Cover` centre the image, `Stretch` fills the pane, `Tile`
  repeats it from the top-left at its size in logical pixels. Its pixels arrive like inline
  images'; when they arrive in the frame that names them as the background, they get
  mipmaps (filtered in linear light), so large images shrink without aliasing.
- Decorations: `Underline` styles, `STRIKETHROUGH`, `OVERLINE`; `HOVERED_LINK` without an
  explicit underline gets a single underline.
- Images: `new_images` are uploaded once (sRGB RGBA8, straight alpha; converted to alpha
  premultiplied in linear light so scaling leaves no fringes at transparent edges). Each
  `ImagePlacement` draws its `source` rectangle (image pixels; all of the image when `None`)
  scaled to `size` px, with its top-left corner `offset` px into cell (`col`, `row`); pixels
  are the cell grid's device pixels. Images are clipped to the grid, never drawn over the
  padding, and may start above or left of it (negative `row`/`col`, scrolled partly off).
  Samples stay inside the source rectangle, so a crop shows none of its surroundings.
  Renderers on the same GPU share an uploaded image when its id and pixel buffer (the
  `rgba` allocation) are the same, so an image every pane shows, such as the background
  image, is uploaded once.
- Image stacking follows kitty's `z`: at or above 0 over text (but under the hollow, bar and
  underline cursors, prompt marks and the preedit); below 0 under text, the block cursor and
  search and trigger highlights but over cell backgrounds; below `Z_BELOW_BACKGROUNDS`
  (`i32::MIN / 2`) under cells with a non-default background too (the default background is
  drawn first, then those images, then the other cell backgrounds). Within a layer higher `z`
  draws over lower, equal `z` in the order of `images`. `dropped_images` frees images.
- IME: `preedit` (text, caret byte offset, start cell, resolved `fg`/`bg`) is drawn over
  everything: graphemes laid out like cells (wide ones take two) and shaped like a row, on an
  opaque background, single-underlined, with a caret bar in the cursor colour. A composition
  that would run past the last column shifts left. Frontends do not draw preedit themselves.

## Pipeline

One render pass per frame on an sRGB target (blending in linear space, premultiplied alpha):

1. **Backgrounds**: one full-screen triangle; each pixel looks up its cell in a per-cell
   `Rgba8UnormSrgb` texture (dirty rows only are re-uploaded). Outside the grid, and in cells
   with the default background: the padding colour with the background image over it.
2. **Badge**, from its texture.
3. **Images below text**.
4. **Under quads**: broadcast stripes, search and trigger highlights, the cursor guide, the
   block cursor.
5. **Row quads**: glyphs, sprites and decorations, relative to their row, in a slot of a
   single vertex buffer (slots grow on demand). One instanced draw per row from its slot; its
   vertex range (4 x row) tells the shader where the row is, so a row that moved draws from
   the slot it was built into.
6. **Images above text**.
7. **Over quads**: timestamps (in their column, right of the grid), prompt marks, hollow,
   bar and underline cursors, IME preedit, the visual bell's flash.

Quads are 24-byte instances (`pos`, `size`, atlas `uv`, sRGB `color`, sRGB `bg` under the
glyph, `kind`). Glyphs are read with `textureLoad` (pixel-exact, no filtering) from an R8
coverage atlas or an sRGB RGBA colour atlas, shared by the renderers of a font set. Atlases
start at 1024 and 512 px, grow by doubling up to 4096 (or the device limit), and when full
evict the least recently used half and rebuild all rows; if that is not enough they clear and
rebuild once more. A direct-mapped cache of 1024 recently used glyphs sits in front of the
atlas's hash map (its uses count for the eviction order).

**Gamma.** Linear blending gives correct colours for translucency, images and overlays, but
linearly blended coverage makes text too light on light backgrounds and too bold on dark ones.
The glyph shader converts coverage to the alpha that reproduces the luminance of gamma-space
blending, using the background carried in the quad: native text weight, correct colour math.

**Transparency.** Compositors expect premultiplied sRGB. For translucent background pixels the
shader pre-compensates (`encode(c) * a` rather than `encode(c * a)`), so a 50 % background
shows exactly the configured colour at 50 %.

## Text (`kukka-text`)

| Concern | Implementation |
|---|---|
| Discovery | Families are looked up one at a time in the platform's font database, without reading font files: CoreText's family matching (macOS's hidden ".SF NS Mono" through a font made from a descriptor naming it, plus the files next to its file named like it), fontconfig's font list (its `monospace` through `FcFontMatch` when no family is configured), DirectWrite's system collection. Only their files, and `FontConfig::font_files`, go into the process's `fontique` 0.12 collection. fontique's scan of every system font (on macOS it reads every font file: 20-70 ms) runs only when none of the configured families is installed and the platform's generic monospace family is not found either. Queried per style at weight 400/700 (configurable) and italic, the style's own family first when one is configured. Variable fonts get explicit values for every axis: the configured `variations`, otherwise the weight and slant asked for (fontique asks for italic as `slnt=14`, which leans left, so it is negated) or the default; faces without bold or italic are synthesized. fontique reads slant from OS/2 only, so a face is also taken as italic by its `post` italic angle (macOS's SF Mono italic says so nowhere else). macOS ships SF Mono only as its hidden monospaced system font, so "SF Mono" means ".SF NS Mono" unless SF Mono is installed (Terminal.app bundles its own copy). |
| Per-codepoint fallback | First the regular family for a style with a family of its own, then the other configured families in order (loaded on first use), then the built-in Symbols Nerd Font for the characters it has (Nerd Font icons and 14 symbols such as U+2630, U+2665, U+23FB), then the platform: macOS `CTFontCreateForString` from the style's primary face (opened from its file, not by name: SF Mono's hidden family ".SF NS Mono" would open as Times New Roman, whose list has serif CJK fonts; SF Mono's own gives PingFang), Windows `IDWriteFontFallback::MapCharacters`, Linux fontconfig `FcFontSort`. Results are cached per cluster and style. |
| Presentation | VS16, `Emoji_Presentation` characters, and ZWJ sequences, keycaps, skin tones and tags after an emoji base ask for colour: Apple Color Emoji / Segoe UI Emoji first, fontconfig `emoji` with `color=true` first (the monochrome Noto Emoji often sorts before the colour font). VS15 and text-default emoji characters (U+263A, U+2764) ask for monochrome: fontconfig `emoji` then the primary family with `color=false`, CoreText's cascade list skipping colour fonts, Segoe UI Symbol on Windows (DirectWrite's fallback alone answers with Segoe UI Emoji). ZWJ in other scripts (Indic, Arabic) stays with the text font. |
| Shaping | `harfrust` 0.14 per run of cells with equal style and face, never across the cursor, empty cells or sprites. Each codepoint's cluster is its cell index, so every cluster starts at its own cell: ligatures (`calt`, `liga`) work and advances never drift. Default ignorables (variation selectors, ZWJ) are removed after shaping, so they never draw on their own. Single-glyph clusters from fallback fonts are centred in their 1 or 2 cells, and scaled down to them when wider. Shaped runs are cached by content. |
| Nerd Font icons | Work out of the box: Symbols Nerd Font 3.5.1 (the non-Mono variant Ghostty bundles, 2.5 MB; licenses in [licenses.md](licenses.md)) is compiled in with `include_bytes!` and parsed only when a character falls back to it; a configured or patched Nerd Font still wins. Every codepoint the Nerd Fonts patcher places (10 624 in Nerd Fonts 3.5.1: private use icons, powerline extras, a few symbols) gets the patcher's rule, from whichever font draws it: sized to the cell width or the icon height (between cap and line height), centred, or stretched to the full cell for powerline shapes, with icon groups keeping their relative sizes. The rules are generated into `kukka-text/src/icons/table.rs` by `scripts/nerd_fonts.py` from font-patcher and Symbols Nerd Font, the way Ghostty does (identical to Ghostty's table for Nerd Fonts 3.4.0), and applied with a port of Ghostty's constraint code: the glyph's exact outline bounds map to their place in the cell, rasterized at that scale (horizontally stretched if need be) from a fractional pen position. A one-cell symbol (private use, arrows, dingbats, emoticons and other symbol blocks) followed by a blank cell may draw into it, unless the previous cell holds a symbol too (Ghostty's rule); other symbols are only scaled down to fit that room. |
| Metrics | `skrifa`: cell width = widest printable ASCII advance, height = ascent + descent + line gap, rounded to integers; baseline centred. Underline and strikethrough from `post`/`OS/2`, never thinner than about the stem width (size / 15), so lines are not hairlines on HiDPI. |
| Rasterization | `Rasterizer` trait. CoreText (macOS): grayscale coverage, optional font smoothing, colour glyphs in sRGB. DirectWrite (Windows): grayscale `CreateGlyphRunAnalysis`; colour glyphs through Direct2D `DrawGlyphRunWithColorSupport` (Windows 11; older systems fall back to monochrome outlines). swash (Linux): hinted outlines and CBDT/sbix bitmaps; COLR v0 and v1 glyphs (current Noto Color Emoji is COLRv1 only) are painted through skrifa's `ColorPainter` on tiny-skia (gradients, composite modes, clips). Colour glyphs are scaled down to fit their cells and centred. |
| Sprites | Drawn at exactly the cell size so lines join without seams: box drawing U+2500-257F (light, heavy, double, dashes, rounded corners, diagonals), block elements U+2580-259F, braille U+2800-28FF, legacy computing U+1FB00-1FB9B (sextants, wedges, triangles, eighths, shades), octants U+1CD00-1CDE5, powerline U+E0B0-E0BF, and the underline styles (single, double, curly, dotted, dashed), strikethrough and overline. Axis-aligned parts are pixel-exact; curves and diagonals are anti-aliased with tiny-skia. |

## Text compared with native terminals

Measured with `text_parity` (macOS) and DirectWrite's published formulas (Windows), with the
same glyph coverage on both sides.

| Platform | Native reference | kukka |
|---|---|---|
| macOS | Terminal.app draws with CoreText into the window with the system's font smoothing, which is on unless `AppleFontSmoothing` is set to 0. | CoreText coverage blended to match gamma-space blending. `thicken` follows the same setting by default, looked up as AppKit does (the app's defaults, then the global ones), so text weighs what it does in Terminal.app: within 1 % of its ink on dark backgrounds, 6-14 % heavier on light ones. Without it (`thicken = false`, or smoothing turned off) text is within 2-3 % of CoreText drawing without smoothing, which has 25-35 % less ink: the thin strokes Ghostty draws by default. |
| Windows | Windows Terminal defaults to grayscale antialiasing and applies DirectWrite's grayscale enhanced contrast and gamma-dependent alpha correction from the system's ClearType settings (`IDWriteRenderingParams1`). | The same correction, ported from Windows Terminal's `dwrite_helpers` (MIT) and fed the same system parameters, on DirectWrite coverage. Without it, text on dark backgrounds was 11-19 % lighter than in Windows Terminal (0-6 % on light backgrounds). ClearType (subpixel) antialiasing is not offered: it cannot be composited over translucent backgrounds, and Windows Terminal's default is grayscale too. |
| Linux | VTE (GNOME Terminal) blends grayscale FreeType coverage in gamma space without contrast enhancement. | swash coverage blended to match gamma-space blending; `thicken` adds slight emboldening. |

`cargo run --release -p kukka-render --example text_parity` (macOS; options `--font`,
`--font-file`, `--size`, `--scale`) prints the comparison and writes the renderings stacked.
SF Mono 13 pt at 2x, ink relative to CoreText with font smoothing:

| Colours | CoreText without smoothing | kukka | kukka `thicken` |
|---|---|---|---|
| #c5c8c6 on #1d1f21 | 0.75 | 0.74 | 1.01 |
| #ffffff on #000000 | 0.74 | 0.72 | 0.99 |
| #000000 on #ffffff | 0.85 | 0.83 | 1.14 |
| #383a42 on #fafafa | 0.85 | 0.83 | 1.13 |
| #b5bd68 on #1d1f21 | 0.75 | 0.74 | 1.01 |
| #4271ae on #ffffff | 0.80 | 0.77 | 1.06 |

## Tests

| Test | Covers |
|---|---|
| `kukka-text` `tests/fonts.rs` | Metrics, ligature snapping, `calt` off, variable bold, CJK and emoji fallback, colour vs monochrome by presentation, ignorables (VS15, ZWJ) never drawing on their own, fallback glyphs staying inside their cells, every sprite codepoint draws, Nerd Font icons from the built-in fallback filling and centred in their cell, growing into a blank cell, powerline extras stretched to the full height; on macOS, "SF Mono" drawing every style from the system's SF Mono and falling back to PingFang for Chinese. |
| `kukka-text` `tests/style_families.rs` | A bold family drawing bold and bold italic text, and the regular family supplying what it lacks before the platform fallback. A process of its own, as it registers a second font file. |
| `kukka-text` unit tests | Icon rule lookup and constraint math, the two-cell symbol rule, every rasterizer moving glyphs by fractional pen offsets and stretching them alike, parsing `variations`, configured axes over synthesized ones, and bold italic's family fallback. |
| `kukka-render` `tests/golden.rs` | Offscreen golden images: text and ligatures, wide characters and emoji, emoji presentation (default, VS16, VS15, keycap, skin tone, flag), IME preedit (shifted from the right edge, caret mid-text), box drawing, blocks and powerline, underline styles, the four cursor shapes on a ligature, overlays, minimum contrast (raised against cell backgrounds and search match fills), a two-line badge with an emoji, the visual bell's flash, the cursor guide, broadcast input stripes, row timestamps in their column on dark and light backgrounds (rows full to the last column stay whole; a repeated time elided, with the repeat mark and without; a time after a gap kept; the formats of today, the past week and older), background images (cover, contain, tile; not under cells with their own background), 50 % opacity, inline images (above text; below text under the cursor and text, scrolled partly off the top; running off the bottom and left; a translucent edge next to transparent red pixels; kitty placements: under non-default cell backgrounds, a cropped source rectangle, a sub-cell offset at natural size, z order), Nerd Font icons (a rounded powerline segment, icons widened before a space and kept to one cell next to each other, a stretched flame, bold). Plus `incremental_matches_full_redraw`: partial updates are pixel-identical to a full redraw; `images_are_cached_until_dropped`: images upload once, and a dropped id stops drawing until uploaded again; `overlay_fills_blend_like_rgb_over`: drawn overlay fills match `Rgb::over` within 1 per channel; `badges_fill_their_share_of_the_pane_in_their_corner`: badge size and placement in two corners, and removal; `background_image_mixes_into_the_default_background_only`: the image's opacity mixed in linear light in the padding and default cells, none under a coloured cell; `background_images_shrink_smoothly`: a one-pixel checkerboard shrunk about 3x averages to grey (mipmaps). |
| `kukka-frame` unit tests | WCAG contrast, raising text to a minimum contrast, sRGB mixing and linear-light blending of fills. |
| `kukka-render` `tests/dmabuf.rs` (Linux) | The exported dmabuf's pixels equal an offscreen render of the same frame. `trim()` lets go of the buffers a burst grew, and `drop_spare()` lets go of the spare. Skips when the driver cannot export. |
| `kukka-render` `tests/metal_layer.rs` (macOS) | The real presentation path into a windowless `CAMetalLayer`: configure, sRGB colour space, frame latency, display sync off, backdrop colour, drawables fetched ahead and presented, presentation traces, opaque switching, resize. |
| `kukka-render` `tests/allocations.rs` | A hundred frames of scrolling output create no GPU buffers or textures after warm-up. |
| `kukka-render` unit tests `alloc_tests` | Steady-state frames make no heap allocation on the CPU side (rows, shaping, glyph lookups, overlays, timestamps, the badge, upload bookkeeping), drawn into a backend that only takes what it is given: scrolling, new content in every row, typing with overlays, timestamps and a badge. |
| `kukka-render` `tests/scroll.rs` | Scrolling up and down moves rows instead of building them (`stats()`), drawing exactly what a fresh renderer draws; a second pane with the same font rasterizes nothing the first one has and draws the same pixels. |
| `kukka-render` `tests/threads.rs` | Pane A rendering on one thread while pane B resizes and renders on another, offscreen everywhere and with real `CAMetalLayer` surfaces on macOS (the case that used to panic in `Surface::configure`). |
| `kukka-render` unit tests | Atlas growth to the limit, LRU eviction, clearing; image premultiplication; a forced validation error failing the frame with `RenderError::Gpu` (no panic) and a destroyed device, each followed by a frame identical to the one before (the renderer started over, on a new device after the loss). |

Goldens live per platform in `crates/kukka-render/tests/golden/{macos,linux}` because each
platform rasterizes with its own stack and fallback fonts. They use the bundled JetBrains Mono
(`crates/kukka-text/testdata/fonts`, OFL) and the built-in Symbols Nerd Font, so installed
fonts do not matter; CJK and emoji come from the system, so an OS update that changes those
fonts needs a golden update. The macOS goldens are for macOS 26: they pass on 26.4.1 (Apple
silicon, 2026-12-01) and on the `macos-26` runner of CI. On macOS 27.2 `wide` (CJK and emoji)
differs in 52 pixels (issue 20); update a golden on a newer macOS only when CI runs that
version too. A mismatch
writes `<name>.actual.png` and `<name>.diff.png` under the cargo target dir (the failure
message has the path), and so does a missing golden (`<name>.actual.png`). Tolerance: channel
difference 16 on at most 0.1 % of the pixels. Windows goldens come from CI (real Windows,
WARP): the `windows-goldens-<target>` artifact holds each failing or missing scene's
`.actual.png`; review them and commit them under `tests/golden/windows/`. One set serves x64
and arm64: they differ only in a few emoji pixels, well within the tolerance.

Windows text compared with the other platforms (same JetBrains Mono coverage): 8.5 % more ink
than macOS for light text on dark backgrounds and 3 % more for dark text on white, from
DirectWrite's gamma alpha correction and enhanced contrast as Windows Terminal applies them
(Linux is within 1-1.5 % of macOS). Colour emoji are Segoe UI Emoji's, and flags show as
regional letters, as everywhere on Windows.

## Known gaps

- Windows goldens come from CI (runs 4 and 8). `timestamps`, `timestamps_light`,
  `timestamps_no_mark` and `timestamps_light_no_mark` (the timestamp column) are missing
  for Windows until a run there renders them (macOS has them). Under Wine (see
  [building.md](building.md#core-crates)) DirectWrite rasterization and wgpu offscreen
  rendering work; variable-font instances and colour emoji depend on Windows itself.
- Linux dmabufs use the LINEAR modifier only and `render()` waits for the GPU instead of exporting a sync
  file; optimal tiling with DRM modifiers is future work.
- No bidi reordering; runs are shaped left to right.
- The legacy computing fill patterns (U+1FB95-1FB99, U+1FB9C onwards) come from the font.
- Under Wine, DirectWrite ignores fractional glyph origins, so icons may sit up to half a pixel
  off there (Windows itself honours them).
- Inline images larger than the GPU's texture limit (16384 px on current hardware) are
  cropped, so the core should downscale huge images when decoding (which also bounds their
  memory).
- Font families are looked up once per process; fonts installed later need a restart.
