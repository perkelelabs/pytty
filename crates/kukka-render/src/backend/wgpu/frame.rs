//! One frame: its per-frame uploads, then its render pass.

use super::WgpuBackend;
use super::pipelines::image_bind_group;
use super::resources::frame_encoder;
use crate::backend::{DrawList, ImageDraw};

impl WgpuBackend {
    /// Uploads the frame's uniforms, overlay quads and image rectangles (the badge's last);
    /// the badge's instance, if it is drawn.
    pub(super) fn upload_frame(&mut self, list: &DrawList<'_>) -> Option<u32> {
        let encoder = frame_encoder(&mut self.encoder, &self.device);
        self.staging.write_buffer(
            &self.device,
            encoder,
            &self.uniforms,
            0,
            &[bytemuck::bytes_of(&list.uniforms)],
        );
        let (under, over) = (
            bytemuck::cast_slice(list.under),
            bytemuck::cast_slice(list.over),
        );
        let mut grown =
            self.misc
                .write(&self.device, &mut self.staging, encoder, &[under, over]) as u64;
        let rects = &mut self.image_rects_scratch;
        rects.clear();
        rects.extend(list.images.iter().copied().flatten().map(|d| {
            // The source rectangle in texture coordinates, within the uploaded image.
            let [w, h] = self
                .images
                .get(&d.id)
                .map_or([1, 1], |entry| entry.image.size)
                .map(|v| v.max(1) as f32);
            let [x, y, sw, sh] = d.source.map_or([0.0, 0.0, w, h], |s| s.map(|v| v as f32));
            let (x0, y0) = (x.min(w), y.min(h));
            let (x1, y1) = ((x + sw).min(w), (y + sh).min(h));
            [
                d.pos[0],
                d.pos[1],
                d.size[0],
                d.size[1],
                x0 / w,
                y0 / h,
                x1 / w,
                y1 / h,
            ]
        }));
        // The badge goes last, all of its texture.
        let badge = list
            .badge
            .filter(|_| self.badge.is_some())
            .map(|[x, y, w, h]| {
                rects.push([x, y, w, h, 0.0, 0.0, 1.0, 1.0]);
                rects.len() as u32 - 1
            });
        grown += self.image_rects.write(
            &self.device,
            &mut self.staging,
            encoder,
            &[bytemuck::cast_slice(rects)],
        ) as u64;
        self.allocations += grown;
        badge
    }

    /// Binds the background image to the background pass when it changed.
    pub(super) fn update_background(&mut self, list: &DrawList<'_>) {
        if let Some((id, repeat)) = list.background_image
            && self
                .background
                .as_ref()
                .is_none_or(|&(bound, bound_repeat, _)| (bound, bound_repeat) != (id, repeat))
        {
            let resources = self.gpu.resources();
            let sampler = &resources.background_samplers[usize::from(repeat)];
            self.background = self.images.get(&id).map(|entry| {
                (
                    id,
                    repeat,
                    image_bind_group(
                        &self.device,
                        &resources.image_layout,
                        &entry.image.texture,
                        sampler,
                    ),
                )
            });
        }
    }

    /// The background pass's image: the background image, or a transparent texel.
    fn background_group(&self, list: &DrawList<'_>) -> &wgpu::BindGroup {
        match (list.background_image, &self.background) {
            (Some(_), Some((.., bind_group))) => bind_group,
            _ => &self.gpu.resources().no_background,
        }
    }

    /// Records the frame: backgrounds (with the background image), the badge, images below
    /// text, `under` quads, the rows, images above text, `over` quads.
    pub(super) fn record(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        list: &DrawList<'_>,
        badge: Option<u32>,
    ) {
        pass.set_bind_group(0, &self.globals, &[]);
        pass.set_bind_group(1, self.background_group(list), &[]);

        // Images are clipped to the grid.
        let [ox, oy] = list.uniforms.grid_origin;
        let [cw, ch] = list.uniforms.cell_size;
        let [cols, rows] = list.uniforms.grid_size;
        let x0 = (ox.max(0.0) as u32).min(self.width);
        let y0 = (oy.max(0.0) as u32).min(self.height);
        let x1 = ((ox + cw * cols as f32) as u32).clamp(x0, self.width);
        let y1 = ((oy + ch * rows as f32) as u32).clamp(y0, self.height);
        let images =
            |pass: &mut wgpu::RenderPass<'_>, range: std::ops::Range<usize>, ids: &[ImageDraw]| {
                if ids.is_empty() || x1 == x0 || y1 == y0 {
                    return;
                }
                pass.set_scissor_rect(x0, y0, x1 - x0, y1 - y0);
                pass.set_pipeline(self.pipelines.image());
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
        let (first, second) = (
            below_backgrounds.len(),
            below_backgrounds.len() + below_text.len(),
        );
        if below_backgrounds.is_empty() {
            pass.set_pipeline(&self.pipelines.background);
            pass.draw(0..3, 0..1);
        } else {
            // Default background, the images under cell backgrounds, then the
            // non-default cell backgrounds over them.
            pass.set_pipeline(self.pipelines.default_background());
            pass.draw(0..3, 0..1);
            images(pass, 0..first, below_backgrounds);
            pass.set_pipeline(self.pipelines.cell_background());
            pass.set_bind_group(1, self.background_group(list), &[]);
            pass.draw(0..3, 0..1);
        }
        // Over the backgrounds anywhere in the pane, padding included.
        if let (Some(i), Some(bind_group)) = (badge, &self.badge) {
            pass.set_pipeline(self.pipelines.image());
            pass.set_vertex_buffer(0, self.image_rects.buffer.slice(..));
            pass.set_bind_group(1, bind_group, &[]);
            pass.draw(0..4, i..i + 1);
        }
        images(pass, first..second, below_text);

        pass.set_pipeline(&self.pipelines.quad);
        let under = list.under.len() as u32;
        if under > 0 {
            pass.set_vertex_buffer(0, self.misc.buffer.slice(..));
            pass.draw(0..4, 0..under);
        }
        if self.row_capacity > 0 {
            pass.set_vertex_buffer(0, self.rows.slice(..));
            // Row quads are relative to their row: the vertex range tells the shader which
            // (vertex index / 4).
            for (row, &(slot, len)) in (0u32..).zip(list.rows) {
                let start = slot * self.row_capacity;
                let len = len.min(self.row_capacity);
                if len > 0 {
                    pass.draw(4 * row..4 * row + 4, start..start + len);
                }
            }
        }

        images(pass, second..second + above_text.len(), above_text);

        let over = list.over.len() as u32;
        if over > 0 {
            pass.set_pipeline(&self.pipelines.quad);
            pass.set_vertex_buffer(0, self.misc.buffer.slice(..));
            pass.draw(0..4, under..under + over);
        }
    }
}
