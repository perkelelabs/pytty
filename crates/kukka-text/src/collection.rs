//! Face selection: the primary faces come from fontique, everything they do not cover from
//! the regular family (for styles with a family of their own) and the other configured
//! families, the built-in Symbols Nerd Font (icons), then the platform's own per-codepoint
//! fallback.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use fontique::{
    Attributes, Blob, Collection, CollectionOptions, FamilyId, FontWeight, FontWidth, GenericFamily, QueryFamily,
    QueryStatus, SourceCache, SourceKind,
};
use kukka_frame::CompactString;
use rustc_hash::FxHashMap;
use skrifa::attribute::Style;
use skrifa::raw::TableProvider;
use skrifa::{FontRef, MetadataProvider, Tag};
use unicode_properties::{EmojiStatus, UnicodeEmoji};

use crate::config::{DEFAULT_FAMILIES, FontConfig};
use crate::face::{Face, FaceId, WGHT, has_color_tables};
use crate::platform::{FallbackBase, FontLocation, PlatformFallback, Presentation, SystemFallback};
use crate::raster::{FaceSource, Rasterizer};
use crate::{Error, FontStyle};

/// Resolved clusters kept before the cache is flushed.
const RESOLVED_LIMIT: usize = 16384;

/// Symbols Nerd Font, built in so Nerd Font icons work without installing a font (as in
/// Ghostty). Licenses: fonts/SymbolsNerdFont-LICENSE.txt and docs/licenses.md.
static SYMBOLS: &[u8] = include_bytes!("../fonts/SymbolsNerdFont-Regular.ttf");

/// The built-in symbols font's character map, read on first use.
static SYMBOLS_FONT: LazyLock<Option<FontRef<'static>>> = LazyLock::new(|| FontRef::new(SYMBOLS).ok());

pub(crate) struct FaceSet<R: Rasterizer> {
    pub faces: Vec<Face<R::Face>>,
    /// Primary face per [`FontStyle`].
    pub primary: [FaceId; 4],
    /// Family name of the regular primary face, the base for platform fallback.
    family: String,
    /// Regular and bold weight.
    weights: [f32; 2],
    /// Configured variable font axes, for the faces of the configured families.
    variations: Vec<(Tag, f32)>,
    size: f32,
    /// Families consulted in order per style for what its primary face lacks, before the
    /// platform fallback: the regular family when the style has a family of its own, then
    /// the configured families (such as a symbols font for Nerd Font icons).
    extra_families: [Vec<String>; 4],
    /// Faces of `extra_families` per style, loaded on first use.
    extra: [Option<Vec<FaceId>>; 4],
    /// The built-in symbols face, loaded on first use (inner `None`: failed to load).
    symbols: Option<Option<FaceId>>,
    /// Fallback faces per style, in the order they were discovered.
    fallbacks: [Vec<FaceId>; 4],
    loaded: FxHashMap<LoadKey, FaceId>,
    files: FxHashMap<PathBuf, Option<Blob<u8>>>,
    resolved: FxHashMap<(CompactString, FontStyle), FaceId>,
    /// ASCII coverage of each primary face, one bit per character.
    ascii: [u128; 4],
    system: PlatformFallback,
    collection: Collection,
    source_cache: SourceCache,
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
        let (mut collection, source_cache) = shared_collection(&config.font_files);
        let families: Vec<&str> = if config.families.is_empty() {
            DEFAULT_FAMILIES.to_vec()
        } else {
            config.families.iter().map(String::as_str).collect()
        };
        let families: Vec<&str> = families.into_iter().map(|name| installed_name(&mut collection, name)).collect();
        let style_families = [&config.bold_family, &config.italic_family, &config.bold_italic_family];
        for family in config.families.iter().chain(style_families.into_iter().flatten()) {
            let name = installed_name(&mut collection, family);
            if collection.family_id(name).is_none() {
                log::warn!("font family {family:?} not found");
            }
        }
        // Last resort when neither the configured nor a generic monospace family exists (bare
        // containers, Wine): any installed family.
        let any_family = collection.family_names().next().map(str::to_owned);

