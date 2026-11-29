//! Images: textures shared with the other renderers on the device, mipmapped for the
//! background image, and the badge's.

use std::sync::Arc;

use kukka_frame::ImageData;

use super::gpu::GpuImage;
use super::pipelines::image_bind_group;
use super::{IMAGE_FORMAT, WgpuBackend};

pub(super) struct ImageEntry {
    pub image: Arc<GpuImage>,
    pub bind_group: wgpu::BindGroup,
}

impl WgpuBackend {
    /// A texture holding `rgba` (sRGB, straight alpha, rows of `row_pixels`), cropped to
    /// `size`, with mipmaps if asked for.
    pub(super) fn create_image(
        &mut self,
        label: &str,
        size: [u32; 2],
        row_pixels: u32,
        rgba: &[u8],
        mipmapped: bool,
    ) -> wgpu::Texture {
        let levels = if mipmapped {
            u32::BITS - size[0].max(size[1]).max(1).leading_zeros()
        } else {
            1
        };
        let mut usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
        if levels > 1 {
            usage |= wgpu::TextureUsages::RENDER_ATTACHMENT;
        }
        let extent = wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        };
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: extent,
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: IMAGE_FORMAT,
            usage,
            view_formats: &[],
        });
        let premultiplied = crate::backend::premultiply_linear(rgba);
        // A one-off upload: wgpu's own staging, freed afterwards, beats growing the ring.
        self.allocations += 2;
        self.queue.write_texture(
            texture.as_image_copy(),
            premultiplied.as_deref().unwrap_or(rgba),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row_pixels * 4),
                rows_per_image: None,
            },
            extent,
        );
        if levels > 1 {
            // Submitted right away: another renderer may draw the shared image first.
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("kukka mipmaps"),
                });
            self.gpu
                .mipmapper()
                .generate(&self.device, &mut encoder, &texture);
            let _queue = self.gpu.lock_queue();
            self.queue.submit([encoder.finish()]);
        }
        texture
    }

    /// Uploads `image`, or shares the texture another renderer made from the same pixels.
    pub(super) fn add_image(&mut self, image: &ImageData, mipmapped: bool) {
        let source = image.rgba.as_ptr() as usize;
        let shared = self
            .gpu
            .shared_image(image.id, source)
            .filter(|shared| !mipmapped || shared.texture.mip_level_count() > 1);
        let uploaded = match shared {
            Some(shared) => shared,
            None => {
                let size = [
                    image.width.min(self.max_texture_size),
                    image.height.min(self.max_texture_size),
                ];
                let len = (image.width * image.height * 4) as usize;
                if size.contains(&0) || image.rgba.len() < len {
                    log::warn!("ignoring malformed image {}", image.id);
                    return;
                }
                let texture = self.create_image(
                    "kukka image",
                    size,
                    image.width,
                    &image.rgba[..len],
                    mipmapped,
                );
                let shared = Arc::new(GpuImage {
                    texture,
                    size,
                    source,
                });
                self.gpu.share_image(image.id, &shared);
                shared
            }
        };
        let resources = self.gpu.resources();
        let bind_group = image_bind_group(
            &self.device,
            &resources.image_layout,
            &uploaded.texture,
            &resources.sampler,
        );
        if self
            .background
            .as_ref()
            .is_some_and(|&(background, ..)| background == image.id)
        {
            self.background = None;
        }
        self.images.insert(
            image.id,
            ImageEntry {
                image: uploaded,
                bind_group,
            },
        );
    }
}
