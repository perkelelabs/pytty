//! UI Automation for screen readers (Narrator, NVDA, JAWS): the window answers
//! `WM_GETOBJECT` with a Document element exposing the Text pattern over the focused pane's
//! visible grid, as Windows Terminal's TermControl does.
//!
//! The core does the terminal side (`Session::accessibility_text`: rows, cursor and
//! selection in UTF-16 offsets; `select`; `content_generation`); text-unit arithmetic is in
//! `crate::a11y_model` (unit-tested). Providers are not agile: UIA calls them on the UI
//! thread through COM, which is where the window lives.

use std::cell::Cell;
use std::rc::{Rc, Weak};

use kukka_core::{CellPoint, PaneId};
use windows::Win32::Foundation::{
    E_FAIL, E_INVALIDARG, E_NOTIMPL, HWND, VARIANT_FALSE, VARIANT_TRUE,
};
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayPutElement};
use windows::Win32::System::Variant::{
    VARENUM, VARIANT, VT_BOOL, VT_BSTR, VT_I4, VT_R8, VT_UNKNOWN,
};
use windows::Win32::UI::Accessibility::*;
use windows::core::{BOOL, BSTR, IUnknown, IUnknownImpl, Interface, Ref, Result, implement};

use super::window::Window;
use crate::a11y_model::{Text, Unit};

/// The root element: the terminal of the focused pane.
#[implement(IRawElementProviderSimple, ITextProvider, Agile = false)]
pub struct TerminalProvider {
    hwnd: HWND,
    window: Weak<Window>,
}

impl TerminalProvider {
    pub fn create(hwnd: HWND, window: &Rc<Window>) -> IRawElementProviderSimple {
        Self {
            hwnd,
            window: Rc::downgrade(window),
        }
        .into()
    }
}

/// The focused pane's text as UIA sees it.
struct Snapshot {
    pane: PaneId,
    units: Vec<u16>,
    line_starts: Vec<usize>,
    cursor: Option<usize>,
    selection: Option<std::ops::Range<usize>>,
}

impl Snapshot {
    fn text(&self) -> Text<'_> {
        Text {
            units: &self.units,
            line_starts: &self.line_starts,
        }
    }
}

fn snapshot(window: &Weak<Window>) -> Result<Snapshot> {
    let window = window
        .upgrade()
        .ok_or_else(|| windows::core::Error::from_hresult(E_FAIL))?;
    let (pane, text) = window
        .accessibility_text()
        .ok_or_else(|| windows::core::Error::from_hresult(E_FAIL))?;
    Ok(Snapshot {
        pane,
        units: text.text.encode_utf16().collect(),
        line_starts: text.line_starts_utf16,
        cursor: text.cursor_utf16,
        selection: text.selection_utf16,
    })
}

fn variant_i32(v: i32) -> VARIANT {
    let mut var = VARIANT::default();
    // SAFETY: writing the active union member together with its tag.
    unsafe {
        let inner = &mut *var.Anonymous.Anonymous;
        inner.vt = VT_I4;
        inner.Anonymous.lVal = v;
    }
    var
}

fn variant_bool(v: bool) -> VARIANT {
    let mut var = VARIANT::default();
    // SAFETY: as above.
    unsafe {
        let inner = &mut *var.Anonymous.Anonymous;
        inner.vt = VT_BOOL;
        inner.Anonymous.boolVal = if v { VARIANT_TRUE } else { VARIANT_FALSE };
    }
    var
}

fn variant_str(v: &str) -> VARIANT {
    let mut var = VARIANT::default();
    // SAFETY: as above; the BSTR is owned by the VARIANT from here on.
    unsafe {
        let inner = &mut *var.Anonymous.Anonymous;
        inner.vt = VT_BSTR;
        inner.Anonymous.bstrVal = std::mem::ManuallyDrop::new(BSTR::from(v));
    }
    var
}

