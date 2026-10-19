//! Upload memory reused frame after frame. Per-frame writes are copied into mapped staging
//! buffers and from there to their targets in the frame's command buffer; once the GPU is
//! done, the buffers are mapped again for a later frame. wgpu's `Queue::write_buffer` and
//! `write_texture` create a staging buffer per call instead, which under sustained output
//! churned through hundreds of MB of graphics memory.

use std::sync::mpsc::{Receiver, Sender, channel};

/// Offset alignment for buffer to texture copies (D3D12 wants texture data placed at 512).
const TEXTURE_ALIGN: u64 = 512;
/// Offset alignment of mapped ranges.
const BUFFER_ALIGN: u64 = wgpu::MAP_ALIGNMENT;
const FIRST_SIZE: u64 = 256 * 1024;
/// Buffers grow by doubling up to this size; larger single writes get a buffer of their own.
const MAX_SIZE: u64 = 4 * 1024 * 1024;

pub(super) struct Staging {
    /// Mapped buffers ready to be written.
    ready: Vec<wgpu::Buffer>,
    /// Buffers written since the last submission; bytes used of the last one.
    active: Vec<wgpu::Buffer>,
    used: u64,
    /// Mapped again after the GPU used them: the map callbacks send them back.
    returned: (Sender<wgpu::Buffer>, Receiver<wgpu::Buffer>),
    /// Size of the next buffer created; doubles each time.
    next_size: u64,
    /// GPU buffers created so far.
    pub created: u64,
}

impl Staging {
    pub fn new() -> Self {
        Self { ready: Vec::new(), active: Vec::new(), used: 0, returned: channel(), next_size: FIRST_SIZE, created: 0 }
    }

    /// Writes `parts` back to back into `target` at `offset`, copied when `encoder` runs.
    /// Sizes and offsets are multiples of 4.
    pub fn write_buffer(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Buffer,
        offset: u64,
        parts: &[&[u8]],
    ) {
        let len: usize = parts.iter().map(|p| p.len()).sum();
        if len == 0 {
            return;
        }
        debug_assert!((len as u64).is_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT), "buffer writes are whole words");
        let (buffer, at) = self.reserve(device, len as u64, BUFFER_ALIGN);
        {
            let mut view = buffer.get_mapped_range_mut(at..at + len as u64).expect("staging buffers stay mapped while active");
            let mut start = 0;
            for part in parts {
                view.slice(start..start + part.len()).copy_from_slice(part);
                start += part.len();
            }
        }
        encoder.copy_buffer_to_buffer(&buffer, at, target, offset, len as u64);
    }

    /// Writes `data`, rows of `size[0] * bpp` bytes, into `texture` at `origin`.
    #[allow(clippy::too_many_arguments)]
    pub fn write_texture(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        origin: [u32; 2],
        size: [u32; 2],
        bpp: u32,
        data: &[u8],
    ) {
        let [width, height] = size;
        if width == 0 || height == 0 {
            return;
        }
        let row = (width * bpp) as u64;
        // Rows after the first start at multiples of 256 bytes.
        let stride = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as u64);
        let len = stride * (height as u64 - 1) + row;
        // Mapped ranges are whole words; the copy reads only the rows.
        let span = len.next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT);
        let (buffer, at) = self.reserve(device, span, TEXTURE_ALIGN);
        {
            let mut view = buffer.get_mapped_range_mut(at..at + span).expect("staging buffers stay mapped while active");
            for (y, src) in data.chunks_exact(row as usize).take(height as usize).enumerate() {
                let start = y * stride as usize;
                view.slice(start..start + row as usize).copy_from_slice(src);
            }
        }
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: at,
                    bytes_per_row: (height > 1).then_some(stride as u32),
                    rows_per_image: None,
                },
            },
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x: origin[0], y: origin[1], z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
    }

    /// Unmaps the buffers written so far; call before submitting the encoder that copies
    /// from them.
    pub fn finish(&mut self) {
        for buffer in &self.active {
            buffer.unmap();
        }
    }

    /// Maps the submitted buffers again; they return once the GPU is done with them.
    pub fn recall(&mut self) {
        for buffer in self.active.drain(..) {
            let sender = self.returned.0.clone();
            let mapped = buffer.clone();
            buffer.map_async(wgpu::MapMode::Write, .., move |result| {
                if result.is_ok() {
                    let _ = sender.send(mapped);
                }
            });
        }
        self.used = 0;
    }

    /// Space for `len` bytes at a multiple of `align`: the current buffer if it has room,
    /// else a returned one that fits, else a new one twice the size of the last.
    fn reserve(&mut self, device: &wgpu::Device, len: u64, align: u64) -> (wgpu::Buffer, u64) {
        if let Some(buffer) = self.active.last() {
            let at = self.used.next_multiple_of(align);
            if at + len <= buffer.size() {
                self.used = at + len;
                return (buffer.clone(), at);
            }
        }
        self.ready.extend(self.returned.1.try_iter());
        let buffer = match self.ready.iter().position(|b| b.size() >= len) {
            Some(i) => self.ready.swap_remove(i),
            None => {
                let size = self.next_size.max(len.next_power_of_two());
                self.next_size = (size * 2).min(MAX_SIZE);
                self.created += 1;
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("kukka staging"),
                    size,
                    usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
                    mapped_at_creation: true,
                })
            }
        };
        self.active.push(buffer.clone());
        self.used = len;
        (buffer, 0)
    }
}
