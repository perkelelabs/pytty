//! macOS: kukka's text next to CoreText drawing the same cells straight into an opaque sRGB
//! bitmap, the way Terminal.app draws, with and without the system's font smoothing. Prints
//! each row's ink (how much the text darkens or lightens its background) relative to
//! CoreText with smoothing, and writes the four renderings stacked: CoreText smoothed,
//! CoreText unsmoothed, kukka, kukka with `thicken`.
//!
//! ```text
//! cargo run --release -p kukka-render --example text_parity -- [OUT.png] [--font FAMILY]
//!     [--font-file PATH] [--size PT] [--scale F]
//! ```
//!
//! CoreText does not hand out system UI fonts such as SF Mono by name, so CoreText loads the
//! font from `--font-file` (SF Mono's by default), else by family.

#[cfg(target_os = "macos")]
#[path = "../tests/support/mod.rs"]
mod support;

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("text_parity needs macOS");
}

#[cfg(target_os = "macos")]
fn main() {
    macos::run();
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::c_void;
    use std::path::PathBuf;
    use std::ptr::NonNull;

    use kukka_frame::{Frame, Rgb};
    use kukka_render::{FontConfig, Image, Padding, Renderer, SurfaceTarget};
    use objc2_core_foundation::{
        CFArray, CFDictionary, CFRetained, CFString, CFURL, CGFloat, CGPoint, CGRect, CGSize,
    };
    use objc2_core_graphics::{
        CGBitmapContextCreate, CGColorSpace, CGContext, CGImageAlphaInfo, kCGColorSpaceSRGB,
    };
    use objc2_core_text::{
        CTFont, CTFontDescriptor, CTFontManagerCreateFontDescriptorsFromURL,
        kCTFontFamilyNameAttribute,
    };

    use super::support;

    const PADDING: f32 = 4.0;

    pub fn run() {
        let mut out = PathBuf::from("text-parity.png");
        let mut font = FontConfig {
            families: vec!["SF Mono".into()],
            thicken: Some(false),
            ..FontConfig::default()
        };
        let mut file = Some(PathBuf::from("/System/Library/Fonts/SFNSMono.ttf"));
        let mut scale = 2.0f32;
        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            let mut value = || args.next().expect("option value");
            match arg.as_str() {
                "--font" => {
                    font.families = vec![value()];
                    file = None;
                }
                "--font-file" => file = Some(PathBuf::from(value())),
                "--size" => font.size = value().parse().expect("size in points"),
                "--scale" => scale = value().parse().expect("scale factor"),
                _ => out = PathBuf::from(arg),
            }
        }
        let frame = support::parity_scene();
        let ours = render(&frame, &font, scale);
        let thick = render(
            &frame,
            &FontConfig {
                thicken: Some(true),
                ..font.clone()
            },
            scale,
        );
        let family = font.families[0].clone();
        let descriptor = descriptor(&family, file.as_deref());
        let smooth = coretext(&frame, &ours, &descriptor, font.pixel_size(scale), true);
        let plain = coretext(&frame, &ours, &descriptor, font.pixel_size(scale), false);

        println!(
            "{family} {} pt at {scale}x, cell {}x{}: ink relative to CoreText with font smoothing",
            font.size, ours.cell.0, ours.cell.1
        );
        println!("row  colours                 CoreText plain   kukka   kukka thicken");
        for (row, (fg, bg)) in colours(&frame).into_iter().enumerate() {
            let reference = ink(&smooth, &ours, row, fg, bg);
            let rel = |image: &Image| ink(image, &ours, row, fg, bg) / reference;
            println!(
                "{row}    {} on {}    {:>8.2}      {:>6.2}   {:>8.2}",
                hex(fg),
                hex(bg),
                rel(&plain),
                rel(&ours.image),
                rel(&thick.image)
            );
        }
        let stacked = stack(&[&smooth, &plain, &ours.image, &thick.image]);
        support::write_png(&out, &stacked);
        println!("{}", out.display());
    }

    struct Rendered {
        image: Image,
        cell: (u32, u32),
        baseline: u32,
        pad: u32,
    }

    fn render(frame: &Frame, font: &FontConfig, scale: f32) -> Rendered {
        let mut renderer =
            Renderer::new(SurfaceTarget::Offscreen, (1, 1), scale, font.clone()).unwrap();
        renderer.set_padding(Padding::uniform(PADDING));
        let cell = renderer.cell_size();
        let pad = (PADDING * scale).round() as u32;
        let size = (
            frame.cols as u32 * cell.0 + 2 * pad,
            frame.row_count() as u32 * cell.1 + 2 * pad,
        );
        renderer.resize(size.0, size.1, scale).unwrap();
        renderer.render(frame).unwrap();
        let baseline = renderer.metrics().baseline;
        Rendered {
            image: renderer.read_pixels().unwrap(),
            cell,
            baseline,
            pad,
        }
    }

    /// The regular face: from `file` (its first instance named Regular, else its first), or
    /// by family.
    fn descriptor(family: &str, file: Option<&std::path::Path>) -> CFRetained<CTFontDescriptor> {
        if let Some(file) = file {
            let url = CFURL::from_file_path(file).expect("font file path");
            let all =
                unsafe { CTFontManagerCreateFontDescriptorsFromURL(&url) }.expect("a font file");
            // SAFETY: CTFontManager returns an array of CTFontDescriptor.
            let all: CFRetained<CFArray<CTFontDescriptor>> =
                unsafe { CFRetained::cast_unchecked(all) };
            let name = |d: &CTFontDescriptor| {
                unsafe {
                    CTFont::with_font_descriptor(d, 12.0, std::ptr::null()).post_script_name()
                }
                .to_string()
            };
            let regular = all.iter().find(|d| name(d).ends_with("-Regular"));
            return regular
                .or_else(|| all.get(0))
                .expect("a face in the font file");
        }
        let name = CFString::from_str(family);
        let attributes =
            CFDictionary::from_slices(&[unsafe { kCTFontFamilyNameAttribute }], &[&*name]);
        unsafe { CTFontDescriptor::with_attributes(attributes.as_opaque()) }
    }

    /// The frame's cells drawn by CoreText into an opaque sRGB bitmap, glyphs on the same
    /// cell grid and baseline as `layout`.
    fn coretext(
        frame: &Frame,
        layout: &Rendered,
        descriptor: &CTFontDescriptor,
        size_px: f32,
        smooth: bool,
    ) -> Image {
        let (width, height) = (layout.image.width as usize, layout.image.height as usize);
        let mut data = vec![0u8; width * height * 4];
        let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })).unwrap();
        let ctx = unsafe {
            CGBitmapContextCreate(
                data.as_mut_ptr().cast::<c_void>(),
                width,
                height,
                8,
                width * 4,
                Some(&space),
                CGImageAlphaInfo::PremultipliedLast.0,
            )
        }
        .unwrap();
        let c = Some(&*ctx);
        let font = unsafe {
            CTFont::with_font_descriptor(descriptor, size_px as CGFloat, std::ptr::null())
        };
        CGContext::set_should_antialias(c, true);
        CGContext::set_allows_font_smoothing(c, smooth);
        CGContext::set_should_smooth_fonts(c, smooth);
        let (cw, ch) = (layout.cell.0 as f64, layout.cell.1 as f64);
        let pad = layout.pad as f64;
        // Everything first in the background of the first row, like the padding.
        let fill = |rgb: Rgb, rect: CGRect| {
            CGContext::set_rgb_fill_color(
                c,
                rgb.r as f64 / 255.0,
                rgb.g as f64 / 255.0,
                rgb.b as f64 / 255.0,
                1.0,
            );
            CGContext::fill_rect(c, rect);
        };
        fill(
            frame.background,
            CGRect::new(CGPoint::ZERO, CGSize::new(width as f64, height as f64)),
        );
        for (r, row) in frame.rows.iter().enumerate() {
            // CoreGraphics counts y up from the bottom.
            let top = height as f64 - pad - r as f64 * ch;
            for (col, cell) in row.cells.iter().enumerate() {
                fill(
                    cell.style.bg,
                    CGRect::new(
                        CGPoint::new(pad + col as f64 * cw, top - ch),
                        CGSize::new(cw, ch),
                    ),
                );
            }
            for (col, cell) in row.cells.iter().enumerate() {
                let Some(ch16) = cell.text.encode_utf16().next() else {
                    continue;
                };
                let mut chars = [ch16];
                let mut glyph = [0u16];
                unsafe {
                    font.glyphs_for_characters(
                        NonNull::from(&mut chars).cast(),
                        NonNull::from(&mut glyph).cast(),
                        1,
                    )
                };
                let fg = cell.style.fg;
                CGContext::set_rgb_fill_color(
                    c,
                    fg.r as f64 / 255.0,
                    fg.g as f64 / 255.0,
                    fg.b as f64 / 255.0,
                    1.0,
                );
                let mut origin = CGPoint::new(pad + col as f64 * cw, top - layout.baseline as f64);
                unsafe {
                    font.draw_glyphs(
                        NonNull::from(&mut glyph).cast(),
                        NonNull::from(&mut origin),
                        1,
                        &ctx,
                    )
                };
            }
        }
        drop(ctx);
        Image {
            width: width as u32,
            height: height as u32,
            rgba: data,
        }
    }

    /// Each row's text colour and background (the first glyph cell's).
    fn colours(frame: &Frame) -> Vec<(Rgb, Rgb)> {
        frame
            .rows
            .iter()
            .map(|row| (row.cells[0].style.fg, row.cells[0].style.bg))
            .collect()
    }

    /// How far row `row`'s pixels move from the background towards the text colour, summed:
    /// the number of fully inked pixels it amounts to, in sRGB values (how gamma-space
    /// renderers like CoreText and DirectWrite blend).
    fn ink(image: &Image, layout: &Rendered, row: usize, fg: Rgb, bg: Rgb) -> f64 {
        let luma = |r: u8, g: u8, b: u8| 0.2126 * r as f64 + 0.7152 * g as f64 + 0.0722 * b as f64;
        let (lf, lb) = (luma(fg.r, fg.g, fg.b), luma(bg.r, bg.g, bg.b));
        let y0 = (layout.pad + row as u32 * layout.cell.1) as usize;
        let mut total = 0.0;
        for y in y0..y0 + layout.cell.1 as usize {
            for x in layout.pad as usize..(image.width - layout.pad) as usize {
                let p = &image.rgba[(y * image.width as usize + x) * 4..][..3];
                total += ((luma(p[0], p[1], p[2]) - lb) / (lf - lb)).clamp(0.0, 1.0);
            }
        }
        total
    }

    fn hex(rgb: Rgb) -> String {
        format!("#{:02x}{:02x}{:02x}", rgb.r, rgb.g, rgb.b)
    }

    fn stack(images: &[&Image]) -> Image {
        let width = images[0].width;
        let rgba = images
            .iter()
            .flat_map(|image| image.rgba.iter().copied())
            .collect();
        Image {
            width,
            height: images.iter().map(|i| i.height).sum(),
            rgba,
        }
    }
}