fn variant_unknown(v: IUnknown) -> VARIANT {
    let mut var = VARIANT::default();
    // SAFETY: as above; the reference is owned by the VARIANT from here on.
    unsafe {
        let inner = &mut *var.Anonymous.Anonymous;
        inner.vt = VT_UNKNOWN;
        inner.Anonymous.punkVal = std::mem::ManuallyDrop::new(Some(v));
    }
    var
}

/// A SAFEARRAY of COM pointers (UIA takes ownership).
fn unknown_array(items: &[IUnknown]) -> Result<*mut SAFEARRAY> {
    // SAFETY: a fresh vector; SafeArrayPutElement AddRefs each interface.
    unsafe {
        let array = SafeArrayCreateVector(VT_UNKNOWN, 0, items.len() as u32);
        if array.is_null() {
            return Err(windows::core::Error::from_hresult(E_FAIL));
        }
        for (i, item) in items.iter().enumerate() {
            let index = i as i32;
            SafeArrayPutElement(array, &index, item.as_raw())?;
        }
        Ok(array)
    }
}

fn double_array(values: &[f64]) -> Result<*mut SAFEARRAY> {
    // SAFETY: a fresh vector of doubles.
    unsafe {
        let array = SafeArrayCreateVector(VARENUM(VT_R8.0), 0, values.len() as u32);
        if array.is_null() {
            return Err(windows::core::Error::from_hresult(E_FAIL));
        }
        for (i, value) in values.iter().enumerate() {
            let index = i as i32;
            SafeArrayPutElement(array, &index, (value as *const f64).cast())?;
        }
        Ok(array)
    }
}

impl IRawElementProviderSimple_Impl for TerminalProvider_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider | ProviderOptions_UseComThreading)
    }

    fn GetPatternProvider(&self, pattern: UIA_PATTERN_ID) -> Result<IUnknown> {
        if pattern == UIA_TextPatternId {
            return self.to_interface::<ITextProvider>().cast();
        }
        Err(windows::core::Error::empty())
    }

    fn GetPropertyValue(&self, property: UIA_PROPERTY_ID) -> Result<VARIANT> {
        // (UIA ids are constants of newtype structs: compared, not matched.)
        Ok(if property == UIA_ControlTypePropertyId {
            variant_i32(UIA_DocumentControlTypeId.0)
        } else if property == UIA_NamePropertyId {
            variant_str("Terminal")
        } else if property == UIA_AutomationIdPropertyId {
            variant_str("KukkaTerminal")
        } else if property == UIA_IsKeyboardFocusablePropertyId
            || property == UIA_IsTextPatternAvailablePropertyId
        {
            variant_bool(true)
        } else if property == UIA_HasKeyboardFocusPropertyId {
            // SAFETY: plain query.
            let focus = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetFocus() };
            variant_bool(focus == self.hwnd)
        } else {
            VARIANT::default()
        })
    }

    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        // SAFETY: our own window.
        unsafe { UiaHostProviderFromHwnd(self.hwnd) }
    }
}

impl TerminalProvider_Impl {
    fn range(&self, start: usize, end: usize) -> ITextRangeProvider {
        TextRange {
            window: self.window.clone(),
            owner: self.to_interface(),
            start: Cell::new(start),
            end: Cell::new(end.max(start)),
        }
        .into()
    }
}

impl ITextProvider_Impl for TerminalProvider_Impl {
    fn GetSelection(&self) -> Result<*mut SAFEARRAY> {
        let snap = snapshot(&self.window)?;
        // No selection: the caret as a degenerate range (what screen readers track).
        let range = match (&snap.selection, snap.cursor) {
            (Some(sel), _) => self.range(sel.start, sel.end),
            (None, Some(cursor)) => self.range(cursor, cursor),
            (None, None) => return unknown_array(&[]),
        };
        unknown_array(&[range.cast()?])
    }

