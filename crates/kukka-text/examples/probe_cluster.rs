use kukka_text::{FontConfig, FontStyle, Fonts, RunCell};
fn main() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("testdata/fonts");
    for families in [vec!["JetBrains Mono".to_string()], vec!["Adwaita Mono".to_string()]] {
        let config = FontConfig { families: families.clone(), font_files: vec![dir.clone()], size: 9.75, ..FontConfig::default() };
        let mut fonts = Fonts::new(&config, 2.0).unwrap();
        for text in ["\u{2764}", "\u{2764}\u{FE0E}", "\u{263A}", "\u{263A}\u{FE0E}", "a\u{FE0E}", "\u{263A}\u{200D}"] {
            let face = fonts.face_for(text, FontStyle::Regular);
            let glyphs = fonts.shape(face, &[RunCell { text, wide: false }]).to_vec();
            let bitmaps: Vec<_> = glyphs.iter().map(|g| fonts.rasterize(face, g.glyph, 1).map(|b| (b.format, b.width, b.height, b.left))).collect();
            println!("{families:?} {text:?} -> {face:?} {:?} {bitmaps:?}", glyphs.iter().map(|g| (g.glyph, g.x)).collect::<Vec<_>>());
        }
    }
}
