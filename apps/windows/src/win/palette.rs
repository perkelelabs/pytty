//! The command palette, the keyboard-shortcut list, Find in All Panes, the activity list and
//! the Insert Path list: one popup with a search field over a list (Windows Terminal / VS
//! Code style), opened from the core's `Ui` event. Real Win32 controls (Edit + owner-drawn
//! list box) in an owned popup, for the same reason as the find bar (`findbar.rs`): terminal
//! windows have no GDI surface.
//!
//! The window supplies the entries ([`Entry`]) and runs the chosen one; the popup filters
//! (commands, shortcuts) or asks the window to search again (global find) on every edit.
//! The activity list also reads its rows again when the core's `activity_revision` changes
//! ([`Palette::reload`]). The Insert Path list opens at the text cursor ([`Anchor::Cursor`]);
//! Tab, Right and Left in its field go to the window ([`Window::insert_path_nav`]).

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::{Rc, Weak};

use pytty_core::workspace::ServerPick;
use pytty_core::{PaneId, PathItem};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, ClientToScreen, CreateFontW, CreateSolidBrush,
    DEFAULT_CHARSET, DT_CALCRECT, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE,
    DT_VCENTER, DeleteObject, DrawTextW, FW_NORMAL, FW_SEMIBOLD, FillRect, GetMonitorInfoW,
    GetStockObject, HBRUSH, HDC, HFONT, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    NULL_PEN, OUT_DEFAULT_PRECIS, RoundRect, SelectObject, SetBkColor, SetBkMode, SetTextColor,
    TRANSPARENT,
};
use windows::Win32::UI::Controls::{
    DRAWITEMSTRUCT, EM_SETCUEBANNER, EM_SETSEL, MEASUREITEMSTRUCT, ODS_SELECTED, SetWindowTheme,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_MENU, VK_NEXT, VK_PRIOR,
    VK_RETURN, VK_RIGHT, VK_SHIFT, VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use super::findbar::set_accessible_names;
use super::util::{hiword, loword, wide};
use super::window::Window;
use crate::insert_path_model::{self, Key, Nav};

pub const CLASS_NAME: PCWSTR = w!("PyTTYPalette");
/// DIPs.
const WIDTH: f32 = 600.0;
const MAX_ROWS: usize = 12;
const ROW: f32 = 32.0;
const ROW_TWO_LINES: f32 = 48.0;
const FIELD_H: f32 = 32.0;
const PAD: f32 = 8.0;
/// The popup at the text cursor (Insert Path): DIPs and rows.
const CURSOR_WIDTH: f32 = 420.0;
const CURSOR_ROWS: usize = 8;

const ID_EDIT: u16 = 1;
const ID_LIST: u16 = 2;
const WM_APP_CHOOSE: u32 = WM_APP + 20;
const WM_APP_CLOSE: u32 = WM_APP + 21;
const WM_APP_MOVE: u32 = WM_APP + 22;
/// Tab, Left or Right in the field (wParam: 1 for up, 0 for complete): 1 when the mode
/// takes it.
const WM_APP_NAV: u32 = WM_APP + 23;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Commands,
    Shortcuts,
    FindGlobally,
    /// The activity list: the panes that need the user.
    Activity,
    /// The servers with `tyttyy` and the sessions that run there.
    Servers,
    /// The files and folders of the folder of a pane, at its text cursor.
    InsertPath,
}

