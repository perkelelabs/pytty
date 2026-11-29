//! How Nerd Font icons and other symbols are scaled and aligned in their cells.
//!
//! The per-codepoint rules are the Nerd Fonts patcher's, extracted into `table.rs` by
//! `scripts/nerd_fonts.py`, and applied the way Ghostty applies them (`src/font/Glyph.zig`,
//! MIT), so icons look alike whether they come from a patched font or from Symbols Nerd Font
//! as a fallback: sized to the cell or the icon height, centred, stretched for powerline
//! shapes, and allowed a second cell when a space follows.

mod table;

use crate::metrics::{CellMetrics, FaceMetrics};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Size {
    /// Scale to fill the box, keeping the aspect ratio.
    Cover,
    /// Like `Cover`, but a glyph allowed two cells keeps its one-cell size when that is
    /// already larger than the glyph.
    FitCover1,
    /// Scale both axes to the box independently.
    Stretch,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Align {
    /// Keep the glyph's own position, moved inside the box if it sticks out.
    Keep,
    /// Leading edge: left, or bottom.
    Start,
    /// Trailing edge: right, or top.
    End,
    /// Centred, horizontally within the first cell even when the glyph may use two.
    Center1,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Height {
    /// The face's line height.
    Cell,
    /// The icon height: for one cell, between the cap height and the line height.
    Icon,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Constraint {
    pub size: Size,
    pub height: Height,
    /// Cells the glyph may span at most.
    pub max_width: u8,
    pub align_h: Align,
    pub align_v: Align,
    /// Padding as a fraction of the face size: top, left, right, bottom. Negative values
    /// overlap the neighbouring cells.
    pub pad: [f64; 4],
    /// Bounding box of the glyph relative to its scale group's (width, height, x, y), so a
    /// group of related icons keeps their relative sizes and alignment.
    pub relative: [f64; 4],
    /// Largest width / height ratio when stretching.
    pub max_xy_ratio: Option<f64>,
}

/// A glyph's ink box in px: x from the left edge of its first cell, y up from the bottom of
/// the cell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GlyphBox {
    pub width: f64,
    pub height: f64,
    pub x: f64,
    pub y: f64,
}

/// The unrounded face and grid metrics the rules work with, in px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct IconMetrics {
    pub face_width: f64,
    pub face_height: f64,
    /// Bottom of the face's line box above the bottom of the cell.
    pub face_y: f64,
    pub icon_height: f64,
    pub icon_height_single: f64,
    pub cell_width: f64,
    pub cell_height: f64,
}

impl IconMetrics {
    pub(crate) fn new(face: &FaceMetrics, cell: &CellMetrics) -> Self {
        let face_height = (face.ascent + face.descent + face.line_gap) as f64;
        let cap_height = face
            .cap_height
            .filter(|&h| h > 0.0)
            .unwrap_or(0.75 * face.ascent) as f64;
        // The baseline above the bottom of the line box, and above the bottom of the cell.
        let face_baseline = (face.line_gap / 2.0 + face.descent) as f64;
        let cell_baseline = (cell.cell_height - cell.baseline) as f64;
        Self {
            face_width: face.advance as f64,
            face_height,
            face_y: cell_baseline - face_baseline,
            icon_height: face_height,
            // font-patcher's heuristic for icons limited to one cell.
            icon_height_single: (2.0 * cap_height + face_height) / 3.0,
            cell_width: cell.cell_width as f64,
            cell_height: cell.cell_height as f64,
        }
    }
}

/// The rule for `c`, if it has one.
pub(crate) fn rule_for(c: char) -> Option<u16> {
    let c = c as u32;
    let i = table::RANGES.partition_point(|&(_, last, _)| last < c);
    table::RANGES
        .get(i)
        .filter(|&&(first, _, _)| first <= c)
        .map(|&(_, _, rule)| rule)
}

pub(crate) fn rule(id: u16) -> &'static Constraint {
    &table::CONSTRAINTS[id as usize]
}

impl Constraint {
    /// Where `glyph` goes when it may use up to `cols` cells.
    pub(crate) fn constrain(&self, glyph: GlyphBox, metrics: &IconMetrics, cols: u8) -> GlyphBox {
        if self.size != Size::Stretch {
            return self.constrain_in(glyph, metrics, cols);
        }
        // Stretched glyphs join across cells, so they are scaled and aligned to the grid
        // rather than the face, and need no overlap to hide rounding gaps.
        let metrics = IconMetrics {
            face_width: metrics.cell_width,
            face_height: metrics.cell_height,
            face_y: 0.0,
            ..*metrics
        };
        let rule = Constraint {
            pad: self.pad.map(|p| p.max(0.0)),
            ..*self
        };
        rule.constrain_in(glyph, &metrics, cols)
    }

