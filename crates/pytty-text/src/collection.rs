//! Face selection: the primary faces come from fontique, everything they do not cover from
//! the regular family (for styles with a family of their own) and the other configured
//! families, the built-in Symbols Nerd Font (icons), then the platform's own per-codepoint
//! fallback.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};

use fontique::{
    Attributes, Blob, Collection, CollectionOptions, FamilyId, FontWeight, FontWidth,
    GenericFamily, QueryFamily, QueryStatus, SourceCache, SourceKind,
};
use pytty_frame::CompactString;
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
#[cfg(not(target_family = "wasm"))]
fn symbols() -> Option<&'static [u8]> {
    Some(include_bytes!("../fonts/SymbolsNerdFont-Regular.ttf"))
}

/// A web page adds it when a text needs it: it is a third of what the page would load.
#[cfg(target_family = "wasm")]
static SYMBOLS: OnceLock<Vec<u8>> = OnceLock::new();
#[cfg(target_family = "wasm")]
fn symbols() -> Option<&'static [u8]> {
    SYMBOLS.get().map(Vec::as_slice)
}

/// The built-in symbols font's character map, read on first use.
fn symbols_font() -> Option<&'static FontRef<'static>> {
    static FONT: OnceLock<FontRef<'static>> = OnceLock::new();
    if FONT.get().is_none() {
        let _ = FONT.set(FontRef::new(symbols()?).ok()?);
    }
    FONT.get()
}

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
    /// The configured families, consulted in order (after the regular family, for a style
    /// with a family of its own) for what a style's primary face lacks, before the platform
    /// fallback: for example a symbols font for Nerd Font icons.
    configured: Vec<String>,
    /// Family of each style's primary face.
    primary_families: [Option<FamilyId>; 4],
    /// Faces of the families consulted per style, loaded on first use.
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
    /// The platform's per-codepoint fallback, set up on first use.
    system: Option<PlatformFallback>,
    collection: Collection,
    source_cache: SourceCache,
    /// `collection` includes every system font.
    scanned: bool,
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
        let mut fonts = discovery();
        fonts.register(&config.font_files);
        let configured: Vec<&str> = if config.families.is_empty() {
            DEFAULT_FAMILIES.to_vec()
        } else {
            config.families.iter().map(String::as_str).collect()
        };
        let families: Vec<String> = configured
            .into_iter()
            .map(|name| fonts.installed_name(name))
            .collect();
        let style_families = [
            &config.bold_family,
            &config.italic_family,
            &config.bold_italic_family,
        ];
        for family in style_families.into_iter().flatten() {
            let name = fonts.installed_name(family);
            if fonts.find(&name).is_none() {
                fonts.warn_missing(family);
            }
        }
        // The primary faces come from the first installed family. Without one, the generic
        // monospace family, as the platform names it; failing that, every system font is
        // scanned for fontique's generic family and, last resort (bare containers, Wine), any
        // installed family.
        let mut found = false;
        for (i, name) in families.iter().enumerate() {
            found = fonts.find(name).is_some();
            if found {
                break;
            }
            if let Some(configured) = config.families.get(i) {
                fonts.warn_missing(configured);
            }
        }
        let mut generic = None;
        if !found {
            generic = crate::platform::generic_monospace()
                .into_iter()
                .find(|name| fonts.find(name).is_some());
            if generic.is_none() {
                fonts.scan_system();
            }
        }
        let scanned = fonts.scanned;
        let any_family = if scanned {
            fonts.collection.family_names().next().map(str::to_owned)
        } else {
            None
        };
        let (collection, source_cache) = (fonts.collection.clone(), fonts.cache.clone());
        drop(fonts);

        let mut set = Self {
            faces: Vec::new(),
            primary: [FaceId(0); 4],
            family: String::new(),
            weights: [config.weight, config.bold_weight],
            variations: config.axis_values(),
            size,
            configured: config.families.clone(),
            primary_families: [None; 4],
            extra: Default::default(),
            symbols: None,
            fallbacks: Default::default(),
            loaded: FxHashMap::default(),
            files: FxHashMap::default(),
            resolved: FxHashMap::default(),
            ascii: [0; 4],
            system: None,
            collection,
            source_cache,
            scanned,
        };
        for style in FontStyle::ALL {
            let style_family = config
                .style_family(style)
                .map(|name| discovery().installed_name(name));
            let generic = match &generic {
                Some(name) => QueryFamily::Named(name),
                None => QueryFamily::Generic(GenericFamily::Monospace),
            };
            let query: Vec<QueryFamily<'_>> = style_family
                .iter()
                .chain(&families)
                .map(|name| QueryFamily::Named(name))
                .chain([generic])
                .chain(any_family.as_deref().map(QueryFamily::Named))
                .collect();
            let (id, family) = set.load_family(&query, style, rasterizer)?;
            set.primary[style as usize] = id;
            set.primary_families[style as usize] = Some(family);
            let face = &set.faces[id.index()];
            set.ascii[style as usize] = (0u8..128)
                .filter(|&c| face.covers(c as char))
                .fold(0, |m, c| m | 1 << c);
            if style == FontStyle::Regular {
                set.family = set
                    .collection
                    .family(family)
                    .map(|f| f.name().to_owned())
                    .unwrap_or_default();
                let axes: Vec<Tag> = face
                    .font_ref()
                    .axes()
                    .iter()
                    .map(|axis| axis.tag())
                    .collect();
                for (tag, _) in set.variations.iter().filter(|(tag, _)| !axes.contains(tag)) {
                    log::warn!("font variation {tag}: {} has no such axis", set.family);
                }
            }
        }
        log::debug!(
            "primary font family: {}, then {:?}",
            set.family,
            set.configured
        );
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
        let slant = if style.italic() {
            fontique::FontStyle::Italic
        } else {
            fontique::FontStyle::Normal
        };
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
        let (mut blob, mut index, mut position, mut synthesis) =
            (font.blob.clone(), font.index, font.family.1, font.synthesis);
        if slanted(&blob, index) != style.italic() {
            let better = family.fonts().iter().enumerate().find_map(|(i, info)| {
                let data = info.load(Some(&mut self.source_cache))?;
                let synthesis = info.synthesis(FontWidth::NORMAL, info.style(), weight);
                (slanted(&data, info.index()) == style.italic()).then_some((
                    data,
                    info.index(),
                    i,
                    synthesis,
                ))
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
            data: &Blob::new(Arc::new(symbols()?)),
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

    /// Faces consulted in order for what `style`'s primary face lacks: the regular family
    /// (for a style with a family of its own), then the configured families. Looked up and
    /// loaded on first use.
    fn extra_faces(&mut self, style: FontStyle, rasterizer: &mut R) -> Vec<FaceId> {
        if let Some(ids) = &self.extra[style as usize] {
            return ids.clone();
        }
        let mut known: Vec<(String, FamilyId)> = Vec::new();
        let names: Vec<String> = std::iter::once(&self.family)
            .chain(&self.configured)
            .cloned()
            .collect();
        for name in &names {
            let installed = discovery().installed_name(name);
            match self.find_family(&installed) {
                Some(id) if known.iter().all(|&(_, other)| other != id) => {
                    known.push((installed, id))
                }
                Some(_) => {}
                None => discovery().warn_missing(name),
            }
        }
        let own = self.primary_families[style as usize];
        let ids: Vec<FaceId> = known
            .iter()
            .filter(|&&(_, id)| Some(id) != own)
            .filter_map(|(name, _)| {
                match self.load_family(&[QueryFamily::Named(name)], style, rasterizer) {
                    Ok((id, _)) => Some(id),
                    Err(err) => {
                        log::warn!("cannot load font family {name:?}: {err}");
                        None
                    }
                }
            })
            .collect();
        self.extra[style as usize] = Some(ids.clone());
        ids
    }

    /// The family named `name`, registering it from the platform's font database first if
    /// need be.
    fn find_family(&mut self, name: &str) -> Option<FamilyId> {
        let mut fonts = discovery();
        let id = fonts.find(name);
        if fonts.scanned && !self.scanned {
            // Another font set scanned the system fonts meanwhile.
            self.collection = fonts.collection.clone();
            self.scanned = true;
        }
        id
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
            (Some(c), None)
                if c.is_ascii() && self.ascii[style as usize] & (1 << c as u32) != 0 =>
            {
                return primary;
            }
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
        let covers = |face: &Face<R::Face>| {
            cluster
                .chars()
                .filter(|&c| !is_ignorable(c))
                .all(|c| face.covers(c))
        };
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
        if let Some(id) = configured
            .into_iter()
            .find(|&id| fits(&self.faces[id.index()]) && covers(&self.faces[id.index()]))
        {
            return id;
        }
        // Monochrome, one style for all: icons are not bold or italic.
        if presentation != Presentation::Emoji
            && let Some(symbols) = symbols_font()
            && cluster
                .chars()
                .filter(|&c| !is_ignorable(c))
                .all(|c| symbols.charmap().map(c).is_some())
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
            let base = FallbackBase {
                family: &self.family,
                data: face.data.as_ref(),
                path: face.path.as_deref(),
                index: face.index,
            };
            self.system.get_or_insert_with(PlatformFallback::new).find(
                cluster,
                style,
                presentation,
                &base,
            )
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
    fn load_fallback(
        &mut self,
        location: &FontLocation,
        style: FontStyle,
        rasterizer: &mut R,
    ) -> Option<FaceId> {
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
            synthetic_bold: !has_wght
                && !color
                && style.bold()
                && attributes.weight.value() + 150.0 < weight,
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
                        log::warn!(
                            "cannot load fallback font {}: {err}",
                            location.path.display()
                        );
                        return None;
                    }
                };
                let id = self.push(face).ok()?;
                log::debug!(
                    "fallback font {} #{} -> {id:?}",
                    location.path.display(),
                    location.index
                );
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
                // The fallback of Android names added fonts, its own collection real files.
                #[cfg(any(target_family = "wasm", target_os = "android"))]
                if let Some(font) = crate::platform::web::font(path) {
                    return Some(font);
                }
                #[cfg(target_family = "wasm")]
                return None;
                #[cfg(not(target_family = "wasm"))]
                {
                    let file = std::fs::File::open(path).ok()?;
                    // SAFETY: font files are not modified while mapped (same assumption as
                    // fontique).
                    let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
                    Some(Blob::new(Arc::new(map)))
                }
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
        font.attributes().style != Style::Normal
            || font
                .post()
                .is_ok_and(|post| post.italic_angle().to_f64() != 0.0)
    })
}

