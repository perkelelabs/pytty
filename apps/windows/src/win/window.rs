//! A native window mirroring one `pytty_core` window: the tab strip shows the core's tabs,
//! panes are positioned from `Workspace::layout_rects`, and every pane has a composition
//! visual with its own `pytty_render::Renderer`.
//!
//! Re-entrancy rule: `DefWindowProc`, `SetWindowPos`, `ShowWindow`, `DestroyWindow`,
//! `MessageBox` and friends send messages synchronously back into `wndproc`. Never hold the
//! `state` borrow or the workspace borrow across such calls.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pytty_core::config::{BannerMore, ProblemBanner};
use pytty_core::frame_types::Rgb;
use pytty_core::hotkey_frame::{Cells, hotkey_lengths};
use pytty_core::update::UpdateNotice;
use pytty_core::workspace::{ServerPick, WindowState};
use pytty_core::{
    CellPoint, DividerRect, Frame, GridSize, KeyCode, KeyEvent, Mods, MouseAction, MouseButton,
    MouseEvent, MouseOutcome, PaneId, PaneRect, PathCompletion, PathItemKind, SearchCase,
    SearchCover, SearchQuery, Session, TabId, WindowId, WindowSnapshot,
};
use pytty_render::{FontConfig, Padding, Renderer, SurfaceTarget, WindowsTarget};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromWindow, ScreenToClient,
    ValidateRect,
};
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::System::Ole::{IDropTarget, RegisterDragDrop, RevokeDragDrop};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MK_MBUTTON, MK_RBUTTON};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT,
    TrackMouseEvent, VK_CONTROL, VK_ESCAPE, VK_F4, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, Result};

use super::app::App;
use super::composer::{self, ComposerBar};
use super::compositor::{Gpu, Layer, WindowTree};
use super::dragdrop::{DropTarget, Dropped};
use super::findbar::FindBar;
use super::ime::{self, Composition, Preedit};
use super::input::{self, CharAssembler, KeyDown, WheelAccumulator};
use super::notify;
use super::paint::{self, BarView, ButtonState, ChromeView, ContentView, Fonts};
use super::palette::{Anchor, Entry as PaletteEntry, EntryAction, Mode as PaletteMode, Palette};
use super::render::{self, PaneRender, SharedPane, WM_APP_PANE_STATE};
use super::shortcuts_overlay::ShortcutsOverlay;
use super::theme::{Color, Theme};
use super::uia;
use super::util::{
    hiword, log, loword, lparam_point, no_activate, pcwstr, wide, wparam_hiword_signed,
};
use super::{clipboard, dialogs, frame};
use crate::chrome::{
    BannerButtons, CaptionButton, ChromeHit, ChromeLayout, ChromeParams, NoticeWidths,
};
use crate::dropdown::{self, Foreground};
use crate::geometry::{Rect, Scale};
use crate::insert_path_model::{self, Nav, Row};
use crate::pane_bar::{self, BarClickTracker, BarHit, BarPress, PaneBars, PaneDrag};
use crate::profile_menu::{self, Opens};
use crate::sidebar::SidebarHit;
use crate::tab_model;
use windows::Win32::UI::Accessibility::{
    IRawElementProviderSimple, UiaReturnRawElementProvider, UiaRootObjectId,
};

mod debug;
mod sidebar;

pub use debug::{Script, take_second_script};

pub const CLASS_NAME: PCWSTR = windows::core::w!("PyTTYWindow");
const DEFAULT_SIZE_DIP: (f32, f32) = (1024.0, 640.0);
const MIN_SIZE_DIP: (f32, f32) = (480.0, 300.0);
const PANE_GAP_DIP: f32 = 2.0;
/// Dividers are thin; grab them within this distance.
const DIVIDER_GRAB_DIP: f32 = 4.0;
/// How strongly the accent colour covers the half a dragged pane would take.
const DROP_HIGHLIGHT_ALPHA: f32 = 0.35;
const TIMER_BLINK: usize = 1;
const TIMER_DROPDOWN_HIDE: usize = 3;
/// Refreshes the find bar's match count while it is open (output keeps arriving).
const TIMER_FIND_COUNT: usize = 4;
/// Selection autoscroll while a drag holds the pointer above or below its pane.
const TIMER_SELECTION_AUTOSCROLL: usize = 5;
const FIND_COUNT_MS: u32 = 250;
/// Re-evaluate the active look after focus moved between this window and its find bar.
const WM_APP_ACTIVE: u32 = WM_APP + 5;
/// System menu command ids (below 0xF000 and multiples of 16, as `WM_SYSCOMMAND` requires;
/// `profile_menu` has the others).
const IDM_SETTINGS: usize = 0x0010;
const IDM_ACTIVITY: usize = 0x0030;
const IDM_SERVERS: usize = 0x0040;
const IDM_NEW_SPACE: usize = 0x0050;
const IDM_SIDEBAR: usize = 0x0060;
const IDM_RELAUNCH: usize = 0x0070;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowKind {
    Normal,
    /// Global-hotkey dropdown window: docked to the top of the active monitor, no caption
    /// buttons, no taskbar button, hides when it loses focus.
    Quake,
}

/// A pressed tab; past the system drag threshold it reorders (inside the strip) or moves to
/// another window / a new window (released outside this one).
#[derive(Clone, Copy)]
struct TabDrag {
    tab: TabId,
    start: (f32, f32),
    dragging: bool,
}

struct Fullscreen {
    style: WINDOW_STYLE,
    placement: WINDOWPLACEMENT,
}

/// One pane's native side: its visual plus the renderer, frame and session handle it shares
/// with the render thread.
struct PaneView {
    shared: SharedPane,
    layer: Option<Layer>,
    /// Child of `layer`, above the terminal: inactive-pane dimming (badges and the visual
    /// bell are in the core's frame).
    overlay: Option<Layer>,
    /// The font the renderer was last given (per-pane profiles can differ).
    font: Option<FontConfig>,
    /// The terminal in content-area pixels: the pane's rectangle without its title bar
    /// (`State::bars`).
    rect: Rect,
    attached: bool,
}

/// D2D/DComp objects for this window; rebuilt after device loss.
struct Gfx {
    gpu: Rc<Gpu>,
    tree: WindowTree,
    fonts: Fonts,
}

struct State {
    dpi: u32,
    size: (u32, u32),
    maximized: bool,
    fullscreen: Option<Fullscreen>,
    active: bool,
    focused: bool,
    /// The keyboard focus as last told to the core (`report_focus`): also true while the
    /// window's own find bar or palette has the focus.
    core_focused: bool,
    theme: Theme,
    snapshot: Option<WindowSnapshot>,
    chrome: ChromeLayout,
    /// The machines and spaces at the left edge, below the chrome.
    sidebar: sidebar::Sidebar,
    show_tab_bar_buttons: bool,
    hover: ChromeHit,
    pressed: ChromeHit,
    tracking_client: bool,
    tracking_nc: bool,
    gfx: Option<Gfx>,
    panes: HashMap<PaneId, PaneView>,
    dividers: Vec<DividerRect>,
    /// The panes on screen with their whole rectangles (title bar included): drop targets
    /// of a pane drag.
    pane_rects: Vec<PaneRect>,
    /// Title bars of the panes on screen (`TabSnapshot::title_bars`).
    bars: PaneBars,
    bar_hover: BarHit,
    bar_pressed: BarHit,
    bar_clicks: BarClickTracker,
    /// A press on a title bar: moves the pane once it leaves the slop.
    pane_drag: Option<PaneDrag>,
    /// Font size (points) the renderers were built with.
    font_points: f32,
    /// Background of the focused pane: the selected tab and gaps use it.
    terminal_bg: Option<Rgb>,
    preedit: Preedit,
    /// Program status per pane (OSC 7501 / 21337), for the tab dots.
    statuses: HashMap<PaneId, pytty_core::PaneStatus>,
    /// The first key of a key sequence that waits for its second key (`Ctrl+F`): the
    /// selected tab shows it before its title.
    key_sequence: Option<String>,
    /// The pane showing `preedit` (cleared there when focus moves).
    preedit_pane: Option<PaneId>,
    chars: CharAssembler,
    wheel: WheelAccumulator,
    /// Keys whose press reached the core; only their releases are forwarded.
    pressed_keys: HashSet<KeyCode>,
    /// Pane receiving the current mouse drag.
    mouse_pane: Option<PaneId>,
    /// The pane whose selection autoscroll timer runs.
    autoscroll_pane: Option<PaneId>,
    /// Last pointer position over the client area, and the pane with an underlined link.
    pointer: Option<(f32, f32)>,
    link_hover: Option<PaneId>,
    divider_drag: Option<DividerRect>,
    tab_drag: Option<TabDrag>,
    blink_timer: bool,
    blink_on: bool,
    blink_epoch: u64,
    /// Dropdown: how it is docked (resize edge) and where its content slides from.
    dock: Option<frame::Dock>,
    slide_away: Option<(f32, f32)>,
    /// A slide-out is running; the window hides when it ends.
    dropdown_hiding: bool,
    /// Size the window to `[window] columns/rows` once the first renderer knows its cells.
    fit_pending: bool,
    /// The config problem banner (`ProblemBanner::of` the config problems); `None`: no
    /// banner.
    banner: Option<ProblemBanner>,
    /// The notice of a newer installed build (`Workspace::update_notice`); `None`: no row.
    notice: Option<UpdateNotice>,
    /// The check box of its row is on: "Dismiss" hides the notice of this build for good.
    notice_declined: bool,
    /// Physical pixel height reserved at the bottom of `composer_pane` (`0.0`: hidden).
    composer_height: f32,
    /// Client-area rectangle where the docked composer popup sits (pane-scoped).
    composer_rect: Option<Rect>,
}

impl State {
    fn scale(&self) -> Scale {
        Scale::from_dpi(self.dpi)
    }

    fn gap(&self) -> f32 {
        self.scale().px(PANE_GAP_DIP)
    }

    /// Where the panes go, in the content area: the client area below the chrome. The
    /// sidebar takes its left end, so the rectangles of the panes start after it.
    fn content_rect(&self) -> Rect {
        let top = self.chrome.height();
        let left = self.sidebar.layout.width();
        Rect::new(
            left,
            0.0,
            (self.size.0 as f32 - left).max(0.0),
            (self.size.1 as f32 - top).max(0.0),
        )
    }

    fn focused_pane(&self) -> Option<PaneId> {
        let snap = self.snapshot.as_ref()?;
        snap.tabs.get(snap.active_tab).map(|t| t.focused)
    }

    fn relayout_chrome(&mut self, kind: WindowKind) {
        let (count, selected) = self
            .snapshot
            .as_ref()
            .map_or((0, 0), |s| (s.tabs.len(), s.active_tab));
        self.chrome = ChromeLayout::compute(&ChromeParams {
            width: self.size.0 as f32,
            scale: self.scale(),
            tab_count: count,
            selected,
            caption_buttons: kind == WindowKind::Normal,
            show_buttons: self.show_tab_bar_buttons,
            visible: self.fullscreen.is_none(),
            banner: self.banner.as_ref().map(BannerButtons::of),
            notice: self.notice.as_ref().map(NoticeWidths::of),
        });
        // The sidebar is below the chrome, whose height just changed.
        let height = (self.size.1 as f32 - self.chrome.height()).max(0.0);
        self.sidebar
            .relayout((self.size.0 as f32, height), self.scale());
    }

    /// Pane under a client-area point, with the point in that pane's surface pixels.
    fn pane_at(&self, x: f32, y: f32) -> Option<(PaneId, f32, f32)> {
        let cy = y - self.chrome.height();
        self.panes
            .iter()
            .find(|(_, v)| v.attached && v.rect.contains(x, cy))
            .map(|(id, v)| (*id, x - v.rect.x, cy - v.rect.y))
    }

    /// Point relative to a given pane (may lie outside it while dragging).
    fn pane_point(&self, pane: PaneId, x: f32, y: f32) -> Option<(f32, f32)> {
        let v = self.panes.get(&pane)?;
        Some((x - v.rect.x, y - self.chrome.height() - v.rect.y))
    }

    fn divider_at(&self, x: f32, y: f32) -> Option<DividerRect> {
        let cy = y - self.chrome.height();
        let grab = self.scale().px(DIVIDER_GRAB_DIP);
        self.dividers.iter().copied().find(|d| {
            if !d.draggable {
                return false;
            }
            let r = Rect::from(d.rect);
            Rect::new(r.x - grab, r.y - grab, r.w + 2.0 * grab, r.h + 2.0 * grab).contains(x, cy)
        })
    }

    /// Client-pixel rect of the focused pane's text cursor.
    fn cursor_rect(&self) -> Option<RECT> {
        self.pane_cursor_rect(self.focused_pane()?)
    }

    /// Where a popup of `pane` goes, in client pixels: its text cursor, else (a hidden
    /// cursor) the top-left corner of the pane, else (not on screen) the window's.
    fn pane_anchor(&self, pane: PaneId) -> RECT {
        if let Some(cursor) = self.pane_cursor_rect(pane) {
            return cursor;
        }
        let Some(view) = self.panes.get(&pane) else {
            return RECT::default();
        };
        let (x, y) = (
            view.rect.x as i32,
            (self.chrome.height() + view.rect.y) as i32,
        );
        RECT {
            left: x,
            top: y,
            right: x,
            bottom: y,
        }
    }

    /// Client-pixel rect of the text cursor of `pane`, while the pane is on screen.
    fn pane_cursor_rect(&self, pane: PaneId) -> Option<RECT> {
        let pane = self.panes.get(&pane)?;
        let c = render::lock(&pane.shared).cursor?;
        let top = self.chrome.height();
        Some(RECT {
            left: (pane.rect.x + c.x) as i32,
            top: (top + pane.rect.y + c.y) as i32,
            right: (pane.rect.x + c.right()) as i32,
            bottom: (top + pane.rect.y + c.bottom()) as i32,
        })
    }
}

pub struct Window {
    app: Rc<App>,
    kind: WindowKind,
    core: WindowId,
    hwnd: Cell<HWND>,
    state: RefCell<State>,
    drop_target: RefCell<Option<IDropTarget>>,
    destroying: Cell<bool>,
    script: RefCell<Option<Script>>,
    /// The find bar (created on first use) and the pane it searches while open.
    find: RefCell<Option<Rc<FindBar>>>,
    find_pane: Cell<Option<PaneId>>,
    /// The docked bottom composer bar (created on first use) and the pane it edits.
    composer: RefCell<Option<Rc<ComposerBar>>>,
    composer_pane: Cell<Option<PaneId>>,
    /// Command palette / shortcut list / Find in All Panes (created on first use).
    palette: RefCell<Option<Rc<Palette>>>,
    /// Multi-column keybindings reference overlay (`prefix+?`, created on first use).
    shortcuts_overlay: RefCell<Option<Rc<ShortcutsOverlay>>>,
    /// The Insert Path list in the palette: its pane and the folder that it shows.
    insert_path: RefCell<Option<(PaneId, PathBuf)>>,
    /// UI Automation root (created when a screen reader first asks) and the focused pane's
    /// content generation it last announced.
    uia: RefCell<Option<IRawElementProviderSimple>>,
    uia_generation: Cell<u64>,
    /// The submenus "New Tab with Profile" and "New Window with Profile" of the window menu,
    /// and the profile names that their items open, by index.
    profile_menus: Cell<Option<(HMENU, HMENU)>>,
    profile_names: RefCell<Vec<String>>,
}

