//! The wgpu implementation of [`Backend`].

#[cfg(target_os = "linux")]
mod dmabuf;
mod frame;
mod gpu;
mod images;
#[cfg(target_os = "macos")]
mod metal;
mod mipmap;
mod output;
mod pipelines;
mod resources;
mod staging;

use std::collections::VecDeque;
use std::mem::size_of;
use std::sync::Arc;

pub(crate) use gpu::window_adapter;
use gpu::Gpu;
use images::ImageEntry;
use kukka_frame::ImageData;
use output::{Output, Present};
use pipelines::{Pipelines, globals_bind_group, image_bind_group};
use resources::{GrowingBuffer, frame_encoder, texture, vertex_buffer};
use rustc_hash::FxHashMap;
use staging::Staging;
use wgpu::util::DeviceExt;

use super::{AtlasKind, Backend, DrawList, ErrorScope, Quad, Uniforms};
use crate::{Image, RenderError, SurfaceTarget};

const QUAD_SIZE: u64 = size_of::<Quad>() as u64;
/// Per image instance: target rectangle (x, y, width, height) and texture rectangle (u0, v0,
/// u1, v1).
const IMAGE_INSTANCE_SIZE: u64 = size_of::<[f32; 8]>() as u64;
const ATLAS_FORMATS: [wgpu::TextureFormat; 2] = [wgpu::TextureFormat::R8Unorm, wgpu::TextureFormat::Rgba8UnormSrgb];
/// Images and the badge: sRGB, alpha premultiplied in linear light.
const IMAGE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// Frames the GPU may lag behind before `draw` waits for the oldest: presentation paces
/// window targets, nothing paces offscreen ones.
const MAX_FRAMES_IN_FLIGHT: usize = 3;

pub(crate) struct WgpuBackend {
    gpu: Arc<Gpu>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    output: Output,
    width: u32,
    height: u32,
    /// Size to configure the output with at the next draw, so `resize` never waits for the
    /// GPU (it is often called from a UI thread).
    pending_size: Option<(u32, u32)>,
    pipelines: Pipelines,
    uniforms: wgpu::Buffer,
    globals_layout: wgpu::BindGroupLayout,
    image_layout: wgpu::BindGroupLayout,
    globals: wgpu::BindGroup,
    backgrounds: wgpu::Texture,
    atlases: [wgpu::Texture; 2],
    rows: wgpu::Buffer,
    row_capacity: u32,
    misc: GrowingBuffer,
    image_rects: GrowingBuffer,
    /// Uploaded images (shared with the other renderers through [`Gpu`]).
    images: FxHashMap<u64, ImageEntry>,
    sampler: wgpu::Sampler,
    /// Samplers for the background image, which has mipmaps: clamped, and repeating.
    background_samplers: [wgpu::Sampler; 2],
    /// Bind group of the background image, for its id and whether it repeats.
    background: Option<(u64, bool, wgpu::BindGroup)>,
    /// Bound when there is no background image: one transparent texel.
    no_background: wgpu::BindGroup,
    badge: Option<wgpu::BindGroup>,
    max_texture_size: u32,
    /// Persistent upload memory for everything a frame writes.
    staging: Staging,
    /// Commands of the frame being built: uploads, then the draw.
    encoder: Option<wgpu::CommandEncoder>,
    in_flight: VecDeque<wgpu::SubmissionIndex>,
    /// GPU buffers and textures created, besides staging buffers.
    allocations: u64,
    image_rects_scratch: Vec<[f32; 8]>,
    #[cfg(test)]
    break_next_frame: bool,
    #[cfg(target_os = "macos")]
    present_trace: Option<super::PresentTrace>,
}



