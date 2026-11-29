//! macOS: CoreText rasterization and CTFontCreateForString fallback.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};

use objc2_core_foundation::{
    CFArray, CFData, CFDictionary, CFNumber, CFRange, CFRetained, CFSet, CFString, CFURL,
    CGAffineTransform, CGFloat, CGPoint, CGRect, kCFTypeSetCallBacks,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGGlyph, CGImageAlphaInfo, CGTextDrawingMode,
    kCGColorSpaceSRGB,
};
use objc2_core_text::{
    CTFont, CTFontDescriptor, CTFontManagerCreateFontDescriptorsFromData,
    CTFontManagerCreateFontDescriptorsFromURL, CTFontOrientation, CTFontSymbolicTraits,
    kCTFontFamilyNameAttribute, kCTFontNameAttribute, kCTFontURLAttribute,
};
use rustc_hash::FxHashMap;
use skrifa::FontRef;
use skrifa::raw::FileRef;
use skrifa::string::StringId;

use super::{FallbackBase, FontLocation, Presentation, SystemFallback};
use crate::collection::{HIDDEN_FAMILIES, is_ignorable};
use crate::face::font_name;
use crate::raster::{
    BitmapFormat, FaceSource, GlyphBitmap, RasterOptions, Rasterizer, SYNTHETIC_ITALIC_SKEW,
    synthetic_bold_width, unpremultiply,
};
use crate::{Error, FontStyle};

pub(crate) struct CoreTextRasterizer {
    gray: CFRetained<CGColorSpace>,
    srgb: CFRetained<CGColorSpace>,
}

pub(crate) struct CoreTextFace {
    font: CFRetained<CTFont>,
    size: f32,
    matrix: CGAffineTransform,
    synthetic_bold: bool,
}

// CTFont is immutable and documented as thread-safe.
unsafe impl Send for CoreTextFace {}

impl Rasterizer for CoreTextRasterizer {
    type Face = CoreTextFace;

    fn new() -> Result<Self, Error> {
        let gray = CGColorSpace::new_device_gray()
            .ok_or(Error::Platform("CGColorSpaceCreateDeviceGray"))?;
        let srgb = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
            .ok_or(Error::Platform("CGColorSpaceCreateWithName(sRGB)"))?;
        Ok(Self { gray, srgb })
    }

    fn load_face(&mut self, source: &FaceSource<'_>) -> Result<Self::Face, Error> {
        let mut descriptor = face_descriptor(source.data.as_ref(), source.path, source.index)
            .ok_or(Error::InvalidFont)?;
        for &(tag, value) in source.variations {
            let axis = CFNumber::new_i32(u32::from_be_bytes(tag.to_be_bytes()) as i32);
            descriptor = unsafe { descriptor.copy_with_variation(&axis, value as CGFloat) };
        }
        let matrix = CGAffineTransform {
            a: 1.0,
            b: 0.0,
            c: if source.synthetic_italic {
                SYNTHETIC_ITALIC_SKEW as CGFloat
            } else {
                0.0
            },
            d: 1.0,
            tx: 0.0,
            ty: 0.0,
        };
        let font =
            unsafe { CTFont::with_font_descriptor(&descriptor, source.size as CGFloat, &matrix) };
        Ok(CoreTextFace {
            font,
            size: source.size,
            matrix,
            synthetic_bold: source.synthetic_bold,
        })
    }