impl Window {
    pub fn create(app: &Rc<App>, kind: WindowKind, core: WindowId) -> Result<Rc<Self>> {
        // Each `ws()` borrow ends with its own statement: two in one expression panic.
        let theme = Theme::from_config(app.ws().config(), kind == WindowKind::Quake);
        let show_tab_bar_buttons = app.ws().config().window.tab_bar_buttons;
        let notice = app.ws().update_notice();
        let window = Rc::new(Self {
            app: app.clone(),
            kind,
            core,
            hwnd: Cell::new(HWND::default()),
            state: RefCell::new(State {
                dpi: 96,
                size: (0, 0),
                maximized: false,
                fullscreen: None,
                active: true,
                focused: false,
                // A new core window is focused.
                core_focused: true,
                theme,
                snapshot: None,
                chrome: ChromeLayout::default(),
                sidebar: sidebar::Sidebar::default(),
                show_tab_bar_buttons,
                hover: ChromeHit::None,
                pressed: ChromeHit::None,
                tracking_client: false,
                tracking_nc: false,
                gfx: None,
                panes: HashMap::new(),
                dividers: Vec::new(),
                pane_rects: Vec::new(),
                bars: PaneBars::default(),
                bar_hover: BarHit::None,
                bar_pressed: BarHit::None,
                bar_clicks: BarClickTracker::default(),
                pane_drag: None,
                font_points: 0.0,
                terminal_bg: None,
                preedit: Preedit::default(),
                preedit_pane: None,
                statuses: HashMap::new(),
                key_sequence: None,
                chars: CharAssembler::default(),
                wheel: WheelAccumulator::default(),
                pressed_keys: HashSet::new(),
                mouse_pane: None,
                autoscroll_pane: None,
                pointer: None,
                link_hover: None,
                divider_drag: None,
                tab_drag: None,
                blink_timer: false,
                blink_on: true,
                blink_epoch: 0,
                dock: None,
                slide_away: None,
                dropdown_hiding: false,
                fit_pending: kind == WindowKind::Normal,
                banner: app.config_banner(),
                notice,
                notice_declined: false,
                composer_height: 0.0,
                composer_rect: None,
            }),
            drop_target: RefCell::new(None),
            destroying: Cell::new(false),
            script: RefCell::new(None),
            find: RefCell::new(None),
            find_pane: Cell::new(None),
            composer: RefCell::new(None),
            composer_pane: Cell::new(None),
            palette: RefCell::new(None),
            shortcuts_overlay: RefCell::new(None),
            insert_path: RefCell::new(None),
            uia: RefCell::new(None),
            uia_generation: Cell::new(0),
            profile_menus: Cell::new(None),
            profile_names: RefCell::default(),
        });

        let (style, ex_style) = match kind {
            WindowKind::Normal => (
                WS_OVERLAPPEDWINDOW,
                WS_EX_APPWINDOW | WS_EX_NOREDIRECTIONBITMAP,
            ),
            // WS_THICKFRAME only so the bottom edge can resize it (WM_NCCALCSIZE drops the frame).
            WindowKind::Quake => (
                WS_POPUP | WS_THICKFRAME,
                WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
            ),
        };
        // The window procedure takes ownership of this reference in WM_NCCREATE and releases
        // it in WM_NCDESTROY.
        let raw = Rc::into_raw(window.clone());
        let title = wide("pytty");
        // SAFETY: class registered by App; `raw` stays valid until WM_NCDESTROY.
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                CLASS_NAME,
                pcwstr(&title),
                style,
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
                if window.hwnd.get().is_invalid() {
                    // SAFETY: WM_NCCREATE never ran; reclaim the reference.
                    drop(unsafe { Rc::from_raw(raw) });
                }
                return Err(err);
            }
        };

        let (dpi, theme) = {
            let st = window.state.borrow();
            (st.dpi, st.theme)
        };
        frame::apply_dwm(hwnd, theme.dark, kind == WindowKind::Normal, theme.backdrop);
        window.register_drop_target();
        window.layout_changed();

        if kind == WindowKind::Normal {
            let s = Scale::from_dpi(dpi);
            // SAFETY: sizing our own window; SWP_FRAMECHANGED re-runs WM_NCCALCSIZE with our frame.
            unsafe {
                // Keep the taskbar visible: a captionless window can otherwise be treated as
                // "rude" fullscreen (https://devblogs.microsoft.com/oldnewthing/20250522-00/?p=111211).
                let _ = SetPropW(
                    hwnd,
                    windows::core::w!("NonRudeHWND"),
                    Some(windows::Win32::Foundation::HANDLE(1 as _)),
                );
                // "New Window with Profile", "New Tab with Profile", "Activity" and "Settings"
                // in the window menu (Alt+Space, right-click on the tab strip).
                let menu = GetSystemMenu(hwnd, false);
                if !menu.is_invalid() {
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                    if let (Ok(tab), Ok(new_window)) = (CreatePopupMenu(), CreatePopupMenu()) {
                        let _ = AppendMenuW(
                            menu,
                            MF_POPUP,
                            new_window.0 as usize,
                            windows::core::w!("New Window with Profile"),
                        );
                        let _ = AppendMenuW(
                            menu,
                            MF_POPUP,
                            tab.0 as usize,
                            windows::core::w!("New Tab with Profile"),
                        );
                        window.profile_menus.set(Some((tab, new_window)));
                        window.fill_profile_menus();
                    }
                    for (id, text) in [
                        (IDM_NEW_SPACE, windows::core::w!("New Space")),
                        (IDM_SIDEBAR, windows::core::w!("Show or Hide Sidebar")),
                    ] {
                        let _ = AppendMenuW(menu, MF_STRING, id, text);
                    }
                    let _ =
                        AppendMenuW(menu, MF_STRING, IDM_SERVERS, windows::core::w!("Servers…"));
                    let _ =
                        AppendMenuW(menu, MF_STRING, IDM_ACTIVITY, windows::core::w!("Activity"));
                    let _ =
                        AppendMenuW(menu, MF_STRING, IDM_SETTINGS, windows::core::w!("Settings"));
                    window.update_relaunch_menu();
                }
                // A tab dragged out of another window: put the new window's first tab under
                // the pointer.
                let saved = app.ws().window_frame(core);
                // Before SetWindowPos, which records the normal state.
                let state = app.ws().window_state(core);
                let (x, y, keep_pos) = match app.take_next_window_position() {
                    Some(at) => (
                        at.x - s.px(48.0) as i32,
                        at.y - s.px(20.0) as i32,
                        SWP_NOZORDER,
                    ),
                    None => (0, 0, SWP_NOMOVE | SWP_NOZORDER),
                };
                match saved {
                    // A restored window goes back where it was (physical pixels).
                    Some(f) => {
                        window.state.borrow_mut().fit_pending = false;
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            f.x as i32,
                            f.y as i32,
                            f.width as i32,
                            f.height as i32,
                            SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                        );
                    }
                    None => {
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            x,
                            y,
                            s.px(DEFAULT_SIZE_DIP.0) as i32,
                            s.px(DEFAULT_SIZE_DIP.1) as i32,
                            keep_pos | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                        );
                    }
                }
                // The saved frame is the normal one; the state comes back on top of it.
                let show = match state {
                    WindowState::Maximized => SW_SHOWMAXIMIZED,
                    _ => SW_SHOWDEFAULT,
                };
                let show = if no_activate() {
                    SW_SHOWNOACTIVATE
                } else {
                    show
                };
                let _ = ShowWindow(hwnd, show);
                if state == WindowState::Fullscreen {
                    window.toggle_fullscreen();
                }
            }
        }
        log!(
            "{kind:?} window created: dpi {dpi}, Windows build {}",
            frame::os_build()
        );
        if let Some(script) = app.take_debug_script() {
            window.start_script(script);
        }
        Ok(window)
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd.get()
    }

    pub fn kind(&self) -> WindowKind {
        self.kind
    }

    pub fn core_id(&self) -> WindowId {
        self.core
    }

    /// Destroy the native window (the core already closed it, or the app is quitting).
    pub fn destroy(&self) {
        if !self.destroying.replace(true) {
            // SAFETY: destroying our own window on the UI thread; no borrows held.
            let _ = unsafe { DestroyWindow(self.hwnd()) };
        }
    }

    fn register_drop_target(self: &Rc<Self>) {
        let weak: Weak<Self> = Rc::downgrade(self);
        let target = DropTarget::create(
            self.hwnd(),
            Box::new(move |dropped| {
                if let Some(window) = weak.upgrade() {
                    window.on_drop(dropped);
                }
            }),
        );
        // SAFETY: OLE was initialised on this thread by App; revoked in WM_DESTROY.
        match unsafe { RegisterDragDrop(self.hwnd(), &target) } {
            Ok(()) => *self.drop_target.borrow_mut() = Some(target),
            Err(err) => log!("RegisterDragDrop failed: {err}"),
        }
    }

    fn invalidate(&self) {
        // SAFETY: our own window.
        let _ = unsafe { InvalidateRect(Some(self.hwnd()), None, false) };
    }

    fn update_title(&self) {
        let title = {
            let st = self.state.borrow();
            st.snapshot
                .as_ref()
                .and_then(|s| s.tabs.get(s.active_tab))
                .map_or_else(|| "pytty".to_owned(), |t| t.title.clone())
        };
        let title = if title.is_empty() {
            "pytty".to_owned()
        } else {
            title
        };
        let w = wide(&title);
        // SAFETY: our own window; sends WM_SETTEXT re-entrantly (no borrow held).
        let _ = unsafe { SetWindowTextW(self.hwnd(), pcwstr(&w)) };
    }

    fn focused_pane(&self) -> Option<PaneId> {
        self.state.borrow().focused_pane()
    }

    // ---- mirroring the core ----------------------------------------------------------------

    /// Tabs, splits, focus or titles changed: re-read the snapshot and re-place panes.
    pub fn layout_changed(self: &Rc<Self>) {
        let snapshot = self.app.ws().snapshot(self.core);
        let Some(snapshot) = snapshot else { return };
        let focus_moved = {
            let mut st = self.state.borrow_mut();
            let before = st.focused_pane();
            st.snapshot = Some(snapshot);
            before != st.focused_pane()
        };
        // Also lays out the chrome for the new tabs.
        self.refresh_sidebar();
        if focus_moved && !self.state.borrow().preedit.text.is_empty() {
            self.set_preedit(Preedit::default());
            ime::cancel(self.hwnd());
        }
        self.sync_panes();
        self.sync_composer();
        self.update_title();
        self.invalidate();
        self.close_insert_path_without_pane();
    }

    /// Font size or font config changed: renderers whose font differs are re-fonted, re-grid.
    pub fn font_changed(&self) {
        self.sync_panes();
        self.invalidate();
    }

    /// Show the config problem banner below the tab strip, or remove it for `None`. The
    /// banner takes its rows from the panes.
    pub fn show_config_banner(&self, banner: Option<ProblemBanner>) {
        {
            let mut st = self.state.borrow_mut();
            if st.banner == banner {
                return;
            }
            st.banner = banner;
            st.relayout_chrome(self.kind);
        }
        self.sync_panes();
        self.invalidate();
    }

    /// Show the row of a newer installed build below the config problem banner, or remove it
    /// for `None`. The row takes its height from the panes.
    pub fn show_update_notice(&self, notice: Option<UpdateNotice>) {
        self.update_relaunch_menu();
        {
            let mut st = self.state.borrow_mut();
            if st.notice == notice {
                return;
            }
            st.notice = notice;
            // The check box is for one build.
            st.notice_declined = false;
            st.relayout_chrome(self.kind);
        }
        self.sync_panes();
        self.invalidate();
    }

    /// "Relaunch to Update" is in the window menu, above Settings, while a newer build waits:
    /// also after a dismiss of the row. The hotkey window has no window menu.
    fn update_relaunch_menu(&self) {
        if self.kind != WindowKind::Normal {
            return;
        }
        let title = {
            let ws = self.app.ws();
            (ws.update_waits()).then(|| ws.action_title(pytty_core::Action::RelaunchToUpdate))
        };
        // SAFETY: menu calls on our own window's system menu, on the UI thread. To delete an
        // item that is not there does nothing.
        unsafe {
            let menu = GetSystemMenu(self.hwnd(), false);
            if menu.is_invalid() {
                return;
            }
            let _ = DeleteMenu(menu, IDM_RELAUNCH as u32, MF_BYCOMMAND);
            if let Some(title) = title {
                let title = wide(&title);
                let _ = InsertMenuW(
                    menu,
                    IDM_SETTINGS as u32,
                    MF_BYCOMMAND | MF_STRING,
                    IDM_RELAUNCH,
                    pcwstr(&title),
                );
            }
        }
    }

    fn relaunch_to_update(&self) {
        // Not a second question while the installed build starts.
        if !self.app.relaunching() {
            self.perform("relaunch_to_update", None);
        }
    }

    /// A click on the row of a newer build.
    fn notice_clicked(&self, hit: ChromeHit) {
        self.invalidate();
        match hit {
            ChromeHit::NoticeDecline => {
                let mut st = self.state.borrow_mut();
                st.notice_declined = !st.notice_declined;
            }
            ChromeHit::NoticeDismiss => {
                let never_again = self.state.borrow().notice_declined;
                self.app.dismiss_update_notice(never_again);
            }
            ChromeHit::NoticeRelaunch => self.relaunch_to_update(),
            _ => {}
        }
    }

    /// What a pane's programs report changed: redraw its tab's status dot.
    pub fn pane_status_changed(&self, pane: PaneId, status: pytty_core::PaneStatus) {
        let mut st = self.state.borrow_mut();
        if status.records.is_empty() && status.indicator.is_none() {
            st.statuses.remove(&pane);
        } else {
            st.statuses.insert(pane, status);
        }
        drop(st);
        self.invalidate();
    }

    /// A pane's profile (font, badge) changed.
    pub fn pane_appearance_changed(&self, _pane: PaneId) {
        self.sync_panes();
        self.invalidate();
    }

    /// Make the native pane views match the core's active tab: create, attach, detach and
    /// drop visuals, then resize renderers and sessions whose rectangles changed.
    fn sync_panes(&self) {
        let (tab, title_bars, area, gap, scale) = {
            let st = self.state.borrow();
            if st.size.0 == 0 || st.size.1 == 0 {
                return;
            }
            let Some(snap) = st.snapshot.as_ref() else {
                return;
            };
            let Some(tab) = snap.tabs.get(snap.active_tab) else {
                return;
            };
            (
                tab.id,
                tab.title_bars,
                st.content_rect(),
                st.gap(),
                st.scale(),
            )
        };
        let (rects, bars, live, fonts, points, padding) = {
            let ws = self.app.ws();
            let strip = scale.px(pane_bar::BAR_HEIGHT);
            let Some(rects) = ws.layout_rects(tab, area.to_core(), gap, strip) else {
                return;
            };
            // The pin button is there for panes `pin_pane` applies to.
            let bars = PaneBars::compute(
                rects.panes.iter().map(|p| {
                    let can_pin = ws.action_info(pytty_core::Action::PinPane, p.pane).enabled;
                    (p.pane, Rect::from(p.rect).snapped(), can_pin, p.collapsed)
                }),
                scale,
                title_bars,
            );
            let snap = ws.snapshot(self.core);
            // Every pane of the window, also those of spaces that do not show: their views
            // stay as those of other tabs do. The pinned one is in each tab's nodes.
            let spaces = ws.spaces(self.core);
            let live: HashMap<PaneId, Arc<Session>> = spaces
                .iter()
                .flat_map(|w| w.spaces.iter())
                .flat_map(|space| space.tabs.iter())
                .flat_map(tab_model::panes)
                .filter_map(|p| ws.session_handle(p).map(|s| (p, s)))
                .collect();
            let points = snap.map_or(ws.config().font.size, |s| s.font_size);
            // Each pane's font: its profile's family and features at the window's size.
            let fonts: HashMap<PaneId, FontConfig> = rects
                .panes
                .iter()
                .map(|p| (p.pane, ws.pane_font_config(p.pane)))
                .collect();
            (
                rects,
                bars,
                live,
                fonts,
                points,
                f32::from(ws.config().window.padding),
            )
        };
        let gpu = self.ensure_gfx();
        self.state.borrow_mut().font_points = points;

        let mut resized: Vec<(PaneId, GridSize)> = Vec::new();
        let mut fit: Option<(u32, u32, u32)> = None;
        {
            let mut guard = self.state.borrow_mut();
            let st = &mut *guard;
            st.dividers = rects.dividers.clone();
            st.pane_rects = rects.panes.clone();
            st.bars = bars;
            // A pane drag goes on while its pane stays on screen.
            let on_screen = |pane| rects.panes.iter().any(|p| p.pane == pane);
            let pinned = st
                .snapshot
                .as_ref()
                .map(|s| s.pinned.as_slice())
                .unwrap_or_default();
            match st.pane_drag.as_mut() {
                Some(drag) if on_screen(drag.pane) => drag.retarget(&rects.panes, pinned),
                _ => st.pane_drag = None,
            }

            // Drop views of panes that left this window (closed, or their tab moved away).
            let dead: Vec<PaneId> = st
                .panes
                .keys()
                .filter(|id| !live.contains_key(id))
                .copied()
                .collect();
            for id in dead {
                if let Some(view) = st.panes.remove(&id) {
                    self.app.renderer().remove(&view.shared);
                    if view.attached
                        && let (Some(gfx), Some(layer)) = (st.gfx.as_ref(), view.layer.as_ref())
                    {
                        gfx.tree.remove_pane(layer);
                    }
                }
            }
            // Detach panes of other tabs and panes collapsed to thin strips by zoom (their
            // renderers, swap chains and PTY sizes stay intact until expanded again).
            let visible: HashSet<PaneId> = rects
                .panes
                .iter()
                .filter(|p| p.collapsed.is_none())
                .map(|p| p.pane)
                .collect();
            for (id, view) in st.panes.iter_mut() {
                if view.attached && !visible.contains(id) {
                    view.attached = false;
                    render::lock(&view.shared).visible = false;
                    if let (Some(gfx), Some(layer)) = (st.gfx.as_ref(), view.layer.as_ref()) {
                        gfx.tree.remove_pane(layer);
                    }
                }
            }

            st.composer_rect = None;
            let composer_target = self.composer_pane.get();
            let composer_wanted = st.composer_height;
            let top_offset = st.chrome.height();

            for placed in &rects.panes {
                if placed.collapsed.is_some() {
                    continue;
                }
                let Some(session) = live.get(&placed.pane) else {
                    continue;
                };
                // The terminal is what the title bar leaves of the pane, minus any docked
                // composer inside that pane.
                let (_, mut rect) =
                    pane_bar::split(Rect::from(placed.rect).snapped(), scale, title_bars);
                if Some(placed.pane) == composer_target && composer_wanted > 0.0 {
                    let take = composer_wanted.min((rect.h - 40.0).max(0.0));
                    if take > 0.0 {
                        rect.h -= take;
                        st.composer_rect = Some(Rect::new(
                            rect.x,
                            top_offset + rect.y + rect.h,
                            rect.w,
                            take,
                        ));
                    }
                }
                let view = st.panes.entry(placed.pane).or_insert_with(|| {
                    let shared = Arc::new(Mutex::new(PaneRender {
                        pane: placed.pane,
                        session: session.clone(),
                        renderer: None,
                        frame: Frame::default(),
                        visible: false,
                        force: true,
                        cursor: None,
                        background: None,
                        window: self.hwnd().0 as isize,
                    }));
                    self.app.renderer().add(shared.clone());
                    PaneView {
                        shared,
                        layer: None,
                        overlay: None,
                        font: None,
                        rect: Rect::default(),
                        attached: false,
                    }
                });
                if let (Some(gpu), Some(gfx)) = (gpu.as_ref(), st.gfx.as_ref()) {
                    if view.layer.is_none() {
                        match Layer::new(gpu) {
                            Ok(layer) => view.layer = Some(layer),
                            Err(err) => log!("pane visual failed: {err}"),
                        }
                    }
                    if let Some(layer) = view.layer.as_ref() {
                        if !view.attached {
                            if let Err(err) = gfx.tree.add_pane(layer) {
                                log!("attach pane failed: {err}");
                            }
                            view.attached = true;
                        }
                        let _ = layer.set_bounds(rect);
                    }
                } else {
                    view.attached = true;
                }

                let size_changed = view.rect != rect;
                view.rect = rect;
                let (w, h) = (rect.w.max(1.0) as u32, rect.h.max(1.0) as u32);
                let mut shared = render::lock(&view.shared);
                shared.visible = view.attached;
                shared.force = true;
                let font = fonts.get(&placed.pane).cloned().unwrap_or_default();
                if shared.renderer.is_none()
                    && let Some(layer) = view.layer.as_ref()
                {
                    // SAFETY: wgpu keeps its own reference to the visual, which lives in
                    // `view.layer` until the pane view is dropped.
                    let target = SurfaceTarget::Windows(unsafe {
                        WindowsTarget::composition_visual(layer.visual_ptr())
                    });
                    match Renderer::new(target, (w, h), scale.0, font.clone()) {
                        Ok(mut renderer) => {
                            renderer.set_padding(Padding::uniform(padding));
                            shared.renderer = Some(renderer);
                            view.font = Some(font);
                            if let Some(gpu) = gpu.as_ref() {
                                // wgpu set the swap chain as the visual's content but does not commit.
                                gpu.commit();
                            }
                        }
                        Err(err) => log!("renderer for pane {} failed: {err}", placed.pane.get()),
                    }
                } else if let Some(renderer) = shared.renderer.as_mut()
                    && view.font.as_ref() != Some(&font)
                {
                    if let Err(err) = renderer.set_font(font.clone()) {
                        log!("font change failed: {err}");
                    }
                    view.font = Some(font);
                    if size_changed && let Err(err) = renderer.resize(w, h, scale.0) {
                        log!("renderer resize failed: {err}");
                    }
                } else if size_changed
                    && let Some(renderer) = shared.renderer.as_mut()
                    && let Err(err) = renderer.resize(w, h, scale.0)
                {
                    log!("renderer resize failed: {err}");
                }
                if let Some(renderer) = shared.renderer.as_mut() {
                    renderer.set_padding(Padding::uniform(padding));
                    let (cols, rows) = renderer.grid_size_for(w, h);
                    let (cw, ch) = renderer.cell_size();
                    let pad = (padding * scale.0).round() as u32;
                    resized.push((
                        placed.pane,
                        GridSize {
                            cols,
                            rows,
                            cell_width: cw,
                            cell_height: ch,
                            padding_x: pad,
                            padding_y: pad,
                        },
                    ));
                    if st.fit_pending {
                        st.fit_pending = false;
                        fit = Some((cw, ch, pad));
                    }
                }
            }
        }

        for (pane, grid) in resized {
            if let Some(session) = live.get(&pane)
                && session.pane_size() != grid
                && let Err(err) = session.resize(grid)
            {
                log!("resize pane {} failed: {err}", pane.get());
            }
        }
        if let Some(gpu) = gpu.as_ref() {
            gpu.commit();
        }
        if let Some((cw, ch, pad)) = fit {
            self.fit_to_grid(cw, ch, pad);
        }
        self.place_find();
        self.place_composer();
        self.app.wake_renderer();
    }

    /// First renderer of a new window: size it to the configured columns and rows.
    fn fit_to_grid(&self, cell_w: u32, cell_h: u32, pad: u32) {
        let (cols, rows, side, strip, splits) = {
            let ws = self.app.ws();
            let cfg = &ws.config().window;
            let st = self.state.borrow();
            let single = st.dividers.is_empty();
            (
                u32::from(cfg.columns),
                u32::from(cfg.rows),
                st.sidebar.layout.width() as i32,
                // Above the grid: the tab strip and the pane's title bar
                // (`pane_title_bars = "always"`).
                (st.chrome.height() + st.bars.height()) as i32,
                !single,
            )
        };
        if splits || self.state.borrow().maximized {
            return;
        }
        let client_w = (cols * cell_w + 2 * pad) as i32 + side;
        let client_h = (rows * cell_h + 2 * pad) as i32 + strip;
        let hwnd = self.hwnd();
        // SAFETY: geometry queries and a resize of our own window; no borrows held.
        unsafe {
            let (mut window, mut client) = (RECT::default(), RECT::default());
            if GetWindowRect(hwnd, &mut window).is_err()
                || GetClientRect(hwnd, &mut client).is_err()
            {
                return;
            }
            let extra_w = (window.right - window.left) - (client.right - client.left);
            let extra_h = (window.bottom - window.top) - (client.bottom - client.top);
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let (max_w, max_h) = if GetMonitorInfoW(monitor, &mut info).as_bool() {
                (
                    info.rcWork.right - info.rcWork.left,
                    info.rcWork.bottom - info.rcWork.top,
                )
            } else {
                (i32::MAX, i32::MAX)
            };
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                (client_w + extra_w).min(max_w),
                (client_h + extra_h).min(max_h),
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    // ---- rendering -------------------------------------------------------------------------

    /// Draw every visible pane now, on the UI thread (live resize must not show stale frames).
    fn render_now(&self) {
        let st = self.state.borrow();
        for view in st.panes.values().filter(|v| v.attached) {
            let mut shared = render::lock(&view.shared);
            shared.force = true;
            shared.draw();
        }
    }

    // ---- accessibility (UI Automation, see uia.rs) ---------------------------------------------

    /// The focused pane's visible text for screen readers.
    pub fn accessibility_text(&self) -> Option<(PaneId, pytty_core::AccessibilityText)> {
        let pane = self.focused_pane()?;
        let text = self.app.ws().session(pane)?.accessibility_text();
        Some((pane, text))
    }

    /// Screen position of a pane's grid and its cell size.
    pub fn accessibility_geometry(&self, pane: PaneId) -> Option<uia::Geometry> {
        let st = self.state.borrow();
        let view = st.panes.get(&pane)?;
        let shared = render::lock(&view.shared);
        let (cw, ch) = shared.renderer.as_ref()?.cell_size();
        let size = shared.session.size();
        let mut origin = POINT {
            x: (view.rect.x + size.padding_x as f32) as i32,
            y: (st.chrome.height() + view.rect.y + size.padding_y as f32) as i32,
        };
        // SAFETY: coordinate conversion for our own window.
        let _ = unsafe { ClientToScreen(self.hwnd(), &mut origin) };
        Some(uia::Geometry {
            x: f64::from(origin.x),
            y: f64::from(origin.y),
            cell_w: f64::from(cw),
            cell_h: f64::from(ch),
        })
    }

    /// The viewport cell at a screen point, if it is over `pane`.
    pub fn accessibility_cell_at(&self, pane: PaneId, x: f64, y: f64) -> Option<CellPoint> {
        let mut pt = POINT {
            x: x as i32,
            y: y as i32,
        };
        // SAFETY: coordinate conversion for our own window.
        let _ = unsafe { ScreenToClient(self.hwnd(), &mut pt) };
        let (px, py) = self
            .state
            .borrow()
            .pane_point(pane, pt.x as f32, pt.y as f32)?;
        Some(self.app.ws().session(pane)?.cell_at(px, py))
    }

    /// ITextRangeProvider::Select: select cells (inclusive), or clear for a caret range.
    pub fn accessibility_select(&self, pane: PaneId, range: Option<(CellPoint, CellPoint)>) {
        if let Some(session) = self.app.ws().session(pane) {
            let result = match range {
                Some((start, end)) => session.select(start, end, false),
                None => session.clear_selection(),
            };
            if let Err(err) = result {
                log!("accessibility selection failed: {err}");
            }
        }
        self.app.wake_renderer();
    }

    /// After output or cursor movement in the focused pane: text-changed / caret events.
    fn announce_text_change(&self, pane: PaneId) {
        let provider = self.uia.borrow().clone();
        let Some(provider) = provider else { return };
        let generation = self
            .app
            .ws()
            .session(pane)
            .map_or(0, |s| s.content_generation());
        let caret_only = self.uia_generation.replace(generation) == generation;
        uia::raise_text_changed(&provider, caret_only);
    }

    /// The render thread saw a pane's cursor cell or background change.
    fn pane_state_changed(&self, pane: PaneId) {
        let (focused, background) = {
            let st = self.state.borrow();
            let focused = st.focused_pane() == Some(pane);
            (
                focused,
                st.panes
                    .get(&pane)
                    .and_then(|v| render::lock(&v.shared).background),
            )
        };
        if !focused {
            return;
        }
        self.announce_text_change(pane);
        let (bg_changed, composing) = {
            let mut st = self.state.borrow_mut();
            let changed = st.terminal_bg != background;
            st.terminal_bg = background;
            (changed, !st.preedit.text.is_empty())
        };
        if composing {
            self.update_ime_position();
        }
        if bg_changed {
            self.invalidate();
        }
        self.update_blink_timer();
    }

    /// Run the caret blink timer only while the focused pane's cursor blinks, and restart the
    /// cycle when typing, focus or cursor movement keeps the cursor visible.
    fn update_blink_timer(&self) {
        let (blinking, epoch) = {
            let ws = self.app.ws();
            let st = self.state.borrow();
            if st.focused {
                st.focused_pane()
                    .and_then(|p| ws.session(p))
                    .map_or((false, 0), |s| {
                        (s.cursor_blinking(), s.cursor_blink_epoch())
                    })
            } else {
                (false, 0)
            }
        };
        let mut st = self.state.borrow_mut();
        let was_running = st.blink_timer;
        let reset = epoch != st.blink_epoch;
        st.blink_epoch = epoch;
        if blinking {
            if was_running && !reset {
                return;
            }
            let was_off = !st.blink_on;
            st.blink_timer = true;
            st.blink_on = true;
            drop(st);
            // SAFETY: (re-)arming a timer on our own window.
            unsafe {
                SetTimer(Some(self.hwnd()), TIMER_BLINK, GetCaretBlinkTime(), None);
            }
            if was_off {
                self.set_blink(true);
            }
        } else if was_running {
            st.blink_timer = false;
            st.blink_on = true;
            drop(st);
            // SAFETY: timer on our own window.
            unsafe {
                let _ = KillTimer(Some(self.hwnd()), TIMER_BLINK);
            }
            self.set_blink(true);
        }
    }

    fn set_blink(&self, on: bool) {
        self.state.borrow_mut().blink_on = on;
        if let Some(pane) = self.focused_pane() {
            if let Some(session) = self.app.ws().session(pane) {
                session.set_cursor_blink_on(on);
            }
            self.app.wake_renderer();
        }
    }

    /// The window's own D2D/DComp objects, created on demand. `None` without a GPU.
    fn ensure_gfx(&self) -> Option<Rc<Gpu>> {
        let gpu = self.app.gpu().ok()?;
        let mut st = self.state.borrow_mut();
        let stale = st.gfx.as_ref().is_none_or(|g| !Rc::ptr_eq(&g.gpu, &gpu));
        if stale {
            // Visuals of the old device are gone: renderers must be rebuilt on new ones.
            st.gfx = None;
            for view in st.panes.values_mut() {
                drop_renderer(view);
            }
            let tree = WindowTree::new(&gpu, self.hwnd());
            let fonts = Fonts::new(&gpu.dwrite, st.scale());
            match (tree, fonts) {
                (Ok(tree), Ok(fonts)) => {
                    st.gfx = Some(Gfx {
                        gpu: gpu.clone(),
                        tree,
                        fonts,
                    })
                }
                (Err(err), _) | (_, Err(err)) => {
                    log!("window graphics failed: {err}");
                    return None;
                }
            }
        }
        Some(gpu)
    }

    /// Chrome, terminal-area background and pane overlays (Direct2D).
    fn render_chrome(&self) {
        let had_gfx = self.state.borrow().gfx.is_some();
        let Some(gpu) = self.ensure_gfx() else { return };
        if !had_gfx {
            // New visual tree: panes need new visuals and renderers.
            self.sync_panes();
        }
        if let Err(err) = self.render_chrome_with(&gpu) {
            log!("render failed: {err}");
            if gpu.is_lost() {
                self.app.device_lost();
            }
        }
    }

    fn render_chrome_with(&self, gpu: &Rc<Gpu>) -> Result<()> {
        let bar_panes: Vec<PaneId> = {
            let st = self.state.borrow();
            st.bars.bars.iter().map(|bar| bar.pane).collect()
        };
        let (opacity, dim_amount, bar_titles) = {
            let ws = self.app.ws();
            (
                ws.config().window.opacity.clamp(0.0, 1.0),
                ws.config().window.dim_inactive_panes.clamp(0.0, 1.0),
                bar_panes
                    .iter()
                    .map(|pane| ws.pane_title(*pane))
                    .collect::<Vec<_>>(),
            )
        };
        let mut guard = self.state.borrow_mut();
        let st = &mut *guard;
        if st.size.0 == 0 || st.size.1 == 0 {
            return Ok(());
        }
        let scale = st.scale();
        let focused = st.focused_pane();
        let split = st.panes.values().filter(|v| v.attached).count() > 1;
        let Some(gfx) = st.gfx.as_mut() else {
            return Ok(());
        };
        if gfx.fonts.scale != scale {
            gfx.fonts = Fonts::new(&gpu.dwrite, scale)?;
        }

        let mut palette = st.theme.palette();
        if let Some(bg) = st.terminal_bg {
            palette.terminal_bg = Color::from_rgb(bg, opacity);
            palette.tab_selected = palette.terminal_bg;
        }
        let (w, h) = st.size;
        let strip_h = st.chrome.height();
        let indicators: Vec<Option<Color>> = st
            .snapshot
            .as_ref()
            .map(|snap| {
                tab_model::status_panes(snap)
                    .iter()
                    .map(|panes| {
                        panes
                            .iter()
                            .filter_map(|p| st.statuses.get(p))
                            .filter_map(status_dot)
                            .min_by_key(|(rank, _)| *rank)
                            .map(|(_, c)| c)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut titles: Vec<String> = st
            .snapshot
            .as_ref()
            .map(|s| s.tabs.iter().map(|t| t.title.clone()).collect())
            .unwrap_or_default();
        let selected = st.snapshot.as_ref().map_or(0, |s| s.active_tab);
        if let (Some(first), Some(title)) = (&st.key_sequence, titles.get_mut(selected)) {
            *title = crate::labels::key_sequence_title(first, title);
        }

        if strip_h > 0.0 {
            let view = ChromeView {
                layout: &st.chrome,
                titles: &titles,
                selected,
                hover: st.hover,
                pressed: st.pressed,
                active: st.active,
                maximized: st.maximized,
                palette: &palette,
                indicators: &indicators,
                banner: st.banner.as_ref(),
                notice: st.notice.as_ref(),
                notice_declined: st.notice_declined,
            };
            gfx.tree.chrome.draw(gpu, w, strip_h as u32, |dc| {
                paint::chrome(dc, &gpu.d2d_factory, &gfx.fonts, &view)
            })?;
        } else {
            gfx.tree.chrome.clear()?;
        }

        let content = Rect::new(0.0, strip_h, w as f32, (h as f32 - strip_h).max(0.0));
        let dividers: Vec<Rect> = st
            .dividers
            .iter()
            .map(|d| Rect::from(d.rect).snapped())
            .collect();
        // Pane title bars, and where a dragged pane would land.
        let pinned = st
            .snapshot
            .as_ref()
            .map(|s| s.pinned.as_slice())
            .unwrap_or_default();
        let accent = super::theme::accent();
        let highlight = st
            .pane_drag
            .as_ref()
            .and_then(PaneDrag::target)
            .map(|target| (target.highlight, accent.with_alpha(DROP_HIGHLIGHT_ALPHA)));
        let bars: Vec<BarView<'_>> = st
            .bars
            .bars
            .iter()
            .zip(&bar_titles)
            .map(|(bar, title)| BarView {
                bar,
                title,
                focused: focused == Some(bar.pane),
                pinned: pinned.contains(&bar.pane),
                hovered: st.bar_hover == BarHit::Bar(bar.pane),
                pin: match (st.bar_pressed, st.bar_hover) {
                    (BarHit::Pin(p), BarHit::Pin(h)) if p == bar.pane && h == p => {
                        ButtonState::Pressed
                    }
                    (BarHit::None, BarHit::Pin(h)) if h == bar.pane => ButtonState::Hover,
                    _ => ButtonState::Normal,
                },
            })
            .collect();
        let side = &mut st.sidebar;
        gfx.tree.content.set_bounds(content)?;
        gfx.tree
            .content
            .draw(gpu, content.w as u32, content.h as u32, |dc| {
                paint::content(
                    dc,
                    &gfx.fonts,
                    &ContentView {
                        size: (content.w, content.h),
                        left: side.layout.width(),
                        dividers: &dividers,
                        bars: &bars,
                        highlight,
                        active: st.active,
                        accent,
                        palette: &palette,
                    },
                )?;
                side.draw(dc, &gpu.dwrite, scale, opacity, palette.divider)
            })?;

        // Overlays: dim inactive split panes (`window.dim_inactive_panes`), and the part of
        // the drop highlight over each terminal.
        for (id, view) in st.panes.iter_mut().filter(|(_, v)| v.attached) {
            let Some(layer) = view.layer.as_ref() else {
                continue;
            };
            let background = render::lock(&view.shared).background;
            let dim = (split && Some(*id) != focused && dim_amount > 0.0).then(|| {
                background
                    .map_or(palette.terminal_bg, |bg| Color::from_rgb(bg, 1.0))
                    .with_alpha(dim_amount)
            });
            let highlight = highlight.and_then(|(rect, color)| {
                let over = rect.intersection(&view.rect)?;
                Some((over.relative_to(&view.rect), color))
            });
            if dim.is_none() && highlight.is_none() {
                if let Some(overlay) = view.overlay.as_mut() {
                    overlay.clear()?;
                }
                continue;
            }
            if view.overlay.is_none() {
                let overlay = Layer::new(gpu)?;
                layer.add_child(&overlay)?;
                view.overlay = Some(overlay);
            }
            let size = (view.rect.w, view.rect.h);
            if let Some(overlay) = view.overlay.as_mut() {
                overlay.draw(gpu, size.0 as u32, size.1 as u32, |dc| {
                    paint::pane_overlay(dc, size, dim, highlight)
                })?;
            }
        }

        drop(guard);
        gpu.commit();
        Ok(())
    }

    /// The system theme changed (or the device was lost): drop GPU state and repaint.
    pub fn reset_graphics(&self) {
        let mut st = self.state.borrow_mut();
        st.gfx = None;
        for view in st.panes.values_mut() {
            drop_renderer(view);
        }
        drop(st);
        self.invalidate();
    }

    // ---- window actions ----------------------------------------------------------------------

    pub fn toggle_fullscreen(&self) {
        if self.kind == WindowKind::Quake {
            return;
        }
        let hwnd = self.hwnd();
        let saved = self.state.borrow_mut().fullscreen.take();
        // SAFETY: style and placement changes on our own window; no borrow is held across them.
        unsafe {
            match saved {
                Some(saved) => {
                    SetWindowLongPtrW(hwnd, GWL_STYLE, saved.style.0 as isize);
                    let _ = SetWindowPlacement(hwnd, &saved.placement);
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE
                            | SWP_NOSIZE
                            | SWP_NOZORDER
                            | SWP_NOOWNERZORDER
                            | SWP_FRAMECHANGED,
                    );
                }
                None => {
                    let style = WINDOW_STYLE(GetWindowLongPtrW(hwnd, GWL_STYLE) as u32);
                    let mut placement = WINDOWPLACEMENT {
                        length: size_of::<WINDOWPLACEMENT>() as u32,
                        ..Default::default()
                    };
                    let _ = GetWindowPlacement(hwnd, &mut placement);
                    let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                    let mut info = MONITORINFO {
                        cbSize: size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    if !GetMonitorInfoW(monitor, &mut info).as_bool() {
                        return;
                    }
                    self.state.borrow_mut().fullscreen = Some(Fullscreen { style, placement });
                    SetWindowLongPtrW(
                        hwnd,
                        GWL_STYLE,
                        ((style & !WS_OVERLAPPEDWINDOW) | WS_POPUP).0 as isize,
                    );
                    let r = info.rcMonitor;
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOP),
                        r.left,
                        r.top,
                        r.right - r.left,
                        r.bottom - r.top,
                        SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
                    );
                }
            }
        }
        self.state.borrow_mut().relayout_chrome(self.kind);
        self.sync_panes();
        self.invalidate();
    }

    /// Hotkey window: slide in at `[hotkey] position` / `screen` / `height` / `width`, or slide
    /// out.
    pub fn toggle_dropdown(&self) {
        let hwnd = self.hwnd();
        // SAFETY: plain queries.
        let shown = unsafe { IsWindowVisible(hwnd).as_bool() && GetForegroundWindow() == hwnd };
        if shown {
            self.hide_dropdown();
            return;
        }
        // SAFETY: cancel a slide-out still in flight.
        let _ = unsafe { KillTimer(Some(hwnd), TIMER_DROPDOWN_HIDE) };
        self.state.borrow_mut().dropdown_hiding = false;
        let cfg = self.app.ws().config().hotkey.clone();
        let Some((work, monitor, dpi)) = dropdown_monitor(cfg.screen) else {
            return;
        };
        let lengths = hotkey_lengths(&cfg, self.dropdown_cells(dpi));
        let placement = crate::dropdown::place(cfg.position, lengths, work, monitor);
        let animate = slide_enabled(cfg.animation_ms) && placement.away.is_some();
        {
            let mut st = self.state.borrow_mut();
            st.dock = Some(
                placement
                    .resize_edge
                    .map_or(frame::Dock::Fixed, frame::Dock::Resizable),
            );
            st.slide_away = placement.away;
        }
        let r = placement.rect;
        // Position (and lay out) while hidden, park the content outside the window, then show
        // and slide it in, so no frame ever shows it in its final place too early.
        // SAFETY: position and visibility of our own window; no borrow held.
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                r.x as i32,
                r.y as i32,
                r.w as i32,
                r.h as i32,
                SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        let away = placement.away.filter(|_| animate);
        if let Some((x, y)) = away {
            self.with_tree(|tree| tree.set_offset(x, y));
        }
        // SAFETY: as above.
        unsafe {
            if no_activate() {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
            }
        }
        match away {
            Some(away) => self.slide(away, true, cfg.animation_ms),
            None => self.with_tree(|tree| tree.set_offset(0.0, 0.0)),
        }
        self.place_find();
        self.place_composer();
    }

    /// The cells of the hotkey window's font at `dpi` with its padding and its tab strip, in
    /// physical pixels: how its rows and columns become the size of the window.
    fn dropdown_cells(&self, dpi: u32) -> Cells {
        let scale = Scale::from_dpi(dpi);
        let (font, padding) = {
            let ws = self.app.ws();
            (
                ws.hotkey_font_config(Some(self.core)),
                f32::from(ws.config().window.padding),
            )
        };
        let (width, height) = match pytty_render::cell_metrics(&font, scale.0) {
            Ok(m) => (m.cell_width, m.cell_height),
            Err(err) => {
                log!("hotkey window cells: {err}");
                (8, 16)
            }
        };
        let padding = 2 * (padding * scale.0).round() as u32;
        Cells {
            width,
            height,
            extra_width: padding,
            extra_height: padding + scale.px(crate::chrome::STRIP_HEIGHT) as u32,
            scale: 1.0,
        }
    }

    /// The hotkey window is on the screen, and does not slide out now.
    pub fn is_shown(&self) -> bool {
        // SAFETY: plain query.
        unsafe { IsWindowVisible(self.hwnd()) }.as_bool() && !self.state.borrow().dropdown_hiding
    }

    fn hide_dropdown(&self) {
        let hwnd = self.hwnd();
        if std::mem::replace(&mut self.state.borrow_mut().dropdown_hiding, true) {
            return;
        }
        let ms = self.app.ws().config().hotkey.animation_ms;
        let away = self.state.borrow().slide_away.filter(|_| slide_enabled(ms));
        let Some(away) = away else {
            // SAFETY: hide our own window.
            let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
            self.state.borrow_mut().dropdown_hiding = false;
            self.place_find();
            self.place_composer();
            return;
        };
        self.slide(away, false, ms);
        // SAFETY: timer on our own window; it hides the window when the slide is over.
        unsafe { SetTimer(Some(hwnd), TIMER_DROPDOWN_HIDE, ms, None) };
    }

    fn slide(&self, away: (f32, f32), slide_in: bool, ms: u32) {
        let Ok(gpu) = self.app.gpu() else { return };
        let st = self.state.borrow();
        if let Some(gfx) = st.gfx.as_ref()
            && let Err(err) = gfx.tree.slide(&gpu, away, slide_in, f64::from(ms) / 1000.0)
        {
            log!("dropdown animation failed: {err}");
        }
    }

    fn with_tree(&self, f: impl FnOnce(&WindowTree) -> Result<()>) {
        let st = self.state.borrow();
        if let Some(gfx) = st.gfx.as_ref() {
            if let Err(err) = f(&gfx.tree) {
                log!("visual update failed: {err}");
            }
            gfx.gpu.commit();
        }
    }

    // ---- find bar ----------------------------------------------------------------------------

    /// `find` action (Ctrl+Shift+F): open the bar on `pane`, or re-focus it, with all of the
    /// last text selected, so that typing replaces it.
    pub fn show_find(self: &Rc<Self>, pane: PaneId) {
        if self.find.borrow().is_none() {
            let (dark, dpi) = {
                let st = self.state.borrow();
                (st.theme.dark, st.dpi)
            };
            match FindBar::create(self.app.hinstance(), self, dark, dpi) {
                Ok(bar) => *self.find.borrow_mut() = Some(bar),
                Err(err) => {
                    log!("find bar failed: {err}");
                    return;
                }
            }
        }
        let previous = self.find_pane.replace(Some(pane));
        if let Some(previous) = previous.filter(|p| *p != pane) {
            // Moving to another pane: clear the old pane's highlights and cover.
            let mut ws = self.app.ws();
            let _ = ws.search_query(previous, &SearchQuery::default());
            if let Some(session) = ws.session(previous) {
                session.set_search_cover(None);
            }
        }
        self.place_find();
        self.place_composer();
        let bar = self.find.borrow().clone();
        if let Some(bar) = bar {
            bar.focus();
            // Re-run the current text on this pane (a new pane, or highlights were cleared).
            self.find_changed();
        }
        // SAFETY: timer on our own window.
        unsafe { SetTimer(Some(self.hwnd()), TIMER_FIND_COUNT, FIND_COUNT_MS, None) };
    }

    /// A key in the find field: the `find` shortcut runs there too, so it selects the text
    /// again. The field keeps the other shortcuts, because some are its own editing keys
    /// (Shift+Insert, Ctrl+Shift+End). Returns whether the key was used.
    pub fn find_field_key(self: &Rc<Self>, key: &KeyEvent) -> bool {
        let Some(pane) = self.find_pane.get() else {
            return false;
        };
        let action = self.app.ws().lookup_key(key);
        if action != Some(pytty_core::Action::Find) {
            return false;
        }
        self.show_find(pane);
        true
    }

    /// The field or a toggle changed: search again.
    pub fn find_changed(&self) {
        let (Some(pane), Some(bar)) = (self.find_pane.get(), self.find.borrow().clone()) else {
            return;
        };
        let q = bar.query();
        let query = SearchQuery {
            pattern: q.pattern.clone(),
            regex: q.regex,
            case: if q.case_sensitive {
                SearchCase::Sensitive
            } else {
                SearchCase::Smart
            },
        };
        let result = self.app.ws().search_query(pane, &query);
        let status = match result {
            Ok(status) => Some(status),
            Err(err) => {
                log!("search: {err}");
                None
            }
        };
        bar.set_count(&crate::labels::search_count(
            status.as_ref(),
            q.pattern.is_empty(),
        ));
        self.refresh_find_see_through();
        self.app.wake_renderer();
    }

    /// Enter / Shift+Enter / the arrow buttons: `older` walks into history.
    pub fn find_step(&self, older: bool) {
        let Some(pane) = self.find_pane.get() else {
            return;
        };
        self.perform(
            if older { "find_next" } else { "find_previous" },
            Some(pane),
        );
    }

    /// `SearchUpdated` from the core (F3 in the terminal, or our own steps).
    pub fn find_status(&self, pane: PaneId, status: &pytty_core::SearchStatus) {
        if self.find_pane.get() != Some(pane) {
            return;
        }
        if let Some(bar) = self.find.borrow().as_ref() {
            let empty = bar.query().pattern.is_empty();
            bar.set_count(&crate::labels::search_count(Some(status), empty));
        }
        self.refresh_find_see_through();
    }

    /// The bar is translucent while the selected match shows under it: the scrollback did not
    /// permit to scroll the match clear (ADR 0003). Find next and previous report through
    /// `find_status` after their scroll; the count timer catches a scroll by the user.
    fn refresh_find_see_through(&self) {
        let (Some(pane), Some(bar)) = (self.find_pane.get(), self.find.borrow().clone()) else {
            return;
        };
        let covered = self
            .app
            .ws()
            .session(pane)
            .is_some_and(|s| s.search_match_covered());
        bar.set_see_through(covered);
    }

    fn refresh_find_count(&self) {
        let Some(pane) = self.find_pane.get() else {
            return;
        };
        let status = self.app.ws().session(pane).map(|s| s.search_status());
        if let Some(Ok(status)) = status {
            self.find_status(pane, &status);
        }
    }

    /// Esc or the close button: end the search and give the terminal its focus back.
    pub fn close_find(&self) {
        let Some(pane) = self.find_pane.take() else {
            return;
        };
        {
            let mut ws = self.app.ws();
            let _ = ws.search_query(pane, &SearchQuery::default());
            if let Some(session) = ws.session(pane) {
                session.set_search_cover(None);
            }
        }
        if let Some(bar) = self.find.borrow().as_ref() {
            bar.hide();
            bar.set_see_through(false);
        }
        // SAFETY: timer and focus on our own window.
        unsafe {
            let _ = KillTimer(Some(self.hwnd()), TIMER_FIND_COUNT);
            let _ = SetForegroundWindow(self.hwnd());
            let _ = SetFocus(Some(self.hwnd()));
        }
        self.app.wake_renderer();
    }

    // ---- composer ----------------------------------------------------------------------------

    pub fn toggle_composer(self: &Rc<Self>, pane: PaneId) {
        let open = self.app.ws().composer_open(pane);
        let composer_focused = self.composer.borrow().as_ref().is_some_and(|bar| {
            // SAFETY: thread-local focus query.
            let focus = unsafe { GetFocus() };
            focus == bar.hwnd() || unsafe { IsChild(bar.hwnd(), focus) }.as_bool()
        });
        if !open {
            self.app.ws().set_composer_open(pane, true);
            self.sync_composer();
            if let Some(bar) = self.composer.borrow().as_ref() {
                bar.focus();
            }
        } else if !composer_focused && unsafe { GetFocus() } == self.hwnd() {
            self.sync_composer();
            if let Some(bar) = self.composer.borrow().as_ref() {
                bar.focus();
            }
        } else {
            self.close_composer();
        }
    }

    pub fn close_composer(self: &Rc<Self>) {
        if let Some(pane) = self.composer_pane.get().or_else(|| self.focused_pane()) {
            self.app.ws().set_composer_open(pane, false);
        }
        self.sync_composer();
        // SAFETY: returning focus to our own owner window.
        unsafe {
            let _ = SetForegroundWindow(self.hwnd());
            let _ = SetFocus(Some(self.hwnd()));
        }
    }

    pub fn send_composer(self: &Rc<Self>, submit: bool) {
        let Some(bar) = self.composer.borrow().clone() else {
            return;
        };
        let text = bar.text();
        if text.is_empty() {
            return;
        }
        let Some(pane) = self.composer_pane.get().or_else(|| self.focused_pane()) else {
            return;
        };
        if let Err(err) = self.app.ws().send_composer(pane, &text, submit) {
            log!("composer send failed: {err}");
        }
        self.sync_composer();
        // SAFETY: returning focus to our own owner window.
        unsafe {
            let _ = SetForegroundWindow(self.hwnd());
            let _ = SetFocus(Some(self.hwnd()));
        }
    }

    pub fn composer_changed(&self) {
        let (Some(pane), Some(bar)) = (self.composer_pane.get(), self.composer.borrow().clone())
        else {
            return;
        };
        self.app.ws().set_composer_draft(pane, bar.text());
    }

    pub fn composer_field_key(self: &Rc<Self>, key: &KeyEvent) -> bool {
        if self.app.ws().lookup_key(key) != Some(pytty_core::Action::ToggleComposer) {
            return false;
        }
        self.close_composer();
        true
    }

    pub fn sync_composer(self: &Rc<Self>) {
        let focused = self.focused_pane();
        let next = focused.filter(|pane| self.app.ws().composer_open(*pane));
        let prev_pane = self.composer_pane.get();
        let want_h = if let Some(pane) = next {
            if self.composer.borrow().is_none() {
                let (dark, dpi) = {
                    let st = self.state.borrow();
                    (st.theme.dark, st.dpi)
                };
                match ComposerBar::create(self.app.hinstance(), self, dark, dpi) {
                    Ok(bar) => *self.composer.borrow_mut() = Some(bar),
                    Err(err) => {
                        log!("composer bar failed: {err}");
                        return;
                    }
                }
            }
            let draft = self.app.ws().composer_draft(pane).to_owned();
            if let Some(bar) = self.composer.borrow().as_ref()
                && (prev_pane != Some(pane) || bar.text() != draft)
            {
                bar.set_text(&draft);
            }
            self.composer_pane.set(Some(pane));
            let st = self.state.borrow();
            st.scale().px(composer::DEFAULT_HEIGHT_DIP)
        } else {
            self.composer_pane.set(None);
            0.0
        };
        let changed = {
            let mut st = self.state.borrow_mut();
            let h_changed = (st.composer_height - want_h).abs() > 0.5;
            st.composer_height = want_h;
            h_changed || (want_h > 0.0 && st.composer_rect.is_none()) || prev_pane != next
        };
        if changed {
            self.sync_panes();
        } else {
            self.place_composer();
        }
    }

    fn place_composer(&self) {
        let Some(bar) = self.composer.borrow().clone() else {
            return;
        };
        let (shown, dark, dpi, area) = {
            let st = self.state.borrow();
            // SAFETY: plain visibility query.
            let visible = unsafe { IsWindowVisible(self.hwnd()) }.as_bool();
            let rect = st.composer_rect.unwrap_or_default();
            (
                visible && self.composer_pane.get().is_some() && rect.h > 0.0 && rect.w > 0.0,
                st.theme.dark,
                st.dpi,
                rect,
            )
        };
        if shown {
            bar.set_style(dark, dpi);
            bar.place(self.hwnd(), area);
        } else {
            bar.hide();
        }
    }

    /// Keep the bar at its pane's top right, no wider than the pane, and give the pane the
    /// area that it covers (ADR 0003); hide it while that pane is not visible. Every layout
    /// pass (split, resize, DPI change) ends here.
    fn place_find(&self) {
        let Some(bar) = self.find.borrow().clone() else {
            return;
        };
        let target = self.find_pane.get().and_then(|pane| {
            let st = self.state.borrow();
            let view = st.panes.get(&pane).filter(|v| v.attached)?;
            let top = st.chrome.height();
            // SAFETY: plain query.
            let shown = unsafe { IsWindowVisible(self.hwnd()) }.as_bool();
            shown.then(|| {
                let area = Rect::new(view.rect.x, top + view.rect.y, view.rect.w, view.rect.h);
                (pane, area)
            })
        });
        match target {
            Some((pane, area)) => {
                let (dark, dpi) = {
                    let st = self.state.borrow();
                    (st.theme.dark, st.dpi)
                };
                bar.set_style(dark, dpi);
                let (left, bottom) = bar.place(self.hwnd(), area);
                if let Some(session) = self.app.ws().session(pane) {
                    session.set_search_cover(Some(SearchCover { left, bottom }));
                }
                self.refresh_find_see_through();
            }
            None => bar.hide(),
        }
    }

    /// Tell the core whether this window has the keyboard focus, once per change: a second
    /// report would send a second focus event to the program in the pane.
    fn report_focus(&self, focused: bool) {
        if std::mem::replace(&mut self.state.borrow_mut().core_focused, focused) != focused {
            self.app.ws().set_window_focused(self.core, focused);
        }
    }

    /// The window keeps its active look while its own find bar has the focus. `popup_lost`:
    /// its find bar or palette lost the activation, after which the hotkey window can hide.
    pub fn refresh_active(&self, popup_lost: bool) {
        let wp = WPARAM(usize::from(popup_lost));
        // SAFETY: posting to our own window; evaluated once activation has settled.
        let _ = unsafe { PostMessageW(Some(self.hwnd()), WM_APP_ACTIVE, wp, LPARAM(0)) };
    }

    fn is_own_popup(&self, hwnd: HWND) -> bool {
        self.find
            .borrow()
            .as_ref()
            .is_some_and(|bar| bar.hwnd() == hwnd)
            || self
                .composer
                .borrow()
                .as_ref()
                .is_some_and(|bar| bar.hwnd() == hwnd)
            || self
                .palette
                .borrow()
                .as_ref()
                .is_some_and(|p| p.hwnd() == hwnd)
            || self
                .shortcuts_overlay
                .borrow()
                .as_ref()
                .is_some_and(|o| o.hwnd() == hwnd)
    }

    // ---- broadcast chooser -------------------------------------------------------------------

    /// `AppUi::BroadcastChooser` (the broadcast shortcut is held down): the core's choices
    /// as a popup menu under the text cursor. Rows, titles, check marks and grayed state
    /// are the core's; the pick is performed on `pane`.
    pub fn show_broadcast_chooser(self: &Rc<Self>, pane: PaneId) {
        let choices = self.app.ws().broadcast_choices(pane);
        let mut at = match self.state.borrow().cursor_rect() {
            Some(cursor) => POINT {
                x: cursor.left,
                y: cursor.bottom,
            },
            None => POINT::default(),
        };
        // SAFETY: menu calls on a menu of our own, for our own window, on the UI thread.
        let picked = unsafe {
            let _ = ClientToScreen(self.hwnd(), &mut at);
            let Ok(menu) = CreatePopupMenu() else {
                return;
            };
            for (row, choice) in choices.iter().enumerate() {
                let _ = match choice {
                    Some(info) => {
                        let mut flags = MF_STRING;
                        if info.checked {
                            flags |= MF_CHECKED;
                        }
                        if !info.enabled {
                            flags |= MF_GRAYED;
                        }
                        AppendMenuW(menu, flags, row + 1, pcwstr(&wide(&info.title)))
                    }
                    None => AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()),
                };
            }
            // The menu runs its own message loop until a row is picked or it is dismissed.
            let picked = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN,
                at.x,
                at.y,
                None,
                self.hwnd(),
                None,
            );
            let _ = DestroyMenu(menu);
            picked.0 as usize
        };
        let choice = picked.checked_sub(1).and_then(|row| choices.get(row));
        if let Some(Some(info)) = choice {
            self.perform(&info.id, Some(pane));
        }
    }

    // ---- command palette, shortcuts, Find in All Panes ---------------------------------------

    pub fn show_palette(self: &Rc<Self>, mode: PaletteMode) {
        self.end_insert_path();
        let Some(palette) = self.palette_popup() else {
            return;
        };
        let entries = match mode {
            PaletteMode::FindGlobally => Vec::new(),
            PaletteMode::Commands => self.palette_entries(""),
            PaletteMode::Activity => self.activity_entries(""),
            PaletteMode::Servers => self.server_entries(""),
            PaletteMode::Shortcuts => self.action_entries(true),
            PaletteMode::InsertPath => return,
        };
        let (top, dark, dpi) = {
            let st = self.state.borrow();
            (st.chrome.height() as i32, st.theme.dark, st.dpi)
        };
        palette.open(mode, entries, self.hwnd(), Anchor::Top(top), dark, dpi);
    }

    pub fn show_shortcuts_overlay(self: &Rc<Self>) {
        self.end_insert_path();
        if self.shortcuts_overlay.borrow().is_none() {
            match ShortcutsOverlay::create(self.app.hinstance(), self) {
                Ok(overlay) => *self.shortcuts_overlay.borrow_mut() = Some(overlay),
                Err(err) => {
                    log!("shortcuts overlay failed: {err}");
                    return;
                }
            }
        }
        let Some(overlay) = self.shortcuts_overlay.borrow().clone() else {
            return;
        };
        let (groups, prefix) = {
            let ws = self.app.ws();
            (ws.shortcuts_overlay(), ws.prefix_label())
        };
        let (dark, dpi) = {
            let st = self.state.borrow();
            (st.theme.dark, st.dpi)
        };
        overlay.open(groups, prefix, self.hwnd(), dark, dpi);
    }

    /// The palette popup, created on first use.
    fn palette_popup(self: &Rc<Self>) -> Option<Rc<Palette>> {
        if self.palette.borrow().is_none() {
            match Palette::create(self.app.hinstance(), self) {
                Ok(palette) => *self.palette.borrow_mut() = Some(palette),
                Err(err) => log!("palette failed: {err}"),
            }
        }
        self.palette.borrow().clone()
    }

    /// The core's actions for the focused pane: every enabled one with its shortcut, or
    /// (`shortcuts_only`) every bound one with all its shortcuts.
    fn action_entries(&self, shortcuts_only: bool) -> Vec<PaletteEntry> {
        let Some(pane) = self.focused_pane() else {
            return Vec::new();
        };
        let ws = self.app.ws();
        let platform = ws.platform();
        let mut entries: Vec<PaletteEntry> = ws
            .actions(pane)
            .into_iter()
            .filter(|a| {
                if shortcuts_only {
                    !a.shortcuts.is_empty()
                } else {
                    a.enabled
                }
            })
            .map(|a| {
                let labels: Vec<String> = a.shortcuts.iter().map(|c| c.label(platform)).collect();
                let detail = if shortcuts_only {
                    labels.join(", ")
                } else {
                    labels.first().cloned().unwrap_or_default()
                };
                PaletteEntry {
                    title: a.title,
                    matched: Vec::new(),
                    detail,
                    action: EntryAction::Perform(a.id),
                    enabled: true,
                }
            })
            .collect();
        if shortcuts_only {
            entries.sort_by(|a, b| a.title.cmp(&b.title));
        }
        entries
    }

    /// The core's command palette: actions, open tabs, profiles and colour schemes, ranked
    /// by its fuzzy matcher, with the matched characters to embolden. Disabled actions come
    /// last; their detail tells why (the subtitle) before the shortcut.
    fn palette_entries(&self, query: &str) -> Vec<PaletteEntry> {
        self.app
            .ws()
            .palette_items(query)
            .into_iter()
            .map(|item| PaletteEntry {
                detail: match item.shortcut_label {
                    Some(shortcut) if item.enabled => shortcut,
                    Some(shortcut) => format!("{} \u{b7} {shortcut}", item.subtitle),
                    None => item.subtitle,
                },
                title: item.title,
                matched: item.matched,
                action: EntryAction::PaletteItem(item.id),
                enabled: item.enabled,
            })
            .collect()
    }

    /// The core's activity list: the panes that need the user, with the group, the place
    /// and the directory under the title. An empty list is one disabled row.
    fn activity_entries(&self, query: &str) -> Vec<PaletteEntry> {
        self.app
            .ws()
            .activity_items(query)
            .into_iter()
            .map(|item| PaletteEntry {
                title: item.title,
                matched: item.matched,
                detail: item.subtitle,
                action: EntryAction::PaletteItem(item.id),
                enabled: item.enabled,
            })
            .collect()
    }

    /// The activity list can have changed: read the rows of an open list again, and keep
    /// the selected pane selected.
    pub fn activity_changed(&self) {
        let palette = self.palette.borrow().clone();
        if let Some(palette) = palette.filter(|p| p.is_open() && p.mode() == PaletteMode::Activity)
        {
            palette.reload(self.activity_entries(&palette.query()));
        }
    }

    /// "Servers…": the servers with `tyttyy` and their sessions, in the palette popup.
    pub fn show_servers(self: &Rc<Self>) {
        self.app.ws().servers_start();
        self.show_palette(PaletteMode::Servers);
    }

    fn server_entries(&self, query: &str) -> Vec<PaletteEntry> {
        self.app
            .ws()
            .server_rows(query)
            .into_iter()
            .map(|row| PaletteEntry {
                title: row.title,
                matched: row.matched,
                detail: row.subtitle,
                enabled: row.pick != ServerPick::Nothing,
                action: EntryAction::Server(row.pick),
            })
            .collect()
    }

    /// A server answered or failed: read the rows of an open list again.
    pub fn servers_changed(&self) {
        let palette = self.palette.borrow().clone();
        if let Some(palette) = palette.filter(|p| p.is_open() && p.mode() == PaletteMode::Servers) {
            palette.reload(self.server_entries(&palette.query()));
        }
    }

    fn server_chosen(&self, pick: &ServerPick) {
        let Some(pane) = self.focused_pane() else {
            return;
        };
        let result = self.app.ws().pick_server_row(pick, pane);
        self.app.wake_renderer();
        self.app.pump();
        if let Err(err) = result {
            log!("server list: {err}");
            super::dialogs::notice(
                self.hwnd(),
                "The terminal on the server could not be opened",
                &err.to_string(),
                true,
            );
        }
    }

    /// The palette's field changed: re-rank the command palette, or search all panes.
    pub fn palette_query(&self, mode: PaletteMode, text: &str) {
        match mode {
            PaletteMode::Commands => {
                let entries = self.palette_entries(text);
                if let Some(palette) = self.palette.borrow().clone() {
                    palette.set_entries(entries);
                }
            }
            PaletteMode::Activity => {
                let entries = self.activity_entries(text);
                if let Some(palette) = self.palette.borrow().clone() {
                    palette.set_entries(entries);
                }
            }
            PaletteMode::Servers => {
                let entries = self.server_entries(text);
                if let Some(palette) = self.palette.borrow().clone() {
                    palette.set_entries(entries);
                }
            }
            PaletteMode::FindGlobally => self.palette_search(text),
            PaletteMode::InsertPath => {
                let entries = self.insert_path_entries(text);
                if let Some(palette) = self.palette.borrow().clone() {
                    palette.set_entries(entries);
                }
            }
            PaletteMode::Shortcuts => {}
        }
    }

    /// Find in All Panes: the field changed.
    fn palette_search(&self, text: &str) {
        let result = self.app.ws().search_all(&SearchQuery::literal(text));
        if let Err(err) = result {
            log!("find in all panes: {err}");
        }
        self.app.wake_renderer();
        self.palette_results_changed();
    }

    /// Re-read the global search results into an open Find in All Panes palette.
    pub fn palette_results_changed(&self) {
        let palette = self.palette.borrow().clone();
        let Some(palette) =
            palette.filter(|p| p.is_open() && p.mode() == PaletteMode::FindGlobally)
        else {
            return;
        };
        let entries: Vec<PaletteEntry> = {
            let ws = self.app.ws();
            ws.search_results()
                .into_iter()
                .filter(|m| m.match_count > 0)
                .map(|m| {
                    let more = if m.complete { "" } else { "+" };
                    let plural = if m.match_count == 1 {
                        "match"
                    } else {
                        "matches"
                    };
                    PaletteEntry {
                        title: format!(
                            "{} ({}{more} {plural})",
                            ws.pane_title(m.pane),
                            m.match_count
                        ),
                        matched: Vec::new(),
                        detail: m.first_match_preview.map(|p| p.text).unwrap_or_default(),
                        action: EntryAction::Reveal(m.pane),
                        enabled: true,
                    }
                })
                .collect()
        };
        palette.set_entries(entries);
    }

    pub fn palette_chose(&self, _mode: PaletteMode, action: EntryAction) {
        match action {
            EntryAction::Perform(id) => self.perform(&id, None),
            EntryAction::PaletteItem(id) => {
                let result = self.app.ws().run_palette_item(&id);
                if let Err(err) = result {
                    log!("palette item {id}: {err}");
                }
                self.app.wake_renderer();
                self.app.pump();
            }
            EntryAction::Reveal(pane) => {
                let result = self.app.ws().reveal_match(pane, 0);
                if let Err(err) = result {
                    log!("reveal match: {err}");
                }
                self.app.wake_renderer();
                self.app.pump();
            }
            EntryAction::Server(pick) => self.server_chosen(&pick),
            EntryAction::Path(item) => self.insert_path_commit(&item.name),
            EntryAction::Nothing => {}
        }
    }

    /// Esc (`focus_back`) or focus elsewhere: a global find ends every pane's search (and its
    /// highlights), the Insert Path list forgets its folder. Only Esc takes the focus back:
    /// after a click on another window (of pytty too) that would undo the click.
    pub fn palette_dismissed(&self, mode: PaletteMode, focus_back: bool) {
        match mode {
            PaletteMode::FindGlobally => {
                let _ = self.app.ws().search_all(&SearchQuery::default());
                self.app.wake_renderer();
            }
            PaletteMode::InsertPath => self.end_insert_path(),
            _ => {}
        }
        if focus_back {
            self.take_focus();
        }
    }

    /// Focus back to this window, and so to its focused pane.
    fn take_focus(&self) {
        // SAFETY: focus back to our own window.
        unsafe {
            let _ = SetForegroundWindow(self.hwnd());
            let _ = SetFocus(Some(self.hwnd()));
        }
    }

    // ---- Insert Path ---------------------------------------------------------------------------

    /// `AppUi::InsertPath`: the files and folders of the folder of `pane` in the palette popup
    /// at its text cursor, or why there is no list.
    pub fn show_insert_path(self: &Rc<Self>, pane: PaneId) {
        self.end_insert_path();
        let start = self.app.ws().insert_path_start(pane);
        let (cursor, dark, dpi) = {
            let st = self.state.borrow();
            (st.pane_anchor(pane), st.theme.dark, st.dpi)
        };
        let directory = match start {
            Ok(start) => start.directory,
            Err(why) => return self.show_cursor_note(cursor, &why.to_string()),
        };
        let Some(palette) = self.palette_popup() else {
            return;
        };
        *self.insert_path.borrow_mut() = Some((pane, directory.clone()));
        let entries = self.insert_path_entries("");
        palette.open(
            PaletteMode::InsertPath,
            entries,
            self.hwnd(),
            Anchor::Cursor(cursor),
            dark,
            dpi,
        );
        palette.set_folder(&directory);
    }

    /// Why Insert Path has no list, at the text cursor: a popup menu of one grayed row, which
    /// Esc or a click closes. Only logged while the window is in the background (a script
    /// asked): a menu there would stay open after a click elsewhere.
    fn show_cursor_note(&self, cursor: RECT, text: &str) {
        // SAFETY: plain query.
        if unsafe { GetForegroundWindow() } != self.hwnd() {
            log!("insert path: {text}");
            return;
        }
        let mut at = POINT {
            x: cursor.left,
            y: cursor.bottom,
        };
        // SAFETY: a menu of our own, for our own window, on the UI thread.
        unsafe {
            let _ = ClientToScreen(self.hwnd(), &mut at);
            let Ok(menu) = CreatePopupMenu() else {
                return;
            };
            let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 1, pcwstr(&wide(text)));
            let _ = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN,
                at.x,
                at.y,
                None,
                self.hwnd(),
                None,
            );
            let _ = DestroyMenu(menu);
        }
    }

    /// The rows of the Insert Path list for `query`.
    fn insert_path_entries(&self, query: &str) -> Vec<PaletteEntry> {
        let Some((pane, directory)) = self.insert_path.borrow().clone() else {
            return Vec::new();
        };
        let list = self.app.ws().insert_path_items(pane, &directory, query);
        insert_path_model::rows(list, query)
            .into_iter()
            .map(|row| match row {
                Row::Item(item) => PaletteEntry {
                    title: item.name.clone(),
                    matched: item.matched.clone(),
                    detail: match item.kind {
                        PathItemKind::Folder => "Folder".into(),
                        PathItemKind::File => String::new(),
                    },
                    action: EntryAction::Path(item),
                    enabled: true,
                },
                Row::Text(text) => PaletteEntry {
                    title: text,
                    matched: Vec::new(),
                    detail: String::new(),
                    action: EntryAction::Nothing,
                    enabled: false,
                },
            })
            .collect()
    }

    /// Tab, Right or Left in the Insert Path list: completes a file name into the filter
    /// (keeping the list open) or opens another folder with an empty query.
    pub fn insert_path_nav(&self, nav: Nav, selected: usize) {
        let Some(palette) = self.palette.borrow().clone() else {
            return;
        };
        let query = palette.query();
        let outcome = {
            let mut list = self.insert_path.borrow_mut();
            let Some((_, directory)) = list.as_mut() else {
                return;
            };
            let outcome = insert_path_model::apply(directory, nav, || {
                self.app
                    .ws()
                    .insert_path_complete(directory, &query, selected)
            });
            if let PathCompletion::Folder(target) = &outcome {
                *directory = target.clone();
            }
            outcome
        };
        match outcome {
            PathCompletion::None => {}
            PathCompletion::Query(text) => {
                // `EN_CHANGE` reads the filtered rows; caret stays at the end.
                palette.set_query(&text);
            }
            PathCompletion::Folder(target) => {
                palette.set_folder(&target);
                // Its EN_CHANGE (also for a field that was empty) reads the rows of the new folder.
                palette.clear_query();
            }
        }
    }

    /// `PrefixPending`: the selected tab shows the first key of the key sequence that waits
    /// for its second key, or (`None`) its title again.
    pub fn show_key_sequence(&self, first: Option<String>) {
        self.state.borrow_mut().key_sequence = first;
        self.render_chrome();
    }

    /// `InsertPathReady`: the folder of the list of `pane` is read. Ignored when the list is
    /// closed or shows another pane.
    pub fn insert_path_ready(&self, pane: PaneId) {
        let shows = self
            .insert_path
            .borrow()
            .as_ref()
            .is_some_and(|(list_pane, _)| *list_pane == pane);
        let palette = self.palette.borrow().clone();
        if let Some(palette) = palette.filter(|p| shows && p.is_open()) {
            palette.set_entries(self.insert_path_entries(&palette.query()));
        }
    }

    /// Enter on an item of the Insert Path list (the popup is closed): type its path at the
    /// cursor of the pane, after a confirmation when the core asks for one.
    fn insert_path_commit(&self, name: &str) {
        let Some((pane, directory)) = self.insert_path.borrow().clone() else {
            return;
        };
        let outcome = self
            .app
            .ws()
            .insert_path_commit(pane, &directory.join(name));
        self.end_insert_path();
        self.take_focus();
        self.app.paste_quoted(pane, outcome);
    }

    /// The Insert Path list closed: the core forgets its folder.
    fn end_insert_path(&self) {
        let ended = self.insert_path.borrow_mut().take();
        if let Some((pane, _)) = ended {
            self.app.ws().insert_path_end(pane);
        }
    }

    /// Close the Insert Path list when its pane is gone or in another window. Hiding the
    /// popup gives the activation back to this window when the popup had it.
    fn close_insert_path_without_pane(&self) {
        let away = self
            .insert_path
            .borrow()
            .as_ref()
            .is_some_and(|(pane, _)| self.app.ws().window_of(*pane) != Some(self.core));
        if !away {
            return;
        }
        if let Some(palette) = self.palette.borrow().clone() {
            palette.close();
        }
        self.end_insert_path();
    }

    /// A toast was clicked: bring its pane forward (`ActivateWindow` raises the window).
    fn toast_clicked(&self, pane: PaneId) {
        self.app.ws().activate_pane(pane);
        self.app.pump();
    }

    /// Bring this window to the front with keyboard focus (core `ActivateWindow`).
    pub fn activate(&self) {
        let hwnd = self.hwnd();
        if self.kind == WindowKind::Quake {
            // SAFETY: plain query.
            if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
                self.toggle_dropdown();
            }
            return;
        }
        // SAFETY: activating our own window (allowed after user input such as a toast click).
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            if !no_activate() {
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }

    /// Terminal bell, as `[notifications] bell` and `bell_attention` say. The visual bell is
    /// the core's (`Frame::flash`, drawn by the renderer).
    pub fn bell(&self, style: pytty_core::config::BellStyle, attention: bool) {
        use pytty_core::config::BellStyle;
        if matches!(style, BellStyle::Sound | BellStyle::Both) {
            // The user's "Default Beep" system sound.
            // SAFETY: plain call.
            let _ = unsafe { MessageBeep(MB_OK) };
        }
        // SAFETY: plain query.
        if attention && unsafe { GetForegroundWindow() } != self.hwnd() {
            self.request_attention();
        }
    }

    /// Flash the taskbar button until the window is activated (bell in the background, or a
    /// notification that could not be shown as a toast).
    pub fn request_attention(&self) {
        let info = FLASHWINFO {
            cbSize: size_of::<FLASHWINFO>() as u32,
            hwnd: self.hwnd(),
            dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
            uCount: 3,
            dwTimeout: 0,
        };
        // SAFETY: valid struct for our own window.
        let _ = unsafe { FlashWindowEx(&info) };
    }

    fn perform(&self, id: &str, pane: Option<PaneId>) {
        let Some(pane) = pane.or_else(|| self.focused_pane()) else {
            return;
        };
        let result = self.app.ws().perform_id(id, pane);
        if let Err(err) = result {
            log!("action {id} failed: {err}");
        }
        self.app.pump();
    }

    // ---- input -----------------------------------------------------------------------------

    fn send_key(&self, ev: &KeyEvent) {
        let Some(pane) = self.focused_pane() else {
            return;
        };
        let result = self.app.ws().key(pane, ev);
        if let Err(err) = result {
            log!("key failed: {err}");
        }
        self.update_blink_timer();
        self.app.wake_renderer();
        self.app.pump();
    }

    /// Text without a key (IME commit, emoji panel, injected unicode).
    fn send_text(&self, text: &str) {
        self.send_key(&KeyEvent::text(KeyCode::Unidentified, Mods::empty(), text));
    }

    fn on_drop(&self, dropped: Dropped) {
        let Some(pane) = self.focused_pane() else {
            return;
        };
        match dropped {
            Dropped::Paths(paths) => self.app.paste_files(pane, paths),
            Dropped::Text(text) => self.app.paste(pane, &text),
        }
        self.app.wake_renderer();
    }

    fn set_hover(&self, hover: ChromeHit) {
        let mut st = self.state.borrow_mut();
        if st.hover != hover {
            st.hover = hover;
            drop(st);
            self.invalidate();
        }
    }

    fn track_mouse(&self, nonclient: bool) {
        let mut st = self.state.borrow_mut();
        let flag = if nonclient {
            &mut st.tracking_nc
        } else {
            &mut st.tracking_client
        };
        if *flag {
            return;
        }
        *flag = true;
        drop(st);
        let mut tme = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: if nonclient {
                TME_LEAVE | TME_NONCLIENT
            } else {
                TME_LEAVE
            },
            hwndTrack: self.hwnd(),
            dwHoverTime: 0,
        };
        // SAFETY: valid struct for our own window.
        let _ = unsafe { TrackMouseEvent(&mut tme) };
    }

    fn client_point(lp: LPARAM) -> (f32, f32) {
        let (x, y) = lparam_point(lp);
        (x as f32, y as f32)
    }

    fn mouse_to_pane(
        &self,
        pane: PaneId,
        action: MouseAction,
        button: Option<MouseButton>,
        x: f32,
        y: f32,
    ) -> MouseOutcome {
        let ev = MouseEvent {
            action,
            button,
            mods: input::mouse_mods(),
            x,
            y,
        };
        let outcome = self.app.ws().mouse(pane, &ev);
        match outcome {
            Ok(outcome) => {
                if outcome != MouseOutcome::Ignored {
                    self.app.wake_renderer();
                }
                if outcome == MouseOutcome::Selection {
                    self.start_selection_autoscroll(pane);
                }
                outcome
            }
            Err(err) => {
                log!("mouse failed: {err}");
                MouseOutcome::Ignored
            }
        }
    }

    /// A selection drag left the pointer above or below the pane: the core scrolls on a
    /// timer, as the pointer standing still there sends no events. It stops when a tick says
    /// so (button up, pointer back inside, pane gone), at the release and when capture goes.
    fn start_selection_autoscroll(&self, pane: PaneId) {
        if self.state.borrow().autoscroll_pane.is_some()
            || !self.app.ws().selection_autoscrolling(pane)
        {
            return;
        }
        self.state.borrow_mut().autoscroll_pane = Some(pane);
        let ms = u32::try_from(pytty_core::SELECTION_AUTOSCROLL_INTERVAL.as_millis()).unwrap_or(20);
        // SAFETY: a timer on our own window.
        unsafe { SetTimer(Some(self.hwnd()), TIMER_SELECTION_AUTOSCROLL, ms, None) };
    }

    fn selection_autoscroll_tick(&self) {
        let pane = self.state.borrow().autoscroll_pane;
        let keep = pane.is_some_and(|pane| {
            self.app
                .ws()
                .selection_autoscroll_tick(pane)
                .inspect_err(|err| log!("selection autoscroll failed: {err}"))
                .unwrap_or(false)
        });
        if keep {
            self.app.wake_renderer();
        } else {
            self.stop_selection_autoscroll();
        }
    }

    fn stop_selection_autoscroll(&self) {
        if self.state.borrow_mut().autoscroll_pane.take().is_some() {
            // SAFETY: our own window's timer.
            let _ = unsafe { KillTimer(Some(self.hwnd()), TIMER_SELECTION_AUTOSCROLL) };
        }
    }

    fn on_button_down(&self, button: MouseButton, lp: LPARAM) {
        let (x, y) = Self::client_point(lp);
        let hit = self.state.borrow().chrome.hit(x, y);
        if button == MouseButton::Left {
            match hit {
                ChromeHit::Tab(i) => {
                    let tab = self
                        .state
                        .borrow()
                        .snapshot
                        .as_ref()
                        .and_then(|s| s.tabs.get(i).map(|t| t.id));
                    self.state.borrow_mut().pressed = hit;
                    if let Some(tab) = tab {
                        self.state.borrow_mut().tab_drag = Some(TabDrag {
                            tab,
                            start: (x, y),
                            dragging: false,
                        });
                        self.app.ws().set_tab_dragging(self.core, true);
                        // SAFETY: capture for our own window so a drag-out reports its release.
                        unsafe { SetCapture(self.hwnd()) };
                        // WinUI selects on press, not release.
                        self.app.ws().select_tab(self.core, tab);
                        self.app.pump();
                    }
                    return;
                }
                ChromeHit::TabClose(_)
                | ChromeHit::NewTab
                | ChromeHit::Settings
                | ChromeHit::BannerFix
                | ChromeHit::BannerButton
                | ChromeHit::NoticeDecline
                | ChromeHit::NoticeDismiss
                | ChromeHit::NoticeRelaunch => {
                    self.state.borrow_mut().pressed = hit;
                    self.invalidate();
                    return;
                }
                _ => {}
            }
        }
        if hit != ChromeHit::None {
            return;
        }
        if self.sidebar_press(button, x, y) {
            return;
        }
        if button == MouseButton::Left
            && let Some(divider) = self.state.borrow().divider_at(x, y)
        {
            self.state.borrow_mut().divider_drag = Some(divider);
            // SAFETY: capture for our own window.
            unsafe { SetCapture(self.hwnd()) };
            return;
        }
        if self.bar_press(button, x, y) {
            return;
        }
        let Some((pane, px, py)) = self.state.borrow().pane_at(x, y) else {
            return;
        };
        // Ctrl-click opens the link there instead of selecting (OpenUrl / OpenFile follow).
        let modifier = self.app.ws().link_modifier();
        if button == MouseButton::Left
            && !modifier.is_empty()
            && input::mouse_mods().contains(modifier)
        {
            let cell = self.app.ws().session(pane).map(|s| s.cell_at(px, py));
            let opened = cell.is_some_and(|cell| self.app.ws().open_link(pane, Some(cell)));
            if opened {
                self.app.pump();
                return;
            }
        }
        self.state.borrow_mut().mouse_pane = Some(pane);
        // SAFETY: capture for our own window so drags keep reporting outside it.
        unsafe { SetCapture(self.hwnd()) };
        let outcome = self.mouse_to_pane(pane, MouseAction::Press, Some(button), px, py);
        self.app.pump();
        if outcome == MouseOutcome::Ignored {
            match button {
                // Windows console convention: right-click copies a selection, else pastes.
                MouseButton::Right => {
                    let selection = self
                        .app
                        .ws()
                        .session(pane)
                        .and_then(|s| s.selected_text())
                        .filter(|t| !t.is_empty());
                    match selection {
                        Some(text) => {
                            if let Err(err) = clipboard::set_text(self.hwnd(), &text) {
                                log!("copy failed: {err}");
                            }
                            if let Some(session) = self.app.ws().session(pane) {
                                let _ = session.clear_selection();
                            }
                            self.app.wake_renderer();
                        }
                        None => self.perform("paste", Some(pane)),
                    }
                }
                MouseButton::Middle => self.perform("paste", Some(pane)),
                _ => {}
            }
        }
    }

    // ---- pane title bars (crate::pane_bar) -----------------------------------------------------

    /// A button went down at client point (x, y): on a title bar the left button presses
    /// the pin, double-clicks to toggle zoom, focuses/expands the pane or arms a drag.
    /// Returns whether the bar took the press.
    fn bar_press(&self, button: MouseButton, x: f32, y: f32) -> bool {
        let (hit, collapsed, cy) = {
            let st = self.state.borrow();
            let cy = y - st.chrome.height();
            let hit = st.bars.hit(x, cy);
            let collapsed = hit
                .pane()
                .and_then(|p| st.bars.get(p))
                .is_some_and(|b| b.collapsed);
            (hit, collapsed, cy)
        };
        let Some(pane) = hit.pane() else {
            return false;
        };
        if button != MouseButton::Left {
            // The bar is chrome: nothing there for the terminal.
            return true;
        }
        match hit {
            BarHit::Pin(_) => {
                let mut st = self.state.borrow_mut();
                st.bar_clicks.reset();
                st.bar_pressed = hit;
            }
            _ => {
                let now = Instant::now();
                let interval = Duration::from_millis(u64::from(
                    self.app.ws().config().terminal.double_click_ms,
                ));
                // SAFETY: plain metric queries.
                let slop = unsafe {
                    (
                        GetSystemMetrics(SM_CXDOUBLECLK) as f32 / 2.0,
                        GetSystemMetrics(SM_CYDOUBLECLK) as f32 / 2.0,
                    )
                };
                let outcome = self.state.borrow_mut().bar_clicks.on_press(
                    pane,
                    collapsed,
                    (x, cy),
                    now,
                    interval,
                    slop,
                );
                match outcome {
                    BarPress::ToggleZoom => {
                        self.perform("toggle_zoom", Some(pane));
                        self.invalidate();
                        return true;
                    }
                    BarPress::Focus => {
                        self.app.ws().focus_pane(pane);
                        self.app.pump();
                        self.state.borrow_mut().pane_drag = Some(PaneDrag::new(pane, x, cy, false));
                    }
                    BarPress::ArmCollapsed => {
                        // Wait for release so a drag from a collapsed bar still works.
                        self.state.borrow_mut().pane_drag = Some(PaneDrag::new(pane, x, cy, true));
                    }
                }
            }
        }
        // SAFETY: capture for our own window so the drag keeps reporting outside it.
        unsafe { SetCapture(self.hwnd()) };
        self.invalidate();
        true
    }

    /// The pointer moved to client point (x, y): a pane drag follows it (the drop target is
    /// highlighted), otherwise the pin under it lights up. Returns whether a press on a
    /// title bar owns the pointer.
    fn bar_move(&self, x: f32, y: f32) -> bool {
        // SAFETY: plain metric queries.
        let slop = unsafe { (GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG)) };
        let (owned, changed) = {
            let mut guard = self.state.borrow_mut();
            let st = &mut *guard;
            let cy = y - st.chrome.height();
            let pinned = st
                .snapshot
                .as_ref()
                .map(|s| s.pinned.as_slice())
                .unwrap_or_default();
            let hover = st.bars.hit(x, cy);
            let mut changed = std::mem::replace(&mut st.bar_hover, hover) != hover;
            if let Some(drag) = st.pane_drag.as_mut() {
                let slop = (slop.0 as f32, slop.1 as f32);
                changed |= drag.move_to(x, cy, slop, &st.pane_rects, pinned);
            }
            (
                st.pane_drag.is_some() || st.bar_pressed != BarHit::None,
                changed,
            )
        };
        if changed {
            self.invalidate();
        }
        if owned {
            self.update_cursor();
        }
        owned
    }

    /// A button came up at client point (x, y): drop the dragged pane on its target
    /// (`Workspace::move_pane`), or click the pin. Returns whether a title bar had the press.
    fn bar_release(&self, x: f32, y: f32) -> bool {
        let (drag, pressed, hit) = {
            let mut st = self.state.borrow_mut();
            let hit = st.bars.hit(x, y - st.chrome.height());
            (
                st.pane_drag.take(),
                std::mem::take(&mut st.bar_pressed),
                hit,
            )
        };
        if let Some((pane, target, side)) = drag.and_then(PaneDrag::finish) {
            self.state.borrow_mut().bar_clicks.reset();
            let moved = self.app.ws().move_pane(pane, target, side);
            log!(
                "pane drop {}: pane {} {} of pane {}",
                if moved { "moved" } else { "refused" },
                pane.get(),
                side.name(),
                target.get()
            );
            self.app.pump();
        } else if let Some(d) = drag
            && d.was_collapsed
            && !d.is_dragging()
            && hit == BarHit::Bar(d.pane)
        {
            self.state
                .borrow_mut()
                .bar_clicks
                .record_expanded(d.pane, Instant::now());
            self.app.ws().focus_pane(d.pane);
            self.app.pump();
        } else if let BarHit::Pin(pane) = pressed
            && hit == pressed
        {
            self.perform("pin_pane", Some(pane));
        }
        let had = drag.is_some() || pressed != BarHit::None;
        if had {
            self.invalidate();
            self.update_cursor();
        }
        had
    }

    /// Escape, or the window lost the keyboard: a pane drag in progress ends without moving
    /// anything. Returns whether there was one.
    fn cancel_pane_drag(&self) -> bool {
        let cancelled = {
            let mut st = self.state.borrow_mut();
            st.bar_pressed = BarHit::None;
            st.bar_clicks.reset();
            st.pane_drag.take().is_some()
        };
        if cancelled {
            // SAFETY: releasing our own capture.
            let _ = unsafe { ReleaseCapture() };
            self.invalidate();
            self.update_cursor();
        }
        cancelled
    }

    fn on_button_up(self: &Rc<Self>, button: MouseButton, lp: LPARAM) {
        if button == MouseButton::Left {
            self.stop_selection_autoscroll();
        }
        if button != MouseButton::Left && self.state.borrow().tab_drag.is_some() {
            return;
        }
        // ReleaseCapture sends WM_CAPTURECHANGED synchronously. Keep the drop target
        // in the displayed order until finish_tab_drag has reported it.
        let tab_drag = self.state.borrow_mut().tab_drag.take();
        if button != MouseButton::Left && self.state.borrow().sidebar.pressed() {
            return;
        }
        let sidebar_press = self.take_sidebar_press();
        // SAFETY: releasing our own capture.
        let _ = unsafe { ReleaseCapture() };
        if let Some(drag) = tab_drag {
            self.state.borrow_mut().pressed = ChromeHit::None;
            if drag.dragging && button == MouseButton::Left {
                self.finish_tab_drag(drag.tab, lp);
            }
            self.set_tab_drop(None);
            self.app.ws().set_tab_dragging(self.core, false);
            self.invalidate();
            return;
        }
        let (x, y) = Self::client_point(lp);
        if let Some(press) = sidebar_press {
            return self.sidebar_release(press, x, y);
        }
        if self.state.borrow_mut().divider_drag.take().is_some() {
            return;
        }
        if self.bar_release(x, y) {
            return;
        }
        if button == MouseButton::Right && self.state.borrow().chrome.hit(x, y) == ChromeHit::NewTab
        {
            return self.show_tab_profile_menu(x, y);
        }
        // A press that a pane got also ends there.
        if button == MouseButton::Right
            && self.state.borrow().mouse_pane.is_none()
            && self.sidebar_menu(x, y)
        {
            return;
        }
        if button == MouseButton::Left {
            let (pressed, hit) = {
                let mut st = self.state.borrow_mut();
                (std::mem::take(&mut st.pressed), st.chrome.hit(x, y))
            };
            match (pressed, hit) {
                (ChromeHit::TabClose(a), ChromeHit::TabClose(b)) if a == b => {
                    return self.close_tab(a);
                }
                (ChromeHit::NewTab, ChromeHit::NewTab) => return self.perform("new_tab", None),
                (ChromeHit::Settings, ChromeHit::Settings) => {
                    self.invalidate();
                    return self.app.open_settings();
                }
                (ChromeHit::BannerFix, ChromeHit::BannerFix) => {
                    self.invalidate();
                    let fix = self
                        .state
                        .borrow()
                        .banner
                        .as_ref()
                        .and_then(|b| b.fix.clone());
                    if let Some(fix) = fix
                        && let Err(err) = self.app.fix_config_problem(self.hwnd(), &fix)
                    {
                        dialogs::notice(
                            self.hwnd(),
                            "The configuration file did not change",
                            &err.to_string(),
                            true,
                        );
                    }
                    return;
                }
                (ChromeHit::BannerButton, ChromeHit::BannerButton) => {
                    self.invalidate();
                    let more = self.state.borrow().banner.as_ref().map(|b| b.more);
                    return match more {
                        Some(BannerMore::ShowProblems) => self.app.show_problems(),
                        _ => self.perform("open_config", None),
                    };
                }
                (
                    ChromeHit::NoticeDecline | ChromeHit::NoticeDismiss | ChromeHit::NoticeRelaunch,
                    _,
                ) if pressed == hit => return self.notice_clicked(hit),
                (ChromeHit::None, _) => {}
                _ => return self.invalidate(),
            }
        }
        let pane = self.state.borrow_mut().mouse_pane.take();
        if let Some(pane) = pane
            && let Some((px, py)) = self.state.borrow().pane_point(pane, x, y)
        {
            self.mouse_to_pane(pane, MouseAction::Release, Some(button), px, py);
            self.app.pump();
        }
    }

    fn on_mouse_move(&self, wp: WPARAM, lp: LPARAM) {
        self.track_mouse(false);
        let (x, y) = Self::client_point(lp);
        let divider = self.state.borrow().divider_drag;
        if let Some(divider) = divider {
            let top = self.state.borrow().chrome.height();
            let ratio = divider.ratio_at(x, y - top);
            self.app.ws().set_split_ratio(divider.split, ratio);
            self.app.pump();
            return;
        }
        if self.sidebar_drag(x, y) {
            return;
        }
        if self.bar_move(x, y) {
            return;
        }
        if self.drag_tab(x, y) {
            return;
        }
        let hit = self.state.borrow().chrome.hit(x, y);
        self.set_hover(match hit {
            ChromeHit::Tab(_)
            | ChromeHit::TabClose(_)
            | ChromeHit::NewTab
            | ChromeHit::Settings => hit,
            ChromeHit::BannerFix
            | ChromeHit::BannerButton
            | ChromeHit::NoticeDecline
            | ChromeHit::NoticeDismiss
            | ChromeHit::NoticeRelaunch => hit,
            _ => ChromeHit::None,
        });
        // A selection that a pane started goes on over the sidebar.
        let selecting = self.state.borrow().mouse_pane.is_some();
        let on_sidebar = !selecting && self.sidebar_hover(x, y);
        if hit != ChromeHit::None || on_sidebar {
            return;
        }
        let keys = wp.0 as u32;
        let held = if keys & MK_LBUTTON.0 != 0 {
            Some(MouseButton::Left)
        } else if keys & MK_RBUTTON.0 != 0 {
            Some(MouseButton::Right)
        } else if keys & MK_MBUTTON.0 != 0 {
            Some(MouseButton::Middle)
        } else {
            None
        };
        let target = {
            let st = self.state.borrow();
            match st.mouse_pane {
                Some(pane) => st.pane_point(pane, x, y).map(|(px, py)| (pane, px, py)),
                None => st.pane_at(x, y),
            }
        };
        self.state.borrow_mut().pointer = Some((x, y));
        if held.is_none() {
            self.update_link_hover();
        }
        if let Some((pane, px, py)) = target {
            self.mouse_to_pane(pane, MouseAction::Motion, held, px, py);
        }
    }

    /// Underline the link under the pointer while the link modifier (Ctrl) is held; the
    /// pointer becomes a hand there. Called on motion and when Ctrl goes down or up.
    fn update_link_hover(&self) {
        let held = {
            let ws = self.app.ws();
            let modifier = ws.link_modifier();
            !modifier.is_empty() && input::mouse_mods().contains(modifier)
        };
        let (target, previous) = {
            let st = self.state.borrow();
            let target = st
                .pointer
                .and_then(|(x, y)| st.pane_at(x, y))
                .filter(|_| held);
            (target, st.link_hover)
        };
        let next = target.map(|(pane, _, _)| pane);
        if let Some(old) = previous.filter(|p| Some(*p) != next) {
            self.app.ws().set_hover(old, None);
        }
        if let Some((pane, px, py)) = target {
            let cell = self.app.ws().session(pane).map(|s| s.cell_at(px, py));
            if let Some(cell) = cell {
                self.app.ws().set_hover(pane, Some(cell));
            }
        }
        if next != previous || next.is_some() {
            self.state.borrow_mut().link_hover = next;
            self.app.wake_renderer();
            self.update_cursor();
        }
    }

    /// The pointer for where it is: a pane drag, dividers, chrome, else what the pane's
    /// session asks for (`Session::mouse_shape`).
    fn update_cursor(&self) {
        let mut pt = POINT::default();
        // SAFETY: cursor queries for our own window.
        unsafe {
            let _ = GetCursorPos(&mut pt);
            let _ = ScreenToClient(self.hwnd(), &mut pt);
        }
        let (x, y) = (pt.x as f32, pt.y as f32);
        let cursor = {
            let st = self.state.borrow();
            let resizes = st.sidebar.resizes_at(x, y - st.chrome.height());
            let divides = st.sidebar.divides_at(x, y - st.chrome.height());
            let divider = st.divider_drag.or_else(|| st.divider_at(x, y));
            match (divider, st.pane_drag.filter(PaneDrag::is_dragging)) {
                // A dragged pane: whether it can land where the pointer is.
                (_, Some(drag)) if drag.target().is_some() => IDC_SIZEALL,
                (_, Some(_)) => IDC_NO,
                _ if st.sidebar.refuses_drop() => IDC_NO,
                _ if resizes && st.divider_drag.is_none() => IDC_SIZEWE,
                _ if divides && st.divider_drag.is_none() => IDC_SIZENS,
                (Some(d), _) if d.axis == pytty_core::Axis::Horizontal => IDC_SIZEWE,
                (Some(_), _) => IDC_SIZENS,
                (None, _) if st.chrome.hit(x, y) != ChromeHit::None => IDC_ARROW,
                (None, _) => match st.pane_at(x, y) {
                    Some((pane, _, _)) => {
                        let shape = self.app.ws().session(pane).map(|s| s.mouse_shape());
                        shape.map_or(IDC_IBEAM, cursor_for)
                    }
                    None => IDC_ARROW,
                },
            }
        };
        // SAFETY: loading and setting a system cursor.
        unsafe {
            if let Ok(c) = LoadCursorW(None, cursor) {
                SetCursor(Some(c));
            }
        }
    }

    /// Tab drag in progress: reorder live while the pointer stays near the strip.
    /// Returns whether a tab drag owns the pointer.
    fn drag_tab(&self, x: f32, y: f32) -> bool {
        let Some(mut drag) = self.state.borrow().tab_drag else {
            return false;
        };
        if !drag.dragging {
            // SAFETY: plain metric queries.
            let (dx, dy) = unsafe { (GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG)) };
            if (x - drag.start.0).abs() < dx as f32 && (y - drag.start.1).abs() < dy as f32 {
                return true;
            }
            drag.dragging = true;
            self.state.borrow_mut().tab_drag = Some(drag);
        }
        if self.drag_tab_over_sidebar(drag.tab, x, y) {
            return true;
        }
        let (target, current) = {
            let st = self.state.borrow();
            let strip = st.chrome.strip_height();
            let near_strip = y >= -strip && y < 2.0 * strip;
            let current = st
                .snapshot
                .as_ref()
                .and_then(|s| s.tabs.iter().position(|t| t.id == drag.tab));
            (
                near_strip.then(|| st.chrome.tab_slot_at(x)).flatten(),
                current,
            )
        };
        if let (Some(target), Some(current)) = (target, current)
            && target != current
        {
            self.app.ws().move_tab_to(drag.tab, Some(self.core), target);
            self.app.pump();
        }
        true
    }

    /// Released a dragged tab: outside every pytty window it gets a window of its own;
    /// over another pytty window it joins that window's tabs.
    fn finish_tab_drag(&self, tab: TabId, lp: LPARAM) {
        let (cx, cy) = lparam_point(lp);
        let mut pt = POINT { x: cx, y: cy };
        // SAFETY: coordinate conversion and hit testing on the desktop.
        let target = unsafe {
            let _ = ClientToScreen(self.hwnd(), &mut pt);
            GetAncestor(WindowFromPoint(pt), GA_ROOT)
        };
        if target == self.hwnd() {
            self.drop_tab_on_sidebar(tab, pt);
            return;
        }
        let other = self.app.window_by_hwnd(target);
        if other
            .as_ref()
            .is_some_and(|other| other.drop_tab_on_sidebar(tab, pt))
        {
            return;
        }
        let destination = match other {
            Some(other) => Some((other.core_id(), other.drop_index(pt))),
            None => {
                let tabs = self
                    .state
                    .borrow()
                    .snapshot
                    .as_ref()
                    .map_or(0, |s| s.tabs.len());
                if tabs < 2 {
                    // Dragging the only tab out would just move this window.
                    return;
                }
                self.app.set_next_window_position(pt);
                None
            }
        };
        let (window, index) = destination.map_or((None, 0), |(w, i)| (Some(w), i));
        self.app.ws().move_tab_to(tab, window, index);
        self.app.pump();
    }

    /// Where a tab dropped at screen point `pt` lands in this window's strip.
    pub fn drop_index(&self, pt: POINT) -> usize {
        let mut client = pt;
        // SAFETY: our own window.
        let _ = unsafe { ScreenToClient(self.hwnd(), &mut client) };
        let st = self.state.borrow();
        let count = st.snapshot.as_ref().map_or(0, |s| s.tabs.len());
        if !st.chrome.strip.contains(client.x as f32, client.y as f32) {
            return count;
        }
        let x = client.x as f32;
        // Insert before the tab whose centre is right of the pointer.
        st.chrome
            .tabs
            .iter()
            .position(|t| x < t.rect.x + t.rect.w / 2.0)
            .unwrap_or(count)
    }

    /// The core asks first (`AppUi::ConfirmClose`) when programs still run in the tab.
    fn close_tab(&self, index: usize) {
        let pane = self
            .state
            .borrow()
            .snapshot
            .as_ref()
            .and_then(|s| s.tabs.get(index).map(|t| t.focused));
        if pane.is_some() {
            self.perform("close_tab", pane);
        }
    }

    /// Where the window is, for session restore (physical pixels; not while maximized,
    /// minimized or full screen, so the restored size is the normal one).
    fn remember_frame(&self) {
        let hwnd = self.hwnd();
        // SAFETY: plain queries on our own window.
        let normal = unsafe { !IsIconic(hwnd).as_bool() && !IsZoomed(hwnd).as_bool() }
            && self.state.borrow().fullscreen.is_none();
        let mut r = RECT::default();
        // SAFETY: as above.
        if !normal || unsafe { GetWindowRect(hwnd, &mut r) }.is_err() {
            return;
        }
        let frame = pytty_core::workspace::WindowFrame {
            x: f64::from(r.left),
            y: f64::from(r.top),
            width: f64::from(r.right - r.left),
            height: f64::from(r.bottom - r.top),
        };
        if let Some(mut ws) = self.app.try_ws() {
            ws.set_window_frame(self.core, frame);
        }
    }

    /// Maximized and full screen are states for session restore, on top of the normal
    /// frame. A minimized window keeps the state it had.
    fn remember_state(&self) {
        let hwnd = self.hwnd();
        // SAFETY: plain queries on our own window.
        if unsafe { IsIconic(hwnd) }.as_bool() {
            return;
        }
        let state = if self.state.borrow().fullscreen.is_some() {
            WindowState::Fullscreen
        } else if unsafe { IsZoomed(hwnd) }.as_bool() {
            WindowState::Maximized
        } else {
            WindowState::Normal
        };
        if let Some(mut ws) = self.app.try_ws() {
            ws.set_window_state(self.core, state);
        }
    }

    fn on_wheel(&self, wp: WPARAM, lp: LPARAM, horizontal: bool) {
        let delta = wparam_hiword_signed(wp);
        // Wheel messages carry screen coordinates.
        let (sx, sy) = lparam_point(lp);
        let mut pt = POINT { x: sx, y: sy };
        // SAFETY: our own window.
        let _ = unsafe { ScreenToClient(self.hwnd(), &mut pt) };
        if self.sidebar_wheel(pt.x as f32, pt.y as f32, delta, horizontal) {
            return;
        }
        let target = self.state.borrow().pane_at(pt.x as f32, pt.y as f32);
        let Some((pane, px, py)) = target else { return };
        if !horizontal {
            // Precise scrolling: touchpads send fractions of a notch; the core accumulates
            // them per pane and routes them (scrollback, mouse reporting, alternate screen).
            let rows = self.app.ws().session(pane).map_or(24, |s| s.size().rows);
            let lines = -f64::from(delta) / 120.0 * input::wheel_lines_per_notch(rows);
            let result = self.app.ws().scroll(pane, lines);
            match result {
                Ok(outcome) if outcome != MouseOutcome::Ignored => self.app.wake_renderer(),
                Ok(_) => {}
                Err(err) => log!("scroll failed: {err}"),
            }
            return;
        }
        // Horizontal scrolling only matters to programs with mouse reporting: whole notches.
        let notches = self.state.borrow_mut().wheel.horizontal(delta);
        let button = if notches > 0 {
            MouseButton::WheelRight
        } else {
            MouseButton::WheelLeft
        };
        for _ in 0..notches.unsigned_abs() {
            self.mouse_to_pane(pane, MouseAction::Press, Some(button), px, py);
        }
    }

    /// Config reloaded: fonts, padding, appearance, opacity and blur may have changed, and
    /// the profiles.
    pub fn config_changed(&self) {
        {
            let mut st = self.state.borrow_mut();
            st.show_tab_bar_buttons = self.app.ws().config().window.tab_bar_buttons;
            st.relayout_chrome(self.kind);
        }
        self.font_changed();
        self.refresh_theme();
        self.fill_profile_menus();
    }

    /// The items of "New Tab with Profile" and "New Window with Profile": the profiles of the
    /// config, then "Manage profiles…" (alone when there is no profile).
    fn fill_profile_menus(&self) {
        let Some((tab, new_window)) = self.profile_menus.get() else {
            return;
        };
        let names: Vec<String> = self
            .app
            .ws()
            .config()
            .profiles
            .keys()
            .take(profile_menu::ITEMS)
            .cloned()
            .collect();
        for (menu, opens) in [(tab, Opens::Tab), (new_window, Opens::Window)] {
            // SAFETY: menu calls on our own submenus, on the UI thread.
            unsafe {
                while GetMenuItemCount(Some(menu)) > 0 {
                    if DeleteMenu(menu, 0, MF_BYPOSITION).is_err() {
                        break;
                    }
                }
                for (index, name) in names.iter().enumerate() {
                    if let Some(id) = profile_menu::command(opens, index) {
                        let text = wide(&profile_menu::label(name));
                        let _ = AppendMenuW(menu, MF_STRING, id, pcwstr(&text));
                    }
                }
                if !names.is_empty() {
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                }
                let _ = AppendMenuW(
                    menu,
                    MF_STRING,
                    profile_menu::MANAGE,
                    windows::core::w!("Manage profiles…"),
                );
                if opens == Opens::Tab {
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                    let _ =
                        AppendMenuW(menu, MF_STRING, IDM_SERVERS, windows::core::w!("Servers…"));
                }
            }
        }
        *self.profile_names.borrow_mut() = names;
    }

    /// A command of the profile submenus (window menu or the menu of the new-tab button).
    /// False for another command.
    fn profile_command(&self, command: usize) -> bool {
        if command == profile_menu::MANAGE {
            self.app.open_profiles();
            return true;
        }
        let Some((opens, index)) = profile_menu::item(command) else {
            return false;
        };
        let name = self.profile_names.borrow().get(index).cloned();
        if let Some(name) = name {
            let action = match opens {
                Opens::Tab => pytty_core::Action::NewTab,
                Opens::Window => pytty_core::Action::NewWindow,
            };
            let pane = self.focused_pane();
            let result = self.app.ws().open_with_profile(action, pane, &name);
            if let Err(err) = result {
                log!("{action:?} with profile {name}: {err}");
            }
            self.app.pump();
        }
        true
    }

    /// Right-click on the new-tab button: the items of "New Tab with Profile".
    fn show_tab_profile_menu(self: &Rc<Self>, x: f32, y: f32) {
        let Some((tab, _)) = self.profile_menus.get() else {
            return;
        };
        let mut point = POINT {
            x: x as i32,
            y: y as i32,
        };
        // SAFETY: a popup menu of our own window, on the UI thread.
        let command = unsafe {
            let _ = ClientToScreen(self.hwnd(), &mut point);
            TrackPopupMenu(
                tab,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                point.x,
                point.y,
                None,
                self.hwnd(),
                None,
            )
        };
        if command.0 as usize == IDM_SERVERS {
            self.show_servers();
        } else {
            self.profile_command(command.0 as usize);
        }
    }

    fn refresh_theme(&self) {
        // Report the OS setting first: with `theme.appearance = "system"` it picks the scheme.
        self.app
            .ws()
            .set_appearance(super::theme::system_appearance());
        let theme = Theme::from_config(self.app.ws().config(), self.kind == WindowKind::Quake);
        let changed = {
            let mut st = self.state.borrow_mut();
            let changed = st.theme != theme;
            st.theme = theme;
            changed
        };
        if changed {
            frame::apply_dwm(
                self.hwnd(),
                theme.dark,
                self.kind == WindowKind::Normal,
                theme.backdrop,
            );
            self.place_find();
            self.place_composer();
            self.app.wake_renderer();
            self.invalidate();
        }
        // The colours and the font of the terminal.
        self.sidebar_changed();
    }

    /// The IME composition goes to the focused pane's session; the renderer draws
    /// `Frame::preedit` at the cursor. An empty text ends it.
    fn set_preedit(&self, preedit: Preedit) {
        let target = if preedit.text.is_empty() {
            None
        } else {
            self.focused_pane()
        };
        let previous = {
            let mut st = self.state.borrow_mut();
            st.preedit = preedit.clone();
            std::mem::replace(&mut st.preedit_pane, target)
        };
        let ws = self.app.ws();
        if let Some(old) = previous.filter(|p| Some(*p) != target)
            && let Some(session) = ws.session(old)
        {
            session.set_preedit(None);
        }
        if let Some(session) = target.and_then(|p| ws.session(p)) {
            // The IME reports the caret in UTF-16 units; the core wants a byte offset.
            let caret = utf16_to_byte(&preedit.text, preedit.cursor);
            session.set_preedit(Some((&preedit.text, caret)));
        }
        drop(ws);
        self.app.wake_renderer();
    }

    fn update_ime_position(&self) {
        let rect = self.state.borrow().cursor_rect();
        if let Some(rect) = rect {
            ime::set_cursor_rect(self.hwnd(), rect);
        }
    }

    // ---- window procedure ------------------------------------------------------------------

    fn handle(self: &Rc<Self>, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        let hwnd = self.hwnd();
        match msg {
            WM_CREATE => {
                // SAFETY: our own window.
                self.state.borrow_mut().dpi = unsafe { GetDpiForWindow(hwnd) };
                None
            }
            WM_NCCALCSIZE if wp.0 != 0 => {
                let (fullscreen, dpi) = {
                    let st = self.state.borrow();
                    (st.fullscreen.is_some(), st.dpi)
                };
                if self.kind == WindowKind::Quake {
                    // Client area = whole window: no frame at all.
                    return Some(LRESULT(0));
                }
                if fullscreen {
                    return None;
                }
                // SAFETY: zoom state query; lp is the system's NCCALCSIZE_PARAMS.
                let maximized = unsafe { IsZoomed(hwnd) }.as_bool();
                Some(unsafe { frame::nc_calc_size(hwnd, wp, lp, maximized, dpi) })
            }
            WM_NCHITTEST => {
                // Cloned so no borrow is held across DefWindowProc.
                let (chrome, maximized, fullscreen, dpi, dock) = {
                    let st = self.state.borrow();
                    let dock = (self.kind == WindowKind::Quake)
                        .then(|| st.dock.unwrap_or(frame::Dock::Fixed));
                    (
                        st.chrome.clone(),
                        st.maximized,
                        st.fullscreen.is_some(),
                        st.dpi,
                        dock,
                    )
                };
                let params = frame::HitParams {
                    chrome: &chrome,
                    maximized,
                    fullscreen,
                    dpi,
                    dock,
                };
                Some(frame::nc_hit_test(hwnd, wp, lp, params))
            }
            WM_NCMOUSEMOVE => {
                self.track_mouse(true);
                let hover =
                    frame::button_for_hit(wp.0 as u32).map_or(ChromeHit::None, ChromeHit::Button);
                self.set_hover(hover);
                None
            }
            WM_NCMOUSELEAVE => {
                {
                    let mut st = self.state.borrow_mut();
                    st.tracking_nc = false;
                    if matches!(st.pressed, ChromeHit::Button(_)) {
                        st.pressed = ChromeHit::None;
                    }
                }
                if matches!(self.state.borrow().hover, ChromeHit::Button(_)) {
                    self.set_hover(ChromeHit::None);
                }
                None
            }
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => {
                // Swallow presses on our caption buttons; DefWindowProc would run the classic
                // button tracking loop. Everything else (drag, resize, double-click) is native.
                let button = frame::button_for_hit(wp.0 as u32)?;
                self.state.borrow_mut().pressed = ChromeHit::Button(button);
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_NCLBUTTONUP => {
                let button = frame::button_for_hit(wp.0 as u32)?;
                let pressed = std::mem::take(&mut self.state.borrow_mut().pressed);
                if pressed == ChromeHit::Button(button) {
                    // SAFETY: standard commands on our own window.
                    unsafe {
                        match button {
                            CaptionButton::Minimize => {
                                let _ = ShowWindow(hwnd, SW_MINIMIZE);
                            }
                            CaptionButton::Maximize => {
                                let cmd = if IsZoomed(hwnd).as_bool() {
                                    SW_RESTORE
                                } else {
                                    SW_MAXIMIZE
                                };
                                let _ = ShowWindow(hwnd, cmd);
                            }
                            CaptionButton::Close => {
                                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                            }
                        }
                    }
                }
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_NCRBUTTONUP if wp.0 as u32 == HTCAPTION => {
                let (x, y) = lparam_point(lp);
                let maximized = self.state.borrow().maximized;
                frame::show_system_menu(hwnd, x, y, maximized);
                Some(LRESULT(0))
            }
            WM_NCACTIVATE => {
                self.state.borrow_mut().active = wp.0 != 0;
                if wp.0 == 0 && self.find.borrow().is_some() {
                    // Maybe our find bar took the focus: decide once the switch is done.
                    self.refresh_active(false);
                }
                self.invalidate();
                // lParam -1 keeps DefWindowProc from repainting a classic non-client frame.
                // SAFETY: forwarding with the documented sentinel.
                Some(unsafe { DefWindowProcW(hwnd, msg, wp, LPARAM(-1)) })
            }
            WM_ACTIVATE => {
                // Focus moving into our own find bar does not count as leaving.
                let to_own_popup = self.is_own_popup(HWND(lp.0 as _));
                let hide_on_blur = self.app.ws().config().hotkey.hide_on_focus_loss;
                // SAFETY: plain query.
                if self.kind == WindowKind::Quake
                    && hide_on_blur
                    && loword(wp.0) as u32 == WA_INACTIVE
                    && !to_own_popup
                    && unsafe { IsWindowVisible(hwnd) }.as_bool()
                {
                    self.hide_dropdown();
                }
                // The user comes back, maybe from an install: look for a newer build now. The
                // thread of the core does it.
                if loword(wp.0) as u32 != WA_INACTIVE
                    && let Some(ws) = self.app.try_ws()
                {
                    ws.check_installed_build();
                }
                None
            }
            WM_SYSCOMMAND if wp.0 & 0xFFF0 == IDM_RELAUNCH => {
                self.relaunch_to_update();
                Some(LRESULT(0))
            }
            WM_SYSCOMMAND if wp.0 & 0xFFF0 == IDM_SETTINGS => {
                self.app.open_settings();
                Some(LRESULT(0))
            }
            WM_SYSCOMMAND if wp.0 & 0xFFF0 == IDM_ACTIVITY => {
                self.perform("show_activity", None);
                Some(LRESULT(0))
            }
            WM_SYSCOMMAND if wp.0 & 0xFFF0 == IDM_SERVERS => {
                self.show_servers();
                Some(LRESULT(0))
            }
            WM_SYSCOMMAND if wp.0 & 0xFFF0 == IDM_NEW_SPACE => {
                self.perform("new_space", None);
                Some(LRESULT(0))
            }
            WM_SYSCOMMAND if wp.0 & 0xFFF0 == IDM_SIDEBAR => {
                self.perform("toggle_sidebar", None);
                Some(LRESULT(0))
            }
            WM_SYSCOMMAND if self.profile_command(wp.0 & 0xFFF0) => Some(LRESULT(0)),
            WM_APP_ACTIVE => {
                // SAFETY: plain query.
                let foreground = unsafe { GetForegroundWindow() };
                let active = foreground == hwnd || self.is_own_popup(foreground);
                let changed =
                    std::mem::replace(&mut self.state.borrow_mut().active, active) != active;
                if changed {
                    self.invalidate();
                }
                // Our own popup has the keyboard focus, or another app has it (ADR 0002);
                // the window's own focus changes come with WM_SETFOCUS / WM_KILLFOCUS.
                if foreground != hwnd {
                    self.report_focus(active);
                }
                // The hotkey window's own deactivation went to its popup; when the popup then
                // loses the activation to another window, hide it now. Only then: the window's
                // own activation posts this too, also when a script shows it in the background.
                if wp.0 == 1 && self.kind == WindowKind::Quake {
                    let foreground = if foreground.is_invalid() {
                        Foreground::Nobody
                    } else if active {
                        Foreground::Ours
                    } else {
                        Foreground::Other
                    };
                    let hide_on_blur = self.app.ws().config().hotkey.hide_on_focus_loss;
                    // SAFETY: plain query.
                    let visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
                    if dropdown::hides_after_popup(hide_on_blur, visible, foreground) {
                        self.hide_dropdown();
                    }
                }
                Some(LRESULT(0))
            }
            WM_MOVE => {
                self.place_find();
                self.place_composer();
                None
            }
            WM_TIMER if wp.0 == TIMER_FIND_COUNT => {
                self.refresh_find_count();
                Some(LRESULT(0))
            }
            WM_TIMER if wp.0 == TIMER_DROPDOWN_HIDE => {
                // SAFETY: our own timer and window.
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_DROPDOWN_HIDE);
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                self.state.borrow_mut().dropdown_hiding = false;
                self.place_find();
                self.place_composer();
                self.with_tree(|tree| tree.set_offset(0.0, 0.0));
                Some(LRESULT(0))
            }
            WM_EXITSIZEMOVE if self.kind == WindowKind::Quake => {
                // Keep the size the user dragged the dropdown to: it goes into the config.
                let config = self.app.ws().config().hotkey.clone();
                let cells = self.dropdown_cells(self.state.borrow().dpi);
                let mut rect = RECT::default();
                let mut info = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                // SAFETY: geometry queries on our own window.
                let ok = unsafe {
                    GetWindowRect(hwnd, &mut rect).is_ok()
                        && GetMonitorInfoW(
                            MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST),
                            &mut info,
                        )
                        .as_bool()
                };
                if ok
                    && let Some((key, size)) = crate::dropdown::resized(
                        &config,
                        rect_of(rect),
                        rect_of(info.rcWork),
                        cells,
                    )
                {
                    let result = self.app.ws().set_config(key, size.to_value());
                    if let Err(err) = result {
                        log!("saving {key} failed: {err}");
                    }
                    self.app.pump();
                }
                None
            }
            WM_MOUSEMOVE => {
                self.on_mouse_move(wp, lp);
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                self.state.borrow_mut().tracking_client = false;
                if !matches!(self.state.borrow().hover, ChromeHit::Button(_)) {
                    self.set_hover(ChromeHit::None);
                }
                self.set_sidebar_hover(SidebarHit::None);
                let left_bar = std::mem::take(&mut self.state.borrow_mut().bar_hover);
                if left_bar != BarHit::None {
                    self.invalidate();
                }
                Some(LRESULT(0))
            }
            WM_CAPTURECHANGED => {
                self.stop_selection_autoscroll();
                self.cancel_sidebar_press();
                if self.state.borrow_mut().tab_drag.take().is_some() {
                    self.state.borrow_mut().pressed = ChromeHit::None;
                    self.app.ws().set_tab_dragging(self.core, false);
                    self.invalidate();
                }
                None
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                self.on_button_down(mouse_button(msg), lp);
                Some(LRESULT(0))
            }
            WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
                let (x, y) = Self::client_point(lp);
                // Middle click on a tab closes it, as in browsers and Windows Terminal.
                if msg == WM_MBUTTONUP
                    && let ChromeHit::Tab(i) | ChromeHit::TabClose(i) =
                        self.state.borrow().chrome.hit(x, y)
                {
                    self.close_tab(i);
                    return Some(LRESULT(0));
                }
                self.on_button_up(mouse_button(msg), lp);
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                self.on_wheel(wp, lp, false);
                Some(LRESULT(0))
            }
            WM_MOUSEHWHEEL => {
                self.on_wheel(wp, lp, true);
                Some(LRESULT(0))
            }
            WM_SETCURSOR if loword(lp.0 as usize) as u32 == HTCLIENT => {
                self.update_cursor();
                Some(LRESULT(1))
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let mods = input::mod_state().mods();
                let vk = wp.0 as u16;
                if vk == VK_CONTROL.0 {
                    self.update_link_hover();
                }
                // Escape ends a drag of a pane or in the sidebar and is not typed.
                if vk == VK_ESCAPE.0 && self.cancel_pane_drag() {
                    return Some(LRESULT(0));
                }
                if vk == VK_ESCAPE.0 && self.cancel_sidebar_press() {
                    // SAFETY: releasing our own capture.
                    let _ = unsafe { ReleaseCapture() };
                    return Some(LRESULT(0));
                }
                // Alt+F4 closes, Alt+Space opens the system menu: leave both to Windows.
                if msg == WM_SYSKEYDOWN
                    && mods.contains(Mods::ALT)
                    && (vk == VK_F4.0 || vk == VK_SPACE.0)
                {
                    return None;
                }
                match input::key_down(hwnd, wp, lp) {
                    KeyDown::Event(ev) => {
                        self.state.borrow_mut().pressed_keys.insert(ev.code);
                        self.send_key(&ev);
                    }
                    KeyDown::Dead => {}
                    KeyDown::Ignore if msg == WM_SYSKEYDOWN => {}
                    KeyDown::Ignore => return None,
                }
                Some(LRESULT(0))
            }
            // Releases also keep a lone Alt or F10 from entering menu mode.
            WM_KEYUP | WM_SYSKEYUP => {
                if wp.0 as u16 == VK_CONTROL.0 {
                    self.update_link_hover();
                }
                let ev = input::key_up(wp, lp);
                if self.state.borrow_mut().pressed_keys.remove(&ev.code) {
                    self.send_key(&ev);
                }
                Some(LRESULT(0))
            }
            WM_CHAR | WM_SYSCHAR => {
                if msg == WM_SYSCHAR
                    && input::mod_state().mods().contains(Mods::ALT)
                    && wp.0 == ' ' as usize
                {
                    return None;
                }
                let c = self.state.borrow_mut().chars.push(wp.0 as u16);
                if let Some(c) = c {
                    self.send_text(c.encode_utf8(&mut [0; 4]));
                }
                Some(LRESULT(0))
            }
            WM_DEADCHAR | WM_SYSDEADCHAR => Some(LRESULT(0)),
            WM_UNICHAR => {
                if wp.0 as u32 == UNICODE_NOCHAR {
                    return Some(LRESULT(1));
                }
                if let Some(c) = char::from_u32(wp.0 as u32).filter(|c| !c.is_control()) {
                    self.send_text(c.encode_utf8(&mut [0; 4]));
                }
                Some(LRESULT(0))
            }
            WM_IME_SETCONTEXT => {
                // SAFETY: forwarding with the composition-window flag cleared.
                Some(unsafe { DefWindowProcW(hwnd, msg, wp, ime::set_context_lparam(lp)) })
            }
            WM_IME_STARTCOMPOSITION => {
                self.update_ime_position();
                Some(LRESULT(0))
            }
            WM_IME_COMPOSITION => {
                for item in ime::composition(hwnd, lp) {
                    match item {
                        Composition::Commit(text) => self.send_text(&text),
                        Composition::Preedit(p) => self.set_preedit(p),
                    }
                }
                self.update_ime_position();
                Some(LRESULT(0))
            }
            WM_IME_ENDCOMPOSITION => {
                self.set_preedit(Preedit::default());
                None
            }
            WM_SIZE => {
                let (w, h) = (loword(lp.0 as usize) as u32, hiword(lp.0 as usize) as u32);
                {
                    let mut st = self.state.borrow_mut();
                    st.size = (w, h);
                    st.maximized = wp.0 as u32 == SIZE_MAXIMIZED;
                    st.relayout_chrome(self.kind);
                }
                // Lay out and draw synchronously so live resizing never shows stale content.
                if wp.0 as u32 != SIZE_MINIMIZED && w > 0 && h > 0 {
                    self.sync_panes();
                    self.render_now();
                    self.render_chrome();
                }
                Some(LRESULT(0))
            }
            WM_DPICHANGED => {
                {
                    let mut st = self.state.borrow_mut();
                    st.dpi = u32::from(hiword(wp.0));
                    st.relayout_chrome(self.kind);
                    // Renderers reload fonts for the new scale on their next resize.
                    for view in st.panes.values_mut() {
                        view.rect = Rect::default();
                    }
                }
                // The dropdown keeps its frame: `toggle_dropdown` sized its rows and columns
                // for the DPI of the monitor that it moved to.
                // SAFETY: lParam is the suggested RECT supplied by the system.
                if self.kind == WindowKind::Normal {
                    unsafe {
                        let r = &*(lp.0 as *const RECT);
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            r.left,
                            r.top,
                            r.right - r.left,
                            r.bottom - r.top,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
                self.sync_panes();
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_GETMINMAXINFO => {
                let s = self.state.borrow().scale();
                // SAFETY: lParam is the system's MINMAXINFO.
                let info = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
                info.ptMinTrackSize = POINT {
                    x: s.px(MIN_SIZE_DIP.0) as i32,
                    y: s.px(MIN_SIZE_DIP.1) as i32,
                };
                Some(LRESULT(0))
            }
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_PAINT => {
                // SAFETY: validating our own window; there is no GDI surface to paint.
                let _ = unsafe { ValidateRect(Some(hwnd), None) };
                self.render_chrome();
                Some(LRESULT(0))
            }
            notify::WM_APP_TOAST => {
                self.toast_clicked(PaneId::from_raw(wp.0 as u64));
                Some(LRESULT(0))
            }
            WM_GETOBJECT if lp.0 as i32 == UiaRootObjectId => {
                // A statement of its own: the borrow must end before the closure stores the provider.
                let known = self.uia.borrow().clone();
                let provider = known.unwrap_or_else(|| {
                    let provider = uia::TerminalProvider::create(hwnd, self);
                    *self.uia.borrow_mut() = Some(provider.clone());
                    provider
                });
                // SAFETY: answering UIA for our own window with our provider.
                Some(unsafe { UiaReturnRawElementProvider(hwnd, wp, lp, &provider) })
            }
            WM_APP_PANE_STATE => {
                self.pane_state_changed(PaneId::from_raw(wp.0 as u64));
                Some(LRESULT(0))
            }
            WM_TIMER if wp.0 == debug::TIMER_SCRIPT => {
                self.script_tick();
                Some(LRESULT(0))
            }
            WM_TIMER if wp.0 == TIMER_SELECTION_AUTOSCROLL => {
                self.selection_autoscroll_tick();
                Some(LRESULT(0))
            }
            WM_TIMER if wp.0 == TIMER_BLINK => {
                let moved = {
                    let ws = self.app.ws();
                    let st = self.state.borrow();
                    st.focused_pane()
                        .and_then(|p| ws.session(p))
                        .is_some_and(|s| s.cursor_blink_epoch() != st.blink_epoch)
                };
                if moved {
                    self.update_blink_timer();
                } else {
                    let on = !self.state.borrow().blink_on;
                    self.set_blink(on);
                }
                Some(LRESULT(0))
            }
            WM_SETTINGCHANGE => {
                if setting_name(lp).as_deref() == Some("ImmersiveColorSet") {
                    self.refresh_theme();
                }
                None
            }
            WM_THEMECHANGED | WM_DWMCOLORIZATIONCOLORCHANGED => {
                self.refresh_theme();
                None
            }
            WM_SETFOCUS | WM_KILLFOCUS => {
                let focused = msg == WM_SETFOCUS;
                {
                    let mut st = self.state.borrow_mut();
                    st.focused = focused;
                    st.wheel.reset();
                    // Releases of keys pressed elsewhere must not reach the terminal.
                    st.pressed_keys.clear();
                }
                if !focused {
                    self.cancel_pane_drag();
                }
                // Focus that goes into our own find bar or palette (wParam: the window that
                // gets it, maybe a control of the popup) leaves the window focused for the
                // core: the user still looks at the pane (ADR 0002). `WM_APP_ACTIVE` reports
                // when the focus leaves them for another app.
                // SAFETY: plain query.
                let to = unsafe { GetAncestor(HWND(wp.0 as _), GA_ROOT) };
                if focused || !self.is_own_popup(to) {
                    self.report_focus(focused);
                }
                self.app.wake_renderer();
                self.update_blink_timer();
                self.invalidate();
                None
            }
            WM_CLOSE if self.kind == WindowKind::Quake => {
                // The dropdown lives as long as its core window; closing just hides it.
                self.hide_dropdown();
                Some(LRESULT(0))
            }
            WM_CLOSE => {
                // The core closes the window (`App::request_close`), asking first when
                // programs still run (`AppUi::ConfirmClose`), then answers with
                // WindowClosed -> destroy(). The core keeps the last window for the save in
                // `window_destroyed`.
                match self.focused_pane() {
                    Some(_) => self.app.request_close(self.core),
                    None => {
                        self.app.ws().close_window(self.core);
                        self.app.pump();
                    }
                }
                Some(LRESULT(0))
            }
            // Logging off or shutting down: keep the session without asking. Not when Windows
            // only asks (WM_QUERYENDSESSION): another program can still stop the shutdown, and
            // the save leaves the shared sessions.
            WM_ENDSESSION if wp.0 != 0 => {
                self.app.save_session();
                None
            }
            WM_WINDOWPOSCHANGED if self.kind == WindowKind::Normal => {
                self.remember_frame();
                self.remember_state();
                None
            }
            WM_DESTROY => {
                self.destroying.set(true);
                if self.uia.borrow_mut().take().is_some() {
                    // Disconnect UIA clients from this window's providers.
                    // SAFETY: documented WM_DESTROY call with a null provider.
                    let _ = unsafe {
                        UiaReturnRawElementProvider(
                            hwnd,
                            WPARAM(0),
                            LPARAM(0),
                            None::<&IRawElementProviderSimple>,
                        )
                    };
                }
                if let Some(bar) = self.find.borrow_mut().take() {
                    // SAFETY: our own popup.
                    let _ = unsafe { DestroyWindow(bar.hwnd()) };
                }
                if let Some(palette) = self.palette.borrow_mut().take() {
                    // SAFETY: our own popup.
                    let _ = unsafe { DestroyWindow(palette.hwnd()) };
                }
                if self.drop_target.borrow_mut().take().is_some() {
                    // SAFETY: revoking the registration made in `register_drop_target`.
                    let _ = unsafe { RevokeDragDrop(hwnd) };
                }
                {
                    let mut st = self.state.borrow_mut();
                    // Renderers before visuals before the device.
                    for (_, view) in st.panes.drain() {
                        self.app.renderer().remove(&view.shared);
                    }
                    st.gfx = None;
                }
                self.app.window_destroyed(self);
                None
            }
            _ => None,
        }
    }
}

/// Drop a pane's renderer and visual (device loss); both are rebuilt by `sync_panes`.
fn drop_renderer(view: &mut PaneView) {
    let mut shared = render::lock(&view.shared);
    shared.renderer = None;
    shared.visible = false;
    drop(shared);
    view.overlay = None;
    view.layer = None;
    view.font = None;
    view.attached = false;
}

/// The system cursor for the shape a pane asks for.
fn cursor_for(shape: pytty_core::MouseShape) -> PCWSTR {
    use pytty_core::MouseShape;
    match shape {
        MouseShape::Text => IDC_IBEAM,
        MouseShape::Pointer => IDC_HAND,
        MouseShape::Crosshair => IDC_CROSS,
        MouseShape::Wait => IDC_WAIT,
        MouseShape::Progress => IDC_APPSTARTING,
        MouseShape::Help => IDC_HELP,
        MouseShape::NotAllowed => IDC_NO,
        MouseShape::Grab | MouseShape::Grabbing | MouseShape::Move => IDC_SIZEALL,
        MouseShape::ColResize => IDC_SIZEWE,
        MouseShape::RowResize => IDC_SIZENS,
        _ => IDC_ARROW,
    }
}

/// A status's tab dot and its urgency (lower first): the program's own indicator colour
/// (OSC 21337), else by state: blocked orange, error red, done green, working accent.
fn status_dot(status: &pytty_core::PaneStatus) -> Option<(u8, Color)> {
    use pytty_core::ProgramState;
    let record = status.attention();
    let rank = match record.map(|r| r.state) {
        Some(ProgramState::Blocked) => 0,
        Some(ProgramState::Error) => 1,
        Some(ProgramState::Done) => 2,
        Some(ProgramState::Working) => 3,
        _ => 4,
    };
    if let Some(color) = status.indicator {
        return Some((rank, Color::from_rgb(color, 1.0)));
    }
    let color = match record?.state {
        ProgramState::Blocked => Color::rgb(0xF7, 0xA6, 0x00),
        ProgramState::Error => Color::rgb(0xE8, 0x11, 0x23),
        ProgramState::Done => Color::rgb(0x16, 0xC6, 0x0C),
        ProgramState::Working => super::theme::accent(),
        ProgramState::Idle | ProgramState::Clear => return None,
    };
    Some((rank, color))
}

/// Byte offset in `text` of the position `units` UTF-16 code units in.
fn utf16_to_byte(text: &str, units: usize) -> usize {
    let mut count = 0;
    for (byte, c) in text.char_indices() {
        if count >= units {
            return byte;
        }
        count += c.len_utf16();
    }
    text.len()
}

fn rect_of(r: RECT) -> Rect {
    Rect::new(
        r.left as f32,
        r.top as f32,
        (r.right - r.left) as f32,
        (r.bottom - r.top) as f32,
    )
}

/// Work area, full rectangle and DPI of the monitor `[hotkey] screen` names.
fn dropdown_monitor(screen: pytty_core::config::HotkeyScreen) -> Option<(Rect, Rect, u32)> {
    use pytty_core::config::HotkeyScreen;
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: monitor queries.
    unsafe {
        let monitor = match screen {
            HotkeyScreen::Pointer => {
                let mut cursor = POINT::default();
                let _ = GetCursorPos(&mut cursor);
                MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST)
            }
            HotkeyScreen::Focused => {
                MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTONEAREST)
            }
            HotkeyScreen::Primary => MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY),
        };
        let (mut dpi, mut dpi_y) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
        GetMonitorInfoW(monitor, &mut info)
            .as_bool()
            .then(|| (rect_of(info.rcWork), rect_of(info.rcMonitor), dpi))
    }
}

