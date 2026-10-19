//! The wgpu implementation of [`Backend`].

#[cfg(target_os = "linux")]
mod dmabuf;
mod output;

use std::mem::size_of;

use kukka_frame::ImageData;
use output::Output;
use rustc_hash::FxHashMap;
use wgpu::util::DeviceExt;

use super::{AtlasKind, Backend, DrawList, Quad, Uniforms};
use crate::{Image, RenderError, SurfaceTarget};

const QUAD_SIZE: u64 = size_of::<Quad>() as u64;
const IMAGE_RECT_SIZE: u64 = size_of::<[f32; 4]>() as u64;
const ATLAS_FORMATS: [wgpu::TextureFormat; 2] = [wgpu::TextureFormat::R8Unorm, wgpu::TextureFormat::Rgba8UnormSrgb];

pub(crate) struct WgpuBackend {
    device: wgpu::Device,
    queue: wgpu::Queue,
    output: Output,
    width: u32,
    height: u32,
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
    images: FxHashMap<u64, wgpu::BindGroup>,
    sampler: wgpu::Sampler,
    max_texture_size: u32,
}

struct Pipelines {
    background: wgpu::RenderPipeline,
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

    fn write(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, data: &[u8]) {
        if data.len() as u64 > self.buffer.size() {
            self.buffer = vertex_buffer(device, self.label, (data.len() as u64).next_power_of_two());
        }
        if !data.is_empty() {
            queue.write_buffer(&self.buffer, 0, data);
        }
    }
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

fn write_texture(queue: &wgpu::Queue, texture: &wgpu::Texture, origin: [u32; 2], size: [u32; 2], bpp: u32, data: &[u8]) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d { x: origin[0], y: origin[1], z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        data,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size[0] * bpp), rows_per_image: None },
        wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
    );
}

fn backends_for(target: &SurfaceTarget) -> wgpu::Backends {
    match target {
        #[cfg(target_os = "macos")]
        SurfaceTarget::MetalLayer(_) => wgpu::Backends::METAL,
        #[cfg(windows)]
        SurfaceTarget::Windows(_) => wgpu::Backends::DX12,
        #[cfg(target_os = "linux")]
        SurfaceTarget::Dmabuf => wgpu::Backends::VULKAN,
        SurfaceTarget::Offscreen => wgpu::Backends::PRIMARY | wgpu::Backends::GL,
    }
}