    fn rasterize(
        &mut self,
        face: &CoreTextFace,
        glyph: u32,
        size: f32,
        options: RasterOptions,
    ) -> Option<GlyphBitmap> {
        let resized;
        let font = if size == face.size && options.x_scale == 1.0 {
            &face.font
        } else {
            // Stretched before the synthetic italic skew.
            let matrix = CGAffineTransform {
                a: face.matrix.a * options.x_scale as CGFloat,
                ..face.matrix
            };
            resized = unsafe {
                face.font
                    .copy_with_attributes(size as CGFloat, &matrix, None)
            };
            &resized
        };
        let mut glyph = glyph as CGGlyph;
        let mut rect = CGRect::default();
        unsafe {
            font.bounding_rects_for_glyphs(
                CTFontOrientation::Horizontal,
                NonNull::from(&mut glyph),
                &mut rect,
                1,
            );
        }
        if rect.size.width <= 0.0 || rect.size.height <= 0.0 {
            return None;
        }
        let bold = if face.synthetic_bold && !options.color {
            synthetic_bold_width(size) as CGFloat
        } else {
            0.0
        };
        // Room for anti-aliasing, the synthetic bold stroke and font smoothing dilation.
        let pad = 1.0 + bold / 2.0 + if options.thicken { 1.0 } else { 0.0 };
        let [ox, oy] = options.offset.map(CGFloat::from);
        let x0 = (rect.origin.x + ox - pad).floor();
        let y0 = (rect.origin.y + oy - pad).floor();
        let x1 = (rect.origin.x + ox + rect.size.width + pad).ceil();
        let y1 = (rect.origin.y + oy + rect.size.height + pad).ceil();
        let (width, height) = ((x1 - x0) as usize, (y1 - y0) as usize);

        let (format, space, bitmap_info) = if options.color {
            (
                BitmapFormat::Rgba,
                &self.srgb,
                CGImageAlphaInfo::PremultipliedLast.0,
            )
        } else {
            (BitmapFormat::Alpha, &self.gray, CGImageAlphaInfo::None.0)
        };
        let stride = width * format.bytes_per_pixel();
        let mut data = vec![0u8; stride * height];
        let ctx = unsafe {
            CGBitmapContextCreate(
                data.as_mut_ptr() as *mut c_void,
                width,
                height,
                8,
                stride,
                Some(space),
                bitmap_info,
            )
        }?;
        let c = Some(&*ctx);
        CGContext::set_allows_antialiasing(c, true);
        CGContext::set_should_antialias(c, true);
        CGContext::set_allows_font_smoothing(c, options.thicken);
        CGContext::set_should_smooth_fonts(c, options.thicken);
        CGContext::set_allows_font_subpixel_positioning(c, true);
        CGContext::set_should_subpixel_position_fonts(c, true);
        CGContext::set_allows_font_subpixel_quantization(c, false);
        CGContext::set_should_subpixel_quantize_fonts(c, false);
        if options.color {
            CGContext::set_rgb_fill_color(c, 0.0, 0.0, 0.0, 1.0);
        } else {
            CGContext::set_gray_fill_color(c, 1.0, 1.0);
            CGContext::set_gray_stroke_color(c, 1.0, 1.0);
        }
        if bold > 0.0 {
            CGContext::set_text_drawing_mode(c, CGTextDrawingMode::FillStroke);
            CGContext::set_line_width(c, bold);
        }
        let mut origin = CGPoint {
            x: ox - x0,
            y: oy - y0,
        };
        unsafe {
            font.draw_glyphs(
                NonNull::from(&mut glyph),
                NonNull::from(&mut origin),
                1,
                &ctx,
            )
        };
        drop(ctx);

        if options.color {
            unpremultiply(&mut data);
        }
        Some(GlyphBitmap {
            width: width as u32,
            height: height as u32,
            left: x0 as i32,
            top: y1 as i32,
            format,
            data,
        })
    }
}

pub(crate) struct CoreTextFallback {
    bases: FxHashMap<(String, FontStyle), CFRetained<CTFont>>,
    emoji: Option<Option<FontLocation>>,
}

// See `CoreTextFace`.
unsafe impl Send for CoreTextFallback {}

impl SystemFallback for CoreTextFallback {
    fn new() -> Self {
        Self {
            bases: FxHashMap::default(),
            emoji: None,
        }
    }

    fn find(
        &mut self,
        text: &str,
        style: FontStyle,
        presentation: Presentation,
        base: &FallbackBase<'_>,
    ) -> Option<FontLocation> {
        if presentation == Presentation::Emoji
            && let Some(location) = self.emoji_location()
        {
            return Some(location);
        }
        let base = self
            .bases
            .entry((base.family.to_owned(), style))
            .or_insert_with(|| base_font(base, style));
        if presentation == Presentation::Text
            && let Some(location) = monochrome_in_cascade(base, text)
        {
            return Some(location);
        }
        let string = CFString::from_str(text);
        let font = unsafe { base.for_string(&string, CFRange::new(0, string.length())) };
        location_of(&font)
    }
}

