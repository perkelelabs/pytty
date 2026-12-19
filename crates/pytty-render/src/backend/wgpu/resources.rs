//! Buffers and textures: vertex buffers rewritten every frame, plain textures, and the
//! command encoder of the frame being built.

use super::QUAD_SIZE;
use super::staging::Staging;

/// A vertex buffer rewritten every frame, grown by doubling.
pub(super) struct GrowingBuffer {
    label: &'static str,
    pub buffer: wgpu::Buffer,
}

impl GrowingBuffer {
    pub fn new(device: &wgpu::Device, label: &'static str) -> Self {
        Self {
            label,
            buffer: vertex_buffer(device, label, 4096),
        }
    }

    /// Writes `parts` back to back from the start of the buffer. Returns whether the buffer
    /// had to grow.
    pub fn write(
        &mut self,
        device: &wgpu::Device,
        staging: &mut Staging,
        encoder: &mut wgpu::CommandEncoder,
        parts: &[&[u8]],
    ) -> bool {
        let len: usize = parts.iter().map(|p| p.len()).sum();
        let grow = len as u64 > self.buffer.size();
        if grow {
            self.buffer = vertex_buffer(device, self.label, (len as u64).next_power_of_two());
        }
        staging.write_buffer(device, encoder, &self.buffer, 0, parts);
        grow
    }
}

/// The command encoder of the frame being built, created by its first upload.
pub(super) fn frame_encoder<'a>(
    slot: &'a mut Option<wgpu::CommandEncoder>,
    device: &wgpu::Device,
) -> &'a mut wgpu::CommandEncoder {
    slot.get_or_insert_with(|| {
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("pytty frame"),
        })
    })
}

pub(super) fn vertex_buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(QUAD_SIZE),
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

pub(super) fn texture(
    device: &wgpu::Device,
    label: &str,
    size: [u32; 2],
    format: wgpu::TextureFormat,
    extra: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size[0].max(1),
            height: size[1].max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | extra,
        view_formats: &[],
    })
}

/// Bytes of a texture's texels, all mip levels.
pub(super) fn texture_bytes(texture: &wgpu::Texture) -> u64 {
    let texel = u64::from(texture.format().block_copy_size(None).unwrap_or(4));
    let (w, h) = (u64::from(texture.width()), u64::from(texture.height()));
    (0..texture.mip_level_count())
        .map(|level| (w >> level).max(1) * (h >> level).max(1) * texel)
        .sum()
}
