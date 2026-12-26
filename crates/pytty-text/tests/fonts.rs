use std::path::PathBuf;

use pytty_frame::Underline;
use pytty_text::{BitmapFormat, FontConfig, FontStyle, Fonts, GlyphBitmap, RunCell, Sprite};

fn test_font_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("testdata/fonts")
}

/// JetBrains Mono at `size` pt, without stroke thickening whatever the system's setting.
fn jetbrains_mono(size: f32) -> Fonts {
    let config = FontConfig {
        families: vec!["JetBrains Mono".into()],
        font_files: vec![test_font_dir()],
        size,
        thicken: Some(false),
        ..FontConfig::default()
    };
    Fonts::new(&config, 1.0).expect("test font loads")
}

/// The inked part of a glyph (coverage above 16) whose pen sits `x` px right of the left
/// edge of its cell: columns `left..right` from that edge and rows `top..bottom` down from
/// the top of the cell.
fn ink(bitmap: &GlyphBitmap, x: i32, baseline: u32) -> [i32; 4] {
    let bpp = bitmap.format.bytes_per_pixel();
    let alpha = |c: u32, r: u32| bitmap.data[((r * bitmap.width + c) as usize + 1) * bpp - 1];
    let cols: Vec<i32> = (0..bitmap.width)
        .filter(|&c| (0..bitmap.height).any(|r| alpha(c, r) > 16))
        .map(|c| c as i32)
        .collect();
    let rows: Vec<i32> = (0..bitmap.height)
        .filter(|&r| (0..bitmap.width).any(|c| alpha(c, r) > 16))
        .map(|r| r as i32)
        .collect();
    let (left, top) = (x + bitmap.left, baseline as i32 - bitmap.top);
    [
        left + cols[0],
        left + cols[cols.len() - 1] + 1,
        top + rows[0],
        top + rows[rows.len() - 1] + 1,
    ]
}

fn cells(text: &str) -> Vec<RunCell<'_>> {
    text.char_indices()
        .map(|(i, c)| RunCell {
            text: &text[i..i + c.len_utf8()],
            wide: false,
        })
        .collect()
}

#[test]
fn default_config_has_sane_metrics() {
    let fonts = Fonts::new(&FontConfig::default(), 2.0).unwrap();
    let m = fonts.metrics();
    assert!(m.cell_width >= 8 && m.cell_width < m.cell_height, "{m:?}");
    assert!(
        m.baseline > m.cell_height / 2 && m.baseline < m.cell_height,
        "{m:?}"
    );
    assert!(
        m.underline_position >= m.baseline && m.underline_position < m.cell_height,
        "{m:?}"
    );
    assert!(m.strikethrough_position < m.baseline, "{m:?}");
}

#[test]
fn jetbrains_mono_metrics_are_integral_and_stable() {
    let fonts = jetbrains_mono(20.0 / pytty_text::PX_PER_PT);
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
    let ink = |bm: &pytty_text::GlyphBitmap| bm.data.iter().map(|&v| v as u32).sum::<u32>();
    assert!(
        ink(&b) > ink(&r) * 11 / 10,
        "bold should have more ink: {} vs {}",
        ink(&b),
        ink(&r)
    );
}

#[test]
fn fallback_finds_cjk_and_emoji() {
    let mut fonts = jetbrains_mono(14.0);
    let primary = fonts.face_for("a", FontStyle::Regular);
    let cjk = fonts.face_for("中", FontStyle::Regular);
    assert_ne!(cjk, primary, "JetBrains Mono has no CJK");
    let glyphs = fonts
        .shape(
            cjk,
            &[RunCell {
                text: "中",
                wide: true,
            }],
        )
        .to_vec();
    assert_eq!(glyphs.len(), 1);
    assert_ne!(glyphs[0].glyph, 0, "fallback face maps the character");
    let bitmap = fonts
        .rasterize(cjk, glyphs[0].glyph, glyphs[0].fit)
        .unwrap();
    assert_eq!(bitmap.format, BitmapFormat::Alpha);

    let emoji = fonts.face_for("😀", FontStyle::Regular);
    let glyph = fonts.shape(
        emoji,
        &[RunCell {
            text: "😀",
            wide: true,
        }],
    )[0];
    assert_eq!(glyph.fit.map(|fit| fit.cols), Some(2));
    let bitmap = fonts.rasterize(emoji, glyph.glyph, glyph.fit).unwrap();
    assert_eq!(bitmap.format, BitmapFormat::Rgba);
    let m = *fonts.metrics();
    assert!(
        bitmap.width <= 2 * m.cell_width && bitmap.height <= m.cell_height,
        "{bitmap:?}"
    );
}

