//! Frame building, sample scenes and PNG helpers shared by the golden tests and the
//! `frame_png` example (which includes this file with `#[path]`).

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use kukka_frame::{
    Attrs, BackgroundImage, Badge, BadgePosition, Cell, CellRect, CellWidth, CompactString, Cursor,
    CursorShape, Frame, ImageData, ImageFit, ImagePlacement, Overlay, OverlayKind, Preedit, Rgb,
    Row, RowTimestamp, Style, TIMESTAMP_COLUMNS, Timestamps, Underline, Z_BELOW_BACKGROUNDS,
};
use kukka_render::{FontConfig, Image};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Tomorrow Night.
pub mod theme {
    use kukka_frame::Rgb;
    pub const BG: Rgb = Rgb::new(0x1d, 0x1f, 0x21);
    pub const FG: Rgb = Rgb::new(0xc5, 0xc8, 0xc6);
    pub const SELECTION: Rgb = Rgb::new(0x37, 0x3b, 0x41);
    pub const COMMENT: Rgb = Rgb::new(0x96, 0x98, 0x96);
    pub const RED: Rgb = Rgb::new(0xcc, 0x66, 0x66);
    pub const ORANGE: Rgb = Rgb::new(0xde, 0x93, 0x5f);
    pub const YELLOW: Rgb = Rgb::new(0xf0, 0xc6, 0x74);
    pub const GREEN: Rgb = Rgb::new(0xb5, 0xbd, 0x68);
    pub const CYAN: Rgb = Rgb::new(0x8a, 0xbe, 0xb7);
    pub const BLUE: Rgb = Rgb::new(0x81, 0xa2, 0xbe);
    pub const PURPLE: Rgb = Rgb::new(0xb2, 0x94, 0xbb);
    pub const WHITE: Rgb = Rgb::new(0xff, 0xff, 0xff);
    pub const BLACK: Rgb = Rgb::new(0x10, 0x10, 0x10);
    pub const PAPER: Rgb = Rgb::new(0xfa, 0xfa, 0xf8);
    pub const INK: Rgb = Rgb::new(0x30, 0x30, 0x38);
}

pub fn style(fg: Rgb) -> Style {
    Style {
        fg,
        bg: theme::BG,
        ..Style::default()
    }
}

pub struct FrameBuilder {
    pub frame: Frame,
    pub default: Style,
}

impl FrameBuilder {
    pub fn new(cols: u16, rows: u16) -> Self {
        Self::with_colors(cols, rows, theme::FG, theme::BG)
    }

    pub fn with_colors(cols: u16, rows: u16, fg: Rgb, bg: Rgb) -> Self {
        let default = Style {
            fg,
            bg,
            ..Style::default()
        };
        let blank = Cell {
            text: CompactString::default(),
            width: CellWidth::Narrow,
            style: default,
        };
        let frame = Frame {
            cols,
            rows: (0..rows)
                .map(|_| Row {
                    cells: vec![blank.clone(); cols as usize],
                    dirty: true,
                    wrapped: false,
                })
                .collect(),
            background: bg,
            background_opacity: 1.0,
            full_redraw: true,
            ..Frame::default()
        };
        Self { frame, default }
    }

    /// Writes `text` from (`row`, `col`), one grapheme per cell (two for wide ones).
    /// Returns the column after the text.
    pub fn put(&mut self, row: u16, col: u16, text: &str, style: Style) -> u16 {
        let cells = &mut self.frame.rows[row as usize].cells;
        let mut col = col as usize;
        for grapheme in text.graphemes(true) {
            let wide = grapheme.width() >= 2;
            if col + wide as usize >= cells.len() {
                break;
            }
            let width = if wide {
                CellWidth::Wide
            } else {
                CellWidth::Narrow
            };
            let text = if grapheme == " " {
                CompactString::default()
            } else {
                grapheme.into()
            };
            cells[col] = Cell { text, width, style };
            if wide {
                cells[col + 1] = Cell {
                    text: CompactString::default(),
                    width: CellWidth::Spacer,
                    style,
                };
            }
            col += 1 + wide as usize;
        }
        col as u16
    }

    /// Like [`put`](Self::put) with the default colours plus `attrs`.
    pub fn put_fg(&mut self, row: u16, col: u16, text: &str, fg: Rgb) -> u16 {
        let style = Style { fg, ..self.default };
        self.put(row, col, text, style)
    }

    pub fn fill_bg(&mut self, row: u16, cols: std::ops::Range<u16>, bg: Rgb) {
        for cell in &mut self.frame.rows[row as usize].cells[cols.start as usize..cols.end as usize]
        {
            cell.style.bg = bg;
        }
    }

    pub fn cursor(&mut self, col: u16, row: u16, shape: CursorShape) {
        let wide = self.frame.rows[row as usize].cells[col as usize].width == CellWidth::Wide;
        self.frame.cursor = Some(Cursor {
            col,
            row,
            shape,
            color: theme::FG,
            text_color: theme::BG,
            wide,
        });
    }

