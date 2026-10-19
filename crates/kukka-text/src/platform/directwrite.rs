//! Windows: DirectWrite rasterization (Direct2D for colour glyphs) and
//! `IDWriteFontFallback::MapCharacters` fallback.

use std::ffi::{OsString, c_void};
use std::mem::ManuallyDrop;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT};
use windows::Win32::Graphics::Direct2D::{
    D2D1_COLOR_BITMAP_GLYPH_SNAP_OPTION_DEFAULT, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1DeviceContext7, ID2D1Factory, ID2D1SvgGlyphStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_AXIS_TAG, DWRITE_FONT_AXIS_VALUE, DWRITE_FONT_FACE_TYPE,
    DWRITE_FONT_FILE_TYPE, DWRITE_FONT_SIMULATIONS, DWRITE_FONT_SIMULATIONS_BOLD, DWRITE_FONT_SIMULATIONS_OBLIQUE,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_GLYPH_OFFSET, DWRITE_GLYPH_RUN, DWRITE_GRID_FIT_MODE_DEFAULT, DWRITE_MATRIX, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_READING_DIRECTION, DWRITE_READING_DIRECTION_LEFT_TO_RIGHT, DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
    DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE, DWRITE_TEXTURE_ALIASED_1x1, DWriteCreateFactory, IDWriteFactory,
    IDWriteFactory2, IDWriteFactory5, IDWriteFactory6, IDWriteFont, IDWriteFontCollection, IDWriteFontFace,
    IDWriteFontFallback, IDWriteFontFile, IDWriteInMemoryFontFileLoader, IDWriteLocalFontFileLoader,
    IDWriteNumberSubstitution, IDWriteRenderingParams1, IDWriteTextAnalysisSource, IDWriteTextAnalysisSource_Impl,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapCacheOnLoad,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::core::{BOOL, HSTRING, Interface, OutRef, implement};
use windows_numerics::Vector2;

use super::{FontLocation, Presentation, SystemFallback};
use crate::raster::{BitmapFormat, FaceSource, GlyphBitmap, RasterOptions, Rasterizer, TextContrast, unpremultiply};
use crate::{Error, FontStyle};

fn platform(_: windows::core::Error) -> Error {
    Error::Platform("DirectWrite")
}

pub(crate) struct DirectWriteRasterizer {
    factory: IDWriteFactory2,
    /// For fonts that only exist in memory.
    memory_loader: Option<IDWriteInMemoryFontFileLoader>,
    /// Created on the first colour glyph.
    color: Option<ColorTarget>,
    contrast: TextContrast,
}

pub(crate) struct DirectWriteFace {
    face: IDWriteFontFace,
}

// DirectWrite font faces are free-threaded.
unsafe impl Send for DirectWriteFace {}
// The factory is shared and free-threaded; the Direct2D objects are only used by the
// thread that owns the rasterizer at the time.
unsafe impl Send for DirectWriteRasterizer {}

impl Rasterizer for DirectWriteRasterizer {
    type Face = DirectWriteFace;

    fn new() -> Result<Self, Error> {
        let factory: IDWriteFactory2 = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.map_err(platform)?;
        let contrast = system_contrast(&factory);
        Ok(Self { factory, memory_loader: None, color: None, contrast })
    }

    fn text_contrast(&self) -> TextContrast {
        self.contrast
    }

    fn load_face(&mut self, source: &FaceSource<'_>) -> Result<Self::Face, Error> {
        let file = self.font_file(source)?;
        let mut simulations = DWRITE_FONT_SIMULATIONS(0);
        if source.synthetic_bold {
            simulations |= DWRITE_FONT_SIMULATIONS_BOLD;
        }
        if source.synthetic_italic {
            simulations |= DWRITE_FONT_SIMULATIONS_OBLIQUE;
        }
        // Variable instances need IDWriteFactory6 (Windows 10 1803+); without it, or for static
        // fonts, use the default instance.
        let instance = (!source.variations.is_empty())
            .then(|| self.variable_face(&file, source.index, simulations, source.variations))
            .flatten();
        let face = match instance {
            Some(face) => face,
            None => {
                let mut supported = BOOL::default();
                let mut file_type = DWRITE_FONT_FILE_TYPE::default();
                let mut face_type = DWRITE_FONT_FACE_TYPE::default();
                let mut faces = 0;
                unsafe { file.Analyze(&mut supported, &mut file_type, Some(&mut face_type), &mut faces) }
                    .map_err(platform)?;
                if !supported.as_bool() {
                    return Err(Error::InvalidFont);
                }
                unsafe { self.factory.CreateFontFace(face_type, &[Some(file)], source.index, simulations) }
                    .map_err(platform)?
            }
        };
        Ok(DirectWriteFace { face })
    }

    fn rasterize(&mut self, face: &DirectWriteFace, glyph: u32, size: f32, options: RasterOptions) -> Option<GlyphBitmap> {
        let index = u16::try_from(glyph).ok()?;
        let advance = 0.0f32;
        let offset = DWRITE_GLYPH_OFFSET::default();
        let run = DWRITE_GLYPH_RUN {
            fontFace: ManuallyDrop::new(Some(face.face.clone())),
            fontEmSize: size,
            glyphCount: 1,
            glyphIndices: &index,
            glyphAdvances: &advance,
            glyphOffsets: &offset,
            isSideways: false.into(),
            bidiLevel: 0,
        };
        let color = if options.color {
            if self.color.is_none() {
                self.color = ColorTarget::new().inspect_err(|e| log::warn!("colour glyphs unavailable: {e}")).ok();
            }
            self.color.as_ref().and_then(|target| target.draw(&run, size))
        } else {
            None
        };
        // Without colour support (older Windows) the outline still draws, monochrome.
        let bitmap = color.or_else(|| self.coverage(&run, options));
        drop(ManuallyDrop::into_inner(run.fontFace));
        bitmap
    }
}

impl DirectWriteRasterizer {
    fn variable_face(
        &self,
        file: &IDWriteFontFile,
        index: u32,
        simulations: DWRITE_FONT_SIMULATIONS,
        variations: &[(skrifa::Tag, f32)],
    ) -> Option<IDWriteFontFace> {
        let factory: IDWriteFactory6 = self.factory.cast().ok()?;
        let resource = unsafe { factory.CreateFontResource(file, index) }.ok()?;
        let axes: Vec<DWRITE_FONT_AXIS_VALUE> = variations
            .iter()
            .map(|&(tag, value)| DWRITE_FONT_AXIS_VALUE {
                axisTag: DWRITE_FONT_AXIS_TAG(u32::from_le_bytes(tag.to_be_bytes())),
                value,
            })
            .collect();
        unsafe { resource.CreateFontFace(simulations, &axes) }.ok()?.cast().ok()
    }

    fn font_file(&mut self, source: &FaceSource<'_>) -> Result<IDWriteFontFile, Error> {
        if let Some(path) = source.path {
            let path = HSTRING::from(path.as_os_str());
            return unsafe { self.factory.CreateFontFileReference(&path, None) }.map_err(platform);
        }
        let loader = match &self.memory_loader {
            Some(loader) => loader.clone(),
            None => {
                let factory: IDWriteFactory5 = self.factory.cast().map_err(platform)?;
                let loader = unsafe { factory.CreateInMemoryFontFileLoader() }.map_err(platform)?;
                unsafe { factory.RegisterFontFileLoader(&loader) }.map_err(platform)?;
                self.memory_loader = Some(loader.clone());
                loader
            }
        };
        let data = source.data.as_ref();
        let factory: IDWriteFactory = self.factory.cast().map_err(platform)?;
        // Without an owner object the loader keeps its own copy of the data.
        unsafe {
            loader.CreateInMemoryFontFileReference(
                &factory,
                data.as_ptr() as *const c_void,
                data.len() as u32,
                None::<&windows::core::IUnknown>,
            )
        }
        .map_err(platform)
    }

    /// Grayscale coverage from `CreateGlyphRunAnalysis`.
    fn coverage(&self, run: &DWRITE_GLYPH_RUN, options: RasterOptions) -> Option<GlyphBitmap> {
        let stretch = DWRITE_MATRIX { m11: options.x_scale, m22: 1.0, ..Default::default() };
        let analysis = unsafe {
            self.factory.CreateGlyphRunAnalysis(
                run,
                (options.x_scale != 1.0).then_some(&stretch as *const DWRITE_MATRIX),
                DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
                DWRITE_MEASURING_MODE_NATURAL,
                DWRITE_GRID_FIT_MODE_DEFAULT,
                DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE,
                // DirectWrite's y axis points down.
                options.offset[0],
                -options.offset[1],
            )
        }
        .ok()?;
        let bounds = unsafe { analysis.GetAlphaTextureBounds(DWRITE_TEXTURE_ALIASED_1x1) }.ok()?;
        let (width, height) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
        if width <= 0 || height <= 0 {
            return None;
        }
        let mut data = vec![0u8; (width * height) as usize];
        unsafe { analysis.CreateAlphaTexture(DWRITE_TEXTURE_ALIASED_1x1, &bounds, &mut data) }.ok()?;
        Some(GlyphBitmap {
            width: width as u32,
            height: height as u32,
            left: bounds.left,
            top: -bounds.top,
            format: BitmapFormat::Alpha,
            data,
        })
    }
}

/// Direct2D on a WIC bitmap for colour glyphs.
struct ColorTarget {
    d2d: ID2D1Factory,
    wic: IWICImagingFactory,
}

impl ColorTarget {
    fn new() -> windows::core::Result<Self> {
        // WIC needs COM on this thread; an existing apartment of either kind is fine.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let d2d = unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }?;
        let wic = unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }?;
        Ok(Self { d2d, wic })
    }

    fn draw(&self, run: &DWRITE_GLYPH_RUN, size: f32) -> Option<GlyphBitmap> {
        // Room for any glyph of the em size, pen on a baseline well inside.
        let dim = (size * 2.0).ceil() as u32 + 4;
        let origin = Vector2 { X: (size * 0.25).ceil() + 2.0, Y: (size * 1.4).ceil() + 2.0 };
        let bitmap = unsafe { self.wic.CreateBitmap(dim, dim, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad) }.ok()?;
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let target = unsafe { self.d2d.CreateWicBitmapRenderTarget(&bitmap, &props) }.ok()?;
        // Windows 11: draws COLR v0/v1, sbix, CBDT and SVG glyphs.
        let context: ID2D1DeviceContext7 = target.cast().ok()?;
        let black = D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
        let brush = unsafe { target.CreateSolidColorBrush(&black, None) }.ok()?;
        unsafe {
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            target.BeginDraw();
            target.Clear(Some(&D2D1_COLOR_F::default()));
            context.DrawGlyphRunWithColorSupport(
                origin,
                run,
                None,
                &brush,
                None::<&ID2D1SvgGlyphStyle>,
                0,
                DWRITE_MEASURING_MODE_NATURAL,
                D2D1_COLOR_BITMAP_GLYPH_SNAP_OPTION_DEFAULT,
            );
            target.EndDraw(None, None).ok()?;
        }
        let stride = dim * 4;
        let mut bgra = vec![0u8; (stride * dim) as usize];
        unsafe { bitmap.CopyPixels(std::ptr::null(), stride, &mut bgra) }.ok()?;
        trim_bgra(&bgra, dim, origin)
    }
}

