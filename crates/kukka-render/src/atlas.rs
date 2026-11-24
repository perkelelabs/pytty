//! Glyph atlases: CPU-side packing (etagere), the glyph cache and pending uploads.
//! Atlases grow by doubling up to the device limit; when full they evict the least
//! recently used glyphs and every renderer using them rebuilds its rows, so no stale quad
//! survives. One atlas serves every renderer with the same fonts ([`crate::text`]).

use etagere::{AllocId, BucketedAtlasAllocator, size2};
use kukka_text::{BitmapFormat, FaceId, Fit, Fonts, Sprite};
use rustc_hash::FxHashMap;

use crate::backend::{AtlasKind, AtlasStore};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum GlyphKey {
    Glyph {
        face: FaceId,
        glyph: u32,
        fit: Option<Fit>,
    },
    /// A glyph at `percent` % of the font size (timestamps).
    Scaled {
        face: FaceId,
        glyph: u32,
        percent: u8,
    },
    Sprite(Sprite),
}

/// A glyph in an atlas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AtlasGlyph {
    pub kind: AtlasKind,
    pub uv: [u16; 2],
    pub size: [u16; 2],
    /// Bitmap top-left relative to the pen origin, x right and y up.
    pub left: i32,
    pub top: i32,
}

/// The atlas is at its maximum size and has no room left.
#[derive(Debug)]
pub(crate) struct AtlasFull;

struct Entry {
    /// `None` for glyphs without pixels (spaces).
    glyph: Option<(AtlasGlyph, AllocId)>,
    last_used: u64,
}

struct Atlas {
    size: u32,
    allocator: BucketedAtlasAllocator,
    /// The texture must be (re)created at `size`.
    resized: bool,
}

struct Upload {
    kind: AtlasKind,
    origin: [u32; 2],
    size: [u32; 2],
    data: Vec<u8>,
}

const INITIAL_SIZE: [u32; 2] = [1024, 512];
/// Upper bound regardless of the device limit: 16 MiB of coverage, 64 MiB of colour.
const MAX_SIZE: u32 = 4096;

/// Slots of [`GlyphAtlas::recent`].
const RECENT: usize = 1024;

/// A glyph found recently, in a direct-mapped slot by key: a hit costs a multiply and a
/// compare instead of a hash map probe, for the 10 000 glyphs of a full screen.
#[derive(Clone, Copy)]
struct Recent {
    key: GlyphKey,
    glyph: Option<AtlasGlyph>,
    /// Frame of the last use through this slot; [`GlyphAtlas::evict`] merges it back.
    last_used: u64,
}

pub(crate) struct GlyphAtlas {
    atlases: [Atlas; 2],
    entries: FxHashMap<GlyphKey, Entry>,
    recent: Box<[Option<Recent>; RECENT]>,
    pending: Vec<Upload>,
    max_size: u32,
    frame: u64,
    /// Changes whenever previously returned positions may have become invalid.
    pub epoch: u64,
    /// Glyphs and sprites rasterized so far.
    pub rasterized: u64,
}

impl GlyphAtlas {
    /// An atlas growing up to [`MAX_SIZE`] until [`GlyphAtlas::limit`] says otherwise.
    pub fn new() -> Self {
        Self::with_sizes(INITIAL_SIZE, MAX_SIZE)
    }

    /// Caps the atlas at what the device supports; an atlas already larger starts over.
    pub fn limit(&mut self, max_texture_size: u32) {
        let max = max_texture_size.min(MAX_SIZE);
        if max < self.max_size {
            self.max_size = max;
            if self.atlases.iter().any(|atlas| atlas.size > max) {
                let (epoch, rasterized) = (self.epoch, self.rasterized);
                *self = Self::with_sizes(INITIAL_SIZE, max);
                (self.epoch, self.rasterized) = (epoch + 1, rasterized);
            }
        }
    }

    /// The textures holding the glyphs are gone (another device): forgets every glyph, and
    /// the next [`flush`](Self::flush) creates the textures again.
    pub fn textures_lost(&mut self) {
        self.clear();
        for atlas in &mut self.atlases {
            atlas.resized = true;
        }
    }

