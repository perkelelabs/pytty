//! The Settings window, rendered from the core's config schema (`ws.config().options()`), so
//! nothing about individual options is hardcoded here. Windows 11 Settings layout: a
//! navigation list of sections on the left, option cards on the right (title, one line of
//! help, a native control), "Open config file" at the bottom of the list. Every change goes
//! through `Workspace::set_config`, which validates it, keeps the file's comments and applies
//! it at once; errors show in a status line. Values refresh on `ConfigReloaded`.
//!
//! Controls: switch -> checkbox, number -> edit (+ up-down for integers), choice and colour
//! scheme -> drop-down list, font family -> editable combo of the system's monospaced fonts,
//! colour -> edit + swatch opening the system colour picker, profile -> drop-down list of the
//! config's profiles + "Manage profiles", which shows the Profiles page (the help tells what
//! to do when there is no profile or it is missing), text / list -> edit (lists
//! comma-separated), shortcut -> a button that records the next key press (Escape cancels,
//! Backspace turns it off), environment variables -> a multi-line edit with one `NAME=value`
//! on each line. The editor (`links.editor`) and the program of a rule of Open Links -> edit + a
//! button with the installed programs and an Open dialog. A share of the screen or a number of
//! rows or columns (the height and width of the hotkey window) -> a number edit + a drop-down of
//! its unit ("%" or "rows"). The status line names a hotkey that does not work.
//!
//! The search field above the navigation list shows the options of `Config::search_options`
//! in its order, then the pages whose title has the words; the Keyboard Shortcuts page has a
//! search field of its own (`Workspace::search_shortcuts`).
//!
//! The Profiles page (after Terminal) edits one profile: a drop-down of the profiles with
//! "New profile", its name (an edit that renames it) with "Delete…", then its fields
//! (`Config::profile_options`) with the controls above. An empty field, the third state of a
//! checkbox and "Not set" of a scheme list mean that the profile does not set the field.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex, PoisonError};

use pytty_core::config::schema::ListLabels;
use pytty_core::config::{
    ConfigOption, ConfigProblem, ConfigValue, FieldProblem, OpenPlace, OptionKind, ProfileChoices,
    ProgramError, split_command_line,
};
use pytty_core::config::{EntryKind, EntryValues};
use pytty_core::link_programs::{ProgramChoice, chosen_command};
use pytty_core::{
    Action, ChordUse, KeyChord, Platform, SendBinding, SendBindingInfo, SendScope, Shortcut,
    ShortcutInfo,
};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateSolidBrush,
    DEFAULT_CHARSET, DT_CALCRECT, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
    DT_WORDBREAK, DeleteObject, DrawTextW, EndPaint, FW_NORMAL, FW_SEMIBOLD, FillRect, GetDC,
    GetStockObject, HBRUSH, HDC, HFONT, InvalidateRect, NULL_PEN, OUT_DEFAULT_PRECIS, PAINTSTRUCT,
    ReleaseDC, RoundRect, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::SystemServices::{SS_ENDELLIPSIS, SS_LEFT, SS_NOPREFIX};
use windows::Win32::UI::Controls::Dialogs::{CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, ChooseColorW};
use windows::Win32::UI::Controls::{
    DRAWITEMSTRUCT, EM_SETCUEBANNER, EM_SETSEL, ICC_LINK_CLASS, ICC_STANDARD_CLASSES,
    ICC_UPDOWN_CLASS, INITCOMMONCONTROLSEX, InitCommonControlsEx, MEASUREITEMSTRUCT, NM_CLICK,
    NM_RETURN, NMHDR, NMLINK, ODS_SELECTED, SetWindowTheme, UDM_SETBUDDY, UDM_SETPOS32,
    UDM_SETRANGE32, UDS_ALIGNRIGHT, UDS_ARROWKEYS, UDS_HOTTRACK, UDS_NOTHOUSANDS, UDS_SETBUDDYINT,
    UPDOWN_CLASS, WC_LINK,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetFocus, SetFocus, VIRTUAL_KEY, VK_BACK, VK_DELETE, VK_ESCAPE,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use super::app::App;
use super::input::{self, KeyDown};
use super::util::{hiword, log, loword, pcwstr, wide};
use crate::settings_model::{
    self, CommandRow, ProblemAction, Section, SendBindingChoice, ShortcutChoice,
};

pub const CLASS_NAME: PCWSTR = w!("PyTTYSettings");
const PAGE_CLASS: PCWSTR = w!("PyTTYSettingsPage");

/// DIPs.
const SIZE: (f32, f32) = (920.0, 660.0);
const NAV_WIDTH: f32 = 260.0;
const NAV_ITEM: f32 = 36.0;
const PAD: f32 = 24.0;
const TITLE_H: f32 = 56.0;
/// Card height with a one-line help text; longer help wraps and makes its card taller.
const CARD_H: f32 = 64.0;
const CARD_GAP: f32 = 4.0;
const CONTROL_W: f32 = 260.0;
/// A row with a command: its edit and the button with the choices.
const COMMAND_W: f32 = 420.0;
const COMMAND_BUTTON_W: f32 = 160.0;
const CONTROL_H: f32 = 30.0;
/// The "Open config file" button of a profile row, right of its drop-down list.
const OPEN_W: f32 = 120.0;
/// The unit drop-down ("%", "rows", "columns") right of the number of a percentage-or-count.
const UNIT_W: f32 = 110.0;
/// The button of a card of the Problems page: "Reset to the General Setting" fits.
const PROBLEM_W: f32 = 220.0;
const STATUS_H: f32 = 28.0;
/// The edit of the environment variables: a few lines, more scroll.
const ENV_H: f32 = 96.0;

const ID_NAV: u16 = 10;
const ID_LINK: u16 = 11;
const ID_STATUS: u16 = 12;
const ID_TITLE: u16 = 13;
const ID_SEARCH: u16 = 14;
const ID_FILTER: u16 = 15;
/// Row controls: `ID_ROW + index * 4 + part`.
const ID_ROW: u16 = 100;

/// `Settings::current` while the page shows the results of the search field.
const SEARCH: usize = usize::MAX;

/// Posted by the worker thread of a program check (`check_then_commit`).
const WM_PROGRAM_CHECKED: u32 = WM_APP + 1;
/// Posted after a profile was made, renamed or deleted: the rows are built again when the
/// control that started it has finished its notification.
const WM_REBUILD_ROWS: u32 = WM_APP + 2;

/// What a program check found, for the option it was made for.
struct ProgramChecked {
    check: u64,
    index: usize,
    key: String,
    program: String,
    value: ConfigValue,
    found: Result<(), ProgramError>,
    /// The program typed with its arguments, as items, when its first word is a program.
    split: Option<Vec<String>>,
}

/// Win11 Settings colours.
struct Palette {
    bg: COLORREF,
    card: COLORREF,
    selected: COLORREF,
    text: COLORREF,
    dim: COLORREF,
    error: COLORREF,
    accent: COLORREF,
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16))
}

fn palette(dark: bool) -> Palette {
    let accent = super::theme::accent();
    let accent = rgb(
        (accent.r * 255.0) as u8,
        (accent.g * 255.0) as u8,
        (accent.b * 255.0) as u8,
    );
    if dark {
        Palette {
            bg: rgb(0x20, 0x20, 0x20),
            card: rgb(0x2B, 0x2B, 0x2B),
            selected: rgb(0x2D, 0x2D, 0x2D),
            text: rgb(0xFF, 0xFF, 0xFF),
            dim: rgb(0x9E, 0x9E, 0x9E),
            error: rgb(0xFF, 0x99, 0xA4),
            accent,
        }
    } else {
        Palette {
            bg: rgb(0xF3, 0xF3, 0xF3),
            card: rgb(0xFB, 0xFB, 0xFB),
            selected: rgb(0xEA, 0xEA, 0xEA),
            text: rgb(0x1A, 0x1A, 0x1A),
            dim: rgb(0x5C, 0x5C, 0x5C),
            error: rgb(0xC4, 0x2B, 0x1C),
            accent,
        }
    }
}

/// One option's controls on the page.
struct Row {
    option: ConfigOption,
    title: HWND,
    help: HWND,
    /// The main control (checkbox, edit, combo, button).
    control: HWND,
    /// Up-down for integers, swatch for colours, "Manage profiles" for profiles, the choices
    /// of a command, "New profile" and "Delete…" on the Profiles page.
    extra: Option<HWND>,
    /// The programs that the button of a command offers.
    command: Option<CommandRow>,
    /// The names behind the entries of a colour-scheme combo (empty: "Not set") or of the
    /// profile combo of the Profiles page.
    schemes: Vec<String>,
    /// The entries of a profile combo, from the loaded config.
    profiles: Option<ProfileChoices>,
    /// Text last committed, so focus changes without edits write nothing. A cell so control
    /// updates (which send notifications back into `handle_page`) need only a shared borrow.
    committed: RefCell<String>,
    /// The field of a list page has a problem: its help shows it, in the error colour.
    problem: Cell<bool>,
}

#[derive(Default)]
struct Gdi {
    body: HFONT,
    small: HFONT,
    title: HFONT,
    bg: HBRUSH,
    card: HBRUSH,
    selected: HBRUSH,
    accent: HBRUSH,
}

impl Gdi {
    fn delete(&mut self) {
        // SAFETY: deleting GDI objects this window created.
        unsafe {
            for font in [self.body, self.small, self.title] {
                if !font.is_invalid() {
                    let _ = DeleteObject(font.into());
                }
            }
            for brush in [self.bg, self.card, self.selected, self.accent] {
                if !brush.is_invalid() {
                    let _ = DeleteObject(brush.into());
                }
            }
        }
        *self = Self::default();
    }
}

pub struct Settings {
    app: Weak<App>,
    hwnd: Cell<HWND>,
    /// The search field above the navigation list: while it has text, the page shows the
    /// results (`current` is `SEARCH`).
    search: Cell<HWND>,
    /// The section that the page showed before the search; it shows again when the search
    /// field is empty again.
    search_from: Cell<&'static str>,
    /// The search field of the Keyboard Shortcuts page, above its rows.
    filter: Cell<HWND>,
    nav: Cell<HWND>,
    title: Cell<HWND>,
    page: Cell<HWND>,
    status: Cell<HWND>,
    /// "Open config file", and "Import from Windows Terminal" below it when there is one.
    link: Cell<HWND>,
    /// Lines in `link`.
    link_lines: Cell<i32>,
    dpi: Cell<u32>,
    dark: Cell<bool>,
    gdi: RefCell<Gdi>,
    sections: RefCell<Vec<Section>>,
    current: Cell<usize>,
    rows: RefCell<Vec<Row>>,
    /// Each row's card as (top, height) in page pixels before scrolling, from `layout_rows`.
    cards: RefCell<Vec<(i32, i32)>>,
    scroll: Cell<i32>,
    status_is_error: Cell<bool>,
    /// Counts the program checks; only the newest one commits or reports.
    checks: Cell<u64>,
    /// The result of a program check, put here by its worker thread.
    checked: Arc<Mutex<Option<ProgramChecked>>>,
    /// The row whose shortcut button records the next key press.
    recording: Cell<Option<usize>>,
    /// The profile that the Profiles page edits.
    profile: RefCell<Option<String>>,
    /// The profile names that the Profiles page shows.
    shown_profiles: RefCell<Vec<String>>,
    /// After the next rebuild of the rows, focus the name of the profile (a new profile).
    focus_name: Cell<bool>,
    /// The config problems that the Problems page shows (`Workspace::config_problems`).
    problems: RefCell<Vec<ConfigProblem>>,
    /// After the next rebuild of the rows, scroll to the row of this option and focus it (a
    /// problem leads there).
    focus_option: RefCell<Option<String>>,
    /// Which inline entry list the Links page currently shows (`LinkOpen` or `LinkRule`).
    link_entry_kind: Cell<EntryKind>,
    /// The entry that the page of a list (Triggers, Links) edits: its index in
    /// the list (`None`: a new one that is not written yet) and the values of its form. They
    /// differ from the config's while the form has a problem.
    entry: RefCell<Option<(Option<usize>, EntryValues)>>,
    /// The entries that the page shows (`Config::entries`), to see a change of the file.
    shown_entries: RefCell<Vec<EntryValues>>,
    /// The user changed the form: from then on it shows problems.
    entry_touched: Cell<bool>,
    /// The actions of the Keyboard Shortcuts page.
    shortcut_infos: RefCell<Vec<ShortcutInfo>>,
    /// What the shortcut button that records does with the next key press.
    shortcut_op: RefCell<Option<ShortcutChoice>>,
}

