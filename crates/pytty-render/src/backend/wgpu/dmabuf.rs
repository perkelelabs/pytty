//! Linux: frames rendered into exportable Vulkan images and handed to GTK as dmabufs
//! (`GdkDmabufTextureBuilder`). wgpu 30 only imports dmabufs, so export is ours: an sRGB
//! RGBA8 `VkImage` in the LINEAR layout on dedicated `DMA_BUF` memory, wrapped with
//! `texture_from_raw`. See [`Tiling`] for how the image gets that layout, and docs/linux.md
//! "Texture path findings". Which buffers exist and which one is rendered into next is up
//! to [`pool`].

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

/// How an exported image gets the LINEAR layout ([`DMABUF_MODIFIER`]).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Tiling {
    /// `VK_IMAGE_TILING_DRM_FORMAT_MODIFIER_EXT` with the modifier [`DMABUF_MODIFIER`].
    /// radv exports dmabufs only from images with this tiling.
    Modifier,
    /// Plain `VK_IMAGE_TILING_LINEAR`, for drivers without `VK_EXT_image_drm_format_modifier`.
    Linear,
}

struct Buffer {
    texture: wgpu::Texture,
    fd: OwnedFd,
    modifier: u64,
    offset: u32,
    stride: u32,
}

pub(super) struct Exporter {
    device: wgpu::Device,
    tiling: Tiling,
    pool: Pool<Buffer>,
}

impl Exporter {
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Result<Self, RenderError> {
        // Fail early (and let the frontend fall back to offscreen) if export is unsupported.
        let tiling = choose_tiling(device)?;
        let first = create(device, tiling, width, height)?;
        log::debug!(
            "dmabuf export: {tiling:?} tiling, modifier {:#x}, stride {}",
            first.modifier,
            first.stride
        );
        Ok(Self {
            device: device.clone(),
            tiling,
            pool: Pool::new(width, height, first),
        })
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.pool.resize(width, height);
    }

