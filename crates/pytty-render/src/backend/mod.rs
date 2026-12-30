//! The narrow interface between the frame builder and a GPU API. Everything above it
//! (shaping, atlas packing, instance building, caching) is GPU-agnostic, so a native Metal
//! backend could implement this trait if wgpu ever becomes a problem.

pub(crate) mod wgpu;

use std::sync::LazyLock;

use bytemuck::{Pod, Zeroable};
use pytty_frame::{ImageData, linear_to_srgb, srgb_to_linear};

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
    /// `color` in diagonal stripes (panes getting broadcast input).
    pub const STRIPES: u32 = 3;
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
    /// Part of the image to draw, image pixels: x, y, width, height; `None` for all of it.
    pub source: Option<[u32; 4]>,
    pub z: i32,
}

/// Where an image goes between the grid's layers (kitty's `z` ranges).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ImageLayer {
    /// Under cells with a non-default background too.
    BelowBackgrounds = 0,
    BelowText = 1,
    AboveText = 2,
}

/// Values shared by all passes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub(crate) struct Uniforms {
    pub viewport: [f32; 2],
    pub grid_origin: [f32; 2],
    pub cell_size: [f32; 2],
    pub grid_size: [u32; 2],
    /// sRGB colour and opacity of the padding around the grid, which is the frame's
    /// background. An opacity below 1 makes the surface translucent.
    pub padding_color: [f32; 4],
    /// The platform's text contrast (`pytty_text::TextContrast`): alpha correction ratios,
    /// then the enhanced contrast and padding.
    pub text_gamma: [f32; 4],
    pub text_contrast: [f32; 4],
    /// The background image's rectangle in surface px (one tile when it repeats).
    pub background_rect: [f32; 4],
    /// The background image's opacity (0 without one), then 1 when it repeats.
    pub background_image: [f32; 4],
}

/// Everything one frame draws, in order: backgrounds (with the background image), the
/// badge, images below text, `under` quads, the cached row quads, images above text, `over`
/// quads.
pub(crate) struct DrawList<'a> {
    pub uniforms: Uniforms,
    /// Per row of the grid: the slot holding its quads and their count.
    pub rows: &'a [(u32, u32)],
    pub under: &'a [Quad],
    pub over: &'a [Quad],
    /// Images per [`ImageLayer`], each in drawing order.
    pub images: [&'a [ImageDraw]; 3],
    /// The background image's id and whether it repeats.
    pub background_image: Option<(u64, bool)>,
    /// Where the badge texture goes, px relative to the grid origin: x, y, width, height.
    pub badge: Option<[f32; 4]>,
}

/// Called with the host time (seconds) at which a frame reached the display.
#[cfg(target_vendor = "apple")]
pub(crate) type PresentTrace = Box<dyn FnOnce(f64) + Send>;

pub(crate) use self::wgpu::ErrorScope;

/// The GPU textures of a glyph atlas the renderers on one device share
/// ([`crate::text::SharedText`]).
pub(crate) trait AtlasStore: Send {
    /// The device the textures are on (see [`Backend::device_id`]).
    fn device_id(&self) -> u64;

    /// Creates or grows an atlas texture, keeping its contents.
    fn resize(&mut self, kind: AtlasKind, size: u32);

    fn upload(&mut self, kind: AtlasKind, origin: [u32; 2], size: [u32; 2], data: &[u8]);

    /// Sends what was recorded since the last call to the GPU now: renderers of other panes
    /// may draw with the new glyphs as soon as the atlas is unlocked, and everything they
    /// submit after that runs after this.
    fn submit(&mut self);

    /// GPU buffers and textures created so far.
    fn allocations(&self) -> u64;

    /// Bytes of the textures.
    fn bytes(&self) -> u64;

    fn as_any(&self) -> &dyn std::any::Any;
}

pub(crate) trait Backend: Send {
    /// Largest texture side the device supports.
    fn max_texture_size(&self) -> u32;

    /// Identifies the GPU device: atlas stores work with the backends of their device only.
    fn device_id(&self) -> u64;

    /// Empty atlas textures on this backend's device.
    fn new_atlas_store(&self) -> Box<dyn AtlasStore>;