impl Settings {
    pub fn register_classes(hinstance: HINSTANCE) -> windows::core::Result<()> {
        let icc = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_STANDARD_CLASSES | ICC_UPDOWN_CLASS | ICC_LINK_CLASS,
        };
        // SAFETY: class registration with static names and valid procedures.
        unsafe {
            let _ = InitCommonControlsEx(&icc);
            let icon = LoadIconW(Some(hinstance), PCWSTR(std::ptr::without_provenance(1))).ok(); // MAKEINTRESOURCE(IDI_APP)
            for (name, proc_) in [
                (CLASS_NAME, Some(main_proc as _)),
                (PAGE_CLASS, Some(page_proc as _)),
            ] {
                let class = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: proc_,
                    hInstance: hinstance,
                    hIcon: icon.unwrap_or_default(),
                    hCursor: LoadCursorW(None, IDC_ARROW)?,
                    lpszClassName: name,
                    ..Default::default()
                };
                if RegisterClassExW(&class) == 0 {
                    return Err(windows::core::Error::from_thread());
                }
            }
        }
        Ok(())
    }

    pub fn open(app: &Rc<App>, dark: bool) -> windows::core::Result<Rc<Self>> {
        let settings = Rc::new(Self {
            app: Rc::downgrade(app),
            hwnd: Cell::default(),
            search: Cell::default(),
            search_from: Cell::new(""),
            filter: Cell::default(),
            nav: Cell::default(),
            title: Cell::default(),
            page: Cell::default(),
            status: Cell::default(),
            link: Cell::default(),
            link_lines: Cell::new(1),
            dpi: Cell::new(96),
            dark: Cell::new(dark),
            gdi: RefCell::default(),
            sections: RefCell::new(Vec::new()),
            current: Cell::new(0),
            rows: RefCell::new(Vec::new()),
            cards: RefCell::new(Vec::new()),
            scroll: Cell::new(0),
            status_is_error: Cell::new(false),
            checks: Cell::new(0),
            checked: Arc::default(),
            recording: Cell::new(None),
            profile: RefCell::default(),
            shown_profiles: RefCell::default(),
            focus_name: Cell::new(false),
            problems: RefCell::new(app.ws().config_problems()),
            focus_option: RefCell::new(None),
            link_entry_kind: Cell::new(EntryKind::LinkOpen),
            entry: RefCell::new(None),
            shown_entries: RefCell::default(),
            entry_touched: Cell::new(false),
            shortcut_infos: RefCell::default(),
            shortcut_op: RefCell::new(None),
        });
        let raw = Rc::into_raw(settings.clone());
        let title = wide("pytty Settings");
        // SAFETY: creating our own top-level window; the reference goes to GWLP_USERDATA in
        // WM_NCCREATE and is released in WM_NCDESTROY.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_CONTROLPARENT,
                CLASS_NAME,
                pcwstr(&title),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                None,
                None,
                Some(app.hinstance()),
                Some(raw.cast()),
            )
        };
        let hwnd = match hwnd {
            Ok(hwnd) => hwnd,
            Err(err) => {
                if settings.hwnd.get().is_invalid() {
                    // SAFETY: WM_NCCREATE never ran; reclaim the reference.
                    drop(unsafe { Rc::from_raw(raw) });
                }
                return Err(err);
            }
        };
        settings.build(app.hinstance())?;
        settings.show_hotkey_problem();
        // SAFETY: sizing and showing our own window.
        unsafe {
            let s = settings.dpi.get() as f32 / 96.0;
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                (SIZE.0 * s) as i32,
                (SIZE.1 * s) as i32,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(hwnd);
        }
        Ok(settings)
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd.get()
    }

    pub fn bring_to_front(&self) {
        // SAFETY: activating our own window.
        unsafe {
            if IsIconic(self.hwnd()).as_bool() {
                let _ = ShowWindow(self.hwnd(), SW_RESTORE);
            }
            let _ = SetForegroundWindow(self.hwnd());
        }
    }

    fn build(&self, hinstance: HINSTANCE) -> windows::core::Result<()> {
        let hwnd = self.hwnd();
        // SAFETY: children of our own window.
        unsafe {
            self.dpi.set(GetDpiForWindow(hwnd));
            // A search field; `layout` shows the field of the Keyboard Shortcuts page only there.
            let field = |id: u16, cue: PCWSTR| {
                let edit = CreateWindowExW(
                    WS_EX_CLIENTEDGE,
                    w!("EDIT"),
                    PCWSTR::null(),
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                    0,
                    0,
                    0,
                    0,
                    Some(hwnd),
                    Some(HMENU(usize::from(id) as _)),
                    Some(hinstance),
                    None,
                )?;
                SendMessageW(
                    edit,
                    EM_SETCUEBANNER,
                    Some(WPARAM(1)),
                    Some(LPARAM(cue.as_ptr() as isize)),
                );
                windows::core::Result::Ok(edit)
            };
            // Created first: the tab order starts with it.
            self.search.set(field(ID_SEARCH, w!("Find a setting"))?);
            let nav = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("LISTBOX"),
                PCWSTR::null(),
                WS_CHILD
                    | WS_VISIBLE
                    | WS_TABSTOP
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
                Some(HMENU(usize::from(ID_NAV) as _)),
                Some(hinstance),
                None,
            )?;
            let mut link_text = "<a id=\"config\">Open config file</a>".to_owned();
            if super::import::available() {
                link_text.push_str("\n<a id=\"import\">Import from Windows Terminal\u{2026}</a>");
                self.link_lines.set(2);
            }
            let link_text = wide(&link_text);
            let link = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                WC_LINK,
                pcwstr(&link_text),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP,
                0,
                0,
                0,
                0,
                Some(hwnd),
                Some(HMENU(usize::from(ID_LINK) as _)),
                Some(hinstance),
                None,
            )?;
            let label = |id: u16| {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    PCWSTR::null(),
                    WS_CHILD
                        | WS_VISIBLE
                        | WINDOW_STYLE(SS_LEFT.0 | SS_NOPREFIX.0 | SS_ENDELLIPSIS.0),
                    0,
                    0,
                    0,
                    0,
                    Some(hwnd),
                    Some(HMENU(usize::from(id) as _)),
                    Some(hinstance),
                    None,
                )
            };
            let title = label(ID_TITLE)?;
            let status = label(ID_STATUS)?;
            self.filter.set(field(ID_FILTER, w!("Find a shortcut"))?);
            // An edit takes its name from the label before it; these have none.
            super::findbar::set_accessible_names(&[
                (self.search.get(), "Find a setting"),
                (self.filter.get(), "Find a shortcut"),
            ]);
            let page = CreateWindowExW(
                WS_EX_CONTROLPARENT,
                PAGE_CLASS,
                PCWSTR::null(),
                WS_CHILD | WS_VISIBLE | WS_VSCROLL | WS_CLIPCHILDREN | WS_TABSTOP,
                0,
                0,
                0,
                0,
                Some(hwnd),
                None,
                Some(hinstance),
                Some((self as *const Self).cast()),
            )?;
            self.nav.set(nav);
            self.link.set(link);
            self.title.set(title);
            self.status.set(status);
            self.page.set(page);
        }
        self.style();
        self.load_sections();
        // The Problems page opens with "Show Problems" of the banner, not by default.
        self.select(self.section_index(None));
        Ok(())
    }

    // ---- theme, fonts, layout ----------------------------------------------------------------

    fn px(&self, dip: f32) -> i32 {
        (dip * self.dpi.get() as f32 / 96.0).round() as i32
    }

    /// Fonts, brushes and control themes for the current DPI and appearance.
    fn style(&self) {
        let dark = self.dark.get();
        let p = palette(dark);
        let ui = if super::frame::is_windows_11() {
            w!("Segoe UI Variable Text")
        } else {
            w!("Segoe UI")
        };
        let display = if super::frame::is_windows_11() {
            w!("Segoe UI Variable Display")
        } else {
            w!("Segoe UI")
        };
        let font = |face: PCWSTR, dip: f32, weight: i32| {
            // SAFETY: creating a font object owned by this window.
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
        let mut gdi = self.gdi.borrow_mut();
        gdi.delete();
        // SAFETY: brush creation.
        unsafe {
            *gdi = Gdi {
                body: font(ui, 14.0, FW_NORMAL.0 as i32),
                small: font(ui, 12.0, FW_NORMAL.0 as i32),
                title: font(display, 28.0, FW_SEMIBOLD.0 as i32),
                bg: CreateSolidBrush(p.bg),
                card: CreateSolidBrush(p.card),
                selected: CreateSolidBrush(p.selected),
                accent: CreateSolidBrush(p.accent),
            };
        }
        let (body, title) = (gdi.body, gdi.title);
        drop(gdi);
        // SAFETY: attributes and fonts of our own windows.
        unsafe {
            let value = windows::core::BOOL::from(dark);
            let _ = DwmSetWindowAttribute(
                self.hwnd(),
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&value as *const windows::core::BOOL).cast(),
                size_of::<windows::core::BOOL>() as u32,
            );
            let explorer = if dark {
                w!("DarkMode_Explorer")
            } else {
                w!("Explorer")
            };
            for h in [self.nav.get(), self.page.get()] {
                let _ = SetWindowTheme(h, explorer, PCWSTR::null());
            }
            let edit = if dark { w!("DarkMode_CFD") } else { explorer };
            for h in [self.search.get(), self.filter.get()] {
                let _ = SetWindowTheme(h, edit, PCWSTR::null());
            }
            for (h, f) in [
                (self.search.get(), body),
                (self.filter.get(), body),
                (self.nav.get(), body),
                (self.link.get(), body),
                (self.status.get(), body),
                (self.title.get(), title),
            ] {
                SendMessageW(h, WM_SETFONT, Some(WPARAM(f.0 as usize)), Some(LPARAM(1)));
            }
            SendMessageW(
                self.nav.get(),
                LB_SETITEMHEIGHT,
                Some(WPARAM(0)),
                Some(LPARAM(self.px(NAV_ITEM) as isize)),
            );
            let _ = InvalidateRect(Some(self.hwnd()), None, true);
        }
    }

    fn layout(&self) {
        let mut rect = RECT::default();
        // SAFETY: geometry of our own windows.
        unsafe {
            let _ = GetClientRect(self.hwnd(), &mut rect);
            let (w, h) = (rect.right, rect.bottom);
            let (nav_w, pad) = (self.px(NAV_WIDTH), self.px(PAD));
            let link_h = self.px(8.0 + 24.0 * self.link_lines.get() as f32);
            let place = |hwnd: HWND, x: i32, y: i32, w: i32, h: i32| {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    x,
                    y,
                    w.max(0),
                    h.max(0),
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            };
            let field_h = self.px(CONTROL_H);
            place(
                self.search.get(),
                self.px(12.0),
                pad,
                nav_w - self.px(24.0),
                field_h,
            );
            let nav_y = pad + field_h + self.px(8.0);
            place(
                self.nav.get(),
                self.px(8.0),
                nav_y,
                nav_w - self.px(16.0),
                h - nav_y - pad - link_h,
            );
            place(
                self.link.get(),
                pad,
                h - pad - link_h + self.px(8.0),
                nav_w - pad,
                link_h,
            );
            let right = nav_w;
            place(
                self.title.get(),
                right + pad,
                self.px(12.0),
                w - right - 2 * pad,
                self.px(TITLE_H),
            );
            let status_h = self.px(STATUS_H);
            let mut page_y = self.px(12.0 + TITLE_H);
            // The search field of the Keyboard Shortcuts page is above its cards.
            let filter = self.on_shortcuts_page();
            if filter {
                let field_w = self.px(CONTROL_W).min(w - right - 2 * pad);
                place(self.filter.get(), right + pad, page_y, field_w, field_h);
                page_y += field_h + self.px(12.0);
            }
            let _ = ShowWindow(self.filter.get(), if filter { SW_SHOWNA } else { SW_HIDE });
            place(
                self.page.get(),
                right,
                page_y,
                w - right,
                h - page_y - status_h - self.px(8.0),
            );
            place(
                self.status.get(),
                right + pad,
                h - status_h - self.px(4.0),
                w - right - 2 * pad,
                status_h,
            );
        }
        self.layout_rows();
    }

    // ---- sections and rows ---------------------------------------------------------------

    fn load_sections(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let sections = settings_model::sections(app.ws().config().options());
        let sections = settings_model::with_problems(sections, !self.problems.borrow().is_empty());
        let nav = self.nav.get();
        // SAFETY: filling our own list box.
        unsafe {
            SendMessageW(nav, LB_RESETCONTENT, None, None);
            for section in &sections {
                let text = wide(section.title);
                SendMessageW(
                    nav,
                    LB_ADDSTRING,
                    None,
                    Some(LPARAM(text.as_ptr() as isize)),
                );
            }
        }
        *self.sections.borrow_mut() = sections;
    }

    fn select(&self, index: usize) {
        self.show_section(index);
        self.build_rows();
    }

    /// Selects section `index` in the navigation list and shows its title; `SEARCH` selects
    /// none. Another page than the results empties the search field.
    fn show_section(&self, index: usize) {
        if self.current.replace(index) != index {
            *self.entry.borrow_mut() = None;
            self.entry_touched.set(false);
        }
        // SAFETY: our own list box.
        unsafe { SendMessageW(self.nav.get(), LB_SETCURSEL, Some(WPARAM(index)), None) };
        let title = self.sections.borrow().get(index).map_or("", |s| s.title);
        let text = wide(title);
        // SAFETY: our own label.
        let _ = unsafe { SetWindowTextW(self.title.get(), pcwstr(&text)) };
        if index != SEARCH && !window_text(self.search.get()).is_empty() {
            // Its EN_CHANGE finds `current` changed already: `search_changed` does nothing.
            // SAFETY: our own edit.
            let _ = unsafe { SetWindowTextW(self.search.get(), PCWSTR::null()) };
        }
        // The search field of the Keyboard Shortcuts page.
        self.layout();
    }

    /// The index of section `key`, else of the first page that is not the Problems page.
    fn section_index(&self, key: Option<&str>) -> usize {
        let sections = self.sections.borrow();
        sections
            .iter()
            .position(|s| Some(s.key) == key)
            .or_else(|| {
                sections
                    .iter()
                    .position(|s| s.key != settings_model::PROBLEMS)
            })
            .unwrap_or(0)
    }

    /// The text of the search field changed: the page shows the results while it has text,
    /// and the page from before the search when it is empty again.
    fn search_changed(&self) {
        let searching = !window_text(self.search.get()).trim().is_empty();
        match (searching, self.current.get() == SEARCH) {
            (true, false) => {
                let from = self
                    .sections
                    .borrow()
                    .get(self.current.get())
                    .map(|s| s.key);
                self.search_from.set(from.unwrap_or_default());
                self.select(SEARCH);
            }
            (true, true) => self.build_rows(),
            (false, true) => self.select(self.section_index(Some(self.search_from.get()))),
            (false, false) => {}
        }
    }

    /// The rows of the results of the search field (`Config::search_options`), and the title
    /// of the page.
    fn search_page(&self) -> Vec<ConfigOption> {
        let Some(app) = self.app.upgrade() else {
            return Vec::new();
        };
        let query = window_text(self.search.get());
        let rows = settings_model::search_rows(app.ws().config(), &self.sections.borrow(), &query);
        let title = if rows.is_empty() {
            "No results"
        } else {
            "Search results"
        };
        let title = wide(title);
        // SAFETY: our own label.
        let _ = unsafe { SetWindowTextW(self.title.get(), pcwstr(&title)) };
        rows
    }

    /// A button of the search results: the row of its option on its page, or its page.
    fn open_result(&self, key: &str) {
        if let Some(option) = key.strip_prefix(settings_model::FOUND_ROW) {
            self.show_option(option);
        } else if let Some(page) = key.strip_prefix(settings_model::PAGE_ROW) {
            self.show_page(page);
            // No row has this key: `focus_row` focuses the navigation list.
            *self.focus_option.borrow_mut() = Some(key.to_owned());
        }
    }

    /// Recreate the page's controls for the current section.
    fn build_rows(&self) {
        let page = self.page.get();
        // Taken out first: destroying a focused edit sends EN_KILLFOCUS, which reads the rows.
        let old = std::mem::take(&mut *self.rows.borrow_mut());
        let named: Vec<HWND> = old
            .iter()
            .filter(|row| settings_model::is_search_row(&row.option.key))
            .map(|row| row.control)
            .collect();
        super::findbar::clear_accessible_names(&named);
        for row in old {
            // SAFETY: destroying controls this page created.
            unsafe {
                for h in [
                    Some(row.title),
                    Some(row.help),
                    Some(row.control),
                    row.extra,
                ]
                .into_iter()
                .flatten()
                {
                    let _ = DestroyWindow(h);
                }
            }
        }
        self.scroll.set(0);
        let cards = settings_model::problem_cards(&self.problems.borrow());
        let mut titles: Vec<String> = Vec::new();
        let options: Vec<ConfigOption> = if self.current.get() == SEARCH {
            self.search_page()
        } else if self.on_profiles_page() {
            let (rows, names) = self.profile_page();
            titles = names;
            rows
        } else if self.on_links_page() {
            self.links_page_rows(self.link_entry_kind.get())
        } else if let Some(kind) = self.entry_kind() {
            self.entry_rows(kind)
        } else if self.on_shortcuts_page() {
            let (rows, names) = self.shortcut_page();
            titles = names;
            rows
        } else if self.on_problems_page() {
            cards
                .iter()
                .enumerate()
                .map(|(i, card)| settings_model::problem_row(i, card))
                .collect()
        } else {
            let sections = self.sections.borrow();
            let section = sections.get(self.current.get());
            let mut rows = section.map(|s| s.options.clone()).unwrap_or_default();
            // The colours that the config sets are on the Appearance page.
            if let (Some(s), Some(app)) = (section, self.app.upgrade())
                && s.key == "appearance"
            {
                rows.extend(settings_model::color_rows(&app.ws().config().options()));
            }
            if let Some(s) = section
                && s.key == "terminal"
            {
                rows.push(settings_model::reset_all_row());
            }
            rows
        };
        let hinstance = self
            .app
            .upgrade()
            .map(|a| a.hinstance())
            .unwrap_or_default();
        let (body, small) = {
            let gdi = self.gdi.borrow();
            (gdi.body, gdi.small)
        };
        let dark = self.dark.get();
        let values = self.entry.borrow().as_ref().map(|(_, v)| v.clone());
        let mut rows = Vec::new();
        self.recording.set(None);
        for (i, option) in options.into_iter().enumerate() {
            let id = ID_ROW + (i as u16) * 4;
            match make_row(page, hinstance, id, option, body, small, dark) {
                Ok(mut row) => {
                    row.command = CommandRow::of(&row.option, values.as_ref());
                    if let Some(card) = cards
                        .get(i)
                        .filter(|_| row.option.key.starts_with(settings_model::PROBLEM_ROW))
                    {
                        let title = wide(&card.title);
                        // SAFETY: our own label.
                        let _ = unsafe { SetWindowTextW(row.title, pcwstr(&title)) };
                    }
                    if let Some(title) = titles.get(i).filter(|t| !t.is_empty()) {
                        let title = wide(title);
                        // SAFETY: our own label.
                        let _ = unsafe { SetWindowTextW(row.title, pcwstr(&title)) };
                    }
                    if matches!(
                        row.option.key.as_str(),
                        settings_model::PROFILE_SELECT | settings_model::ENTRY_SELECT
                    ) {
                        row.schemes = self.shown_profiles.borrow().clone();
                        for name in &row.schemes {
                            add_combo_item(row.control, name);
                        }
                    }
                    if matches!(row.option.kind, OptionKind::Shortcut) {
                        // SAFETY: the page's buttons live shorter than `self`, which owns the
                        // window (the same borrowed pointer as the page's GWLP_USERDATA).
                        unsafe {
                            let settings = std::ptr::from_ref(self) as usize;
                            let _ =
                                SetWindowSubclass(row.control, Some(recorder_proc), 1, settings);
                        }
                    }
                    rows.push(row);
                }
                Err(err) => log!("settings row failed: {err}"),
            }
        }
        // Each result button has the same label: its name tells which card it is.
        let names: Vec<(HWND, String)> = rows
            .iter()
            .filter(|row| settings_model::is_search_row(&row.option.key))
            .map(|row| (row.control, settings_model::result_name(&row.option)))
            .collect();
        let names: Vec<(HWND, &str)> = names.iter().map(|(h, n)| (*h, n.as_str())).collect();
        super::findbar::set_accessible_names(&names);
        *self.rows.borrow_mut() = rows;
        self.refresh_values();
        self.update_entry_page();
        self.layout_rows();
    }

    fn on_problems_page(&self) -> bool {
        self.sections
            .borrow()
            .get(self.current.get())
            .is_some_and(|s| s.key == settings_model::PROBLEMS)
    }

    fn on_profiles_page(&self) -> bool {
        self.sections
            .borrow()
            .get(self.current.get())
            .is_some_and(|s| s.key == settings_model::PROFILES)
    }

    fn on_shortcuts_page(&self) -> bool {
        self.sections
            .borrow()
            .get(self.current.get())
            .is_some_and(|s| s.key == settings_model::SHORTCUTS)
    }

    fn on_links_page(&self) -> bool {
        self.sections
            .borrow()
            .get(self.current.get())
            .is_some_and(|s| s.key == settings_model::LINKS)
    }

    /// The list that the current page edits (Triggers, or Open Links / Link Rules on Links).
    fn entry_kind(&self) -> Option<EntryKind> {
        let key = self.sections.borrow().get(self.current.get())?.key;
        if key == settings_model::LINKS {
            Some(self.link_entry_kind.get())
        } else {
            settings_model::entry_kind_of(key)
        }
    }

    /// Rows of the Links page: the `[links]` options, the list selector, and the selected list.
    fn links_page_rows(&self, kind: EntryKind) -> Vec<ConfigOption> {
        let mut rows = self
            .sections
            .borrow()
            .get(self.current.get())
            .map(|s| s.options.clone())
            .unwrap_or_default();
        rows.push(settings_model::link_entry_kind_row(kind));
        rows.extend(self.entry_rows(kind));
        rows
    }

    /// The rows of the Keyboard Shortcuts page and the titles of the actions.
    fn shortcut_page(&self) -> (Vec<ConfigOption>, Vec<String>) {
        let Some(app) = self.app.upgrade() else {
            return (Vec::new(), Vec::new());
        };
        let query = window_text(self.filter.get());
        let (infos, send_infos, can_reset, prefix, prefix_option) = {
            let ws = app.ws();
            (
                ws.search_shortcuts(&query),
                ws.send_bindings(),
                ws.has_custom_shortcuts() || ws.has_profile_keybindings(),
                ws.keybindings().prefix(),
                ws.config().option(settings_model::PREFIX_KEY),
            )
        };
        let mut rows = Vec::new();
        let mut titles = Vec::new();
        if query.trim().is_empty() {
            if let Some(prefix_option) = prefix_option {
                rows.push(prefix_option);
                titles.push(String::new());
            }
            if can_reset {
                let can_reset_send = send_infos.iter().any(|s| s.overridden);
                rows.push(settings_model::shortcuts_reset_row(can_reset_send));
                titles.push(String::new());
            }
            let (send_rows, send_titles) =
                settings_model::send_binding_rows(&send_infos, false, prefix);
            rows.extend(send_rows);
            titles.extend(send_titles);
        }
        rows.extend(settings_model::shortcut_rows(&infos));
        titles.extend(settings_model::shortcut_titles(&infos));
        *self.shortcut_infos.borrow_mut() = infos;
        (rows, titles)
    }

    /// The rows of the page of a list. The page edits the entry it edited before, else the
    /// first one.
    fn entry_rows(&self, kind: EntryKind) -> Vec<ConfigOption> {
        let Some(app) = self.app.upgrade() else {
            return Vec::new();
        };
        let ws = app.ws();
        let config = ws.config();
        let entries = config.entries(kind);
        let mut current = self.entry.borrow_mut();
        let keep = match current.as_ref() {
            Some((None, _)) => true,
            Some((Some(index), _)) => *index < entries.len(),
            None => false,
        };
        if !keep {
            *current = entries.first().map(|values| (Some(0), values.clone()));
        }
        let draft = matches!(*current, Some((None, _)));
        *self.shown_profiles.borrow_mut() = settings_model::entry_labels(config, kind, draft);
        *self.shown_entries.borrow_mut() = entries;
        settings_model::entry_page(config, kind, current.as_ref().map(|(i, v)| (*i, v)))
    }

    /// The rows of the Profiles page; the page edits the profile it edited before, else the
    /// first one.
    fn profile_page(&self) -> (Vec<ConfigOption>, Vec<String>) {
        let Some(app) = self.app.upgrade() else {
            return (Vec::new(), Vec::new());
        };
        let ws = app.ws();
        let config = ws.config();
        let names: Vec<String> = config.profiles.keys().cloned().collect();
        let profile = self
            .profile
            .borrow()
            .clone()
            .filter(|name| names.contains(name))
            .or_else(|| names.first().cloned());
        let mut rows = settings_model::profile_page(config, profile.as_deref());
        let mut titles = vec![String::new(); rows.len()];
        if let Some(ref name) = profile {
            let send_infos = ws.profile_send_bindings_info(name);
            let (send_rows, send_titles) =
                settings_model::send_binding_rows(&send_infos, true, ws.keybindings().prefix());
            rows.extend(send_rows);
            titles.extend(send_titles);
        }
        *self.profile.borrow_mut() = profile;
        *self.shown_profiles.borrow_mut() = names;
        (rows, titles)
    }

    /// Shows the Profiles page (the "Manage profiles" button of a profile option).
    pub fn show_profiles(&self) {
        self.show_page(settings_model::PROFILES);
    }

    /// Shows the page of section `key`. The rows are built again after the control that asked
    /// has handled its click.
    fn show_page(&self, key: &str) {
        let index = self.sections.borrow().iter().position(|s| s.key == key);
        if let Some(index) = index {
            // The page starts at its top: `rebuild_rows` keeps the scroll of a page of a list
            // or of shortcuts.
            self.scroll.set(0);
            self.show_section(index);
            self.post_rebuild();
        }
    }

    /// Makes a profile with a free name and edits it on the page, its name focused.
    fn new_profile(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let name = settings_model::free_profile_name(app.ws().config(), "New Profile");
        let result = app.ws().create_profile(&name);
        match result {
            Ok(()) => {
                *self.profile.borrow_mut() = Some(name);
                self.focus_name.set(true);
                self.set_status("", false);
            }
            Err(err) => self.set_status(&err.to_string(), true),
        }
        app.pump();
        self.post_rebuild();
    }

    /// The name edit lost the focus (or Enter): rename the profile if the name changed. A
    /// name that the core refuses is not written; the edit shows the name again.
    fn rename_profile(&self, index: usize, name: &str) {
        let (Some(app), Some(old)) = (self.app.upgrade(), self.profile.borrow().clone()) else {
            return;
        };
        let new = name.trim();
        if new == old {
            return;
        }
        let result = app.ws().rename_profile(&old, new);
        match result {
            Ok(()) => {
                *self.profile.borrow_mut() = Some(new.to_owned());
                self.set_status("", false);
                self.post_rebuild();
            }
            Err(err) => {
                self.set_status(&err.to_string(), true);
                if let Some(row) = self.rows.borrow().get(index) {
                    set_control_value(row);
                }
            }
        }
        app.pump();
    }

    /// Asks, then deletes the profile that the page edits.
    fn delete_profile(&self) {
        let (Some(app), Some(name)) = (self.app.upgrade(), self.profile.borrow().clone()) else {
            return;
        };
        let text = app.ws().config().profile_uses(&name).delete_text();
        if !super::dialogs::confirm_delete_profile(Some(self.hwnd()), &name, &text) {
            return;
        }
        let result = app.ws().delete_profile(&name);
        match result {
            Ok(()) => {
                *self.profile.borrow_mut() = None;
                self.set_status("", false);
            }
            Err(err) => self.set_status(&err.to_string(), true),
        }
        app.pump();
        self.post_rebuild();
    }

    fn reset_profile(&self) {
        let (Some(app), Some(name)) = (self.app.upgrade(), self.profile.borrow().clone()) else {
            return;
        };
        if !super::dialogs::confirm_reset_profile(Some(self.hwnd()), &name) {
            return;
        }
        match app.ws().reset_profile(&name) {
            Ok(()) => self.set_status("Profile reset to general settings.", false),
            Err(err) => self.set_status(&err.to_string(), true),
        }
        app.pump();
        self.post_rebuild();
    }

    fn reset_all_settings(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        if !super::dialogs::confirm_reset_all_settings(Some(self.hwnd())) {
            return;
        }
        match app.ws().reset_all_settings() {
            Ok(()) => {
                *self.profile.borrow_mut() = None;
                self.set_status("Settings reset to defaults.", false);
            }
            Err(err) => self.set_status(&err.to_string(), true),
        }
        app.pump();
        self.post_rebuild();
    }

    fn reset_keybindings(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let profile_count = app.ws().profiles_with_keybindings_count();
        let Some(include_profiles) =
            super::dialogs::confirm_reset_keybindings(Some(self.hwnd()), profile_count)
        else {
            return;
        };
        match app.ws().reset_keybindings(include_profiles) {
            Ok(()) => self.set_status("Keybindings reset to defaults.", false),
            Err(err) => self.set_status(&err.to_string(), true),
        }
        app.pump();
        self.post_rebuild();
    }

    fn reset_send_bindings(&self, profile: Option<&str>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        if !super::dialogs::confirm_reset_send_bindings(Some(self.hwnd()), profile) {
            return;
        }
        let result = match profile {
            Some(name) => app.ws().reset_profile_send_bindings(name),
            None => app.ws().reset_send_bindings(),
        };
        match result {
            Ok(()) => self.set_status("Send bindings reset.", false),
            Err(err) => self.set_status(&err.to_string(), true),
        }
        app.pump();
        self.post_rebuild();
    }

    fn edit_send_binding(&self, profile: Option<&str>, editing: Option<&SendBindingInfo>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let Some(edited) =
            super::send_dialog::show(self.hwnd(), app.hinstance(), editing, profile.is_some())
        else {
            return;
        };
        let original = editing.map(|e| e.shortcut);
        let result = match (profile, edited) {
            (None, super::send_dialog::EditedSendBinding::Send { shortcut, binding }) => {
                let mut ws = app.ws();
                if let Some(old) = original
                    && old != shortcut
                {
                    let _ = ws.remove_send_binding(old);
                }
                ws.set_send_binding(shortcut, binding)
            }
            (Some(name), super::send_dialog::EditedSendBinding::Send { shortcut, binding }) => {
                let Shortcut::Chord(chord) = shortcut else {
                    return;
                };
                let mut ws = app.ws();
                if let Some(Shortcut::Chord(old)) = original
                    && old != chord
                {
                    let _ = ws.remove_profile_send_binding(name, old);
                }
                ws.set_profile_send_binding(name, chord, Some(binding))
            }
            (Some(name), super::send_dialog::EditedSendBinding::ProfileUnbind { chord }) => {
                let mut ws = app.ws();
                if let Some(Shortcut::Chord(old)) = original
                    && old != chord
                {
                    let _ = ws.remove_profile_send_binding(name, old);
                }
                ws.set_profile_send_binding(name, chord, None)
            }
            (None, super::send_dialog::EditedSendBinding::ProfileUnbind { .. }) => Ok(()),
        };
        match result {
            Ok(()) => self.set_status("", false),
            Err(err) => self.set_status(&err.to_string(), true),
        }
        app.pump();
        self.post_rebuild();
    }

    fn send_binding_menu(&self, index: usize, profile: Option<&str>, shortcut_str: &str) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let Ok(shortcut) = shortcut_str.parse::<Shortcut>() else {
            return;
        };
        let infos = match profile {
            Some(name) => app.ws().profile_send_bindings_info(name),
            None => app.ws().send_bindings(),
        };
        let Some(info) = infos.into_iter().find(|i| i.shortcut == shortcut) else {
            return;
        };
        let button = match self.rows.borrow().get(index) {
            Some(row) => row.control,
            None => return,
        };
        let choices = settings_model::send_binding_choices(&info, profile.is_some());
        // SAFETY: modal popup menu on the UI thread; no borrow of `rows` is held.
        let command = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            for (i, (_, label)) in choices.iter().enumerate() {
                let label = wide(label);
                let _ = AppendMenuW(menu, MF_STRING, i + 1, pcwstr(&label));
            }
            let mut rect = RECT::default();
            let _ = GetWindowRect(button, &mut rect);
            let command = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN,
                rect.left,
                rect.bottom,
                None,
                self.hwnd(),
                None,
            );
            let _ = DestroyMenu(menu);
            command.0 as usize
        };
        let Some((choice, _)) = command.checked_sub(1).and_then(|i| choices.get(i)) else {
            return;
        };
        let result = match choice {
            SendBindingChoice::Edit => {
                self.edit_send_binding(profile, Some(&info));
                return;
            }
            SendBindingChoice::TogglePrimary => {
                let scope = if info.primary_only {
                    SendScope::Always
                } else {
                    SendScope::PrimaryScreen
                };
                let Ok(binding) = SendBinding::new(info.kind, info.value.as_str(), scope) else {
                    return;
                };
                match profile {
                    Some(name) => {
                        let Shortcut::Chord(chord) = info.shortcut else {
                            return;
                        };
                        app.ws()
                            .set_profile_send_binding(name, chord, Some(binding))
                    }
                    None => app.ws().set_send_binding(info.shortcut, binding),
                }
            }
            SendBindingChoice::Revert => app.ws().revert_send_binding(info.shortcut),
            SendBindingChoice::Remove => match profile {
                Some(name) => {
                    let Shortcut::Chord(chord) = info.shortcut else {
                        return;
                    };
                    app.ws().remove_profile_send_binding(name, chord)
                }
                None => app.ws().remove_send_binding(info.shortcut),
            },
        };
        match result {
            Ok(()) => self.set_status("", false),
            Err(err) => self.set_status(&err.to_string(), true),
        }
        app.pump();
        self.post_rebuild();
    }

    fn post_rebuild(&self) {
        // SAFETY: posting to our own window.
        let _ = unsafe { PostMessageW(Some(self.hwnd()), WM_REBUILD_ROWS, WPARAM(0), LPARAM(0)) };
    }

    /// `WM_REBUILD_ROWS`: build the rows again, then focus the name of a new profile.
    fn rebuild_rows(&self) {
        // A page of a list or of shortcuts stays where it was: each change builds it again.
        let scroll = self.scroll.get();
        self.build_rows();
        if self.entry_kind().is_some() || self.on_shortcuts_page() || self.current.get() == SEARCH {
            self.scroll_to(scroll);
        }
        if let Some(key) = self.focus_option.take() {
            self.focus_row(&key);
        }
        if !self.focus_name.replace(false) {
            return;
        }
        let name = self
            .rows
            .borrow()
            .iter()
            .find(|r| r.option.key == settings_model::PROFILE_NAME)
            .map(|r| r.control);
        if let Some(name) = name {
            // SAFETY: our own edit.
            unsafe {
                let _ = SetFocus(Some(name));
                SendMessageW(name, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
            }
        }
    }

    /// Scrolls the card of the option at `key` into view and focuses its control. Without such
    /// a row (a page that a search result showed, a list such as `links.rules`) the navigation
    /// list gets the focus: the control that had it is gone.
    fn focus_row(&self, key: &str) {
        let index = self.rows.borrow().iter().position(|r| r.option.key == key);
        let Some(index) = index else {
            // SAFETY: our own list box.
            let _ = unsafe { SetFocus(Some(self.nav.get())) };
            return;
        };
        let top = self.cards.borrow().get(index).map(|&(top, _)| top);
        if let Some(top) = top {
            self.scroll_to(top);
        }
        let control = self.rows.borrow().get(index).map(|r| r.control);
        if let Some(control) = control {
            // SAFETY: our own control.
            let _ = unsafe { SetFocus(Some(control)) };
        }
    }

    fn layout_rows(&self) {
        let page = self.page.get();
        let mut rect = RECT::default();
        // SAFETY: geometry of our own page.
        unsafe {
            let _ = GetClientRect(page, &mut rect);
        }
        let (pad, gap) = (self.px(PAD), self.px(CARD_GAP));
        let card_w = rect.right - 2 * pad;
        let scroll = self.scroll.get();
        let small = self.gdi.borrow().small;
        let rows = self.rows.borrow();
        let mut cards = Vec::with_capacity(rows.len());
        let mut top = 0;
        for row in rows.iter() {
            let (x, inner) = (pad + self.px(16.0), self.px(16.0));
            let command = row.command.is_some();
            // The two rows on top of the Profiles page: a control and a button, as a profile.
            let profile_row = matches!(
                row.option.key.as_str(),
                settings_model::PROFILE_SELECT
                    | settings_model::PROFILE_NAME
                    | settings_model::ENTRY_SELECT
            );
            let env = row.option.kind == OptionKind::Environment;
            let problem_row = settings_model::is_button_row(&row.option.key);
            let control_w = match row.option.kind {
                OptionKind::Bool => self.px(28.0),
                OptionKind::Profile if row.extra.is_some() => self.px(CONTROL_W + 6.0 + OPEN_W),
                _ if profile_row => self.px(CONTROL_W + 6.0 + OPEN_W),
                _ if problem_row && row.extra.is_some() => self.px(PROBLEM_W + 6.0 + OPEN_W),
                _ if problem_row => self.px(PROBLEM_W),
                _ if command || env => self.px(COMMAND_W),
                _ => self.px(CONTROL_W),
            };
            let control_x = pad + card_w - inner - control_w;
            let text_w = control_x - x - self.px(12.0);
            // Help wraps (as in Windows Settings) instead of being cut off.
            let help_h =
                text_height(row.help, small, &window_text(row.help), text_w).max(self.px(18.0));
            let mut card_h = (self.px(34.0) + help_h + self.px(12.0)).max(self.px(CARD_H));
            if env {
                card_h = card_h.max(self.px(ENV_H + 24.0));
            }
            let y = top - scroll;
            cards.push((top, card_h));
            top += card_h + gap;
            let ch = self.px(CONTROL_H);
            let control_h = if env { self.px(ENV_H) } else { ch };
            let cy = y + (card_h - control_h) / 2;
            // SAFETY: positioning our own controls.
            unsafe {
                let flags = SWP_NOZORDER | SWP_NOACTIVATE;
                let _ = SetWindowPos(
                    row.title,
                    None,
                    x,
                    y + self.px(12.0),
                    text_w,
                    self.px(20.0),
                    flags,
                );
                let _ = SetWindowPos(row.help, None, x, y + self.px(34.0), text_w, help_h, flags);
                let (w, extra_w) = match (&row.option.kind, row.extra) {
                    (OptionKind::Color, Some(_)) => (control_w - ch - self.px(6.0), ch),
                    (OptionKind::Profile, Some(_)) => (self.px(CONTROL_W), self.px(OPEN_W)),
                    (_, Some(_)) if profile_row => (self.px(CONTROL_W), self.px(OPEN_W)),
                    (_, Some(_)) if problem_row => (self.px(PROBLEM_W), self.px(OPEN_W)),
                    (_, Some(_)) if command => {
                        let button = self.px(COMMAND_BUTTON_W);
                        (control_w - button - self.px(6.0), button)
                    }
                    (OptionKind::PercentOrCount { .. }, Some(_)) => {
                        let unit = self.px(UNIT_W);
                        (control_w - unit - self.px(6.0), unit)
                    }
                    _ => (control_w, 0),
                };
                // Combo boxes take their drop-down height as the window height.
                let height = if is_combo(row.control) {
                    self.px(300.0)
                } else {
                    control_h
                };
                let _ = SetWindowPos(row.control, None, control_x, cy, w, height, flags);
                if let Some(extra) = row.extra {
                    if extra_w > 0 {
                        let extra_h = if is_combo(extra) { self.px(300.0) } else { ch };
                        let _ = SetWindowPos(
                            extra,
                            None,
                            control_x + w + self.px(6.0),
                            cy,
                            extra_w,
                            extra_h,
                            flags,
                        );
                    } else {
                        // Up-down: re-attach so it follows the edit's new position.
                        SendMessageW(
                            extra,
                            UDM_SETBUDDY,
                            Some(WPARAM(row.control.0 as usize)),
                            None,
                        );
                    }
                }
            }
        }
        drop(rows);
        *self.cards.borrow_mut() = cards;
        let content = self.content_height();
        let info = SCROLLINFO {
            cbSize: size_of::<SCROLLINFO>() as u32,
            fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
            nMin: 0,
            nMax: content,
            nPage: rect.bottom.max(0) as u32,
            nPos: scroll,
            nTrackPos: 0,
        };
        // SAFETY: our own page's scroll bar.
        unsafe {
            windows::Win32::UI::Controls::SetScrollInfo(page, SB_VERT, &info, true);
            let _ = InvalidateRect(Some(page), None, true);
        }
    }

    fn scroll_to(&self, pos: i32) {
        let page = self.page.get();
        let mut rect = RECT::default();
        // SAFETY: geometry of our own page.
        unsafe {
            let _ = GetClientRect(page, &mut rect);
        }
        let content = self.content_height();
        let pos = pos.clamp(0, (content - rect.bottom).max(0));
        if pos != self.scroll.get() {
            self.scroll.set(pos);
            self.layout_rows();
        }
    }

    /// Show the config's current values (after any change, also from the file).
    pub fn refresh_values(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        // SAFETY: plain query.
        let focus = unsafe { GetFocus() };
        let config = app.ws().config().clone();
        for row in self.rows.borrow_mut().iter_mut() {
            if let Some(fresh) = config.option(&row.option.key) {
                row.option = fresh;
            }
            if row.option.kind == OptionKind::Profile {
                row.profiles = Some(config.profile_choices(&row.option.value));
            }
        }
        // A profile combo also when focused: its selection can add or remove an entry.
        for row in self
            .rows
            .borrow()
            .iter()
            .filter(|r| r.control != focus || r.option.kind == OptionKind::Profile)
        {
            set_control_value(row);
        }
    }

    /// Re-read sections (profiles appear or disappear) after a reload, keeping the selection.
    /// A profile row's help can change, and its card height with it. The Profiles page is
    /// built again when the profiles changed.
    pub fn config_reloaded(&self) {
        let profiles_changed = self.on_profiles_page()
            && self.app.upgrade().is_some_and(|app| {
                let names: Vec<String> = app.ws().config().profiles.keys().cloned().collect();
                names != *self.shown_profiles.borrow()
            });
        if profiles_changed || self.lists_changed() || self.shortcuts_changed() {
            self.post_rebuild();
        }
        self.refresh_values();
        self.layout_rows();
        self.show_hotkey_problem();
        self.update_problems();
    }

    /// The status line names a hotkey that does not work (another app has it, or the keyboard
    /// layout has no such key), else a command that cannot start or that ended right after
    /// it started (the banner shows it too); else it is empty.
    fn show_hotkey_problem(&self) {
        let problem = self.app.upgrade().and_then(|app| {
            app.hotkey_problem().or_else(|| {
                let ws = app.ws();
                let command = ws.config_warnings_shown().iter().find(|w| {
                    w.key
                        .as_deref()
                        .is_some_and(|key| ListLabels::of(key) == ListLabels::COMMAND)
                });
                command.map(ToString::to_string)
            })
        });
        self.set_status(problem.as_deref().unwrap_or_default(), problem.is_some());
    }

    pub fn config_failed(&self, message: &str) {
        self.set_status(&format!("The config file has a problem: {message}"), true);
        self.update_problems();
    }

    fn set_status(&self, text: &str, error: bool) {
        self.status_is_error.set(error);
        let text = wide(text);
        // SAFETY: our own label.
        let _ = unsafe { SetWindowTextW(self.status.get(), pcwstr(&text)) };
    }

    // ---- committing ------------------------------------------------------------------------

    fn row_of(&self, control: HWND) -> Option<usize> {
        self.rows
            .borrow()
            .iter()
            .position(|r| r.control == control || r.extra == Some(control))
    }

    fn commit(&self, index: usize, value: ConfigValue) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let key = match self.rows.borrow().get(index) {
            Some(row) => row.option.key.clone(),
            None => return,
        };
        if key.starts_with(settings_model::ENTRY_FIELD) {
            return self.entry_commit(index, value);
        }
        let result = app.ws().set_config(&key, value);
        match result {
            Ok(()) => self.set_status("", false),
            Err(err) => {
                self.set_status(&err.to_string(), true);
                // Show what is really in effect again.
                if let Some(row) = self.rows.borrow().get(index) {
                    set_control_value(row);
                }
            }
        }
        app.pump();
    }

    /// An edit-like control lost focus (or Enter): commit its text if it changed.
    fn commit_text(&self, index: usize) {
        let (kind, default, text, changed, editor) = {
            let rows = self.rows.borrow();
            let Some(row) = rows.get(index) else { return };
            let text = match (row.option.kind, row.extra) {
                (OptionKind::PercentOrCount { .. }, Some(units)) => settings_model::extent_text(
                    &window_text(row.control),
                    combo_selection(units).unwrap_or(0),
                ),
                _ => window_text(row.control),
            };
            (
                row.option.kind,
                row.option.default.clone(),
                text.clone(),
                text != *row.committed.borrow(),
                row.option.key == settings_model::EDITOR,
            )
        };
        if !changed {
            return;
        }
        let is_name = self
            .rows
            .borrow()
            .get(index)
            .is_some_and(|row| row.option.key == settings_model::PROFILE_NAME);
        if is_name {
            return self.rename_profile(index, &text);
        }
        if let Some(row) = self.rows.borrow().get(index) {
            *row.committed.borrow_mut() = text.clone();
            set_command_label(row, &text);
        }
        // A field of an entry: the form checks it, and keeps its spaces.
        if self.is_entry_field(index) {
            return self.entry_commit(index, ConfigValue::Text(text));
        }
        // An editor command that cannot run is not written.
        if editor && let Some(problem) = settings_model::command_problem(&text) {
            self.set_status(&problem, true);
            return;
        }
        match settings_model::parse_text(kind, &text, &default) {
            Ok(value) => self.check_then_commit(index, value),
            Err(message) => self.set_status(&message, true),
        }
    }

    /// Commit `value`; when it starts a command with a new program, only after a check on a
    /// worker thread (it can wait for the file system) finds that program.
    fn check_then_commit(&self, index: usize, value: ConfigValue) {
        let (key, program) = match self.rows.borrow().get(index) {
            Some(row) => (
                row.option.key.clone(),
                settings_model::program_to_check(&row.option, &value),
            ),
            None => return,
        };
        let (Some(program), Some(app)) = (program, self.app.upgrade()) else {
            return self.commit(index, value);
        };
        let check = self.checks.get() + 1;
        self.checks.set(check);
        let config = app.ws().config().clone();
        let checked = self.checked.clone();
        let hwnd = self.hwnd().0 as isize;
        std::thread::spawn(move || {
            let found = config.find_program(None, &program).map(|_| ());
            let split = split_command_line(&program)
                .filter(|words| found.is_err() && config.find_program(None, &words[0]).is_ok());
            *checked.lock().unwrap_or_else(PoisonError::into_inner) = Some(ProgramChecked {
                check,
                index,
                key,
                program,
                value,
                found,
                split,
            });
            // SAFETY: posting to the settings window from another thread; a window that
            // closed meanwhile only makes the post fail.
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(hwnd as _)),
                    WM_PROGRAM_CHECKED,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        });
    }

    /// The newest program check finished: commit, or say why the program cannot start (the
    /// edit keeps the text). A check that did not run commits too.
    fn program_checked(&self) {
        let checked = self
            .checked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(checked) = checked.filter(|c| c.check == self.checks.get()) else {
            return;
        };
        let same_row = self
            .rows
            .borrow()
            .get(checked.index)
            .is_some_and(|row| row.option.key == checked.key);
        if !same_row {
            return;
        }
        match checked.found {
            Err(error) if !matches!(error, ProgramError::Unchecked(_)) => self.set_status(
                &settings_model::program_problem(
                    &checked.key,
                    &checked.program,
                    &error,
                    checked.split.as_deref(),
                ),
                true,
            ),
            _ => self.commit(checked.index, checked.value),
        }
    }

    fn on_command(&self, control: HWND, code: u32) {
        let Some(index) = self.row_of(control) else {
            return;
        };
        let (kind, is_extra, key, command) = {
            let rows = self.rows.borrow();
            let row = &rows[index];
            (
                row.option.kind,
                row.extra == Some(control),
                row.option.key.clone(),
                row.command,
            )
        };
        if let Some(color) = key.strip_prefix(settings_model::COLOR_ROW) {
            if code == BN_CLICKED {
                self.remove_color(color);
            }
            return;
        }
        if key.starts_with(settings_model::PROBLEM_ROW) {
            if code == BN_CLICKED {
                self.problem_clicked(index, is_extra);
            }
            return;
        }
        if settings_model::is_search_row(&key) {
            if code == BN_CLICKED {
                self.open_result(&key);
            }
            return;
        }
        if key.starts_with(settings_model::ENTRY_FIELD) && code == EN_CHANGE {
            // Typing: the form shows what is wrong now; the entry is written when the field
            // loses the focus.
            // SAFETY: plain query.
            if unsafe { GetFocus() } == control {
                self.entry_typing(index);
            }
            return;
        }
        if settings_model::is_entry_button_row(&key) {
            if code == BN_CLICKED {
                self.entry_button(&key, is_extra);
            }
            return;
        }
        if key.starts_with(settings_model::SHORTCUT_ROW) {
            if code == BN_CLICKED {
                self.shortcut_menu(index);
            }
            return;
        }
        if key == settings_model::RESET_ALL_ROW {
            if code == BN_CLICKED {
                self.reset_all_settings();
            }
            return;
        }
        if key == settings_model::PROFILE_RESET {
            if code == BN_CLICKED {
                self.reset_profile();
            }
            return;
        }
        if key == settings_model::SHORTCUTS_RESET {
            if code == BN_CLICKED {
                if is_extra {
                    self.reset_send_bindings(None);
                } else {
                    self.reset_keybindings();
                }
            }
            return;
        }
        if key == settings_model::SEND_ADD {
            if code == BN_CLICKED {
                if is_extra {
                    self.reset_send_bindings(None);
                } else {
                    self.edit_send_binding(None, None);
                }
            }
            return;
        }
        if key == settings_model::PROFILE_SEND_ADD {
            if code == BN_CLICKED {
                let profile = self.profile.borrow().clone();
                if let Some(name) = profile {
                    if is_extra {
                        self.reset_send_bindings(Some(&name));
                    } else {
                        self.edit_send_binding(Some(&name), None);
                    }
                }
            }
            return;
        }
        if let Some(shortcut) = key.strip_prefix(settings_model::SEND_ROW) {
            if code == BN_CLICKED {
                self.send_binding_menu(index, None, shortcut);
            }
            return;
        }
        if let Some(shortcut) = key.strip_prefix(settings_model::PROFILE_SEND_ROW) {
            if code == BN_CLICKED
                && let Some(name) = self.profile.borrow().clone()
            {
                self.send_binding_menu(index, Some(&name), shortcut);
            }
            return;
        }
        match (kind, code) {
            (_, BN_CLICKED) if is_extra && command.is_some() => self.choose_command(index),
            (_, BN_CLICKED) if is_extra && key == settings_model::PROFILE_SELECT => {
                self.new_profile()
            }
            (_, BN_CLICKED) if is_extra && key == settings_model::PROFILE_NAME => {
                self.delete_profile()
            }
            (_, BN_CLICKED) if is_extra && key == settings_model::ENTRY_SELECT => self.new_entry(),
            (_, CBN_SELCHANGE) if key == settings_model::ENTRY_SELECT => {
                if let Some(selected) = combo_selection(control) {
                    self.select_entry(selected);
                }
            }
            (_, CBN_SELCHANGE) if key == settings_model::PROFILE_SELECT => {
                let name = combo_selection(control)
                    .and_then(|i| self.rows.borrow()[index].schemes.get(i).cloned());
                if name.is_some() {
                    *self.profile.borrow_mut() = name;
                    self.post_rebuild();
                }
            }
            (OptionKind::Bool, BN_CLICKED) => {
                // SAFETY: our own checkbox.
                let state = unsafe { SendMessageW(control, BM_GETCHECK, None, None) }.0;
                self.commit(index, settings_model::switch_value(state as usize));
            }
            (OptionKind::Choice(choices), CBN_SELCHANGE)
                if key == settings_model::LINK_ENTRY_KIND =>
            {
                if let Some(choice) = combo_selection(control).and_then(|i| choices.get(i)) {
                    self.link_entry_kind
                        .set(settings_model::link_entry_kind_from_value(choice.value));
                    *self.entry.borrow_mut() = None;
                    self.entry_touched.set(false);
                    self.post_rebuild();
                }
            }
            (OptionKind::Choice(_), CBN_SELCHANGE) => {
                let value = combo_selection(control).and_then(|i| {
                    let entries = settings_model::choice_entries(&self.rows.borrow()[index].option);
                    entries.into_iter().nth(i).map(|(value, _)| value)
                });
                if let Some(value) = value {
                    self.commit(index, value);
                }
            }
            (OptionKind::ColorScheme, CBN_SELCHANGE) => {
                let name = combo_selection(control)
                    .and_then(|i| self.rows.borrow()[index].schemes.get(i).cloned());
                match name {
                    // "Not set" of a field of a profile.
                    Some(name) if name.is_empty() => self.commit(index, ConfigValue::Unset),
                    Some(name) => self.commit(index, ConfigValue::Text(name)),
                    None => {}
                }
            }
            (OptionKind::FontFamily, CBN_SELCHANGE) => {
                if let Some(text) = combo_selection(control).map(|i| combo_item_text(control, i)) {
                    if let Some(row) = self.rows.borrow().get(index) {
                        *row.committed.borrow_mut() = text.clone();
                    }
                    self.commit(index, ConfigValue::Text(text));
                }
            }
            (OptionKind::Profile, CBN_SELCHANGE) => {
                // The missing entry writes nothing.
                let value = combo_selection(control).and_then(|i| {
                    self.rows.borrow()[index]
                        .profiles
                        .as_ref()
                        .and_then(|p| p.value(i))
                });
                if let Some(value) = value {
                    self.commit(index, value);
                }
            }
            (OptionKind::Profile, BN_CLICKED) if is_extra => self.show_profiles(),
            // Another unit for the number in the edit; nothing with an empty edit.
            (OptionKind::PercentOrCount { .. }, CBN_SELCHANGE) if is_extra => {
                self.commit_text(index)
            }
            (OptionKind::FontFamily, CBN_KILLFOCUS) => self.commit_text(index),
            (OptionKind::Shortcut, BN_CLICKED) => self.start_recording(index),
            (OptionKind::Color, BN_CLICKED) if is_extra => self.pick_color(index),
            (_, EN_KILLFOCUS) => self.commit_text(index),
            _ => {}
        }
    }

    // ---- Problems page ---------------------------------------------------------------------

    /// A button of card `index` of the Problems page: its fix, the row of its option, or the
    /// config file; `show`: its second button, "Show setting".
    /// "Remove" of a colour that the config sets: the core's writer removes it from the file.
    fn remove_color(&self, key: &str) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let result = app.ws().set_config(key, ConfigValue::Unset);
        match result {
            Ok(()) => self.set_status("", false),
            Err(err) => self.set_status(&err.to_string(), true),
        }
        app.pump();
        self.post_rebuild();
    }

    fn problem_clicked(&self, index: usize, show: bool) {
        let Some(card) = settings_model::problem_cards(&self.problems.borrow())
            .into_iter()
            .nth(index)
        else {
            return;
        };
        let action = match (show, card.show) {
            (true, Some(key)) => ProblemAction::ShowSetting(key),
            _ => card.action,
        };
        match action {
            ProblemAction::Fix(fix) => {
                let Some(app) = self.app.upgrade() else {
                    return;
                };
                // The reload that follows builds the cards again, after this click.
                match app.fix_config_problem(self.hwnd(), &fix) {
                    Ok(true) => self.set_status("", false),
                    Ok(false) => {}
                    Err(err) => self.set_status(&err.to_string(), true),
                }
            }
            ProblemAction::ShowSetting(key) => self.show_option(&key),
            ProblemAction::OpenConfig => self.open_config_file(),
        }
    }

    /// Shows the row of the option at `key` with the focus in it; a field of a profile on the
    /// Profiles page of its profile, a list on its page.
    fn show_option(&self, key: &str) {
        let index = settings_model::page_of(&self.sections.borrow(), key);
        if let Some((profile, _)) = pytty_core::config::split_profile_key(key) {
            *self.profile.borrow_mut() = Some(profile);
        }
        if key == EntryKind::LinkOpen.key() {
            self.link_entry_kind.set(EntryKind::LinkOpen);
            *self.entry.borrow_mut() = None;
            self.entry_touched.set(false);
        } else if key == EntryKind::LinkRule.key() {
            self.link_entry_kind.set(EntryKind::LinkRule);
            *self.entry.borrow_mut() = None;
            self.entry_touched.set(false);
        }
        if let Some(index) = index {
            self.scroll.set(0);
            self.show_section(index);
            *self.focus_option.borrow_mut() = Some(key.to_owned());
            self.post_rebuild();
        }
    }

    /// Shows the Problems page ("Show Problems" of the banner).
    pub fn show_problems(&self) {
        self.show_page(settings_model::PROBLEMS);
    }

    /// After a load: the Problems page shows the problems of the config, and the navigation
    /// list has the page only while there are problems. The cards are built again after the
    /// message that changed them (a click on a card).
    fn update_problems(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let problems = app.ws().config_problems();
        if *self.problems.borrow() == problems {
            return;
        }
        let had = !self.problems.borrow().is_empty();
        let on_page = self.on_problems_page();
        let empty = problems.is_empty();
        *self.problems.borrow_mut() = problems;
        if had == empty {
            let current = self
                .sections
                .borrow()
                .get(self.current.get())
                .map(|s| s.key);
            self.load_sections();
            let index = match self.current.get() {
                SEARCH => SEARCH,
                _ => self.section_index(current),
            };
            self.show_section(index);
            self.post_rebuild();
            if on_page && empty {
                self.set_status("The configuration file has no problems now.", false);
            }
        } else if on_page {
            self.post_rebuild();
        }
        // The count in the navigation list.
        // SAFETY: our own list box.
        let _ = unsafe { InvalidateRect(Some(self.nav.get()), None, true) };
    }

    // ---- Triggers, Link Rules and Open Links -----------------------------------------------

    /// Whether row `index` is a field of an entry.
    fn is_entry_field(&self, index: usize) -> bool {
        self.rows
            .borrow()
            .get(index)
            .is_some_and(|r| r.option.key.starts_with(settings_model::ENTRY_FIELD))
    }

    /// The kind and the place in `kind.fields()` of the field that row `index` edits.
    fn entry_field_at(&self, index: usize) -> Option<(EntryKind, usize)> {
        let kind = self.entry_kind()?;
        let rows = self.rows.borrow();
        let key = rows
            .get(index)?
            .option
            .key
            .strip_prefix(settings_model::ENTRY_FIELD)?;
        Some((kind, kind.fields().iter().position(|f| f.key == key)?))
    }

    /// The entries of the file are not the entries that the page shows (a change of the
    /// file, or the write of this page): the selected entry shows the file's values again.
    fn lists_changed(&self) -> bool {
        let (Some(kind), Some(app)) = (self.entry_kind(), self.app.upgrade()) else {
            return false;
        };
        let entries = app.ws().config().entries(kind);
        if entries == *self.shown_entries.borrow() {
            return false;
        }
        let mut current = self.entry.borrow_mut();
        let saved = match current.as_ref() {
            Some((Some(index), _)) => Some(entries.get(*index).cloned()),
            _ => None,
        };
        match saved {
            Some(Some(saved)) => *current = Some((current.as_ref().and_then(|c| c.0), saved)),
            Some(None) => *current = None,
            None => {}
        }
        true
    }

    /// The shortcuts of the file are not the ones that the page shows.
    fn shortcuts_changed(&self) -> bool {
        let Some(app) = self.app.upgrade().filter(|_| self.on_shortcuts_page()) else {
            return false;
        };
        let query = window_text(self.filter.get());
        let now = app.ws().search_shortcuts(&query);
        let shown = self.shortcut_infos.borrow();
        now.iter()
            .map(|i| &i.chords)
            .ne(shown.iter().map(|i| &i.chords))
    }

    /// A field of the entry changed (a control committed): store it, and write the entry
    /// when it has no problem. A new entry waits for its button.
    fn entry_commit(&self, index: usize, value: ConfigValue) {
        let Some((kind, at)) = self.entry_field_at(index) else {
            return;
        };
        let new = settings_model::entry_value(&kind.fields()[at], &value);
        self.change_entry(kind, |values| values[at] = new);
    }

    /// Changes the form, and writes the entry as [`Self::entry_commit`] does.
    fn change_entry(&self, kind: EntryKind, change: impl FnOnce(&mut EntryValues)) {
        {
            let mut current = self.entry.borrow_mut();
            let Some((_, values)) = current.as_mut() else {
                return;
            };
            let before = values.clone();
            change(values);
            if *values == before {
                return;
            }
            settings_model::hide_unused(kind, values);
        }
        self.entry_touched.set(true);
        self.save_entry(kind);
    }

    /// Writes the entry that the form shows when it has no problem; else shows the problem.
    fn save_entry(&self, kind: EntryKind) {
        let (Some(app), Some((index, values))) = (self.app.upgrade(), self.entry.borrow().clone())
        else {
            return;
        };
        let problems = settings_model::entry_problems(app.ws().config(), kind, &values);
        let result = index
            .filter(|_| problems.is_empty())
            .map(|index| app.ws().set_entry(kind, index, &values));
        // Before the reload: it finds the entries in the rows, and does not build them again.
        if !self.update_entry_rows(kind) {
            self.post_rebuild();
        }
        self.show_entry_problems(&problems);
        match result {
            Some(Ok(())) => self.set_status("", false),
            Some(Err(err)) => self.set_status(&err.to_string(), true),
            None => return,
        }
        app.pump();
    }

    /// Gives the rows the values of the form; their controls stay, and with them the focus.
    /// False when the page needs other rows.
    fn update_entry_rows(&self, kind: EntryKind) -> bool {
        let options = if self.on_links_page() {
            self.links_page_rows(kind)
        } else {
            self.entry_rows(kind)
        };
        let values = self.entry.borrow().as_ref().map(|(_, v)| v.clone());
        {
            let mut rows = self.rows.borrow_mut();
            if !rows
                .iter()
                .map(|row| &row.option.key)
                .eq(options.iter().map(|option| &option.key))
            {
                return false;
            }
            for (row, option) in rows.iter_mut().zip(options) {
                if option.key == settings_model::ENTRY_SELECT {
                    row.schemes = self.shown_profiles.borrow().clone();
                }
                row.command = CommandRow::of(&option, values.as_ref());
                row.option = option;
            }
        }
        for row in self.rows.borrow().iter() {
            if row.command.is_some() {
                // The programs depend on the kind of link, a field of its own.
                set_command_label(row, &window_text(row.control));
            }
            if row.option.key == settings_model::ENTRY_SELECT {
                // SAFETY: our own combo.
                unsafe { SendMessageW(row.control, CB_RESETCONTENT, None, None) };
                for name in &row.schemes {
                    add_combo_item(row.control, name);
                }
                set_control_value(row);
            }
        }
        true
    }

    /// A text field of the entry changes: show the problems of the form with the text. A
    /// program is looked for when its field loses the focus.
    fn entry_typing(&self, index: usize) {
        let (Some((kind, at)), Some(app)) = (self.entry_field_at(index), self.app.upgrade()) else {
            return;
        };
        let text = window_text(self.rows.borrow()[index].control);
        let Some((_, mut values)) = self.entry.borrow().clone() else {
            return;
        };
        values[at] = settings_model::entry_value(&kind.fields()[at], &ConfigValue::Text(text));
        settings_model::hide_unused(kind, &mut values);
        self.entry_touched.set(true);
        let problems = app.ws().config().check_entry(kind, &values);
        self.show_entry_problems(&problems);
    }

    /// The help of each field of the form tells its problem, in the error colour; a field
    /// without a problem shows its help. Nothing before the user changed the form.
    fn show_entry_problems(&self, problems: &[FieldProblem]) {
        let problems = if self.entry_touched.get() {
            problems
        } else {
            &[]
        };
        let mut changed = false;
        for row in self.rows.borrow().iter() {
            let Some(key) = row.option.key.strip_prefix(settings_model::ENTRY_FIELD) else {
                continue;
            };
            let problem = problems.iter().find(|p| p.field == key);
            let text = match problem {
                Some(problem) => problem.message.clone(),
                None => settings_model::help_text(&row.option, row.profiles.as_ref()),
            };
            row.problem.set(problem.is_some());
            if window_text(row.help) != text {
                let text = wide(&text);
                // SAFETY: our own label.
                let _ = unsafe { SetWindowTextW(row.help, pcwstr(&text)) };
                changed = true;
            }
        }
        if changed {
            self.layout_rows();
        }
    }

    /// The buttons of the order and the add row depend on the entry; the problems show again
    /// after the rows were built.
    fn update_entry_page(&self) {
        let (Some(kind), Some(app)) = (self.entry_kind(), self.app.upgrade()) else {
            return;
        };
        let (index, count) = (
            self.entry.borrow().as_ref().and_then(|(i, _)| *i),
            self.shown_entries.borrow().len(),
        );
        for row in self.rows.borrow().iter() {
            if row.option.key == settings_model::ENTRY_ORDER {
                // SAFETY: our own buttons.
                unsafe {
                    let _ = EnableWindow(row.control, index.is_some_and(|i| i > 0));
                    if let Some(down) = row.extra {
                        let _ = EnableWindow(down, index.is_some_and(|i| i + 1 < count));
                    }
                }
            }
        }
        let values = self.entry.borrow().as_ref().map(|(_, v)| v.clone());
        if let Some(values) = values.filter(|_| self.entry_touched.get()) {
            let problems = settings_model::entry_problems(app.ws().config(), kind, &values);
            self.show_entry_problems(&problems);
        }
    }

    /// An entry of the drop-down: the page edits it.
    fn select_entry(&self, selected: usize) {
        let (Some(kind), Some(app)) = (self.entry_kind(), self.app.upgrade()) else {
            return;
        };
        let entries = app.ws().config().entries(kind);
        // The last item of the drop-down is the new entry, which is selected already.
        let Some(values) = entries.get(selected) else {
            return;
        };
        *self.entry.borrow_mut() = Some((Some(selected), values.clone()));
        self.entry_touched.set(false);
        self.post_rebuild();
    }

    /// "New trigger": an empty form, its first field focused. The entry is written by "Add".
    fn new_entry(&self) {
        let Some(kind) = self.entry_kind() else {
            return;
        };
        *self.entry.borrow_mut() = Some((None, kind.empty_values()));
        self.entry_touched.set(false);
        self.set_status("", false);
        *self.focus_option.borrow_mut() = kind
            .fields()
            .first()
            .map(|f| format!("{}{}", settings_model::ENTRY_FIELD, f.key));
        self.post_rebuild();
    }

    fn entry_button(&self, key: &str, second: bool) {
        match (key, second) {
            (settings_model::ENTRY_ORDER, false) => self.move_entry(-1),
            (settings_model::ENTRY_ORDER, true) => self.move_entry(1),
            (settings_model::ENTRY_REMOVE, _) => self.remove_entry(),
            (settings_model::ENTRY_ADD, _) => self.add_entry(),
            _ => {}
        }
    }

    /// Writes the new entry at the end of the list, if the form has no problem; else the
    /// form shows it.
    fn add_entry(&self) {
        let (Some(kind), Some(app), Some((None, values))) = (
            self.entry_kind(),
            self.app.upgrade(),
            self.entry.borrow().clone(),
        ) else {
            return;
        };
        let problems = settings_model::entry_problems(app.ws().config(), kind, &values);
        if !problems.is_empty() {
            self.entry_touched.set(true);
            self.show_entry_problems(&problems);
            return;
        }
        let next = app.ws().config().entries(kind).len();
        let result = app.ws().add_entry(kind, &values);
        match result {
            Ok(()) => {
                *self.entry.borrow_mut() = Some((Some(next), values));
                self.entry_touched.set(false);
                self.set_status("", false);
            }
            Err(err) => self.set_status(&err.to_string(), true),
        }
        app.pump();
        self.post_rebuild();
    }

    /// Moves the entry one place up (`-1`) or down (`1`).
    fn move_entry(&self, step: isize) {
        let (Some(kind), Some(app), Some((Some(from), values))) = (
            self.entry_kind(),
            self.app.upgrade(),
            self.entry.borrow().clone(),
        ) else {
            return;
        };
        let Some(to) = from.checked_add_signed(step) else {
            return;
        };
        let result = app.ws().move_entry(kind, from, to);
        match result {
            Ok(()) => {
                *self.entry.borrow_mut() = Some((Some(to), values));
                self.set_status("", false);
            }
            Err(err) => self.set_status(&err.to_string(), true),
        }
        app.pump();
        self.post_rebuild();
    }

    /// Asks, then removes the entry that the page edits.
    fn remove_entry(&self) {
        let (Some(kind), Some(app), Some((Some(index), _))) = (
            self.entry_kind(),
            self.app.upgrade(),
            self.entry.borrow().clone(),
        ) else {
            return;
        };
        let Some(saved) = app.ws().config().entries(kind).get(index).cloned() else {
            return;
        };
        let title = app.ws().config().entry_summary(kind, &saved).0;
        let (heading, text) = settings_model::remove_entry_text(kind, &title);
        if !super::dialogs::confirm_remove(Some(self.hwnd()), &heading, &text) {
            return;
        }
        let result = app.ws().delete_entry(kind, index);
        match result {
            Ok(()) => {
                *self.entry.borrow_mut() = None;
                self.entry_touched.set(false);
                self.set_status("", false);
            }
            Err(err) => self.set_status(&err.to_string(), true),
        }
        app.pump();
        self.post_rebuild();
    }

    // ---- Keyboard Shortcuts ----------------------------------------------------------------

    /// The button of an action: a menu with change and remove for each of its shortcuts, add
    /// another, and revert to the default.
    fn shortcut_menu(&self, index: usize) {
        let (button, id) = {
            let rows = self.rows.borrow();
            let Some(row) = rows.get(index) else { return };
            let key = row.option.key.strip_prefix(settings_model::SHORTCUT_ROW);
            (row.control, key.unwrap_or_default().to_owned())
        };
        let Some(info) = self
            .shortcut_infos
            .borrow()
            .iter()
            .find(|i| i.id == id)
            .cloned()
        else {
            return;
        };
        let choices = settings_model::shortcut_choices(&info);
        // SAFETY: a popup menu of our own, shown modally on the UI thread; no borrow of
        // `rows` is held while it runs.
        let command = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            for (i, (_, label)) in choices.iter().enumerate() {
                let label = wide(label);
                let _ = AppendMenuW(menu, MF_STRING, i + 1, pcwstr(&label));
            }
            let mut rect = RECT::default();
            let _ = GetWindowRect(button, &mut rect);
            let command = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN,
                rect.left,
                rect.bottom,
                None,
                self.hwnd(),
                None,
            );
            let _ = DestroyMenu(menu);
            command.0 as usize
        };
        let Some((choice, _)) = command.checked_sub(1).and_then(|i| choices.get(i)) else {
            return;
        };
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let result = match choice {
            ShortcutChoice::Change(_) | ShortcutChoice::Add => {
                *self.shortcut_op.borrow_mut() = Some(choice.clone());
                return self.start_recording(index);
            }
            ShortcutChoice::Remove(chord) => app.ws().remove_shortcut(info.action, *chord),
            ShortcutChoice::RemoveSequence(sequence) => {
                app.ws().remove_sequence(info.action, *sequence)
            }
            ShortcutChoice::Revert => app.ws().revert_shortcut(info.action),
        };
        match result {
            Ok(()) => self.set_status("", false),
            Err(err) => self.set_status(&err.to_string(), true),
        }
        app.pump();
        self.post_rebuild();
    }

    /// The recorded key press (`None`: Backspace or Delete) of the action of row `index`
    /// goes where the menu said: it replaces a shortcut, or is one more.
    fn record_shortcut(&self, index: usize, chord: Option<KeyChord>) {
        let Some(op) = self.shortcut_op.take() else {
            return;
        };
        self.recording.set(None);
        let (Some(app), Some(id)) = (
            self.app.upgrade(),
            self.rows.borrow().get(index).map(|r| {
                r.option
                    .key
                    .strip_prefix(settings_model::SHORTCUT_ROW)
                    .unwrap_or_default()
                    .to_owned()
            }),
        ) else {
            return;
        };
        let Some(info) = self
            .shortcut_infos
            .borrow()
            .iter()
            .find(|i| i.id == id)
            .cloned()
        else {
            return;
        };
        let action = info.action;
        let (result, moved) = {
            let mut ws = app.ws();
            let moved = chord.and_then(|c| match ws.chord_use(&c)? {
                ChordUse::Action(owner) if owner != action => Some(
                    settings_model::shortcut_moved_text(&c, &owner.title(), &info.title),
                ),
                ChordUse::Send(send) => Some(settings_model::shortcut_moved_text(
                    &c,
                    &send.summary(),
                    &info.title,
                )),
                used => settings_model::chord_use_text(&c, used),
            });
            let result = match (op, chord) {
                (ShortcutChoice::Change(old), None) => ws.remove_shortcut(action, old),
                (ShortcutChoice::Change(old), Some(new)) if old == new => Ok(()),
                (ShortcutChoice::Change(old), Some(new)) if info.chords.first() == Some(&old) => {
                    ws.set_shortcut(action, Some(new))
                }
                (ShortcutChoice::Change(old), Some(new)) => ws
                    .remove_shortcut(action, old)
                    .and_then(|()| ws.add_shortcut(action, new)),
                (ShortcutChoice::Add, Some(new)) => ws.add_shortcut(action, new),
                _ => Ok(()),
            };
            (result, moved)
        };
        match result {
            Ok(()) => self.set_status(moved.as_deref().unwrap_or_default(), false),
            Err(err) => self.set_status(&err.to_string(), true),
        }
        app.pump();
        self.post_rebuild();
    }

    // ---- shortcut recorder -----------------------------------------------------------------

    /// The shortcut button of row `index` records the next key press with a modifier.
    fn start_recording(&self, index: usize) {
        let Some(button) = self.rows.borrow().get(index).map(|r| r.control) else {
            return;
        };
        self.recording.set(Some(index));
        let text = wide("Press a shortcut\u{2026}");
        // SAFETY: our own button.
        unsafe {
            let _ = SetWindowTextW(button, pcwstr(&text));
            let _ = SetFocus(Some(button));
        }
        let text = match self.shortcut_op.borrow().as_ref() {
            Some(ShortcutChoice::Change(_)) => {
                "Press the new key combination. Escape cancels, Backspace removes the shortcut."
            }
            Some(_) => "Press the key combination to add. Escape cancels.",
            None => self
                .rows
                .borrow()
                .get(index)
                .map_or("", |row| settings_model::recording_hint(&row.option.key)),
        };
        self.set_status(text, false);
    }

    /// The button shows the shortcut in effect again.
    fn stop_recording(&self) {
        self.shortcut_op.take();
        if let Some(index) = self.recording.take()
            && let Some(row) = self.rows.borrow().get(index)
        {
            set_control_value(row);
        }
    }

    /// The messages of a shortcut button while it records; `None` for the default handling.
    fn recorder_message(&self, button: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        let index = self.recording.get()?;
        if self.rows.borrow().get(index).map(|r| r.control) != Some(button) {
            return None;
        }
        match msg {
            // Tab, Enter and Escape too: the message loop's IsDialogMessage asks first.
            WM_GETDLGCODE => Some(LRESULT(DLGC_WANTALLKEYS as isize)),
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                self.record_key(index, button, wp, lp);
                Some(LRESULT(0))
            }
            // No beeps, and Alt does not open the window menu.
            WM_KEYUP | WM_SYSKEYUP | WM_CHAR | WM_SYSCHAR | WM_DEADCHAR | WM_SYSDEADCHAR => {
                Some(LRESULT(0))
            }
            WM_KILLFOCUS => {
                self.stop_recording();
                self.show_hotkey_problem();
                None
            }
            _ => None,
        }
    }

    /// Escape cancels, Backspace or Delete turns the shortcut off, a modifier alone waits for
    /// the key; any other key press becomes the shortcut, unless it would take a key that
    /// programs in the terminal need.
    fn record_key(&self, index: usize, button: HWND, wp: WPARAM, lp: LPARAM) {
        let plain = input::mod_state().mods().binding_mods().is_empty();
        let vk = VIRTUAL_KEY(wp.0 as u16);
        if plain && vk == VK_ESCAPE {
            self.stop_recording();
            self.show_hotkey_problem();
            return;
        }
        if self.shortcut_op.borrow().is_some() {
            let chord = if plain && (vk == VK_BACK || vk == VK_DELETE) {
                None
            } else {
                let KeyDown::Event(event) = input::key_down(button, wp, lp) else {
                    return;
                };
                let Some(chord) = KeyChord::from_key_event(&event) else {
                    return;
                };
                match settings_model::recorded_chord(chord) {
                    Ok(chord) => Some(chord),
                    Err(message) => {
                        self.set_status(&message, true);
                        return;
                    }
                }
            };
            return self.record_shortcut(index, chord);
        }
        let value = if plain && (vk == VK_BACK || vk == VK_DELETE) {
            ConfigValue::Text(String::new())
        } else {
            let KeyDown::Event(event) = input::key_down(button, wp, lp) else {
                return;
            };
            let Some(chord) = KeyChord::from_key_event(&event) else {
                return;
            };
            match settings_model::recorded_shortcut(chord) {
                Ok(value) => value,
                Err(message) => {
                    self.set_status(&message, true);
                    return;
                }
            }
        };
        self.recording.set(None);
        let taken = self.prefix_taken(index, &value);
        // On success the reload shows why the new hotkey does not work, if it does not.
        self.commit(index, value);
        if let Some(row) = self.rows.borrow().get(index) {
            set_control_value(row);
        }
        if !self.status_is_error.get() {
            match taken {
                Some(text) => self.set_status(&text, false),
                None => self.name_hidden_shortcut(),
            }
        }
    }

    /// For the prefix row: the action that loses its shortcut to the new prefix `value`, as
    /// the text of the status line (a default shortcut gives way with no config problem).
    fn prefix_taken(&self, index: usize, value: &ConfigValue) -> Option<String> {
        let is_prefix = self
            .rows
            .borrow()
            .get(index)
            .is_some_and(|row| row.option.key == settings_model::PREFIX_KEY);
        let ConfigValue::Text(text) = value else {
            return None;
        };
        let chord = text.parse::<KeyChord>().ok().filter(|_| is_prefix)?;
        match self.app.upgrade()?.ws().chord_use(&chord)? {
            ChordUse::Action(owner) => {
                Some(settings_model::prefix_taken_text(&chord, &owner.title()))
            }
            ChordUse::Send(send) => {
                Some(settings_model::prefix_taken_text(&chord, &send.summary()))
            }
            _ => None,
        }
    }

    /// The status line names the pytty shortcut that the hotkey takes first, if there is one.
    fn name_hidden_shortcut(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let shortcut = app.ws().config().hotkey.shortcut.clone();
        let Ok(chord) = shortcut.parse::<KeyChord>() else {
            return;
        };
        let used = app
            .ws()
            .chord_use(&chord)
            .filter(|used| *used != ChordUse::Action(Action::ToggleHotkeyWindow));
        if let Some(used) = used {
            self.set_status(&settings_model::hidden_use_text(&chord, used), false);
        }
    }

    fn pick_color(&self, index: usize) {
        static mut CUSTOM: [COLORREF; 16] = [COLORREF(0x00FF_FFFF); 16];
        let (edit, current) = {
            let rows = self.rows.borrow();
            (
                rows[index].control,
                parse_hex(&window_text(rows[index].control)).unwrap_or_default(),
            )
        };
        let mut cc = CHOOSECOLORW {
            lStructSize: size_of::<CHOOSECOLORW>() as u32,
            hwndOwner: self.hwnd(),
            rgbResult: current,
            // The dialog's custom-colour slots (only touched on the UI thread).
            lpCustColors: (&raw mut CUSTOM).cast(),
            Flags: CC_RGBINIT | CC_FULLOPEN,
            ..Default::default()
        };
        // SAFETY: modal system dialog with a valid struct.
        if unsafe { ChooseColorW(&mut cc) }.as_bool() {
            let c = cc.rgbResult.0;
            let hex = format!(
                "#{:02x}{:02x}{:02x}",
                c & 0xFF,
                (c >> 8) & 0xFF,
                (c >> 16) & 0xFF
            );
            let text = wide(&hex);
            // SAFETY: our own edit.
            let _ = unsafe { SetWindowTextW(edit, pcwstr(&text)) };
            self.commit_text(index);
        }
    }

    fn open_config_file(&self) {
        if let Some(app) = self.app.upgrade() {
            app.open_config();
        }
    }

    /// The button of a command: a menu with the installed programs and "Choose Program", the
    /// current choice checked. Another command is typed in the edit.
    fn choose_command(&self, index: usize) {
        let (button, command, current) = {
            let rows = self.rows.borrow();
            let Some(row) = rows.get(index) else { return };
            let (Some(button), Some(command)) = (row.extra, row.command) else {
                return;
            };
            (button, command, window_text(row.control))
        };
        let choices = command.installed();
        let browse = choices.len() + 1;
        // SAFETY: a popup menu of our own, shown modally on the UI thread; no borrow of
        // `rows` is held while it runs.
        let picked = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            for (i, choice) in choices.iter().enumerate() {
                let name = wide(choice.name);
                let flags = if choice.command == current.trim() {
                    MF_STRING | MF_CHECKED
                } else {
                    MF_STRING
                };
                let _ = AppendMenuW(menu, flags, i + 1, pcwstr(&name));
            }
            if !choices.is_empty() {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            }
            let other = wide("Choose Program\u{2026}");
            let _ = AppendMenuW(menu, MF_STRING, browse, pcwstr(&other));
            let mut rect = RECT::default();
            let _ = GetWindowRect(button, &mut rect);
            let picked = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN,
                rect.left,
                rect.bottom,
                None,
                self.hwnd(),
                None,
            );
            let _ = DestroyMenu(menu);
            picked.0 as usize
        };
        if picked == browse {
            self.browse_command(index, command);
        } else if let Some(choice) = picked.checked_sub(1).and_then(|i| choices.get(i)) {
            self.commit_command(index, &choice.command, Some(choice));
        }
    }

    /// "Choose Program": the program becomes the command, with the arguments of a known
    /// program of the same name.
    fn browse_command(&self, index: usize, command: CommandRow) {
        let path = match ask_program_path(self.hwnd(), command.dialog_title()) {
            Ok(Some(path)) => path.to_string_lossy().into_owned(),
            Ok(None) => return,
            Err(err) => {
                self.set_status(&format!("Cannot choose a program: {err}"), true);
                return;
            }
        };
        let platform = Platform::current();
        match command.known(platform, &path) {
            Some(choice) => self.commit_command(index, &choice.command, Some(&choice)),
            None => self.commit_command(index, &chosen_command(platform, &path), None),
        }
    }

    /// Writes the command that the user chose for row `index`. A known program also sets where
    /// it runs.
    fn commit_command(&self, index: usize, command: &str, choice: Option<&ProgramChoice>) {
        if let Some((kind, _)) = self.entry_field_at(index) {
            self.change_entry(kind, |values| {
                settings_model::set_program(values, command, choice.map(ProgramChoice::open));
            });
            // Both fields show the choice.
            return self.refresh_values();
        }
        if let Some(problem) = settings_model::command_problem(command) {
            return self.set_status(&problem, true);
        }
        let editor = match command {
            "" => ConfigValue::Unset,
            command => ConfigValue::from(command),
        };
        self.commit(index, editor);
        let (Some(choice), Some(app)) = (choice, self.app.upgrade()) else {
            return;
        };
        // The default (off) is not written.
        let in_terminal = match choice.place {
            OpenPlace::Tab => ConfigValue::Bool(true),
            _ => ConfigValue::Unset,
        };
        if let Err(err) = app
            .ws()
            .set_config(settings_model::IN_TERMINAL, in_terminal)
        {
            self.set_status(&err.to_string(), true);
        }
        app.pump();
    }

    /// The cards' total height, with the gap after the last one and the bottom padding.
    fn content_height(&self) -> i32 {
        let end = self
            .cards
            .borrow()
            .last()
            .map_or(0, |&(top, h)| top + h + self.px(CARD_GAP));
        end + self.px(PAD)
    }

    // ---- painting ----------------------------------------------------------------------------

    fn paint_page(&self, hdc: HDC) {
        let page = self.page.get();
        let mut rect = RECT::default();
        let gdi = self.gdi.borrow();
        // SAFETY: painting our own page in its WM_PAINT.
        unsafe {
            let _ = GetClientRect(page, &mut rect);
            FillRect(hdc, &rect, gdi.bg);
            let (pad, radius) = (self.px(PAD), self.px(8.0));
            let old_brush = SelectObject(hdc, gdi.card.into());
            let old_pen = SelectObject(hdc, GetStockObject(NULL_PEN));
            for &(top, card_h) in self.cards.borrow().iter() {
                let y = top - self.scroll.get();
                let _ = RoundRect(
                    hdc,
                    pad,
                    y,
                    rect.right - pad + 1,
                    y + card_h + 1,
                    radius,
                    radius,
                );
            }
            SelectObject(hdc, old_pen);
            SelectObject(hdc, old_brush);
        }
    }

    fn draw_nav_item(&self, item: &DRAWITEMSTRUCT) {
        let p = palette(self.dark.get());
        let gdi = self.gdi.borrow();
        let r = item.rcItem;
        let selected = item.itemState.0 & ODS_SELECTED.0 != 0;
        let text = match self.sections.borrow().get(item.itemID as usize) {
            Some(s) if s.key == settings_model::PROBLEMS => {
                format!("{} ({})", s.title, self.problems.borrow().len())
            }
            Some(s) => s.title.to_owned(),
            None => String::new(),
        };
        // SAFETY: drawing into the DC the list box handed us for this item.
        unsafe {
            FillRect(item.hDC, &r, gdi.bg);
            if selected {
                let old_brush = SelectObject(item.hDC, gdi.selected.into());
                let old_pen = SelectObject(item.hDC, GetStockObject(NULL_PEN));
                let radius = self.px(8.0);
                let _ = RoundRect(
                    item.hDC,
                    r.left + self.px(4.0),
                    r.top + self.px(2.0),
                    r.right - self.px(4.0),
                    r.bottom - self.px(2.0),
                    radius,
                    radius,
                );
                // The accent pill of Windows 11 navigation views.
                SelectObject(item.hDC, gdi.accent.into());
                let pill_h = self.px(16.0);
                let top = r.top + (r.bottom - r.top - pill_h) / 2;
                let _ = RoundRect(
                    item.hDC,
                    r.left + self.px(4.0),
                    top,
                    r.left + self.px(7.0),
                    top + pill_h,
                    self.px(3.0),
                    self.px(3.0),
                );
                SelectObject(item.hDC, old_pen);
                SelectObject(item.hDC, old_brush);
            }
            SetBkMode(item.hDC, TRANSPARENT);
            SetTextColor(item.hDC, p.text);
            let old_font = SelectObject(item.hDC, gdi.body.into());
            let mut text_rect = RECT {
                left: r.left + self.px(16.0),
                ..r
            };
            let mut buf: Vec<u16> = text.encode_utf16().collect();
            DrawTextW(
                item.hDC,
                &mut buf,
                &mut text_rect,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            SelectObject(item.hDC, old_font);
        }
    }

    /// `WM_CTLCOLOR*` for labels and edits: text colour and background brush.
    fn color_control(&self, msg: u32, hdc: HDC, control: HWND) -> LRESULT {
        let p = palette(self.dark.get());
        let gdi = self.gdi.borrow();
        let on_card = self
            .rows
            .borrow()
            .iter()
            .any(|r| r.title == control || r.help == control);
        let is_help = self.rows.borrow().iter().any(|r| r.help == control);
        // The help of a profile option that names a missing profile.
        let is_problem = self.rows.borrow().iter().any(|r| {
            r.help == control
                && (r.problem.get() || r.profiles.as_ref().is_some_and(|p| p.missing.is_some()))
        });
        let color = if (control == self.status.get() && self.status_is_error.get()) || is_problem {
            p.error
        } else if is_help {
            p.dim
        } else {
            p.text
        };
        // SAFETY: colouring the control's DC as the message asks.
        unsafe {
            SetTextColor(hdc, color);
            SetBkMode(hdc, TRANSPARENT);
        }
        let brush = if on_card || msg == WM_CTLCOLOREDIT {
            gdi.card
        } else {
            gdi.bg
        };
        LRESULT(brush.0 as isize)
    }

    fn handle_main(self: &Rc<Self>, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_SIZE => {
                self.layout();
                Some(LRESULT(0))
            }
            WM_PROGRAM_CHECKED => {
                self.program_checked();
                Some(LRESULT(0))
            }
            WM_REBUILD_ROWS => {
                self.rebuild_rows();
                Some(LRESULT(0))
            }
            WM_GETMINMAXINFO => {
                // SAFETY: lParam is the system's MINMAXINFO.
                let info = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
                info.ptMinTrackSize = windows::Win32::Foundation::POINT {
                    x: self.px(640.0),
                    y: self.px(420.0),
                };
                Some(LRESULT(0))
            }
            WM_DPICHANGED => {
                self.dpi.set(u32::from(hiword(wp.0)));
                self.style();
                // SAFETY: lParam is the suggested RECT supplied by the system.
                unsafe {
                    let r = &*(lp.0 as *const RECT);
                    let _ = SetWindowPos(
                        self.hwnd(),
                        None,
                        r.left,
                        r.top,
                        r.right - r.left,
                        r.bottom - r.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                self.build_rows();
                Some(LRESULT(0))
            }
            WM_ERASEBKGND => {
                let mut rect = RECT::default();
                // SAFETY: painting our own background.
                unsafe {
                    let _ = GetClientRect(self.hwnd(), &mut rect);
                    FillRect(HDC(wp.0 as _), &rect, self.gdi.borrow().bg);
                }
                Some(LRESULT(1))
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLORLISTBOX | WM_CTLCOLORBTN | WM_CTLCOLOREDIT => {
                Some(self.color_control(msg, HDC(wp.0 as _), HWND(lp.0 as _)))
            }
            WM_MEASUREITEM => {
                // SAFETY: lParam is the system's MEASUREITEMSTRUCT.
                let m = unsafe { &mut *(lp.0 as *mut MEASUREITEMSTRUCT) };
                m.itemHeight = self.px(NAV_ITEM) as u32;
                Some(LRESULT(1))
            }
            WM_DRAWITEM => {
                // SAFETY: lParam is the system's DRAWITEMSTRUCT.
                let item = unsafe { &*(lp.0 as *const DRAWITEMSTRUCT) };
                if item.CtlID == u32::from(ID_NAV) {
                    self.draw_nav_item(item);
                    return Some(LRESULT(1));
                }
                None
            }
            WM_COMMAND => {
                let (id, code) = (loword(wp.0), u32::from(hiword(wp.0)));
                if id == ID_NAV && code == LBN_SELCHANGE {
                    // SAFETY: our own list box.
                    let sel = unsafe { SendMessageW(self.nav.get(), LB_GETCURSEL, None, None) }.0;
                    if sel >= 0 {
                        self.select(sel as usize);
                    }
                    return Some(LRESULT(0));
                }
                if code == EN_CHANGE && id == ID_SEARCH {
                    self.search_changed();
                    return Some(LRESULT(0));
                }
                if code == EN_CHANGE && id == ID_FILTER {
                    self.build_rows();
                    return Some(LRESULT(0));
                }
                if u32::from(id) == IDCANCEL.0 as u32 {
                    // Escape (IsDialogMessage turns it into IDCANCEL) empties a search field;
                    // its EN_CHANGE does the rest.
                    // SAFETY: plain query.
                    let focus = unsafe { GetFocus() };
                    if focus == self.search.get() || focus == self.filter.get() {
                        // SAFETY: our own edit.
                        let _ = unsafe { SetWindowTextW(focus, PCWSTR::null()) };
                        return Some(LRESULT(0));
                    }
                    return None;
                }
                if u32::from(id) == IDOK.0 as u32 {
                    // Enter in an edit (IsDialogMessage turns it into IDOK): commit it.
                    // SAFETY: plain query.
                    let focus = unsafe { GetFocus() };
                    if focus == self.search.get() {
                        // Enter in the search field: the first result.
                        let first = self.rows.borrow().first().map(|r| r.option.key.clone());
                        if let Some(key) = first {
                            self.open_result(&key);
                        }
                        return Some(LRESULT(0));
                    }
                    if let Some(index) =
                        self.row_of(focus).or_else(|| self.row_of(parent_of(focus)))
                    {
                        self.commit_text(index);
                    }
                    return Some(LRESULT(0));
                }
                None
            }
            WM_NOTIFY => {
                // SAFETY: lParam is the sender's NMHDR.
                let header = unsafe { &*(lp.0 as *const NMHDR) };
                if header.idFrom == usize::from(ID_LINK)
                    && (header.code == NM_CLICK || header.code == NM_RETURN)
                {
                    // SAFETY: SysLink clicks carry an NMLINK.
                    let link = unsafe { &*(lp.0 as *const NMLINK) };
                    let id = &link.item.szID;
                    let id = String::from_utf16_lossy(
                        &id[..id.iter().position(|&c| c == 0).unwrap_or(id.len())],
                    );
                    match (id.as_str(), self.app.upgrade()) {
                        ("import", Some(app)) => {
                            app.import_windows_terminal(Some(self.hwnd()), false)
                        }
                        _ => self.open_config_file(),
                    }
                    return Some(LRESULT(0));
                }
                None
            }
            WM_SETTINGCHANGE | WM_THEMECHANGED => {
                if let Some(app) = self.app.upgrade() {
                    self.set_dark(app.settings_dark());
                }
                None
            }
            WM_CLOSE => {
                // SAFETY: destroying our own window.
                let _ = unsafe { DestroyWindow(self.hwnd()) };
                Some(LRESULT(0))
            }
            WM_DESTROY => {
                if let Some(app) = self.app.upgrade() {
                    app.settings_closed();
                }
                None
            }
            _ => None,
        }
    }

    /// Follow the appearance (config `theme.appearance`, or the OS).
    pub fn set_dark(&self, dark: bool) {
        if self.dark.replace(dark) != dark {
            self.style();
            self.build_rows();
        }
    }

    fn handle_page(&self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                // SAFETY: standard paint cycle on our own page.
                unsafe {
                    let hdc = BeginPaint(self.page.get(), &mut ps);
                    self.paint_page(hdc);
                    let _ = EndPaint(self.page.get(), &ps);
                }
                Some(LRESULT(0))
            }
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_SIZE => {
                self.layout_rows();
                Some(LRESULT(0))
            }
            WM_VSCROLL => {
                let from = HWND(lp.0 as _);
                if !from.is_invalid() {
                    // An up-down: commit its buddy once the user lets go.
                    if u32::from(loword(wp.0)) == SB_ENDSCROLL.0 as u32
                        && let Some(index) = self.row_of(from)
                    {
                        self.commit_text(index);
                    }
                    return Some(LRESULT(0));
                }
                let step = self.px(CARD_H);
                let page_h = {
                    let mut rect = RECT::default();
                    // SAFETY: geometry of our own page.
                    unsafe {
                        let _ = GetClientRect(self.page.get(), &mut rect);
                    }
                    rect.bottom
                };
                let pos = self.scroll.get();
                let new = match SCROLLBAR_COMMAND(i32::from(loword(wp.0))) {
                    SB_LINEUP => pos - step,
                    SB_LINEDOWN => pos + step,
                    SB_PAGEUP => pos - page_h,
                    SB_PAGEDOWN => pos + page_h,
                    SB_THUMBTRACK | SB_THUMBPOSITION => i32::from(hiword(wp.0)),
                    SB_TOP => 0,
                    SB_BOTTOM => i32::MAX,
                    _ => pos,
                };
                self.scroll_to(new);
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let delta = i32::from(hiword(wp.0) as i16);
                self.scroll_to(self.scroll.get() - delta * self.px(CARD_H) / 120);
                Some(LRESULT(0))
            }
            WM_COMMAND => {
                self.on_command(HWND(lp.0 as _), u32::from(hiword(wp.0)));
                Some(LRESULT(0))
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLORBTN | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
                Some(self.color_control(msg, HDC(wp.0 as _), HWND(lp.0 as _)))
            }
            WM_DRAWITEM => {
                // SAFETY: lParam is the system's DRAWITEMSTRUCT.
                let item = unsafe { &*(lp.0 as *const DRAWITEMSTRUCT) };
                self.draw_swatch(item);
                Some(LRESULT(1))
            }
            _ => None,
        }
    }

    /// Colour swatch buttons: the field's colour in a rounded square.
    fn draw_swatch(&self, item: &DRAWITEMSTRUCT) {
        let Some(index) = self.row_of(item.hwndItem) else {
            return;
        };
        let color = {
            let rows = self.rows.borrow();
            let row = &rows[index];
            let text = window_text(row.control);
            let text = if text.is_empty() {
                settings_model::value_text(&row.option.default)
            } else {
                text
            };
            parse_hex(&text)
        };
        let gdi = self.gdi.borrow();
        // SAFETY: drawing into the DC the button handed us.
        unsafe {
            FillRect(item.hDC, &item.rcItem, gdi.card);
            let brush = CreateSolidBrush(color.unwrap_or(COLORREF(0x0080_8080)));
            let old = SelectObject(item.hDC, brush.into());
            let r = item.rcItem;
            let _ = RoundRect(
                item.hDC,
                r.left,
                r.top,
                r.right,
                r.bottom,
                self.px(6.0),
                self.px(6.0),
            );
            SelectObject(item.hDC, old);
            let _ = DeleteObject(brush.into());
        }
    }
}