    fn constrain_in(&self, glyph: GlyphBox, m: &IconMetrics, cols: u8) -> GlyphBox {
        // Extra wide faces never stretch glyphs across two cells (as font-patcher).
        let cols = if self.size == Size::Stretch && m.face_width > 0.9 * m.face_height {
            1
        } else {
            self.max_width.min(cols)
        };
        // Scale and align the glyph's group, then place the glyph within it.
        let [rel_width, rel_height, rel_x, rel_y] = self.relative;
        let (width, height) = (glyph.width / rel_width, glyph.height / rel_height);
        let group = GlyphBox {
            width,
            height,
            x: glyph.x - width * rel_x,
            y: glyph.y - height * rel_y,
        };
        let (fx, fy) = self.scale_factors(&group, m, cols);
        let (width, height) = (group.width * fx, group.height * fy);
        let centre = (group.x + group.width / 2.0, group.y + group.height / 2.0);
        let mut group = GlyphBox {
            width,
            height,
            x: centre.0 - width / 2.0,
            y: centre.1 - height / 2.0,
        };
        group.y = self.aligned_y(&group, m);
        group.x = self.aligned_x(&group, m, cols);
        GlyphBox {
            width: glyph.width * fx,
            height: glyph.height * fy,
            x: group.x + group.width * rel_x,
            y: group.y + group.height * rel_y,
        }
    }

    fn scale_factors(&self, group: &GlyphBox, m: &IconMetrics, cols: u8) -> (f64, f64) {
        let [top, left, right, bottom] = self.pad;
        let target_width = (cols as f64 - left - right) * m.face_width;
        let height = match self.height {
            Height::Cell => m.face_height,
            Height::Icon if cols > 1 => m.icon_height,
            Height::Icon => m.icon_height_single,
        };
        let target_height = (1.0 - top - bottom) * height;
        let (mut fx, mut fy) = (target_width / group.width, target_height / group.height);
        match self.size {
            Size::Cover => {
                fy = fx.min(fy);
                fx = fy;
            }
            Size::FitCover1 => {
                fy = fx.min(fy);
                // An icon with room for two cells is not blown up beyond its one-cell size.
                if cols > 1 && fy > 1.0 {
                    fy = self.scale_factors(group, m, 1).1.max(1.0);
                }
                fx = fy;
            }
            Size::Stretch => {}
        }
        if let Some(ratio) = self.max_xy_ratio
            && group.width * fx > group.height * fy * ratio
        {
            fx = group.height * fy * ratio / group.width;
        }
        (fx, fy)
    }

    fn aligned_y(&self, group: &GlyphBox, m: &IconMetrics) -> f64 {
        let [top, _, _, bottom] = self.pad;
        let start = m.face_y + bottom * m.face_height;
        let end = m.face_y + m.face_height - group.height - top * m.face_height;
        let centre = (start + end) / 2.0;
        match self.align_v {
            Align::Keep if end < start => centre,
            Align::Keep => group.y.clamp(start, end),
            Align::Start => start,
            Align::End => end,
            Align::Center1 => centre,
        }
    }

    fn aligned_x(&self, group: &GlyphBox, m: &IconMetrics, cols: u8) -> f64 {
        let [_, left, right, _] = self.pad;
        // From the left edge of the first cell to the right edge of the last face box.
        let span = m.face_width + (cols as f64 - 1.0) * m.cell_width;
        let start = left * m.face_width;
        let end = span - group.width - right * m.face_width;
        match self.align_h {
            Align::Keep => start.max(group.x.min(end)),
            Align::Start => start,
            Align::End => start.max(end),
            Align::Center1 => {
                start.max((start + m.face_width - group.width - right * m.face_width) / 2.0)
            }
        }
    }
}

/// Symbol-like characters (Ghostty's set): private use, arrows, dingbats, emoticons,
/// miscellaneous symbols, enclosed alphanumerics and their supplement, miscellaneous symbols
/// and pictographs, transport and map symbols.
pub(crate) fn is_symbol(c: char) -> bool {
    matches!(
        c as u32,
        0xE000..=0xF8FF
            | 0xF0000..=0xFFFFD
            | 0x100000..=0x10FFFD
            | 0x2190..=0x21FF
            | 0x2460..=0x24FF
            | 0x2600..=0x26FF
            | 0x2700..=0x27BF
            | 0x1F100..=0x1F1FF
            | 0x1F300..=0x1F5FF
            | 0x1F600..=0x1F64F
            | 0x1F680..=0x1F6FF
    )
}

