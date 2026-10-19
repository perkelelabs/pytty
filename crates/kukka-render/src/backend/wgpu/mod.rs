//! The wgpu implementation of [`Backend`].

#[cfg(target_os = "linux")]
mod dmabuf;
mod gpu;
#[cfg(target_os = "macos")]
mod metal;
mod mipmap;
mod output;
mod staging;

use std::collections::VecDeque;
use std::mem::size_of;
use std::sync::Arc;

use kukka_frame::ImageData;
use gpu::{Gpu, GpuImage};
use output::{Output, Present};
use rustc_hash::FxHashMap;
use staging::Staging;
use wgpu::util::DeviceExt;

use super::{AtlasKind, Backend, DrawList, Quad, Uniforms};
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
}

struct ImageEntry {
    image: Arc<GpuImage>,
    bind_group: wgpu::BindGroup,
}

struct Pipelines {
    background: wgpu::RenderPipeline,
    /// The default background everywhere, for images under non-default cell backgrounds...
    default_background: wgpu::RenderPipeline,
    /// ...which this draws over them.
    cell_background: wgpu::RenderPipeline,
    quad: wgpu::RenderPipeline,
    image: wgpu::RenderPipeline,
}

/// A vertex buffer rewritten every frame, grown by doubling.
struct GrowingBuffer {
    label: &'static str,
    buffer: wgpu::Buffer,
}

impl GrowingBuffer {
    fn new(device: &wgpu::Device, label: &'static str) -> Self {
        Self { label, buffer: vertex_buffer(device, label, 4096) }
    }

    /// Writes `parts` back to back from the start of the buffer. Returns whether the buffer
    /// had to grow.
    fn write(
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
fn frame_encoder<'a>(slot: &'a mut Option<wgpu::CommandEncoder>, device: &wgpu::Device) -> &'a mut wgpu::CommandEncoder {
    slot.get_or_insert_with(|| device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("kukka frame") }))
}

fn vertex_buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(QUAD_SIZE),
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn texture(
    device: &wgpu::Device,
    label: &str,
    size: [u32; 2],
    format: wgpu::TextureFormat,
    extra: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: size[0].max(1), height: size[1].max(1), depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | extra,
        view_formats: &[],
    })
}


impl WgpuBackend {
    pub fn new(target: SurfaceTarget, width: u32, height: u32) -> Result<Self, RenderError> {
        let (gpu, surface) = Gpu::for_target(&target)?;
        let (device, queue) = (gpu.device.clone(), gpu.queue.clone());
        let max_texture_size = gpu.max_texture_size;
        let (width, height) = (width.min(max_texture_size), height.min(max_texture_size));
        let output = Output::new(&target, surface, &gpu, width, height)?;

        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("kukka globals"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture_entry(1),
                texture_entry(2),
                texture_entry(3),
            ],
        });
        let image_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("kukka image"),
            entries: &[
                texture_entry(0),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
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

    /// A texture holding `rgba` (sRGB, straight alpha, rows of `row_pixels`), cropped to
    /// `size`, with mipmaps if asked for.
    fn create_image(&mut self, label: &str, size: [u32; 2], row_pixels: u32, rgba: &[u8], mipmapped: bool) -> wgpu::Texture {
        let levels = if mipmapped { u32::BITS - size[0].max(size[1]).max(1).leading_zeros() } else { 1 };
        let mut usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
        if levels > 1 {
            usage |= wgpu::TextureUsages::RENDER_ATTACHMENT;
        }
        let extent = wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 };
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
        let premultiplied = super::premultiply_linear(rgba);
        // A one-off upload: wgpu's own staging, freed afterwards, beats growing the ring.
        self.allocations += 2;
        self.queue.write_texture(
            texture.as_image_copy(),
            premultiplied.as_deref().unwrap_or(rgba),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row_pixels * 4), rows_per_image: None },
            extent,
        );
        if levels > 1 {
            // Submitted right away: another renderer may draw the shared image first.
            let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("kukka mipmaps") });
            self.gpu.mipmapper().generate(&self.device, &mut encoder, &texture);
            let _queue = self.gpu.lock_queue();
            self.queue.submit([encoder.finish()]);
        }
        texture
    }
}

fn image_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    texture: &wgpu::Texture,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("kukka image"),
        layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
        ],
    })
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn globals_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniforms: &wgpu::Buffer,
    backgrounds: &wgpu::Texture,
    atlases: &[wgpu::Texture; 2],
) -> wgpu::BindGroup {
    let view = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor::default());
    let (bg, alpha, color) = (view(backgrounds), view(&atlases[0]), view(&atlases[1]));
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("kukka globals"),
        layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: uniforms.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&bg) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&alpha) },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&color) },
        ],
    })
}