impl WgpuBackend {
    pub fn new(target: SurfaceTarget, width: u32, height: u32) -> Result<Self, RenderError> {
        let (gpu, surface) = Gpu::for_target(&target)?;
        let (device, queue) = (gpu.device.clone(), gpu.queue.clone());
        let max_texture_size = gpu.max_texture_size;
        let (width, height) = (width.min(max_texture_size), height.min(max_texture_size));
        let output = Output::new(&target, surface, &gpu, width, height)?;

        let (globals_layout, image_layout) = pipelines::bind_group_layouts(&device);
        let pipelines = Pipelines::new(&device, &globals_layout, &image_layout, output.view_format());
        let uniforms = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("kukka uniforms"),
            contents: bytemuck::bytes_of(&Uniforms::default()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let backgrounds = texture(&device, "kukka backgrounds", [1, 1], wgpu::TextureFormat::Rgba8UnormSrgb, wgpu::TextureUsages::empty());
        let atlases = ATLAS_FORMATS.map(|format| {
            texture(&device, "kukka atlas", [1, 1], format, wgpu::TextureUsages::COPY_SRC)
        });
        let globals = globals_bind_group(&device, &globals_layout, &uniforms, &backgrounds, &atlases);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("kukka image"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let background_samplers = [wgpu::AddressMode::ClampToEdge, wgpu::AddressMode::Repeat].map(|address_mode| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("kukka background image"),
                address_mode_u: address_mode,
                address_mode_v: address_mode,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            })
        });
        let transparent = texture(&device, "kukka no background image", [1, 1], IMAGE_FORMAT, wgpu::TextureUsages::empty());
        queue.write_texture(
            transparent.as_image_copy(),
            &[0; 4],
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: None },
            wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        );
        let no_background = image_bind_group(&device, &image_layout, &transparent, &background_samplers[0]);
        Ok(Self {
            gpu,
            pending_size: None,
            rows: vertex_buffer(&device, "kukka rows", QUAD_SIZE),
            misc: GrowingBuffer::new(&device, "kukka overlay quads"),
            image_rects: GrowingBuffer::new(&device, "kukka image rects"),
            device,
            queue,
            output,
            width,
            height,
            pipelines,
            uniforms,
            globals_layout,
            image_layout,
            globals,
            backgrounds,
            atlases,
            row_capacity: 0,
            images: FxHashMap::default(),
            sampler,
            background_samplers,
            background: None,
            no_background,
            badge: None,
            max_texture_size,
            staging: Staging::new(),
            encoder: None,
            in_flight: VecDeque::new(),
            // Uniforms, backgrounds, two atlases, rows, two growing buffers and the transparent
            // texel.
            allocations: 8,
            image_rects_scratch: Vec::new(),
            #[cfg(test)]
            break_next_frame: false,
            #[cfg(target_os = "macos")]
            present_trace: None,
        })
    }

    /// Submits the frame's commands (uploads, and the draw with `present` if there is one),
    /// then recycles the staging memory and keeps the GPU at most a few frames behind.
    fn submit(&mut self, encoder: wgpu::CommandEncoder, present: Option<Present>) -> Result<(), RenderError> {
        self.staging.finish();
        let _queue = self.gpu.lock_queue();
        let submission = self.queue.submit([encoder.finish()]);
        if let Some(present) = present {
            self.output.present(&self.queue, present);
        }
        #[cfg(target_os = "linux")]
        if let Output::Dmabuf(exporter) = &mut self.output {
            exporter.finish(&self.device, submission.clone());
        }
        self.staging.recall();
        self.in_flight.push_back(submission);
        if self.in_flight.len() > MAX_FRAMES_IN_FLIGHT
            && let Some(oldest) = self.in_flight.pop_front()
        {
            self.device
                .poll(wgpu::PollType::Wait { submission_index: Some(oldest), timeout: None })
                .map_err(|e| RenderError::Device(e.to_string()))?;
        }
        Ok(())
    }

    fn rebind(&mut self) {
        self.globals = globals_bind_group(&self.device, &self.globals_layout, &self.uniforms, &self.backgrounds, &self.atlases);
    }

}

impl Backend for WgpuBackend {
    fn max_texture_size(&self) -> u32 {
        self.max_texture_size
    }

    fn error_scope(&self) -> ErrorScope {
        let scopes = [wgpu::ErrorFilter::OutOfMemory, wgpu::ErrorFilter::Validation, wgpu::ErrorFilter::Internal]
            .map(|filter| self.device.push_error_scope(filter));
        ErrorScope(Box::new(move || {
            // Innermost first. The futures are ready: native wgpu validates as it goes.
            scopes.into_iter().rev().filter_map(|scope| pollster::block_on(scope.pop())).map(|error| error.to_string()).next()
        }))
    }

    fn device_lost(&self) -> bool {
        self.gpu.is_lost()
    }

    #[cfg(target_os = "macos")]
    fn trace_next_present(&mut self, trace: super::PresentTrace) {
        self.present_trace = Some(trace);
    }

    #[cfg(test)]
    fn break_next_frame(&mut self) {
        self.break_next_frame = true;
    }

    #[cfg(test)]
    fn lose_device(&mut self) {
        self.device.destroy();
        // The lost callback runs from a poll once the queue is empty.
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
    }

    fn gpu_allocations(&self) -> u64 {
        self.allocations + self.staging.created
    }

    fn resize(&mut self, width: u32, height: u32) {
        let size = (width.min(self.max_texture_size), height.min(self.max_texture_size));
        self.pending_size = (size != (self.width, self.height)).then_some(size);
    }

    fn resize_atlas(&mut self, kind: AtlasKind, size: u32) {
        let old = &self.atlases[kind as usize];
        let new = texture(&self.device, "kukka atlas", [size, size], ATLAS_FORMATS[kind as usize], wgpu::TextureUsages::COPY_SRC);
        self.allocations += 1;
        let copy = wgpu::Extent3d {
            width: old.width().min(size),
            height: old.height().min(size),
            depth_or_array_layers: 1,
        };
        // In the frame's commands, after the glyphs uploaded into the old atlas so far.
        frame_encoder(&mut self.encoder, &self.device).copy_texture_to_texture(old.as_image_copy(), new.as_image_copy(), copy);
        self.atlases[kind as usize] = new;
        self.rebind();
    }

    fn upload_atlas(&mut self, kind: AtlasKind, origin: [u32; 2], size: [u32; 2], data: &[u8]) {
        let bpp = if kind == AtlasKind::Alpha { 1 } else { 4 };
        let encoder = frame_encoder(&mut self.encoder, &self.device);
        self.staging.write_texture(&self.device, encoder, &self.atlases[kind as usize], origin, size, bpp, data);
    }