/// The files of installed family `name`: every face CoreText matches by family name, without
/// reading any font file. macOS's hidden system families (".SF NS Mono") match nothing, but a
/// font made from a descriptor naming them is theirs, and their other styles are the files
/// next to its file named like it (SFNSMono.ttf, SFNSMonoItalic.ttf). Asking CoreText for
/// their styles would look them up by name, which hidden fonts answer with Times.
pub(crate) fn family_files(name: &str) -> Vec<PathBuf> {
    let key = unsafe { kCTFontFamilyNameAttribute };
    let attributes =
        CFDictionary::<CFString, CFString>::from_slices(&[key], &[&CFString::from_str(name)]);
    let descriptor = unsafe { CTFontDescriptor::with_attributes(attributes.as_opaque()) };
    let mut values = [(key as *const CFString).cast::<c_void>()];
    // SAFETY: one CFString, with the CFType callbacks.
    let mandatory = unsafe { CFSet::new(None, values.as_mut_ptr(), 1, &kCFTypeSetCallBacks) };
    let matches = unsafe { descriptor.matching_font_descriptors(mandatory.as_deref()) };
    // SAFETY: CoreText returns an array of CTFontDescriptor.
    let matches: Option<CFRetained<CFArray<CTFontDescriptor>>> =
        matches.map(|m| unsafe { CFRetained::cast_unchecked(m) });
    let mut files: Vec<PathBuf> = matches
        .iter()
        .flat_map(|matches| matches.iter())
        .filter_map(|descriptor| {
            let url = unsafe { descriptor.attribute(kCTFontURLAttribute) }?
                .downcast::<CFURL>()
                .ok()?;
            url.to_file_path()
        })
        .collect();
    if files.is_empty() && HIDDEN_FAMILIES.iter().any(|family| family.hidden == name) {
        let font = unsafe { CTFont::with_font_descriptor(&descriptor, 12.0, ptr::null()) };
        if unsafe { font.family_name() }.to_string() == name
            && let Some(file) = location_of(&font).map(|location| location.path)
        {
            files.extend(siblings(&file));
            files.push(file);
        }
    }
    files.sort();
    files.dedup();
    files
}

/// The other files in `file`'s directory whose names start with its name (without extension).
fn siblings(file: &Path) -> Vec<PathBuf> {
    let (Some(dir), Some(stem)) = (file.parent(), file.file_stem().and_then(|s| s.to_str())) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(stem))
        })
        .map(|entry| entry.path())
        .collect()
}

/// The family of the installed font whose PostScript name is `name`. SF Mono's fonts,
/// hidden (".SFNSMono-Bold") or installed ("SFMono-Bold"), are "SF Mono", which finds either.
pub(crate) fn family_for_postscript_name(name: &str) -> Option<String> {
    if let Some(family) = HIDDEN_FAMILIES
        .iter()
        .find(|family| family.postscript.iter().any(|p| name.starts_with(p)))
    {
        return Some(family.name.to_owned());
    }
    // Other hidden system fonts cannot be opened by name (CoreText answers with Times).
    if name.is_empty() || name.starts_with('.') {
        return None;
    }
    let font = unsafe { CTFont::with_name(&CFString::from_str(name), 12.0, ptr::null()) };
    // An unknown name gets some other font.
    (unsafe { font.post_script_name() }.to_string() == name)
        .then(|| unsafe { font.family_name() }.to_string())
}

/// The font CoreText's fallback continues from: the style's primary face, opened from its
/// file as the rasterizer opens it, with the style's traits. Not by family name: macOS's
/// own families are hidden (SF Mono is ".SF NS Mono"), and CoreText answers those with
/// Times New Roman (and a warning), whose fallback list has serif CJK fonts.
fn base_font(base: &FallbackBase<'_>, style: FontStyle) -> CFRetained<CTFont> {
    let font = match face_descriptor(base.data, base.path, base.index) {
        Some(descriptor) => unsafe { CTFont::with_font_descriptor(&descriptor, 12.0, ptr::null()) },
        None => unsafe { CTFont::with_name(&CFString::from_str(base.family), 12.0, ptr::null()) },
    };
    let mut traits = CTFontSymbolicTraits::empty();
    traits.set(CTFontSymbolicTraits::TraitBold, style.bold());
    traits.set(CTFontSymbolicTraits::TraitItalic, style.italic());
    let mask = CTFontSymbolicTraits::TraitBold | CTFontSymbolicTraits::TraitItalic;
    unsafe { font.copy_with_symbolic_traits(0.0, ptr::null(), traits, mask) }.unwrap_or(font)
}