    /// Draws glyphs from `store`'s textures from now on (a store of this device).
    fn use_atlas(&mut self, store: &dyn AtlasStore);

    /// Collects the GPU errors (validation, out of memory, internal) of the work that follows
    /// on this thread until the scope is finished, instead of failing elsewhere.
    fn error_scope(&self) -> ErrorScope;

    /// The device is gone (driver reset, GPU removed): nothing this backend does shows.
    fn device_lost(&self) -> bool;

    /// The last frame was not presented although its window shows: the target had no room
    /// for it in time. The caller draws it again.
    fn starved(&self) -> bool {
        false
    }

    /// The last frame was not presented because its window is occluded (macOS). Nothing is
    /// owed: the frontend redraws when the window shows again.
    fn occluded(&self) -> bool {
        false
    }

    /// Reports when the next presented frame reaches the display.
    #[cfg(target_vendor = "apple")]
    fn trace_next_present(&mut self, trace: PresentTrace);

    /// Makes the next frame fail GPU validation.
    #[cfg(test)]
    fn break_next_frame(&mut self);

    /// Destroys the device, as a GPU reset would.
    #[cfg(test)]
    fn lose_device(&mut self);

    /// GPU buffers and textures created so far (see [`crate::Renderer::gpu_allocations`]).
    fn gpu_allocations(&self) -> u64;

    /// Bytes of GPU memory held: buffers, textures and the frames rendered into.
    fn gpu_memory(&self) -> u64;

    /// Lets go of memory kept for bursts of output (see [`crate::Renderer::trim`]).
    fn trim(&mut self);

    /// Lets go of the spare dmabuf that `trim` keeps (see [`crate::Renderer::drop_spare`]).
    fn drop_spare(&mut self);

    /// Lets go of every unheld dmabuf, including the current frame (see
    /// [`crate::Renderer::drop_all`]).
    fn drop_all(&mut self) {}

    fn resize(&mut self, width: u32, height: u32);

    /// Reallocates per-cell backgrounds and row slots for a new grid. `row_capacity` is the
    /// number of quads each row slot holds.
    fn resize_grid(&mut self, cols: u16, rows: u16, row_capacity: u32);

    /// Writes the sRGB + alpha backgrounds (a texel per cell) of the rows from `first` on.
    fn upload_backgrounds(
        &mut self,
        first: u16,
        rows: &mut dyn ExactSizeIterator<Item = &[[u8; 4]]>,
    );

    /// Writes the quads of the row slots from `first` on (at most `row_capacity` each).
    fn upload_slots(&mut self, first: u32, slots: &mut dyn ExactSizeIterator<Item = &[Quad]>);

    /// Uploads an image; `mipmapped` prepares it for drawing much smaller than its size
    /// (background images).
    fn upload_image(&mut self, image: &ImageData, mipmapped: bool);

    fn remove_image(&mut self, id: u64);

    /// Size in px of an uploaded image.
    fn image_size(&self, id: u64) -> Option<[u32; 2]>;

    /// Replaces the badge texture (sRGB RGBA8, straight alpha, `size` px), or removes it.
    fn set_badge(&mut self, badge: Option<([u32; 2], &[u8])>);

    /// Draws and presents a frame, unless the window is occluded or no drawable frees up.
    fn draw(&mut self, list: &DrawList<'_>) -> Result<(), RenderError>;

    /// The pixels of the last frame (offscreen targets only).
    fn read_pixels(&mut self) -> Result<Image, RenderError>;

    /// The last finished frame; it stays reserved until `release_dmabuf`.
    #[cfg(target_os = "linux")]
    fn dmabuf(&mut self) -> Option<crate::DmabufFrame>;

    #[cfg(target_os = "linux")]
    fn release_dmabuf(&mut self, id: u64);
}

/// Stands in for a backend that could not be (re)created: draws fail, so the renderer tries
/// again on the next frame.
pub(crate) struct Unavailable;

impl Backend for Unavailable {
    fn max_texture_size(&self) -> u32 {
        2048
    }

    fn device_id(&self) -> u64 {
        0
    }

    fn new_atlas_store(&self) -> Box<dyn AtlasStore> {
        Box::new(Unavailable)
    }

