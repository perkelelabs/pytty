//! Glyph atlas textures shared by the renderers on a device. Uploads go out in a submission
//! of their own before the atlas is unlocked, so a pane drawing with a glyph another pane
//! just added always finds it in the texture.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::gpu::Gpu;
use super::resources::{texture, texture_bytes};
use super::staging::Staging;
use super::{ATLAS_FORMATS, WgpuBackend};
use crate::backend::{AtlasKind, AtlasStore};

pub(super) struct WgpuAtlasStore {
    gpu: Arc<Gpu>,
    /// Identifies the store, so backends notice when they draw from another one.
    pub id: u64,
    /// Coverage and colour textures, created by the first `resize`.
    pub textures: [Option<wgpu::Texture>; 2],
    /// Changes whenever a texture is replaced (grown).
    pub generation: u64,
    staging: Staging,
    encoder: Option<wgpu::CommandEncoder>,
    allocations: u64,
}

impl WgpuAtlasStore {
    pub fn new(gpu: Arc<Gpu>) -> Self {
        static IDS: AtomicU64 = AtomicU64::new(1);
        let id = IDS.fetch_add(1, Ordering::Relaxed);
        Self {
            staging: Staging::new(&gpu.queue),
            gpu,
            id,
            textures: [None, None],
            generation: 0,
            encoder: None,
            allocations: 0,
        }
    }

    fn encoder(&mut self) -> &mut wgpu::CommandEncoder {
        let device = &self.gpu.device;
        self.encoder.get_or_insert_with(|| {
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("pytty atlas"),
            })
        })
    }
}

impl AtlasStore for WgpuAtlasStore {
    fn device_id(&self) -> u64 {
        self.gpu.id
    }

    fn resize(&mut self, kind: AtlasKind, size: u32) {
        let new = texture(
            &self.gpu.device,
            "pytty atlas",
            [size, size],
            ATLAS_FORMATS[kind as usize],
            wgpu::TextureUsages::COPY_SRC,
        );
        self.allocations += 1;
        if let Some(old) = self.textures[kind as usize].take() {
            let copy = wgpu::Extent3d {
                width: old.width().min(size),
                height: old.height().min(size),
                depth_or_array_layers: 1,
            };
            // After the glyphs uploaded into the old texture so far.
            self.encoder()
                .copy_texture_to_texture(old.as_image_copy(), new.as_image_copy(), copy);
        }
        self.textures[kind as usize] = Some(new);
        self.generation += 1;
    }

    fn upload(&mut self, kind: AtlasKind, origin: [u32; 2], size: [u32; 2], data: &[u8]) {
        let bpp = if kind == AtlasKind::Alpha { 1 } else { 4 };
        let Some(texture) = self.textures[kind as usize].clone() else {
            return;
        };
        self.encoder();
        let encoder = self.encoder.as_mut().expect("created above");
        let mut rows = data
            .chunks_exact((size[0] * bpp) as usize)
            .take(size[1] as usize);
        self.staging.write_texture(
            &self.gpu.device,
            encoder,
            &texture,
            origin,
            size[0],
            bpp,
            &mut rows,
        );
    }

    fn submit(&mut self) {
        let Some(encoder) = self.encoder.take() else {
            return;
        };
        self.staging.finish();
        let _queue = self.gpu.lock_queue();
        let submission = self.gpu.queue.submit([encoder.finish()]);
        if let Err(err) = self.staging.submitted(&self.gpu.device, submission) {
            log::warn!("waiting for the GPU failed: {err}");
        }
    }

    fn allocations(&self) -> u64 {
        self.allocations + self.staging.created
    }

    fn bytes(&self) -> u64 {
        self.textures
            .iter()
            .flatten()
            .map(texture_bytes)
            .sum::<u64>()
            + self.staging.bytes()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

impl WgpuBackend {
    /// Binds the store's textures if they are not the ones bound.
    pub(super) fn bind_atlas(&mut self, store: &dyn AtlasStore) {
        let Some(store) = store.as_any().downcast_ref::<WgpuAtlasStore>() else {
            return;
        };
        if self.atlas_binding == Some((store.id, store.generation)) {
            return;
        }
        let [Some(alpha), Some(color)] = &store.textures else {
            return;
        };
        self.atlases = [alpha.clone(), color.clone()];
        self.atlas_binding = Some((store.id, store.generation));
        self.rebind();
    }
}
