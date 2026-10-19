//! Resolved colours for drawing a terminal. The colour maths (luminance, contrast, mixing)
//! is on [`Rgb`] in `kukka-frame`.

use kukka_frame::{BadgePosition, Rgb};
use kukka_vt::{ColorScheme, TermColors};

/// Everything colour-related a session needs, fully resolved (no names, no "unset" palette
/// entries). Built from the config by [`crate::config::Config::theme`].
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
    /// Badge text colour; `None`: the foreground.
    pub badge_color: Option<Rgb>,
    /// Badge opacity, 0.0 to 1.0.
    pub badge_alpha: f32,
    pub badge_position: BadgePosition,
    /// Cursor guide (a band across the cursor's row) colour; `None`: no guide.
    pub cursor_guide: Option<Rgb>,
}

/// iTerm2's cursor guide colour, the default when the guide is on.
pub const CURSOR_GUIDE: Rgb = Rgb::new(0xa6, 0xe8, 0xff);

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
            badge_color: None,
            badge_alpha: 0.25,
            badge_position: BadgePosition::TopRight,
            cursor_guide: None,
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
        if self.background.luminance() > 0.5 {
            ColorScheme::Light
        } else {
            ColorScheme::Dark
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheme_follows_background() {
        let mut theme = Theme::default();
        assert_eq!(theme.color_scheme(), ColorScheme::Dark);
        theme.background = Rgb::new(250, 250, 250);
        assert_eq!(theme.color_scheme(), ColorScheme::Light);
    }
}
