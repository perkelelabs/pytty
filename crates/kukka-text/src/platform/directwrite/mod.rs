//! Windows: DirectWrite rasterization (Direct2D for colour glyphs), and
//! `IDWriteFontFallback::MapCharacters` fallback.

mod contrast;
mod fallback;

use std::ffi::c_void;
use std::mem::ManuallyDrop;

use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_COLOR_BITMAP_GLYPH_SNAP_OPTION_DEFAULT, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT,
    D2D1_RENDER_TARGET_USAGE_NONE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory,
    ID2D1DeviceContext7, ID2D1Factory, ID2D1SvgGlyphStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_AXIS_TAG, DWRITE_FONT_AXIS_VALUE,
    DWRITE_FONT_FACE_TYPE, DWRITE_FONT_FILE_TYPE, DWRITE_FONT_SIMULATIONS,
    DWRITE_FONT_SIMULATIONS_BOLD, DWRITE_FONT_SIMULATIONS_OBLIQUE, DWRITE_GLYPH_OFFSET,
    DWRITE_GLYPH_RUN, DWRITE_GRID_FIT_MODE_DEFAULT, DWRITE_MATRIX, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC, DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE,
    DWRITE_TEXTURE_ALIASED_1x1, DWriteCreateFactory, IDWriteFactory, IDWriteFactory2,
    IDWriteFactory5, IDWriteFactory6, IDWriteFontFace, IDWriteFontFile,
    IDWriteInMemoryFontFileLoader,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapCacheOnLoad,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::core::{BOOL, HSTRING, Interface};
use windows_numerics::Vector2;

use crate::Error;
use crate::raster::{
    BitmapFormat, FaceSource, GlyphBitmap, RasterOptions, Rasterizer, TextContrast, unpremultiply,
};
use contrast::system_contrast;
pub(crate) use fallback::{DirectWriteFallback, family_files, family_for_postscript_name};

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
        let factory: IDWriteFactory2 =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.map_err(platform)?;
        let contrast = system_contrast(&factory);
        Ok(Self {
            factory,
            memory_loader: None,
            color: None,
            contrast,
        })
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
                unsafe {
                    file.Analyze(
                        &mut supported,
                        &mut file_type,
                        Some(&mut face_type),
                        &mut faces,
                    )
                }
                .map_err(platform)?;
                if !supported.as_bool() {
                    return Err(Error::InvalidFont);
                }
                unsafe {
                    self.factory
                        .CreateFontFace(face_type, &[Some(file)], source.index, simulations)
                }
                .map_err(platform)?
            }
        };
        Ok(DirectWriteFace { face })
    }

    fn rasterize(
        &mut self,
        face: &DirectWriteFace,
        glyph: u32,
        size: f32,
        options: RasterOptions,
    ) -> Option<GlyphBitmap> {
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
                self.color = ColorTarget::new()
                    .inspect_err(|e| log::warn!("colour glyphs unavailable: {e}"))
                    .ok();
            }
            self.color
                .as_ref()
                .and_then(|target| target.draw(&run, size))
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
        unsafe { resource.CreateFontFace(simulations, &axes) }
            .ok()?
            .cast()
            .ok()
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
        let stretch = DWRITE_MATRIX {
            m11: options.x_scale,
            m22: 1.0,
            ..Default::default()
        };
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
        unsafe { analysis.CreateAlphaTexture(DWRITE_TEXTURE_ALIASED_1x1, &bounds, &mut data) }
            .ok()?;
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
        let wic =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }?;
        Ok(Self { d2d, wic })
    }

    fn draw(&self, run: &DWRITE_GLYPH_RUN, size: f32) -> Option<GlyphBitmap> {
        // Fonts are shared by the panes' render threads and may have been made on a thread
        // that has ended (the warm-up): keep COM on the thread drawing.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        // Room for any glyph of the em size, pen on a baseline well inside.
        let dim = (size * 2.0).ceil() as u32 + 4;
        let origin = Vector2 {
            X: (size * 0.25).ceil() + 2.0,
            Y: (size * 1.4).ceil() + 2.0,
        };
        let bitmap = unsafe {
            self.wic.CreateBitmap(
                dim,
                dim,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapCacheOnLoad,
            )
        }
        .ok()?;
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
        let black = D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        };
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
    let rows: Vec<usize> = (0..dim)
        .filter(|&y| (0..dim).any(|x| alpha(x, y) != 0))
        .collect();
    let (top, bottom) = (*rows.first()?, *rows.last()? + 1);
    let cols: Vec<usize> = (0..dim)
        .filter(|&x| (top..bottom).any(|y| alpha(x, y) != 0))
        .collect();
    let (left, right) = (*cols.first()?, *cols.last()? + 1);
    let mut data = Vec::with_capacity((right - left) * (bottom - top) * 4);
    for y in top..bottom {
        for px in bgra[(y * dim + left) * 4..(y * dim + right) * 4]
            .as_chunks::<4>()
            .0
        {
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
