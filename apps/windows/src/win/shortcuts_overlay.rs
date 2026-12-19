//! Keybindings reference overlay (`show_shortcuts_overlay`, `prefix+?`): an owned Win32
//! popup sized to 80% of the monitor work area, centred, showing active bindings grouped by
//! menu (`Workspace::shortcuts_overlay`) in 3 to 4 balanced side-by-side columns with
//! vertical scrolling and live search (`/` focuses the search field; Escape or focus loss
//! closes the popup).

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use pytty_core::{
    ShortcutOverlayGroup, filter_shortcuts_overlay, layout_overlay_columns, overlay_column_count,
};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    Arc, BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreatePen,
    CreateSolidBrush, DEFAULT_CHARSET, DT_CALCRECT, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT,
    DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawTextW, EndPaint, ExcludeClipRect,
    FW_NORMAL, FW_SEMIBOLD, FillRect, GetMonitorInfoW, GetStockObject, HBRUSH, HDC, HFONT,
    IntersectClipRect, InvalidateRect, LineTo, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromWindow, MoveToEx, NULL_PEN, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, RoundRect,
    SelectObject, SetBkColor, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::UI::Controls::EM_SETCUEBANNER;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_NEXT, VK_PRIOR, VK_SPACE, VK_UP,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use super::util::{hiword, loword, wide};
use super::window::Window;

pub const CLASS_NAME: PCWSTR = w!("PyTTYShortcutsOverlay");

const ID_SEARCH: u16 = 1;
const ID_PREFIX_ONLY: u16 = 2;
const WM_APP_OVERLAY_CLOSE: u32 = WM_APP + 30;
const WM_APP_OVERLAY_SCROLL: u32 = WM_APP + 31;
const WM_APP_OVERLAY_FOCUS_SEARCH: u32 = WM_APP + 32;

const OVERLAY_FRACTION: f32 = 0.80;
const HEADER_H_DIP: f32 = 48.0;
const PAD_X_DIP: f32 = 18.0;
const PAD_Y_DIP: f32 = 14.0;
const COL_GAP_DIP: f32 = 18.0;
const GROUP_GAP_DIP: f32 = 14.0;
const HEADING_H_DIP: f32 = 22.0;
const LINE_H_DIP: f32 = 22.0;
const SCROLL_STEP_DIP: f32 = 48.0;
const SEARCH_H_DIP: f32 = 24.0;

struct Gdi {
    title: HFONT,
    heading: HFONT,
    body: HFONT,
    mono: HFONT,
    bg: HBRUSH,
    search_bg: HBRUSH,
    divider: HBRUSH,
    heading_rule: HBRUSH,
    pill: HBRUSH,
    seq_pill: HBRUSH,
}

impl Drop for Gdi {
    fn drop(&mut self) {
        // SAFETY: handles created by this struct and no longer selected into any DC.
        unsafe {
            let _ = DeleteObject(self.title.into());
            let _ = DeleteObject(self.heading.into());
            let _ = DeleteObject(self.body.into());
            let _ = DeleteObject(self.mono.into());
            let _ = DeleteObject(self.bg.into());
            let _ = DeleteObject(self.search_bg.into());
            let _ = DeleteObject(self.divider.into());
            let _ = DeleteObject(self.heading_rule.into());
            let _ = DeleteObject(self.pill.into());
            let _ = DeleteObject(self.seq_pill.into());
        }
    }
}

pub struct ShortcutsOverlay {
    hwnd: HWND,
    search: HWND,
    prefix_check: HWND,
    owner: Weak<Window>,
    all_groups: RefCell<Vec<ShortcutOverlayGroup>>,
    groups: RefCell<Vec<ShortcutOverlayGroup>>,
    columns: RefCell<Vec<Vec<usize>>>,
    col_count: Cell<usize>,
    prefix: RefCell<Option<String>>,
    prefix_only: Cell<bool>,
    dark: Cell<bool>,
    dpi: Cell<u32>,
    scroll_y: Cell<i32>,
    content_height: Cell<i32>,
    search_frame: Cell<RECT>,
    check_left: Cell<i32>,
    gdi: RefCell<Option<Gdi>>,
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16))
}

impl ShortcutsOverlay {
    pub fn register_class(hinstance: HINSTANCE) -> windows::core::Result<()> {
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance,
            // SAFETY: loading a system cursor.
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        // SAFETY: valid class description with a static name.
        if unsafe { RegisterClassExW(&class) } == 0 {
            return Err(windows::core::Error::from_thread());
        }
        Ok(())
    }