impl Drop for Settings {
    fn drop(&mut self) {
        self.gdi.get_mut().delete();
    }
}

fn make_row(
    page: HWND,
    hinstance: HINSTANCE,
    id: u16,
    option: ConfigOption,
    body: HFONT,
    small: HFONT,
    dark: bool,
) -> windows::core::Result<Row> {
    // SAFETY: creating child controls of our own page.
    unsafe {
        let create = |class: PCWSTR, text: &str, style: u32, ex: WINDOW_EX_STYLE, id: u16| {
            let text = wide(text);
            CreateWindowExW(
                ex,
                class,
                pcwstr(&text),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
                0,
                0,
                0,
                0,
                Some(page),
                Some(HMENU(usize::from(id) as _)),
                Some(hinstance),
                None,
            )
        };
        let label_style = SS_LEFT.0 | SS_NOPREFIX.0 | SS_ENDELLIPSIS.0;
        let title = create(
            w!("STATIC"),
            option.title,
            label_style,
            WINDOW_EX_STYLE(0),
            id,
        )?;
        // Help wraps: `layout_rows` sizes it (and its card) to the text.
        let help_text = match option.kind {
            OptionKind::Environment => {
                format!("{}\nWrite one NAME=value on each line.", option.help)
            }
            _ => option.help.clone(),
        };
        let help = create(
            w!("STATIC"),
            &help_text,
            SS_LEFT.0 | SS_NOPREFIX.0,
            WINDOW_EX_STYLE(0),
            id + 1,
        )?;
        let tab = WS_TABSTOP.0;
        let edit_style = tab | ES_AUTOHSCROLL as u32;
        let (control, extra, schemes) = match option.kind {
            // A card of the Problems page: the button of the problem (`set_control_value` gives
            // it its label), and "Show setting" when the card has it.
            _ if settings_model::is_button_row(&option.key) => {
                let button = create(
                    w!("BUTTON"),
                    "",
                    tab | BS_PUSHBUTTON as u32,
                    WINDOW_EX_STYLE(0),
                    id + 2,
                )?;
                let show = match &option.default {
                    ConfigValue::Text(label) => {
                        let show = create(
                            w!("BUTTON"),
                            label,
                            tab | BS_PUSHBUTTON as u32,
                            WINDOW_EX_STYLE(0),
                            id + 3,
                        )?;
                        SendMessageW(
                            show,
                            WM_SETFONT,
                            Some(WPARAM(body.0 as usize)),
                            Some(LPARAM(0)),
                        );
                        Some(show)
                    }
                    _ => None,
                };
                (button, show, Vec::new())
            }
            // The profile that the Profiles page edits (`Settings::build_rows` fills it).
            _ if matches!(
                option.key.as_str(),
                settings_model::PROFILE_SELECT | settings_model::ENTRY_SELECT
            ) =>
            {
                let combo = create(
                    w!("COMBOBOX"),
                    "",
                    tab | CBS_DROPDOWNLIST as u32 | WS_VSCROLL.0,
                    WINDOW_EX_STYLE(0),
                    id + 2,
                )?;
                let label = match &option.default {
                    ConfigValue::Text(label) => label.as_str(),
                    _ => "New profile",
                };
                let new = create(
                    w!("BUTTON"),
                    label,
                    tab | BS_PUSHBUTTON as u32,
                    WINDOW_EX_STYLE(0),
                    id + 3,
                )?;
                SendMessageW(
                    new,
                    WM_SETFONT,
                    Some(WPARAM(body.0 as usize)),
                    Some(LPARAM(0)),
                );
                (combo, Some(new), Vec::new())
            }
            // The name of that profile: an edit that renames it.
            _ if option.key == settings_model::PROFILE_NAME => {
                let edit = create(w!("EDIT"), "", edit_style, WS_EX_CLIENTEDGE, id + 2)?;
                let delete = create(
                    w!("BUTTON"),
                    "Delete\u{2026}",
                    tab | BS_PUSHBUTTON as u32,
                    WINDOW_EX_STYLE(0),
                    id + 3,
                )?;
                SendMessageW(
                    delete,
                    WM_SETFONT,
                    Some(WPARAM(body.0 as usize)),
                    Some(LPARAM(0)),
                );
                (edit, Some(delete), Vec::new())
            }
            // A field of a profile has a third state: not set.
            OptionKind::Bool => (
                create(
                    w!("BUTTON"),
                    "",
                    tab | if settings_model::is_profile_field(&option) {
                        BS_AUTO3STATE
                    } else {
                        BS_AUTOCHECKBOX
                    } as u32,
                    WINDOW_EX_STYLE(0),
                    id + 2,
                )?,
                None,
                Vec::new(),
            ),
            OptionKind::Choice(_) => {
                let combo = create(
                    w!("COMBOBOX"),
                    "",
                    tab | CBS_DROPDOWNLIST as u32 | WS_VSCROLL.0,
                    WINDOW_EX_STYLE(0),
                    id + 2,
                )?;
                for (_, label) in settings_model::choice_entries(&option) {
                    add_combo_item(combo, &label);
                }
                (combo, None, Vec::new())
            }
            OptionKind::ColorScheme => {
                let combo = create(
                    w!("COMBOBOX"),
                    "",
                    tab | CBS_DROPDOWNLIST as u32 | WS_VSCROLL.0,
                    WINDOW_EX_STYLE(0),
                    id + 2,
                )?;
                let schemes = pytty_core::config::color_schemes(themes_dir().as_deref());
                let entries = settings_model::scheme_entries(&option, &schemes);
                for (_, label) in &entries {
                    add_combo_item(combo, label);
                }
                (
                    combo,
                    None,
                    entries.into_iter().map(|(name, _)| name).collect(),
                )
            }
            // The entries come from the loaded config: `set_control_value` fills them.
            OptionKind::Profile => {
                let combo = create(
                    w!("COMBOBOX"),
                    "",
                    tab | CBS_DROPDOWNLIST as u32 | WS_VSCROLL.0,
                    WINDOW_EX_STYLE(0),
                    id + 2,
                )?;
                // A field of a trigger only chooses; the Profiles page is a click away.
                if settings_model::entry_empty_label(&option).is_some() {
                    (combo, None, Vec::new())
                } else {
                    let open = create(
                        w!("BUTTON"),
                        "Manage profiles",
                        tab | BS_PUSHBUTTON as u32,
                        WINDOW_EX_STYLE(0),
                        id + 3,
                    )?;
                    SendMessageW(
                        open,
                        WM_SETFONT,
                        Some(WPARAM(body.0 as usize)),
                        Some(LPARAM(0)),
                    );
                    (combo, Some(open), Vec::new())
                }
            }
            OptionKind::FontFamily => {
                let combo = create(
                    w!("COMBOBOX"),
                    "",
                    tab | CBS_DROPDOWN as u32 | CBS_SORT as u32 | WS_VSCROLL.0,
                    WINDOW_EX_STYLE(0),
                    id + 2,
                )?;
                for family in super::fonts::monospace_families() {
                    add_combo_item(combo, &family);
                }
                (combo, None, Vec::new())
            }
            OptionKind::Integer { min, max } => {
                let edit = create(w!("EDIT"), "", edit_style, WS_EX_CLIENTEDGE, id + 2)?;
                let updown = create(
                    UPDOWN_CLASS,
                    "",
                    UDS_SETBUDDYINT
                        | UDS_ALIGNRIGHT
                        | UDS_ARROWKEYS
                        | UDS_NOTHOUSANDS
                        | UDS_HOTTRACK,
                    WINDOW_EX_STYLE(0),
                    id + 3,
                )?;
                SendMessageW(updown, UDM_SETBUDDY, Some(WPARAM(edit.0 as usize)), None);
                let clamp = |v: i64| v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as isize;
                SendMessageW(
                    updown,
                    UDM_SETRANGE32,
                    Some(WPARAM(clamp(min) as usize)),
                    Some(LPARAM(clamp(max))),
                );
                (edit, Some(updown), Vec::new())
            }
            // The number, and its unit: "%" or rows (columns).
            OptionKind::PercentOrCount { .. } => {
                let number = edit_style | ES_NUMBER as u32;
                let edit = create(w!("EDIT"), "", number, WS_EX_CLIENTEDGE, id + 2)?;
                let units = create(
                    w!("COMBOBOX"),
                    "",
                    tab | CBS_DROPDOWNLIST as u32 | WS_VSCROLL.0,
                    WINDOW_EX_STYLE(0),
                    id + 3,
                )?;
                SendMessageW(
                    units,
                    WM_SETFONT,
                    Some(WPARAM(body.0 as usize)),
                    Some(LPARAM(0)),
                );
                for unit in settings_model::extent_units(&option) {
                    add_combo_item(units, unit);
                }
                (edit, Some(units), Vec::new())
            }
            OptionKind::Color => {
                let edit = create(w!("EDIT"), "", edit_style, WS_EX_CLIENTEDGE, id + 2)?;
                let swatch = create(
                    w!("BUTTON"),
                    "",
                    tab | BS_OWNERDRAW as u32,
                    WINDOW_EX_STYLE(0),
                    id + 3,
                )?;
                (edit, Some(swatch), Vec::new())
            }
            // One `NAME=value` on each line.
            OptionKind::Environment => (
                create(
                    w!("EDIT"),
                    "",
                    tab | ES_MULTILINE as u32
                        | ES_AUTOVSCROLL as u32
                        | ES_WANTRETURN as u32
                        | WS_VSCROLL.0,
                    WS_EX_CLIENTEDGE,
                    id + 2,
                )?,
                None,
                Vec::new(),
            ),
            // `Settings::build_rows` makes it a recorder.
            OptionKind::Shortcut => (
                create(
                    w!("BUTTON"),
                    "",
                    tab | BS_PUSHBUTTON as u32,
                    WINDOW_EX_STYLE(0),
                    id + 2,
                )?,
                None,
                Vec::new(),
            ),
            // The command, and a button with the choices (`Settings::choose_command`).
            _ if CommandRow::of(&option, None).is_some() => {
                let edit = create(w!("EDIT"), "", edit_style, WS_EX_CLIENTEDGE, id + 2)?;
                let button = create(
                    w!("BUTTON"),
                    "",
                    tab | BS_PUSHBUTTON as u32,
                    WINDOW_EX_STYLE(0),
                    id + 3,
                )?;
                SendMessageW(
                    button,
                    WM_SETFONT,
                    Some(WPARAM(body.0 as usize)),
                    Some(LPARAM(0)),
                );
                (edit, Some(button), Vec::new())
            }
            _ => (
                create(w!("EDIT"), "", edit_style, WS_EX_CLIENTEDGE, id + 2)?,
                None,
                Vec::new(),
            ),
        };
        SendMessageW(
            title,
            WM_SETFONT,
            Some(WPARAM(body.0 as usize)),
            Some(LPARAM(0)),
        );
        SendMessageW(
            help,
            WM_SETFONT,
            Some(WPARAM(small.0 as usize)),
            Some(LPARAM(0)),
        );
        SendMessageW(
            control,
            WM_SETFONT,
            Some(WPARAM(body.0 as usize)),
            Some(LPARAM(0)),
        );
        let theme = if dark {
            if is_combo(control) || is_edit(control) {
                w!("DarkMode_CFD")
            } else {
                w!("DarkMode_Explorer")
            }
        } else {
            w!("Explorer")
        };
        let _ = SetWindowTheme(control, theme, PCWSTR::null());
        if let Some(extra) = extra {
            let _ = SetWindowTheme(
                extra,
                if dark {
                    w!("DarkMode_Explorer")
                } else {
                    w!("Explorer")
                },
                PCWSTR::null(),
            );
        }
        if is_edit(control) {
            let cue = wide(&settings_model::default_hint(&option));
            SendMessageW(
                control,
                EM_SETCUEBANNER,
                Some(WPARAM(1)),
                Some(LPARAM(cue.as_ptr() as isize)),
            );
        }
        Ok(Row {
            option,
            title,
            help,
            control,
            extra,
            command: None,
            schemes,
            profiles: None,
            committed: RefCell::default(),
            problem: Cell::new(false),
        })
    }
}