    fn use_atlas(&mut self, _: &dyn AtlasStore) {}

    fn error_scope(&self) -> ErrorScope {
        ErrorScope::none()
    }

    fn device_lost(&self) -> bool {
        true
    }

    #[cfg(target_vendor = "apple")]
    fn trace_next_present(&mut self, _: PresentTrace) {}

    #[cfg(test)]
    fn break_next_frame(&mut self) {}

    #[cfg(test)]
    fn lose_device(&mut self) {}

    fn gpu_allocations(&self) -> u64 {
        0
    }

    fn gpu_memory(&self) -> u64 {
        0
    }

    fn trim(&mut self) {}

    fn drop_spare(&mut self) {}

    fn resize(&mut self, _: u32, _: u32) {}

    fn resize_grid(&mut self, _: u16, _: u16, _: u32) {}

    fn upload_backgrounds(&mut self, _: u16, _: &mut dyn ExactSizeIterator<Item = &[[u8; 4]]>) {}

    fn upload_slots(&mut self, _: u32, _: &mut dyn ExactSizeIterator<Item = &[Quad]>) {}

    fn upload_image(&mut self, _: &ImageData, _: bool) {}

    fn remove_image(&mut self, _: u64) {}

    fn image_size(&self, _: u64) -> Option<[u32; 2]> {
        None
    }

    fn set_badge(&mut self, _: Option<([u32; 2], &[u8])>) {}

    fn draw(&mut self, _: &DrawList<'_>) -> Result<(), RenderError> {
        Err(RenderError::DeviceLost)
    }

    fn read_pixels(&mut self) -> Result<Image, RenderError> {
        Err(RenderError::DeviceLost)
    }

    #[cfg(target_os = "linux")]
    fn dmabuf(&mut self) -> Option<crate::DmabufFrame> {
        None
    }

    #[cfg(target_os = "linux")]
    fn release_dmabuf(&mut self, _: u64) {}
}

impl AtlasStore for Unavailable {
    fn device_id(&self) -> u64 {
        0
    }

    fn resize(&mut self, _: AtlasKind, _: u32) {}

    fn upload(&mut self, _: AtlasKind, _: [u32; 2], _: [u32; 2], _: &[u8]) {}

    fn submit(&mut self) {}

    fn allocations(&self) -> u64 {
        0
    }

    fn bytes(&self) -> u64 {
        0
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// Converts straight-alpha sRGB RGBA8 to alpha premultiplied in linear light, still
/// sRGB-encoded. Sampling an sRGB texture filters in linear light, so with these texels it
/// mixes colours by coverage and fully transparent pixels contribute nothing (with straight
/// alpha their colour bleeds into the edges). `None` when every pixel is opaque.
pub(crate) fn premultiply_linear(rgba: &[u8]) -> Option<Vec<u8>> {
    let pixels = rgba.as_chunks::<4>().0;
    if pixels.iter().all(|p| p[3] == 255) {
        return None;
    }
    // [alpha][channel] -> premultiplied channel.
    static TABLE: LazyLock<Box<[[u8; 256]; 256]>> = LazyLock::new(|| {
        let mut table = Box::new([[0; 256]; 256]);
        for (a, row) in table.iter_mut().enumerate() {
            for (c, out) in (0..=u8::MAX).zip(row.iter_mut()) {
                *out = linear_to_srgb(srgb_to_linear(c) * a as f32 / 255.0);
            }
        }
        table
    });
    let mut out = Vec::with_capacity(rgba.len());
    for &[r, g, b, a] in pixels {
        let row = &TABLE[a as usize];
        out.extend_from_slice(&[row[r as usize], row[g as usize], row[b as usize], a]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn premultiplies_in_linear_light() {
        assert_eq!(
            super::premultiply_linear(&[10, 20, 30, 255]),
            None,
            "opaque images upload as they are"
        );
        let out = super::premultiply_linear(&[255, 0, 0, 0, 255, 255, 255, 128, 10, 20, 30, 255])
            .unwrap();
        // Transparent red becomes nothing; half-covered white is half the light (sRGB 188).
        assert_eq!(out, [0, 0, 0, 0, 188, 188, 188, 128, 10, 20, 30, 255]);
    }
}
