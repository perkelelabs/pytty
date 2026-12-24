//! The web version of the upload memory: WebGL has no mapped buffers and a page must not wait for
//! the GPU, so the writes go through the queue. They reach the GPU before the commands of the
//! frame, which reads what it wrote only after all its writes.

pub(super) struct Staging {
    queue: wgpu::Queue,
    row: Vec<u8>,
    pub created: u64,
}

impl Staging {
    pub fn new(queue: &wgpu::Queue) -> Self {
        Self {
            queue: queue.clone(),
            row: Vec::new(),
            created: 0,
        }
    }

    pub fn trim(&mut self) {
        self.row = Vec::new();
    }

    pub fn bytes(&self) -> u64 {
        0
    }

    pub fn write_buffer(
        &mut self,
        _device: &wgpu::Device,
        _encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Buffer,
        offset: u64,
        parts: &[&[u8]],
    ) {
        self.row.clear();
        for part in parts {
            self.row.extend_from_slice(part);
        }
        if !self.row.is_empty() {
            self.queue.write_buffer(target, offset, &self.row);
        }
    }

    pub fn write_strided(
        &mut self,
        _device: &wgpu::Device,
        _encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Buffer,
        offset: u64,
        stride: u64,
        parts: &mut dyn ExactSizeIterator<Item = &[u8]>,
    ) {
        let stride = stride as usize;
        self.row.clear();
        self.row.resize(stride * parts.len(), 0);
        for (i, part) in parts.enumerate() {
            let len = part.len().min(stride);
            self.row[i * stride..i * stride + len].copy_from_slice(&part[..len]);
        }
        if !self.row.is_empty() {
            self.queue.write_buffer(target, offset, &self.row);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn write_texture(
        &mut self,
        _device: &wgpu::Device,
        _encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        origin: [u32; 2],
        width: u32,
        bpp: u32,
        rows: &mut dyn ExactSizeIterator<Item = &[u8]>,
    ) {
        let height = rows.len() as u32;
        if width == 0 || height == 0 {
            return;
        }
        let stride = (width * bpp) as usize;
        self.row.clear();
        self.row.resize(stride * height as usize, 0);
        for (y, src) in rows.enumerate() {
            let len = src.len().min(stride);
            self.row[y * stride..y * stride + len].copy_from_slice(&src[..len]);
        }
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: origin[0],
                    y: origin[1],
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &self.row,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * bpp),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }

    pub fn finish(&mut self) {}

    pub fn submitted(
        &mut self,
        _device: &wgpu::Device,
        _submission: wgpu::SubmissionIndex,
    ) -> Result<(), wgpu::PollError> {
        Ok(())
    }
}
