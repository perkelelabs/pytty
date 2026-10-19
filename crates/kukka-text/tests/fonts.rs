use std::path::PathBuf;

use kukka_frame::Underline;
use kukka_text::{BitmapFormat, FontConfig, FontStyle, Fonts, RunCell, Sprite};

fn test_font_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("testdata/fonts")
}

fn jetbrains_mono(size: f32) -> Fonts {
    let config = FontConfig {
        families: vec!["JetBrains Mono".into()],
        font_files: vec![test_font_dir()],
        size,
        ..FontConfig::default()
    };
    Fonts::new(&config, 1.0).expect("test font loads")
}

fn cells(text: &str) -> Vec<RunCell<'_>> {
    text.char_indices()
        .map(|(i, c)| RunCell { text: &text[i..i + c.len_utf8()], wide: false })
        .collect()
}

#[test]
fn default_config_has_sane_metrics() {
    let fonts = Fonts::new(&FontConfig::default(), 2.0).unwrap();
    let m = fonts.metrics();
    assert!(m.cell_width >= 8 && m.cell_width < m.cell_height, "{m:?}");
    assert!(m.baseline > m.cell_height / 2 && m.baseline < m.cell_height, "{m:?}");
    assert!(m.underline_position >= m.baseline && m.underline_position < m.cell_height, "{m:?}");
    assert!(m.strikethrough_position < m.baseline, "{m:?}");
}

#[test]
fn jetbrains_mono_metrics_are_integral_and_stable() {
    let fonts = jetbrains_mono(20.0 / kukka_text::PX_PER_PT);
    let m = fonts.metrics();
    // JetBrains Mono: advance 600/1000 em, ascent 1020, descent 300.
    assert_eq!((m.cell_width, m.cell_height), (12, 26), "{m:?}");
    assert_eq!(m.baseline, 20, "{m:?}");
}

#[test]
fn ligatures_snap_to_cells() {
    let mut fonts = jetbrains_mono(14.0);
    let face = fonts.face_for("-", FontStyle::Regular);
    let arrow = fonts.shape(face, &cells("->")).to_vec();
    let plain = fonts.shape(face, &cells("-x")).to_vec();
    assert_eq!(arrow.len(), 2);
    assert_eq!((arrow[0].col, arrow[1].col), (0, 1));
    // `calt` replaces both glyphs.
    assert_ne!(arrow[0].glyph, plain[0].glyph);
    assert!(arrow.iter().all(|g| g.x == 0 && g.y == 0), "{arrow:?}");
    // Disabling contextual alternates keeps the plain hyphen.
    let config = FontConfig {
        families: vec!["JetBrains Mono".into()],
        font_files: vec![test_font_dir()],
        features: vec!["-calt".into()],
        ..FontConfig::default()
    };
    let mut no_liga = Fonts::new(&config, 1.0).unwrap();
    let face = no_liga.face_for("-", FontStyle::Regular);
    let off = no_liga.shape(face, &cells("->")).to_vec();
    assert_eq!(off[0].glyph, plain[0].glyph);
}

#[test]
fn styles_use_variations_or_synthesis() {
    let mut fonts = jetbrains_mono(14.0);
    let regular = fonts.face_for("a", FontStyle::Regular);
    let bold = fonts.face_for("a", FontStyle::Bold);
    let italic = fonts.face_for("a", FontStyle::Italic);
    assert_ne!(regular, bold);
    assert_ne!(regular, italic);
    let a = |fonts: &mut Fonts, face| {
        let glyph = fonts.shape(face, &cells("a"))[0];
        fonts.rasterize(face, glyph.glyph, glyph.fit).unwrap()
    };
    let (r, b) = (a(&mut fonts, regular), a(&mut fonts, bold));
    let ink = |bm: &kukka_text::GlyphBitmap| bm.data.iter().map(|&v| v as u32).sum::<u32>();
    assert!(ink(&b) > ink(&r) * 11 / 10, "bold should have more ink: {} vs {}", ink(&b), ink(&r));
}

#[test]
fn fallback_finds_cjk_and_emoji() {
    let mut fonts = jetbrains_mono(14.0);
    let primary = fonts.face_for("a", FontStyle::Regular);
    let cjk = fonts.face_for("中", FontStyle::Regular);
    assert_ne!(cjk, primary, "JetBrains Mono has no CJK");
    let glyphs = fonts.shape(cjk, &[RunCell { text: "中", wide: true }]).to_vec();
    assert_eq!(glyphs.len(), 1);
    assert_ne!(glyphs[0].glyph, 0, "fallback face maps the character");
    let bitmap = fonts.rasterize(cjk, glyphs[0].glyph, glyphs[0].fit).unwrap();
    assert_eq!(bitmap.format, BitmapFormat::Alpha);

    let emoji = fonts.face_for("😀", FontStyle::Regular);
    let glyph = fonts.shape(emoji, &[RunCell { text: "😀", wide: true }])[0];
    assert_eq!(glyph.fit, Some(2));
    let bitmap = fonts.rasterize(emoji, glyph.glyph, glyph.fit).unwrap();
    assert_eq!(bitmap.format, BitmapFormat::Rgba);
    let m = *fonts.metrics();
    assert!(bitmap.width <= 2 * m.cell_width && bitmap.height <= m.cell_height, "{bitmap:?}");
}

