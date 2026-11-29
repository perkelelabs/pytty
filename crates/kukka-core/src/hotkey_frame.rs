//! Where the hotkey window goes on a screen for `[hotkey] position`, `height` and `width`:
//! one rule for the frontends and for kukka's GNOME Shell extension, which has a JavaScript
//! copy that its test checks against the same table (`hotkey_frame/cases.json`).
//!
//! A height or width in rows or columns is the size of the whole window: the cells, the
//! padding around them, and the chrome that always shows (the tab strip of Windows). The
//! timestamp column is inside the columns, and a tab bar that shows with two tabs or more
//! is inside the rows: the window keeps its size, the terminal gets less (ADR 0001).

use crate::config::{HotkeyConfig, HotkeyPosition, PercentOrCount};

/// A rectangle in the caller's units (Windows: physical pixels, Linux: logical pixels).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Frame {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// The height or the width of the hotkey window as the frame rule takes it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Length {
    /// A share of the work area: above 0, at most 1.
    Share(f64),
    /// A size in the units of the frame.
    Pixels(f64),
}

impl Length {
    /// The size along a side of the work area that is `whole` long, never more than it.
    fn of(self, whole: f64) -> f64 {
        let size = match self {
            Self::Share(share) => whole * share,
            Self::Pixels(pixels) => pixels,
        };
        size.round().min(whole)
    }
}

/// The cells of the hotkey window's font at the scale of the screen where it shows: how
/// rows and columns become pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cells {
    /// One cell, in device pixels.
    pub width: u32,
    pub height: u32,
    /// What the window adds to the columns (the padding at both sides) and to the rows (the
    /// padding, and a tab strip that always shows), in device pixels.
    pub extra_width: u32,
    pub extra_height: u32,
    /// Device pixels in one unit of the frame: 1 for a frame in device pixels.
    pub scale: f64,
}

impl Cells {
    /// `count` cells of `cell` device pixels with `extra` around them, in whole units of the
    /// frame that hold them all.
    fn pixels(self, count: u16, cell: u32, extra: u32) -> f64 {
        ((f64::from(count) * f64::from(cell) + f64::from(extra)) / self.scale).ceil()
    }
}

/// The height and the width of the hotkey window of `config` (their defaults follow the
/// position): a percentage is a share of the work area, rows and columns are pixels of
/// `cells`.
pub fn hotkey_lengths(config: &HotkeyConfig, cells: Cells) -> (Length, Length) {
    let length = |size, cell, extra| match size {
        PercentOrCount::Percent(percent) => Length::Share(f64::from(percent) / 100.0),
        PercentOrCount::Count(count) => Length::Pixels(cells.pixels(count, cell, extra)),
    };
    (
        length(config.height_in_effect(), cells.height, cells.extra_height),
        length(config.width_in_effect(), cells.width, cells.extra_width),
    )
}

