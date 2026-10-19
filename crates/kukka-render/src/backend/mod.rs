//! The narrow interface between the frame builder and a GPU API. Everything above it
//! (shaping, atlas packing, instance building, caching) is GPU-agnostic, so a native Metal
//! backend could implement this trait if wgpu ever becomes a problem.

pub(crate) mod wgpu;

use bytemuck::{Pod, Zeroable};
use kukka_frame::ImageData;

use crate::{Image, RenderError};

/// Which glyph atlas a [`Quad`] samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum AtlasKind {
    /// R8 coverage.
    Alpha = 0,
    /// sRGB RGBA, straight alpha.
    Color = 1,
}

/// How the fragment shader colours a [`Quad`].
pub(crate) mod quad_kind {
    /// `color` with its alpha.
    pub const SOLID: u32 = 0;
    /// `color` masked by coverage from the alpha atlas.
    pub const ALPHA: u32 = 1;
    /// The colour atlas texel.
    pub const COLOR: u32 = 2;
}

/// One instanced rectangle: a glyph, sprite, cursor part or overlay.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub(crate) struct Quad {
    /// Top-left corner in px, relative to the grid origin.
    pub pos: [i16; 2],
    pub size: [u16; 2],
    /// Top-left texel in the atlas.
    pub uv: [u16; 2],
    /// sRGB colour, straight alpha.
    pub color: [u8; 4],
    /// sRGB background under the quad, for gamma-correcting text coverage.
    pub bg: [u8; 4],
    pub kind: u32,
}

/// An inline image drawn over a pixel rectangle relative to the grid origin.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ImageDraw {
    pub id: u64,
    pub pos: [f32; 2],
    pub size: [f32; 2],
}

/// Values shared by all passes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub(crate) struct Uniforms {
    pub viewport: [f32; 2],
    pub grid_origin: [f32; 2],
    pub cell_size: [f32; 2],
    pub grid_size: [u32; 2],
    /// sRGB colour and opacity of the padding around the grid.
    pub padding_color: [f32; 4],
}

/// Everything one frame draws, in order: backgrounds, images below text, `under` quads,
/// the cached row quads, images above text, `over` quads.
pub(crate) struct DrawList<'a> {
    pub uniforms: Uniforms,
    /// Quad count of each row slot.
    pub row_lengths: &'a [u32],
    pub under: &'a [Quad],
    pub over: &'a [Quad],
    pub images_below: &'a [ImageDraw],
    pub images_above: &'a [ImageDraw],
    /// Whether any pixel may be translucent (selects a non-opaque surface).
    pub translucent: bool,
}

pub(crate) trait Backend: Send {
    /// Largest texture side the device supports.
    fn max_texture_size(&self) -> u32;

    fn resize(&mut self, width: u32, height: u32);

    /// Creates or grows an atlas texture, keeping its contents.
    fn resize_atlas(&mut self, kind: AtlasKind, size: u32);

    fn upload_atlas(&mut self, kind: AtlasKind, origin: [u32; 2], size: [u32; 2], data: &[u8]);

    /// Reallocates per-cell backgrounds and row slots for a new grid. `row_capacity` is the
    /// number of quads each row slot holds.
    fn resize_grid(&mut self, cols: u16, rows: u16, row_capacity: u32);

    /// Writes the sRGB + alpha backgrounds of one row.
    fn upload_backgrounds(&mut self, row: u16, colors: &[[u8; 4]]);

    /// Writes the quads of one row slot (at most `row_capacity`).
    fn upload_row(&mut self, row: u16, quads: &[Quad]);

    fn upload_image(&mut self, image: &ImageData);

    fn remove_image(&mut self, id: u64);

    fn draw(&mut self, list: &DrawList<'_>) -> Result<(), RenderError>;

    /// The pixels of the last frame (offscreen targets only).
    fn read_pixels(&mut self) -> Result<Image, RenderError>;

    /// The last finished frame; it stays reserved until `release_dmabuf`.
    #[cfg(target_os = "linux")]
    fn dmabuf(&mut self) -> Option<crate::DmabufFrame>;

    #[cfg(target_os = "linux")]
    fn release_dmabuf(&mut self, id: u64);
}
