//! Per-platform rasterizer and per-codepoint fallback, selected at compile time.

use std::path::{Path, PathBuf};

use crate::FontStyle;

#[cfg(target_vendor = "apple")]
mod coretext;
#[cfg(target_vendor = "apple")]
pub(crate) use coretext::{
    CoreTextFallback as PlatformFallback, CoreTextRasterizer as PlatformRasterizer, family_files,
    family_for_postscript_name,
};

#[cfg(windows)]
mod directwrite;
#[cfg(windows)]
pub(crate) use directwrite::{
    DirectWriteFallback as PlatformFallback, DirectWriteRasterizer as PlatformRasterizer,
    family_files, family_for_postscript_name,
};

#[cfg(any(target_family = "wasm", target_os = "android"))]
pub(crate) mod web;
#[cfg(any(target_family = "wasm", target_os = "android"))]
pub(crate) use {
    swash::SwashRasterizer as PlatformRasterizer,
    web::{WebFallback as PlatformFallback, family_files, family_for_postscript_name},
};

#[cfg(not(any(
    target_vendor = "apple",
    windows,
    target_family = "wasm",
    target_os = "android"
)))]
mod fontconfig;
#[cfg(not(any(target_vendor = "apple", windows)))]
mod swash;
#[cfg(not(any(
    target_vendor = "apple",
    windows,
    target_family = "wasm",
    target_os = "android"
)))]
pub(crate) use {
    fontconfig::{
        FontconfigFallback as PlatformFallback, family_files, family_for_postscript_name,
    },
    swash::SwashRasterizer as PlatformRasterizer,
};

/// The families fontique's generic monospace family would list first, as the platform names
/// them without a scan of every font: fontconfig's `monospace`, elsewhere fontique's own
/// defaults for the platform.
pub(crate) fn generic_monospace() -> Vec<String> {
    #[cfg(any(target_family = "wasm", target_os = "android"))]
    return Vec::new();
    #[cfg(not(any(
        target_vendor = "apple",
        windows,
        target_family = "wasm",
        target_os = "android"
    )))]
    return fontconfig::generic_monospace().into_iter().collect();
    #[cfg(target_vendor = "apple")]
    return vec!["Courier".into(), "Courier New".into()];
    #[cfg(windows)]
    return vec!["Consolas".into()];
}

/// A font file and the index of the face within it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FontLocation {
    pub path: PathBuf,
    pub index: u32,
}

/// How a grapheme cluster asks to be drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Presentation {
    Default,
    /// Colour emoji: VS16, emoji sequences, or an `Emoji_Presentation` base.
    Emoji,
    /// Monochrome text: VS15.
    Text,
}

/// What the platform fallback continues from, using its fallback list.
pub(crate) struct FallbackBase<'a> {
    /// Family of the regular primary face.
    #[cfg_attr(
        any(target_family = "wasm", target_os = "android"),
        allow(dead_code, reason = "the app gives the fallback fonts")
    )]
    pub family: &'a str,
    /// The style's primary face: its data, file and index in the file.
    #[cfg_attr(
        not(target_vendor = "apple"),
        allow(dead_code, reason = "other platforms go by family name")
    )]
    pub data: &'a [u8],
    #[cfg_attr(
        not(target_vendor = "apple"),
        allow(dead_code, reason = "other platforms go by family name")
    )]
    pub path: Option<&'a Path>,
    #[cfg_attr(
        not(target_vendor = "apple"),
        allow(dead_code, reason = "other platforms go by family name")
    )]
    pub index: u32,
}

/// The platform's own answer to "which installed font draws this text".
pub(crate) trait SystemFallback: Sized {
    fn new() -> Self;

    /// A font for `text` (one grapheme cluster) in `style`, preferring colour fonts for
    /// [`Presentation::Emoji`] and monochrome ones for [`Presentation::Text`].
    fn find(
        &mut self,
        text: &str,
        style: FontStyle,
        presentation: Presentation,
        base: &FallbackBase<'_>,
    ) -> Option<FontLocation>;
}