    pub fn finish(self) -> Frame {
        self.frame
    }
}

/// Fonts for golden tests: the bundled JetBrains Mono, so results do not depend on the
/// installed fonts (CJK and emoji still come from the system fallback) or on the system's
/// font smoothing setting.
pub fn test_font() -> FontConfig {
    FontConfig {
        families: vec!["JetBrains Mono".into()],
        font_files: vec![
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../kukka-text/testdata/fonts"),
        ],
        // 13 px at scale 1 on every platform.
        size: 13.0 / kukka_text::PX_PER_PT,
        thicken: Some(false),
        ..FontConfig::default()
    }
}

pub fn text_scene() -> Frame {
    use theme::*;
    let mut b = FrameBuilder::new(40, 7);
    b.put_fg(0, 0, "Hello, kukka! fn main() { 0O1lI| }", FG);
    let bold = Style {
        attrs: Attrs::BOLD,
        ..style(FG)
    };
    let italic = Style {
        attrs: Attrs::ITALIC,
        ..style(FG)
    };
    let both = Style {
        attrs: Attrs::BOLD | Attrs::ITALIC,
        ..style(FG)
    };
    let mut col = b.put(1, 0, "Regular ", style(FG));
    col = b.put(1, col, "Bold ", bold);
    col = b.put(1, col, "Italic ", italic);
    b.put(1, col, "BoldItalic", both);
    let mut col = 0;
    for (name, color) in [
        ("red", RED),
        ("orange", ORANGE),
        ("yellow", YELLOW),
        ("green", GREEN),
        ("cyan", CYAN),
        ("blue", BLUE),
    ] {
        col = b.put_fg(2, col, name, color) + 1;
    }
    b.put_fg(3, 0, "-> => != === <= >= |> <!-- :: www", PURPLE);
    // Selection-like background run over part of a ligature.
    let sel = Style {
        bg: SELECTION,
        ..style(FG)
    };
    let col = b.put(4, 0, "selected", sel);
    b.put_fg(4, col, " normal", FG);
    let inverse = Style {
        fg: BG,
        bg: FG,
        ..Style::default()
    };
    b.put(5, 0, " inverse ", inverse);
    b.put(
        6,
        0,
        "paper",
        Style {
            fg: INK,
            bg: PAPER,
            ..Style::default()
        },
    );
    b.finish()
}

pub fn wide_scene() -> Frame {
    let mut b = FrameBuilder::new(24, 3);
    b.put_fg(0, 0, "日本語 中文 한국어", theme::FG);
    b.put_fg(1, 0, "😀 👍🏽 🇫🇮 ❤️ 🦀 ✨", theme::FG);
    b.put_fg(2, 0, "a😀b中c", theme::FG);
    b.finish()
}

/// Emoji presentation: VS16 and emoji sequences must pick a colour font even where a
/// monochrome emoji font sorts first (Linux "Noto Emoji"); VS15 asks for text.
pub fn presentation_scene() -> Frame {
    let mut b = FrameBuilder::new(24, 2);
    // default (text) / VS16 / VS15 for the heart and the smiley, then default-emoji characters.
    b.put_fg(
        0,
        0,
        "\u{2764} \u{2764}\u{FE0F} \u{2764}\u{FE0E} \u{263A} \u{263A}\u{FE0F} \u{263A}\u{FE0E}",
        theme::FG,
    );
    b.put_fg(
        1,
        0,
        "#\u{FE0F}\u{20E3} \u{1F44B}\u{1F3FD} \u{1F600} \u{1F1EF}\u{1F1F5}",
        theme::FG,
    );
    b.finish()
}

/// IME composition at the end of a line, too long to fit: it shifts left over the text,
/// with the caret after its third character.
pub fn preedit_scene() -> Frame {
    let mut b = FrameBuilder::new(20, 2);
    let col = b.put_fg(0, 0, "$ echo ", theme::FG);
    let col = b.put_fg(0, col, "old text", theme::COMMENT);
    b.cursor(col, 0, CursorShape::Block);
    let text = "日本語にゅう";
    let cursor_byte = text.char_indices().nth(3).map_or(text.len(), |(i, _)| i);
    b.frame.preedit = Some(Preedit {
        text: text.into(),
        cursor_byte,
        col,
        row: 0,
        fg: theme::FG,
        bg: theme::BG,
    });
    b.finish()
}

