//! Which GPU renderers use, for diagnostics.

use crate::RenderError;

/// A GPU adapter, as [`adapter_info`] reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdapterInfo {
    /// Such as "Apple M3 Pro" or "llvmpipe (LLVM 19.1.7, 256 bits)".
    pub name: String,
    /// "Metal", "Direct3D 12", "Vulkan" or "OpenGL".
    pub api: &'static str,
    /// A software rasterizer (llvmpipe, lavapipe, WARP): it works, but drawing costs CPU.
    pub software: bool,
    /// Driver name and version, when the API reports them.
    pub driver: String,
}

impl std::fmt::Display for AdapterInfo {
    /// "Apple M3 Pro (Metal)", "llvmpipe (LLVM 19.1.7, 256 bits) (Vulkan, software)".
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} ({}{})",
            self.name,
            self.api,
            if self.software { ", software" } else { "" }
        )
    }
}

/// The GPU adapter a renderer in a window would use here (Metal on macOS, Direct3D 12 on
/// Windows, Vulkan on Linux, else the one offscreen rendering would use), found without
/// creating a device or a surface. For diagnostics such as `kukka doctor`.
pub fn adapter_info() -> Result<AdapterInfo, RenderError> {
    let info = crate::backend::wgpu::window_adapter()?;
    let api = match info.backend {
        wgpu::Backend::Metal => "Metal",
        wgpu::Backend::Dx12 => "Direct3D 12",
        wgpu::Backend::Vulkan => "Vulkan",
        wgpu::Backend::Gl => "OpenGL",
        other => other.to_str(),
    };
    let driver = format!("{} {}", info.driver, info.driver_info)
        .trim()
        .to_owned();
    Ok(AdapterInfo {
        name: info.name,
        api,
        software: info.device_type == wgpu::DeviceType::Cpu,
        driver,
    })
}
