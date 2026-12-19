//! Per-codepoint fallback through `IDWriteFontFallback::MapCharacters`, and PostScript
//! name lookups through the system font set.

use std::ffi::{OsString, c_void};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_PROPERTY, DWRITE_FONT_PROPERTY_ID_POSTSCRIPT_NAME,
    DWRITE_FONT_PROPERTY_ID_WIN32_FAMILY_NAME, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_READING_DIRECTION, DWRITE_READING_DIRECTION_LEFT_TO_RIGHT, DWriteCreateFactory,
    IDWriteFactory2, IDWriteFactory3, IDWriteFont, IDWriteFont2, IDWriteFontCollection,
    IDWriteFontFallback, IDWriteFontFile, IDWriteLocalFontFileLoader, IDWriteNumberSubstitution,
    IDWriteTextAnalysisSource, IDWriteTextAnalysisSource_Impl,
};
use windows::core::{BOOL, HSTRING, Interface, OutRef, PCWSTR, implement, w};

use crate::FontStyle;
use crate::platform::{FallbackBase, FontLocation, Presentation, SystemFallback};

pub(crate) struct DirectWriteFallback {
    fonts: Option<(IDWriteFontFallback, IDWriteFontCollection)>,
    text: Vec<u16>,
}

// Free-threaded DirectWrite objects.
unsafe impl Send for DirectWriteFallback {}

const EMOJI_FAMILY: &str = "Segoe UI Emoji";
/// Monochrome versions of most emoji, for text presentation (VS15, or U+2764 alone), which
/// the system fallback would draw in colour from Segoe UI Emoji.
const SYMBOL_FAMILY: &str = "Segoe UI Symbol";

impl SystemFallback for DirectWriteFallback {
    fn new() -> Self {
        let fonts = (|| -> windows::core::Result<_> {
            let factory: IDWriteFactory2 =
                unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }?;
            let fallback = unsafe { factory.GetSystemFontFallback() }?;
            let mut collection = None;
            unsafe { factory.GetSystemFontCollection(&mut collection, false) }?;
            Ok((
                fallback,
                collection.ok_or_else(windows::core::Error::empty)?,
            ))
        })();
        Self {
            fonts: fonts
                .inspect_err(|e| log::warn!("DirectWrite fallback unavailable: {e}"))
                .ok(),
            text: Vec::new(),
        }
    }

    fn find(
        &mut self,
        text: &str,
        style: FontStyle,
        presentation: Presentation,
        base: &FallbackBase<'_>,
    ) -> Option<FontLocation> {
        let (fallback, collection) = self.fonts.as_ref()?;
        let family = base.family;
        let weight = DWRITE_FONT_WEIGHT(if style.bold() { 700 } else { 400 });
        let slant = if style.italic() {
            DWRITE_FONT_STYLE_ITALIC
        } else {
            DWRITE_FONT_STYLE_NORMAL
        };
        self.text.clear();
        self.text.extend(text.encode_utf16());
        let locale: [u16; 1] = [0];
        let source: IDWriteTextAnalysisSource = TextSource {
            text: &self.text,
            locale: &locale,
        }
        .into();
        let families: &[&str] = match presentation {
            Presentation::Emoji => &[EMOJI_FAMILY, family],
            Presentation::Text => &[SYMBOL_FAMILY, family],
            Presentation::Default => &[family],
        };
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
                // Text presentation takes a colour font only as the caller's last resort.
                if presentation == Presentation::Text && is_color(&font) {
                    continue;
                }
                return location_of(&font);
            }
        }
        None
    }
}

/// The files of installed family `name`, from the system font collection DirectWrite keeps
/// (its font cache: no font file is read).
pub(crate) fn family_files(name: &str) -> Vec<PathBuf> {
    let files = || -> windows::core::Result<Vec<PathBuf>> {
        let factory: IDWriteFactory2 = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }?;
        let mut collection = None;
        unsafe { factory.GetSystemFontCollection(&mut collection, false) }?;
        let collection = collection.ok_or_else(windows::core::Error::empty)?;
        let (mut index, mut exists) = (0, BOOL(0));
        unsafe { collection.FindFamilyName(&HSTRING::from(name), &mut index, &mut exists) }?;
        if !exists.as_bool() {
            return Ok(Vec::new());
        }
        let family = unsafe { collection.GetFontFamily(index) }?;
        let count = unsafe { family.GetFontCount() };
        let mut files: Vec<PathBuf> = (0..count)
            .filter_map(|i| unsafe { family.GetFont(i) }.ok())
            .filter_map(|font| location_of(&font))
            .map(|l| l.path)
            .collect();
        files.sort();
        files.dedup();
        Ok(files)
    };
    files().unwrap_or_default()
}

/// The family of the installed font whose PostScript name is `name`.
pub(crate) fn family_for_postscript_name(name: &str) -> Option<String> {
    let name = HSTRING::from(name);
    unsafe {
        let factory: IDWriteFactory3 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
        let property = DWRITE_FONT_PROPERTY {
            propertyId: DWRITE_FONT_PROPERTY_ID_POSTSCRIPT_NAME,
            propertyValue: PCWSTR(name.as_ptr()),
            localeName: w!(""),
        };
        let fonts = factory
            .GetSystemFontSet()
            .ok()?
            .GetMatchingFonts2(&[property])
            .ok()?;
        if fonts.GetFontCount() == 0 {
            return None;
        }
        let (mut exists, mut names) = (BOOL(0), None);
        fonts
            .GetPropertyValues3(
                0,
                DWRITE_FONT_PROPERTY_ID_WIN32_FAMILY_NAME,
                &mut exists,
                &mut names,
            )
            .ok()?;
        let names = names.filter(|_| exists.as_bool())?;
        let mut family = vec![0u16; names.GetStringLength(0).ok()? as usize + 1];
        names.GetString(0, &mut family).ok()?;
        family.pop();
        Some(String::from_utf16_lossy(&family))
    }
}

fn is_color(font: &IDWriteFont) -> bool {
    // SAFETY: a plain query on a live font.
    font.cast::<IDWriteFont2>()
        .is_ok_and(|font| unsafe { font.IsColorFont() }.as_bool())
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
        Some(FontLocation {
            path: PathBuf::from(OsString::from_wide(&path)),
            index: face.GetIndex(),
        })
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
    fn GetTextAtPosition(
        &self,
        position: u32,
        text: *mut *mut u16,
        length: *mut u32,
    ) -> windows::core::Result<()> {
        let rest = self.text.get(position as usize..).unwrap_or_default();
        unsafe {
            *text = rest.as_ptr() as *mut u16;
            *length = rest.len() as u32;
        }
        Ok(())
    }

    fn GetTextBeforePosition(
        &self,
        position: u32,
        text: *mut *mut u16,
        length: *mut u32,
    ) -> windows::core::Result<()> {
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

    fn GetLocaleName(
        &self,
        position: u32,
        length: *mut u32,
        locale: *mut *mut u16,
    ) -> windows::core::Result<()> {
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