/// Put an option's current value into its control.
/// Edits notify the page (EN_CHANGE), so callers must not hold `rows` mutably borrowed.
fn set_control_value(row: &Row) {
    let control = row.control;
    // SAFETY: setting state of our own controls.
    unsafe {
        match row.option.kind {
            _ if row.option.key == settings_model::ENTRY_SELECT => {
                let selected = match row.option.value {
                    ConfigValue::Integer(i) => i as usize,
                    _ => usize::MAX,
                };
                SendMessageW(control, CB_SETCURSEL, Some(WPARAM(selected)), None);
                let _ = EnableWindow(control, !row.schemes.is_empty());
            }
            _ if row.option.key == settings_model::PROFILE_SELECT => {
                let name = row.option.value.as_str();
                let index = row
                    .schemes
                    .iter()
                    .position(|s| Some(s.as_str()) == name)
                    .unwrap_or(usize::MAX);
                SendMessageW(control, CB_SETCURSEL, Some(WPARAM(index)), None);
                let _ = EnableWindow(control, !row.schemes.is_empty());
            }
            OptionKind::Bool => {
                let state = settings_model::switch_state(&row.option);
                SendMessageW(control, BM_SETCHECK, Some(WPARAM(state)), None);
            }
            OptionKind::Choice(_) => {
                let index = settings_model::choice_index(&row.option).unwrap_or(usize::MAX);
                SendMessageW(control, CB_SETCURSEL, Some(WPARAM(index)), None);
            }
            OptionKind::ColorScheme => {
                let name = settings_model::scheme_selection(&row.option);
                let index = row
                    .schemes
                    .iter()
                    .position(|s| *s == name)
                    .unwrap_or(usize::MAX);
                SendMessageW(control, CB_SETCURSEL, Some(WPARAM(index)), None);
            }
            OptionKind::Profile => {
                let help = wide(&settings_model::help_text(
                    &row.option,
                    row.profiles.as_ref(),
                ));
                let _ = SetWindowTextW(row.help, pcwstr(&help));
                SendMessageW(control, CB_RESETCONTENT, None, None);
                if let Some(profiles) = &row.profiles {
                    let mut labels = profiles.labels();
                    if let (Some(empty), Some(first)) = (
                        settings_model::entry_empty_label(&row.option),
                        labels.first_mut(),
                    ) {
                        *first = empty.to_owned();
                    }
                    for label in labels {
                        add_combo_item(control, &label);
                    }
                    let index = WPARAM(profiles.selected);
                    SendMessageW(control, CB_SETCURSEL, Some(index), None);
                }
            }
            OptionKind::Environment => {
                let text = settings_model::env_text(&row.option.value);
                let w = wide(&text);
                *row.committed.borrow_mut() = text;
                let _ = SetWindowTextW(control, pcwstr(&w));
            }
            OptionKind::PercentOrCount { .. } => {
                let (number, unit) = settings_model::extent_shown(&row.option);
                if let Some(units) = row.extra {
                    SendMessageW(units, CB_SETCURSEL, Some(WPARAM(unit)), None);
                }
                // The default follows other options (the position of the hotkey window).
                let cue = wide(&settings_model::default_hint(&row.option));
                SendMessageW(
                    control,
                    EM_SETCUEBANNER,
                    Some(WPARAM(1)),
                    Some(LPARAM(cue.as_ptr() as isize)),
                );
                *row.committed.borrow_mut() = settings_model::extent_text(&number, unit);
                let number = wide(&number);
                let _ = SetWindowTextW(control, pcwstr(&number));
            }
            OptionKind::Shortcut => {
                let text = wide(&settings_model::shortcut_label(&row.option));
                let _ = SetWindowTextW(control, pcwstr(&text));
            }
            _ => {
                // The arrows of a number that is not set (a field of a profile) start at the
                // value in effect. This writes the edit, which is empty after it.
                if let (OptionKind::Integer { .. }, ConfigValue::Unset, Some(updown)) =
                    (row.option.kind, &row.option.value, row.extra)
                    && let ConfigValue::Integer(general) = row.option.default
                {
                    SendMessageW(updown, UDM_SETPOS32, None, Some(LPARAM(general as isize)));
                }
                let text = settings_model::value_text(&row.option.value);
                set_command_label(row, &text);
                let w = wide(&text);
                *row.committed.borrow_mut() = text;
                let _ = SetWindowTextW(control, pcwstr(&w));
                if let Some(extra) = row.extra {
                    if let (OptionKind::Integer { .. }, ConfigValue::Integer(v)) =
                        (row.option.kind, &row.option.value)
                    {
                        SendMessageW(extra, UDM_SETPOS32, None, Some(LPARAM(*v as isize)));
                    }
                    let _ = InvalidateRect(Some(extra), None, true);
                }
            }
        }
    }
}

