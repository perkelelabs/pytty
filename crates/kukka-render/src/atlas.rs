//! Glyph atlases: CPU-side packing (etagere), the glyph cache and pending uploads.
//! Atlases grow by doubling up to the device limit; when full they evict the least
//! recently used glyphs and the caller rebuilds every row, so no stale quad survives.

use etagere::{AllocId, BucketedAtlasAllocator, size2};
use kukka_text::{BitmapFormat, FaceId, Fit, Fonts, Sprite};
use rustc_hash::FxHashMap;

use crate::backend::{AtlasKind, Backend};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum GlyphKey {
    Glyph { face: FaceId, glyph: u32, fit: Option<Fit> },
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

pub(crate) struct GlyphAtlas {
    atlases: [Atlas; 2],
    entries: FxHashMap<GlyphKey, Entry>,
    pending: Vec<Upload>,
    max_size: u32,
    frame: u64,
    /// Changes whenever previously returned positions may have become invalid.
    pub epoch: u64,
}

impl GlyphAtlas {
    pub fn new(max_texture_size: u32) -> Self {
        Self::with_sizes(INITIAL_SIZE, max_texture_size.min(MAX_SIZE))
    }

    fn with_sizes(initial: [u32; 2], max_size: u32) -> Self {
        let atlas = |size: u32| {
            let size = size.min(max_size);
            Atlas { size, allocator: BucketedAtlasAllocator::new(size2(size as i32, size as i32)), resized: true }
        };
        Self {
            atlases: [atlas(initial[0]), atlas(initial[1])],
            entries: FxHashMap::default(),
            pending: Vec::new(),
            max_size,
            frame: 0,
            epoch: 0,
        }
    }

    pub fn begin_frame(&mut self) {
        self.frame += 1;
    }

    /// The atlas position of `key`, rasterizing it on first use.
    pub fn get(&mut self, key: GlyphKey, fonts: &mut Fonts) -> Result<Option<AtlasGlyph>, AtlasFull> {
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.last_used = self.frame;
            return Ok(entry.glyph.map(|(glyph, _)| glyph));
        }
        let bitmap = match key {
            GlyphKey::Glyph { face, glyph, fit } => fonts.rasterize(face, glyph, fit),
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
                self.pending.push(Upload { kind, origin, size: [w, h], data: bitmap.data });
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
        self.entries.insert(key, Entry { glyph, last_used: self.frame });
        Ok(glyph.map(|(glyph, _)| glyph))
    }

    fn allocate(&mut self, kind: AtlasKind, w: u32, h: u32) -> Result<etagere::Allocation, AtlasFull> {
        let atlas = &mut self.atlases[kind as usize];
        loop {
            if let Some(alloc) = atlas.allocator.allocate(size2(w as i32, h as i32)) {
                return Ok(alloc);
            }
            if atlas.size >= self.max_size {
                return Err(AtlasFull);
            }
            atlas.size = (atlas.size * 2).min(self.max_size);
            atlas.allocator.grow(size2(atlas.size as i32, atlas.size as i32));
            atlas.resized = true;
        }
    }

    /// Frees the least recently used half of the glyphs. Callers must rebuild all quads.
    pub fn evict(&mut self) {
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
        self.entries.clear();
        self.pending.clear();
        for atlas in &mut self.atlases {
            atlas.allocator.clear();
        }
        self.epoch += 1;
    }

    /// Sends texture growth and new glyphs to the GPU.
    pub fn flush(&mut self, backend: &mut dyn Backend) {
        for (kind, atlas) in [AtlasKind::Alpha, AtlasKind::Color].into_iter().zip(&mut self.atlases) {
            if atlas.resized {
                backend.resize_atlas(kind, atlas.size);
                atlas.resized = false;
            }
        }
        for upload in self.pending.drain(..) {
            backend.upload_atlas(upload.kind, upload.origin, upload.size, &upload.data);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use kukka_text::{FontConfig, FontStyle};

    use super::*;

    fn fonts() -> Fonts {
        let config = FontConfig {
            families: vec!["JetBrains Mono".into()],
            font_files: vec![PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../kukka-text/testdata/fonts")],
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
        let key = |glyph| GlyphKey::Glyph { face, glyph, fit: None };
        let mut stored = 0;
        let mut glyph = 1;
        while atlas.get(key(glyph), &mut fonts).is_ok() {
            stored += 1;
            glyph += 1;
        }
        assert_eq!(atlas.atlases[AtlasKind::Alpha as usize].size, 256, "grew to the limit before failing");
        assert!(stored > 4, "only {stored} glyphs fit");

        // Older glyphs go first.
        atlas.begin_frame();
        for g in glyph - 4..glyph {
            let _ = atlas.get(key(g), &mut fonts);
        }
        let (before, epoch) = (atlas.entries.len(), atlas.epoch);
        atlas.evict();
        assert!(atlas.entries.len() < before && atlas.epoch > epoch);
        assert!(atlas.entries.contains_key(&key(glyph - 1)), "recently used glyph survives");

        atlas.clear();
        assert!(atlas.entries.is_empty());
        assert!(atlas.get(key(glyph), &mut fonts).unwrap().is_some(), "room again after clearing");
    }
}