    fn with_sizes(initial: [u32; 2], max_size: u32) -> Self {
        let atlas = |size: u32| {
            let size = size.min(max_size);
            Atlas {
                size,
                allocator: BucketedAtlasAllocator::new(size2(size as i32, size as i32)),
                resized: true,
            }
        };
        Self {
            atlases: [atlas(initial[0]), atlas(initial[1])],
            entries: FxHashMap::default(),
            recent: Box::new([None; RECENT]),
            pending: Vec::new(),
            max_size,
            frame: 0,
            epoch: 0,
            rasterized: 0,
        }
    }

    pub fn begin_frame(&mut self) {
        self.frame += 1;
    }

    /// The atlas position of `key`, rasterizing it on first use.
    pub fn get(
        &mut self,
        key: GlyphKey,
        fonts: &mut Fonts,
    ) -> Result<Option<AtlasGlyph>, AtlasFull> {
        let slot = recent_slot(&key);
        if let Some(recent) = &mut self.recent[slot]
            && recent.key == key
        {
            recent.last_used = self.frame;
            return Ok(recent.glyph);
        }
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.last_used = self.frame;
            let glyph = entry.glyph.map(|(glyph, _)| glyph);
            self.remember(slot, key, glyph);
            return Ok(glyph);
        }
        self.rasterized += 1;
        let bitmap = match key {
            GlyphKey::Glyph { face, glyph, fit } => fonts.rasterize(face, glyph, fit),
            GlyphKey::Scaled {
                face,
                glyph,
                percent,
            } => fonts.rasterize_scaled(face, glyph, f32::from(percent) / 100.0),
            GlyphKey::Sprite(sprite) => fonts.sprite(sprite),
        };
        let glyph = match bitmap {
            None => None,
            Some(bitmap) => {
                let kind = match bitmap.format {
                    BitmapFormat::Alpha => AtlasKind::Alpha,
                    BitmapFormat::Rgba => AtlasKind::Color,
                };
                let (w, h) = (bitmap.width, bitmap.height);
                let alloc = self.allocate(kind, w, h)?;
                let origin = [alloc.rectangle.min.x as u32, alloc.rectangle.min.y as u32];
                self.pending.push(Upload {
                    kind,
                    origin,
                    size: [w, h],
                    data: bitmap.data,
                });
                let glyph = AtlasGlyph {
                    kind,
                    uv: [origin[0] as u16, origin[1] as u16],
                    size: [w as u16, h as u16],
                    left: bitmap.left,
                    top: bitmap.top,
                };
                Some((glyph, alloc.id))
            }
        };
        self.entries.insert(
            key,
            Entry {
                glyph,
                last_used: self.frame,
            },
        );
        let glyph = glyph.map(|(glyph, _)| glyph);
        self.remember(slot, key, glyph);
        Ok(glyph)
    }

    /// Puts a glyph in its recent slot, handing the use of the one it replaces to its entry.
    fn remember(&mut self, slot: usize, key: GlyphKey, glyph: Option<AtlasGlyph>) {
        if let Some(old) = self.recent[slot].replace(Recent {
            key,
            glyph,
            last_used: self.frame,
        }) && let Some(entry) = self.entries.get_mut(&old.key)
        {
            entry.last_used = entry.last_used.max(old.last_used);
        }
    }

    /// Hands the uses recorded in the recent slots to the entries, and forgets the slots.
    fn forget_recent(&mut self) {
        for recent in self.recent.iter_mut().filter_map(Option::take) {
            if let Some(entry) = self.entries.get_mut(&recent.key) {
                entry.last_used = entry.last_used.max(recent.last_used);
            }
        }
    }

    fn allocate(
        &mut self,
        kind: AtlasKind,
        w: u32,
        h: u32,
    ) -> Result<etagere::Allocation, AtlasFull> {
        let atlas = &mut self.atlases[kind as usize];
        loop {
            if let Some(alloc) = atlas.allocator.allocate(size2(w as i32, h as i32)) {
                return Ok(alloc);
            }
            if atlas.size >= self.max_size {
                return Err(AtlasFull);
            }
            atlas.size = (atlas.size * 2).min(self.max_size);
            atlas
                .allocator
                .grow(size2(atlas.size as i32, atlas.size as i32));
            atlas.resized = true;
        }
    }

    /// Frees the least recently used half of the glyphs. Callers must rebuild all quads.
    pub fn evict(&mut self) {
        self.forget_recent();
        let mut ages: Vec<u64> = self.entries.values().map(|e| e.last_used).collect();
        self.epoch += 1;
        if ages.is_empty() {
            return;
        }
        let median = ages.len() / 2;
        let cutoff = *ages.select_nth_unstable(median).1;
        let atlases = &mut self.atlases;
        self.entries.retain(|_, entry| {
            let keep = entry.last_used > cutoff;
            if !keep && let Some((glyph, id)) = entry.glyph {
                atlases[glyph.kind as usize].allocator.deallocate(id);
            }
            keep
        });
    }

    /// Forgets every glyph. Callers must rebuild all quads.
    pub fn clear(&mut self) {
        self.recent.fill(None);
        self.entries.clear();
        self.pending.clear();
        for atlas in &mut self.atlases {
            atlas.allocator.clear();
        }
        self.epoch += 1;
    }

    /// Sends texture growth and new glyphs to the GPU, at once.
    pub fn flush(&mut self, store: &mut dyn AtlasStore) {
        let mut sent = false;
        for (kind, atlas) in [AtlasKind::Alpha, AtlasKind::Color]
            .into_iter()
            .zip(&mut self.atlases)
        {
            if atlas.resized {
                store.resize(kind, atlas.size);
                atlas.resized = false;
                sent = true;
            }
        }
        for upload in self.pending.drain(..) {
            store.upload(upload.kind, upload.origin, upload.size, &upload.data);
            sent = true;
        }
        if sent {
            store.submit();
        }
    }
}