/// Crops premultiplied BGRA to its visible pixels and converts to straight RGBA.
fn trim_bgra(bgra: &[u8], dim: u32, origin: Vector2) -> Option<GlyphBitmap> {
    let dim = dim as usize;
    let alpha = |x: usize, y: usize| bgra[(y * dim + x) * 4 + 3];
    let rows: Vec<usize> = (0..dim).filter(|&y| (0..dim).any(|x| alpha(x, y) != 0)).collect();
    let (top, bottom) = (*rows.first()?, *rows.last()? + 1);
    let cols: Vec<usize> = (0..dim).filter(|&x| (top..bottom).any(|y| alpha(x, y) != 0)).collect();
    let (left, right) = (*cols.first()?, *cols.last()? + 1);
    let mut data = Vec::with_capacity((right - left) * (bottom - top) * 4);
    for y in top..bottom {
        for px in bgra[(y * dim + left) * 4..(y * dim + right) * 4].as_chunks::<4>().0 {
            data.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
    }
    unpremultiply(&mut data);
    Some(GlyphBitmap {
        width: (right - left) as u32,
        height: (bottom - top) as u32,
        left: left as i32 - origin.X as i32,
        top: origin.Y as i32 - top as i32,
        format: BitmapFormat::Rgba,
        data,
    })
}

pub(crate) struct DirectWriteFallback {
    fonts: Option<(IDWriteFontFallback, IDWriteFontCollection)>,
    text: Vec<u16>,
}

// Free-threaded DirectWrite objects.
unsafe impl Send for DirectWriteFallback {}

const EMOJI_FAMILY: &str = "Segoe UI Emoji";

impl SystemFallback for DirectWriteFallback {
    fn new() -> Self {
        let fonts = (|| -> windows::core::Result<_> {
            let factory: IDWriteFactory2 = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }?;
            let fallback = unsafe { factory.GetSystemFontFallback() }?;
            let mut collection = None;
            unsafe { factory.GetSystemFontCollection(&mut collection, false) }?;
            Ok((fallback, collection.ok_or_else(windows::core::Error::empty)?))
        })();
        Self { fonts: fonts.inspect_err(|e| log::warn!("DirectWrite fallback unavailable: {e}")).ok(), text: Vec::new() }
    }

    fn find(&mut self, text: &str, style: FontStyle, presentation: Presentation, family: &str) -> Option<FontLocation> {
        let (fallback, collection) = self.fonts.as_ref()?;
        let weight = DWRITE_FONT_WEIGHT(if style.bold() { 700 } else { 400 });
        let slant = if style.italic() { DWRITE_FONT_STYLE_ITALIC } else { DWRITE_FONT_STYLE_NORMAL };
        self.text.clear();
        self.text.extend(text.encode_utf16());
        let locale: [u16; 1] = [0];
        let source: IDWriteTextAnalysisSource = TextSource { text: &self.text, locale: &locale }.into();
        let families: &[&str] = if presentation == Presentation::Emoji { &[EMOJI_FAMILY, family] } else { &[family] };
        for base in families {
            let base = HSTRING::from(*base);
            let mut mapped_len = 0;
            let mut mapped: Option<IDWriteFont> = None;
            let mut scale = 1.0;
            let ok = unsafe {
                fallback.MapCharacters(
                    &source,
                    0,
                    self.text.len() as u32,
                    collection,
                    &base,
                    weight,
                    slant,
                    DWRITE_FONT_STRETCH_NORMAL,
                    &mut mapped_len,
                    &mut mapped,
                    &mut scale,
                )
            }
            .is_ok();
            if ok && let Some(font) = mapped {
                return location_of(&font);
            }
        }
        None
    }
}