#[test]
fn sprites_fill_whole_cells() {
    let fonts = jetbrains_mono(14.0);
    let m = *fonts.metrics();
    let full = fonts.sprite(Sprite::for_char('█').unwrap()).unwrap();
    assert_eq!(
        (full.width, full.height, full.left, full.top),
        (m.cell_width, m.cell_height, 0, m.baseline as i32)
    );
    assert!(full.data.iter().all(|&a| a == 255));
    // A horizontal line spans the full width so neighbours join.
    let line = fonts.sprite(Sprite::for_char('─').unwrap()).unwrap();
    assert_eq!((line.width, line.height), (m.cell_width, m.box_thickness));
    // Blank braille draws nothing.
    assert!(
        fonts
            .sprite(Sprite::for_char('\u{2800}').unwrap())
            .is_none()
    );
    for style in [
        Underline::Single,
        Underline::Double,
        Underline::Curly,
        Underline::Dotted,
        Underline::Dashed,
    ] {
        let bm = fonts.sprite(Sprite::Underline(style)).unwrap();
        assert!(
            bm.top <= m.baseline as i32 - m.underline_position as i32 + 1,
            "{style:?} {bm:?}"
        );
        assert!(
            bm.top - bm.height as i32 >= m.baseline as i32 - m.cell_height as i32,
            "{style:?} below the cell"
        );
    }
    // Every procedural character in range draws something except blank braille.
    for c in (0x2500..=0x259F)
        .chain(0x2801..=0x28FF)
        .chain(0x1FB00..=0x1FB8B)
        .chain(0xE0B0..=0xE0BF)
    {
        let c = char::from_u32(c).unwrap();
        let sprite = Sprite::for_char(c).unwrap();
        assert!(
            fonts.sprite(sprite).is_some(),
            "U+{:04X} draws nothing",
            c as u32
        );
    }
}

#[test]
fn emoji_render_in_colour() {
    let mut fonts = jetbrains_mono(14.0);
    for emoji in ["😀", "👍🏽", "🇫🇮", "❤️", "🦀", "✨", "👨‍👩‍👧", "1️⃣"]
    {
        // Segoe UI Emoji has no flags: it draws the two letters.
        if cfg!(windows) && emoji == "🇫🇮" {
            continue;
        }
        let face = fonts.face_for(emoji, FontStyle::Regular);
        let glyphs = fonts
            .shape(
                face,
                &[RunCell {
                    text: emoji,
                    wide: true,
                }],
            )
            .to_vec();
        // Segoe UI Emoji puts a family together from a glyph for each person.
        let composed = cfg!(windows) && emoji == "👨‍👩‍👧";
        assert!(
            glyphs.len() == 1 || composed && !glyphs.is_empty(),
            "{emoji} should shape to one glyph: {glyphs:?}"
        );
        for glyph in &glyphs {
            let bitmap = fonts
                .rasterize(face, glyph.glyph, glyph.fit)
                .expect("visible");
            assert_eq!(
                bitmap.format,
                BitmapFormat::Rgba,
                "{emoji} is not in colour"
            );
        }
    }
    // Text presentation stays monochrome.
    let face = fonts.face_for("\u{2764}\u{FE0E}", FontStyle::Regular);
    let glyph = fonts.shape(
        face,
        &[RunCell {
            text: "\u{2764}\u{FE0E}",
            wide: false,
        }],
    )[0];
    assert_eq!(
        fonts
            .rasterize(face, glyph.glyph, glyph.fit)
            .map(|b| b.format),
        Some(BitmapFormat::Alpha)
    );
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
            (
                face,
                fonts.shape(face, &[RunCell { text, wide: false }]).to_vec(),
            )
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
        let Some(bitmap) = fonts.rasterize(face, glyph.glyph, glyph.fit) else {
            continue;
        };
        // Ignoring the transparent anti-aliasing margin some rasterizers add.
        let [left, right, ..] = ink(&bitmap, glyph.x, fonts.metrics().baseline);
        assert!(
            left >= -1 && right <= width + 1,
            "{text:?} spills out of its cell: {left}..{right} in 0..{width}"
        );
    }
}