        let mut set = Self {
            faces: Vec::new(),
            primary: [FaceId(0); 4],
            family: String::new(),
            weights: [config.weight, config.bold_weight],
            variations: config.axis_values(),
            size,
            extra_families: Default::default(),
            extra: Default::default(),
            symbols: None,
            fallbacks: Default::default(),
            loaded: FxHashMap::default(),
            files: FxHashMap::default(),
            resolved: FxHashMap::default(),
            ascii: [0; 4],
            system: PlatformFallback::new(),
            collection,
            source_cache,
        };
        let mut primary_families = Vec::with_capacity(FontStyle::ALL.len());
        for style in FontStyle::ALL {
            let style_family = config.style_family(style).map(|name| installed_name(&mut set.collection, name));
            let query: Vec<QueryFamily<'_>> = style_family
                .into_iter()
                .chain(families.iter().copied())
                .map(QueryFamily::Named)
                .chain([QueryFamily::Generic(GenericFamily::Monospace)])
                .chain(any_family.as_deref().map(QueryFamily::Named))
                .collect();
            let (id, family) = set.load_family(&query, style, rasterizer)?;
            set.primary[style as usize] = id;
            primary_families.push(family);
            let face = &set.faces[id.index()];
            set.ascii[style as usize] = (0u8..128).filter(|&c| face.covers(c as char)).fold(0, |m, c| m | 1 << c);
            if style == FontStyle::Regular {
                set.family = set.collection.family(family).map(|f| f.name().to_owned()).unwrap_or_default();
                let axes: Vec<Tag> = FontRef::from_index(face.data.as_ref(), face.index)
                    .map(|font| font.axes().iter().map(|axis| axis.tag()).collect())
                    .unwrap_or_default();
                for (tag, _) in set.variations.iter().filter(|(tag, _)| !axes.contains(tag)) {
                    log::warn!("font variation {tag}: {} has no such axis", set.family);
                }
            }
        }
        let regular = set.family.clone();
        let mut known: Vec<(String, FamilyId)> = Vec::new();
        for name in std::iter::once(&regular).chain(&config.families) {
            let name = installed_name(&mut set.collection, name);
            if let Some(id) = set.collection.family_id(name)
                && known.iter().all(|&(_, other)| other != id)
            {
                known.push((name.to_owned(), id));
            }
        }
        for (extra, own) in set.extra_families.iter_mut().zip(primary_families) {
            *extra = known.iter().filter(|&&(_, id)| id != own).map(|(name, _)| name.clone()).collect();
        }
        log::debug!("primary font family: {}, then {:?}", set.family, set.extra_families);
        Ok(set)
    }

    /// Loads fontique's best match among `families` for `style`, synthesizing what the font
    /// lacks. Returns the face and its family.
    fn load_family(
        &mut self,
        families: &[QueryFamily<'_>],
        style: FontStyle,
        rasterizer: &mut R,
    ) -> Result<(FaceId, FamilyId), Error> {
        let slant = if style.italic() { fontique::FontStyle::Italic } else { fontique::FontStyle::Normal };
        let weight = FontWeight::new(self.weights[style.bold() as usize]);
        let mut query = self.collection.query(&mut self.source_cache);
        query.set_families(families.iter().cloned());
        query.set_attributes(Attributes::new(FontWidth::NORMAL, slant, weight));
        let mut found = None;
        query.matches_with(|font| {
            found = Some(font.clone());
            QueryStatus::Stop
        });
        drop(query);
        let font = found.ok_or(Error::NoFont)?;
        let family = self.collection.family(font.family.0).ok_or(Error::NoFont)?;
        // fontique reads slant from OS/2 alone and so misses fonts that state it only in
        // `post.italicAngle` (macOS's SF Mono italic): with both faces looking upright it may
        // pick either for either style. Take a face of the family that really slants as
        // asked, and never synthesize slant on top of a slanted face.
        let (mut blob, mut index, mut position, mut synthesis) = (font.blob.clone(), font.index, font.family.1, font.synthesis);
        if slanted(&blob, index) != style.italic() {
            let better = family.fonts().iter().enumerate().find_map(|(i, info)| {
                let data = info.load(Some(&mut self.source_cache))?;
                let synthesis = info.synthesis(FontWidth::NORMAL, info.style(), weight);
                (slanted(&data, info.index()) == style.italic()).then_some((data, info.index(), i, synthesis))
            });
            if let Some(better) = better {
                (blob, index, position, synthesis) = better;
            }
        }
        let path = match family.fonts().get(position).map(|f| f.source().kind()) {
            Some(SourceKind::Path(path)) => Some(path.clone()),
            _ => None,
        };
        let variations = with_configured(synthesis.variation_settings(), &self.variations);
        let source = FaceSource {
            data: &blob,
            path: path.as_deref(),
            index,
            size: self.size,
            variations: &variations,
            synthetic_bold: synthesis.embolden(),
            synthetic_italic: synthesis.skew().is_some() && !slanted(&blob, index),
        };
        let id = self.push(Face::load(rasterizer, source)?)?;
        Ok((id, font.family.0))
    }

    /// The built-in symbols face, loaded on the first character it draws.
    fn symbols_face(&mut self, rasterizer: &mut R) -> Option<FaceId> {
        if let Some(id) = self.symbols {
            return id;
        }
        let source = FaceSource {
            data: &Blob::new(Arc::new(SYMBOLS)),
            path: None,
            index: 0,
            size: self.size,
            variations: &[],
            synthetic_bold: false,
            synthetic_italic: false,
        };
        let id = Face::load(rasterizer, source)
            .inspect_err(|err| log::warn!("cannot load the built-in symbols font: {err}"))
            .ok()
            .and_then(|face| self.push(face).ok());
        self.symbols = Some(id);
        id
    }

    /// Faces of `extra_families` for `style`, in order.
    fn extra_faces(&mut self, style: FontStyle, rasterizer: &mut R) -> Vec<FaceId> {
        if let Some(ids) = &self.extra[style as usize] {
            return ids.clone();
        }
        let names = self.extra_families[style as usize].clone();
        let ids: Vec<FaceId> = names
            .iter()
            .filter_map(|name| match self.load_family(&[QueryFamily::Named(name)], style, rasterizer) {
                Ok((id, _)) => Some(id),
                Err(err) => {
                    log::warn!("cannot load font family {name:?}: {err}");
                    None
                }
            })
            .collect();
        self.extra[style as usize] = Some(ids.clone());
        ids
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
        let presentation = presentation(cluster);
        let covers = |face: &Face<R::Face>| cluster.chars().filter(|&c| !is_ignorable(c)).all(|c| face.covers(c));
        let fits = |face: &Face<R::Face>| match presentation {
            Presentation::Default => true,
            Presentation::Emoji => face.color,
            Presentation::Text => !face.color,
        };
        let primary = self.primary[style as usize];
        if presentation != Presentation::Emoji && covers(&self.faces[primary.index()]) {
            return primary;
        }
        let configured = self.extra_faces(style, rasterizer);
        if let Some(id) = configured.into_iter().find(|&id| fits(&self.faces[id.index()]) && covers(&self.faces[id.index()])) {
            return id;
        }
        // Monochrome, one style for all: icons are not bold or italic.
        if presentation != Presentation::Emoji
            && let Some(symbols) = SYMBOLS_FONT.as_ref()
            && cluster.chars().filter(|&c| !is_ignorable(c)).all(|c| symbols.charmap().map(c).is_some())
            && let Some(id) = self.symbols_face(rasterizer)
        {
            return id;
        }
        let known = self.fallbacks[style as usize]
            .iter()
            .copied()
            .find(|&id| fits(&self.faces[id.index()]) && covers(&self.faces[id.index()]));
        if let Some(id) = known {
            return id;
        }
        let location = {
            let face = &self.faces[primary.index()];
            let base = FallbackBase { family: &self.family, data: face.data.as_ref(), path: face.path.as_deref(), index: face.index };
            self.system.find(cluster, style, presentation, &base)
        };
        if let Some(location) = location
            && let Some(id) = self.load_fallback(&location, style, rasterizer)
            && covers(&self.faces[id.index()])
        {
            return id;
        }
        // Nothing with the preferred presentation: any glyph beats a missing one.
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

const SLNT: Tag = Tag::new(b"slnt");

/// fontique's synthesis settings (weight, width, slant) under the configured axes. fontique
/// asks for italic as `slnt=14`, which leans left: OpenType slant is counterclockwise, so
/// italic `slnt` axes run from about -15 to 0 (Recursive, Monaspace).
fn with_configured(synthesis: &[(Tag, f32)], configured: &[(Tag, f32)]) -> Vec<(Tag, f32)> {
    synthesis
        .iter()
        .map(|&(tag, value)| (tag, if tag == SLNT { -value.abs() } else { value }))
        .filter(|(tag, _)| configured.iter().all(|(other, _)| other != tag))
        .chain(configured.iter().copied())
        .collect()
}

/// Whether a face is italic or oblique by its own tables.
fn slanted(data: &Blob<u8>, index: u32) -> bool {
    FontRef::from_index(data.as_ref(), index).is_ok_and(|font| {
        font.attributes().style != Style::Normal || font.post().is_ok_and(|post| post.italic_angle().to_f64() != 0.0)
    })
}

/// A family macOS ships only under a hidden name, as its monospaced system font
/// (Terminal.app bundles its own copy of SF Mono).
pub(crate) struct HiddenFamily {
    /// The name people use.
    pub name: &'static str,
    pub hidden: &'static str,
    /// PostScript names of its fonts start with one of these, hidden or installed.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code, reason = "macOS only"))]
    pub postscript: &'static [&'static str],
}

pub(crate) const HIDDEN_FAMILIES: &[HiddenFamily] =
    &[HiddenFamily { name: "SF Mono", hidden: ".SF NS Mono", postscript: &[".SFNSMono-", "SFMono-"] }];

/// `name`, or the hidden name the platform ships it under when it is not installed as such.
fn installed_name<'a>(collection: &mut Collection, name: &'a str) -> &'a str {
    match HIDDEN_FAMILIES.iter().find(|family| family.name == name) {
        Some(family) if cfg!(target_os = "macos") && collection.family_id(name).is_none() => family.hidden,
        _ => name,
    }
}

