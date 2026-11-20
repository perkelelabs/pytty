//! Linux: frames rendered into exportable Vulkan images and handed to GTK as dmabufs
//! (`GdkDmabufTextureBuilder`). wgpu 30 only imports dmabufs, so export is ours: a LINEAR
//! sRGB RGBA8 `VkImage` on dedicated `DMA_BUF` memory, wrapped with `texture_from_raw`.
//! Recipe proven on lavapipe, see docs/linux.md "Texture path findings". Which buffers exist
//! and which one is rendered into next is up to [`pool`].

mod pool;

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use ash::vk;
use wgpu::hal::api::Vulkan;

use super::output::FrameTarget;
use crate::{DMABUF_FOURCC, DMABUF_MODIFIER, DmabufFrame, RenderError};
use pool::Pool;

pub(super) const VIEW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// The memory layout [`DMABUF_FOURCC`] describes.
const VK_FORMAT: vk::Format = vk::Format::R8G8B8A8_SRGB;

struct Buffer {
    texture: wgpu::Texture,
    fd: OwnedFd,
    offset: u32,
    stride: u32,
}

pub(super) struct Exporter {
    device: wgpu::Device,
    pool: Pool<Buffer>,
}

impl Exporter {
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Result<Self, RenderError> {
        // Fail early (and let the frontend fall back to offscreen) if export is unsupported.
        let first = create(device, width, height)?;
        Ok(Self {
            device: device.clone(),
            pool: Pool::new(width, height, first),
        })
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.pool.resize(width, height);
    }

    pub fn acquire(&mut self) -> Result<FrameTarget, RenderError> {
        let slot = self
            .pool
            .acquire(|width, height| create(&self.device, width, height))?;
        Ok(FrameTarget {
            view: slot
                .buffer
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default()),
            present: None,
        })
    }

    /// Waits for the frame's GPU work so GTK reads finished pixels (no implicit sync on the
    /// exported memory), then makes it current.
    pub fn finish(&mut self, device: &wgpu::Device, submission: wgpu::SubmissionIndex) {
        let wait = wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: None,
        };
        if let Err(err) = device.poll(wait) {
            log::warn!("waiting for the GPU failed: {err}");
        }
        self.pool.finish();
    }

    /// The last finished frame, now held by the caller until [`release`](Self::release).
    pub fn current(&mut self) -> Option<DmabufFrame> {
        let slot = self.pool.current()?;
        Some(DmabufFrame {
            id: slot.id,
            fd: slot.buffer.fd.as_raw_fd(),
            fourcc: DMABUF_FOURCC,
            modifier: DMABUF_MODIFIER,
            offset: slot.buffer.offset,
            stride: slot.buffer.stride,
            width: slot.width,
            height: slot.height,
        })
    }

    pub fn release(&mut self, id: u64) {
        self.pool.release(id);
    }

    /// Lets go of the buffers a burst grew: keeps the ones GTK holds, the current frame and a
    /// spare for the next one.
    pub fn trim(&mut self) {
        self.pool.trim();
    }

    /// Bytes of the buffers that exist.
    pub fn bytes(&self) -> u64 {
        self.pool.bytes()
    }
}