/// The recent slot of `key`.
fn recent_slot(key: &GlyphKey) -> usize {
    use std::hash::{Hash, Hasher};
    let mut hasher = rustc_hash::FxHasher::default();
    key.hash(&mut hasher);
    // The high bits mix best.
    (hasher.finish() >> 54) as usize % RECENT
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use kukka_text::{FontConfig, FontStyle};

    use super::*;

    fn fonts() -> Fonts {
        let config = FontConfig {
            families: vec!["JetBrains Mono".into()],
            font_files: vec![
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../kukka-text/testdata/fonts"),
            ],
            size: 24.0,
            thicken: Some(false),
            ..FontConfig::default()
        };
        Fonts::new(&config, 1.0).unwrap()
    }

    #[test]
    fn grows_then_evicts_then_clears() {
        let mut fonts = fonts();
        let face = fonts.face_for("a", FontStyle::Regular);
        let mut atlas = GlyphAtlas::with_sizes([128, 128], 256);
        atlas.begin_frame();
        let key = |glyph| GlyphKey::Glyph {
            face,
            glyph,
            fit: None,
        };
        let mut stored = 0;
        let mut glyph = 1;
        while atlas.get(key(glyph), &mut fonts).is_ok() {
            stored += 1;
            glyph += 1;
        }
        assert_eq!(
            atlas.atlases[AtlasKind::Alpha as usize].size,
            256,
            "grew to the limit before failing"
        );
        assert!(stored > 4, "only {stored} glyphs fit");

        // Older glyphs go first.
        atlas.begin_frame();
        for g in glyph - 4..glyph {
            let _ = atlas.get(key(g), &mut fonts);
        }
        let (before, epoch) = (atlas.entries.len(), atlas.epoch);
        atlas.evict();
        assert!(atlas.entries.len() < before && atlas.epoch > epoch);
        assert!(
            atlas.entries.contains_key(&key(glyph - 1)),
            "recently used glyph survives"
        );

        atlas.clear();
        assert!(atlas.entries.is_empty());
        assert!(
            atlas.get(key(glyph), &mut fonts).unwrap().is_some(),
            "room again after clearing"
        );
    }
}