fn location_of(font: &IDWriteFont) -> Option<FontLocation> {
    unsafe {
        let face = font.CreateFontFace().ok()?;
        let mut count = 1;
        let mut file: Option<IDWriteFontFile> = None;
        face.GetFiles(&mut count, Some(&mut file)).ok()?;
        let file = file?;
        let mut key: *mut c_void = std::ptr::null_mut();
        let mut key_size = 0;
        file.GetReferenceKey(&mut key, &mut key_size).ok()?;
        let loader: IDWriteLocalFontFileLoader = file.GetLoader().ok()?.cast().ok()?;
        let len = loader.GetFilePathLengthFromKey(key, key_size).ok()?;
        let mut path = vec![0u16; len as usize + 1];
        loader.GetFilePathFromKey(key, key_size, &mut path).ok()?;
        path.truncate(len as usize);
        Some(FontLocation { path: PathBuf::from(OsString::from_wide(&path)), index: face.GetIndex() })
    }
}

/// The text handed to `MapCharacters`: one grapheme cluster, left to right, no locale.
#[implement(IDWriteTextAnalysisSource)]
struct TextSource<'a> {
    text: &'a [u16],
    /// NUL-terminated locale name.
    locale: &'a [u16],
}

impl IDWriteTextAnalysisSource_Impl for TextSource_Impl<'_> {
    fn GetTextAtPosition(&self, position: u32, text: *mut *mut u16, length: *mut u32) -> windows::core::Result<()> {
        let rest = self.text.get(position as usize..).unwrap_or_default();
        unsafe {
            *text = rest.as_ptr() as *mut u16;
            *length = rest.len() as u32;
        }
        Ok(())
    }

    fn GetTextBeforePosition(&self, position: u32, text: *mut *mut u16, length: *mut u32) -> windows::core::Result<()> {
        let before = self.text.get(..position as usize).unwrap_or_default();
        unsafe {
            *text = before.as_ptr() as *mut u16;
            *length = before.len() as u32;
        }
        Ok(())
    }

    fn GetParagraphReadingDirection(&self) -> DWRITE_READING_DIRECTION {
        DWRITE_READING_DIRECTION_LEFT_TO_RIGHT
    }

    fn GetLocaleName(&self, position: u32, length: *mut u32, locale: *mut *mut u16) -> windows::core::Result<()> {
        unsafe {
            *length = (self.text.len() as u32).saturating_sub(position);
            *locale = self.locale.as_ptr() as *mut u16;
        }
        Ok(())
    }

    fn GetNumberSubstitution(
        &self,
        position: u32,
        length: *mut u32,
        substitution: OutRef<'_, IDWriteNumberSubstitution>,
    ) -> windows::core::Result<()> {
        substitution.write(None)?;
        unsafe { *length = (self.text.len() as u32).saturating_sub(position) };
        Ok(())
    }
}

