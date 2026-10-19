//! Geometry of the custom title bar: tab strip plus caption buttons, laid out the way
//! Windows Terminal does it (tabs from the left, a new-tab button, free drag space, then
//! minimize / maximize / close at the right edge). Pure layout and hit testing; drawing is
//! in `win::paint`, the Win32 hit-test mapping in `win::frame`.

use crate::geometry::{Rect, Scale};

/// Tab strip height in DIPs (Windows Terminal: 40).
pub const STRIP_HEIGHT: f32 = 40.0;
/// Windows 11 caption button size in DIPs.
pub const CAPTION_BUTTON_WIDTH: f32 = 46.0;
const TAB_TOP: f32 = 8.0;
const TAB_LEFT: f32 = 8.0;
const TAB_MAX_WIDTH: f32 = 240.0;
const TAB_MIN_WIDTH: f32 = 80.0;
/// Below this width only the selected tab shows its close button.
const TAB_CLOSE_MIN_WIDTH: f32 = 120.0;
const TAB_CLOSE_SIZE: f32 = 24.0;
const TAB_CLOSE_RIGHT: f32 = 6.0;
const NEW_TAB_WIDTH: f32 = 40.0;
const NEW_TAB_HEIGHT: f32 = 32.0;
/// Always leave this much empty strip to grab the window by.
const MIN_DRAG_WIDTH: f32 = 46.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptionButton {
    Minimize,
    Maximize,
    Close,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChromeHit {
    /// Not on the strip (terminal area).
    #[default]
    None,
    /// Empty strip area: drags the window, double-click maximizes.
    Caption,
    Tab(usize),
    TabClose(usize),
    NewTab,
    Button(CaptionButton),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabSlot {
    pub rect: Rect,
    pub close: Option<Rect>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChromeLayout {
    pub strip: Rect,
    pub tabs: Vec<TabSlot>,
    pub new_tab: Rect,
    /// Minimize, maximize, close (left to right); empty when the window has no buttons.
    pub buttons: Vec<(CaptionButton, Rect)>,
}

#[derive(Clone, Copy, Debug)]
pub struct ChromeParams {
    pub width: f32,
    pub scale: Scale,
    pub tab_count: usize,
    pub selected: usize,
    /// Quake/dropdown windows have no caption buttons.
    pub caption_buttons: bool,
    /// Fullscreen hides the strip entirely.
    pub visible: bool,
}

impl ChromeLayout {
    pub fn compute(p: &ChromeParams) -> Self {
        if !p.visible {
            return Self::default();
        }
        let s = p.scale;
        let strip = Rect::new(0.0, 0.0, p.width, s.px(STRIP_HEIGHT));

        let mut buttons = Vec::new();
        if p.caption_buttons {
            let bw = s.px(CAPTION_BUTTON_WIDTH);
            let mut x = p.width - 3.0 * bw;
            for button in [
                CaptionButton::Minimize,
                CaptionButton::Maximize,
                CaptionButton::Close,
            ] {
                buttons.push((button, Rect::new(x, 0.0, bw, strip.h)));
                x += bw;
            }
        }
        let buttons_left = buttons.first().map_or(p.width, |(_, r)| r.x);

        let left = s.px(TAB_LEFT);
        let new_tab_w = s.px(NEW_TAB_WIDTH);
        let available = (buttons_left - left - new_tab_w - s.px(MIN_DRAG_WIDTH)).max(0.0);
        let n = p.tab_count.max(1) as f32;
        let tab_w = (available / n)
            .clamp(s.px(TAB_MIN_WIDTH), s.px(TAB_MAX_WIDTH))
            .floor();
        let tab_top = s.px(TAB_TOP);
        let tab_h = strip.h - tab_top;

        let close_size = s.px(TAB_CLOSE_SIZE);
        let tabs = (0..p.tab_count)
            .map(|i| {
                let rect = Rect::new(left + i as f32 * tab_w, tab_top, tab_w, tab_h);
                let show_close = tab_w >= s.px(TAB_CLOSE_MIN_WIDTH) || i == p.selected;
                let close = show_close.then(|| {
                    Rect::new(
                        rect.right() - s.px(TAB_CLOSE_RIGHT) - close_size,
                        rect.y + (rect.h - close_size) / 2.0,
                        close_size,
                        close_size,
                    )
                });
                TabSlot { rect, close }
            })
            .collect::<Vec<_>>();

        let tabs_right = left + p.tab_count as f32 * tab_w;
        let new_h = s.px(NEW_TAB_HEIGHT).min(tab_h);
        let new_tab = Rect::new(
            tabs_right,
            tab_top + (tab_h - new_h) / 2.0,
            new_tab_w,
            new_h,
        );

        Self {
            strip,
            tabs,
            new_tab,
            buttons,
        }
    }

    pub fn height(&self) -> f32 {
        self.strip.h
    }

    #[cfg(test)]
    pub fn button_rect(&self, button: CaptionButton) -> Option<Rect> {
        self.buttons
            .iter()
            .find(|(b, _)| *b == button)
            .map(|(_, r)| *r)
    }

    /// Index of the tab slot under `x`, clamped to the existing tabs (live drag reorder).
    pub fn tab_slot_at(&self, x: f32) -> Option<usize> {
        let last = self.tabs.len().checked_sub(1)?;
        Some(
            self.tabs
                .iter()
                .position(|t| x < t.rect.right())
                .unwrap_or(last),
        )
    }

    /// Hit test in client pixels. Caption buttons span the full strip height (Fitts's law:
    /// the top-right pixel of a maximized window must hit close).
    pub fn hit(&self, x: f32, y: f32) -> ChromeHit {
        if !self.strip.contains(x, y) {
            return ChromeHit::None;
        }
        for (button, rect) in &self.buttons {
            if rect.contains(x, y) {
                return ChromeHit::Button(*button);
            }
        }
        for (i, tab) in self.tabs.iter().enumerate() {
            if tab.rect.contains(x, y) {
                if tab.close.is_some_and(|c| c.contains(x, y)) {
                    return ChromeHit::TabClose(i);
                }
                return ChromeHit::Tab(i);
            }
        }
        if self.new_tab.contains(x, y) {
            return ChromeHit::NewTab;
        }
        ChromeHit::Caption
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(width: f32, tabs: usize) -> ChromeParams {
        ChromeParams {
            width,
            scale: Scale(1.0),
            tab_count: tabs,
            selected: 0,
            caption_buttons: true,
            visible: true,
        }
    }

    #[test]
    fn buttons_hug_the_right_edge() {
        let l = ChromeLayout::compute(&params(1000.0, 1));
        let close = l.button_rect(CaptionButton::Close).unwrap();
        assert_eq!(close.right(), 1000.0);
        assert_eq!(l.hit(999.0, 0.0), ChromeHit::Button(CaptionButton::Close));
        assert_eq!(
            l.hit(1000.0 - 46.0 - 1.0, 20.0),
            ChromeHit::Button(CaptionButton::Maximize)
        );
    }

    #[test]
    fn tabs_shrink_but_keep_drag_space() {
        let l = ChromeLayout::compute(&params(1000.0, 20));
        let last = l.tabs.last().unwrap().rect;
        assert_eq!(last.w, TAB_MIN_WIDTH);
        let few = ChromeLayout::compute(&params(1000.0, 2));
        assert_eq!(few.tabs[0].rect.w, TAB_MAX_WIDTH);
        let drag_x = few.new_tab.right() + 10.0;
        assert_eq!(few.hit(drag_x, 20.0), ChromeHit::Caption);
        // Above the tabs is drag space too (Windows Terminal behaviour).
        assert_eq!(few.hit(20.0, 2.0), ChromeHit::Caption);
    }

    #[test]
    fn tab_and_close_hits() {
        let l = ChromeLayout::compute(&params(1200.0, 3));
        let tab1 = l.tabs[1];
        assert_eq!(l.hit(tab1.rect.x + 5.0, 30.0), ChromeHit::Tab(1));
        let (cx, cy) = tab1.close.unwrap().center();
        assert_eq!(l.hit(cx, cy), ChromeHit::TabClose(1));
        let (nx, ny) = l.new_tab.center();
        assert_eq!(l.hit(nx, ny), ChromeHit::NewTab);
        assert_eq!(l.hit(10.0, 100.0), ChromeHit::None);
    }

    #[test]
    fn narrow_tabs_hide_close_except_selected() {
        let l = ChromeLayout::compute(&params(700.0, 6));
        assert!(l.tabs[0].close.is_some());
        assert!(l.tabs[1].close.is_none());
    }

    #[test]
    fn tab_slot_clamps() {
        let l = ChromeLayout::compute(&params(1200.0, 3));
        assert_eq!(l.tab_slot_at(-50.0), Some(0));
        assert_eq!(l.tab_slot_at(l.tabs[1].rect.x + 1.0), Some(1));
        assert_eq!(l.tab_slot_at(5000.0), Some(2));
        assert_eq!(
            ChromeLayout::compute(&params(1200.0, 0)).tab_slot_at(10.0),
            None
        );
    }

    #[test]
    fn scales_with_dpi() {
        let mut p = params(2000.0, 1);
        p.scale = Scale(1.5);
        let l = ChromeLayout::compute(&p);
        assert_eq!(l.height(), 60.0);
        assert_eq!(l.button_rect(CaptionButton::Close).unwrap().w, 69.0);
    }

    #[test]
    fn hidden_in_fullscreen() {
        let mut p = params(1000.0, 1);
        p.visible = false;
        let l = ChromeLayout::compute(&p);
        assert_eq!(l.height(), 0.0);
        assert_eq!(l.hit(10.0, 0.0), ChromeHit::None);
    }
}
