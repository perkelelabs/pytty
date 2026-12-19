/// Grid metrics in device pixels, all integers so that cells, lines and sprites land on
/// whole pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellMetrics {
    pub cell_width: u32,
    pub cell_height: u32,
    /// Baseline, measured down from the top of the cell.
    pub baseline: u32,
    /// Top edge of the underline, measured down from the top of the cell.
    pub underline_position: u32,
    pub underline_thickness: u32,
    /// Top edge of the strikethrough, measured down from the top of the cell.
    pub strikethrough_position: u32,
    pub strikethrough_thickness: u32,
    /// Width of light box-drawing lines and cursor outlines.
    pub box_thickness: u32,
}

/// Vertical metrics of the primary face in pixels (y up, descent positive).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct FaceMetrics {
    pub ascent: f32,
    pub descent: f32,
    pub line_gap: f32,
    /// Widest advance among printable ASCII.
    pub advance: f32,
    /// Offset of the top of the underline above the baseline (negative: below) and thickness.
    pub underline: Option<(f32, f32)>,
    /// Offset of the top of the strikethrough above the baseline and thickness.
    pub strikeout: Option<(f32, f32)>,
    pub x_height: Option<f32>,
    pub cap_height: Option<f32>,
}

impl CellMetrics {
    pub(crate) fn new(face: &FaceMetrics, size: f32, line_height: f32, cell_width: f32) -> Self {
        let face_height = face.ascent + face.descent + face.line_gap;
        let height = (face_height * line_height).round().max(1.0);
        let width = (face.advance * cell_width).round().max(1.0);
        // Centre the ascent + descent box in the cell (the line gap splits evenly).
        let baseline = (face.ascent + (height - face.ascent - face.descent) / 2.0)
            .round()
            .clamp(1.0, height);

        // Fonts often specify hairlines (JetBrains Mono: 1.3 px at 26 px) that look thin
        // next to the text on HiDPI screens; never go below roughly the stem width.
        let min_thickness = size / 15.0;
        let (ul_offset, ul_thickness) = face
            .underline
            .filter(|&(_, t)| t > 0.0)
            .unwrap_or((-face.descent / 3.0, min_thickness));
        let ul_thickness = ul_thickness.max(min_thickness).round().max(1.0);
        let ul_position = (baseline - ul_offset.round()).clamp(0.0, height - ul_thickness);

        let (st_offset, st_thickness) = face
            .strikeout
            .filter(|&(o, t)| t > 0.0 && o > 0.0)
            .unwrap_or_else(|| {
                let x_height = face.x_height.unwrap_or(face.ascent * 0.5);
                (x_height / 2.0 + ul_thickness / 2.0, ul_thickness)
            });
        let st_thickness = st_thickness.max(min_thickness).round().max(1.0);
        let st_position = (baseline - st_offset.round()).clamp(0.0, height - st_thickness);

        Self {
            cell_width: width as u32,
            cell_height: height as u32,
            baseline: baseline as u32,
            underline_position: ul_position as u32,
            underline_thickness: ul_thickness as u32,
            strikethrough_position: st_position as u32,
            strikethrough_thickness: st_thickness as u32,
            box_thickness: ul_thickness as u32,
        }
    }
}
