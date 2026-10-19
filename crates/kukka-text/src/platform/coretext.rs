//! macOS: CoreText rasterization and CTFontCreateForString fallback.

use std::ffi::c_void;
use std::path::Path;
use std::ptr::{self, NonNull};

use objc2_core_foundation::{
    CFArray, CFData, CFNumber, CFRange, CFRetained, CFString, CFURL, CGAffineTransform, CGFloat, CGPoint,
    CGRect,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGGlyph, CGImageAlphaInfo, CGTextDrawingMode,
    kCGColorSpaceSRGB,
};
use objc2_core_text::{
    CTFont, CTFontDescriptor, CTFontManagerCreateFontDescriptorsFromData,
    CTFontManagerCreateFontDescriptorsFromURL, CTFontOrientation, CTFontSymbolicTraits, kCTFontNameAttribute,
    kCTFontURLAttribute,
};
use rustc_hash::FxHashMap;
use skrifa::raw::FileRef;
use skrifa::string::StringId;
use skrifa::{FontRef, MetadataProvider};

use super::{FontLocation, Presentation, SystemFallback};
use crate::collection::is_ignorable;
use crate::raster::{
    BitmapFormat, FaceSource, GlyphBitmap, RasterOptions, Rasterizer, SYNTHETIC_ITALIC_SKEW, synthetic_bold_width,
    unpremultiply,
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
        let gray = CGColorSpace::new_device_gray().ok_or(Error::Platform("CGColorSpaceCreateDeviceGray"))?;
        let srgb = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
            .ok_or(Error::Platform("CGColorSpaceCreateWithName(sRGB)"))?;
        Ok(Self { gray, srgb })
    }

    fn load_face(&mut self, source: &FaceSource<'_>) -> Result<Self::Face, Error> {
        let descriptors = match source.path {
            Some(path) => {
                let url = CFURL::from_file_path(path).ok_or(Error::InvalidFont)?;
                unsafe { CTFontManagerCreateFontDescriptorsFromURL(&url) }
            }
            None => {
                let data = CFData::from_bytes(source.data.as_ref());
                Some(unsafe { CTFontManagerCreateFontDescriptorsFromData(&data) })
            }
        }
        .ok_or(Error::InvalidFont)?;
        // SAFETY: CTFontManager returns an array of CTFontDescriptor.
        let descriptors: CFRetained<CFArray<CTFontDescriptor>> = unsafe { CFRetained::cast_unchecked(descriptors) };
        // Collections list one descriptor per face, variable fonts one per named instance:
        // find ours by PostScript name, falling back to the position.
        let name = FileRef::new(source.data.as_ref())
            .ok()
            .and_then(|file| file.fonts().nth(source.index as usize)?.ok())
            .and_then(|font| postscript_name(&font));
        let by_name = name.and_then(|name| {
            descriptors.iter().find(|d| {
                unsafe { d.attribute(kCTFontNameAttribute) }
                    .and_then(|n| n.downcast::<CFString>().ok())
                    .is_some_and(|n| n.to_string() == name)
            })
        });
        let mut descriptor = by_name
            .or_else(|| descriptors.get(source.index as usize))
            .or_else(|| descriptors.get(0))
            .ok_or(Error::InvalidFont)?;
        for &(tag, value) in source.variations {
            let axis = CFNumber::new_i32(u32::from_be_bytes(tag.to_be_bytes()) as i32);
            descriptor = unsafe { descriptor.copy_with_variation(&axis, value as CGFloat) };
        }
        let matrix = CGAffineTransform {
            a: 1.0,
            b: 0.0,
            c: if source.synthetic_italic { SYNTHETIC_ITALIC_SKEW as CGFloat } else { 0.0 },
            d: 1.0,
            tx: 0.0,
            ty: 0.0,
        };
        let font = unsafe { CTFont::with_font_descriptor(&descriptor, source.size as CGFloat, &matrix) };
        Ok(CoreTextFace { font, size: source.size, matrix, synthetic_bold: source.synthetic_bold })
    }

    fn rasterize(&mut self, face: &CoreTextFace, glyph: u32, size: f32, options: RasterOptions) -> Option<GlyphBitmap> {
        let resized;
        let font = if size == face.size && options.x_scale == 1.0 {
            &face.font
        } else {
            // Stretched before the synthetic italic skew.
            let matrix = CGAffineTransform { a: face.matrix.a * options.x_scale as CGFloat, ..face.matrix };
            resized = unsafe { face.font.copy_with_attributes(size as CGFloat, &matrix, None) };
            &resized
        };
        let mut glyph = glyph as CGGlyph;
        let mut rect = CGRect::default();
        unsafe {
            font.bounding_rects_for_glyphs(CTFontOrientation::Horizontal, NonNull::from(&mut glyph), &mut rect, 1);
        }
        if rect.size.width <= 0.0 || rect.size.height <= 0.0 {
            return None;
        }
        let bold = if face.synthetic_bold && !options.color { synthetic_bold_width(size) as CGFloat } else { 0.0 };
        // Room for anti-aliasing, the synthetic bold stroke and font smoothing dilation.
        let pad = 1.0 + bold / 2.0 + if options.thicken { 1.0 } else { 0.0 };
        let [ox, oy] = options.offset.map(CGFloat::from);
        let x0 = (rect.origin.x + ox - pad).floor();
        let y0 = (rect.origin.y + oy - pad).floor();
        let x1 = (rect.origin.x + ox + rect.size.width + pad).ceil();
        let y1 = (rect.origin.y + oy + rect.size.height + pad).ceil();
        let (width, height) = ((x1 - x0) as usize, (y1 - y0) as usize);

        let (format, space, bitmap_info) = if options.color {
            (BitmapFormat::Rgba, &self.srgb, CGImageAlphaInfo::PremultipliedLast.0)
        } else {
            (BitmapFormat::Alpha, &self.gray, CGImageAlphaInfo::None.0)
        };
        let stride = width * format.bytes_per_pixel();
        let mut data = vec![0u8; stride * height];
        let ctx = unsafe {
            CGBitmapContextCreate(data.as_mut_ptr() as *mut c_void, width, height, 8, stride, Some(space), bitmap_info)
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
        let mut origin = CGPoint { x: ox - x0, y: oy - y0 };
        unsafe { font.draw_glyphs(NonNull::from(&mut glyph), NonNull::from(&mut origin), 1, &ctx) };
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
        Self { bases: FxHashMap::default(), emoji: None }
    }

    fn find(&mut self, text: &str, style: FontStyle, presentation: Presentation, family: &str) -> Option<FontLocation> {
        if presentation == Presentation::Emoji && let Some(location) = self.emoji_location() {
            return Some(location);
        }
        let base = self.bases.entry((family.to_owned(), style)).or_insert_with(|| {
            let font = unsafe { CTFont::with_name(&CFString::from_str(family), 12.0, ptr::null()) };
            let mut traits = CTFontSymbolicTraits::empty();
            traits.set(CTFontSymbolicTraits::TraitBold, style.bold());
            traits.set(CTFontSymbolicTraits::TraitItalic, style.italic());
            let mask = CTFontSymbolicTraits::TraitBold | CTFontSymbolicTraits::TraitItalic;
            unsafe { font.copy_with_symbolic_traits(0.0, ptr::null(), traits, mask) }.unwrap_or(font)
        });
        if presentation == Presentation::Text && let Some(location) = monochrome_in_cascade(base, text) {
            return Some(location);
        }
        let string = CFString::from_str(text);
        let font = unsafe { base.for_string(&string, CFRange::new(0, string.length())) };
        location_of(&font)
    }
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
        let color = unsafe { font.symbolic_traits() }.contains(CTFontSymbolicTraits::TraitColorGlyphs);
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
                let font = unsafe { CTFont::with_name(&CFString::from_static_str("AppleColorEmoji"), 12.0, ptr::null()) };
                let name = unsafe { font.post_script_name() }.to_string();
                if name == "AppleColorEmoji" { location_of(&font) } else { None }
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
    let url = unsafe { font.attribute(kCTFontURLAttribute) }?.downcast::<CFURL>().ok()?;
    let path = url.to_file_path()?;
    let index = collection_index(&path, &name).unwrap_or(0);
    Some(FontLocation { path, index })
}

/// Index of the face named `postscript_name` in a font collection file.
fn collection_index(path: &Path, postscript_name: &str) -> Option<u32> {
    let file = std::fs::File::open(path).ok()?;
    // SAFETY: font files are not modified while mapped (same assumption as fontique).
    let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
    let index = FileRef::new(&map)
        .ok()?
        .fonts()
        .position(|font| font.ok().and_then(|f| self::postscript_name(&f)).is_some_and(|n| n == postscript_name))?;
    Some(index as u32)
}

fn postscript_name(font: &FontRef<'_>) -> Option<String> {
    let name = font.localized_strings(StringId::POSTSCRIPT_NAME).english_or_first()?;
    Some(name.chars().collect())
}