impl Pipelines {
    fn new(
        device: &wgpu::Device,
        globals: &wgpu::BindGroupLayout,
        image: &wgpu::BindGroupLayout,
        format: wgpu::TextureFormat,
    ) -> Self {
        let module = device.create_shader_module(wgpu::include_wgsl!("shader.wgsl"));
        let grid_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("kukka grid"),
            bind_group_layouts: &[Some(globals)],
            immediate_size: 0,
        });
        let image_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("kukka images"),
            bind_group_layouts: &[Some(globals), Some(image)],
            immediate_size: 0,
        });
        let pipeline = |label: &str,
                        layout: &wgpu::PipelineLayout,
                        vs: &str,
                        fs: &str,
                        buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
                        topology: wgpu::PrimitiveTopology,
                        blend: wgpu::BlendState| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: wgpu::PrimitiveState { topology, ..Default::default() },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format, blend: Some(blend), write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        const QUAD_ATTRIBUTES: [wgpu::VertexAttribute; 6] = wgpu::vertex_attr_array![
            0 => Sint16x2, 1 => Uint16x2, 2 => Uint16x2, 3 => Unorm8x4, 4 => Unorm8x4, 5 => Uint32
        ];
        const IMAGE_ATTRIBUTES: [wgpu::VertexAttribute; 2] = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4];
        let instanced = |stride: u64, attributes: &'static [wgpu::VertexAttribute]| wgpu::VertexBufferLayout {
            array_stride: stride,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes,
        };
        // Backgrounds sample the background image, bound like an inline image.
        let background = |label, fs| {
            pipeline(label, &image_layout, "vs_background", fs, &[], wgpu::PrimitiveTopology::TriangleList, wgpu::BlendState::REPLACE)
        };
        Self {
            background: background("kukka background", "fs_background"),
            default_background: background("kukka default background", "fs_default_background"),
            cell_background: background("kukka cell backgrounds", "fs_cell_background"),
            quad: pipeline(
                "kukka quads",
                &grid_layout,
                "vs_quad",
                "fs_quad",
                &[Some(instanced(QUAD_SIZE, &QUAD_ATTRIBUTES))],
                wgpu::PrimitiveTopology::TriangleStrip,
                wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            ),
            image: pipeline(
                "kukka images",
                &image_layout,
                "vs_image",
                "fs_image",
                &[Some(instanced(IMAGE_INSTANCE_SIZE, &IMAGE_ATTRIBUTES))],
                wgpu::PrimitiveTopology::TriangleStrip,
                wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            ),
        }
    }
}