impl Mode {
    fn cue(self) -> &'static str {
        match self {
            Mode::Commands => "Type a command, tab, profile or colour scheme",
            Mode::Shortcuts => "Search keyboard shortcuts",
            Mode::FindGlobally => "Find in all panes",
            Mode::Activity => "Go to a pane",
            Mode::Servers => "Go to a server or a session",
            Mode::InsertPath => "Filter files and folders",
        }
    }

    /// The accessible name of the list (the field's is its cue).
    fn list_name(self) -> &'static str {
        match self {
            Mode::Commands => "Commands",
            Mode::Shortcuts => "Keyboard shortcuts",
            Mode::FindGlobally => "Panes with matches",
            Mode::Activity => "Panes",
            Mode::Servers => "Servers and sessions",
            Mode::InsertPath => "Files and folders",
        }
    }

    /// The rows that the list shows at a time.
    fn rows(self) -> usize {
        match self {
            Mode::InsertPath => CURSOR_ROWS,
            _ => MAX_ROWS,
        }
    }

    /// Rows of two lines: the detail is under the title (a match preview, the group and the
    /// place of a pane), not at the right.
    fn two_lines(self) -> bool {
        matches!(self, Mode::FindGlobally | Mode::Activity | Mode::Servers)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub title: String,
    /// Character indices of `title` the query matched (drawn bold).
    pub matched: Vec<u32>,
    /// Right of the title (shortcuts), or the second line (a match preview).
    pub detail: String,
    pub action: EntryAction,
    /// False for a palette action that cannot run now: drawn in the disabled text colour,
    /// and Enter or a double-click does nothing (the popup stays open).
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntryAction {
    /// Run a core action by id.
    Perform(String),
    /// Run a command palette item (`ws.run_palette_item`).
    PaletteItem(String),
    /// Jump to a pane's newest match (global find).
    Reveal(PaneId),
    /// Type the path of this item of the Insert Path list.
    Path(PathItem),
    /// Do what this row of the server list says (`ws.pick_server_row`).
    Server(ServerPick),
    /// A row that only tells something (Insert Path: loading, a failure, no match).
    Nothing,
}

/// Where the popup opens.
#[derive(Clone, Copy, Debug)]
pub enum Anchor {
    /// Centred under the tab strip: this client y of the owner.
    Top(i32),
    /// At the text cursor: this client rectangle of the owner.
    Cursor(RECT),
}

struct Gdi {
    font: HFONT,
    bold: HFONT,
    small: HFONT,
    bg: HBRUSH,
    field: HBRUSH,
    selected: HBRUSH,
}

pub struct Palette {
    hwnd: HWND,
    edit: HWND,
    list: HWND,
    owner: Weak<Window>,
    mode: Cell<Mode>,
    entries: RefCell<Vec<Entry>>,
    /// Entry indices in display order (after filtering).
    shown: RefCell<Vec<usize>>,
    dark: Cell<bool>,
    dpi: Cell<u32>,
    gdi: RefCell<Option<Gdi>>,
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16))
}