impl WgpuBackend {
    pub fn new(target: SurfaceTarget, width: u32, height: u32) -> Result<Self, RenderError> {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = backends_for(&target);
        let instance = wgpu::Instance::new(desc.with_env());
        let surface = output::create_surface(&instance, &target)?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            force_fallback_adapter: false,
            compatible_surface: surface.as_ref(),
            apply_limit_buckets: false,
        }))
        .map_err(|e| RenderError::Adapter(e.to_string()))?;
        let info = adapter.get_info();
        log::debug!("GPU adapter: {} ({:?})", info.name, info.backend);
        let limits = wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits());
        let max_texture_size = limits.max_texture_dimension_2d;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("kukka"),
            required_features: wgpu::Features::empty(),
            required_limits: limits,
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            trace: wgpu::Trace::Off,
        }))
        .map_err(|e| RenderError::Device(e.to_string()))?;
        let (width, height) = (width.min(max_texture_size), height.min(max_texture_size));
        let output = Output::new(&target, surface, &adapter, &device, width, height)?;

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
        Ok(Self {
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
            max_texture_size,
        })
    }

    fn rebind(&mut self) {
        self.globals = globals_bind_group(&self.device, &self.globals_layout, &self.uniforms, &self.backgrounds, &self.atlases);
    }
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
        const IMAGE_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![0 => Float32x4];
        let instanced = |stride: u64, attributes: &'static [wgpu::VertexAttribute]| wgpu::VertexBufferLayout {
            array_stride: stride,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes,
        };
        Self {
            background: pipeline(
                "kukka background",
                &grid_layout,
                "vs_background",
                "fs_background",
                &[],
                wgpu::PrimitiveTopology::TriangleList,
                wgpu::BlendState::REPLACE,
            ),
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
                &[Some(instanced(IMAGE_RECT_SIZE, &IMAGE_ATTRIBUTES))],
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

    fn resize(&mut self, width: u32, height: u32) {
        let (width, height) = (width.min(self.max_texture_size), height.min(self.max_texture_size));
        if (width, height) != (self.width, self.height) {
            self.width = width;
            self.height = height;
            self.output.resize(&self.device, width, height);
        }
    }

    fn resize_atlas(&mut self, kind: AtlasKind, size: u32) {
        let old = &self.atlases[kind as usize];
        let new = texture(&self.device, "kukka atlas", [size, size], ATLAS_FORMATS[kind as usize], wgpu::TextureUsages::COPY_SRC);
        let copy = wgpu::Extent3d {
            width: old.width().min(size),
            height: old.height().min(size),
            depth_or_array_layers: 1,
        };
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_texture(old.as_image_copy(), new.as_image_copy(), copy);
        self.queue.submit([encoder.finish()]);
        self.atlases[kind as usize] = new;
        self.rebind();
    }

    fn upload_atlas(&mut self, kind: AtlasKind, origin: [u32; 2], size: [u32; 2], data: &[u8]) {
        let bpp = if kind == AtlasKind::Alpha { 1 } else { 4 };
        write_texture(&self.queue, &self.atlases[kind as usize], origin, size, bpp, data);
    }

    fn resize_grid(&mut self, cols: u16, rows: u16, row_capacity: u32) {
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
        if !colors.is_empty() {
            write_texture(&self.queue, &self.backgrounds, [0, row as u32], [colors.len() as u32, 1], 4, bytemuck::cast_slice(colors));
        }
    }

    fn upload_row(&mut self, row: u16, quads: &[Quad]) {
        let quads = &quads[..quads.len().min(self.row_capacity as usize)];
        if !quads.is_empty() {
            let offset = row as u64 * self.row_capacity as u64 * QUAD_SIZE;
            self.queue.write_buffer(&self.rows, offset, bytemuck::cast_slice(quads));
        }
    }

    fn upload_image(&mut self, image: &ImageData) {
        let (w, h) = (image.width.min(self.max_texture_size), image.height.min(self.max_texture_size));
        if w == 0 || h == 0 || image.rgba.len() < (image.width * image.height * 4) as usize {
            log::warn!("ignoring malformed image {}", image.id);
            return;
        }
        let texture = texture(&self.device, "kukka image", [w, h], wgpu::TextureFormat::Rgba8UnormSrgb, wgpu::TextureUsages::empty());
        self.queue.write_texture(
            texture.as_image_copy(),
            &image.rgba,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(image.width * 4), rows_per_image: None },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("kukka image"),
            layout: &self.image_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        });
        self.images.insert(image.id, bind_group);
    }

    fn remove_image(&mut self, id: u64) {
        self.images.remove(&id);
    }

    fn draw(&mut self, list: &DrawList<'_>) -> Result<(), RenderError> {
        let Some(target) = self.output.acquire(&self.device, list.translucent)? else {
            return Ok(());
        };
        self.queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&list.uniforms));
        let misc: Vec<Quad> = list.under.iter().chain(list.over).copied().collect();
        self.misc.write(&self.device, &self.queue, bytemuck::cast_slice(&misc));
        let rects: Vec<[f32; 4]> = list
            .images_below
            .iter()
            .chain(list.images_above)
            .map(|d| [d.pos[0], d.pos[1], d.size[0], d.size[1]])
            .collect();
        self.image_rects.write(&self.device, &self.queue, bytemuck::cast_slice(&rects));

        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("kukka frame") });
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
            pass.set_pipeline(&self.pipelines.background);
            pass.draw(0..3, 0..1);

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
                    if let Some(bind_group) = self.images.get(&draw.id) {
                        pass.set_bind_group(1, bind_group, &[]);
                        pass.draw(0..4, i as u32..i as u32 + 1);
                    }
                }
                pass.set_scissor_rect(0, 0, self.width, self.height);
            };
            let below = list.images_below.len();
            images(&mut pass, 0..below, list.images_below);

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

            images(&mut pass, below..below + list.images_above.len(), list.images_above);

            let over = list.over.len() as u32;
            if over > 0 {
                pass.set_pipeline(&self.pipelines.quad);
                pass.set_vertex_buffer(0, self.misc.buffer.slice(..));
                pass.draw(0..4, under..under + over);
            }
        }
        let submission = self.queue.submit([encoder.finish()]);
        if let Some(texture) = target.present {
            self.queue.present(texture);
        }
        #[cfg(target_os = "linux")]
        if let Output::Dmabuf(exporter) = &mut self.output {
            exporter.finish(&self.device, submission);
        }
        #[cfg(not(target_os = "linux"))]
        let _ = submission;
        Ok(())
    }

    fn read_pixels(&mut self) -> Result<Image, RenderError> {
        let Output::Offscreen(texture) = &self.output else {
            return Err(RenderError::WrongTarget("offscreen"));
        };
        let (width, height) = (texture.width(), texture.height());
        let row_bytes = width * 4;
        let padded = row_bytes.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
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
        self.queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| RenderError::Device(e.to_string()))?;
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
    fn dmabuf(&self) -> Option<crate::DmabufFrame> {
        match &self.output {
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
