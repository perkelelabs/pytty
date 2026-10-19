//! Render pipelines, bind group layouts and bind groups.

use super::{IMAGE_INSTANCE_SIZE, QUAD_SIZE};

/// The bind group layouts: the globals (uniforms, cell backgrounds, glyph atlases), and an
/// image with its sampler (inline images, the badge, the background image).
pub(super) fn bind_group_layouts(device: &wgpu::Device) -> (wgpu::BindGroupLayout, wgpu::BindGroupLayout) {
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
    (globals_layout, image_layout)
}

pub(super) struct Pipelines {
    pub background: wgpu::RenderPipeline,
    /// The default background everywhere, for images under non-default cell backgrounds...
    pub default_background: wgpu::RenderPipeline,
    /// ...which this draws over them.
    pub cell_background: wgpu::RenderPipeline,
    pub quad: wgpu::RenderPipeline,
    pub image: wgpu::RenderPipeline,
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
            wgpu::BindGroupEntry { binding: 0, resource: uniforms.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&bg) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&alpha) },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&color) },
        ],
    })
}

impl Pipelines {
    pub fn new(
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
