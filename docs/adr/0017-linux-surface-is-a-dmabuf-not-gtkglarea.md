# The Linux surface is a dmabuf, not GtkGLArea

Status: accepted.

GtkGLArea makes its own GL context and calls the application to draw on the main
thread. For kukka that means the OpenGL backend of wgpu, which wgpu supports as best
effort only, or a copy of each frame from Vulkan to GL. Thus wgpu renders on Vulkan
into images that our own ash code makes exportable, and the frontend gives them to GTK
as dmabuf textures in a `GtkGraphicsOffload`. When the export is not possible, the
renderer draws offscreen and the frontend uses a memory texture.

## Decision

- The export uses the modifier `DRM_FORMAT_MOD_LINEAR` only, or plain linear tiling
  where the device has no modifier extension. radv exports only with modifier tiling.
- The image memory is visible to the host, because amdgpu refuses `mmap` of a dmabuf
  without CPU access, and the download fallback of GDK uses `mmap`.

## Considered Options

- GtkGLArea: the window path would use a second GPU backend (OpenGL) that the other
  platforms do not use, in a context that GTK owns. All GL calls must be on the main
  thread, and the renderer cannot start before GTK makes the context. Ghostty left
  GtkGLArea for these reasons (PR 14052). Not built in kukka.
- EGL and OpenGL of our own with a dmabuf export (the Ghostty design): no GtkGLArea,
  but still the OpenGL backend of wgpu.
- Optimal tiling with a modifier that GDK accepts: radv offers modifiers with 2 or 3
  planes and the code handles one plane. Possible later work.

## Consequences

- Each driver has its own export path. A change needs a run on radv and on lavapipe.
  NVIDIA and Intel are not tested.
- Graphics offload is not a reason for this decision: since GTK 4.16 GtkGLArea also
  gives dmabuf textures. It is not verified that GTK offloads a kukka pane without
  `GDK_DEBUG=force-offload`. The dim of inactive panes and the alpha channel of the
  texture can prevent it.
- `render()` waits for the GPU, because the export has no sync file.
- A machine without Vulkan, or without the export, copies each frame through the CPU.
- On a discrete GPU without resizable BAR the memory that the CPU can see is small.
  Not tested.
