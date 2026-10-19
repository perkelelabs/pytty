//! The contract between `kukka-core` (producer) and `kukka-render` (consumer).
//!
//! A [`Frame`] is a fully resolved, render-ready snapshot of one terminal surface:
//! colours are final (palette, inverse, faint and selection already applied by the core),
//! so the renderer never needs to know terminal semantics. Plain data, no locks, no GPU types.

use bitflags::bitflags;
pub use compact_str::CompactString;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Underline {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

bitflags! {
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    pub struct Attrs: u16 {
        const BOLD = 1 << 0;
        const ITALIC = 1 << 1;
        const STRIKETHROUGH = 1 << 2;
        const OVERLINE = 1 << 3;
        /// Text is not drawn (SGR 8); background still is.
        const INVISIBLE = 1 << 4;
        /// Part of an OSC 8 hyperlink.
        const HYPERLINK = 1 << 5;
        /// Hyperlink or smart-selection match currently under the pointer.
        const HOVERED_LINK = 1 << 6;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Style {
    pub fg: Rgb,
    pub bg: Rgb,
    /// `None` means "same as fg".
    pub underline_color: Option<Rgb>,
    pub underline: Underline,
    pub attrs: Attrs,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CellWidth {
    #[default]
    Narrow,
    /// First column of a double-width grapheme.
    Wide,
    /// Second column of a wide grapheme; renderer draws nothing for it.
    Spacer,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    /// One grapheme cluster; empty means blank cell.
    pub text: CompactString,
    pub width: CellWidth,
    pub style: Style,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub cells: Vec<Cell>,
    /// Set when the row changed since the previous frame of the same surface.
    pub dirty: bool,
    /// Row ends with a soft wrap (used for ligature shaping across lines: never shape across).
    pub wrapped: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CursorShape {
    #[default]
    Block,
    HollowBlock,
    Bar,
    Underline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub col: u16,
    pub row: u16,
    pub shape: CursorShape,
    pub color: Rgb,
    /// Colour of the glyph under a block cursor.
    pub text_color: Rgb,
    /// Cursor covers a wide grapheme.
    pub wide: bool,
}

/// A rectangle in cell coordinates, end exclusive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CellRect {
    pub col: u16,
    pub row: u16,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OverlayKind {
    SearchMatch,
    ActiveSearchMatch,
    /// Shell-integration prompt mark in the left gutter.
    PromptMark { success: Option<bool> },
    TriggerHighlight,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Overlay {
    pub kind: OverlayKind,
    pub rect: CellRect,
    pub color: Rgb,
}

/// Pixel data the renderer uploads once and caches by `id`.
#[derive(Clone, Debug)]
pub struct ImageData {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    /// Straight (non-premultiplied) RGBA8, `width * height * 4` bytes.
    pub rgba: std::sync::Arc<[u8]>,
}

/// Placement of an inline image (OSC 1337 File, kitty graphics, sixel). Pixel values are
/// device pixels of the cell grid: the `cell_width` and `cell_height` the frontend gives the
/// core (the renderer's cell size).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImagePlacement {
    pub image_id: u64,
    /// Cell of the image's top-left corner; negative when scrolled partially off-screen.
    pub col: i32,
    pub row: i32,
    /// Offset of the top-left corner inside that cell, px (kitty `X`, `Y`).
    pub offset: [u32; 2],
    /// Drawn size, px: the image, or its `source` part, is scaled to exactly this (the core
    /// resolves kitty `c`/`r` or natural size, iTerm2 width, height and aspect, sixel size).
    pub size: [u32; 2],
    /// Part of the image to draw in image pixels: x, y, width, height (kitty `x`, `y`, `w`,
    /// `h`). `None` draws the whole image.
    pub source: Option<[u32; 4]>,
    /// Stacking, kitty's `z`: at or above 0 over text, below 0 under text, below
    /// [`Z_BELOW_BACKGROUNDS`] also under cells with a non-default background. Higher draws
    /// over lower; equal `z` keeps the order of [`Frame::images`]. iTerm2 and sixel images: 0.
    pub z: i32,
}

/// Images with a `z` below this draw under cells with a non-default background too (kitty's
/// `INT32_MIN / 2`).
pub const Z_BELOW_BACKGROUNDS: i32 = i32::MIN / 2;

/// IME composition text, drawn by the renderer over the grid at (`col`, `row`): shaped with
/// the terminal font on opaque cells, underlined, with a caret in the cursor colour.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preedit {
    pub text: String,
    /// Caret position as a byte offset into `text`.
    pub cursor_byte: usize,
    /// Cell where the composition starts (normally the cursor).
    pub col: u16,
    pub row: u16,
    /// Resolved colours (normally the theme's default foreground and background).
    pub fg: Rgb,
    pub bg: Rgb,
}

#[derive(Clone, Debug, Default)]
pub struct Frame {
    pub cols: u16,
    pub rows: Vec<Row>,
    /// `None` when hidden (DECTCEM off, blink phase off, or unfocused-hidden).
    pub cursor: Option<Cursor>,
    pub background: Rgb,
    /// 0.0 fully transparent .. 1.0 opaque; applied to `background`-coloured cells only.
    pub background_opacity: f32,
    pub overlays: Vec<Overlay>,
    pub images: Vec<ImagePlacement>,
    /// Images referenced by `images` that the renderer has not been given yet.
    pub new_images: Vec<ImageData>,
    /// Ids of images the core deleted; the renderer frees their textures. An id given
    /// in `new_images` again later is uploaded afresh.
    pub dropped_images: Vec<u64>,
    /// Every row is dirty (resize, palette change, scroll); renderer must redraw all.
    pub full_redraw: bool,
    /// Active IME composition; `None` when not composing.
    pub preedit: Option<Preedit>,
}

impl Frame {
    pub fn row_count(&self) -> u16 {
        u16::try_from(self.rows.len()).unwrap_or(u16::MAX)
    }
}