pub fn box_scene() -> Frame {
    use theme::*;
    let mut b = FrameBuilder::new(32, 8);
    let lines = [
        "┌──┬──┐ ╔══╦══╗ ┏━━┳━━┓ ╭──╮ ",
        "│  │  │ ║  ║  ║ ┃  ┃  ┃ │╱╲│ ",
        "├──┼──┤ ╠══╬══╣ ┣━━╋━━┫ │╲╱│ ",
        "└──┴──┘ ╚══╩══╝ ┗━━┻━━┛ ╰──╯ ",
        "┄┄┄┈┈┈ ┆┊ ╌╌ ▁▂▃▄▅▆▇█ ░▒▓█",
        "▖▗▘▙▚▛▜▝▞▟ ▀▄▌▐ ⣿⡇⠿⢸ 🬀🬁🬂🬃🬞🬭",
        "🭨🭩🭪🭫 🭬🭭🭮🭯 🬼🬽🬾🬿 𜴀𜴁𜴂",
    ];
    for (row, line) in lines.iter().enumerate() {
        b.put_fg(row as u16, 0, line, FG);
    }
    // Powerline segments with matching backgrounds.
    let seg = |fg, bg| Style {
        fg,
        bg,
        ..Style::default()
    };
    let mut col = b.put(7, 0, " main ", seg(BLACK, GREEN));
    col = b.put(7, col, "\u{E0B0}", seg(GREEN, BLUE));
    col = b.put(7, col, " src ", seg(BLACK, BLUE));
    col = b.put(7, col, "\u{E0B0}", seg(BLUE, BG));
    col = b.put(7, col + 1, "\u{E0B6}", seg(PURPLE, BG));
    col = b.put(7, col, " ok ", seg(BLACK, PURPLE));
    col = b.put(7, col, "\u{E0B4}", seg(PURPLE, BG));
    b.put(7, col + 1, "\u{E0B1}\u{E0B3}\u{E0BC}\u{E0BA}", seg(FG, BG));
    b.finish()
}

pub fn decoration_scene() -> Frame {
    use theme::*;
    let mut b = FrameBuilder::new(36, 4);
    let mut col = 0;
    for (name, underline) in [
        ("single", Underline::Single),
        ("double", Underline::Double),
        ("curly", Underline::Curly),
        ("dotted", Underline::Dotted),
        ("dashed", Underline::Dashed),
    ] {
        let s = Style {
            underline,
            ..style(FG)
        };
        col = b.put(0, col, name, s) + 1;
    }
    let colored = Style {
        underline: Underline::Curly,
        underline_color: Some(RED),
        ..style(FG)
    };
    let col = b.put(1, 0, "misspeled", colored);
    let strike = Style {
        attrs: Attrs::STRIKETHROUGH,
        ..style(FG)
    };
    let col = b.put(1, col + 1, "struck", strike);
    let over = Style {
        attrs: Attrs::OVERLINE,
        ..style(FG)
    };
    b.put(1, col + 1, "overlined", over);
    let link = Style {
        attrs: Attrs::HYPERLINK | Attrs::HOVERED_LINK,
        ..style(BLUE)
    };
    b.put(2, 0, "https://example.com", link);
    // Underlined spaces continue the line.
    b.put(
        3,
        0,
        "a   b",
        Style {
            underline: Underline::Single,
            ..style(YELLOW)
        },
    );
    b.finish()
}

pub fn cursor_scene(shape: CursorShape) -> Frame {
    let mut b = FrameBuilder::new(12, 2);
    b.put_fg(0, 0, "$ ls ->", theme::FG);
    b.put_fg(1, 0, "wide 中", theme::FG);
    // On the ligature: it must split around the cursor.
    b.cursor(5, 0, shape);
    b.finish()
}

pub fn overlay_scene() -> Frame {
    use theme::*;
    let mut b = FrameBuilder::new(30, 3);
    b.put_fg(0, 0, "  match one, match two", FG);
    b.put_fg(1, 0, "  $ echo transparent", FG);
    b.frame.overlays = vec![
        Overlay {
            kind: OverlayKind::SearchMatch,
            rect: CellRect {
                col: 2,
                row: 0,
                cols: 5,
                rows: 1,
            },
            color: YELLOW,
        },
        Overlay {
            kind: OverlayKind::ActiveSearchMatch,
            rect: CellRect {
                col: 13,
                row: 0,
                cols: 5,
                rows: 1,
            },
            color: ORANGE,
        },
        Overlay {
            kind: OverlayKind::PromptMark {
                success: Some(true),
            },
            rect: CellRect {
                col: 0,
                row: 1,
                cols: 1,
                rows: 1,
            },
            color: GREEN,
        },
    ];
    b.finish()
}