    fn GetVisibleRanges(&self) -> Result<*mut SAFEARRAY> {
        let snap = snapshot(&self.window)?;
        unknown_array(&[self.range(0, snap.units.len()).cast()?])
    }

    fn RangeFromChild(&self, _child: Ref<IRawElementProviderSimple>) -> Result<ITextRangeProvider> {
        Err(windows::core::Error::from_hresult(E_INVALIDARG))
    }

    fn RangeFromPoint(&self, point: &UiaPoint) -> Result<ITextRangeProvider> {
        let snap = snapshot(&self.window)?;
        let window = self
            .window
            .upgrade()
            .ok_or_else(|| windows::core::Error::from_hresult(E_FAIL))?;
        let cell = window.accessibility_cell_at(snap.pane, point.x, point.y);
        let pos = cell.map_or(0, |c| {
            let start = snap
                .line_starts
                .get(usize::from(c.row))
                .copied()
                .unwrap_or(snap.units.len());
            let end = snap
                .line_starts
                .get(usize::from(c.row) + 1)
                .copied()
                .unwrap_or(snap.units.len());
            (start + usize::from(c.col)).min(end)
        });
        Ok(self.range(pos, pos))
    }

    fn DocumentRange(&self) -> Result<ITextRangeProvider> {
        let snap = snapshot(&self.window)?;
        Ok(self.range(0, snap.units.len()))
    }

    fn SupportedTextSelection(&self) -> Result<SupportedTextSelection> {
        Ok(SupportedTextSelection_Single)
    }
}

#[implement(ITextRangeProvider, Agile = false)]
struct TextRange {
    window: Weak<Window>,
    owner: IRawElementProviderSimple,
    /// UTF-16 offsets into the accessibility text, `start <= end`.
    start: Cell<usize>,
    end: Cell<usize>,
}

fn unit_of(unit: TextUnit) -> Unit {
    if unit == TextUnit_Character {
        Unit::Character
    } else if unit == TextUnit_Format || unit == TextUnit_Word {
        Unit::Word
    } else if unit == TextUnit_Line || unit == TextUnit_Paragraph {
        Unit::Line
    } else {
        Unit::Document
    }
}

fn other(range: Ref<ITextRangeProvider>) -> Result<(usize, usize)> {
    let range = range.ok()?;
    // SAFETY: every text range UIA hands back to us was created here.
    let inner: &TextRange = unsafe { windows::core::AsImpl::as_impl(range) };
    Ok((inner.start.get(), inner.end.get()))
}

impl TextRange_Impl {
    fn endpoint(&self, endpoint: TextPatternRangeEndpoint) -> usize {
        if endpoint == TextPatternRangeEndpoint_Start {
            self.start.get()
        } else {
            self.end.get()
        }
    }

    fn set_endpoint(&self, endpoint: TextPatternRangeEndpoint, pos: usize) {
        if endpoint == TextPatternRangeEndpoint_Start {
            self.start.set(pos);
            if self.end.get() < pos {
                self.end.set(pos);
            }
        } else {
            self.end.set(pos);
            if self.start.get() > pos {
                self.start.set(pos);
            }
        }
    }

    fn clamp(&self, len: usize) {
        self.start.set(self.start.get().min(len));
        self.end.set(self.end.get().min(len).max(self.start.get()));
    }

    fn copy(&self, start: usize, end: usize) -> ITextRangeProvider {
        TextRange {
            window: self.window.clone(),
            owner: self.owner.clone(),
            start: Cell::new(start),
            end: Cell::new(end),
        }
        .into()
    }
}

impl ITextRangeProvider_Impl for TextRange_Impl {
    fn Clone(&self) -> Result<ITextRangeProvider> {
        Ok(self.copy(self.start.get(), self.end.get()))
    }

    fn Compare(&self, range: Ref<ITextRangeProvider>) -> Result<BOOL> {
        let (start, end) = other(range)?;
        Ok(BOOL::from(
            start == self.start.get() && end == self.end.get(),
        ))
    }

