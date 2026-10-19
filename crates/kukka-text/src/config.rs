use std::path::PathBuf;

/// Pixels per point before display scaling. macOS treats a point as one logical pixel;
/// Windows and Linux use 96 dpi.
pub const PX_PER_PT: f32 = if cfg!(target_os = "macos") { 1.0 } else { 96.0 / 72.0 };

/// Families tried before the generic monospace family when the config names none.
pub const DEFAULT_FAMILIES: &[&str] = if cfg!(target_os = "macos") {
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
    /// characters it lacks (such as Nerd Font icons from "Symbols Nerd Font Mono") before the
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
    /// Thicken glyph strokes (macOS font smoothing; emboldening elsewhere).
    pub thicken: bool,
}

impl Default for FontConfig {
    fn default() -> Self {
        Self {
            families: Vec::new(),
            size: if cfg!(target_os = "macos") { 13.0 } else { 11.0 },
            weight: 400.0,
            bold_weight: 700.0,
            features: Vec::new(),
            font_files: Vec::new(),
            line_height: 1.0,
            cell_width: 1.0,
            builtin_sprites: true,
            thicken: false,
        }
    }
}

impl FontConfig {
    /// Font size in device pixels for a display scale factor.
    pub fn pixel_size(&self, scale_factor: f32) -> f32 {
        (self.size * PX_PER_PT * scale_factor).max(1.0)
    }
}
