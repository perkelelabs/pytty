//! System font queries for the Settings window.

use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory, IDWriteFactory, IDWriteFont1,
    IDWriteFontCollection,
};
use windows::core::{BOOL, Interface, w};

/// Families with a monospaced regular face (DirectWrite `IsMonospacedFont`), sorted.
pub fn monospace_families() -> Vec<String> {
    let mut out = list().unwrap_or_default();
    out.sort_by_key(|f| f.to_lowercase());
    out.dedup();
    out
}

fn list() -> windows::core::Result<Vec<String>> {
    // SAFETY: read-only DirectWrite queries on the shared factory.
    unsafe {
        let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let mut collection: Option<IDWriteFontCollection> = None;
        factory.GetSystemFontCollection(&mut collection, false)?;
        let Some(collection) = collection else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for i in 0..collection.GetFontFamilyCount() {
            let Ok(family) = collection.GetFontFamily(i) else {
                continue;
            };
            let Ok(font) = family.GetFont(0) else {
                continue;
            };
            let Ok(font1) = font.cast::<IDWriteFont1>() else {
                continue;
            };
            if !font1.IsMonospacedFont().as_bool() {
                continue;
            }
            let Ok(names) = family.GetFamilyNames() else {
                continue;
            };
            let (mut index, mut exists) = (0u32, BOOL(0));
            if names
                .FindLocaleName(w!("en-us"), &mut index, &mut exists)
                .is_err()
                || !exists.as_bool()
            {
                index = 0;
            }
            let len = names.GetStringLength(index).unwrap_or(0) as usize;
            let mut buf = vec![0u16; len + 1];
            if names.GetString(index, &mut buf).is_ok() {
                out.push(String::from_utf16_lossy(&buf[..len]));
            }
        }
        Ok(out)
    }
}