    fn CompareEndpoints(
        &self,
        endpoint: TextPatternRangeEndpoint,
        target: Ref<ITextRangeProvider>,
        target_endpoint: TextPatternRangeEndpoint,
    ) -> Result<i32> {
        let (start, end) = other(target)?;
        let theirs = if target_endpoint == TextPatternRangeEndpoint_Start {
            start
        } else {
            end
        };
        Ok(self.endpoint(endpoint) as i32 - theirs as i32)
    }

    fn ExpandToEnclosingUnit(&self, unit: TextUnit) -> Result<()> {
        let snap = snapshot(&self.window)?;
        self.clamp(snap.units.len());
        let (start, end) = snap.text().enclosing(self.start.get(), unit_of(unit));
        self.start.set(start);
        self.end.set(end);
        Ok(())
    }

    fn FindAttribute(
        &self,
        _attribute: UIA_TEXTATTRIBUTE_ID,
        _value: &VARIANT,
        _backward: BOOL,
    ) -> Result<ITextRangeProvider> {
        // No attribute runs are exposed: "not found" is a null range.
        Err(windows::core::Error::empty())
    }

    fn FindText(
        &self,
        text: &BSTR,
        backward: BOOL,
        ignore_case: BOOL,
    ) -> Result<ITextRangeProvider> {
        let snap = snapshot(&self.window)?;
        self.clamp(snap.units.len());
        let haystack = String::from_utf16_lossy(&snap.units[self.start.get()..self.end.get()]);
        let needle = text.to_string();
        let (haystack, needle) = if ignore_case.as_bool() {
            (haystack.to_lowercase(), needle.to_lowercase())
        } else {
            (haystack, needle)
        };
        let found = if backward.as_bool() {
            haystack.rfind(&needle)
        } else {
            haystack.find(&needle)
        };
        let Some(byte) = found else {
            return Err(windows::core::Error::empty());
        };
        let start = self.start.get() + haystack[..byte].encode_utf16().count();
        Ok(self.copy(start, start + needle.encode_utf16().count()))
    }

    fn GetAttributeValue(&self, _attribute: UIA_TEXTATTRIBUTE_ID) -> Result<VARIANT> {
        // SAFETY: the documented "not supported" sentinel.
        Ok(variant_unknown(unsafe {
            UiaGetReservedNotSupportedValue()?
        }))
    }

    fn GetBoundingRectangles(&self) -> Result<*mut SAFEARRAY> {
        let snap = snapshot(&self.window)?;
        let window = self
            .window
            .upgrade()
            .ok_or_else(|| windows::core::Error::from_hresult(E_FAIL))?;
        let Some(geometry) = window.accessibility_geometry(snap.pane) else {
            return double_array(&[]);
        };
        self.clamp(snap.units.len());
        let text = snap.text();
        let (start, end) = (self.start.get(), self.end.get());
        let mut rects = Vec::new();
        let (first_row, _) = text.row_col(start);
        let (last_row, _) = text.row_col(end.saturating_sub(1).max(start));
        for row in first_row..=last_row {
            let row_start = snap.line_starts.get(row).copied().unwrap_or(0);
            let row_end = snap
                .line_starts
                .get(row + 1)
                .copied()
                .unwrap_or(snap.units.len());
            let (a, b) = (start.max(row_start), end.min(row_end));
            if a > b {
                continue;
            }
            let (col_a, col_b) = (a - row_start, (b - row_start).max(a - row_start + 1));
            rects.extend_from_slice(&[
                geometry.x + col_a as f64 * geometry.cell_w,
                geometry.y + row as f64 * geometry.cell_h,
                (col_b - col_a) as f64 * geometry.cell_w,
                geometry.cell_h,
            ]);
        }
        double_array(&rects)
    }

    fn GetEnclosingElement(&self) -> Result<IRawElementProviderSimple> {
        Ok(self.owner.clone())
    }

