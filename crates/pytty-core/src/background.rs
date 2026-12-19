//! Background images: each file decoded once for the whole process, on a thread of its own,
//! under one image id, so every pane shows (and every renderer on a GPU keeps) one texture.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::SystemTime;

use parking_lot::Mutex;
use pytty_frame::ImageData;

/// Longest side kept: enough for any display, bounded in memory.
const MAX_SIDE: u32 = 4096;

/// Image ids of background images, clear of the engine's inline image ids.
static NEXT_ID: AtomicU64 = AtomicU64::new(1 << 62);

/// A file as it was when decoded: a changed file is decoded again under a new id.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    path: PathBuf,
    modified: Option<SystemTime>,
    len: u64,
}

impl Key {
    fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        Some(Self {
            path: path.to_owned(),
            modified: meta.modified().ok(),
            len: meta.len(),
        })
    }
}

/// Called with a decoded image, or `None` when the file does not decode.
type Waiter = Box<dyn FnOnce(Option<Arc<ImageData>>) + Send>;

enum Entry {
    Loading(Vec<Waiter>),
    Done(Option<Arc<ImageData>>),
}

fn cache() -> &'static Mutex<HashMap<Key, Entry>> {
    static CACHE: OnceLock<Mutex<HashMap<Key, Entry>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// The decoded image of `path`, when it is ready: `done` runs with it (`None` if it does not
/// decode) right away when it is cached, else on the loading thread once it is.
pub(crate) fn load(path: &Path, done: impl FnOnce(Option<Arc<ImageData>>) + Send + 'static) {
    let Some(key) = Key::of(path) else {
        done(None);
        return;
    };
    let mut cache = cache().lock();
    match cache.get_mut(&key) {
        Some(Entry::Done(image)) => {
            let image = image.clone();
            drop(cache);
            done(image);
        }
        Some(Entry::Loading(waiting)) => waiting.push(Box::new(done)),
        None => {
            cache.insert(key.clone(), Entry::Loading(vec![Box::new(done)]));
            drop(cache);
            let started = std::thread::Builder::new()
                .name("pytty-background".into())
                .spawn({
                    let key = key.clone();
                    move || finish(&key, decode(&key.path))
                });
            if started.is_err() {
                finish(&key, None);
            }
        }
    }
}

fn finish(key: &Key, image: Option<Arc<ImageData>>) {
    let waiting = {
        let mut cache = cache().lock();
        match cache.insert(key.clone(), Entry::Done(image.clone())) {
            Some(Entry::Loading(waiting)) => waiting,
            _ => Vec::new(),
        }
    };
    for done in waiting {
        done(image.clone());
    }
}

fn decode(path: &Path) -> Option<Arc<ImageData>> {
    let bytes = std::fs::read(path).ok()?;
    let (width, height, rgba) = pytty_vt::decode_picture(&bytes, MAX_SIDE)?;
    Some(Arc::new(ImageData {
        id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
        width,
        height,
        rgba: rgba.into(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn decodes_each_file_once() {
        let dir = std::env::temp_dir().join(format!("pytty-background-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bg.png");
        image::RgbaImage::from_pixel(6, 4, image::Rgba([10, 20, 30, 255]))
            .save(&path)
            .unwrap();
        let (tx, rx) = mpsc::channel();
        for _ in 0..2 {
            let tx = tx.clone();
            load(&path, move |image| tx.send(image).unwrap());
        }
        let first = rx.recv().unwrap().expect("decodes");
        let second = rx.recv().unwrap().expect("decodes");
        assert_eq!(first.id, second.id, "one image for everyone");
        assert_eq!((first.width, first.height), (6, 4));
        assert_eq!(&first.rgba[..4], &[10, 20, 30, 255]);
        let (tx, rx) = mpsc::channel();
        load(&dir.join("missing.png"), move |image| {
            tx.send(image).unwrap()
        });
        assert!(rx.recv().unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
