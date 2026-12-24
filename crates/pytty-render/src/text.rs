//! Fonts and glyph atlases shared by every renderer that draws with the same font at the same
//! scale: one shaping cache, one set of rasterized glyphs and one atlas texture per device
//! for all panes, instead of each pane rasterizing and uploading the glyphs it shows. A pane
//! split off another one starts with every glyph it needs.
//!
//! Renderers lock the shared state while they build rows (shaping, rasterizing, packing) and
//! upload new glyphs before unlocking, so another pane never draws a glyph that is not in
//! the texture yet.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use pytty_text::{CellMetrics, FontConfig, FontStyle, Fonts, RunCell, TextContrast};

use crate::atlas::{GlyphAtlas, GlyphKey};
use crate::backend::{AtlasStore, Backend};

pub(crate) struct SharedText {
    pub config: FontConfig,
    scale_factor: f32,
    /// For renderers in windows (one device) or offscreen ones (another).
    windowed: bool,
    pub metrics: CellMetrics,
    pub contrast: TextContrast,
    state: Mutex<TextState>,
}

pub(crate) struct TextState {
    pub fonts: Fonts,
    pub atlas: GlyphAtlas,
    /// The atlas's textures, on the device of the renderer that first uploaded glyphs.
    pub store: Option<Box<dyn AtlasStore>>,
}

/// Every shared text set in use.
static SHARED: Mutex<Vec<Weak<SharedText>>> = Mutex::new(Vec::new());

/// The text set a window used last (or the warm-up made), kept while no renderer uses it: a
/// window opened after the last one closed finds its glyphs ready.
static KEPT: Mutex<Option<Arc<SharedText>>> = Mutex::new(None);

impl SharedText {
    /// The text set for `config` at `scale_factor`, discovering the fonts if no renderer uses
    /// them yet. Renderers asking while another thread discovers them wait for it.
    pub fn get(
        config: &FontConfig,
        scale_factor: f32,
        windowed: bool,
    ) -> Result<Arc<Self>, pytty_text::Error> {
        let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
        shared.retain(|text| text.strong_count() > 0);
        let found = shared.iter().filter_map(Weak::upgrade).find(|text| {
            !cfg!(target_family = "wasm") // each canvas has its own device, and so its own atlas
                && text.windowed == windowed && text.scale_factor == scale_factor && text.config == *config
        });
        let text = match found {
            Some(text) => text,
            None => {
                let fonts = Fonts::new(config, scale_factor)?;
                let text = Arc::new(SharedText {
                    config: config.clone(),
                    scale_factor,
                    windowed,
                    metrics: *fonts.metrics(),
                    contrast: fonts.text_contrast(),
                    state: Mutex::new(TextState {
                        fonts,
                        atlas: GlyphAtlas::new(),
                        store: None,
                    }),
                });
                shared.push(Arc::downgrade(&text));
                text
            }
        };
        drop(shared);
        if windowed {
            *KEPT.lock().unwrap_or_else(PoisonError::into_inner) = Some(text.clone());
        }
        Ok(text)
    }

    pub fn lock(&self) -> MutexGuard<'_, TextState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl TextState {
    /// Prepares drawing with `backend`: the atlas textures go on its device, so after a device
    /// change (a lost device) they are made again and the glyphs rasterized again.
    pub fn attach(&mut self, backend: &dyn Backend) {
        self.attach_to(backend.device_id(), backend.max_texture_size(), || {
            backend.new_atlas_store()
        });
    }

    /// [`attach`](Self::attach) to device `device_id`, which makes stores with `new_store`.
    pub fn attach_to(
        &mut self,
        device_id: u64,
        max_texture_size: u32,
        new_store: impl FnOnce() -> Box<dyn AtlasStore>,
    ) {
        match &self.store {
            Some(store) if store.device_id() == device_id => {}
            Some(_) => {
                self.atlas.textures_lost();
                self.store = Some(new_store());
            }
            None => {
                self.atlas.limit(max_texture_size);
                self.store = Some(new_store());
            }
        }
    }

    /// Uploads the glyphs rasterized since the last frame.
    pub fn flush(&mut self) {
        if let Some(store) = self.store.as_deref_mut() {
            self.atlas.flush(store);
        }
    }

    /// Rasterizes printable ASCII in the regular and bold faces into the atlas (uploaded by the
    /// next [`flush`](Self::flush): the warm-up's, else the first frame's), so the first frames
    /// of a window rasterize next to nothing.
    pub fn prerender_ascii(&mut self) {
        let mut glyphs = Vec::new();
        let mut utf8 = [0; 4];
        for style in [FontStyle::Regular, FontStyle::Bold] {
            for c in '!'..='~' {
                let text = c.encode_utf8(&mut utf8);
                let face = self.fonts.face_for(text, style);
                glyphs.clear();
                glyphs.extend_from_slice(self.fonts.shape(face, &[RunCell { text, wide: false }]));
                for glyph in &glyphs {
                    let key = GlyphKey::Glyph {
                        face,
                        glyph: glyph.glyph,
                        fit: glyph.fit,
                    };
                    if self.atlas.get(key, &mut self.fonts).is_err() {
                        return;
                    }
                }
            }
        }
    }
}