/// The button of a command names the choice that `text`, the command, is.
fn set_command_label(row: &Row, text: &str) {
    if let (Some(command), Some(button)) = (row.command, row.extra) {
        let label = command.label(text, &command.installed());
        let label = wide(&format!("{label} \u{25BE}"));
        // SAFETY: our own button.
        let _ = unsafe { SetWindowTextW(button, pcwstr(&label)) };
    }
}

/// Height of `text` wrapped to `width` in `font`, as a static label draws it.
fn text_height(hwnd: HWND, font: HFONT, text: &str, width: i32) -> i32 {
    let mut buf: Vec<u16> = text.encode_utf16().collect();
    let mut rect = RECT {
        right: width.max(1),
        ..Default::default()
    };
    // SAFETY: measuring on our own window's DC, restored and released before returning.
    unsafe {
        let hdc = GetDC(Some(hwnd));
        let old = SelectObject(hdc, font.into());
        DrawTextW(
            hdc,
            &mut buf,
            &mut rect,
            DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX | DT_LEFT,
        );
        SelectObject(hdc, old);
        ReleaseDC(Some(hwnd), hdc);
    }
    rect.bottom
}

fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 64];
    // SAFETY: bounded buffer.
    let n = unsafe { GetClassNameW(hwnd, &mut buf) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
}