/// Terminal graphics that join their neighbours: box drawing, blocks, legacy computing and
/// powerline shapes.
fn is_graphics(c: char) -> bool {
    matches!(c as u32, 0x2500..=0x259F | 0x1FB00..=0x1FBFF | 0x1CC00..=0x1CEBF | 0xE0B0..=0xE0D7)
}

/// How many cells a one-cell symbol may draw into (Ghostty's rule): two when the next cell is
/// blank or a space, unless it is the last column (`next` is `None`) or the previous cell holds
/// another symbol (so a row of icons stays aligned). Pass ' ' for blank cells.
pub fn symbol_cols(c: char, previous: Option<char>, next: Option<char>) -> u8 {
    let crowded = previous.is_some_and(|p| is_symbol(p) && !is_graphics(p));
    if is_symbol(c) && !crowded && matches!(next, Some(' ' | '\u{2002}')) {
        2
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_cover_nerd_font_ranges_only() {
        assert_eq!(rule_for('A'), None);
        assert_eq!(rule_for('\u{30A2}'), None, "katakana");
        assert!(rule_for('\u{F07B}').is_some(), "Font Awesome folder");
        assert!(
            rule_for('\u{F0001}').is_some(),
            "Material Design, supplementary private use"
        );
        assert!(rule_for('\u{2630}').is_some(), "powerline extra trigram");
        let powerline = rule(rule_for('\u{E0B0}').unwrap());
        assert_eq!(
            (powerline.size, powerline.align_h, powerline.height),
            (Size::Stretch, Align::Start, Height::Cell)
        );
        assert!(
            table::RANGES.windows(2).all(|w| w[0].1 < w[1].0),
            "sorted, not overlapping"
        );
    }

    fn metrics() -> IconMetrics {
        IconMetrics {
            face_width: 12.0,
            face_height: 26.0,
            face_y: 0.0,
            icon_height: 26.0,
            icon_height_single: 22.0,
            cell_width: 12.0,
            cell_height: 26.0,
        }
    }

    #[test]
    fn icons_fill_one_cell_or_keep_that_size_in_two() {
        let rule = Constraint {
            size: Size::FitCover1,
            height: Height::Icon,
            max_width: 2,
            align_h: Align::Center1,
            align_v: Align::Center1,
            pad: [0.0; 4],
            relative: [1.0, 1.0, 0.0, 0.0],
            max_xy_ratio: None,
        };
        // A small square icon grows to the cell width and is centred on the icon height.
        let glyph = GlyphBox {
            width: 6.0,
            height: 6.0,
            x: 1.0,
            y: 8.0,
        };
        let one = rule.constrain(glyph, &metrics(), 1);
        assert_eq!(
            one,
            GlyphBox {
                width: 12.0,
                height: 12.0,
                x: 0.0,
                y: 7.0
            }
        );
        // With room for two cells it keeps that size instead of doubling.
        assert_eq!(rule.constrain(glyph, &metrics(), 2), one);
        // A wide icon shrinks to one cell, or to two when it may use them.
        let wide = GlyphBox {
            width: 30.0,
            height: 10.0,
            x: 0.0,
            y: 8.0,
        };
        assert_eq!(rule.constrain(wide, &metrics(), 1).width, 12.0);
        assert_eq!(rule.constrain(wide, &metrics(), 2).width, 24.0);
    }

    #[test]
    fn stretched_shapes_fill_the_cell() {
        let rule = rule(rule_for('\u{E0B2}').unwrap());
        let glyph = GlyphBox {
            width: 8.0,
            height: 20.0,
            x: 1.0,
            y: 3.0,
        };
        let out = rule.constrain(glyph, &metrics(), 1);
        assert_eq!((out.height, out.y), (26.0, 0.0), "full cell height");
        assert!(
            (out.x + out.width - 12.0).abs() < 1e-9,
            "right-aligned: {out:?}"
        );
    }

    #[test]
    fn symbols_widen_before_a_space() {
        assert_eq!(symbol_cols('\u{F07B}', Some('a'), Some(' ')), 2);
        assert_eq!(symbol_cols('\u{F07B}', None, Some('a')), 1);
        assert_eq!(symbol_cols('\u{F07B}', Some(' '), None), 1, "last column");
        assert_eq!(
            symbol_cols('\u{F07B}', Some('\u{F015}'), Some(' ')),
            1,
            "after another icon"
        );
        assert_eq!(
            symbol_cols('\u{F07B}', Some('\u{E0B0}'), Some(' ')),
            2,
            "after a powerline shape"
        );
        assert_eq!(symbol_cols('a', None, Some(' ')), 1);
    }
}
