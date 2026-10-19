//! Resolved colours for drawing a terminal, and the colour maths behind them.

use kukka_frame::Rgb;
use kukka_vt::{ColorScheme, TermColors};

/// Everything colour-related a session needs, fully resolved (no names, no "unset" palette
/// entries). Built from the config by [`crate::config::ThemeConfig::resolve`].
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub foreground: Rgb,
    pub background: Rgb,
    pub palette: [Rgb; 256],
    /// `None`: the colour of the text under the cursor.
    pub cursor: Option<Rgb>,
    /// Glyph colour under a block cursor; `None`: the cell background.
    pub cursor_text: Option<Rgb>,
    /// `None`: selected cells are drawn inverted.
    pub selection_background: Option<Rgb>,
    /// `None`: keep the text colour.
    pub selection_foreground: Option<Rgb>,
    pub search_match: Rgb,
    pub search_match_active: Rgb,
    pub prompt_mark: Rgb,
    pub prompt_mark_success: Rgb,
    pub prompt_mark_failure: Rgb,
    /// WCAG contrast ratio text is raised to against its background; 1.0 turns it off.
    pub minimum_contrast: f32,
    /// Bold text in colours 0-7 uses the bright variants 8-15.
    pub bold_is_bright: bool,
    /// How much of the text colour faint text keeps (the rest is background).
    pub faint_opacity: f32,
    pub background_opacity: f32,
}

impl Default for Theme {
    fn default() -> Self {
        let colors = TermColors::default();
        Self {
            foreground: Rgb::new(0xd8, 0xdb, 0xe2),
            background: Rgb::new(0x1c, 0x1e, 0x24),
            palette: colors.palette,
            cursor: None,
            cursor_text: None,
            selection_background: Some(Rgb::new(0x3e, 0x47, 0x5c)),
            selection_foreground: None,
            search_match: Rgb::new(0x8a, 0x6d, 0x1f),
            search_match_active: Rgb::new(0xd0, 0x8a, 0x18),
            prompt_mark: Rgb::new(0x6c, 0x77, 0x89),
            prompt_mark_success: Rgb::new(0x5f, 0xa8, 0x6b),
            prompt_mark_failure: Rgb::new(0xd0, 0x55, 0x5a),
            minimum_contrast: 1.0,
            bold_is_bright: false,
            faint_opacity: 0.5,
            background_opacity: 1.0,
        }
    }
}

impl Theme {
    /// The colours handed to the terminal engine as its defaults.
    pub fn term_colors(&self) -> TermColors {
        TermColors {
            foreground: self.foreground,
            background: self.background,
            cursor: self.cursor,
            palette: self.palette,
        }
    }

    /// Light or dark, from the background's luminance; reported to programs that ask.
    pub fn color_scheme(&self) -> ColorScheme {
        if luminance(self.background) > 0.5 {
            ColorScheme::Light
        } else {
            ColorScheme::Dark
        }
    }
}

/// WCAG relative luminance, 0.0 (black) to 1.0 (white).
pub fn luminance(c: Rgb) -> f32 {
    fn channel(v: u8) -> f32 {
        let v = f32::from(v) / 255.0;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(c.r) + 0.7152 * channel(c.g) + 0.0722 * channel(c.b)
}

/// WCAG contrast ratio between two colours, 1.0 to 21.0.
pub fn contrast(a: Rgb, b: Rgb) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// `from` moved towards `to` by `t` (0.0 keeps `from`).
pub fn mix(from: Rgb, to: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    let lerp = |a: u8, b: u8| {
        let v = f32::from(a) + (f32::from(b) - f32::from(a)) * t;
        // In 0..=255 after clamping, so the cast is exact.
        v.round().clamp(0.0, 255.0) as u8
    };
    Rgb::new(lerp(from.r, to.r), lerp(from.g, to.g), lerp(from.b, to.b))
}

/// Move `fg` towards black or white, whichever reaches it, until it has at least
/// `min_ratio` contrast with `bg`. Keeps the hue as long as possible (like iTerm2).
pub fn ensure_contrast(fg: Rgb, bg: Rgb, min_ratio: f32) -> Rgb {
    if min_ratio <= 1.0 || contrast(fg, bg) >= min_ratio {
        return fg;
    }
    let black = Rgb::new(0, 0, 0);
    let white = Rgb::new(255, 255, 255);
    let target = if contrast(white, bg) >= contrast(black, bg) {
        white
    } else {
        black
    };
    if contrast(target, bg) < min_ratio {
        return target;
    }
    // Contrast grows monotonically along the blend, so bisect for the smallest step.
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..12 {
        let mid = (lo + hi) / 2.0;
        if contrast(mix(fg, target, mid), bg) >= min_ratio {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    mix(fg, target, hi)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrast_extremes() {
        let black = Rgb::new(0, 0, 0);
        let white = Rgb::new(255, 255, 255);
        assert!((contrast(black, white) - 21.0).abs() < 0.01);
        assert!((contrast(white, white) - 1.0).abs() < 0.001);
    }

    #[test]
    fn raises_contrast_only_when_needed() {
        let bg = Rgb::new(30, 30, 30);
        let dim = Rgb::new(50, 50, 50);
        let fixed = ensure_contrast(dim, bg, 4.5);
        assert!(contrast(fixed, bg) >= 4.5);
        assert!(contrast(fixed, bg) < 5.0, "moves no further than needed");
        let fine = Rgb::new(220, 220, 220);
        assert_eq!(ensure_contrast(fine, bg, 4.5), fine);
        assert_eq!(ensure_contrast(dim, bg, 1.0), dim);
    }

    #[test]
    fn scheme_follows_background() {
        let mut theme = Theme::default();
        assert_eq!(theme.color_scheme(), ColorScheme::Dark);
        theme.background = Rgb::new(250, 250, 250);
        assert_eq!(theme.color_scheme(), ColorScheme::Light);
    }
}