    fn resize_grid(&mut self, cols: u16, rows: u16, row_capacity: u32) {
        self.allocations += 2;
        self.backgrounds = texture(
            &self.device,
            "kukka backgrounds",
            [cols as u32, rows as u32],
            wgpu::TextureFormat::Rgba8UnormSrgb,
            wgpu::TextureUsages::empty(),
        );
        self.row_capacity = row_capacity;
        self.rows = vertex_buffer(&self.device, "kukka rows", rows as u64 * row_capacity as u64 * QUAD_SIZE);
        self.rebind();
    }

    fn upload_backgrounds(&mut self, row: u16, colors: &[[u8; 4]]) {
        let encoder = frame_encoder(&mut self.encoder, &self.device);
        let size = [colors.len() as u32, 1];
        self.staging.write_texture(&self.device, encoder, &self.backgrounds, [0, row as u32], size, 4, bytemuck::cast_slice(colors));
    }

    fn upload_row(&mut self, row: u16, quads: &[Quad]) {
        let quads = &quads[..quads.len().min(self.row_capacity as usize)];
        let offset = row as u64 * self.row_capacity as u64 * QUAD_SIZE;
        let encoder = frame_encoder(&mut self.encoder, &self.device);
        self.staging.write_buffer(&self.device, encoder, &self.rows, offset, &[bytemuck::cast_slice(quads)]);
    }

    fn upload_image(&mut self, image: &ImageData, mipmapped: bool) {
        self.add_image(image, mipmapped);
    }

    fn remove_image(&mut self, id: u64) {
        self.images.remove(&id);
        if self.background.as_ref().is_some_and(|&(background, ..)| background == id) {
            self.background = None;
        }
    }

    fn image_size(&self, id: u64) -> Option<[u32; 2]> {
        self.images.get(&id).map(|entry| entry.image.size)
    }

    fn set_badge(&mut self, badge: Option<([u32; 2], &[u8])>) {
        self.badge = badge.map(|(size, rgba)| {
            let texture = self.create_image("kukka badge", size, size[0], rgba, false);
            image_bind_group(&self.device, &self.image_layout, &texture, &self.sampler)
        });
    }

    fn draw(&mut self, list: &DrawList<'_>) -> Result<(), RenderError> {
        if let Some((width, height)) = self.pending_size.take() {
            self.output.resize(&self.gpu, width, height);
            (self.width, self.height) = (width, height);
        }
        let badge = self.upload_frame(list);
        self.update_background(list);
        // Waiting for a drawable happens outside the queue lock, so other panes keep going.
        let mut encoder = self.encoder.take().expect("created by the uploads");
        #[cfg(test)]
        if std::mem::take(&mut self.break_next_frame) {
            // The uniform buffer cannot be a copy source.
            encoder.copy_buffer_to_buffer(&self.uniforms, 0, &self.rows, 0, 4);
        }
        #[cfg_attr(not(target_os = "macos"), allow(unused_mut, reason = "a presentation trace goes with drawables"))]
        let Some(mut target) = self.output.acquire(&self.gpu, list.uniforms.padding_color)? else {
            // Nothing to draw into (occluded, or no drawable freed up); the uploads still go out.
            return self.submit(encoder, None);
        };
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("kukka grid"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            self.record(&mut pass, list, badge);
        }
        #[cfg(target_os = "macos")]
        if let Some(Present::Drawable(_, trace)) = &mut target.present {
            *trace = self.present_trace.take();
        }
        self.submit(encoder, target.present)
    }

    fn read_pixels(&mut self) -> Result<Image, RenderError> {
        let Output::Offscreen(texture) = &self.output else {
            return Err(RenderError::WrongTarget("offscreen"));
        };
        let (width, height) = (texture.width(), texture.height());
        let row_bytes = width * 4;
        let padded = row_bytes.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        self.allocations += 1;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kukka readback"),
            size: padded as u64 * height as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: None },
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        let queue = self.gpu.lock_queue();
        self.queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| RenderError::Device(e.to_string()))?;
        drop(queue);
        let mapped = slice.get_mapped_range().map_err(|e| RenderError::Device(e.to_string()))?;
        let mut rgba = Vec::with_capacity((row_bytes * height) as usize);
        for row in mapped.chunks(padded as usize).take(height as usize) {
            rgba.extend_from_slice(&row[..row_bytes as usize]);
        }
        drop(mapped);
        buffer.unmap();
        kukka_text::unpremultiply(&mut rgba);
        Ok(Image { width, height, rgba })
    }

    #[cfg(target_os = "linux")]
    fn dmabuf(&mut self) -> Option<crate::DmabufFrame> {
        match &mut self.output {
            Output::Dmabuf(exporter) => exporter.current(),
            _ => None,
        }
    }

    #[cfg(target_os = "linux")]
    fn release_dmabuf(&mut self, id: u64) {
        if let Output::Dmabuf(exporter) = &mut self.output {
            exporter.release(id);
        }
    }
}
