//! Per-platform rasterizer and per-codepoint fallback, selected at compile time.

use std::path::PathBuf;

use crate::FontStyle;

#[cfg(target_os = "macos")]
mod coretext;
#[cfg(target_os = "macos")]
pub(crate) use coretext::{CoreTextFallback as PlatformFallback, CoreTextRasterizer as PlatformRasterizer};

#[cfg(windows)]
mod directwrite;
#[cfg(windows)]
pub(crate) use directwrite::{
    DirectWriteFallback as PlatformFallback, DirectWriteRasterizer as PlatformRasterizer,
};

#[cfg(not(any(target_os = "macos", windows)))]
mod fontconfig;
#[cfg(not(any(target_os = "macos", windows)))]
mod swash;
#[cfg(not(any(target_os = "macos", windows)))]
pub(crate) use {fontconfig::FontconfigFallback as PlatformFallback, swash::SwashRasterizer as PlatformRasterizer};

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

/// The platform's own answer to "which installed font draws this text".
pub(crate) trait SystemFallback: Sized {
    fn new() -> Self;

    /// A font for `text` (one grapheme cluster) in `style`, preferring colour fonts for
    /// [`Presentation::Emoji`] and monochrome ones for [`Presentation::Text`]. `family` is
    /// the primary family, whose fallback list the platform uses.
    fn find(&mut self, text: &str, style: FontStyle, presentation: Presentation, family: &str) -> Option<FontLocation>;
}
