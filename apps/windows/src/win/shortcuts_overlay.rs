//! Keybindings reference overlay (`show_shortcuts_overlay`, `prefix+?`): an owned Win32
//! popup sized to 80% of the monitor work area, centred, showing active bindings grouped by
//! menu (`Workspace::shortcuts_overlay`) in 3 to 4 balanced side-by-side columns with
//! vertical scrolling. Escape or focus loss closes it.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use kukka_core::{ShortcutOverlayGroup, layout_overlay_columns, overlay_column_count};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateSolidBrush,
    DEFAULT_CHARSET, DT_CALCRECT, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
    DeleteObject, DrawTextW, EndPaint, ExcludeClipRect, FW_NORMAL, FW_SEMIBOLD, FillRect,
    GetMonitorInfoW, GetStockObject, HBRUSH, HDC, HFONT, IntersectClipRect, InvalidateRect,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, NULL_PEN, OUT_DEFAULT_PRECIS,
    PAINTSTRUCT, RoundRect, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_NEXT, VK_PRIOR, VK_SPACE, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use super::util::{hiword, loword, wide};
use super::window::Window;

pub const CLASS_NAME: PCWSTR = w!("KukkaShortcutsOverlay");

const OVERLAY_FRACTION: f32 = 0.80;
const HEADER_H_DIP: f32 = 54.0;
const PAD_X_DIP: f32 = 18.0;
const PAD_Y_DIP: f32 = 14.0;
const COL_GAP_DIP: f32 = 18.0;
const GROUP_GAP_DIP: f32 = 14.0;
const HEADING_H_DIP: f32 = 22.0;
const LINE_H_DIP: f32 = 22.0;
const SCROLL_STEP_DIP: f32 = 48.0;

struct Gdi {
    title: HFONT,
    heading: HFONT,
    body: HFONT,
    mono: HFONT,
    bg: HBRUSH,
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
            let _ = DeleteObject(self.divider.into());
            let _ = DeleteObject(self.heading_rule.into());
            let _ = DeleteObject(self.pill.into());
            let _ = DeleteObject(self.seq_pill.into());
        }
    }
}

pub struct ShortcutsOverlay {
    hwnd: HWND,
    owner: Weak<Window>,
    groups: RefCell<Vec<ShortcutOverlayGroup>>,
    columns: RefCell<Vec<Vec<usize>>>,
    prefix: RefCell<Option<String>>,
    dark: Cell<bool>,
    dpi: Cell<u32>,
    scroll_y: Cell<i32>,
    content_height: Cell<i32>,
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
        // SAFETY: an owned popup window of our registered class.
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
            let overlay = Rc::new(Self {
                hwnd,
                owner: Rc::downgrade(owner),
                groups: RefCell::new(Vec::new()),
                columns: RefCell::new(Vec::new()),
                prefix: RefCell::new(None),
                dark: Cell::new(false),
                dpi: Cell::new(96),
                scroll_y: Cell::new(0),
                content_height: Cell::new(0),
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
        let columns = layout_overlay_columns(&groups, col_count);

        *self.groups.borrow_mut() = groups;
        *self.columns.borrow_mut() = columns;
        *self.prefix.borrow_mut() = prefix;
        self.scroll_y.set(0);
        self.content_height.set(self.measure_content_height());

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
        let (bg, divider, heading_rule, pill, seq_pill) = if dark {
            (
                rgb(32, 32, 36),
                rgb(58, 58, 66),
                rgb(64, 96, 134),
                rgb(52, 52, 60),
                rgb(36, 62, 92),
            )
        } else {
            (
                rgb(249, 249, 251),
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
            Gdi {
                title: font(15.0, FW_SEMIBOLD.0 as i32, "Segoe UI"),
                heading: font(11.0, FW_SEMIBOLD.0 as i32, "Segoe UI"),
                body: font(12.0, FW_NORMAL.0 as i32, "Segoe UI"),
                mono: font(10.5, FW_NORMAL.0 as i32, "Consolas"),
                bg: CreateSolidBrush(bg),
                divider: CreateSolidBrush(divider),
                heading_rule: CreateSolidBrush(heading_rule),
                pill: CreateSolidBrush(pill),
                seq_pill: CreateSolidBrush(seq_pill),
            }
        };
        *self.gdi.borrow_mut() = Some(gdi);
    }

    fn item_height(&self, item: &kukka_core::ShortcutOverlayItem) -> i32 {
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

        // Header: title, prefix status, and bottom divider.
        unsafe {
            let old_font = SelectObject(hdc, gdi.title.into());
            SetTextColor(hdc, fg);
            let mut title_rect = RECT {
                left: pad_x,
                top: self.px(8.0),
                right: client.right - pad_x,
                bottom: self.px(30.0),
            };
            let mut title_text: Vec<u16> = "Shortcuts Overlay".encode_utf16().collect();
            DrawTextW(
                hdc,
                &mut title_text,
                &mut title_rect,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );

            SelectObject(hdc, gdi.body.into());
            SetTextColor(hdc, dim);
            let subtitle = match self.prefix.borrow().as_deref() {
                Some(p) => format!("Prefix: {p} \u{b7} Esc to close"),
                None => "Prefix: Off \u{b7} Esc to close".to_owned(),
            };
            let mut sub_rect = RECT {
                left: pad_x,
                top: self.px(30.0),
                right: client.right - pad_x,
                bottom: header_h - self.px(4.0),
            };
            let mut sub_text: Vec<u16> = subtitle.encode_utf16().collect();
            DrawTextW(
                hdc,
                &mut sub_text,
                &mut sub_rect,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );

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
            let col_count = columns.len().max(1) as i32;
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
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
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
                                right: (col_x + col_w - bindings_w - self.px(8.0)).max(col_x + 24),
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
        item: &kukka_core::ShortcutOverlayItem,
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
