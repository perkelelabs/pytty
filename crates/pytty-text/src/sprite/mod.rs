//! Procedurally drawn glyphs ("sprites"): box drawing, block elements, braille, legacy
//! computing symbols, powerline separators and text decorations. They are drawn at exactly
//! the cell size, so lines in neighbouring cells join without seams regardless of the font.

mod blocks;
mod box_drawing;
mod braille;
mod canvas;
mod decoration;
mod powerline;
mod tables;

use canvas::Canvas;
use pytty_frame::Underline;

use crate::{CellMetrics, GlyphBitmap};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sprite {
    /// A character from one of the procedurally drawn ranges, see [`Sprite::for_char`].
    Char(char),
    Underline(Underline),
    Strikethrough,
    Overline,
}

impl Sprite {
    /// The sprite for `c` if it is drawn procedurally.
    pub fn for_char(c: char) -> Option<Self> {
        matches!(
            c as u32,
            0x2500..=0x259F
                | 0x2800..=0x28FF
                | 0x1FB00..=0x1FB92
                | 0x1FB94
                | 0x1FB9A
                | 0x1FB9B
                | 0x1CD00..=0x1CDE5
                | 0xE0B0..=0xE0BF
        )
        .then_some(Sprite::Char(c))
    }

    /// Draws the sprite for one cell, positioned like a glyph whose pen origin is the cell's
    /// left edge on the baseline. `None` when nothing is visible.
    pub(crate) fn draw(self, m: &CellMetrics) -> Option<GlyphBitmap> {
        let mut canvas = Canvas::new(m.cell_width, m.cell_height);
        match self {
            Sprite::Char(c) => {
                let drawn = box_drawing::draw(c, &mut canvas, m)
                    || blocks::draw(c, &mut canvas)
                    || braille::draw(c, &mut canvas)
                    || powerline::draw(c, &mut canvas, m);
                if !drawn {
                    return None;
                }
            }
            Sprite::Underline(style) => decoration::underline(&mut canvas, m, style),
            Sprite::Strikethrough => decoration::strikethrough(&mut canvas, m),
            Sprite::Overline => decoration::overline(&mut canvas, m),
        }
        canvas.into_bitmap(m.baseline)
    }
}