/// The frame of the hotkey window. `work` is the part of the screen without panels and
/// docks, `screen` the whole screen (for `fullscreen`). A height or width is never more
/// than the work area. A window that is smaller than the work area along its edge is at the
/// centre of that edge; `center` is at the centre both ways. Sizes and offsets from the
/// work area are rounded half away from zero; an offset is never negative, so the result is
/// the same for negative coordinates.
pub fn hotkey_frame(
    position: HotkeyPosition,
    height: Length,
    width: Length,
    work: Frame,
    screen: Frame,
) -> Frame {
    let (width, height) = (width.of(work.width), height.of(work.height));
    let center_x = work.x + ((work.width - width) / 2.0).round();
    let center_y = work.y + ((work.height - height) / 2.0).round();
    let at = |x, y| Frame::new(x, y, width, height);
    match position {
        HotkeyPosition::Top => at(center_x, work.y),
        HotkeyPosition::Bottom => at(center_x, work.y + (work.height - height)),
        HotkeyPosition::Left => at(work.x, center_y),
        HotkeyPosition::Right => at(work.x + (work.width - width), center_y),
        HotkeyPosition::Center => at(center_x, center_y),
        HotkeyPosition::Fullscreen => screen,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, serde::Deserialize)]
    struct JsonLength {
        share: Option<f64>,
        pixels: Option<f64>,
    }

    impl JsonLength {
        fn length(self) -> Length {
            match (self.share, self.pixels) {
                (Some(share), None) => Length::Share(share),
                (None, Some(pixels)) => Length::Pixels(pixels),
                _ => panic!("a length is a share or pixels: {self:?}"),
            }
        }
    }

    #[derive(serde::Deserialize)]
    struct Case {
        position: String,
        height: JsonLength,
        width: JsonLength,
        work: [f64; 4],
        screen: [f64; 4],
        frame: [f64; 4],
    }

    #[derive(serde::Deserialize)]
    struct Size {
        height: JsonLength,
        width: JsonLength,
    }

    #[derive(serde::Deserialize)]
    struct Cases {
        defaults: std::collections::BTreeMap<String, Size>,
        cases: Vec<Case>,
    }

    const POSITIONS: [HotkeyPosition; 6] = [
        HotkeyPosition::Top,
        HotkeyPosition::Bottom,
        HotkeyPosition::Left,
        HotkeyPosition::Right,
        HotkeyPosition::Center,
        HotkeyPosition::Fullscreen,
    ];

    /// Cells of 10x20 device pixels with 12 around them, at scale 2.
    const CELLS: Cells = Cells {
        width: 10,
        height: 20,
        extra_width: 12,
        extra_height: 12,
        scale: 2.0,
    };

    fn table() -> Cases {
        serde_json::from_str(include_str!("hotkey_frame/cases.json")).unwrap()
    }

    fn position(name: &str) -> HotkeyPosition {
        POSITIONS.into_iter().find(|p| p.as_str() == name).unwrap()
    }

    fn frame([x, y, width, height]: [f64; 4]) -> Frame {
        Frame::new(x, y, width, height)
    }

    #[test]
    fn frames_of_the_shared_table() {
        let table = table();
        assert!(table.cases.len() > 20);
        for case in table.cases {
            let (height, width) = (case.height.length(), case.width.length());
            let got = hotkey_frame(
                position(&case.position),
                height,
                width,
                frame(case.work),
                frame(case.screen),
            );
            assert_eq!(
                got,
                frame(case.frame),
                "{} {height:?} x {width:?}",
                case.position
            );
        }
    }

    /// The table's defaults are the core's: a config that sets neither option.
    #[test]
    fn defaults_of_the_shared_table() {
        let defaults = table().defaults;
        assert_eq!(defaults.len(), POSITIONS.len());
        for position in POSITIONS {
            let config = HotkeyConfig {
                position,
                ..HotkeyConfig::default()
            };
            let size = &defaults[position.as_str()];
            assert_eq!(
                hotkey_lengths(&config, CELLS),
                (size.height.length(), size.width.length()),
                "{}",
                position.as_str()
            );
        }
    }

    /// Neither option set: each position has the frame that a window of 40 % had before
    /// the two options (a work area of 1600x968 under a top bar of 32 pixels).
    #[test]
    fn neither_option_gives_forty_percent() {
        let work = Frame::new(1920.0, 32.0, 1600.0, 968.0);
        let screen = Frame::new(1920.0, 0.0, 1600.0, 1000.0);
        for (position, expected) in [
            (HotkeyPosition::Top, [1920.0, 32.0, 1600.0, 387.0]),
            (HotkeyPosition::Bottom, [1920.0, 613.0, 1600.0, 387.0]),
            (HotkeyPosition::Left, [1920.0, 32.0, 640.0, 968.0]),
            (HotkeyPosition::Right, [2880.0, 32.0, 640.0, 968.0]),
            (HotkeyPosition::Center, [2400.0, 323.0, 640.0, 387.0]),
            (HotkeyPosition::Fullscreen, [1920.0, 0.0, 1600.0, 1000.0]),
        ] {
            let config = HotkeyConfig {
                position,
                ..HotkeyConfig::default()
            };
            let (height, width) = hotkey_lengths(&config, CELLS);
            assert_eq!(
                hotkey_frame(position, height, width, work, screen),
                frame(expected),
                "{}",
                position.as_str()
            );
        }
    }

    /// Rows and columns are the cells, the padding and the chrome, in whole units of the
    /// frame that hold them: here 30 rows of 20 device pixels, 160 columns of 10.
    #[test]
    fn rows_and_columns_become_pixels() {
        let config = HotkeyConfig {
            height: Some(PercentOrCount::Count(30)),
            width: Some(PercentOrCount::Count(160)),
            ..HotkeyConfig::default()
        };
        assert_eq!(
            hotkey_lengths(&config, CELLS),
            (Length::Pixels(306.0), Length::Pixels(806.0))
        );
        // At scale 1.5 a cell of 15 device pixels: (7 * 15 + 9) / 1.5 = 76 logical pixels.
        let cells = Cells {
            width: 15,
            height: 15,
            extra_width: 9,
            extra_height: 9,
            scale: 1.5,
        };
        let seven = HotkeyConfig {
            height: Some(PercentOrCount::Count(7)),
            width: Some(PercentOrCount::Percent(55)),
            ..HotkeyConfig::default()
        };
        assert_eq!(
            hotkey_lengths(&seven, cells),
            (Length::Pixels(76.0), Length::Share(0.55))
        );
        // Not a whole number of units: one more, so that all cells fit.
        let cells = Cells {
            scale: 1.25,
            ..cells
        };
        assert_eq!(hotkey_lengths(&seven, cells).0, Length::Pixels(92.0));
    }
}
