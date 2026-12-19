//! Per-style families. A process of its own: the second registered font file could otherwise
//! become the last-resort family of the other tests on systems without a monospace font.

use std::path::PathBuf;

use pytty_text::{FontConfig, FontStyle, Fonts, RunCell};

fn cells(text: &str) -> Vec<RunCell<'_>> {
    text.char_indices()
        .map(|(i, c)| RunCell {
            text: &text[i..i + c.len_utf8()],
            wide: false,
        })
        .collect()
}

#[test]
fn style_families_draw_their_styles_and_the_regular_family_fills_in() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let config = FontConfig {
        families: vec!["JetBrains Mono".into()],
        bold_family: Some("Symbols Nerd Font".into()),
        font_files: vec![
            dir.join("testdata/fonts"),
            dir.join("fonts/SymbolsNerdFont-Regular.ttf"),
        ],
        thicken: Some(false),
        ..FontConfig::default()
    };
    let mut fonts = Fonts::new(&config, 1.0).unwrap();
    let icon = "\u{F015}";
    // Bold and bold italic (no family of its own: the bold one) draw with the bold family.
    for style in [FontStyle::Bold, FontStyle::BoldItalic] {
        assert_eq!(
            fonts.face_for(icon, style),
            fonts.face_for("", style),
            "{style:?}"
        );
    }
    // Other styles keep JetBrains Mono, so the icon comes from the built-in symbols font.
    let regular = fonts.face_for("", FontStyle::Regular);
    assert_ne!(fonts.face_for(icon, FontStyle::Regular), regular);
    assert_eq!(
        fonts.face_for(icon, FontStyle::Italic),
        fonts.face_for(icon, FontStyle::Regular)
    );
    // Letters the bold family lacks come from bold JetBrains Mono (its ligatures show it),
    // not from the platform fallback.
    let bold = fonts.face_for("-", FontStyle::Bold);
    assert_ne!(bold, fonts.face_for("", FontStyle::Bold));
    assert_ne!(bold, regular);
    let arrow = fonts.shape(bold, &cells("->"))[0].glyph;
    let hyphen = fonts.shape(bold, &cells("-x"))[0].glyph;
    assert_ne!(arrow, hyphen, "JetBrains Mono's calt arrow");
}