#[test]
fn nerd_font_icons_fit_their_cells() {
    let mut fonts = jetbrains_mono(14.0);
    let m = *fonts.metrics();
    let (w, h) = (m.cell_width as i32, m.cell_height as i32);
    // Ink box of an icon allowed `room` cells.
    let mut place = |text: &str, room: u8| {
        let face = fonts.face_for(text, FontStyle::Regular);
        let glyph = fonts.shape(face, &[RunCell { text, wide: false }])[0];
        let fit = glyph.fit.expect("icons are fitted");
        assert!(fit.is_icon(), "{text:?} has a Nerd Font rule");
        let bitmap = fonts
            .rasterize(face, glyph.glyph, Some(fit.with_room(room)))
            .expect("visible");
        ink(&bitmap, glyph.x, m.baseline)
    };
    // Icons from the built-in Symbols Nerd Font fill their cell's width (or the icon height)
    // and sit centred in it.
    for icon in ["\u{F418}", "\u{E5FF}", "\u{E712}"] {
        let [left, right, top, bottom] = place(icon, 1);
        assert!(
            left >= -1 && right <= w + 1,
            "{icon:?} spills out of its cell: {left}..{right} of {w}"
        );
        assert!(
            right - left >= w - 2,
            "{icon:?} is sized to the cell: {left}..{right} of {w}"
        );
        assert!(
            (top - (h - bottom)).abs() <= 2,
            "{icon:?} is centred: rows {top}..{bottom} of {h}"
        );
    }
    // A wide icon gets bigger with a blank cell after it, but stays within the two cells.
    let one = place("\u{F413}", 1);
    let two = place("\u{F413}", 2);
    assert!(
        two[1] - two[0] > one[1] - one[0] && two[1] <= 2 * w + 1,
        "{one:?} then {two:?}"
    );
    // Powerline extras stretch to the full cell height, against their side of the cell.
    let [left, right, top, bottom] = place("\u{E0C0}", 1);
    assert!(
        left <= 1 && right >= w - 1 && top <= 1 && bottom >= h - 1,
        "flame fills its cell: {left}..{right}, {top}..{bottom}"
    );
    let [_, right, top, bottom] = place("\u{E0B6}", 1);
    assert!(
        (right - w).abs() <= 1 && top <= 1 && bottom >= h - 1,
        "left half circle ends at the right edge: ..{right}, {top}..{bottom}"
    );
}

/// "SF Mono" is macOS's monospaced system font, installed under the hidden family ".SF NS
/// Mono": every style draws with it, and fallback continues from its own list (PingFang
/// for Chinese, as the system UI's), not from Times New Roman's (Songti), which opening it
/// by name gives.
#[cfg(target_vendor = "apple")]
#[test]
fn sf_mono_draws_every_style_and_falls_back_like_it() {
    let config = FontConfig {
        families: vec!["SF Mono".into()],
        thicken: Some(false),
        ..FontConfig::default()
    };
    let mut fonts = Fonts::new(&config, 2.0).unwrap();
    for style in FontStyle::ALL {
        let face = fonts.face_for("a", style);
        let family = fonts.face_family(face).unwrap_or_default();
        assert!(
            matches!(family.as_str(), ".SF NS Mono" | "SF Mono"),
            "{style:?} draws with {family}"
        );
        let cjk = fonts.face_for("中", style);
        let family = fonts.face_family(cjk).unwrap_or_default();
        assert!(
            family.trim_start_matches('.').starts_with("PingFang"),
            "{style:?} falls back to {family} for Chinese"
        );
    }
}