fn create(device: &wgpu::Device, width: u32, height: u32) -> Result<Buffer, RenderError> {
    let failed =
        |what: &str, err: vk::Result| RenderError::Surface(format!("dmabuf export: {what}: {err}"));
    // SAFETY: plain Vulkan object creation on wgpu's device; the image is wrapped right away
    // and from then on owned (with its memory) by wgpu.
    unsafe {
        let hal = device
            .as_hal::<Vulkan>()
            .ok_or_else(|| RenderError::Surface("dmabuf export needs Vulkan".into()))?;
        let raw = hal.raw_device();
        let instance = hal.shared_instance().raw_instance();
        let physical = hal.raw_physical_device();
        let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC;

        let mut external_info = vk::PhysicalDeviceExternalImageFormatInfo::default()
            .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let format_info = vk::PhysicalDeviceImageFormatInfo2::default()
            .format(VK_FORMAT)
            .ty(vk::ImageType::TYPE_2D)
            .tiling(vk::ImageTiling::LINEAR)
            .usage(usage)
            .push_next(&mut external_info);
        let mut external_props = vk::ExternalImageFormatProperties::default();
        let mut props = vk::ImageFormatProperties2::default().push_next(&mut external_props);
        instance
            .get_physical_device_image_format_properties2(physical, &format_info, &mut props)
            .map_err(|e| failed("format query", e))?;
        if !external_props
            .external_memory_properties
            .external_memory_features
            .contains(vk::ExternalMemoryFeatureFlags::EXPORTABLE)
        {
            return Err(RenderError::Surface(
                "the Vulkan driver cannot export LINEAR RGBA8 dmabufs".into(),
            ));
        }

        let mut external_image = vk::ExternalMemoryImageCreateInfo::default()
            .handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let image_info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(VK_FORMAT)
            .extent(vk::Extent3D {
                width,
                height,
                depth: 1,
            })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::LINEAR)
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .push_next(&mut external_image);
        let image = raw
            .create_image(&image_info, None)
            .map_err(|e| failed("create image", e))?;
        let requirements = raw.get_image_memory_requirements(image);
        let memory_props = instance.get_physical_device_memory_properties(physical);
        let Some(memory_type) = (0..memory_props.memory_type_count)
            .find(|i| requirements.memory_type_bits & (1 << i) != 0)
        else {
            raw.destroy_image(image, None);
            return Err(RenderError::Surface("dmabuf export: no memory type".into()));
        };
        let mut export = vk::ExportMemoryAllocateInfo::default()
            .handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image);
        let allocate = vk::MemoryAllocateInfo::default()
            .allocation_size(requirements.size)
            .memory_type_index(memory_type)
            .push_next(&mut export)
            .push_next(&mut dedicated);
        let memory = match raw.allocate_memory(&allocate, None) {
            Ok(memory) => memory,
            Err(e) => {
                raw.destroy_image(image, None);
                return Err(failed("allocate", e));
            }
        };
        let release = || {
            raw.destroy_image(image, None);
            raw.free_memory(memory, None);
        };
        if let Err(e) = raw.bind_image_memory(image, memory, 0) {
            release();
            return Err(failed("bind", e));
        }
        let fd_fn = ash::khr::external_memory_fd::Device::new(instance, raw);
        let fd_info = vk::MemoryGetFdInfoKHR::default()
            .memory(memory)
            .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let fd = match fd_fn.get_memory_fd(&fd_info) {
            Ok(fd) => OwnedFd::from_raw_fd(fd),
            Err(e) => {
                release();
                return Err(failed("get fd", e));
            }
        };
        let layout = raw.get_image_subresource_layout(
            image,
            vk::ImageSubresource {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                mip_level: 0,
                array_layer: 0,
            },
        );
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let hal_desc = wgpu::hal::TextureDescriptor {
            label: Some("kukka dmabuf"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: VIEW_FORMAT,
            usage: wgpu::TextureUses::COLOR_TARGET | wgpu::TextureUses::COPY_SRC,
            memory_flags: wgpu::hal::MemoryFlags::empty(),
            view_formats: vec![],
        };
        let hal_texture = hal.texture_from_raw(
            image,
            &hal_desc,
            None,
            wgpu::hal::vulkan::TextureMemory::Dedicated(memory),
        );
        drop(hal);
        let texture = device.create_texture_from_hal::<Vulkan>(
            hal_texture,
            &wgpu::TextureDescriptor {
                label: Some("kukka dmabuf"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: VIEW_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            },
            wgpu::TextureUses::UNINITIALIZED,
        );
        Ok(Buffer {
            texture,
            fd,
            offset: layout.offset as u32,
            stride: layout.row_pitch as u32,
        })
    }
}