    pub fn create(hinstance: HINSTANCE, owner: &Rc<Window>) -> windows::core::Result<Rc<Self>> {
        // SAFETY: an owned popup window with a child search edit control.
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                CLASS_NAME,
                w!("Shortcuts Overlay"),
                WS_POPUP | WS_CLIPCHILDREN | WS_BORDER | WS_VSCROLL,
                0,
                0,
                0,
                0,
                Some(owner.hwnd()),
                None,
                Some(hinstance),
                None,
            )?;
            let search = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                PCWSTR::null(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                0,
                0,
                0,
                0,
                Some(hwnd),
                Some(HMENU(usize::from(ID_SEARCH) as _)),
                Some(hinstance),
                None,
            )?;
            let prefix_check = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("BUTTON"),
                w!("Prefix only"),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
                0,
                0,
                0,
                0,
                Some(hwnd),
                Some(HMENU(usize::from(ID_PREFIX_ONLY) as _)),
                Some(hinstance),
                None,
            )?;
            let _ = SetWindowSubclass(prefix_check, Some(check_subclass), 1, hwnd.0 as usize);
            let _ = SetWindowSubclass(search, Some(search_subclass), 1, hwnd.0 as usize);
            let cue = wide("Search (/)");
            let _ = SendMessageW(
                search,
                EM_SETCUEBANNER,
                Some(WPARAM(1)),
                Some(LPARAM(cue.as_ptr() as isize)),
            );
            let overlay = Rc::new(Self {
                hwnd,
                search,
                prefix_check,
                owner: Rc::downgrade(owner),
                all_groups: RefCell::new(Vec::new()),
                groups: RefCell::new(Vec::new()),
                columns: RefCell::new(Vec::new()),
                col_count: Cell::new(3),
                prefix: RefCell::new(None),
                prefix_only: Cell::new(false),
                dark: Cell::new(false),
                dpi: Cell::new(96),
                scroll_y: Cell::new(0),
                content_height: Cell::new(0),
                search_frame: Cell::new(RECT::default()),
                check_left: Cell::new(0),
                gdi: RefCell::new(None),
            });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::into_raw(overlay.clone()) as isize);
            let corners: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&corners as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
                size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
            );
            Ok(overlay)
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn is_open(&self) -> bool {
        // SAFETY: plain query.
        unsafe { IsWindowVisible(self.hwnd) }.as_bool()
    }

    fn px(&self, dip: f32) -> i32 {
        (dip * self.dpi.get() as f32 / 96.0).round() as i32
    }

    pub fn open(
        &self,
        groups: Vec<ShortcutOverlayGroup>,
        prefix: Option<String>,
        owner_hwnd: HWND,
        dark: bool,
        dpi: u32,
    ) {
        if self.is_open() {
            self.close();
            return;
        }
        let dpi = dpi.max(96);
        self.apply_theme(dark, dpi);

        let area = monitor_work_area(owner_hwnd);
        let work_w = (area.right - area.left).max(480);
        let work_h = (area.bottom - area.top).max(320);
        let w = ((work_w as f32 * OVERLAY_FRACTION).round() as i32)
            .clamp(work_w.min(480), work_w.saturating_sub(32).max(480));
        let h = ((work_h as f32 * OVERLAY_FRACTION).round() as i32)
            .clamp(work_h.min(320), work_h.saturating_sub(32).max(320));
        let x = area.left + (work_w - w) / 2;
        let y = area.top + (work_h - h) / 2;

        let width_dip = (w as f32 * 96.0 / dpi as f32).round().max(1.0) as u32;
        let col_count = overlay_column_count(width_dip);
        self.col_count.set(col_count);

        *self.all_groups.borrow_mut() = groups;
        let has_prefix = prefix.is_some();
        *self.prefix.borrow_mut() = prefix;
        self.prefix_only.set(false);
        // SAFETY: resetting our own search and checkbox controls before showing.
        unsafe {
            let _ = SetWindowTextW(self.search, w!(""));
            let _ = SendMessageW(self.prefix_check, BM_SETCHECK, Some(WPARAM(0)), None);
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(
                self.prefix_check,
                has_prefix,
            );
        }
        self.apply_filter("");

        // SAFETY: positioning and showing our own popup window.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOP),
                x,
                y,
                w,
                h,
                SWP_SHOWWINDOW | SWP_NOOWNERZORDER,
            );
            self.layout_search();
            self.update_scrollbar();
            let _ = SetFocus(Some(self.hwnd));
            let _ = InvalidateRect(Some(self.hwnd), None, true);
        }
    }

    pub fn close(&self) {
        if !self.is_open() {
            return;
        }
        // SAFETY: hiding our own popup and restoring focus to the owner.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            if let Some(owner) = self.owner.upgrade() {
                let _ = SetFocus(Some(owner.hwnd()));
            }
        }
    }

    fn apply_filter(&self, query: &str) {
        let prefix_owned = self
            .prefix_only
            .get()
            .then(|| self.prefix.borrow().clone().unwrap_or_default());
        let filtered =
            filter_shortcuts_overlay(&self.all_groups.borrow(), query, prefix_owned.as_deref());
        let columns = layout_overlay_columns(&filtered, self.col_count.get());
        *self.groups.borrow_mut() = filtered;
        *self.columns.borrow_mut() = columns;
        self.scroll_y.set(0);
        self.content_height.set(self.measure_content_height());
    }

    fn search_text(&self) -> String {
        // SAFETY: querying text from our own child EDIT control.
        unsafe {
            let len = GetWindowTextLengthW(self.search);
            if len <= 0 {
                return String::new();
            }
            let mut buf = vec![0u16; len as usize + 1];
            let got = GetWindowTextW(self.search, &mut buf) as usize;
            String::from_utf16_lossy(&buf[..got])
        }
    }

    /// Positions the search box so its left edge aligns with the left edge of column 3.
    fn layout_search(&self) {
        let mut client = RECT::default();
        // SAFETY: plain client rect query on our own window.
        let _ = unsafe { GetClientRect(self.hwnd, &mut client) };
        let col_count = self.col_count.get().max(1) as i32;
        let pad_x = self.px(PAD_X_DIP);
        let col_gap = self.px(COL_GAP_DIP);
        let avail_w = (client.right - client.left - pad_x * 2).max(1);
        let col_w = ((avail_w - col_gap * (col_count - 1)) / col_count).max(80);
        let target_col = 2.min(col_count - 1);
        let frame_left = pad_x + target_col * (col_w + col_gap);
        let frame_right = (client.right - pad_x).max(frame_left + self.px(120.0));
        let header_h = self.px(HEADER_H_DIP);
        let box_h = self.px(SEARCH_H_DIP);
        let frame_top = (header_h - box_h) / 2;
        let frame = RECT {
            left: frame_left,
            top: frame_top,
            right: frame_right,
            bottom: frame_top + box_h,
        };
        self.search_frame.set(frame);

        let icon_area = self.px(26.0);
        let edit_h = self.px(18.0);
        let edit_top = frame.top + (box_h - edit_h) / 2;
        let check_w = self.px(92.0);
        let check_h = self.px(22.0);
        let check_left = (frame.left - col_gap - check_w).max(pad_x);
        let check_top = (header_h - check_h) / 2;
        self.check_left.set(check_left);
        // SAFETY: positioning our own child controls in the header.
        unsafe {
            let _ = MoveWindow(
                self.prefix_check,
                check_left,
                check_top,
                check_w,
                check_h,
                true,
            );
            let _ = MoveWindow(
                self.search,
                frame.left + icon_area,
                edit_top,
                (frame.right - frame.left - icon_area - self.px(8.0)).max(24),
                edit_h,
                true,
            );
        }
    }

    fn apply_theme(&self, dark: bool, dpi: u32) {
        if self.gdi.borrow().is_some() && self.dark.get() == dark && self.dpi.get() == dpi {
            return;
        }
        self.dark.set(dark);
        self.dpi.set(dpi);
        let font = |size_dip: f32, weight: i32, face: &str| -> HFONT {
            let face = wide(face);
            let mut lf = [0u16; 32];
            let n = face.len().min(lf.len());
            lf[..n].copy_from_slice(&face[..n]);
            // SAFETY: valid font creation parameters.
            unsafe {
                CreateFontW(
                    -self.px(size_dip),
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    CLEARTYPE_QUALITY,
                    0,
                    PCWSTR(lf.as_ptr()),
                )
            }
        };
        let (bg, search_bg, divider, heading_rule, pill, seq_pill) = if dark {
            (
                rgb(32, 32, 36),
                rgb(46, 46, 54),
                rgb(58, 58, 66),
                rgb(64, 96, 134),
                rgb(52, 52, 60),
                rgb(36, 62, 92),
            )
        } else {
            (
                rgb(249, 249, 251),
                rgb(236, 236, 242),
                rgb(220, 220, 226),
                rgb(156, 192, 232),
                rgb(232, 232, 238),
                rgb(214, 230, 248),
            )
        };
        // SAFETY: creating solid GDI brushes and setting DWM dark mode attribute.
        let gdi = unsafe {
            let dark_val: i32 = i32::from(dark);
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&dark_val as *const i32).cast(),
                size_of::<i32>() as u32,
            );
            let body = font(12.0, FW_NORMAL.0 as i32, "Segoe UI");
            let _ = SendMessageW(
                self.search,
                WM_SETFONT,
                Some(WPARAM(body.0 as usize)),
                Some(LPARAM(1)),
            );
            let _ = SendMessageW(
                self.prefix_check,
                WM_SETFONT,
                Some(WPARAM(body.0 as usize)),
                Some(LPARAM(1)),
            );
            Gdi {
                title: font(15.0, FW_SEMIBOLD.0 as i32, "Segoe UI"),
                heading: font(11.0, FW_SEMIBOLD.0 as i32, "Segoe UI"),
                body,
                mono: font(10.5, FW_NORMAL.0 as i32, "Consolas"),
                bg: CreateSolidBrush(bg),
                search_bg: CreateSolidBrush(search_bg),
                divider: CreateSolidBrush(divider),
                heading_rule: CreateSolidBrush(heading_rule),
                pill: CreateSolidBrush(pill),
                seq_pill: CreateSolidBrush(seq_pill),
            }
        };
        *self.gdi.borrow_mut() = Some(gdi);
    }

    fn item_height(&self, item: &pytty_core::ShortcutOverlayItem) -> i32 {
        let lines = (item.chords.len() + item.sequences.len()).max(1) as i32;
        lines * self.px(LINE_H_DIP) + self.px(4.0)
    }

    fn measure_content_height(&self) -> i32 {
        let groups = self.groups.borrow();
        let columns = self.columns.borrow();
        let heading_h = self.px(HEADING_H_DIP) + self.px(6.0);
        let group_gap = self.px(GROUP_GAP_DIP);
        let mut tallest = 0;
        for col in columns.iter() {
            let mut h = self.px(PAD_Y_DIP) * 2;
            for (g_pos, &idx) in col.iter().enumerate() {
                if g_pos > 0 {
                    h += group_gap;
                }
                h += heading_h;
                for item in &groups[idx].items {
                    h += self.item_height(item);
                }
            }
            tallest = tallest.max(h);
        }
        tallest
    }

    fn body_height(&self) -> i32 {
        let mut rect = RECT::default();
        // SAFETY: plain client rect query on our own window.
        let _ = unsafe { GetClientRect(self.hwnd, &mut rect) };
        (rect.bottom - rect.top - self.px(HEADER_H_DIP)).max(1)
    }

    fn max_scroll(&self) -> i32 {
        (self.content_height.get() - self.body_height()).max(0)
    }

    fn update_scrollbar(&self) {
        let page = self.body_height().max(1) as u32;
        let max = self.content_height.get().max(1) - 1;
        let pos = self.scroll_y.get().clamp(0, self.max_scroll());
        self.scroll_y.set(pos);
        let si = SCROLLINFO {
            cbSize: size_of::<SCROLLINFO>() as u32,
            fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
            nMin: 0,
            nMax: max.max(0),
            nPage: page,
            nPos: pos,
            nTrackPos: 0,
        };
        // SAFETY: valid SCROLLINFO for our own window.
        unsafe {
            windows::Win32::UI::Controls::SetScrollInfo(self.hwnd, SB_VERT, &si, true);
        }
    }

    fn set_scroll(&self, next: i32) {
        let clamped = next.clamp(0, self.max_scroll());
        if clamped != self.scroll_y.get() {
            self.scroll_y.set(clamped);
            self.update_scrollbar();
            // SAFETY: invalidate our own window to repaint at new scroll offset.
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
        }
    }

    fn paint(&self) {
        let mut ps = PAINTSTRUCT::default();
        // SAFETY: BeginPaint/EndPaint paired on our own window.
        let hdc = unsafe { BeginPaint(self.hwnd, &mut ps) };
        let gdi_ref = self.gdi.borrow();
        let Some(gdi) = gdi_ref.as_ref() else {
            unsafe {
                let _ = EndPaint(self.hwnd, &ps);
            }
            return;
        };

        let mut client = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut client);
            FillRect(hdc, &client, gdi.bg);
            SetBkMode(hdc, TRANSPARENT);
        }

        let dark = self.dark.get();
        let fg = if dark {
            rgb(236, 236, 240)
        } else {
            rgb(28, 28, 32)
        };
        let dim = if dark {
            rgb(162, 162, 174)
        } else {
            rgb(104, 104, 118)
        };
        let accent = if dark {
            rgb(122, 184, 255)
        } else {
            rgb(20, 96, 188)
        };

        let header_h = self.px(HEADER_H_DIP);
        let pad_x = self.px(PAD_X_DIP);
        let sf = self.search_frame.get();
        let title_right = (self.check_left.get() - self.px(12.0)).max(pad_x + 40);

        // Header: title, subtitle, rounded search frame with magnifying glass icon, and divider.
        unsafe {
            let old_font = SelectObject(hdc, gdi.title.into());
            SetTextColor(hdc, fg);
            let mut title_rect = RECT {
                left: pad_x,
                top: self.px(8.0),
                right: title_right,
                bottom: self.px(30.0),
            };
            let mut title_text: Vec<u16> = "Shortcuts Overlay".encode_utf16().collect();
            DrawTextW(
                hdc,
                &mut title_text,
                &mut title_rect,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );

            SelectObject(hdc, gdi.body.into());
            SetTextColor(hdc, dim);
            let subtitle = match self.prefix.borrow().as_deref() {
                Some(p) => format!("Prefix: {p} \u{b7} / to search \u{b7} Esc to close"),
                None => "Prefix: Off \u{b7} / to search \u{b7} Esc to close".to_owned(),
            };
            let mut sub_rect = RECT {
                left: pad_x,
                top: self.px(30.0),
                right: title_right,
                bottom: header_h - self.px(4.0),
            };
            let mut sub_text: Vec<u16> = subtitle.encode_utf16().collect();
            DrawTextW(
                hdc,
                &mut sub_text,
                &mut sub_rect,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );

            // Search frame + magnifying glass icon aligned with column 3.
            let old_brush = SelectObject(hdc, gdi.search_bg.into());
            let old_pen = SelectObject(hdc, GetStockObject(NULL_PEN));
            let r = self.px(6.0);
            let _ = RoundRect(hdc, sf.left, sf.top, sf.right, sf.bottom, r, r);
            SelectObject(hdc, old_pen);
            SelectObject(hdc, old_brush);

            let pen = CreatePen(PS_SOLID, self.px(1.5).max(1), dim);
            let prev_pen = SelectObject(hdc, pen.into());
            let cx = sf.left + self.px(12.0);
            let cy = (sf.top + sf.bottom) / 2 - self.px(1.0);
            let rad = self.px(4.5).max(3);
            let _ = Arc(
                hdc,
                cx - rad,
                cy - rad,
                cx + rad,
                cy + rad,
                cx,
                cy - rad,
                cx,
                cy - rad,
            );
            let _ = MoveToEx(hdc, cx + rad - 1, cy + rad - 1, None);
            let _ = LineTo(hdc, cx + rad + self.px(3.5), cy + rad + self.px(3.5));
            SelectObject(hdc, prev_pen);
            let _ = DeleteObject(pen.into());

            let div = RECT {
                left: 0,
                top: header_h - 1,
                right: client.right,
                bottom: header_h,
            };
            FillRect(hdc, &div, gdi.divider);

            // Clip body below header so scrolled content never paints over the header.
            let _ = ExcludeClipRect(hdc, 0, 0, client.right, header_h);
            let _ = IntersectClipRect(hdc, 0, header_h, client.right, client.bottom);

            let groups = self.groups.borrow();
            let columns = self.columns.borrow();
            if groups.is_empty() {
                SelectObject(hdc, gdi.body.into());
                SetTextColor(hdc, dim);
                let mut empty_rect = RECT {
                    left: pad_x,
                    top: header_h,
                    right: client.right - pad_x,
                    bottom: client.bottom,
                };
                let mut empty_text: Vec<u16> = "No matching shortcuts".encode_utf16().collect();
                DrawTextW(
                    hdc,
                    &mut empty_text,
                    &mut empty_rect,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
            } else {
                let col_count = self.col_count.get().max(1) as i32;
                let col_gap = self.px(COL_GAP_DIP);
                let avail_w = (client.right - client.left - pad_x * 2).max(1);
                let col_w = ((avail_w - col_gap * (col_count - 1)) / col_count).max(80);
                let scroll = self.scroll_y.get();
                let heading_h = self.px(HEADING_H_DIP);
                let line_h = self.px(LINE_H_DIP);
                let group_gap = self.px(GROUP_GAP_DIP);

                for (col_idx, group_indices) in columns.iter().enumerate() {
                    let col_x = pad_x + col_idx as i32 * (col_w + col_gap);
                    let mut y = header_h + self.px(PAD_Y_DIP) - scroll;
                    for (g_pos, &idx) in group_indices.iter().enumerate() {
                        if g_pos > 0 {
                            y += group_gap;
                        }
                        let group = &groups[idx];
                        if y + heading_h >= header_h && y <= client.bottom {
                            SelectObject(hdc, gdi.heading.into());
                            SetTextColor(hdc, accent);
                            let mut hr = RECT {
                                left: col_x,
                                top: y,
                                right: col_x + col_w,
                                bottom: y + heading_h,
                            };
                            let mut htext: Vec<u16> =
                                group.title.to_uppercase().encode_utf16().collect();
                            DrawTextW(
                                hdc,
                                &mut htext,
                                &mut hr,
                                DT_LEFT
                                    | DT_VCENTER
                                    | DT_SINGLELINE
                                    | DT_END_ELLIPSIS
                                    | DT_NOPREFIX,
                            );
                            let rule = RECT {
                                left: col_x,
                                top: y + heading_h + 1,
                                right: col_x + col_w,
                                bottom: y + heading_h + 2,
                            };
                            FillRect(hdc, &rule, gdi.heading_rule);
                        }
                        y += heading_h + self.px(6.0);

                        for item in &group.items {
                            let row_h = self.item_height(item);
                            if y + row_h >= header_h && y <= client.bottom {
                                let bindings_w = self.draw_item_bindings(
                                    hdc,
                                    gdi,
                                    item,
                                    col_x + col_w,
                                    y,
                                    line_h,
                                    fg,
                                    accent,
                                );
                                SelectObject(hdc, gdi.body.into());
                                SetTextColor(hdc, fg);
                                let pill_h = (line_h - self.px(4.0)).max(12);
                                let mut tr = RECT {
                                    left: col_x,
                                    top: y + self.px(2.0),
                                    right: (col_x + col_w - bindings_w - self.px(8.0))
                                        .max(col_x + 24),
                                    bottom: y + self.px(2.0) + pill_h,
                                };
                                let mut ttext: Vec<u16> = item.title.encode_utf16().collect();
                                DrawTextW(
                                    hdc,
                                    &mut ttext,
                                    &mut tr,
                                    DT_LEFT
                                        | DT_VCENTER
                                        | DT_SINGLELINE
                                        | DT_END_ELLIPSIS
                                        | DT_NOPREFIX,
                                );
                            }
                            y += row_h;
                        }
                    }
                }
            }

            SelectObject(hdc, old_font);
            let _ = EndPaint(self.hwnd, &ps);
        }
    }

    /// Draws the right-aligned chord and sequence pills for `item` and returns the widest line.
    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_item_bindings(
        &self,
        hdc: HDC,
        gdi: &Gdi,
        item: &pytty_core::ShortcutOverlayItem,
        right_edge: i32,
        top: i32,
        line_h: i32,
        fg: COLORREF,
        accent: COLORREF,
    ) -> i32 {
        let mut max_w = 0;
        let mut y = top + self.px(2.0);
        let pill_pad_x = self.px(5.0);
        let pill_gap = self.px(3.0);
        let radius = self.px(4.0);
        let pill_h = (line_h - self.px(4.0)).max(12);

        let draw_pill = |text: &str, right: i32, y: i32, sequence: bool| -> i32 {
            // SAFETY: drawing into active paint HDC with our own GDI objects.
            unsafe {
                SelectObject(hdc, gdi.mono.into());
                let mut wide_text: Vec<u16> = text.encode_utf16().collect();
                let mut calc = RECT::default();
                DrawTextW(
                    hdc,
                    &mut wide_text,
                    &mut calc,
                    DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
                );
                let pill_w = (calc.right - calc.left) + pill_pad_x * 2;
                let left = right - pill_w;
                let old_brush =
                    SelectObject(hdc, if sequence { gdi.seq_pill } else { gdi.pill }.into());
                let old_pen = SelectObject(hdc, GetStockObject(NULL_PEN));
                let _ = RoundRect(hdc, left, y, right, y + pill_h, radius, radius);
                SelectObject(hdc, old_pen);
                SelectObject(hdc, old_brush);

                SetTextColor(hdc, if sequence { accent } else { fg });
                let mut text_rect = RECT {
                    left: left + pill_pad_x,
                    top: y,
                    right: right - pill_pad_x,
                    bottom: y + pill_h,
                };
                DrawTextW(
                    hdc,
                    &mut wide_text,
                    &mut text_rect,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
                pill_w
            }
        };

        for chord in &item.chords {
            let w = draw_pill(chord, right_edge, y, false);
            max_w = max_w.max(w);
            y += line_h;
        }
        for sequence in &item.sequences {
            let w = match sequence.split_once(", ") {
                Some((first, second)) => {
                    let w2 = draw_pill(second, right_edge, y, true);
                    let w1 = draw_pill(first, right_edge - w2 - pill_gap, y, true);
                    w1 + pill_gap + w2
                }
                None => draw_pill(sequence, right_edge, y, true),
            };
            max_w = max_w.max(w);
            y += line_h;
        }
        max_w
    }

    fn handle(&self, msg: u32, wp: WPARAM, _lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_PAINT => {
                self.paint();
                Some(LRESULT(0))
            }
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_CTLCOLOREDIT => {
                let hdc = HDC(wp.0 as _);
                let gdi_ref = self.gdi.borrow();
                let gdi = gdi_ref.as_ref()?;
                let (fg, bg) = if self.dark.get() {
                    (rgb(236, 236, 240), rgb(46, 46, 54))
                } else {
                    (rgb(28, 28, 32), rgb(236, 236, 242))
                };
                // SAFETY: styling our own child EDIT control's DC.
                unsafe {
                    SetTextColor(hdc, fg);
                    SetBkColor(hdc, bg);
                }
                Some(LRESULT(gdi.search_bg.0 as isize))
            }
            WM_CTLCOLORSTATIC => {
                let hdc = HDC(wp.0 as _);
                let gdi_ref = self.gdi.borrow();
                let gdi = gdi_ref.as_ref()?;
                let (fg, bg) = if self.dark.get() {
                    (rgb(236, 236, 240), rgb(32, 32, 36))
                } else {
                    (rgb(28, 28, 32), rgb(249, 249, 251))
                };
                // SAFETY: styling our own child checkbox control's DC.
                unsafe {
                    SetTextColor(hdc, fg);
                    SetBkColor(hdc, bg);
                }
                Some(LRESULT(gdi.bg.0 as isize))
            }
            WM_COMMAND => {
                let (id, code) = (loword(wp.0), u32::from(hiword(wp.0)));
                if id == ID_SEARCH && code == EN_CHANGE {
                    let query = self.search_text();
                    self.apply_filter(&query);
                    self.update_scrollbar();
                    // SAFETY: repaint body with filtered results.
                    let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
                    return Some(LRESULT(0));
                }
                if id == ID_PREFIX_ONLY && code == BN_CLICKED {
                    // SAFETY: querying checked state of our own checkbox.
                    let checked =
                        unsafe { SendMessageW(self.prefix_check, BM_GETCHECK, None, None) }.0 != 0;
                    self.prefix_only.set(checked);
                    let query = self.search_text();
                    self.apply_filter(&query);
                    self.update_scrollbar();
                    let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
                    return Some(LRESULT(0));
                }
                None
            }
            WM_CHAR => {
                if wp.0 as u16 == u16::from(b'/') {
                    // SAFETY: focusing our own child search control.
                    let _ = unsafe { SetFocus(Some(self.search)) };
                    return Some(LRESULT(0));
                }
                None
            }
            WM_KEYDOWN => {
                let vk = wp.0 as u16;
                let step = self.px(SCROLL_STEP_DIP);
                let page = (self.body_height() * 85 / 100).max(step);
                match vk {
                    k if k == VK_ESCAPE.0 => self.close(),
                    k if k == VK_DOWN.0 || k == u16::from(b'J') => {
                        self.set_scroll(self.scroll_y.get() + step)
                    }
                    k if k == VK_UP.0 || k == u16::from(b'K') => {
                        self.set_scroll(self.scroll_y.get() - step)
                    }
                    k if k == VK_NEXT.0 || k == VK_SPACE.0 => {
                        self.set_scroll(self.scroll_y.get() + page)
                    }
                    k if k == VK_PRIOR.0 => self.set_scroll(self.scroll_y.get() - page),
                    k if k == VK_HOME.0 => self.set_scroll(0),
                    k if k == VK_END.0 => self.set_scroll(self.max_scroll()),
                    _ => return None,
                }
                Some(LRESULT(0))
            }
            WM_APP_OVERLAY_CLOSE => {
                self.close();
                Some(LRESULT(0))
            }
            WM_APP_OVERLAY_FOCUS_SEARCH => {
                // SAFETY: focusing our own child search control.
                let _ = unsafe { SetFocus(Some(self.search)) };
                Some(LRESULT(0))
            }
            WM_APP_OVERLAY_SCROLL => {
                let step = self.px(SCROLL_STEP_DIP);
                let page = (self.body_height() * 85 / 100).max(step);
                let delta = match wp.0 as isize {
                    1 => step,
                    -1 => -step,
                    2 => page,
                    -2 => -page,
                    _ => 0,
                };
                self.set_scroll(self.scroll_y.get() + delta);
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let delta = hiword(wp.0) as i16;
                let step = self.px(SCROLL_STEP_DIP);
                self.set_scroll(self.scroll_y.get() - i32::from(delta) * step / 120);
                Some(LRESULT(0))
            }
            WM_VSCROLL => {
                let step = self.px(SCROLL_STEP_DIP);
                let page = (self.body_height() * 85 / 100).max(step);
                let mut si = SCROLLINFO {
                    cbSize: size_of::<SCROLLINFO>() as u32,
                    fMask: SIF_ALL,
                    ..Default::default()
                };
                // SAFETY: querying our own scrollbar.
                let _ = unsafe { GetScrollInfo(self.hwnd, SB_VERT, &mut si) };
                let next = match SCROLLBAR_COMMAND(i32::from(loword(wp.0))) {
                    SB_LINEUP => self.scroll_y.get() - step,
                    SB_LINEDOWN => self.scroll_y.get() + step,
                    SB_PAGEUP => self.scroll_y.get() - page,
                    SB_PAGEDOWN => self.scroll_y.get() + page,
                    SB_TOP => 0,
                    SB_BOTTOM => self.max_scroll(),
                    SB_THUMBTRACK | SB_THUMBPOSITION => si.nTrackPos,
                    _ => return Some(LRESULT(0)),
                };
                self.set_scroll(next);
                Some(LRESULT(0))
            }
            WM_ACTIVATE => {
                if u32::from(loword(wp.0)) == WA_INACTIVE {
                    self.close();
                    if let Some(owner) = self.owner.upgrade() {
                        owner.refresh_active(true);
                    }
                }
                Some(LRESULT(0))
            }
            WM_CLOSE => {
                self.close();
                Some(LRESULT(0))
            }
            _ => None,
        }
    }
}