    fn GetText(&self, max: i32) -> Result<BSTR> {
        let snap = snapshot(&self.window)?;
        self.clamp(snap.units.len());
        let mut units = &snap.units[self.start.get()..self.end.get()];
        if max >= 0 {
            units = &units[..units.len().min(max as usize)];
        }
        Ok(BSTR::from_wide(units))
    }

    fn Move(&self, unit: TextUnit, count: i32) -> Result<i32> {
        let snap = snapshot(&self.window)?;
        self.clamp(snap.units.len());
        let text = snap.text();
        let unit = unit_of(unit);
        let degenerate = self.start.get() == self.end.get();
        let from = if degenerate {
            self.start.get()
        } else {
            text.enclosing(self.start.get(), unit).0
        };
        let (pos, moved) = text.move_by(from, unit, count);
        if degenerate {
            self.start.set(pos);
            self.end.set(pos);
        } else {
            let (start, end) = text.enclosing(pos, unit);
            self.start.set(start);
            self.end.set(end);
        }
        Ok(moved)
    }

    fn MoveEndpointByUnit(
        &self,
        endpoint: TextPatternRangeEndpoint,
        unit: TextUnit,
        count: i32,
    ) -> Result<i32> {
        let snap = snapshot(&self.window)?;
        self.clamp(snap.units.len());
        let (pos, moved) = snap
            .text()
            .move_by(self.endpoint(endpoint), unit_of(unit), count);
        self.set_endpoint(endpoint, pos);
        Ok(moved)
    }

    fn MoveEndpointByRange(
        &self,
        endpoint: TextPatternRangeEndpoint,
        target: Ref<ITextRangeProvider>,
        target_endpoint: TextPatternRangeEndpoint,
    ) -> Result<()> {
        let (start, end) = other(target)?;
        let pos = if target_endpoint == TextPatternRangeEndpoint_Start {
            start
        } else {
            end
        };
        self.set_endpoint(endpoint, pos);
        Ok(())
    }

    fn Select(&self) -> Result<()> {
        let snap = snapshot(&self.window)?;
        self.clamp(snap.units.len());
        let window = self
            .window
            .upgrade()
            .ok_or_else(|| windows::core::Error::from_hresult(E_FAIL))?;
        let text = snap.text();
        let to_cell = |pos: usize| {
            let (row, col) = text.row_col(pos);
            CellPoint {
                col: col as u16,
                row: row as u16,
            }
        };
        let (start, end) = (self.start.get(), self.end.get());
        let range = (start < end).then(|| (to_cell(start), to_cell(end - 1)));
        window.accessibility_select(snap.pane, range);
        Ok(())
    }

    fn AddToSelection(&self) -> Result<()> {
        Err(windows::core::Error::from_hresult(E_NOTIMPL))
    }

    fn RemoveFromSelection(&self) -> Result<()> {
        Err(windows::core::Error::from_hresult(E_NOTIMPL))
    }

    fn ScrollIntoView(&self, _align_to_top: BOOL) -> Result<()> {
        // The ranges only cover the viewport, which is always in view.
        Ok(())
    }

    fn GetChildren(&self) -> Result<*mut SAFEARRAY> {
        unknown_array(&[])
    }
}

/// Where a pane's grid is on screen, for bounding rectangles.
pub struct Geometry {
    pub x: f64,
    pub y: f64,
    pub cell_w: f64,
    pub cell_h: f64,
}

/// Tell screen readers the visible text or the caret changed (cheap when nobody listens).
pub fn raise_text_changed(provider: &IRawElementProviderSimple, caret_only: bool) {
    // SAFETY: plain query, then events from our own provider.
    unsafe {
        if !UiaClientsAreListening().as_bool() {
            return;
        }
        if !caret_only {
            let _ = UiaRaiseAutomationEvent(provider, UIA_Text_TextChangedEventId);
        }
        let _ = UiaRaiseAutomationEvent(provider, UIA_Text_TextSelectionChangedEventId);
    }
}