fn is_combo(hwnd: HWND) -> bool {
    class_name(hwnd).eq_ignore_ascii_case("ComboBox")
}

fn is_edit(hwnd: HWND) -> bool {
    class_name(hwnd).eq_ignore_ascii_case("Edit")
}

fn parent_of(hwnd: HWND) -> HWND {
    // SAFETY: plain query.
    unsafe { GetParent(hwnd) }.unwrap_or_default()
}

fn window_text(hwnd: HWND) -> String {
    // SAFETY: reading our own control's text into a sized buffer.
    unsafe {
        let len = GetWindowTextLengthW(hwnd).max(0) as usize;
        let mut buf = vec![0u16; len + 1];
        let n = GetWindowTextW(hwnd, &mut buf).max(0) as usize;
        String::from_utf16_lossy(&buf[..n])
    }
}

fn add_combo_item(combo: HWND, text: &str) {
    let w = wide(text);
    // SAFETY: our own combo box; the string is copied.
    unsafe { SendMessageW(combo, CB_ADDSTRING, None, Some(LPARAM(w.as_ptr() as isize))) };
}

fn combo_selection(combo: HWND) -> Option<usize> {
    // SAFETY: our own combo box.
    let sel = unsafe { SendMessageW(combo, CB_GETCURSEL, None, None) }.0;
    (sel >= 0).then_some(sel as usize)
}