/// The descriptor of face `index` of a font file (`path`), or of font `data` in memory.
/// Collections list one descriptor per face and variable fonts one per named instance, so
/// it is found by PostScript name, falling back to the position.
fn face_descriptor(
    data: &[u8],
    path: Option<&Path>,
    index: u32,
) -> Option<CFRetained<CTFontDescriptor>> {
    let descriptors = match path {
        Some(path) => {
            let url = CFURL::from_file_path(path)?;
            unsafe { CTFontManagerCreateFontDescriptorsFromURL(&url) }?
        }
        None => unsafe { CTFontManagerCreateFontDescriptorsFromData(&CFData::from_bytes(data)) },
    };
    // SAFETY: CTFontManager returns an array of CTFontDescriptor.
    let descriptors: CFRetained<CFArray<CTFontDescriptor>> =
        unsafe { CFRetained::cast_unchecked(descriptors) };
    let name = FileRef::new(data)
        .ok()
        .and_then(|file| file.fonts().nth(index as usize)?.ok())
        .and_then(|font| postscript_name(&font));
    let by_name = name.and_then(|name| {
        descriptors.iter().find(|d| {
            unsafe { d.attribute(kCTFontNameAttribute) }
                .and_then(|n| n.downcast::<CFString>().ok())
                .is_some_and(|n| n.to_string() == name)
        })
    });
    by_name
        .or_else(|| descriptors.get(index as usize))
        .or_else(|| descriptors.get(0))
}

/// CoreText picks Apple Color Emoji even for VS15; walk the cascade list for the first
/// monochrome font with every character instead.
fn monochrome_in_cascade(base: &CTFont, text: &str) -> Option<FontLocation> {
    let chars: String = text.chars().filter(|&c| !is_ignorable(c)).collect();
    let mut utf16: Vec<u16> = chars.encode_utf16().collect();
    let mut glyphs = vec![0 as CGGlyph; utf16.len()];
    let list = unsafe { base.default_cascade_list_for_languages(None) }?;
    // SAFETY: the cascade list holds CTFontDescriptors.
    let list: CFRetained<CFArray<CTFontDescriptor>> = unsafe { CFRetained::cast_unchecked(list) };
    list.iter().find_map(|descriptor| {
        let font = unsafe { CTFont::with_font_descriptor(&descriptor, 12.0, ptr::null()) };
        let color =
            unsafe { font.symbolic_traits() }.contains(CTFontSymbolicTraits::TraitColorGlyphs);
        let covers = !utf16.is_empty()
            && unsafe {
                font.glyphs_for_characters(
                    NonNull::from(&mut utf16[0]),
                    NonNull::from(&mut glyphs[0]),
                    utf16.len() as isize,
                )
            };
        (!color && covers).then(|| location_of(&font)).flatten()
    })
}

impl CoreTextFallback {
    fn emoji_location(&mut self) -> Option<FontLocation> {
        self.emoji
            .get_or_insert_with(|| {
                let font = unsafe {
                    CTFont::with_name(
                        &CFString::from_static_str("AppleColorEmoji"),
                        12.0,
                        ptr::null(),
                    )
                };
                let name = unsafe { font.post_script_name() }.to_string();
                if name == "AppleColorEmoji" {
                    location_of(&font)
                } else {
                    None
                }
            })
            .clone()
    }
}

/// The file and collection index of a CTFont, unless it is CoreText's LastResort font.
fn location_of(font: &CTFont) -> Option<FontLocation> {
    let name = unsafe { font.post_script_name() }.to_string();
    if name == "LastResort" {
        return None;
    }
    let url = unsafe { font.attribute(kCTFontURLAttribute) }?
        .downcast::<CFURL>()
        .ok()?;
    let path = url.to_file_path()?;
    let index = collection_index(&path, &name).unwrap_or(0);
    Some(FontLocation { path, index })
}

/// Index of the face named `postscript_name` in a font collection file.
fn collection_index(path: &Path, postscript_name: &str) -> Option<u32> {
    let file = std::fs::File::open(path).ok()?;
    // SAFETY: font files are not modified while mapped (same assumption as fontique).
    let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
    let index = FileRef::new(&map).ok()?.fonts().position(|font| {
        font.ok()
            .and_then(|f| self::postscript_name(&f))
            .is_some_and(|n| n == postscript_name)
    })?;
    Some(index as u32)
}

fn postscript_name(font: &FontRef<'_>) -> Option<String> {
    font_name(font, StringId::POSTSCRIPT_NAME)
}
