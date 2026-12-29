//! The web and the watch app: they have no terminal fonts, so they add the files that they got from
//! their server ([`add_font`]). A cluster that no added font has goes on a list, and the page asks
//! the server for a font for it ([`take_missing_text`]).

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use fontique::Blob;
use skrifa::{FontRef, MetadataProvider};

use super::{FallbackBase, FontLocation, Presentation, SystemFallback};
use crate::FontStyle;
use crate::collection::is_ignorable;
use crate::face::has_color_tables;

static FONTS: Mutex<BTreeMap<PathBuf, Blob<u8>>> = Mutex::new(BTreeMap::new());
static MISSING: Mutex<Missing> = Mutex::new(Missing {
    new: Vec::new(),
    asked: None,
});

struct Missing {
    new: Vec<String>,
    asked: Option<HashSet<String>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The font of the file, when it has all characters of the text.
fn covering<'a>(data: &'a Blob<u8>, text: &str) -> Option<FontRef<'a>> {
    let font = FontRef::from_index(data.as_ref(), 0).ok()?;
    let charmap = font.charmap();
    text.chars()
        .filter(|&c| !is_ignorable(c))
        .all(|c| charmap.map(c).is_some())
        .then_some(font)
}

pub(crate) fn add_font(name: &str, data: Blob<u8>) {
    lock(&FONTS).insert(PathBuf::from(name), data);
}

pub(crate) fn font(path: &std::path::Path) -> Option<Blob<u8>> {
    lock(&FONTS).get(path).cloned()
}

pub(crate) fn take_missing_text() -> Vec<String> {
    let mut texts = std::mem::take(&mut lock(&MISSING).new);
    // A font can have come since then.
    let fonts = lock(&FONTS);
    texts.retain(|text| !fonts.values().any(|data| covering(data, text).is_some()));
    texts
}

pub(crate) fn family_files(_name: &str) -> Vec<PathBuf> {
    Vec::new()
}

pub(crate) fn family_for_postscript_name(_name: &str) -> Option<String> {
    None
}

pub(crate) struct WebFallback;

impl SystemFallback for WebFallback {
    fn new() -> Self {
        Self
    }

    fn find(
        &mut self,
        text: &str,
        _style: FontStyle,
        presentation: Presentation,
        _base: &FallbackBase<'_>,
    ) -> Option<FontLocation> {
        let mut found = None;
        for (path, data) in lock(&FONTS).iter() {
            let Some(font) = covering(data, text) else {
                continue;
            };
            let location = FontLocation {
                path: path.clone(),
                index: 0,
            };
            let fits = match presentation {
                Presentation::Default => true,
                Presentation::Emoji => has_color_tables(&font),
                Presentation::Text => !has_color_tables(&font),
            };
            if fits {
                return Some(location);
            }
            found.get_or_insert(location);
        }
        let mut missing = lock(&MISSING);
        if missing
            .asked
            .get_or_insert_with(HashSet::new)
            .insert(text.to_owned())
        {
            missing.new.push(text.to_owned());
        }
        found
    }
}
