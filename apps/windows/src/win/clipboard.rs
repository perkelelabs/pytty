//! The clipboard: text (CF_UNICODETEXT), and files and images to paste.

use std::path::PathBuf;

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW,
    SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT};
use windows::Win32::UI::Shell::HDROP;
use windows::core::{Result, w};

use super::dragdrop::dropped_files;
use crate::clipboard_image::png_from_dib;

/// Holds the clipboard open; closes on drop. Retries briefly because another process
/// (clipboard history, a password manager) may hold it for a moment.
struct Open;

impl Open {
    fn new(hwnd: HWND) -> Result<Self> {
        let mut last = Ok(());
        for _ in 0..5 {
            // SAFETY: hwnd is our window.
            last = unsafe { OpenClipboard(Some(hwnd)) };
            if last.is_ok() {
                return Ok(Self);
            }
            std::thread::yield_now();
        }
        last.map(|()| Self)
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: we opened it.
        let _ = unsafe { CloseClipboard() };
    }
}

/// What Paste inserts.
pub enum Content {
    Files(Vec<PathBuf>),
    Text(String),
    /// As PNG.
    Image(Vec<u8>),
}

/// The files of the clipboard, else its text, else its image: a copy from Excel or Word has
/// its text and also an image of it.
pub fn get_content(hwnd: HWND) -> Option<Content> {
    let open = Open::new(hwnd).ok()?;
    // SAFETY: clipboard is open; the handle is an HDROP that stays owned by the clipboard.
    let files = unsafe { GetClipboardData(u32::from(CF_HDROP.0)) }
        .map(|handle| unsafe { dropped_files(HDROP(handle.0)) })
        .unwrap_or_default();
    if !files.is_empty() {
        return Some(Content::Files(files));
    }
    if let Some(text) = open.text().filter(|text| !text.is_empty()) {
        return Some(Content::Text(text));
    }
    // SAFETY: a static NUL-terminated name.
    let png = unsafe { RegisterClipboardFormatW(w!("PNG")) };
    if let Some(png) = open.bytes(png).filter(|png| !png.is_empty()) {
        return Some(Content::Image(png));
    }
    let dib = open.bytes(u32::from(CF_DIB.0))?;
    // The conversion needs no clipboard, and other programs wait for it.
    drop(open);
    png_from_dib(&dib).map(Content::Image)
}

pub fn get_text(hwnd: HWND) -> Option<String> {
    Open::new(hwnd).ok()?.text()
}

impl Open {
    /// The data of `format`, which must be one with an HGLOBAL.
    fn bytes(&self, format: u32) -> Option<Vec<u8>> {
        // SAFETY: clipboard is open; the handle stays owned by the clipboard and is only
        // read between GlobalLock/GlobalUnlock, bounded by GlobalSize.
        unsafe {
            let global = HGLOBAL(GetClipboardData(format).ok()?.0);
            let ptr = GlobalLock(global) as *const u8;
            if ptr.is_null() {
                return None;
            }
            let bytes = std::slice::from_raw_parts(ptr, GlobalSize(global)).to_vec();
            let _ = GlobalUnlock(global);
            Some(bytes)
        }
    }

    fn text(&self) -> Option<String> {
        let bytes = self.bytes(u32::from(CF_UNICODETEXT.0))?;
        let units: Vec<u16> = bytes
            .as_chunks()
            .0
            .iter()
            .map(|&unit| u16::from_le_bytes(unit))
            .take_while(|&unit| unit != 0)
            .collect();
        Some(String::from_utf16_lossy(&units))
    }
}

pub fn set_text(hwnd: HWND, text: &str) -> Result<()> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let _open = Open::new(hwnd)?;
    // SAFETY: allocate a movable global, copy the NUL-terminated text, hand ownership to the
    // clipboard on success, free it ourselves on failure.
    unsafe {
        EmptyClipboard()?;
        let global = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2)?;
        let ptr = GlobalLock(global) as *mut u16;
        if ptr.is_null() {
            let _ = GlobalFree(Some(global));
            return Err(windows::core::Error::from_thread());
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
        let _ = GlobalUnlock(global);
        if let Err(err) = SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(global.0))) {
            let _ = GlobalFree(Some(global));
            return Err(err);
        }
    }
    Ok(())
}
