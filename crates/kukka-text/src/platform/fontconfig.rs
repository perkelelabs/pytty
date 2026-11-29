//! Linux: per-codepoint fallback through fontconfig's `FcFontSort`.

use std::ffi::{CStr, c_char, c_int};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr;

use fontconfig_sys::constants::{
    FC_CHARSET, FC_COLOR, FC_FAMILY, FC_FILE, FC_INDEX, FC_POSTSCRIPT_NAME, FC_SLANT,
    FC_SLANT_ITALIC, FC_SLANT_ROMAN, FC_WEIGHT, FC_WEIGHT_BOLD, FC_WEIGHT_REGULAR,
};
use fontconfig_sys::{
    FcCharSet, FcCharSetAddChar, FcCharSetCreate, FcCharSetDestroy, FcCharSetHasChar, FcConfig,
    FcConfigSubstitute, FcDefaultSubstitute, FcFontList, FcFontMatch, FcFontSetDestroy, FcFontSort,
    FcInitLoadConfigAndFonts, FcMatchPattern, FcObjectSetAdd, FcObjectSetCreate,
    FcObjectSetDestroy, FcPattern, FcPatternAddBool, FcPatternAddCharSet, FcPatternAddInteger,
    FcPatternAddString, FcPatternCreate, FcPatternDestroy, FcPatternGetBool, FcPatternGetCharSet,
    FcPatternGetInteger, FcPatternGetString, FcResultMatch,
};

use super::{FallbackBase, FontLocation, Presentation, SystemFallback};
use crate::FontStyle;
use crate::collection::is_ignorable;

pub(crate) struct FontconfigFallback {
    config: *mut FcConfig,
}

// The config is only used through `&mut self`; fontconfig itself is thread-safe since 2.10.
unsafe impl Send for FontconfigFallback {}

impl SystemFallback for FontconfigFallback {
    fn new() -> Self {
        Self {
            config: unsafe { FcInitLoadConfigAndFonts() },
        }
    }

    fn find(
        &mut self,
        text: &str,
        style: FontStyle,
        presentation: Presentation,
        base: &FallbackBase<'_>,
    ) -> Option<FontLocation> {
        if self.config.is_null() {
            return None;
        }
        let family = base.family;
        let chars: Vec<char> = text.chars().filter(|&c| !is_ignorable(c)).collect();
        // Many systems also have the monochrome "Noto Emoji", which `monospace` lists before
        // the colour font: ask for the wanted kind explicitly first.
        let preferred = match presentation {
            Presentation::Emoji => self.sort(&chars, style, "emoji", Some(true)),
            // Text-style emoji: the monochrome emoji font's design, else any monochrome font.
            Presentation::Text => self
                .sort(&chars, style, "emoji", Some(false))
                .or_else(|| self.sort(&chars, style, family, Some(false))),
            Presentation::Default => None,
        };
        preferred.or_else(|| self.sort(&chars, style, family, None))
    }
}

impl Drop for FontconfigFallback {
    fn drop(&mut self) {
        // The config from FcInitLoadConfigAndFonts is owned by us; fontconfig keeps its own
        // default config alive independently.
        if !self.config.is_null() {
            unsafe { fontconfig_sys::FcConfigDestroy(self.config) };
        }
    }
}

impl FontconfigFallback {
    /// The best font in `FcFontSort` order that has every character and, if `color` is
    /// given, is (or is not) a colour font.
    fn sort(
        &self,
        chars: &[char],
        style: FontStyle,
        family: &str,
        color: Option<bool>,
    ) -> Option<FontLocation> {
        let family = std::ffi::CString::new(family).ok()?;
        unsafe {
            let pattern = Pattern(FcPatternCreate());
            let charset = CharSet(FcCharSetCreate());
            if pattern.0.is_null() || charset.0.is_null() {
                return None;
            }
            for &c in chars {
                FcCharSetAddChar(charset.0, c as u32);
            }
            FcPatternAddString(pattern.0, FC_FAMILY.as_ptr(), family.as_ptr().cast());
            FcPatternAddCharSet(pattern.0, FC_CHARSET.as_ptr(), charset.0);
            let weight = if style.bold() {
                FC_WEIGHT_BOLD
            } else {
                FC_WEIGHT_REGULAR
            };
            FcPatternAddInteger(pattern.0, FC_WEIGHT.as_ptr(), weight);
            let slant = if style.italic() {
                FC_SLANT_ITALIC
            } else {
                FC_SLANT_ROMAN
            };
            FcPatternAddInteger(pattern.0, FC_SLANT.as_ptr(), slant);
            if let Some(color) = color {
                FcPatternAddBool(pattern.0, FC_COLOR.as_ptr(), color as i32);
            }
            FcConfigSubstitute(self.config, pattern.0, FcMatchPattern);
            FcDefaultSubstitute(pattern.0);
            let mut result = FcResultMatch;
            let set = FcFontSort(self.config, pattern.0, 1, ptr::null_mut(), &mut result);
            if set.is_null() {
                return None;
            }
            let found = fonts_of(set).iter().find_map(|&font| {
                if color.is_some_and(|color| color != get_bool(font, FC_COLOR.as_ptr())) {
                    return None;
                }
                let mut font_chars: *mut FcCharSet = ptr::null_mut();
                if FcPatternGetCharSet(font, FC_CHARSET.as_ptr(), 0, &mut font_chars)
                    != FcResultMatch
                    || !chars
                        .iter()
                        .all(|&c| FcCharSetHasChar(font_chars, c as u32) != 0)
                {
                    return None;
                }
                let path = file_of(font)?;
                let mut index: c_int = 0;
                FcPatternGetInteger(font, FC_INDEX.as_ptr(), 0, &mut index);
                // The high bits select a named instance of a variable font; the face is the rest.
                Some(FontLocation {
                    path,
                    index: (index as u32) & 0xFFFF,
                })
            });
            FcFontSetDestroy(set);
            found
        }
    }
}

