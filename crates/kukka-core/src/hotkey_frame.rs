//! Where the hotkey window goes on a screen for `[hotkey] position` and `size`: one rule for
//! the frontends and for kukka's GNOME Shell extension, which has a JavaScript copy that
//! its test checks against the same table (`hotkey_frame/cases.json`).

use crate::config::HotkeyPosition;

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

/// The frame of the hotkey window. `work` is the part of the screen without panels and
/// docks, `screen` the whole screen (for `fullscreen`). `percent` (10 to 100) is the share
/// of the work area: the height for `top` and `bottom`, the width for `left` and `right`,
/// both for `center`. Sizes and offsets from the work area are rounded half away from zero;
/// an offset is never negative, so the result is the same for negative coordinates.
pub fn hotkey_frame(position: HotkeyPosition, percent: u8, work: Frame, screen: Frame) -> Frame {
    let share = f64::from(percent.clamp(10, 100)) / 100.0;
    let (width, height) = ((work.width * share).round(), (work.height * share).round());
    match position {
        HotkeyPosition::Top => Frame { height, ..work },
        HotkeyPosition::Bottom => Frame {
            y: work.y + (work.height - height),
            height,
            ..work
        },
        HotkeyPosition::Left => Frame { width, ..work },
        HotkeyPosition::Right => Frame {
            x: work.x + (work.width - width),
            width,
            ..work
        },
        HotkeyPosition::Center => Frame {
            x: work.x + ((work.width - width) / 2.0).round(),
            y: work.y + ((work.height - height) / 2.0).round(),
            width,
            height,
        },
        HotkeyPosition::Fullscreen => screen,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    struct Case {
        position: String,
        size: u8,
        work: [f64; 4],
        screen: [f64; 4],
        frame: [f64; 4],
    }

    #[derive(serde::Deserialize)]
    struct Cases {
        cases: Vec<Case>,
    }

    fn frame([x, y, width, height]: [f64; 4]) -> Frame {
        Frame::new(x, y, width, height)
    }

    #[test]
    fn frames_of_the_shared_table() {
        let table: Cases = serde_json::from_str(include_str!("hotkey_frame/cases.json")).unwrap();
        assert!(table.cases.len() > 10);
        for case in table.cases {
            let position = [
                HotkeyPosition::Top,
                HotkeyPosition::Bottom,
                HotkeyPosition::Left,
                HotkeyPosition::Right,
                HotkeyPosition::Center,
                HotkeyPosition::Fullscreen,
            ]
            .into_iter()
            .find(|p| p.as_str() == case.position)
            .unwrap();
            let got = hotkey_frame(position, case.size, frame(case.work), frame(case.screen));
            assert_eq!(got, frame(case.frame), "{} {}%", case.position, case.size);
        }
    }
}