/// A family macOS ships only under a hidden name, as its monospaced system font
/// (Terminal.app bundles its own copy of SF Mono).
pub(crate) struct HiddenFamily {
    /// The name people use.
    pub name: &'static str,
    pub hidden: &'static str,
    /// PostScript names of its fonts start with one of these, hidden or installed.
    #[cfg_attr(not(target_vendor = "apple"), allow(dead_code, reason = "macOS only"))]
    pub postscript: &'static [&'static str],
}

pub(crate) const HIDDEN_FAMILIES: &[HiddenFamily] = &[HiddenFamily {
    name: "SF Mono",
    hidden: ".SF NS Mono",
    postscript: &[".SFNSMono-", "SFMono-"],
}];

/// What the process knows about installed fonts. fontique's scan of every system font takes
/// 40-110 ms (on macOS it reads every font file), so families are looked up one at a time in
/// the platform's font database and only their files registered; the full scan runs only
/// when none of the configured families is installed and the platform cannot name its generic
/// monospace family either. Every [`FaceSet`] clones the collection; clones share the
/// registered fonts.
struct Discovery {
    collection: Collection,
    cache: SourceCache,
    registered: HashSet<PathBuf>,
    /// Families looked up in the platform's database so far, found or not.
    asked: HashSet<String>,
    /// Families reported missing.
    warned: HashSet<String>,
    /// `collection` includes every system font.
    scanned: bool,
}