fn combo_item_text(combo: HWND, index: usize) -> String {
    // SAFETY: our own combo box, buffer sized from CB_GETLBTEXTLEN.
    unsafe {
        let len = SendMessageW(combo, CB_GETLBTEXTLEN, Some(WPARAM(index)), None)
            .0
            .max(0) as usize;
        let mut buf = vec![0u16; len + 1];
        SendMessageW(
            combo,
            CB_GETLBTEXT,
            Some(WPARAM(index)),
            Some(LPARAM(buf.as_mut_ptr() as isize)),
        );
        String::from_utf16_lossy(&buf[..len])
    }
}

/// `#rrggbb` or `#rgb` to a GDI colour.
fn parse_hex(text: &str) -> Option<COLORREF> {
    let hex = text.trim().strip_prefix('#')?;
    let (r, g, b) = match hex.len() {
        6 => (
            u8::from_str_radix(&hex[0..2], 16).ok()?,
            u8::from_str_radix(&hex[2..4], 16).ok()?,
            u8::from_str_radix(&hex[4..6], 16).ok()?,
        ),
        3 => {
            let d = |i: usize| u8::from_str_radix(&hex[i..=i], 16).ok().map(|v| v * 17);
            (d(0)?, d(1)?, d(2)?)
        }
        _ => return None,
    };
    Some(rgb(r, g, b))
}