/// The system's text rendering parameters (display gamma and grayscale enhanced contrast, as
/// set with the ClearType tuner), as Windows Terminal reads them.
fn system_contrast(factory: &IDWriteFactory2) -> TextContrast {
    let Ok(params) = (unsafe { factory.CreateRenderingParams() }) else {
        return TextContrast::default();
    };
    let gamma = unsafe { params.GetGamma() };
    let enhanced_contrast = params.cast::<IDWriteRenderingParams1>().map_or(1.0, |p| unsafe { p.GetGrayscaleEnhancedContrast() });
    TextContrast { gamma_ratios: gamma_ratios(gamma), enhanced_contrast }
}

/// DirectWrite's alpha correction constants for a display gamma, from Windows Terminal's
/// `DWrite_GetGammaRatios` (dwrite_helpers.cpp, MIT, Copyright (c) Microsoft Corporation).
fn gamma_ratios(gamma: f32) -> [f32; 4] {
    const RATIOS: [[f32; 4]; 13] = [
        [0.0000, 0.0000, 0.0000, 0.0000],
        [0.0166, -0.0807, 0.2227, -0.0751],
        [0.0350, -0.1760, 0.4325, -0.1370],
        [0.0543, -0.2821, 0.6302, -0.1876],
        [0.0739, -0.3963, 0.8167, -0.2287],
        [0.0933, -0.5161, 0.9926, -0.2616],
        [0.1121, -0.6395, 1.1588, -0.2877],
        [0.1300, -0.7649, 1.3159, -0.3080],
        [0.1469, -0.8911, 1.4644, -0.3234],
        [0.1627, -1.0170, 1.6051, -0.3347],
        [0.1773, -1.1420, 1.7385, -0.3426],
        [0.1908, -1.2652, 1.8650, -0.3476],
        [0.2031, -1.3864, 1.9851, -0.3501],
    ];
    // Gamma 1.0 to 2.2 in steps of 0.1.
    let row = RATIOS[((gamma * 10.0).round() as i32).clamp(10, 22) as usize - 10];
    let (norm13, norm24) = (65536.0 / (255.0 * 255.0), 256.0 / 255.0);
    [norm13 * row[0], norm24 * row[1], norm13 * row[2], norm24 * row[3]]
}

#[cfg(test)]
mod tests {
    #[test]
    fn gamma_ratios_match_windows_terminal() {
        // Its documented defaults for gamma 1.8.
        let expected = [0.148_054_42_f32, -0.894_594_6, 1.475_908, -0.324_668_26];
        let ratios = super::gamma_ratios(1.8);
        assert!(ratios.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-5), "{ratios:?}");
        assert_eq!(super::gamma_ratios(1.0), [0.0; 4]);
    }
}
