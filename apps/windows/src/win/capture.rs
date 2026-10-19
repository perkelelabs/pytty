//! Window screenshots for the scripted self-test: `PrintWindow(PW_RENDERFULLCONTENT)` captures
//! DirectComposition content (our chrome visuals and the panes' composition swap chains),
//! cropped to the visible frame bounds and written as PNG. Owned popups (the find bar) are
//! captured the same way and composited at their screen offset.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GdiFlush, SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, IsWindowVisible, PW_RENDERFULLCONTENT,
};

/// A window's visible frame: screen position, size and RGBA pixels.
struct Shot {
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    rgba: Vec<u8>,
}

pub fn window_png(hwnd: HWND, popups: &[HWND], path: &Path) -> Result<(u32, u32), String> {
    let Shot {
        x: ox,
        y: oy,
        w,
        h,
        rgba: mut pixels,
    } = window_pixels(hwnd)?;
    for popup in popups {
        // SAFETY: plain query.
        if !unsafe { IsWindowVisible(*popup) }.as_bool() {
            continue;
        }
        let Ok(Shot {
            x: px,
            y: py,
            w: pw,
            h: ph,
            rgba: popup_pixels,
        }) = window_pixels(*popup)
        else {
            continue;
        };
        let (dx, dy) = (px - ox, py - oy);
        for y in 0..ph as i32 {
            for x in 0..pw as i32 {
                let (tx, ty) = (dx + x, dy + y);
                if tx < 0 || ty < 0 || tx >= w as i32 || ty >= h as i32 {
                    continue;
                }
                let src = ((y * pw as i32 + x) * 4) as usize;
                let dst = ((ty * w as i32 + tx) * 4) as usize;
                pixels[dst..dst + 4].copy_from_slice(&popup_pixels[src..src + 4]);
            }
        }
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let file = File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer
        .write_image_data(&pixels)
        .map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())?;
    Ok((w, h))
}

/// Screen origin, size and RGBA pixels of the window's visible frame.
fn window_pixels(hwnd: HWND) -> Result<Shot, String> {
    let mut window = RECT::default();
    let mut visible = RECT::default();
    // SAFETY: geometry queries on a live window with correctly sized out-structs.
    unsafe {
        GetWindowRect(hwnd, &mut window).map_err(|e| e.to_string())?;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut visible as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
        .is_err()
        {
            visible = window;
        }
    }
    let (full_w, full_h) = (window.right - window.left, window.bottom - window.top);
    if full_w <= 0 || full_h <= 0 {
        return Err("window has no size".into());
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: full_w,
            biHeight: -full_h, // top-down rows
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: a DIB section selected into a memory DC receives the window image; the bits
    // pointer stays valid until the bitmap is deleted, after we copied them out.
    let bgra = unsafe {
        let dc = CreateCompatibleDC(None);
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            .map_err(|e| e.to_string())?;
        let old = SelectObject(dc, bitmap.into());
        let ok = PrintWindow(hwnd, dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)).as_bool();
        let _ = GdiFlush();
        let copy =
            std::slice::from_raw_parts(bits as *const u8, (full_w * full_h * 4) as usize).to_vec();
        SelectObject(dc, old);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        if !ok {
            return Err("PrintWindow failed".into());
        }
        copy
    };

    // Crop the invisible resize borders; GDI leaves alpha undefined, so make it opaque.
    let x0 = (visible.left - window.left).clamp(0, full_w);
    let y0 = (visible.top - window.top).clamp(0, full_h);
    let w = (visible.right - visible.left).clamp(1, full_w - x0);
    let h = (visible.bottom - visible.top).clamp(1, full_h - y0);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in y0..y0 + h {
        let row = ((y * full_w + x0) * 4) as usize;
        for [b, g, r, _] in bgra[row..row + (w * 4) as usize].as_chunks::<4>().0 {
            rgba.extend_from_slice(&[*r, *g, *b, 255]);
        }
    }
    Ok(Shot {
        x: window.left + x0,
        y: window.top + y0,
        w: w as u32,
        h: h as u32,
        rgba,
    })
}