impl Palette {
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
        // SAFETY: an owned popup with two child controls, all ours.
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                CLASS_NAME,
                w!("pytty"),
                WS_POPUP | WS_CLIPCHILDREN | WS_BORDER,
                0,
                0,
                0,
                0,
                Some(owner.hwnd()),
                None,
                Some(hinstance),
                None,
            )?;
            let edit = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                PCWSTR::null(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                0,
                0,
                0,
                0,
                Some(hwnd),
                Some(HMENU(usize::from(ID_EDIT) as _)),
                Some(hinstance),
                None,
            )?;
            let list = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("LISTBOX"),
                PCWSTR::null(),
                WS_CHILD
                    | WS_VISIBLE
                    | WS_VSCROLL
                    | WINDOW_STYLE(
                        (LBS_OWNERDRAWFIXED | LBS_HASSTRINGS | LBS_NOTIFY | LBS_NOINTEGRALHEIGHT)
                            as u32,
                    ),
                0,
                0,
                0,
                0,
                Some(hwnd),
                Some(HMENU(usize::from(ID_LIST) as _)),
                Some(hinstance),
                None,
            )?;
            let _ = SetWindowSubclass(edit, Some(edit_subclass), 1, hwnd.0 as usize);
            let palette = Rc::new(Self {
                hwnd,
                edit,
                list,
                owner: Rc::downgrade(owner),
                mode: Cell::new(Mode::Commands),
                entries: RefCell::new(Vec::new()),
                shown: RefCell::new(Vec::new()),
                dark: Cell::new(false),
                dpi: Cell::new(0),
                gdi: RefCell::new(None),
            });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::into_raw(palette.clone()) as isize);
            let corners: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&corners as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
                size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
            );
            Ok(palette)
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn mode(&self) -> Mode {
        self.mode.get()
    }

    pub fn is_open(&self) -> bool {
        // SAFETY: plain query.
        unsafe { IsWindowVisible(self.hwnd) }.as_bool()
    }

    fn px(&self, dip: f32) -> i32 {
        (dip * self.dpi.get() as f32 / 96.0).round() as i32
    }

    fn row_height(&self) -> i32 {
        self.px(if self.mode.get().two_lines() {
            ROW_TWO_LINES
        } else {
            ROW
        })
    }

    /// Open in `mode` over `owner` at `at`, with `entries`.
    pub fn open(
        &self,
        mode: Mode,
        entries: Vec<Entry>,
        owner: HWND,
        at: Anchor,
        dark: bool,
        dpi: u32,
    ) {
        self.mode.set(mode);
        self.style(dark, dpi);
        self.set_cue(mode.cue());
        set_accessible_names(&[(self.edit, mode.cue()), (self.list, mode.list_name())]);
        // SAFETY: our own controls and window.
        unsafe {
            let _ = SetWindowTextW(self.edit, PCWSTR::null());
            SendMessageW(
                self.list,
                LB_SETITEMHEIGHT,
                Some(WPARAM(0)),
                Some(LPARAM(self.row_height() as isize)),
            );
        }
        self.set_entries(entries);
        let mut client = RECT::default();
        // SAFETY: geometry of the owner and its monitor; positioning and focusing our popup.
        unsafe {
            let _ = GetClientRect(owner, &mut client);
            let h = self.px(FIELD_H) + self.px(PAD) * 3 + self.row_height() * mode.rows() as i32;
            let (w, origin) = match at {
                Anchor::Top(top) => {
                    let w = self.px(WIDTH).min(client.right - self.px(32.0));
                    let mut origin = POINT {
                        x: (client.right - w) / 2,
                        y: top + self.px(PAD),
                    };
                    let _ = ClientToScreen(owner, &mut origin);
                    (w, origin)
                }
                Anchor::Cursor(cursor) => {
                    let w = self.px(CURSOR_WIDTH);
                    let mut corners = [
                        POINT {
                            x: cursor.left,
                            y: cursor.top,
                        },
                        POINT {
                            x: cursor.right,
                            y: cursor.bottom,
                        },
                    ];
                    for corner in &mut corners {
                        let _ = ClientToScreen(owner, corner);
                    }
                    let monitor = MonitorFromPoint(corners[0], MONITOR_DEFAULTTONEAREST);
                    let mut info = MONITORINFO {
                        cbSize: size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    let work = if GetMonitorInfoW(monitor, &mut info).as_bool() {
                        let r = info.rcWork;
                        [r.left, r.top, r.right, r.bottom]
                    } else {
                        [i32::MIN / 2, i32::MIN / 2, i32::MAX / 2, i32::MAX / 2]
                    };
                    let [a, b] = corners;
                    let (x, y) = insert_path_model::place([a.x, a.y, b.x, b.y], (w, h), work);
                    (w, POINT { x, y })
                }
            };
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOP),
                origin.x,
                origin.y,
                w,
                h,
                SWP_SHOWWINDOW,
            );
            let (pad, field) = (self.px(PAD), self.px(FIELD_H));
            let _ = SetWindowPos(self.edit, None, pad, pad, w - 2 * pad, field, SWP_NOZORDER);
            let _ = SetWindowPos(
                self.list,
                None,
                pad,
                pad * 2 + field,
                w - 2 * pad,
                h - pad * 3 - field,
                SWP_NOZORDER,
            );
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(Some(self.edit));
        }
    }

    pub fn close(&self) {
        // SAFETY: hiding our own window.
        let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
    }

    /// Insert Path: the folder that the list shows, as the grey text of the empty field and
    /// in the field's accessible name.
    pub fn set_folder(&self, directory: &Path) {
        self.set_cue(&directory.display().to_string());
        set_accessible_names(&[(self.edit, &insert_path_model::field_name(directory))]);
    }

    /// The grey text of the empty field.
    fn set_cue(&self, cue: &str) {
        let cue = wide(cue);
        // SAFETY: our own control; it copies the text.
        unsafe {
            SendMessageW(
                self.edit,
                EM_SETCUEBANNER,
                Some(WPARAM(1)),
                Some(LPARAM(cue.as_ptr() as isize)),
            );
        }
    }

    /// Empty the field (it notifies `EN_CHANGE` as typing does).
    pub fn clear_query(&self) {
        // SAFETY: our own control.
        let _ = unsafe { SetWindowTextW(self.edit, PCWSTR::null()) };
    }

    /// Replace the field's text and move the caret to its end (notifies `EN_CHANGE`).
    pub fn set_query(&self, text: &str) {
        let wide_text = wide(text);
        // UTF-16 code unit count, excluding the trailing NUL.
        let end = wide_text.len().saturating_sub(1);
        // SAFETY: our own control.
        unsafe {
            let _ = SetWindowTextW(self.edit, PCWSTR(wide_text.as_ptr()));
            SendMessageW(
                self.edit,
                EM_SETSEL,
                Some(WPARAM(end)),
                Some(LPARAM(end as isize)),
            );
        }
    }

    /// Replace the entries (global find results arrive over time) and re-filter.
    pub fn set_entries(&self, entries: Vec<Entry>) {
        *self.entries.borrow_mut() = entries;
        self.refilter();
    }

    /// Replace the entries and keep the selected one selected, when it is still there (the
    /// activity list reads its rows again while it shows). Equal entries change nothing: to
    /// fill the list box again would move its scroll position back to the top.
    pub fn reload(&self, entries: Vec<Entry>) {
        if *self.entries.borrow() == entries {
            return;
        }
        let selected = self.selected_entry().map(|entry| entry.action);
        self.set_entries(entries);
        let position = selected.and_then(|action| {
            let entries = self.entries.borrow();
            self.shown
                .borrow()
                .iter()
                .position(|&i| entries[i].action == action)
        });
        if let Some(position) = position {
            // SAFETY: our own list box.
            unsafe { SendMessageW(self.list, LB_SETCURSEL, Some(WPARAM(position)), None) };
        }
    }

    pub fn query(&self) -> String {
        // SAFETY: reading our own control into a sized buffer.
        unsafe {
            let len = GetWindowTextLengthW(self.edit).max(0) as usize;
            let mut buf = vec![0u16; len + 1];
            let n = GetWindowTextW(self.edit, &mut buf).max(0) as usize;
            String::from_utf16_lossy(&buf[..n])
        }
    }

    fn refilter(&self) {
        let query = self.query();
        let shown: Vec<usize> = if self.mode.get() != Mode::Shortcuts {
            // The window already ranked (palette) or searched (global find) for this text.
            (0..self.entries.borrow().len()).collect()
        } else {
            let entries = self.entries.borrow();
            let texts: Vec<String> = entries
                .iter()
                .map(|e| format!("{} {}", e.title, e.detail))
                .collect();
            let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
            pytty_core::palette::filter_titles(&texts, &query)
        };
        // SAFETY: refilling our own list box. It is owner-drawn; its strings are the text
        // that a screen reader reads for each row.
        unsafe {
            SendMessageW(self.list, LB_RESETCONTENT, None, None);
            let entries = self.entries.borrow();
            for &i in &shown {
                let entry = &entries[i];
                let text = if entry.detail.is_empty() {
                    wide(&entry.title)
                } else {
                    wide(&format!("{}, {}", entry.title, entry.detail))
                };
                SendMessageW(
                    self.list,
                    LB_ADDSTRING,
                    None,
                    Some(LPARAM(text.as_ptr() as isize)),
                );
            }
            SendMessageW(self.list, LB_SETCURSEL, Some(WPARAM(0)), None);
        }
        *self.shown.borrow_mut() = shown;
    }

    fn style(&self, dark: bool, dpi: u32) {
        if self.dark.get() == dark && self.dpi.get() == dpi && self.gdi.borrow().is_some() {
            return;
        }
        self.dark.set(dark);
        self.dpi.set(dpi);
        let face = if super::frame::is_windows_11() {
            w!("Segoe UI Variable Text")
        } else {
            w!("Segoe UI")
        };
        let font = |dip: f32, weight: i32| {
            // SAFETY: creating a font owned by this popup.
            unsafe {
                CreateFontW(
                    -self.px(dip),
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
                    face,
                )
            }
        };
        let (bg, field, selected) = if dark {
            (
                rgb(0x2C, 0x2C, 0x2C),
                rgb(0x1F, 0x1F, 0x1F),
                rgb(0x3D, 0x3D, 0x3D),
            )
        } else {
            (
                rgb(0xF9, 0xF9, 0xF9),
                rgb(0xFF, 0xFF, 0xFF),
                rgb(0xE5, 0xE5, 0xE5),
            )
        };
        // SAFETY: brushes owned by this popup; old objects deleted below.
        let gdi = unsafe {
            Gdi {
                font: font(15.0, FW_NORMAL.0 as i32),
                bold: font(15.0, FW_SEMIBOLD.0 as i32),
                small: font(12.0, FW_NORMAL.0 as i32),
                bg: CreateSolidBrush(bg),
                field: CreateSolidBrush(field),
                selected: CreateSolidBrush(selected),
            }
        };
        // SAFETY: control fonts, themes and attributes of our own windows.
        unsafe {
            for h in [self.edit, self.list] {
                SendMessageW(
                    h,
                    WM_SETFONT,
                    Some(WPARAM(gdi.font.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
            let value = windows::core::BOOL::from(dark);
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&value as *const windows::core::BOOL).cast(),
                size_of::<windows::core::BOOL>() as u32,
            );
            let _ = SetWindowTheme(
                self.edit,
                if dark { w!("DarkMode_CFD") } else { w!("CFD") },
                PCWSTR::null(),
            );
            let _ = SetWindowTheme(
                self.list,
                if dark {
                    w!("DarkMode_Explorer")
                } else {
                    w!("Explorer")
                },
                PCWSTR::null(),
            );
        }
        if let Some(old) = self.gdi.replace(Some(gdi)) {
            delete_gdi(&old);
        }
    }

    fn colors(&self) -> (COLORREF, COLORREF) {
        if self.dark.get() {
            (rgb(0xFF, 0xFF, 0xFF), rgb(0xA0, 0xA0, 0xA0))
        } else {
            (rgb(0x1A, 0x1A, 0x1A), rgb(0x60, 0x60, 0x60))
        }
    }

    /// Fluent's disabled text colour (TextFillColorDisabled) over the popup background.
    fn disabled_color(&self) -> COLORREF {
        if self.dark.get() {
            rgb(0x78, 0x78, 0x78)
        } else {
            rgb(0x9F, 0x9F, 0x9F)
        }
    }

    fn draw_item(&self, item: &DRAWITEMSTRUCT) {
        let gdi = self.gdi.borrow();
        let Some(gdi) = gdi.as_ref() else { return };
        let shown = self.shown.borrow();
        let entries = self.entries.borrow();
        let Some(entry) = shown
            .get(item.itemID as usize)
            .and_then(|&i| entries.get(i))
        else {
            return;
        };
        let (mut text, dim) = self.colors();
        if !entry.enabled {
            text = self.disabled_color();
        }
        let r = item.rcItem;
        let pad = self.px(10.0);
        // SAFETY: drawing into the DC the list box handed us for this item.
        unsafe {
            FillRect(item.hDC, &r, gdi.bg);
            if item.itemState.0 & ODS_SELECTED.0 != 0 {
                let old_brush = SelectObject(item.hDC, gdi.selected.into());
                let old_pen = SelectObject(item.hDC, GetStockObject(NULL_PEN));
                let radius = self.px(6.0);
                let _ = RoundRect(
                    item.hDC,
                    r.left + 2,
                    r.top + 1,
                    r.right - 2,
                    r.bottom - 1,
                    radius,
                    radius,
                );
                SelectObject(item.hDC, old_pen);
                SelectObject(item.hDC, old_brush);
            }
            SetBkMode(item.hDC, TRANSPARENT);
            let two_lines = self.mode.get().two_lines();
            let (title_rect, mut detail_rect) = if two_lines {
                let mid = r.top + (r.bottom - r.top) / 2;
                (
                    RECT {
                        left: r.left + pad,
                        top: r.top + self.px(4.0),
                        right: r.right - pad,
                        bottom: mid,
                    },
                    RECT {
                        left: r.left + pad,
                        top: mid,
                        right: r.right - pad,
                        bottom: r.bottom - self.px(4.0),
                    },
                )
            } else {
                (
                    RECT {
                        left: r.left + pad,
                        right: r.right - pad,
                        ..r
                    },
                    RECT {
                        left: r.left + pad,
                        right: r.right - pad,
                        ..r
                    },
                )
            };
            let old_font = SelectObject(item.hDC, gdi.font.into());
            SetTextColor(item.hDC, text);
            draw_title(
                item.hDC,
                &entry.title,
                &entry.matched,
                title_rect,
                gdi.font,
                gdi.bold,
            );
            SelectObject(item.hDC, gdi.small.into());
            SetTextColor(item.hDC, dim);
            let mut detail: Vec<u16> = entry.detail.encode_utf16().collect();
            let align = if two_lines { DT_LEFT } else { DT_RIGHT };
            DrawTextW(
                item.hDC,
                &mut detail,
                &mut detail_rect,
                align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            SelectObject(item.hDC, old_font);
        }
    }

    fn selected_entry(&self) -> Option<Entry> {
        // SAFETY: our own list box.
        let sel = unsafe { SendMessageW(self.list, LB_GETCURSEL, None, None) }.0;
        let index = *self.shown.borrow().get(usize::try_from(sel).ok()?)?;
        self.entries.borrow().get(index).cloned()
    }

    fn move_selection(&self, delta: isize) {
        let count = self.shown.borrow().len() as isize;
        if count == 0 {
            return;
        }
        // SAFETY: our own list box.
        unsafe {
            let sel = SendMessageW(self.list, LB_GETCURSEL, None, None).0.max(0);
            let next = (sel + delta).clamp(0, count - 1);
            SendMessageW(self.list, LB_SETCURSEL, Some(WPARAM(next as usize)), None);
        }
    }

    fn handle(&self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        let owner = self.owner.upgrade();
        match msg {
            WM_COMMAND => {
                let (id, code) = (loword(wp.0), u32::from(hiword(wp.0)));
                match (id, code) {
                    (ID_EDIT, EN_CHANGE) => {
                        if self.mode.get() == Mode::Shortcuts {
                            self.refilter();
                        } else if let Some(owner) = owner {
                            owner.palette_query(self.mode.get(), &self.query());
                        }
                    }
                    (ID_LIST, LBN_DBLCLK) => self.choose(),
                    _ => return None,
                }
                Some(LRESULT(0))
            }
            WM_APP_CHOOSE => {
                self.choose();
                Some(LRESULT(0))
            }
            WM_APP_CLOSE => {
                self.dismiss(true);
                Some(LRESULT(0))
            }
            WM_APP_MOVE => {
                let page = self.mode.get().rows() as isize - 1;
                let delta = match wp.0 as u16 {
                    v if v == VK_UP.0 => -1,
                    v if v == VK_DOWN.0 => 1,
                    v if v == VK_PRIOR.0 => -page,
                    v if v == VK_NEXT.0 => page,
                    _ => 0,
                };
                self.move_selection(delta);
                Some(LRESULT(0))
            }
            WM_APP_NAV => {
                if self.mode.get() != Mode::InsertPath {
                    return Some(LRESULT(0));
                }
                let nav = if wp.0 == 1 { Nav::Up } else { Nav::Complete };
                // SAFETY: our own list box.
                let sel = unsafe { SendMessageW(self.list, LB_GETCURSEL, None, None) }.0;
                let selected = usize::try_from(sel).unwrap_or(usize::MAX);
                if let Some(owner) = owner {
                    owner.insert_path_nav(nav, selected);
                }
                Some(LRESULT(1))
            }
            WM_ACTIVATE => {
                // Clicking elsewhere closes it, like Windows Terminal's palette.
                let inactive = u32::from(loword(wp.0)) == WA_INACTIVE;
                if inactive {
                    self.dismiss(false);
                }
                if let Some(owner) = owner {
                    owner.refresh_active(inactive);
                }
                None
            }
            WM_MEASUREITEM => {
                // SAFETY: lParam is the system's MEASUREITEMSTRUCT.
                let m = unsafe { &mut *(lp.0 as *mut MEASUREITEMSTRUCT) };
                m.itemHeight = self.row_height() as u32;
                Some(LRESULT(1))
            }
            WM_DRAWITEM => {
                // SAFETY: lParam is the system's DRAWITEMSTRUCT.
                self.draw_item(unsafe { &*(lp.0 as *const DRAWITEMSTRUCT) });
                Some(LRESULT(1))
            }
            WM_ERASEBKGND => {
                let mut rect = RECT::default();
                let gdi = self.gdi.borrow();
                // SAFETY: painting our own background.
                unsafe {
                    let _ = GetClientRect(self.hwnd, &mut rect);
                    if let Some(gdi) = gdi.as_ref() {
                        FillRect(HDC(wp.0 as _), &rect, gdi.bg);
                    }
                }
                Some(LRESULT(1))
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
                let gdi = self.gdi.borrow();
                let gdi = gdi.as_ref()?;
                let (text, _) = self.colors();
                let field = msg == WM_CTLCOLOREDIT;
                // SAFETY: colouring the control's DC as the message asks.
                unsafe {
                    SetTextColor(HDC(wp.0 as _), text);
                    SetBkColor(
                        HDC(wp.0 as _),
                        if self.dark.get() {
                            if field {
                                rgb(0x1F, 0x1F, 0x1F)
                            } else {
                                rgb(0x2C, 0x2C, 0x2C)
                            }
                        } else if field {
                            rgb(0xFF, 0xFF, 0xFF)
                        } else {
                            rgb(0xF9, 0xF9, 0xF9)
                        },
                    );
                }
                Some(LRESULT(if field { gdi.field.0 } else { gdi.bg.0 } as isize))
            }
            _ => None,
        }
    }

    fn choose(&self) {
        let entry = self.selected_entry();
        // A disabled action does nothing; the popup stays open and its row tells why.
        if entry.as_ref().is_some_and(|e| !e.enabled) {
            return;
        }
        // The list shows the sessions of the server when they come.
        let connects = matches!(
            entry,
            Some(Entry {
                action: EntryAction::Server(ServerPick::Connect(_)),
                ..
            })
        );
        if !connects {
            self.close();
        }
        if let (Some(entry), Some(owner)) = (entry, self.owner.upgrade()) {
            owner.palette_chose(self.mode.get(), entry.action);
        }
    }

    /// Esc (`focus_back`) or focus elsewhere: close; a global find ends its searches.
    fn dismiss(&self, focus_back: bool) {
        if !self.is_open() {
            return;
        }
        self.close();
        if let Some(owner) = self.owner.upgrade() {
            owner.palette_dismissed(self.mode.get(), focus_back);
        }
    }
}

/// The title with the query's matched characters in bold, run by run, clipped to `rect`.
fn draw_title(hdc: HDC, title: &str, matched: &[u32], rect: RECT, normal: HFONT, bold: HFONT) {
    let mut x = rect.left;
    let chars: Vec<char> = title.chars().collect();
    let mut i = 0;
    while i < chars.len() && x < rect.right {
        let is_bold = matched.binary_search(&(i as u32)).is_ok();
        let mut j = i + 1;
        while j < chars.len() && matched.binary_search(&(j as u32)).is_ok() == is_bold {
            j += 1;
        }
        let run: String = chars[i..j].iter().collect();
        let mut wide: Vec<u16> = run.encode_utf16().collect();
        // SAFETY: drawing into the item DC the list box handed us.
        unsafe {
            SelectObject(hdc, if is_bold { bold } else { normal }.into());
            let mut measure = RECT {
                left: x,
                right: rect.right,
                ..rect
            };
            DrawTextW(
                hdc,
                &mut wide,
                &mut measure,
                DT_LEFT | DT_SINGLELINE | DT_CALCRECT | DT_NOPREFIX,
            );
            let mut target = RECT {
                left: x,
                right: rect.right,
                ..rect
            };
            DrawTextW(
                hdc,
                &mut wide,
                &mut target,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            x = measure.right;
        }
        i = j;
    }
}

fn delete_gdi(gdi: &Gdi) {
    // SAFETY: deleting GDI objects this popup created.
    unsafe {
        let _ = DeleteObject(gdi.font.into());
        let _ = DeleteObject(gdi.bold.into());
        let _ = DeleteObject(gdi.small.into());
        let _ = DeleteObject(gdi.bg.into());
        let _ = DeleteObject(gdi.field.into());
        let _ = DeleteObject(gdi.selected.into());
    }
}

impl Drop for Palette {
    fn drop(&mut self) {
        if let Some(gdi) = self.gdi.get_mut().take() {
            delete_gdi(&gdi);
        }
    }
}

/// Enter, Esc and list navigation keys typed in the search field.
unsafe extern "system" fn edit_subclass(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _id: usize,
    popup: usize,
) -> LRESULT {
    // SAFETY: `popup` is the palette's HWND given to SetWindowSubclass.
    unsafe {
        let popup = HWND(popup as _);
        let vk = wp.0 as u16;
        match msg {
            WM_KEYDOWN if vk == VK_RETURN.0 => {
                let _ = PostMessageW(Some(popup), WM_APP_CHOOSE, WPARAM(0), LPARAM(0));
                return LRESULT(0);
            }
            WM_KEYDOWN if vk == VK_ESCAPE.0 => {
                let _ = PostMessageW(Some(popup), WM_APP_CLOSE, WPARAM(0), LPARAM(0));
                return LRESULT(0);
            }
            WM_KEYDOWN if [VK_UP.0, VK_DOWN.0, VK_PRIOR.0, VK_NEXT.0].contains(&vk) => {
                let _ = PostMessageW(Some(popup), WM_APP_MOVE, wp, LPARAM(0));
                return LRESULT(0);
            }
            // Insert Path: Tab or Right completes a file name or goes into a folder, Left goes
            // up; with Shift, Ctrl or Alt held, and in the other modes, they stay the field's
            // keys.
            WM_KEYDOWN if [VK_TAB.0, VK_LEFT.0, VK_RIGHT.0].contains(&vk) => {
                let key = match vk {
                    v if v == VK_LEFT.0 => Key::Left,
                    v if v == VK_RIGHT.0 => Key::Right,
                    _ => Key::Tab,
                };
                let held = [VK_SHIFT, VK_CONTROL, VK_MENU]
                    .iter()
                    .any(|modifier| GetKeyState(i32::from(modifier.0)) < 0);
                if let Some(nav) = insert_path_model::nav(key, held) {
                    let up = WPARAM(usize::from(nav == Nav::Up));
                    if SendMessageW(popup, WM_APP_NAV, Some(up), None).0 != 0 {
                        return LRESULT(0);
                    }
                }
            }
            WM_CHAR if [0x09, 0x0D, 0x1B].contains(&wp.0) => return LRESULT(0),
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: GWLP_USERDATA is 0 or the Rc<Palette> leaked in `create`, released once in
    // WM_NCDESTROY.
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Palette;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        if msg == WM_NCDESTROY {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Rc::from_raw(ptr));
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        Rc::increment_strong_count(ptr);
        let palette = Rc::from_raw(ptr);
        palette
            .handle(msg, wp, lp)
            .unwrap_or_else(|| DefWindowProcW(hwnd, msg, wp, lp))
    }
}
