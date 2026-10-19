//! Input method support via IMM32.
//!
//! Decision (docs/windows.md): IMM32 rather than a full TSF text store. On Windows 10/11
//! IMM32 is served by the TSF-backed CUAS bridge, so every modern IME (Microsoft Japanese,
//! Pinyin, Korean, Vietnamese Telex, the emoji panel) works, and it is what Zed, Alacritty,
//! WezTerm and winit ship. Windows Terminal's own TSF text store (`src/tsf`) gains
//! reconversion and richer composition attributes; revisit if users need those.
//!
//! We draw the composition (preedit) inline ourselves: `WM_IME_SETCONTEXT` clears
//! `ISC_SHOWUICOMPOSITIONWINDOW` so the IME does not draw its own floating composition window,
//! and the candidate list is placed with `CFS_EXCLUDE` so it never covers the cursor cell.

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::UI::Input::Ime::{
    CANDIDATEFORM, CFS_EXCLUDE, CFS_POINT, COMPOSITIONFORM, CPS_CANCEL, GCS_COMPSTR, GCS_CURSORPOS,
    GCS_RESULTSTR, HIMC, IME_COMPOSITION_STRING, ISC_SHOWUICOMPOSITIONWINDOW,
    ImmGetCompositionStringW, ImmGetContext, ImmNotifyIME, ImmReleaseContext,
    ImmSetCandidateWindow, ImmSetCompositionWindow, NI_COMPOSITIONSTR,
};

/// Borrowed input context, released on drop.
struct Context {
    hwnd: HWND,
    himc: HIMC,
}

impl Context {
    fn get(hwnd: HWND) -> Option<Self> {
        // SAFETY: hwnd is our window on this thread.
        let himc = unsafe { ImmGetContext(hwnd) };
        (!himc.is_invalid()).then_some(Self { hwnd, himc })
    }

    fn string(&self, kind: IME_COMPOSITION_STRING) -> Option<String> {
        // SAFETY: size query, then a read into a buffer of exactly that many bytes.
        unsafe {
            let bytes = ImmGetCompositionStringW(self.himc, kind, None, 0);
            if bytes < 0 {
                return None;
            }
            let mut buf = vec![0u16; bytes as usize / 2];
            ImmGetCompositionStringW(self.himc, kind, Some(buf.as_mut_ptr().cast()), bytes as u32);
            Some(String::from_utf16_lossy(&buf))
        }
    }

    fn cursor(&self) -> usize {
        // SAFETY: GCS_CURSORPOS returns the position directly.
        unsafe { ImmGetCompositionStringW(self.himc, GCS_CURSORPOS, None, 0).max(0) as usize }
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: releasing the context obtained in `get`.
        let _ = unsafe { ImmReleaseContext(self.hwnd, self.himc) };
    }
}

/// In-progress composition, rendered by the pane at the cursor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preedit {
    pub text: String,
    /// Caret inside `text`, in UTF-16 units as reported by the IME.
    pub cursor: usize,
}

pub enum Composition {
    /// Committed text to send to the terminal.
    Commit(String),
    Preedit(Preedit),
}

/// `WM_IME_SETCONTEXT`: returns the lParam to forward to DefWindowProc.
pub fn set_context_lparam(lp: LPARAM) -> LPARAM {
    LPARAM(((lp.0 as u32) & !ISC_SHOWUICOMPOSITIONWINDOW) as isize)
}

/// `WM_IME_COMPOSITION`: committed text first, then any new preedit.
pub fn composition(hwnd: HWND, lp: LPARAM) -> Vec<Composition> {
    let flags = lp.0 as u32;
    let mut out = Vec::new();
    let Some(ctx) = Context::get(hwnd) else {
        return out;
    };
    if flags & GCS_RESULTSTR.0 != 0
        && let Some(text) = ctx.string(GCS_RESULTSTR)
        && !text.is_empty()
    {
        out.push(Composition::Commit(text));
    }
    if flags & GCS_COMPSTR.0 != 0 {
        let text = ctx.string(GCS_COMPSTR).unwrap_or_default();
        let cursor = if flags & GCS_CURSORPOS.0 != 0 {
            ctx.cursor()
        } else {
            text.encode_utf16().count()
        };
        out.push(Composition::Preedit(Preedit { text, cursor }));
    } else if flags == 0 || flags & GCS_RESULTSTR.0 != 0 {
        // lParam 0: composition cancelled (Japanese IME does this on Escape).
        out.push(Composition::Preedit(Preedit::default()));
    }
    out
}

/// Place the composition anchor and candidate window at `cell` (client pixels).
pub fn set_cursor_rect(hwnd: HWND, cell: RECT) {
    let Some(ctx) = Context::get(hwnd) else {
        return;
    };
    let at = POINT {
        x: cell.left,
        y: cell.top,
    };
    let comp = COMPOSITIONFORM {
        dwStyle: CFS_POINT,
        ptCurrentPos: at,
        rcArea: RECT::default(),
    };
    let cand = CANDIDATEFORM {
        dwIndex: 0,
        dwStyle: CFS_EXCLUDE,
        ptCurrentPos: at,
        rcArea: cell,
    };
    // SAFETY: valid structs and a live context.
    unsafe {
        let _ = ImmSetCompositionWindow(ctx.himc, &comp);
        let _ = ImmSetCandidateWindow(ctx.himc, &cand);
    }
}

/// Drop any composition in progress (focus moved to another pane or tab).
pub fn cancel(hwnd: HWND) {
    if let Some(ctx) = Context::get(hwnd) {
        // SAFETY: live context.
        let _ = unsafe { ImmNotifyIME(ctx.himc, NI_COMPOSITIONSTR, CPS_CANCEL, 0) };
    }
}