    pub fn acquire(&mut self) -> Result<FrameTarget, RenderError> {
        let slot = self
            .pool
            .acquire(|width, height| create(&self.device, self.tiling, width, height))?;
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
            modifier: slot.buffer.modifier,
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

    /// Lets go of the spare too: keeps the buffers GTK holds and the current frame.
    pub fn drop_spare(&mut self) {
        self.pool.drop_spare();
    }

    /// Lets go of every buffer GTK does not hold, including the current frame.
    pub fn drop_all(&mut self) {
        self.pool.release_all();
    }

    /// Bytes of the buffers that exist.
    pub fn bytes(&self) -> u64 {
        self.pool.bytes()
    }
}

const USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::from_raw(
    vk::ImageUsageFlags::COLOR_ATTACHMENT.as_raw() | vk::ImageUsageFlags::TRANSFER_SRC.as_raw(),
);

impl Tiling {
    fn vk(self) -> vk::ImageTiling {
        match self {
            Tiling::Modifier => vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT,
            Tiling::Linear => vk::ImageTiling::LINEAR,
        }
    }
}

/// [`Tiling::Modifier`] where the device can export with it, else [`Tiling::Linear`].
fn choose_tiling(device: &wgpu::Device) -> Result<Tiling, RenderError> {
    // SAFETY: queries of the physical device only.
    unsafe {
        let hal = device
            .as_hal::<Vulkan>()
            .ok_or_else(|| RenderError::Surface("dmabuf export needs Vulkan".into()))?;
        // wgpu-hal enables the extension on every device that has it.
        let modifier = if hal
            .enabled_device_extensions()
            .contains(&ash::ext::image_drm_format_modifier::NAME)
        {
            exportable(&hal, Tiling::Modifier)
        } else {
            Err("no VK_EXT_image_drm_format_modifier".into())
        };
        let Err(modifier) = modifier else {
            return Ok(Tiling::Modifier);
        };
        match exportable(&hal, Tiling::Linear) {
            Ok(()) => {
                log::debug!("dmabuf export: no modifier tiling: {modifier}");
                Ok(Tiling::Linear)
            }
            Err(linear) => Err(RenderError::Surface(format!(
                "dmabuf export: modifier tiling: {modifier}; LINEAR tiling: {linear}"
            ))),
        }
    }
}

/// Whether the device can render into [`VK_FORMAT`] images in the LINEAR layout made with
/// `tiling` and export them as dmabufs.
unsafe fn exportable(hal: &wgpu::hal::vulkan::Device, tiling: Tiling) -> Result<(), String> {
    let instance = hal.shared_instance().raw_instance();
    let physical = hal.raw_physical_device();
    if tiling == Tiling::Modifier {
        let modifiers = unsafe { format_modifiers(instance, physical) };
        let wanted =
            vk::FormatFeatureFlags::COLOR_ATTACHMENT | vk::FormatFeatureFlags::TRANSFER_SRC;
        let linear = modifiers
            .iter()
            .find(|m| m.drm_format_modifier == DMABUF_MODIFIER)
            .ok_or_else(|| format!("LINEAR is not among {} modifiers", modifiers.len()))?;
        let features = linear.drm_format_modifier_tiling_features;
        if linear.drm_format_modifier_plane_count != 1 || !features.contains(wanted) {
            return Err(format!(
                "LINEAR modifier has {} planes, features {features:?}",
                linear.drm_format_modifier_plane_count
            ));
        }
    }

    let mut external_info = vk::PhysicalDeviceExternalImageFormatInfo::default()
        .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
    let mut modifier_info = vk::PhysicalDeviceImageDrmFormatModifierInfoEXT::default()
        .drm_format_modifier(DMABUF_MODIFIER)
        .sharing_mode(vk::SharingMode::EXCLUSIVE);
    let mut format_info = vk::PhysicalDeviceImageFormatInfo2::default()
        .format(VK_FORMAT)
        .ty(vk::ImageType::TYPE_2D)
        .tiling(tiling.vk())
        .usage(USAGE)
        .push_next(&mut external_info);
    if tiling == Tiling::Modifier {
        format_info = format_info.push_next(&mut modifier_info);
    }
    let mut external_props = vk::ExternalImageFormatProperties::default();
    let mut props = vk::ImageFormatProperties2::default().push_next(&mut external_props);
    unsafe {
        instance.get_physical_device_image_format_properties2(physical, &format_info, &mut props)
    }
    .map_err(|e| format!("format query: {e}"))?;
    if !external_props
        .external_memory_properties
        .external_memory_features
        .contains(vk::ExternalMemoryFeatureFlags::EXPORTABLE)
    {
        return Err("the driver cannot export these images".into());
    }
    Ok(())
}

/// The DRM format modifiers the device has for [`VK_FORMAT`].
unsafe fn format_modifiers(
    instance: &ash::Instance,
    physical: vk::PhysicalDevice,
) -> Vec<vk::DrmFormatModifierPropertiesEXT> {
    let mut list = vk::DrmFormatModifierPropertiesListEXT::default();
    let mut props = vk::FormatProperties2::default().push_next(&mut list);
    unsafe { instance.get_physical_device_format_properties2(physical, VK_FORMAT, &mut props) };
    let mut modifiers = vec![
        vk::DrmFormatModifierPropertiesEXT::default();
        list.drm_format_modifier_count as usize
    ];
    let mut list = vk::DrmFormatModifierPropertiesListEXT::default()
        .drm_format_modifier_properties(&mut modifiers);
    let mut props = vk::FormatProperties2::default().push_next(&mut list);
    unsafe { instance.get_physical_device_format_properties2(physical, VK_FORMAT, &mut props) };
    modifiers
}

fn create(
    device: &wgpu::Device,
    tiling: Tiling,
    width: u32,
    height: u32,
) -> Result<Buffer, RenderError> {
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

        let mut external_image = vk::ExternalMemoryImageCreateInfo::default()
            .handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let modifiers = [DMABUF_MODIFIER];
        let mut modifier_list =
            vk::ImageDrmFormatModifierListCreateInfoEXT::default().drm_format_modifiers(&modifiers);
        let mut image_info = vk::ImageCreateInfo::default()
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
            .tiling(tiling.vk())
            .usage(USAGE)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .push_next(&mut external_image);
        if tiling == Tiling::Modifier {
            image_info = image_info.push_next(&mut modifier_list);
        }
        let image = raw
            .create_image(&image_info, None)
            .map_err(|e| failed("create image", e))?;
        let requirements = raw.get_image_memory_requirements(image);
        let memory_props = instance.get_physical_device_memory_properties(physical);
        let allowed = (0..memory_props.memory_type_count)
            .filter(|i| requirements.memory_type_bits & (1 << i) != 0)
            .map(|i| (i, memory_props.memory_types[i as usize].property_flags));
        // Host-visible memory first: amdgpu refuses to mmap a dmabuf without CPU access, and
        // CPU readers (GDK's download fallback, the tests) mmap it.
        let preferred = [
            vk::MemoryPropertyFlags::DEVICE_LOCAL | vk::MemoryPropertyFlags::HOST_VISIBLE,
            vk::MemoryPropertyFlags::HOST_VISIBLE,
            vk::MemoryPropertyFlags::empty(),
        ];
        let Some(memory_type) = preferred.iter().find_map(|wanted| {
            allowed
                .clone()
                .find(|(_, flags)| flags.contains(*wanted))
                .map(|(i, _)| i)
        }) else {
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
        let (modifier, aspect_mask) = match tiling {
            Tiling::Modifier => {
                let modifier_fn = ash::ext::image_drm_format_modifier::Device::new(instance, raw);
                let mut props = vk::ImageDrmFormatModifierPropertiesEXT::default();
                if let Err(e) =
                    modifier_fn.get_image_drm_format_modifier_properties(image, &mut props)
                {
                    release();
                    return Err(failed("modifier query", e));
                }
                (
                    props.drm_format_modifier,
                    vk::ImageAspectFlags::MEMORY_PLANE_0_EXT,
                )
            }
            // LINEAR tiling is the layout DRM_FORMAT_MOD_LINEAR describes.
            Tiling::Linear => (DMABUF_MODIFIER, vk::ImageAspectFlags::COLOR),
        };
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
                aspect_mask,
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
            label: Some("pytty dmabuf"),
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
                label: Some("pytty dmabuf"),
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
            modifier,
            offset: layout.offset as u32,
            stride: layout.row_pitch as u32,
        })
    }
}
