//! Face selection: the primary faces come from fontique, everything they do not cover from
//! the platform's own per-codepoint fallback.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fontique::{
    Attributes, Blob, Collection, CollectionOptions, FontWeight, FontWidth, GenericFamily, QueryFamily, QueryStatus,
    SourceCache, SourceKind,
};
use kukka_frame::CompactString;
use rustc_hash::FxHashMap;
use skrifa::attribute::Style;
use skrifa::{FontRef, MetadataProvider};
use unicode_properties::{EmojiStatus, UnicodeEmoji};

use crate::config::{DEFAULT_FAMILIES, FontConfig};
use crate::face::{Face, FaceId, WGHT, has_color_tables};
use crate::platform::{FontLocation, PlatformFallback, SystemFallback};
use crate::raster::{FaceSource, Rasterizer};
use crate::{Error, FontStyle};

/// Resolved clusters kept before the cache is flushed.
const RESOLVED_LIMIT: usize = 16384;

pub(crate) struct FaceSet<R: Rasterizer> {
    pub faces: Vec<Face<R::Face>>,
    /// Primary face per [`FontStyle`].
    pub primary: [FaceId; 4],
    /// Family name of the regular primary face, the base for platform fallback.
    family: String,
    /// Regular and bold weight.
    weights: [f32; 2],
    size: f32,
    /// Fallback faces per style, in the order they were discovered.
    fallbacks: [Vec<FaceId>; 4],
    loaded: FxHashMap<LoadKey, FaceId>,
    files: FxHashMap<PathBuf, Option<Blob<u8>>>,
    resolved: FxHashMap<(CompactString, FontStyle), FaceId>,
    /// ASCII coverage of each primary face, one bit per character.
    ascii: [u128; 4],
    system: PlatformFallback,
}

#[derive(PartialEq, Eq, Hash)]
struct LoadKey {
    path: PathBuf,
    index: u32,
    weight: Option<u32>,
    synthetic_bold: bool,
    synthetic_italic: bool,
}

impl<R: Rasterizer> FaceSet<R> {
    pub fn new(config: &FontConfig, size: f32, rasterizer: &mut R) -> Result<Self, Error> {
        let mut collection = Collection::new(CollectionOptions { shared: false, system_fonts: true });
        let mut source_cache = SourceCache::default();
        if !config.font_files.is_empty() {
            collection.load_fonts_from_paths(&config.font_files);
        }
        let families: Vec<&str> = if config.families.is_empty() {
            DEFAULT_FAMILIES.to_vec()
        } else {
            config.families.iter().map(String::as_str).collect()
        };
        for family in &config.families {
            if collection.family_id(family).is_none() {
                log::warn!("font family {family:?} not found");
            }
        }
        let query_families: Vec<QueryFamily<'_>> = families
            .iter()
            .map(|&name| QueryFamily::Named(name))
            .chain([QueryFamily::Generic(GenericFamily::Monospace)])
            .collect();

        let weights = [config.weight, config.bold_weight];
        let mut set = Self {
            faces: Vec::new(),
            primary: [FaceId(0); 4],
            family: String::new(),
            weights,
            size,
            fallbacks: Default::default(),
            loaded: FxHashMap::default(),
            files: FxHashMap::default(),
            resolved: FxHashMap::default(),
            ascii: [0; 4],
            system: PlatformFallback::new(),
        };
        for style in FontStyle::ALL {
            let slant = if style.italic() { fontique::FontStyle::Italic } else { fontique::FontStyle::Normal };
            let attributes = Attributes::new(FontWidth::NORMAL, slant, FontWeight::new(weights[style.bold() as usize]));
            let mut query = collection.query(&mut source_cache);
            query.set_families(query_families.iter().cloned());
            query.set_attributes(attributes);
            let mut found = None;
            query.matches_with(|font| {
                found = Some(font.clone());
                QueryStatus::Stop
            });
            drop(query);
            let font = found.ok_or(Error::NoFont)?;
            let family = collection.family(font.family.0).ok_or(Error::NoFont)?;
            let path = match family.fonts().get(font.family.1).map(|f| f.source().kind()) {
                Some(SourceKind::Path(path)) => Some(path.clone()),
                _ => None,
            };
            if style == FontStyle::Regular {
                set.family = family.name().to_owned();
            }
            let synthesis = font.synthesis;
            let source = FaceSource {
                data: &font.blob,
                path: path.as_deref(),
                index: font.index,
                size,
                variations: synthesis.variation_settings(),
                synthetic_bold: synthesis.embolden(),
                synthetic_italic: synthesis.skew().is_some(),
            };
            let id = set.push(Face::load(rasterizer, source)?)?;
            set.primary[style as usize] = id;
            let face = &set.faces[id.index()];
            set.ascii[style as usize] = (0u8..128).filter(|&c| face.covers(c as char)).fold(0, |m, c| m | 1 << c);
        }
        log::debug!("primary font family: {}", set.family);
        Ok(set)
    }

    fn push(&mut self, face: Face<R::Face>) -> Result<FaceId, Error> {
        let id = FaceId(u16::try_from(self.faces.len()).map_err(|_| Error::TooManyFaces)?);
        self.faces.push(face);
        Ok(id)
    }

    pub fn is_primary(&self, id: FaceId) -> bool {
        self.primary.contains(&id)
    }

