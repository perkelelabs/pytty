//! What every renderer on a device shares: bind group layouts, samplers, the transparent
//! texel bound without a background image, and the render pipelines per output format. Shader
//! compilation is most of a renderer's creation cost (on Metal, one MSL compile per stage per
//! pipeline; a cold system shader cache makes that hundreds of milliseconds), so it happens
//! once per process, and the pipelines few frames need (images, images under cell
//! backgrounds) only when first drawn, or by [`crate::warm_up`].

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use super::resources::texture;
use super::{IMAGE_FORMAT, IMAGE_INSTANCE_SIZE, QUAD_SIZE};

pub(super) struct DeviceResources {
    /// The globals: uniforms, cell backgrounds, glyph atlases.
    pub globals_layout: wgpu::BindGroupLayout,
    /// An image with its sampler: inline images, the badge, the background image.
    pub image_layout: wgpu::BindGroupLayout,
    pub sampler: wgpu::Sampler,
    /// For the background image, which has mipmaps: clamped, and repeating.
    pub background_samplers: [wgpu::Sampler; 2],
    /// Bound when there is no background image: one transparent texel.
    pub no_background: wgpu::BindGroup,
    module: wgpu::ShaderModule,
    grid_layout: wgpu::PipelineLayout,
    images_layout: wgpu::PipelineLayout,
    pipelines: Mutex<Vec<Arc<Pipelines>>>,
}

impl DeviceResources {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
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
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("kukka image"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let background_samplers =
            [wgpu::AddressMode::ClampToEdge, wgpu::AddressMode::Repeat].map(|address_mode| {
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
        let transparent = texture(
            device,
            "kukka no background image",
            [1, 1],
            IMAGE_FORMAT,
            wgpu::TextureUsages::empty(),
        );
        queue.write_texture(
            transparent.as_image_copy(),
            &[0; 4],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let no_background =
            image_bind_group(device, &image_layout, &transparent, &background_samplers[0]);
        let module = device.create_shader_module(wgpu::include_wgsl!("shader.wgsl"));
        let grid_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("kukka grid"),
            bind_group_layouts: &[Some(&globals_layout)],
            immediate_size: 0,
        });
        let images_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("kukka images"),
            bind_group_layouts: &[Some(&globals_layout), Some(&image_layout)],
            immediate_size: 0,
        });
        Self {
            globals_layout,
            image_layout,
            sampler,
            background_samplers,
            no_background,
            module,
            grid_layout,
            images_layout,
            pipelines: Mutex::new(Vec::new()),
        }
    }

    /// The pipelines rendering to `format`, compiled on first use. Renderers asking while
    /// another thread compiles them wait for it.
    pub fn pipelines(&self, device: &wgpu::Device, format: wgpu::TextureFormat) -> Arc<Pipelines> {
        let mut pipelines = self
            .pipelines
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = pipelines.iter().find(|p| p.factory.format == format) {
            return found.clone();
        }
        let started = std::time::Instant::now();
        let factory = Factory {
            device: device.clone(),
            module: self.module.clone(),
            grid_layout: self.grid_layout.clone(),
            images_layout: self.images_layout.clone(),
            format,
        };
        let created = Arc::new(Pipelines {
            background: factory.background("kukka background", "fs_background"),
            quad: factory.instanced(
                "kukka quads",
                &factory.grid_layout,
                ("vs_quad", "fs_quad"),
                (QUAD_SIZE, &QUAD_ATTRIBUTES),
            ),
            rare: OnceLock::new(),
            factory,
        });
        log::debug!(
            "pipelines for {format:?} compiled in {:.1?}",
            started.elapsed()
        );
        pipelines.push(created.clone());
        created
    }
}

pub(super) fn image_bind_group(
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
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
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

pub(super) fn globals_bind_group(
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
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniforms.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&bg),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&alpha),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&color),
            },
        ],
    })
}

const QUAD_ATTRIBUTES: [wgpu::VertexAttribute; 6] = wgpu::vertex_attr_array![
    0 => Sint16x2, 1 => Uint16x2, 2 => Uint16x2, 3 => Unorm8x4, 4 => Unorm8x4, 5 => Uint32
];
const IMAGE_ATTRIBUTES: [wgpu::VertexAttribute; 2] =
    wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4];

/// The pipelines of one output format: backgrounds and quads every frame draws, compiled
/// with them, and the rest on first use.
pub(super) struct Pipelines {
    factory: Factory,
    pub background: wgpu::RenderPipeline,
    pub quad: wgpu::RenderPipeline,
    rare: OnceLock<RarePipelines>,
}

struct RarePipelines {
    /// The default background everywhere, for images under non-default cell backgrounds...
    default_background: wgpu::RenderPipeline,
    /// ...which this draws over them.
    cell_background: wgpu::RenderPipeline,
    image: wgpu::RenderPipeline,
}

impl Pipelines {
    pub fn default_background(&self) -> &wgpu::RenderPipeline {
        &self.rare().default_background
    }

    pub fn cell_background(&self) -> &wgpu::RenderPipeline {
        &self.rare().cell_background
    }

    pub fn image(&self) -> &wgpu::RenderPipeline {
        &self.rare().image
    }

    /// Compiles the pipelines that are otherwise compiled on first use.
    pub fn compile_all(&self) {
        self.rare();
    }

    fn rare(&self) -> &RarePipelines {
        self.rare.get_or_init(|| {
            let f = &self.factory;
            RarePipelines {
                default_background: f
                    .background("kukka default background", "fs_default_background"),
                cell_background: f.background("kukka cell backgrounds", "fs_cell_background"),
                image: f.instanced(
                    "kukka images",
                    &f.images_layout,
                    ("vs_image", "fs_image"),
                    (IMAGE_INSTANCE_SIZE, &IMAGE_ATTRIBUTES),
                ),
            }
        })
    }
}

/// What creating a pipeline for one format takes.
struct Factory {
    device: wgpu::Device,
    module: wgpu::ShaderModule,
    grid_layout: wgpu::PipelineLayout,
    images_layout: wgpu::PipelineLayout,
    format: wgpu::TextureFormat,
}

impl Factory {
    fn pipeline(
        &self,
        label: &str,
        layout: &wgpu::PipelineLayout,
        (vs, fs): (&str, &str),
        buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
        topology: wgpu::PrimitiveTopology,
        blend: wgpu::BlendState,
    ) -> wgpu::RenderPipeline {
        self.device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: &self.module,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: wgpu::PrimitiveState {
                    topology,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &self.module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: self.format,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
    }

    /// A full-screen triangle; backgrounds sample the background image, bound like an
    /// inline image.
    fn background(&self, label: &str, fs: &str) -> wgpu::RenderPipeline {
        let topology = wgpu::PrimitiveTopology::TriangleList;
        self.pipeline(
            label,
            &self.images_layout,
            ("vs_background", fs),
            &[],
            topology,
            wgpu::BlendState::REPLACE,
        )
    }

    /// Instanced quads: one instance of `stride` bytes per rectangle.
    fn instanced(
        &self,
        label: &str,
        layout: &wgpu::PipelineLayout,
        stages: (&str, &str),
        (stride, attributes): (u64, &'static [wgpu::VertexAttribute]),
    ) -> wgpu::RenderPipeline {
        let buffer = wgpu::VertexBufferLayout {
            array_stride: stride,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes,
        };
        let topology = wgpu::PrimitiveTopology::TriangleStrip;
        self.pipeline(
            label,
            layout,
            stages,
            &[Some(buffer)],
            topology,
            wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
        )
    }
}