/// Minimum contrast (4.5, WCAG AA) as the core applies it: each sample as given, then
/// raised against its background, or against the search match fill blended over it. Dark
/// grey on dark, a colour on a similar one, light on light, and the theme's text under the
/// two search match fills.
pub fn contrast_scene() -> Frame {
    use theme::*;
    const MIN: f32 = 4.5;
    const SAMPLE: &str = " low contrast ";
    let width = SAMPLE.len() as u16;
    let samples = [
        (Rgb::new(0x40, 0x42, 0x44), BG, None),
        (BLUE, Rgb::new(0x50, 0x70, 0x90), None),
        (YELLOW, PAPER, None),
        (FG, BG, Some((OverlayKind::SearchMatch, YELLOW))),
        (FG, BG, Some((OverlayKind::ActiveSearchMatch, ORANGE))),
    ];
    let mut b = FrameBuilder::new(2 * width, samples.len() as u16);
    for (row, (fg, bg, fill)) in samples.into_iter().enumerate() {
        let row = row as u16;
        b.fill_bg(row, 0..2 * width, bg);
        let mut under = bg;
        if let Some((kind, color)) = fill {
            b.frame.overlays.push(Overlay {
                kind,
                rect: CellRect {
                    col: 0,
                    row,
                    cols: 2 * width,
                    rows: 1,
                },
                color,
            });
            under = color.over(
                bg,
                kind.fill_alpha().expect("search matches fill their cells"),
            );
        }
        b.put(
            row,
            0,
            SAMPLE,
            Style {
                fg,
                bg,
                ..Style::default()
            },
        );
        b.put(
            row,
            width,
            SAMPLE,
            Style {
                fg: fg.ensure_contrast(under, MIN),
                bg,
                ..Style::default()
            },
        );
    }
    b.finish()
}

/// A shell session with a two-line badge (one emoji) in the top right corner.
pub fn badge_scene() -> Frame {
    use theme::*;
    let mut b = FrameBuilder::new(36, 14);
    b.put_fg(0, 0, "$ ssh db-1.prod", FG);
    b.put_fg(1, 0, "Last login: Mon Oct 19 10:00:00 2026", COMMENT);
    b.put_fg(2, 0, "db-1:~$ psql -c 'select now()'", FG);
    b.cursor(8, 3, CursorShape::Block);
    b.frame.badge = Some(Badge {
        text: "PROD\ndb-1 \u{1F680}".into(),
        color: RED,
        alpha: 0.5,
        position: BadgePosition::TopRight,
    });
    b.finish()
}

/// A pane getting broadcast input: stripes under the text, a search match and the block
/// cursor over them.
pub fn broadcast_scene() -> Frame {
    use theme::*;
    let mut b = FrameBuilder::new(24, 4);
    b.put_fg(0, 0, "$ make deploy", FG);
    b.put_fg(1, 0, "deploying to all hosts", COMMENT);
    b.put_fg(2, 0, "$ ", FG);
    b.cursor(2, 2, CursorShape::Block);
    b.frame.overlays.push(Overlay {
        kind: OverlayKind::SearchMatch,
        rect: CellRect {
            col: 2,
            row: 0,
            cols: 4,
            rows: 1,
        },
        color: YELLOW,
    });
    b.frame.broadcast = true;
    b.finish()
}

/// Row timestamps in their column right of the grid (dark theme). Rows 1 and 4 are full to
/// the last column and keep all of it. Row 1 has the time of row 0, and rows 4 to 6 that of
/// row 3: they show a repeat mark. Row 8 has row 6's time but after a gap, so it shows its
/// own. Times of an older day, of the past week and of today.
pub fn timestamps_scene() -> Frame {
    use theme::*;
    timestamps_scene_in(FG, BG, COMMENT, true)
}

/// [`timestamps_scene`] on a light background.
pub fn timestamps_light_scene() -> Frame {
    use theme::*;
    timestamps_scene_in(INK, PAPER, INK.over(PAPER, 0x99), true)
}

/// [`timestamps_scene`] without repeat marks: the repeated rows show nothing.
pub fn timestamps_no_mark_scene() -> Frame {
    use theme::*;
    timestamps_scene_in(FG, BG, COMMENT, false)
}

/// [`timestamps_light_scene`] without repeat marks.
pub fn timestamps_light_no_mark_scene() -> Frame {
    use theme::*;
    timestamps_scene_in(INK, PAPER, INK.over(PAPER, 0x99), false)
}

/// The columns of the pane that `frame` fills: its grid, and the timestamp column while it
/// shows.
pub fn pane_cols(frame: &Frame) -> u16 {
    let column = if frame.timestamps.is_some() {
        TIMESTAMP_COLUMNS
    } else {
        0
    };
    frame.cols + column
}

fn timestamps_scene_in(fg: Rgb, bg: Rgb, dimmed: Rgb, repeat_mark: bool) -> Frame {
    let mut b = FrameBuilder::with_colors(32, 9, fg, bg);
    b.put_fg(0, 0, "$ ls", fg);
    b.put_fg(1, 0, "Cargo.toml  README.md  crates/ x", fg);
    b.put_fg(2, 0, "$ make", fg);
    b.put_fg(3, 0, "compiling kukka-render v0.1.0", fg);
    b.put_fg(4, 0, "compiling kukka-text v0.1.0 done", fg);
    b.put_fg(5, 0, "compiling kukka-core v0.1.0", fg);
    b.put_fg(6, 0, "finished in 4.2 s", fg);
    b.put_fg(8, 0, "$ ", fg);
    b.cursor(2, 8, CursorShape::Block);
    let stamp = |row, text: &str| RowTimestamp {
        row,
        text: text.into(),
    };
    let rows = vec![
        stamp(0, "2026-10-12"),
        stamp(1, "2026-10-12"),
        stamp(2, "Mon 14:03"),
        stamp(3, "14:03:56"),
        stamp(4, "14:03:56"),
        stamp(5, "14:03:56"),
        stamp(6, "14:03:56"),
        stamp(8, "14:03:56"),
    ];
    b.frame.timestamps = Some(Timestamps {
        color: dimmed,
        rows,
        repeat_mark,
    });
    b.finish()
}

