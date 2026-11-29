# One shared renderer draws the grid

Status: accepted.

The frontends are native, but the grid is not a native text view. One wgpu renderer
draws the grid on all platforms, so layout, shaping, cursor, selection and images are
the same code and the same tests. The glyphs come from the rasterizer of the platform
(CoreText, DirectWrite, swash) behind one trait, so the text has the native weight, and
one shaper (harfrust) gives the same ligatures.

## Considered Options

- A native text view for each platform (TextKit, DirectWrite text layout, Pango): they
  lay out paragraphs and have no fixed cell grid. Each frontend would write the cursor,
  the selection, the sprites and the images again, and no test would cover all three.
  Not built. No GPU terminal that we examined uses one.
- A native GPU backend for each platform (Metal, Direct3D, Vulkan or GL), as Ghostty
  and Windows Terminal have: three pipelines and three shader languages. The render
  step costs less than 1 ms; the measured waits were in the presentation. Not built.
- The wgpu surface on macOS: four busy panes waited in `nextDrawable` almost one
  refresh (p50 8.3 ms for each tick, 0.7 to 0.9 ms now). The renderer gets and presents
  the `CAMetalLayer` drawables itself, and wgpu renders into them.
- OpenGL on all platforms, as Alacritty: deprecated on macOS, and Windows needs ANGLE.
- Skia or vello: 2D scene renderers with their own glyph rasterizers. The grid is
  instanced quads from an atlas and needs the rasterizer of the platform.

## Consequences

- Golden images are per platform, because the rasterizers differ.
- `metal.rs` and `dmabuf.rs` use the wgpu-hal API, which is not stable. A new wgpu
  version can break them.
- The renderer does not use the staging of wgpu for uploads and catches the GPU errors
  itself, because the defaults of wgpu keep much memory and panic.
- The `Backend` trait permits a native backend later. It has one implementation.