impl Backend for WgpuBackend {
    fn max_texture_size(&self) -> u32 {
        self.max_texture_size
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
        let source = image.rgba.as_ptr() as usize;
        let shared = self
            .gpu
            .shared_image(image.id, source)
            .filter(|shared| !mipmapped || shared.texture.mip_level_count() > 1);
        let uploaded = match shared {
            Some(shared) => shared,
            None => {
                let size = [image.width.min(self.max_texture_size), image.height.min(self.max_texture_size)];
                let len = (image.width * image.height * 4) as usize;
                if size.contains(&0) || image.rgba.len() < len {
                    log::warn!("ignoring malformed image {}", image.id);
                    return;
                }
                let texture = self.create_image("kukka image", size, image.width, &image.rgba[..len], mipmapped);
                let shared = Arc::new(GpuImage { texture, size, source });
                self.gpu.share_image(image.id, &shared);
                shared
            }
        };
        let bind_group = image_bind_group(&self.device, &self.image_layout, &uploaded.texture, &self.sampler);
        if self.background.as_ref().is_some_and(|&(background, ..)| background == image.id) {
            self.background = None;
        }
        self.images.insert(image.id, ImageEntry { image: uploaded, bind_group });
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

    fn draw(&mut self, list: &DrawList<'_>, wait: bool) -> Result<bool, RenderError> {
        if let Some((width, height)) = self.pending_size.take() {
            self.output.resize(&self.gpu, width, height);
            (self.width, self.height) = (width, height);
        }
        let encoder = frame_encoder(&mut self.encoder, &self.device);
        self.staging.write_buffer(&self.device, encoder, &self.uniforms, 0, &[bytemuck::bytes_of(&list.uniforms)]);
        let (under, over) = (bytemuck::cast_slice(list.under), bytemuck::cast_slice(list.over));
        let mut grown = self.misc.write(&self.device, &mut self.staging, encoder, &[under, over]) as u64;
        let rects = &mut self.image_rects_scratch;
        rects.clear();
        rects.extend(list.images.iter().copied().flatten().map(|d| {
            // The source rectangle in texture coordinates, within the uploaded image.
            let [w, h] = self.images.get(&d.id).map_or([1, 1], |entry| entry.image.size).map(|v| v.max(1) as f32);
            let [x, y, sw, sh] = d.source.map_or([0.0, 0.0, w, h], |s| s.map(|v| v as f32));
            let (x0, y0) = (x.min(w), y.min(h));
            let (x1, y1) = ((x + sw).min(w), (y + sh).min(h));
            [d.pos[0], d.pos[1], d.size[0], d.size[1], x0 / w, y0 / h, x1 / w, y1 / h]
        }));
        // The badge goes last, all of its texture.
        let badge = list.badge.filter(|_| self.badge.is_some()).map(|[x, y, w, h]| {
            rects.push([x, y, w, h, 0.0, 0.0, 1.0, 1.0]);
            rects.len() as u32 - 1
        });
        grown += self.image_rects.write(&self.device, &mut self.staging, encoder, &[bytemuck::cast_slice(rects)]) as u64;
        self.allocations += grown;
        if let Some((id, repeat)) = list.background_image
            && self.background.as_ref().is_none_or(|&(bound, bound_repeat, _)| (bound, bound_repeat) != (id, repeat))
        {
            let sampler = &self.background_samplers[usize::from(repeat)];
            self.background = self
                .images
                .get(&id)
                .map(|entry| (id, repeat, image_bind_group(&self.device, &self.image_layout, &entry.image.texture, sampler)));
        }
        let background = match (list.background_image, &self.background) {
            (Some(_), Some((.., bind_group))) => bind_group,
            _ => &self.no_background,
        };

        // Waiting for a drawable happens outside the queue lock, so other panes keep going.
        let mut encoder = self.encoder.take().expect("created above");
        let Some(target) = self.output.acquire(&self.gpu, list.uniforms.padding_color, wait)? else {
            // Nothing to draw into (occluded, or no drawable free); the uploads still go out.
            self.submit(encoder, None)?;
            return Ok(false);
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
            pass.set_bind_group(0, &self.globals, &[]);
            pass.set_bind_group(1, background, &[]);

            // Images are clipped to the grid.
            let [ox, oy] = list.uniforms.grid_origin;
            let [cw, ch] = list.uniforms.cell_size;
            let [cols, rows] = list.uniforms.grid_size;
            let x0 = (ox.max(0.0) as u32).min(self.width);
            let y0 = (oy.max(0.0) as u32).min(self.height);
            let x1 = ((ox + cw * cols as f32) as u32).clamp(x0, self.width);
            let y1 = ((oy + ch * rows as f32) as u32).clamp(y0, self.height);
            let images = |pass: &mut wgpu::RenderPass<'_>, range: std::ops::Range<usize>, ids: &[super::ImageDraw]| {
                if ids.is_empty() || x1 == x0 || y1 == y0 {
                    return;
                }
                pass.set_scissor_rect(x0, y0, x1 - x0, y1 - y0);
                pass.set_pipeline(&self.pipelines.image);
                pass.set_vertex_buffer(0, self.image_rects.buffer.slice(..));
                for (i, draw) in range.zip(ids) {
                    if let Some(entry) = self.images.get(&draw.id) {
                        pass.set_bind_group(1, &entry.bind_group, &[]);
                        pass.draw(0..4, i as u32..i as u32 + 1);
                    }
                }
                pass.set_scissor_rect(0, 0, self.width, self.height);
            };
            let [below_backgrounds, below_text, above_text] = list.images;
            let (first, second) = (below_backgrounds.len(), below_backgrounds.len() + below_text.len());
            if below_backgrounds.is_empty() {
                pass.set_pipeline(&self.pipelines.background);
                pass.draw(0..3, 0..1);
            } else {
                // Default background, the images under cell backgrounds, then the
                // non-default cell backgrounds over them.
                pass.set_pipeline(&self.pipelines.default_background);
                pass.draw(0..3, 0..1);
                images(&mut pass, 0..first, below_backgrounds);
                pass.set_pipeline(&self.pipelines.cell_background);
                pass.set_bind_group(1, background, &[]);
                pass.draw(0..3, 0..1);
            }
            // Over the backgrounds anywhere in the pane, padding included.
            if let (Some(i), Some(bind_group)) = (badge, &self.badge) {
                pass.set_pipeline(&self.pipelines.image);
                pass.set_vertex_buffer(0, self.image_rects.buffer.slice(..));
                pass.set_bind_group(1, bind_group, &[]);
                pass.draw(0..4, i..i + 1);
            }
            images(&mut pass, first..second, below_text);

            pass.set_pipeline(&self.pipelines.quad);
            let under = list.under.len() as u32;
            if under > 0 {
                pass.set_vertex_buffer(0, self.misc.buffer.slice(..));
                pass.draw(0..4, 0..under);
            }
            if self.row_capacity > 0 {
                pass.set_vertex_buffer(0, self.rows.slice(..));
                for (row, &len) in list.row_lengths.iter().enumerate() {
                    let start = row as u32 * self.row_capacity;
                    let len = len.min(self.row_capacity);
                    if len > 0 {
                        pass.draw(0..4, start..start + len);
                    }
                }
            }

            images(&mut pass, second..second + above_text.len(), above_text);

            let over = list.over.len() as u32;
            if over > 0 {
                pass.set_pipeline(&self.pipelines.quad);
                pass.set_vertex_buffer(0, self.misc.buffer.slice(..));
                pass.draw(0..4, under..under + over);
            }
        }
        self.submit(encoder, target.present)?;
        Ok(true)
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
