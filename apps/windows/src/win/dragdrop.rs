//! OLE drop target: files (CF_HDROP) and text (CF_UNICODETEXT) dropped on the window.
//! Uses the shell's `IDropTargetHelper` so Explorer's drag image follows the pointer.

use std::cell::Cell;
use std::path::PathBuf;

use windows::Win32::Foundation::{HWND, POINT, POINTL};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL,
};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{
    CF_HDROP, CF_UNICODETEXT, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE, IDropTarget,
    IDropTarget_Impl, ReleaseStgMedium,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{CLSID_DragDropHelper, DragQueryFileW, HDROP, IDropTargetHelper};
use windows::core::{Ref, Result, implement};

pub enum Dropped {
    Paths(Vec<PathBuf>),
    Text(String),
}

#[implement(IDropTarget)]
pub struct DropTarget {
    hwnd: HWND,
    helper: Option<IDropTargetHelper>,
    accepted: Cell<bool>,
    on_drop: Box<dyn Fn(Dropped)>,
}

impl DropTarget {
    pub fn create(hwnd: HWND, on_drop: Box<dyn Fn(Dropped)>) -> IDropTarget {
        // SAFETY: standard in-proc COM activation; failure only loses the drag image.
        let helper =
            unsafe { CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER) }.ok();
        Self {
            hwnd,
            helper,
            accepted: Cell::new(false),
            on_drop,
        }
        .into()
    }
}

fn format(cf: u16) -> FORMATETC {
    FORMATETC {
        cfFormat: cf,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

fn has(data: &IDataObject, cf: u16) -> bool {
    // SAFETY: query on a live data object.
    unsafe { data.QueryGetData(&format(cf)) }.is_ok()
}

fn effect(accepted: bool) -> DROPEFFECT {
    if accepted {
        DROPEFFECT_COPY
    } else {
        DROPEFFECT_NONE
    }
}

fn read(data: &IDataObject) -> Option<Dropped> {
    if has(data, CF_HDROP.0) {
        // SAFETY: GetData returns a medium we own and release; the HGLOBAL is an HDROP.
        unsafe {
            let mut medium = data.GetData(&format(CF_HDROP.0)).ok()?;
            let hdrop = HDROP(medium.u.hGlobal.0);
            let count = DragQueryFileW(hdrop, u32::MAX, None);
            let mut paths = Vec::with_capacity(count as usize);
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, None) as usize;
                let mut buf = vec![0u16; len + 1];
                let got = DragQueryFileW(hdrop, i, Some(&mut buf)) as usize;
                paths.push(PathBuf::from(String::from_utf16_lossy(&buf[..got])));
            }
            ReleaseStgMedium(&mut medium);
            return Some(Dropped::Paths(paths));
        }
    }
    if has(data, CF_UNICODETEXT.0) {
        // SAFETY: as above; text is read under GlobalLock bounded by GlobalSize.
        unsafe {
            let mut medium = data.GetData(&format(CF_UNICODETEXT.0)).ok()?;
            let global = medium.u.hGlobal;
            let ptr = GlobalLock(global) as *const u16;
            let text = if ptr.is_null() {
                None
            } else {
                let max = GlobalSize(global) / 2;
                let units = std::slice::from_raw_parts(ptr, max);
                let len = units.iter().position(|&u| u == 0).unwrap_or(max);
                Some(String::from_utf16_lossy(&units[..len]))
            };
            let _ = GlobalUnlock(global);
            ReleaseStgMedium(&mut medium);
            return text.map(Dropped::Text);
        }
    }
    None
}

impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect_out: *mut DROPEFFECT,
    ) -> Result<()> {
        let accepted = data
            .as_ref()
            .is_some_and(|d| has(d, CF_HDROP.0) || has(d, CF_UNICODETEXT.0));
        self.accepted.set(accepted);
        let eff = effect(accepted);
        // SAFETY: OLE passes a valid out-pointer.
        unsafe { *effect_out = eff };
        if let (Some(helper), Some(data)) = (&self.helper, data.as_ref()) {
            let p = POINT { x: pt.x, y: pt.y };
            // SAFETY: forwarding to the shell helper with live arguments.
            let _ = unsafe { helper.DragEnter(self.hwnd, data, &p, eff) };
        }
        Ok(())
    }

    fn DragOver(
        &self,
        _keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect_out: *mut DROPEFFECT,
    ) -> Result<()> {
        let eff = effect(self.accepted.get());
        // SAFETY: OLE passes a valid out-pointer.
        unsafe { *effect_out = eff };
        if let Some(helper) = &self.helper {
            let p = POINT { x: pt.x, y: pt.y };
            // SAFETY: see DragEnter.
            let _ = unsafe { helper.DragOver(&p, eff) };
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        if let Some(helper) = &self.helper {
            // SAFETY: see DragEnter.
            let _ = unsafe { helper.DragLeave() };
        }
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect_out: *mut DROPEFFECT,
    ) -> Result<()> {
        let eff = effect(self.accepted.get());
        // SAFETY: OLE passes a valid out-pointer.
        unsafe { *effect_out = eff };
        if let Some(data) = data.as_ref() {
            if let Some(helper) = &self.helper {
                let p = POINT { x: pt.x, y: pt.y };
                // SAFETY: see DragEnter.
                let _ = unsafe { helper.Drop(data, &p, eff) };
            }
            if let Some(dropped) = read(data) {
                (self.on_drop)(dropped);
            }
        }
        Ok(())
    }
}

/// Paths as shell arguments for cmd and PowerShell, by the core's Windows rule.
/// ponytail: a pane running WSL or ssh gets Windows quoting too: the frontend cannot tell
/// what runs inside the pane (see issue #16); the core's POSIX rule is for those.
pub fn paths_as_text(paths: &[PathBuf]) -> String {
    let paths: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
    kukka_core::shell_quote::quote_paths_windows(paths.iter().map(String::as_str))
}
