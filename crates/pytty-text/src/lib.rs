//! Fonts for pytty: discovery (fontique) with the platform's per-codepoint fallback, shaping
//! (harfrust) snapped to the cell grid, the platform rasterizer (CoreText, DirectWrite,
//! swash), integer cell metrics, Nerd Font icons placed by the patcher's rules, and
//! procedurally drawn sprites for box drawing, blocks, braille, legacy computing, powerline
//! and text decorations.

mod collection;
#[cfg(not(any(target_vendor = "apple", windows)))]
mod colr;
mod config;
mod face;
mod font_files;
mod icons;
mod metrics;
mod platform;
mod raster;
mod shape;
mod sprite;

use collection::FaceSet;
pub use config::{DEFAULT_FAMILIES, FontConfig, PX_PER_PT};
pub use face::FaceId;
pub use font_files::font_files;
pub use icons::symbol_cols;
use icons::{GlyphBox, IconMetrics};
pub use metrics::CellMetrics;
use platform::PlatformRasterizer;
pub use raster::{BitmapFormat, GlyphBitmap, TextContrast, unpremultiply};
use raster::{RasterOptions, Rasterizer};
use shape::Shaper;
pub use shape::{Fit, RunCell, ShapedGlyph};
pub use sprite::Sprite;

/// Makes a font known by its bytes, for a web page or the watch app. Font sets that exist keep what they have.
#[cfg(any(target_family = "wasm", target_os = "android"))]
pub fn add_font(name: &str, data: Vec<u8>) {
    collection::add_font(name, data);
}

/// The clusters that no font has since the last call, for an app that can get more fonts.
#[cfg(any(target_family = "wasm", target_os = "android"))]
pub fn take_missing_text() -> Vec<String> {
    platform::web::take_missing_text()
}

