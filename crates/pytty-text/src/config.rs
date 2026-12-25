use std::path::PathBuf;

use skrifa::Tag;

use crate::FontStyle;
use crate::face::WGHT;

/// Pixels per point before display scaling. macOS treats a point as one logical pixel;
/// Windows and Linux use 96 dpi.
pub const PX_PER_PT: f32 = if cfg!(target_vendor = "apple") {
    1.0
} else {
    96.0 / 72.0
};

/// Families tried before the generic monospace family when the config names none.
pub const DEFAULT_FAMILIES: &[&str] = if cfg!(target_vendor = "apple") {
    &["SF Mono", "Menlo"]
} else if cfg!(windows) {
    &["Cascadia Mono", "Consolas"]
} else {
    &[]
};

/// Font settings as written in the config file.
#[derive(Clone, Debug, PartialEq)]
pub struct FontConfig {
    /// Families in priority order. The first one available draws the text; the others supply
    /// characters it lacks, before the built-in Symbols Nerd Font (Nerd Font icons) and the
    /// platform's own fallback. Empty means [`DEFAULT_FAMILIES`]; the platform's generic
    /// monospace family is always the last resort.
    pub families: Vec<String>,
    /// Size in points.
    pub size: f32,
    /// Weight of regular text (CSS scale, 400 = normal).
    pub weight: f32,
    /// Weight of bold text.
    pub bold_weight: f32,
    /// OpenType features in HarfBuzz syntax (`"-calt"`, `"ss01"`, `"cv05=2"`).
    /// Ligatures (`liga`, `calt`) are on unless disabled here.
    pub features: Vec<String>,
    /// Font files registered before system fonts, so their families win.
    pub font_files: Vec<PathBuf>,
    /// Multiplier for the cell height.
    pub line_height: f32,
    /// Multiplier for the cell width.
    pub cell_width: f32,
    /// Draw box drawing, block elements, braille, legacy computing and powerline symbols
    /// procedurally so they join seamlessly, instead of using the font's glyphs.
    pub builtin_sprites: bool,
    /// Thicken glyph strokes (macOS font smoothing; emboldening elsewhere). `None` follows the
    /// platform: on macOS the system's font smoothing setting (`AppleFontSmoothing`, on unless
    /// set to 0), so text weighs what it does in Terminal.app; elsewhere off.
    pub thicken: Option<bool>,
    /// Family for bold text instead of the first of `families`; `None` keeps that one, bold
    /// synthesized if it has none.
    pub bold_family: Option<String>,
    /// Family for italic text; `None` keeps the first of `families`.
    pub italic_family: Option<String>,
    /// Family for bold italic text; `None` takes `italic_family`, then `bold_family`.
    pub bold_italic_family: Option<String>,
    /// Variable font axes for every style of the configured families, `"tag=value"`
    /// (`"wdth=87.5"`, `"CASL=1"`). Weight comes from `weight` and `bold_weight` instead;
    /// invalid entries are logged and skipped.
    pub variations: Vec<String>,
}

impl Default for FontConfig {
    fn default() -> Self {
        Self {
            families: Vec::new(),
            size: if cfg!(target_vendor = "apple") {
                13.0
            } else {
                11.0
            },
            weight: 400.0,
            bold_weight: 700.0,
            features: Vec::new(),
            font_files: Vec::new(),
            line_height: 1.0,
            cell_width: 1.0,
            builtin_sprites: true,
            thicken: None,
            bold_family: None,
            italic_family: None,
            bold_italic_family: None,
            variations: Vec::new(),
        }
    }
}

impl FontConfig {
    /// Font size in device pixels for a display scale factor.
    pub fn pixel_size(&self, scale_factor: f32) -> f32 {
        (self.size * PX_PER_PT * scale_factor).max(1.0)
    }

