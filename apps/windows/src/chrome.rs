//! Geometry of the custom title bar: tab strip plus caption buttons, laid out the way
//! Windows Terminal does it (tabs from the left, a new-tab button, free drag space, then
//! a settings button and minimize / maximize / close at the right edge), and below it the config problem banner
//! while the config has problems (`ProblemBanner`: the first problem, the button of its fix
//! and a second button). Pure layout and hit testing; drawing is in `win::paint`, the Win32
//! hit-test mapping in `win::frame`.

use pytty_core::config::ProblemBanner;

use crate::geometry::{Rect, Scale};

/// Tab strip height in DIPs (Windows Terminal: 40).
pub const STRIP_HEIGHT: f32 = 40.0;
/// Config problem banner height in DIPs. As on Linux, it takes its rows from the panes of an
/// open window and of the hotkey window: the window keeps its size. A new normal window adds
/// it to the rows of `[window]`.
pub const BANNER_HEIGHT: f32 = 40.0;
/// Space at the left and right of the banner and between its parts, in DIPs.
pub const BANNER_PADDING: f32 = 8.0;
const BANNER_ICON: f32 = 16.0;
const BANNER_BUTTON_HEIGHT: f32 = 28.0;
/// The width of a character of the 12 DIP semibold label of a banner button, about, and the
/// space at the two sides of the label.
const BANNER_CHAR_WIDTH: f32 = 7.0;
const BANNER_LABEL_SPACE: f32 = 24.0;
const BANNER_BUTTON_MIN_WIDTH: f32 = 80.0;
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
const SETTINGS_WIDTH: f32 = 40.0;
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
    /// The gear that opens the settings.
    Settings,
    Button(CaptionButton),
    /// The config problem banner outside its buttons: does nothing.
    Banner,
    /// The fix of the first problem in the banner ("Remove", "Reset to the Default").
    BannerFix,
    /// The second button of the banner: "Open Configuration" or "Show Problems".
    BannerButton,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabSlot {
    pub rect: Rect,
    pub close: Option<Rect>,
}

/// The config problem banner: a warning icon, the problem, the button of its fix (when it has
/// one) and the second button.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BannerLayout {
    pub rect: Rect,
    pub icon: Rect,
    pub text: Rect,
    pub fix: Option<Rect>,
    pub button: Rect,
}

/// The buttons of the banner, as the widths of their labels in DIPs ([`label_width`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BannerButtons {
    pub fix: Option<f32>,
    pub more: f32,
}

impl BannerButtons {
    pub fn of(banner: &ProblemBanner) -> Self {
        Self {
            fix: banner.fix.as_ref().map(|fix| label_width(fix.label)),
            more: label_width(banner.more.label()),
        }
    }
}