    /// The face that draws the grapheme cluster `cluster` in `style`.
    pub fn resolve(&mut self, cluster: &str, style: FontStyle, rasterizer: &mut R) -> FaceId {
        let primary = self.primary[style as usize];
        let mut chars = cluster.chars();
        match (chars.next(), chars.next()) {
            (None, _) => return primary,
            (Some(c), None) if c.is_ascii() && self.ascii[style as usize] & (1 << c as u32) != 0 => return primary,
            _ => {}
        }
        let key = (CompactString::from(cluster), style);
        if let Some(&id) = self.resolved.get(&key) {
            return id;
        }
        let id = self.resolve_uncached(cluster, style, rasterizer);
        if self.resolved.len() >= RESOLVED_LIMIT {
            self.resolved.clear();
        }
        self.resolved.insert(key, id);
        id
    }

    fn resolve_uncached(&mut self, cluster: &str, style: FontStyle, rasterizer: &mut R) -> FaceId {
        let emoji = wants_emoji(cluster);
        let covers = |face: &Face<R::Face>| cluster.chars().filter(|&c| !is_ignorable(c)).all(|c| face.covers(c));
        let primary = self.primary[style as usize];
        if !emoji && covers(&self.faces[primary.index()]) {
            return primary;
        }
        let known = self.fallbacks[style as usize]
            .iter()
            .copied()
            .find(|&id| (!emoji || self.faces[id.index()].color) && covers(&self.faces[id.index()]));
        if let Some(id) = known {
            return id;
        }
        if let Some(location) = self.system.find(cluster, style, emoji, &self.family)
            && let Some(id) = self.load_fallback(&location, style, rasterizer)
            && covers(&self.faces[id.index()])
        {
            return id;
        }
        // No emoji font: a text glyph beats a missing glyph.
        let any = [primary, self.primary[FontStyle::Regular as usize]]
            .into_iter()
            .chain(self.fallbacks[style as usize].iter().copied())
            .find(|&id| covers(&self.faces[id.index()]));
        any.unwrap_or(primary)
    }

    /// Loads (or reuses) a face found by the platform fallback, synthesizing the style if
    /// the font lacks it.
    fn load_fallback(&mut self, location: &FontLocation, style: FontStyle, rasterizer: &mut R) -> Option<FaceId> {
        let blob = self.file(&location.path)?;
        let font = FontRef::from_index(blob.as_ref(), location.index).ok()?;
        let color = has_color_tables(&font);
        let attributes = font.attributes();
        let weight = self.weights[style.bold() as usize];
        let has_wght = font.axes().iter().any(|axis| axis.tag() == WGHT);
        let key = LoadKey {
            path: location.path.clone(),
            index: location.index,
            weight: has_wght.then_some(weight.to_bits()),
            synthetic_bold: !has_wght && !color && style.bold() && attributes.weight.value() + 150.0 < weight,
            synthetic_italic: !color && style.italic() && attributes.style == Style::Normal,
        };
        let id = match self.loaded.get(&key) {
            Some(&id) => id,
            None => {
                let variations = [(WGHT, weight)];
                let source = FaceSource {
                    data: &blob,
                    path: Some(&location.path),
                    index: location.index,
                    size: self.size,
                    variations: if has_wght { &variations } else { &[] },
                    synthetic_bold: key.synthetic_bold,
                    synthetic_italic: key.synthetic_italic,
                };
                let face = match Face::load(rasterizer, source) {
                    Ok(face) => face,
                    Err(err) => {
                        log::warn!("cannot load fallback font {}: {err}", location.path.display());
                        return None;
                    }
                };
                let id = self.push(face).ok()?;
                log::debug!("fallback font {} #{} -> {id:?}", location.path.display(), location.index);
                self.loaded.insert(key, id);
                id
            }
        };
        let list = &mut self.fallbacks[style as usize];
        if !list.contains(&id) {
            list.push(id);
        }
        Some(id)
    }

    /// Memory-maps a font file once.
    fn file(&mut self, path: &Path) -> Option<Blob<u8>> {
        self.files
            .entry(path.to_owned())
            .or_insert_with(|| {
                let file = std::fs::File::open(path).ok()?;
                // SAFETY: font files are not modified while mapped (same assumption as fontique).
                let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
                Some(Blob::new(Arc::new(map)))
            })
            .clone()
    }
}

/// Emoji presentation: explicit VS16, emoji sequences, or a default-emoji base character.
fn wants_emoji(cluster: &str) -> bool {
    let Some(base) = cluster.chars().next() else {
        return false;
    };
    if cluster.contains('\u{FE0E}') {
        return false;
    }
    if cluster.chars().any(|c| matches!(c, '\u{FE0F}' | '\u{200D}' | '\u{20E3}' | '\u{1F3FB}'..='\u{1F3FF}')) {
        return true;
    }
    matches!(
        base.emoji_status(),
        EmojiStatus::EmojiPresentation
            | EmojiStatus::EmojiPresentationAndModifierBase
            | EmojiStatus::EmojiPresentationAndEmojiComponent
            | EmojiStatus::EmojiPresentationAndModifierAndEmojiComponent
    )
}

/// Characters a face does not need to map itself: joiners, variation selectors and tags.
fn is_ignorable(c: char) -> bool {
    matches!(
        c,
        '\u{200C}' | '\u{200D}' | '\u{FE00}'..='\u{FE0F}' | '\u{E0020}'..='\u{E007F}' | '\u{E0100}'..='\u{E01EF}'
    )
}