/// Times for `rows` rows of output in bursts: a new time every fourth row.
pub fn burst_timestamps(rows: u16) -> Timestamps {
    Timestamps {
        color: theme::COMMENT,
        repeat_mark: true,
        rows: (0..rows)
            .map(|row| RowTimestamp {
                row,
                text: format!("14:{:02}:{:02}", row / 4 / 60 % 60, row / 4 % 60).into(),
            })
            .collect(),
    }
}

/// The visual bell at its brightest over the text scene.
pub fn flash_scene() -> Frame {
    let mut frame = text_scene();
    frame.flash = 1.0;
    frame
}

/// The cursor guide on the cursor's row, across the padding too.
pub fn cursor_guide_scene() -> Frame {
    use theme::*;
    let mut b = FrameBuilder::new(24, 4);
    b.put_fg(0, 0, "$ make", FG);
    b.put_fg(1, 0, "cc -o kukka main.c", COMMENT);
    b.put_fg(2, 0, "$ ", FG);
    b.cursor(2, 2, CursorShape::Block);
    let row = CellRect {
        col: 0,
        row: 2,
        cols: 24,
        rows: 1,
    };
    b.frame.overlays.push(Overlay {
        kind: OverlayKind::CursorGuide,
        rect: row,
        color: Rgb::new(0xa6, 0xe8, 0xff),
    });
    b.finish()
}

/// A background image (a gradient in a dark frame) at 60 % over the default background,
/// in the padding too, not under the blue cells; text over it.
pub fn background_scene(id: u64, fit: ImageFit) -> Frame {
    use theme::*;
    let mut b = FrameBuilder::new(24, 5);
    b.put_fg(0, 0, "background image", FG);
    b.fill_bg(2, 4..14, BLUE);
    b.put(
        2,
        4,
        " own colour",
        Style {
            fg: BLACK,
            bg: BLUE,
            ..Style::default()
        },
    );
    b.put_fg(4, 0, "text stays readable", FG);
    let (width, height) = (40, 24);
    b.frame.new_images = vec![image(id, width, height, |x, y| {
        if x < 3 || y < 3 || x >= width - 3 || y >= height - 3 {
            [0x10, 0x10, 0x18, 255]
        } else {
            [(x * 255 / width) as u8, 0x60, (y * 255 / height) as u8, 255]
        }
    })];
    b.frame.background_image = Some(BackgroundImage {
        image_id: id,
        opacity: 0.6,
        fit,
    });
    b.finish()
}

pub fn transparent_scene() -> Frame {
    let mut b = FrameBuilder::new(16, 2);
    b.put_fg(0, 0, "see-through", theme::FG);
    b.fill_bg(1, 0..8, theme::BLUE);
    b.put(
        1,
        0,
        "opaque",
        Style {
            fg: theme::BLACK,
            bg: theme::BLUE,
            ..Style::default()
        },
    );
    b.frame.background_opacity = 0.5;
    b.finish()
}