    /// Whether strokes are thickened: `thicken`, else the platform's setting.
    pub(crate) fn thickens(&self) -> bool {
        self.thicken.unwrap_or_else(system_font_smoothing)
    }

    /// The family `style` draws with before the others in `families`, if one is set.
    pub(crate) fn style_family(&self, style: FontStyle) -> Option<&str> {
        match style {
            FontStyle::Regular => None,
            FontStyle::Bold => self.bold_family.as_deref(),
            FontStyle::Italic => self.italic_family.as_deref(),
            FontStyle::BoldItalic => self
                .bold_italic_family
                .as_deref()
                .or(self.italic_family.as_deref())
                .or(self.bold_family.as_deref()),
        }
    }

    /// `variations` as axis values, without `wght` (set by `weight` and `bold_weight`).
    pub(crate) fn axis_values(&self) -> Vec<(Tag, f32)> {
        self.variations
            .iter()
            .filter_map(|entry| {
                let parsed = entry.split_once('=').and_then(|(tag, value)| {
                    Some((
                        Tag::new_checked(tag.trim().as_bytes()).ok()?,
                        value.trim().parse::<f32>().ok()?,
                    ))
                });
                match parsed {
                    Some((tag, _)) if tag == WGHT => {
                        log::warn!("font variation {entry:?}: set weight and bold_weight instead")
                    }
                    None => log::warn!(
                        "ignoring invalid font variation {entry:?} (expected \"tag=value\")"
                    ),
                    Some(_) => {}
                }
                parsed.filter(|(tag, _)| *tag != WGHT)
            })
            .collect()
    }
}

/// macOS draws text with font smoothing unless `AppleFontSmoothing` is 0, looked up like
/// AppKit does: the app's own defaults first (`defaults write <app> AppleFontSmoothing -int 0`
/// turns it off for one app), then the global ones.
#[cfg(target_vendor = "apple")]
fn system_font_smoothing() -> bool {
    use objc2_core_foundation::{
        CFPreferencesGetAppIntegerValue, CFString, kCFPreferencesCurrentApplication,
    };
    let mut set = 0;
    // SAFETY: plain preference lookup; `set` outlives the call.
    let value = unsafe {
        CFPreferencesGetAppIntegerValue(
            &CFString::from_static_str("AppleFontSmoothing"),
            kCFPreferencesCurrentApplication,
            &mut set,
        )
    };
    set == 0 || value != 0
}

#[cfg(not(target_vendor = "apple"))]
fn system_font_smoothing() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variations_parse_like_harfbuzz_without_weight() {
        let entries = [
            "wdth=87.5",
            " CASL = 1 ",
            "XOP=-3",
            "wght=700",
            "slnt",
            "toolong=1",
            "opsz=big",
        ];
        let config = FontConfig {
            variations: entries.map(String::from).to_vec(),
            ..FontConfig::default()
        };
        let expected = [
            (Tag::new(b"wdth"), 87.5),
            (Tag::new(b"CASL"), 1.0),
            (Tag::new(b"XOP "), -3.0),
        ];
        assert_eq!(config.axis_values(), expected);
    }

    #[test]
    fn bold_italic_family_falls_back_to_italic_then_bold() {
        let mut config = FontConfig {
            bold_family: Some("B".into()),
            ..FontConfig::default()
        };
        assert_eq!(config.style_family(FontStyle::Regular), None);
        assert_eq!(config.style_family(FontStyle::Italic), None);
        assert_eq!(config.style_family(FontStyle::BoldItalic), Some("B"));
        config.italic_family = Some("I".into());
        assert_eq!(config.style_family(FontStyle::BoldItalic), Some("I"));
        config.bold_italic_family = Some("BI".into());
        assert_eq!(config.style_family(FontStyle::BoldItalic), Some("BI"));
        assert_eq!(
            (
                config.style_family(FontStyle::Bold),
                config.style_family(FontStyle::Italic)
            ),
            (Some("B"), Some("I"))
        );
    }
}