/// The family of the installed font with PostScript name `name` (`"JetBrainsMono-Bold"` is
/// JetBrains Mono), for settings that name fonts that way (iTerm2's). `None` when no
/// installed font has that name. macOS's hidden SF Mono answers as "SF Mono".
pub fn family_for_postscript_name(name: &str) -> Option<String> {
    platform::family_for_postscript_name(name)
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no usable font found")]
    NoFont,
    #[error("invalid or unsupported font data")]
    InvalidFont,
    #[error("too many font faces")]
    TooManyFaces,
    #[error("platform font API failed: {0}")]
    Platform(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontStyle {
    Regular = 0,
    Bold = 1,
    Italic = 2,
    BoldItalic = 3,
}

impl FontStyle {
    pub const ALL: [FontStyle; 4] = [
        FontStyle::Regular,
        FontStyle::Bold,
        FontStyle::Italic,
        FontStyle::BoldItalic,
    ];

    pub fn new(bold: bool, italic: bool) -> Self {
        match (bold, italic) {
            (false, false) => FontStyle::Regular,
            (true, false) => FontStyle::Bold,
            (false, true) => FontStyle::Italic,
            (true, true) => FontStyle::BoldItalic,
        }
    }

    pub fn bold(self) -> bool {
        matches!(self, FontStyle::Bold | FontStyle::BoldItalic)
    }

    pub fn italic(self) -> bool {
        matches!(self, FontStyle::Italic | FontStyle::BoldItalic)
    }
}

/// Everything text for one font configuration at one pixel size: faces, metrics, shaping
/// and rasterization. Rebuild it when the configuration or display scale changes.
pub struct Fonts {
    config: FontConfig,
    size: f32,
    metrics: CellMetrics,
    icon_metrics: IconMetrics,
    /// [`FontConfig::thickens`], resolved once.
    thicken: bool,
    faces: FaceSet<PlatformRasterizer>,
    rasterizer: PlatformRasterizer,
    shaper: Shaper,
}

impl Fonts {
    pub fn new(config: &FontConfig, scale_factor: f32) -> Result<Self, Error> {
        let size = config.pixel_size(scale_factor);
        let mut rasterizer = PlatformRasterizer::new()?;
        let faces = FaceSet::new(config, size, &mut rasterizer)?;
        let regular = &faces.faces[faces.primary[FontStyle::Regular as usize].index()];
        let face_metrics = regular.metrics(size);
        let metrics = CellMetrics::new(&face_metrics, size, config.line_height, config.cell_width);
        let icon_metrics = IconMetrics::new(&face_metrics, &metrics);
        let shaper = Shaper::new(&config.features);
        let thicken = config.thickens();
        Ok(Self {
            config: config.clone(),
            size,
            metrics,
            icon_metrics,
            thicken,
            faces,
            rasterizer,
            shaper,
        })
    }

    pub fn config(&self) -> &FontConfig {
        &self.config
    }

    pub fn metrics(&self) -> &CellMetrics {
        &self.metrics
    }

    /// The face that draws grapheme cluster `cluster` in `style`, loading a fallback font
    /// from the platform if the primary face lacks it.
    pub fn face_for(&mut self, cluster: &str, style: FontStyle) -> FaceId {
        self.faces.resolve(cluster, style, &mut self.rasterizer)
    }

    /// Shapes a run of cells that all use `face`. Results are cached by content.
    pub fn shape(&mut self, face: FaceId, cells: &[RunCell<'_>]) -> &[ShapedGlyph] {
        self.shape_cells(face, cells.iter().copied())
    }

    /// [`shape`](Self::shape) for cells as they come; allocates nothing when the run is
    /// cached.
    pub fn shape_cells<'a>(
        &mut self,
        face: FaceId,
        cells: impl Iterator<Item = RunCell<'a>> + Clone,
    ) -> &[ShapedGlyph] {
        let fallback = !self.faces.is_primary(face);
        let width = self.metrics.cell_width;
        self.shaper.shape(
            face,
            &mut self.faces.faces[face.index()],
            cells,
            self.size,
            width,
            fallback,
        )
    }

    /// Rasterizes `glyph` of `face` at `scale` times the font size, not fitted to cells: for
    /// text smaller than the terminal's, such as timestamps. `None` for glyphs without
    /// visible pixels.
    pub fn rasterize_scaled(
        &mut self,
        face: FaceId,
        glyph: u32,
        scale: f32,
    ) -> Option<GlyphBitmap> {
        let face = &self.faces.faces[face.index()];
        let size = self.size * scale;
        let options = RasterOptions::new(face.is_color_glyph(glyph, size), self.thicken);
        self.rasterizer
            .rasterize(&face.raster, glyph, size, options)
    }

    /// Rasterizes `glyph` of `face`, fitted to its cells by `fit` (from [`ShapedGlyph::fit`]):
    /// icons by their Nerd Font rule, other glyphs scaled down to fit `fit.room` cells and
    /// centred in their own (colour glyphs, such as emoji, also vertically; others keep their
    /// baseline). `None` for glyphs without visible pixels.
    pub fn rasterize(&mut self, face: FaceId, glyph: u32, fit: Option<Fit>) -> Option<GlyphBitmap> {
        let face = &self.faces.faces[face.index()];
        let color = face.is_color_glyph(glyph, self.size);
        let options = RasterOptions::new(color, self.thicken);
        let m = self.metrics;
        if let Some(Fit {
            rule: Some(rule),
            room,
            ..
        }) = fit
            && !color
        {
            // The rule maps the glyph's ink box to its place in the cells: draw it scaled to
            // that size (stretched horizontally if need be), from a pen that puts it there.
            let [x0, y0, x1, y1] = face.glyph_bounds(glyph, self.size)?.map(f64::from);
            let baseline = (m.cell_height - m.baseline) as f64;
            let ink = GlyphBox {
                width: x1 - x0,
                height: y1 - y0,
                x: x0,
                y: y0 + baseline,
            };
            let target = icons::rule(rule).constrain(ink, &self.icon_metrics, room);
            let (sx, sy) = (target.width / ink.width, target.height / ink.height);
            let pen = [target.x - x0 * sx, target.y - y0 * sy - baseline];
            let whole = pen.map(f64::floor);
            let options = RasterOptions {
                x_scale: (sx / sy) as f32,
                offset: [(pen[0] - whole[0]) as f32, (pen[1] - whole[1]) as f32],
                ..options
            };
            let mut bitmap =
                self.rasterizer
                    .rasterize(&face.raster, glyph, self.size * sy as f32, options)?;
            bitmap.left += whole[0] as i32;
            bitmap.top += whole[1] as i32;
            return Some(bitmap);
        }
        let bitmap = self
            .rasterizer
            .rasterize(&face.raster, glyph, self.size, options)?;
        let Some(Fit { cols, room, .. }) = fit else {
            return Some(bitmap);
        };
        let (span, room, height) = (
            (m.cell_width * cols as u32) as f32,
            (m.cell_width * room as u32) as f32,
            m.cell_height as f32,
        );
        let mut scale = room / bitmap.width as f32;
        if color {
            scale = scale.min(height / bitmap.height as f32);
        }
        let mut bitmap = if scale < 1.0 {
            self.rasterizer
                .rasterize(&face.raster, glyph, self.size * scale, options)?
        } else {
            bitmap
        };
        let width = bitmap.width as f32;
        bitmap.left = if width <= span {
            ((span - width) / 2.0).round() as i32
        } else {
            // Wider than its own cells: where the font puts it, within the room it has.
            bitmap.left.clamp(0, (room - width).max(0.0) as i32)
        };
        if color {
            bitmap.top = m.baseline as i32 - ((height - bitmap.height as f32) / 2.0).round() as i32;
        }
        Some(bitmap)
    }

    /// How the platform's text rendering weights coverage beyond gamma-space blending, for the
    /// renderer to match it (DirectWrite on Windows; nothing elsewhere).
    pub fn text_contrast(&self) -> TextContrast {
        self.rasterizer.text_contrast()
    }

    /// Draws `sprite` at the current cell size.
    pub fn sprite(&self, sprite: Sprite) -> Option<GlyphBitmap> {
        sprite.draw(&self.metrics)
    }

    /// Family name of a face, as its font names it (typographic family, else family).
    pub fn face_family(&self, face: FaceId) -> Option<String> {
        let font = self.faces.faces.get(face.index())?.font_ref();
        [
            skrifa::string::StringId::TYPOGRAPHIC_FAMILY_NAME,
            skrifa::string::StringId::FAMILY_NAME,
        ]
        .into_iter()
        .find_map(|id| face::font_name(&font, id))
    }

    /// Whether `c` is drawn as a sprite with this configuration.
    pub fn sprite_for_char(&self, c: char) -> Option<Sprite> {
        if self.config.builtin_sprites {
            Sprite::for_char(c)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Coverage-weighted centre and ink width of a coverage bitmap, in px from the pen (y up).
    fn centroid(bitmap: &GlyphBitmap) -> (f32, f32, u32) {
        let (mut sum, mut x, mut y) = (0.0, 0.0, 0.0);
        for row in 0..bitmap.height {
            for col in 0..bitmap.width {
                let a = bitmap.data[(row * bitmap.width + col) as usize] as f32;
                sum += a;
                x += a * (bitmap.left as f32 + col as f32 + 0.5);
                y += a * (bitmap.top as f32 - row as f32 - 0.5);
            }
        }
        let inked = (0..bitmap.width).filter(|&c| {
            (0..bitmap.height).any(|r| bitmap.data[(r * bitmap.width + c) as usize] > 0)
        });
        (x / sum, y / sum, inked.count() as u32)
    }

    #[cfg(windows)]
    fn under_wine() -> bool {
        use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
        use windows::core::s;
        // SAFETY: looks up an export of a module every process has loaded.
        unsafe {
            GetModuleHandleA(s!("ntdll.dll"))
                .is_ok_and(|ntdll| GetProcAddress(ntdll, s!("wine_get_version")).is_some())
        }
    }

    #[cfg(not(windows))]
    fn under_wine() -> bool {
        false
    }

    #[test]
    fn postscript_names_name_installed_families() {
        assert_eq!(family_for_postscript_name("NoSuchFont-Regular"), None);
        let (name, family) = if cfg!(target_vendor = "apple") {
            ("Menlo-Bold", "Menlo")
        } else if cfg!(windows) {
            ("Consolas-Bold", "Consolas")
        } else {
            ("Adwaita-Mono-Bold", "Adwaita Mono")
        };
        // Wine has none of Windows' fonts.
        if !under_wine() {
            assert_eq!(family_for_postscript_name(name).as_deref(), Some(family));
        }
        #[cfg(target_vendor = "apple")]
        for name in ["SFMono-Regular", ".SFNSMono-BoldItalic"] {
            assert_eq!(
                family_for_postscript_name(name).as_deref(),
                Some("SF Mono"),
                "{name}"
            );
        }
    }

    #[test]
    fn rasterizers_move_and_stretch_alike() {
        let config = FontConfig {
            families: vec!["JetBrains Mono".into()],
            font_files: vec![
                std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("testdata/fonts"),
            ],
            size: 24.0,
            ..FontConfig::default()
        };
        let mut fonts = Fonts::new(&config, 1.0).unwrap();
        let face = fonts.face_for("O", FontStyle::Regular);
        let glyph = fonts.shape(
            face,
            &[RunCell {
                text: "O",
                wide: false,
            }],
        )[0]
        .glyph;
        let face = &fonts.faces.faces[face.index()];
        let mut draw = |x_scale, offset| {
            let options = RasterOptions {
                x_scale,
                offset,
                ..RasterOptions::new(false, false)
            };
            centroid(
                &fonts
                    .rasterizer
                    .rasterize(&face.raster, glyph, fonts.size, options)
                    .unwrap(),
            )
        };
        let (x, y, width) = draw(1.0, [0.0, 0.0]);
        let (right, _, _) = draw(1.0, [0.5, 0.0]);
        let (_, up, _) = draw(1.0, [0.0, 0.5]);
        // Wine's DirectWrite ignores fractional glyph origins; Windows' honours them.
        if !under_wine() {
            assert!(
                (right - x - 0.5).abs() < 0.15,
                "offset x moves right by 0.5: {x} -> {right}"
            );
            assert!(
                (up - y - 0.5).abs() < 0.15,
                "offset y moves up by 0.5: {y} -> {up}"
            );
        }
        let (wide_x, _, wide) = draw(2.0, [0.0, 0.0]);
        assert!(
            (wide as f32 / width as f32 - 2.0).abs() < 0.15,
            "x_scale 2 doubles the ink: {width} -> {wide}"
        );
        assert!(
            (wide_x / x - 2.0).abs() < 0.1,
            "stretched from the pen: {x} -> {wide_x}"
        );
    }
}