/// The files of installed family `name`, from fontconfig's font list (its caches: no font file
/// is read).
pub(crate) fn family_files(name: &str) -> Vec<PathBuf> {
    let Ok(name) = std::ffi::CString::new(name) else {
        return Vec::new();
    };
    unsafe {
        let pattern = Pattern(FcPatternCreate());
        let objects = FcObjectSetCreate();
        if pattern.0.is_null() || objects.is_null() {
            return Vec::new();
        }
        FcPatternAddString(pattern.0, FC_FAMILY.as_ptr(), name.as_ptr().cast());
        FcObjectSetAdd(objects, FC_FILE.as_ptr());
        // The default configuration, loaded on first use.
        let set = FcFontList(ptr::null_mut(), pattern.0, objects);
        FcObjectSetDestroy(objects);
        if set.is_null() {
            return Vec::new();
        }
        let mut files: Vec<PathBuf> = fonts_of(set)
            .iter()
            .filter_map(|&font| file_of(font))
            .collect();
        FcFontSetDestroy(set);
        files.sort();
        files.dedup();
        files
    }
}

/// The family fontconfig's `monospace` resolves to: the first family of what fontique's
/// generic monospace family would list, found without listing every font.
pub(crate) fn generic_monospace() -> Option<String> {
    unsafe {
        let pattern = Pattern(FcPatternCreate());
        if pattern.0.is_null() {
            return None;
        }
        FcPatternAddString(pattern.0, FC_FAMILY.as_ptr(), c"monospace".as_ptr().cast());
        FcConfigSubstitute(ptr::null_mut(), pattern.0, FcMatchPattern);
        FcDefaultSubstitute(pattern.0);
        let mut result = FcResultMatch;
        let font = Pattern(FcFontMatch(ptr::null_mut(), pattern.0, &mut result));
        if font.0.is_null() {
            return None;
        }
        let mut family: *mut u8 = ptr::null_mut();
        (FcPatternGetString(font.0, FC_FAMILY.as_ptr(), 0, &mut family) == FcResultMatch
            && !family.is_null())
        .then(|| CStr::from_ptr(family.cast()).to_string_lossy().into_owned())
    }
}

/// The file a font pattern names.
///
/// # Safety
/// `font` is a live pattern.
unsafe fn file_of(font: *mut FcPattern) -> Option<PathBuf> {
    let mut file: *mut u8 = ptr::null_mut();
    if unsafe { FcPatternGetString(font, FC_FILE.as_ptr(), 0, &mut file) } != FcResultMatch
        || file.is_null()
    {
        return None;
    }
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(
        unsafe { CStr::from_ptr(file.cast()) }.to_bytes(),
    )))
}

/// The family of the installed font whose PostScript name is `name`.
pub(crate) fn family_for_postscript_name(name: &str) -> Option<String> {
    let name = std::ffi::CString::new(name).ok()?;
    unsafe {
        let pattern = Pattern(FcPatternCreate());
        let objects = FcObjectSetCreate();
        if pattern.0.is_null() || objects.is_null() {
            return None;
        }
        FcPatternAddString(pattern.0, FC_POSTSCRIPT_NAME.as_ptr(), name.as_ptr().cast());
        FcObjectSetAdd(objects, FC_FAMILY.as_ptr());
        // The default configuration, loaded on first use.
        let set = FcFontList(ptr::null_mut(), pattern.0, objects);
        FcObjectSetDestroy(objects);
        if set.is_null() {
            return None;
        }
        let family = fonts_of(set).first().and_then(|&font| {
            let mut family: *mut u8 = ptr::null_mut();
            (FcPatternGetString(font, FC_FAMILY.as_ptr(), 0, &mut family) == FcResultMatch
                && !family.is_null())
            .then(|| CStr::from_ptr(family.cast()).to_string_lossy().into_owned())
        });
        FcFontSetDestroy(set);
        family
    }
}

/// The fonts of a font set; empty sets may have no array at all.
///
/// # Safety
/// `set` is a live font set, and outlives the slice.
unsafe fn fonts_of<'a>(set: *const fontconfig_sys::FcFontSet) -> &'a [*mut FcPattern] {
    let set = unsafe { &*set };
    match usize::try_from(set.nfont) {
        Ok(len) if len > 0 && !set.fonts.is_null() => unsafe {
            std::slice::from_raw_parts(set.fonts, len)
        },
        _ => &[],
    }
}

unsafe fn get_bool(pattern: *mut FcPattern, object: *const c_char) -> bool {
    let mut value = 0;
    unsafe { FcPatternGetBool(pattern, object, 0, &mut value) == FcResultMatch && value != 0 }
}

struct Pattern(*mut FcPattern);

impl Drop for Pattern {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { FcPatternDestroy(self.0) };
        }
    }
}

struct CharSet(*mut FcCharSet);

impl Drop for CharSet {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { FcCharSetDestroy(self.0) };
        }
    }
}