fn monitor_work_area(hwnd: HWND) -> RECT {
    // SAFETY: standard monitor info query.
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info).as_bool() {
            info.rcWork
        } else {
            let mut rect = RECT::default();
            let _ = GetWindowRect(hwnd, &mut rect);
            rect
        }
    }
}

unsafe extern "system" fn check_subclass(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _id: usize,
    data: usize,
) -> LRESULT {
    let parent = HWND(data as _);
    if msg == WM_KEYDOWN && wp.0 as u16 == VK_ESCAPE.0 {
        let _ = unsafe { PostMessageW(Some(parent), WM_APP_OVERLAY_CLOSE, WPARAM(0), LPARAM(0)) };
        return LRESULT(0);
    }
    if msg == WM_CHAR && wp.0 as u16 == u16::from(b'/') {
        let _ = unsafe {
            PostMessageW(
                Some(parent),
                WM_APP_OVERLAY_FOCUS_SEARCH,
                WPARAM(0),
                LPARAM(0),
            )
        };
        return LRESULT(0);
    }
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}

unsafe extern "system" fn search_subclass(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _id: usize,
    data: usize,
) -> LRESULT {
    let parent = HWND(data as _);
    if msg == WM_KEYDOWN {
        let vk = wp.0 as u16;
        if vk == VK_ESCAPE.0 {
            // SAFETY: posting close to our own parent overlay window.
            let _ =
                unsafe { PostMessageW(Some(parent), WM_APP_OVERLAY_CLOSE, WPARAM(0), LPARAM(0)) };
            return LRESULT(0);
        }
        let scroll = match vk {
            k if k == VK_DOWN.0 => Some(1isize),
            k if k == VK_UP.0 => Some(-1),
            k if k == VK_NEXT.0 => Some(2),
            k if k == VK_PRIOR.0 => Some(-2),
            _ => None,
        };
        if let Some(code) = scroll {
            // SAFETY: posting scroll command to our own parent overlay window.
            let _ = unsafe {
                PostMessageW(
                    Some(parent),
                    WM_APP_OVERLAY_SCROLL,
                    WPARAM(code as usize),
                    LPARAM(0),
                )
            };
            return LRESULT(0);
        }
    }
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: pointer stored by `ShortcutsOverlay::create`, cleared on WM_NCDESTROY.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const ShortcutsOverlay;
    if msg == WM_NCDESTROY {
        if !ptr.is_null() {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Rc::from_raw(ptr));
            }
        }
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    if !ptr.is_null() {
        let overlay = unsafe {
            Rc::increment_strong_count(ptr);
            Rc::from_raw(ptr)
        };
        if let Some(res) = overlay.handle(msg, wp, lp) {
            return res;
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}