/// fontique's scan of the system fonts takes 40-110 ms, so every [`FaceSet`] in the process
/// clones one shared collection (clones share the system fonts and registered font files).
fn shared_collection(font_files: &[PathBuf]) -> (Collection, SourceCache) {
    static SHARED: Mutex<Option<(Collection, SourceCache, HashSet<PathBuf>)>> = Mutex::new(None);
    let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
    let (collection, cache, registered) = shared.get_or_insert_with(|| {
        let options = CollectionOptions { shared: true, system_fonts: true };
        (Collection::new(options), SourceCache::new_shared(), HashSet::new())
    });
    let new: Vec<&PathBuf> = font_files.iter().filter(|path| registered.insert((*path).clone())).collect();
    if !new.is_empty() {
        collection.load_fonts_from_paths(new);
    }
    (collection.clone(), cache.clone())
}

/// VS15 asks for text, VS16 and emoji sequences for emoji. Otherwise Unicode's default
/// applies: `Emoji_Presentation` characters are emoji, other emoji characters (such as
/// U+263A) are text.
fn presentation(cluster: &str) -> Presentation {
    let Some(base) = cluster.chars().next() else {
        return Presentation::Default;
    };
    if cluster.contains('\u{FE0E}') {
        return Presentation::Text;
    }
    // Joiners, keycaps, skin tones and tags make an emoji sequence only after an emoji
    // character: ZWJ also shapes Indic and Arabic text.
    let sequence = cluster.contains('\u{FE0F}')
        || (base.is_emoji_char_or_emoji_component()
            && cluster.chars().any(|c| {
                matches!(c, '\u{200D}' | '\u{20E3}' | '\u{1F3FB}'..='\u{1F3FF}' | '\u{E0020}'..='\u{E007F}')
            }));
    match base.emoji_status() {
        _ if sequence => Presentation::Emoji,
        EmojiStatus::EmojiPresentation
        | EmojiStatus::EmojiPresentationAndModifierBase
        | EmojiStatus::EmojiPresentationAndEmojiComponent
        | EmojiStatus::EmojiPresentationAndModifierAndEmojiComponent => Presentation::Emoji,
        EmojiStatus::EmojiModifierBase | EmojiStatus::EmojiOther | EmojiStatus::EmojiOtherAndEmojiComponent => {
            Presentation::Text
        }
        _ => Presentation::Default,
    }
}

/// Characters a face does not need to map itself: joiners, variation selectors and tags.
pub(crate) fn is_ignorable(c: char) -> bool {
    matches!(
        c,
        '\u{200C}' | '\u{200D}' | '\u{FE00}'..='\u{FE0F}' | '\u{E0020}'..='\u{E007F}' | '\u{E0100}'..='\u{E01EF}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_axes_win_and_synthetic_slant_leans_right() {
        let wdth = Tag::new(b"wdth");
        let synthesis = [(WGHT, 700.0), (SLNT, 14.0)];
        assert_eq!(with_configured(&synthesis, &[]), [(WGHT, 700.0), (SLNT, -14.0)]);
        let configured = [(wdth, 87.5), (SLNT, -5.0)];
        assert_eq!(with_configured(&synthesis, &configured), [(WGHT, 700.0), (wdth, 87.5), (SLNT, -5.0)]);
    }
}