/// Slide only with a non-zero `animation_ms` and the system's animations on.
fn slide_enabled(ms: u32) -> bool {
    ms > 0 && animations_enabled()
}

/// The user's "Show animations in Windows" setting (Settings > Accessibility > Visual effects).
fn animations_enabled() -> bool {
    let mut enabled = windows::core::BOOL(1);
    // SAFETY: the out-pointer is a BOOL as SPI_GETCLIENTAREAANIMATION requires.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut enabled as *mut windows::core::BOOL).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    ok.is_err() || enabled.as_bool()
}

fn mouse_button(msg: u32) -> MouseButton {
    match msg {
        WM_RBUTTONDOWN | WM_RBUTTONUP => MouseButton::Right,
        WM_MBUTTONDOWN | WM_MBUTTONUP => MouseButton::Middle,
        _ => MouseButton::Left,
    }
}

fn setting_name(lp: LPARAM) -> Option<String> {
    if lp.0 == 0 {
        return None;
    }
    // SAFETY: for WM_SETTINGCHANGE a non-null lParam is a NUL-terminated wide string.
    unsafe { PCWSTR(lp.0 as *const u16).to_string().ok() }
}

/// Window procedure shared by all terminal windows.
pub unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: GWLP_USERDATA holds the `Rc<Window>` reference leaked in `Window::create`,
    // installed in WM_NCCREATE and reclaimed exactly once in WM_NCDESTROY.
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lp.0 as *const CREATESTRUCTW);
            let ptr = cs.lpCreateParams as *const Window;
            (*ptr).hwnd.set(hwnd);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Window;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        if msg == WM_NCDESTROY {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Rc::from_raw(ptr));
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        // Hold our own strong reference for the duration of the call: a nested message may
        // destroy the window and release the one owned by GWLP_USERDATA.
        Rc::increment_strong_count(ptr);
        let window = Rc::from_raw(ptr);
        window
            .handle(msg, wp, lp)
            .unwrap_or_else(|| DefWindowProcW(hwnd, msg, wp, lp))
    }
}