fn themes_dir() -> Option<std::path::PathBuf> {
    pytty_core::Config::default_path().map(|p| pytty_core::Config::themes_dir(&p))
}

/// Asks for a program with the system's Open dialog. `None` when the user cancels.
fn ask_program_path(owner: HWND, title: &str) -> windows::core::Result<Option<std::path::PathBuf>> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
    use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH};
    let title = wide(title);
    // SAFETY: the shell's Open dialog, modal on our UI thread; the returned path string is
    // freed with CoTaskMemFree.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetTitle(pcwstr(&title))?;
        if dialog.Show(Some(owner)).is_err() {
            // Cancelled (ERROR_CANCELLED) or the dialog could not open.
            return Ok(None);
        }
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let result = path.to_string().ok().map(std::path::PathBuf::from);
        CoTaskMemFree(Some(path.0 as *const _));
        Ok(result)
    }
}

unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: GWLP_USERDATA holds the Rc<Settings> handed to CreateWindowExW, installed in
    // WM_NCCREATE and released once in WM_NCDESTROY.
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lp.0 as *const CREATESTRUCTW);
            let ptr = cs.lpCreateParams as *const Settings;
            (*ptr).hwnd.set(hwnd);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Settings;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        if msg == WM_NCDESTROY {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Rc::from_raw(ptr));
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        Rc::increment_strong_count(ptr);
        let settings = Rc::from_raw(ptr);
        settings
            .handle_main(msg, wp, lp)
            .unwrap_or_else(|| DefWindowProcW(hwnd, msg, wp, lp))
    }
}

/// A shortcut button: its keys go to the recorder while it records.
unsafe extern "system" fn recorder_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _id: usize,
    settings: usize,
) -> LRESULT {
    // SAFETY: `settings` is the borrowed pointer to the Settings that owns the button's page
    // (as in `page_proc`); the button is destroyed before the Settings.
    unsafe {
        (*(settings as *const Settings))
            .recorder_message(hwnd, msg, wp, lp)
            .unwrap_or_else(|| DefSubclassProc(hwnd, msg, wp, lp))
    }
}

unsafe extern "system" fn page_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: the page's GWLP_USERDATA is a borrowed pointer to its Settings (which owns the
    // page window and outlives it); set in WM_NCCREATE.
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lp.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Settings;
        if ptr.is_null() || msg == WM_NCDESTROY {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        (*ptr)
            .handle_page(msg, wp, lp)
            .unwrap_or_else(|| DefWindowProcW(hwnd, msg, wp, lp))
    }
}