#[test]
fn sprites_fill_whole_cells() {
    let fonts = jetbrains_mono(14.0);
    let m = *fonts.metrics();
    let full = fonts.sprite(Sprite::for_char('█').unwrap()).unwrap();
    assert_eq!((full.width, full.height, full.left, full.top), (m.cell_width, m.cell_height, 0, m.baseline as i32));
    assert!(full.data.iter().all(|&a| a == 255));
    // A horizontal line spans the full width so neighbours join.
    let line = fonts.sprite(Sprite::for_char('─').unwrap()).unwrap();
    assert_eq!((line.width, line.height), (m.cell_width, m.box_thickness));
    // Blank braille draws nothing.
    assert!(fonts.sprite(Sprite::for_char('\u{2800}').unwrap()).is_none());
    for style in [Underline::Single, Underline::Double, Underline::Curly, Underline::Dotted, Underline::Dashed] {
        let bm = fonts.sprite(Sprite::Underline(style)).unwrap();
        assert!(bm.top <= m.baseline as i32 - m.underline_position as i32 + 1, "{style:?} {bm:?}");
        assert!(bm.top - bm.height as i32 >= m.baseline as i32 - m.cell_height as i32, "{style:?} below the cell");
    }
    // Every procedural character in range draws something except blank braille.
    for c in (0x2500..=0x259F).chain(0x2801..=0x28FF).chain(0x1FB00..=0x1FB8B).chain(0xE0B0..=0xE0BF) {
        let c = char::from_u32(c).unwrap();
        let sprite = Sprite::for_char(c).unwrap();
        assert!(fonts.sprite(sprite).is_some(), "U+{:04X} draws nothing", c as u32);
    }
}

#[test]
fn emoji_render_in_colour() {
    let mut fonts = jetbrains_mono(14.0);
    for emoji in ["😀", "👍🏽", "🇫🇮", "❤️", "🦀", "✨", "👨‍👩‍👧", "1️⃣"] {
        let face = fonts.face_for(emoji, FontStyle::Regular);
        let glyphs = fonts.shape(face, &[RunCell { text: emoji, wide: true }]).to_vec();
        assert_eq!(glyphs.len(), 1, "{emoji} should shape to one glyph: {glyphs:?}");
        let bitmap = fonts.rasterize(face, glyphs[0].glyph, glyphs[0].fit).expect("visible");
        assert_eq!(bitmap.format, BitmapFormat::Rgba, "{emoji} is not in colour");
    }
    // Text presentation stays monochrome.
    let face = fonts.face_for("\u{2764}\u{FE0E}", FontStyle::Regular);
    let glyph = fonts.shape(face, &[RunCell { text: "\u{2764}\u{FE0E}", wide: false }])[0];
    assert_eq!(fonts.rasterize(face, glyph.glyph, glyph.fit).map(|b| b.format), Some(BitmapFormat::Alpha));
}

#[test]
fn ignorables_never_draw_on_their_own() {
    let mut fonts = jetbrains_mono(14.0);
    let pairs = [
        ("a\u{FE0E}", "a"),
        ("a\u{200D}", "a"),
        ("\u{0915}\u{200D}", "\u{0915}"),
        ("\u{2764}\u{FE0E}", "\u{2764}"),
        ("\u{263A}\u{FE0E}", "\u{263A}"),
    ];
    for (with, without) in pairs {
        let shaped = |fonts: &mut Fonts, text| {
            let face = fonts.face_for(text, FontStyle::Regular);
            (face, fonts.shape(face, &[RunCell { text, wide: false }]).to_vec())
        };
        let (a, b) = (shaped(&mut fonts, with), shaped(&mut fonts, without));
        assert_eq!(a, b, "{with:?} must draw exactly like {without:?}");
    }
}

#[test]
fn fallback_glyphs_stay_in_their_cells() {
    let mut fonts = jetbrains_mono(14.0);
    let width = fonts.metrics().cell_width as i32;
    for text in ["\u{263A}", "\u{2764}", "\u{2603}", "\u{2318}"] {
        let face = fonts.face_for(text, FontStyle::Regular);
        let glyph = fonts.shape(face, &[RunCell { text, wide: false }])[0];
        let Some(bitmap) = fonts.rasterize(face, glyph.glyph, glyph.fit) else { continue };
        // Ink columns, ignoring the transparent anti-aliasing margin some rasterizers add.
        let bpp = bitmap.format.bytes_per_pixel();
        let inked = |x: u32| (0..bitmap.height).any(|y| bitmap.data[((y * bitmap.width + x) as usize + 1) * bpp - 1] > 16);
        let first = (0..bitmap.width).find(|&x| inked(x)).unwrap() as i32;
        let last = (0..bitmap.width).rfind(|&x| inked(x)).unwrap() as i32;
        let (left, right) = (glyph.x + bitmap.left + first, glyph.x + bitmap.left + last + 1);
        assert!(left >= -1 && right <= width + 1, "{text:?} spills out of its cell: {left}..{right} in 0..{width}");
    }
}