/// The width of a banner button with `label`, in DIPs.
pub fn label_width(label: &str) -> f32 {
    let text = BANNER_CHAR_WIDTH * label.chars().count() as f32;
    (text + BANNER_LABEL_SPACE).max(BANNER_BUTTON_MIN_WIDTH)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChromeLayout {
    pub strip: Rect,
    pub tabs: Vec<TabSlot>,
    pub new_tab: Rect,
    /// Left of the caption buttons; empty in a window without them.
    pub settings: Rect,
    /// Minimize, maximize, close (left to right); empty when the window has no buttons.
    pub buttons: Vec<(CaptionButton, Rect)>,
    pub banner: Option<BannerLayout>,
}

#[derive(Clone, Copy, Debug)]
pub struct ChromeParams {
    pub width: f32,
    pub scale: Scale,
    pub tab_count: usize,
    pub selected: usize,
    /// Quake/dropdown windows have no caption buttons.
    pub caption_buttons: bool,
    /// Show the `+` new-tab button and the settings button (`window.tab_bar_buttons`).
    pub show_buttons: bool,
    /// Fullscreen hides the strip entirely.
    pub visible: bool,
    /// The config has problems: the banner with these buttons shows below the strip, also in
    /// fullscreen.
    pub banner: Option<BannerButtons>,
}

impl ChromeLayout {
    pub fn compute(p: &ChromeParams) -> Self {
        let mut layout = if p.visible {
            Self::strip(p)
        } else {
            Self::default()
        };
        if let Some(buttons) = p.banner {
            layout.banner = Some(BannerLayout::compute(
                p.width,
                layout.strip.h,
                p.scale,
                buttons,
            ));
        }
        layout
    }

    fn strip(p: &ChromeParams) -> Self {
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
        let caption_left = buttons.first().map_or(p.width, |(_, r)| r.x);
        let settings = if p.show_buttons && p.caption_buttons {
            let (w, h) = (s.px(SETTINGS_WIDTH), s.px(NEW_TAB_HEIGHT).min(strip.h));
            Rect::new(caption_left - w, (strip.h - h) / 2.0, w, h)
        } else {
            Rect::default()
        };
        let buttons_left = caption_left - settings.w;

        let left = s.px(TAB_LEFT);
        let new_tab_w = if p.show_buttons {
            s.px(NEW_TAB_WIDTH)
        } else {
            0.0
        };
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
        let new_tab = if p.show_buttons {
            let new_h = s.px(NEW_TAB_HEIGHT).min(tab_h);
            Rect::new(
                tabs_right,
                tab_top + (tab_h - new_h) / 2.0,
                new_tab_w,
                new_h,
            )
        } else {
            Rect::default()
        };

        Self {
            strip,
            tabs,
            new_tab,
            settings,
            buttons,
            banner: None,
        }
    }

    /// Where the terminal starts: below the strip and the banner.
    pub fn height(&self) -> f32 {
        self.strip.h + self.banner.map_or(0.0, |b| b.rect.h)
    }

    /// The tab strip alone, without the banner below it.
    pub fn strip_height(&self) -> f32 {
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
        if let Some(banner) = self.banner.filter(|b| b.rect.contains(x, y)) {
            return if banner.button.contains(x, y) {
                ChromeHit::BannerButton
            } else if banner.fix.is_some_and(|fix| fix.contains(x, y)) {
                ChromeHit::BannerFix
            } else {
                ChromeHit::Banner
            };
        }
        if !self.strip.contains(x, y) {
            return ChromeHit::None;
        }
        for (button, rect) in &self.buttons {
            if rect.contains(x, y) {
                return ChromeHit::Button(*button);
            }
        }
        // Before the tabs: many of them go on under the buttons.
        if self.settings.contains(x, y) {
            return ChromeHit::Settings;
        }
        for (i, tab) in self.tabs.iter().enumerate() {
            if tab.rect.contains(x, y) {
                if tab.close.is_some_and(|c| c.contains(x, y)) {
                    return ChromeHit::TabClose(i);
                }
                return ChromeHit::Tab(i);
            }
        }
        if self.new_tab.w > 0.0 && self.new_tab.contains(x, y) {
            return ChromeHit::NewTab;
        }
        ChromeHit::Caption
    }
}

impl BannerLayout {
    /// The banner across a window `width` wide, at `top`: the icon and the text from the
    /// left, the second button at the right edge and the fix button left of it. A narrow
    /// window shortens the text first.
    fn compute(width: f32, top: f32, s: Scale, buttons: BannerButtons) -> Self {
        let rect = Rect::new(0.0, top, width, s.px(BANNER_HEIGHT));
        let pad = s.px(BANNER_PADDING);
        let button_h = s.px(BANNER_BUTTON_HEIGHT);
        let y = top + (rect.h - button_h) / 2.0;
        // A button of `label` DIPs that ends at `right`, inside the padding of the banner.
        let button = |label: f32, right: f32| {
            let w = s.px(label).min((right - pad).max(0.0));
            Rect::new((right - w).max(0.0), y, w, button_h)
        };
        let more = button(buttons.more, width - pad);
        let fix = buttons.fix.map(|label| button(label, more.x - pad));
        let icon = Rect::new(pad, top, s.px(BANNER_ICON), rect.h);
        let text_x = icon.right() + pad;
        let left = fix.unwrap_or(more).x;
        let text = Rect::new(text_x, top, (left - pad - text_x).max(0.0), rect.h);
        Self {
            rect,
            icon,
            text,
            fix,
            button: more,
        }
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
            show_buttons: true,
            visible: true,
            banner: None,
        }
    }

    #[test]
    fn hides_the_buttons_when_disabled() {
        let mut p = params(1000.0, 2);
        p.show_buttons = false;
        let l = ChromeLayout::compute(&p);
        assert_eq!((l.new_tab, l.settings), Default::default());
        let after_tabs = l.tabs[1].rect.right() + 5.0;
        assert_eq!(l.hit(after_tabs, 20.0), ChromeHit::Caption);
    }

    #[test]
    fn the_settings_button_is_left_of_the_caption_buttons() {
        for tabs in [1, 5, 20] {
            let l = ChromeLayout::compute(&params(1000.0, tabs));
            let minimize = l.button_rect(CaptionButton::Minimize).unwrap();
            assert_eq!(l.settings.right(), minimize.x);
            let (x, y) = l.settings.center();
            assert_eq!(l.hit(x, y), ChromeHit::Settings, "{tabs} tabs");
        }
        let l = ChromeLayout::compute(&params(1000.0, 5));
        assert!(l.new_tab.right() < l.settings.x, "room to drag the window");
        let mut dropdown = params(1000.0, 1);
        dropdown.caption_buttons = false;
        assert!(ChromeLayout::compute(&dropdown).settings.is_empty());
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

    /// A banner with only "Open Configuration": its problem has no fix.
    fn with_banner(width: f32, tabs: usize) -> ChromeParams {
        ChromeParams {
            banner: Some(BannerButtons {
                fix: None,
                more: label_width("Open Configuration"),
            }),
            ..params(width, tabs)
        }
    }

    /// A banner with "Remove" and "Show Problems".
    fn with_fix(width: f32) -> ChromeParams {
        ChromeParams {
            banner: Some(BannerButtons {
                fix: Some(label_width("Remove")),
                more: label_width("Show Problems"),
            }),
            ..params(width, 1)
        }
    }

    #[test]
    fn the_banner_is_below_the_strip_and_takes_its_height_from_the_terminal() {
        let l = ChromeLayout::compute(&with_banner(1000.0, 1));
        let banner = l.banner.unwrap();
        assert_eq!(banner.rect, Rect::new(0.0, 40.0, 1000.0, BANNER_HEIGHT));
        assert_eq!(
            l.height(),
            40.0 + BANNER_HEIGHT,
            "the terminal starts below it"
        );
        assert_eq!(l.strip_height(), 40.0);
        let without = ChromeLayout::compute(&params(1000.0, 1));
        assert_eq!((without.banner, without.height()), (None, 40.0));
    }

    #[test]
    fn the_banner_button_opens_the_configuration() {
        let l = ChromeLayout::compute(&with_banner(1000.0, 1));
        let banner = l.banner.unwrap();
        assert_eq!(banner.button.right(), 1000.0 - BANNER_PADDING);
        assert!(banner.text.x >= banner.icon.right());
        assert!(banner.text.right() <= banner.button.x);
        let (x, y) = banner.button.center();
        assert_eq!(l.hit(x, y), ChromeHit::BannerButton);
        assert_eq!(l.hit(banner.text.x + 1.0, y), ChromeHit::Banner);
        assert_eq!(l.hit(10.0, banner.rect.bottom()), ChromeHit::None);
        assert_eq!(
            l.hit(l.new_tab.right() + 10.0, 20.0),
            ChromeHit::Caption,
            "the strip stays"
        );
    }

    #[test]
    fn the_banner_stays_in_fullscreen_and_in_a_narrow_window() {
        let mut p = with_banner(1000.0, 1);
        p.visible = false;
        let l = ChromeLayout::compute(&p);
        assert_eq!(l.banner.unwrap().rect.y, 0.0);
        assert_eq!(l.height(), BANNER_HEIGHT);
        assert_eq!(l.hit(10.0, 5.0), ChromeHit::Banner);

        let narrow = ChromeLayout::compute(&with_banner(120.0, 1))
            .banner
            .unwrap();
        assert!(narrow.text.w >= 0.0);
        assert!(narrow.button.x >= 0.0 && narrow.button.right() <= 120.0);
    }

    #[test]
    fn the_banner_scales_with_dpi() {
        let mut p = with_banner(2000.0, 1);
        p.scale = Scale(1.5);
        let l = ChromeLayout::compute(&p);
        assert_eq!(l.banner.unwrap().rect.h, (BANNER_HEIGHT * 1.5).round());
        assert_eq!(l.height(), 60.0 + (BANNER_HEIGHT * 1.5).round());
    }

    #[test]
    fn the_fix_button_is_left_of_the_second_button() {
        let l = ChromeLayout::compute(&with_fix(1000.0));
        let banner = l.banner.unwrap();
        let fix = banner.fix.unwrap();
        assert_eq!(banner.button.right(), 1000.0 - BANNER_PADDING);
        assert_eq!(fix.right(), banner.button.x - BANNER_PADDING);
        assert_eq!(fix.w, label_width("Remove"));
        assert!(banner.text.right() <= fix.x);
        let (x, y) = fix.center();
        assert_eq!(l.hit(x, y), ChromeHit::BannerFix);
        let (x, y) = banner.button.center();
        assert_eq!(l.hit(x, y), ChromeHit::BannerButton);
        assert_eq!(l.hit(banner.text.x + 1.0, y), ChromeHit::Banner);

        let without = ChromeLayout::compute(&with_banner(1000.0, 1));
        assert_eq!(without.banner.unwrap().fix, None);
    }

    #[test]
    fn a_narrow_window_keeps_both_buttons_inside() {
        for width in [0.0, 60.0, 150.0, 260.0, 400.0] {
            let banner = ChromeLayout::compute(&with_fix(width)).banner.unwrap();
            let fix = banner.fix.unwrap();
            assert!(fix.x >= 0.0 && fix.w >= 0.0, "{width}: {fix:?}");
            assert!(fix.right() <= banner.button.x, "{width}");
            assert!(banner.button.right() <= width.max(0.0), "{width}");
            assert!(banner.text.w >= 0.0, "{width}");
        }
    }

    #[test]
    fn the_buttons_are_as_wide_as_their_labels() {
        assert_eq!(label_width("Open Configuration"), 150.0);
        assert!(label_width("Reset to the General Setting") > label_width("Show Problems"));
        assert_eq!(label_width("Remove"), BANNER_BUTTON_MIN_WIDTH);
        let config = pytty_core::Config::parse(
            "[hotkey]\nsize = 40\n\n[font]\nsize = \"big\"\n",
            Some(std::path::Path::new("c.toml")),
        )
        .unwrap();
        let problems: Vec<_> = config
            .load_problems()
            .iter()
            .map(|p| config.problem(p))
            .collect();
        let banner = ProblemBanner::of(&problems).unwrap();
        assert_eq!(
            BannerButtons::of(&banner),
            BannerButtons {
                fix: Some(label_width("Remove")),
                more: label_width("Show Problems"),
            }
        );
    }
}