static DISCOVERY: LazyLock<Mutex<Discovery>> = LazyLock::new(|| {
    Mutex::new(Discovery {
        collection: Collection::new(CollectionOptions {
            shared: true,
            system_fonts: false,
        }),
        cache: SourceCache::new_shared(),
        registered: HashSet::new(),
        asked: HashSet::new(),
        warned: HashSet::new(),
        scanned: false,
    })
});

/// Makes a font file known by its bytes.
#[cfg(any(target_family = "wasm", target_os = "android"))]
pub(crate) fn add_font(name: &str, data: Vec<u8>) {
    #[cfg(target_family = "wasm")]
    if name == "SymbolsNerdFont-Regular" {
        let _ = SYMBOLS.set(data);
        return;
    }
    let blob = Blob::new(Arc::new(data));
    discovery().collection.register_fonts(blob.clone(), None);
    crate::platform::web::add_font(name, blob);
}

fn discovery() -> MutexGuard<'static, Discovery> {
    DISCOVERY.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Discovery {
    /// Registers font files (or directories of them) not registered yet.
    fn register(&mut self, paths: &[PathBuf]) {
        let new: Vec<&PathBuf> = paths
            .iter()
            .filter(|path| self.registered.insert((*path).clone()))
            .collect();
        if !new.is_empty() {
            self.collection.load_fonts_from_paths(new);
        }
    }

    /// The family named `name` if it is installed, registering its files from the platform's
    /// font database the first time it is asked for.
    fn find(&mut self, name: &str) -> Option<FamilyId> {
        if let Some(id) = self.collection.family_id(name) {
            return Some(id);
        }
        if self.scanned || !self.asked.insert(name.to_owned()) {
            return None;
        }
        let files = crate::platform::family_files(name);
        self.register(&files);
        self.collection.family_id(name)
    }

    /// Adds every system font to the collection (slow, once per process).
    fn scan_system(&mut self) {
        if !self.scanned {
            #[cfg(not(target_family = "wasm"))]
            let started = std::time::Instant::now();
            self.collection.load_system_fonts();
            self.scanned = true;
            #[cfg(not(target_family = "wasm"))]
            log::debug!("scanned the system fonts in {:.1?}", started.elapsed());
        }
    }

    /// `name`, or the hidden name the platform ships it under when it is not installed as
    /// such.
    fn installed_name(&mut self, name: &str) -> String {
        match HIDDEN_FAMILIES.iter().find(|family| family.name == name) {
            Some(family) if cfg!(target_vendor = "apple") && self.find(name).is_none() => {
                family.hidden.to_owned()
            }
            _ => name.to_owned(),
        }
    }

    /// Logs once per process that a configured family is not installed.
    fn warn_missing(&mut self, name: &str) {
        if self.warned.insert(name.to_owned()) {
            log::warn!("font family {name:?} not found");
        }
    }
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
        EmojiStatus::EmojiModifierBase
        | EmojiStatus::EmojiOther
        | EmojiStatus::EmojiOtherAndEmojiComponent => Presentation::Text,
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
        assert_eq!(
            with_configured(&synthesis, &[]),
            [(WGHT, 700.0), (SLNT, -14.0)]
        );
        let configured = [(wdth, 87.5), (SLNT, -5.0)];
        assert_eq!(
            with_configured(&synthesis, &configured),
            [(WGHT, 700.0), (wdth, 87.5), (SLNT, -5.0)]
        );
    }
}
