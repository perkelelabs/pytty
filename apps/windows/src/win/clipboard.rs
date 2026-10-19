//! Text clipboard (CF_UNICODETEXT).

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::core::Result;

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

pub fn get_text(hwnd: HWND) -> Option<String> {
    let _open = Open::new(hwnd).ok()?;
    // SAFETY: clipboard is open; the handle stays owned by the clipboard and is only
    // read between GlobalLock/GlobalUnlock, bounded by GlobalSize.
    unsafe {
        let handle = GetClipboardData(u32::from(CF_UNICODETEXT.0)).ok()?;
        let global = HGLOBAL(handle.0);
        let ptr = GlobalLock(global) as *const u16;
        if ptr.is_null() {
            return None;
        }
        let max_units = GlobalSize(global) / 2;
        let units = std::slice::from_raw_parts(ptr, max_units);
        let len = units.iter().position(|&u| u == 0).unwrap_or(max_units);
        let text = String::from_utf16_lossy(&units[..len]);
        let _ = GlobalUnlock(global);
        Some(text)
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