/// Straight-alpha RGBA8 image from a per-pixel function of (x, y).
pub fn image(id: u64, width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> ImageData {
    let pixel = &pixel;
    let rgba: Vec<u8> = (0..height)
        .flat_map(|y| (0..width).flat_map(move |x| pixel(x, y)))
        .collect();
    ImageData {
        id,
        width,
        height,
        rgba: Arc::from(rgba),
    }
}

/// Red rising left to right, green top to bottom, opaque.
pub fn gradient(id: u64, width: u32, height: u32) -> ImageData {
    image(id, width, height, |x, y| {
        [
            (x * 255 / (width - 1)) as u8,
            (y * 255 / (height - 1)) as u8,
            160,
            255,
        ]
    })
}

/// Image `id` stretched over `cols` x `rows` cells from (`col`, `row`), as an iTerm2 image
/// is, for cells of `cell` px.
pub fn over_cells(
    id: u64,
    (col, row): (i32, i32),
    (cols, rows): (u32, u32),
    z: i32,
    cell: (u32, u32),
) -> ImagePlacement {
    ImagePlacement {
        image_id: id,
        col,
        row,
        offset: [0, 0],
        size: [cols * cell.0, rows * cell.1],
        source: None,
        z,
    }
}

/// A gradient image placed over 6x3 cells, half above text, for cells of `cell` px.
pub fn image_scene(cell: (u32, u32)) -> Frame {
    let mut b = FrameBuilder::new(16, 4);
    b.put_fg(1, 0, "text under image", theme::FG);
    b.frame.new_images = vec![gradient(7, 48, 24)];
    b.frame.images = vec![over_cells(7, (8, 0), (6, 3), 0, cell)];
    b.finish()
}

/// Inline images as the core places them during scrolling: one below text and scrolled
/// partly off the top (text, the block cursor and cell backgrounds beside it stay visible;
/// cell backgrounds under it are covered, as with kitty's negative z), one above text running
/// off the bottom and left edges, and a translucent one next to fully transparent pixels whose
/// colour is pure red (which must not bleed into its edge).
pub fn image_layers_scene(cell: (u32, u32)) -> Frame {
    use theme::*;
    let mut b = FrameBuilder::new(20, 5);
    b.put_fg(0, 0, "below: text on top", FG);
    b.fill_bg(1, 6..10, SELECTION);
    b.put_fg(1, 1, "cursor", YELLOW);
    b.cursor(3, 1, CursorShape::Block);
    b.put_fg(2, 11, "fading", GREEN);
    b.put_fg(3, 0, "above hides this", FG);
    let fade = image(3, 32, 8, |x, _| match x.checked_sub(16) {
        None => [255, 0, 0, 0],
        Some(x) => [40, 120, 220, (128 + x * 127 / 15) as u8],
    });
    b.frame.new_images = vec![gradient(1, 48, 36), gradient(2, 32, 24), fade];
    b.frame.images = vec![
        over_cells(1, (0, -1), (8, 3), -1, cell),
        over_cells(2, (-2, 3), (8, 3), 0, cell),
        over_cells(3, (10, 1), (9, 3), 0, cell),
    ];
    b.finish()
}

/// kitty graphics placements, for cells of `cell` px: a gradient under even the coloured
/// cell backgrounds (z below `Z_BELOW_BACKGROUNDS`), text over it; the bottom-right quadrant of
/// a four-colour image (a source rectangle) scaled over 2x2 cells, none of the other colours
/// at its edges; a dot at its natural size, half a cell into its cell; two overlapping squares
/// listed in reverse z order, the higher one on top.
pub fn image_kitty_scene(cell: (u32, u32)) -> Frame {
    use theme::*;
    let (cw, ch) = cell;
    let mut b = FrameBuilder::new(20, 4);
    b.put_fg(0, 0, "under backgrounds", FG);
    b.fill_bg(1, 2..6, SELECTION);
    b.put_fg(2, 0, "text on top", FG);
    let quadrants = image(2, 32, 32, |x, y| match (x < 16, y < 16) {
        (true, true) => [220, 60, 60, 255],
        (false, true) => [60, 200, 90, 255],
        (true, false) => [60, 110, 230, 255],
        (false, false) => [240, 200, 60, 255],
    });
    let dot = image(3, 20, 20, |x, y| {
        let (dx, dy) = (x as i32 * 2 - 19, y as i32 * 2 - 19);
        if dx * dx + dy * dy <= 361 {
            [250, 250, 250, 255]
        } else {
            [0, 0, 0, 0]
        }
    });
    let square = |id, rgba| image(id, 4, 4, move |_, _| rgba);
    b.frame.new_images = vec![
        gradient(1, 64, 32),
        quadrants,
        dot,
        square(4, [180, 120, 220, 255]),
        square(5, [90, 200, 200, 255]),
    ];
    let place = |image_id, (col, row), offset, size, source, z| ImagePlacement {
        image_id,
        col,
        row,
        offset,
        size,
        source,
        z,
    };
    b.frame.images = vec![
        place(
            1,
            (0, 0),
            [0, 0],
            [8 * cw, 3 * ch],
            None,
            Z_BELOW_BACKGROUNDS - 1,
        ),
        place(
            2,
            (10, 0),
            [0, 0],
            [2 * cw, 2 * ch],
            Some([16, 16, 16, 16]),
            0,
        ),
        place(3, (14, 0), [cw / 2, ch / 2], [20, 20], None, 0),
        // Listed higher z first: drawn lower z first, so 5 covers 4 where they overlap.
        place(5, (13, 2), [cw / 2, 0], [2 * cw, ch], None, 2),
        place(4, (12, 2), [0, ch / 2], [2 * cw, ch], None, 1),
    ];
    b.finish()
}

/// Nerd Font icons: a rounded powerline segment with an icon, icons followed by a space
/// (allowed a second cell) and by other icons (one cell each), a stretched flame, bold.
pub fn icons_scene() -> Frame {
    use theme::*;
    let mut b = FrameBuilder::new(24, 4);
    let seg = Style {
        fg: BLACK,
        bg: BLUE,
        ..Style::default()
    };
    let cap = Style {
        fg: BLUE,
        bg: BG,
        ..Style::default()
    };
    let mut col = b.put(0, 0, "\u{E0B6}", cap);
    col = b.put(0, col, "\u{F418} main", seg);
    col = b.put(0, col, "\u{E0B4}", cap);
    b.put_fg(0, col + 1, "\u{E5FF} src", YELLOW);
    let col = b.put_fg(1, 0, "\u{F413} wide", CYAN);
    b.put_fg(1, col + 1, "\u{F418}\u{E712}\u{E5FF}|", GREEN);
    let flame = Style {
        fg: ORANGE,
        bg: SELECTION,
        ..Style::default()
    };
    let col = b.put(2, 0, " fire ", flame);
    let col = b.put(
        2,
        col,
        "\u{E0C0}",
        Style {
            fg: SELECTION,
            bg: BG,
            ..Style::default()
        },
    );
    b.put_fg(2, col + 1, "\u{2630} menu", FG);
    b.put(
        3,
        0,
        "\u{F418} bold \u{E712}",
        Style {
            attrs: Attrs::BOLD,
            ..style(PURPLE)
        },
    );
    b.finish()
}

/// Colour pairs for comparing text weight with other renderers (`text_parity`): the theme's
/// light on dark, white on black, black on white, a light theme's dark grey on near white,
/// and a colour on each kind of background.
pub fn parity_scene() -> Frame {
    use theme::*;
    const SAMPLE: &str = "Hamburgefonstiv 0123 {}";
    let pairs = [
        (FG, BG),
        (Rgb::new(255, 255, 255), Rgb::new(0, 0, 0)),
        (Rgb::new(0, 0, 0), Rgb::new(255, 255, 255)),
        (Rgb::new(0x38, 0x3a, 0x42), Rgb::new(0xfa, 0xfa, 0xfa)),
        (GREEN, BG),
        (Rgb::new(0x42, 0x71, 0xae), Rgb::new(255, 255, 255)),
    ];
    let mut b = FrameBuilder::new(SAMPLE.len() as u16, pairs.len() as u16);
    for (row, (fg, bg)) in pairs.into_iter().enumerate() {
        b.fill_bg(row as u16, 0..SAMPLE.len() as u16, bg);
        b.put(
            row as u16,
            0,
            SAMPLE,
            Style {
                fg,
                bg,
                ..Style::default()
            },
        );
    }
    b.finish()
}

/// Everything at once, for eyeballing with the `frame_png` example.
pub fn showcase() -> Frame {
    use theme::*;
    let mut b = FrameBuilder::new(64, 22);
    let seg = |fg, bg| Style {
        fg,
        bg,
        ..Style::default()
    };
    let mut col = b.put(0, 0, " kukka ", seg(BLACK, GREEN));
    col = b.put(0, col, "\u{E0B0}", seg(GREEN, BLUE));
    col = b.put(0, col, " ~/dev/kukka ", seg(BLACK, BLUE));
    col = b.put(0, col, "\u{E0B0}", seg(BLUE, SELECTION));
    col = b.put(0, col, "  main ", seg(FG, SELECTION));
    b.put(0, col, "\u{E0B0}", seg(SELECTION, BG));

    let kw = Style {
        attrs: Attrs::BOLD,
        ..style(PURPLE)
    };
    let mut col = b.put(2, 0, "fn ", kw);
    col = b.put_fg(2, col, "render", BLUE);
    col = b.put_fg(2, col, "(&mut self, frame: &", FG);
    col = b.put_fg(2, col, "Frame", YELLOW);
    col = b.put_fg(2, col, ") -> ", FG);
    col = b.put_fg(2, col, "Result", YELLOW);
    b.put_fg(2, col, "<()> {", FG);
    let mut col = b.put_fg(3, 4, "if ", PURPLE);
    col = b.put_fg(3, col, "a != b && c >= d || e == f ", FG);
    b.put(
        3,
        col,
        "// ligatures ->",
        Style {
            attrs: Attrs::ITALIC,
            ..style(COMMENT)
        },
    );
    b.put_fg(4, 0, "}", FG);

    let mut col = 0;
    for (name, color) in [
        ("red", RED),
        ("orange", ORANGE),
        ("yellow", YELLOW),
        ("green", GREEN),
        ("cyan", CYAN),
        ("blue", BLUE),
        ("purple", PURPLE),
    ] {
        col = b.put_fg(6, col, name, color) + 1;
    }
    let bold = Style {
        attrs: Attrs::BOLD,
        ..style(FG)
    };
    let col = b.put(6, col, "bold", bold);
    b.put(
        6,
        col + 1,
        "italic",
        Style {
            attrs: Attrs::ITALIC,
            ..style(FG)
        },
    );

    let mut col = 0;
    for (name, underline) in [
        ("single", Underline::Single),
        ("double", Underline::Double),
        ("curly", Underline::Curly),
        ("dotted", Underline::Dotted),
        ("dashed", Underline::Dashed),
    ] {
        col = b.put(
            7,
            col,
            name,
            Style {
                underline,
                underline_color: Some(RED),
                ..style(FG)
            },
        ) + 1;
    }
    let col = b.put(
        7,
        col,
        "struck",
        Style {
            attrs: Attrs::STRIKETHROUGH,
            ..style(FG)
        },
    );
    b.put(
        7,
        col + 1,
        "link",
        Style {
            attrs: Attrs::HYPERLINK | Attrs::HOVERED_LINK,
            ..style(BLUE)
        },
    );

    b.put_fg(9, 0, "日本語 中文 한국어 Ελληνικά Кириллица", FG);
    b.put_fg(10, 0, "😀 👍🏽 🇫🇮 ❤️ 🦀 ✨ 👨‍👩‍👧", FG);

    let boxes = [
        "╭──────────╮ ┌──┬──┐ ╔══╦══╗ ┏━━┳━━┓  ▁▂▃▄▅▆▇█ ░▒▓█",
        "│ rounded  │ ├──┼──┤ ╠══╬══╣ ┣━━╋━━┫  ▖▗▘▙▚▛▜▝▞▟",
        "╰──────────╯ └──┴──┘ ╚══╩══╝ ┗━━┻━━┛  ⣿⡇⠿⢸ 🬀🬁🬂🬃🬞🬭",
    ];
    for (i, line) in boxes.iter().enumerate() {
        b.put_fg(12 + i as u16, 0, line, CYAN);
    }

    b.put_fg(16, 0, "  match the search, match again", FG);
    b.frame.overlays = vec![
        Overlay {
            kind: OverlayKind::SearchMatch,
            rect: CellRect {
                col: 2,
                row: 16,
                cols: 5,
                rows: 1,
            },
            color: YELLOW,
        },
        Overlay {
            kind: OverlayKind::ActiveSearchMatch,
            rect: CellRect {
                col: 20,
                row: 16,
                cols: 5,
                rows: 1,
            },
            color: ORANGE,
        },
        Overlay {
            kind: OverlayKind::PromptMark {
                success: Some(true),
            },
            rect: CellRect {
                col: 0,
                row: 18,
                cols: 1,
                rows: 1,
            },
            color: GREEN,
        },
    ];
    let sel = Style {
        bg: SELECTION,
        ..style(FG)
    };
    let col = b.put_fg(17, 0, "some ", FG);
    b.put(17, col, "selected text", sel);
    let col = b.put_fg(18, 0, "$ ", GREEN);
    let col = b.put_fg(18, col, "cargo run --example frame_png", FG);
    b.cursor(col, 18, CursorShape::Block);
    b.finish()
}

/// A full screen of syntax-coloured code, for timing (`frame_png --bench`).
pub fn busy_scene(cols: u16, rows: u16) -> Frame {
    let mut b = FrameBuilder::new(cols, rows);
    b.frame.rows = busy_rows(cols, rows, 0);
    b.cursor(0, rows - 1, CursorShape::Block);
    b.finish()
}

/// `rows` rows of syntax-coloured code; another `seed` gives other rows.
pub fn busy_rows(cols: u16, rows: u16, seed: u16) -> Vec<Row> {
    use theme::*;
    const WORDS: [&str; 24] = [
        "fn",
        "let",
        "mut",
        "self",
        "frame",
        "->",
        "=>",
        "!=",
        "==",
        "Result<()>",
        "Vec<u8>",
        "match",
        "Some(x)",
        "None",
        "{",
        "}",
        "&&",
        "||",
        "0x1F",
        "\"text\"",
        "impl",
        "0..n",
        "where",
        "println!",
    ];
    const COLORS: [Rgb; 9] = [FG, PURPLE, BLUE, YELLOW, GREEN, ORANGE, CYAN, RED, COMMENT];
    let mut b = FrameBuilder::new(cols, rows);
    let mut seed = 0x2545_f491_u32 ^ u32::from(seed).wrapping_mul(0x9e37_79b9);
    let mut next = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize % n
    };
    for row in 0..rows {
        let mut col = next(8) as u16;
        while col < cols {
            let style = Style {
                attrs: if next(10) == 0 {
                    Attrs::BOLD
                } else {
                    Attrs::empty()
                },
                ..style(COLORS[next(9)])
            };
            col = b.put(row, col, WORDS[next(WORDS.len())], style) + 1;
        }
    }
    b.frame.rows
}

pub fn write_png(path: &Path, image: &Image) {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).unwrap();
    }
    let file = std::fs::File::create(path).unwrap();
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&image.rgba).unwrap();
}

pub fn read_png(path: &Path) -> Option<Image> {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).ok()?));
    let mut reader = decoder.read_info().ok()?;
    let mut rgba = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut rgba).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    rgba.truncate(info.buffer_size());
    Some(Image {
        width: info.width,
        height: info.height,
        rgba,
    })
}
