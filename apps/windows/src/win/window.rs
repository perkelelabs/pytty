//! The terminal window: tabs, panes, chrome state and the window procedure.
//!
//! Re-entrancy rule: `DefWindowProc`, `SetWindowPos`, `ShowWindow`, `DestroyWindow` and friends
//! send messages synchronously back into `wndproc`. Never hold the `state` borrow across such
//! calls: compute under the borrow, drop it, then call Win32.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
    ValidateRect,
};
use windows::Win32::System::Ole::{IDropTarget, RegisterDragDrop, RevokeDragDrop};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent, VK_F4, VK_SPACE,
};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, Result};

use super::app::App;
use super::compositor::{Gpu, Layer, WindowTree};
use super::dragdrop::{DropTarget, Dropped, paths_as_text};
use super::ime::{self, Composition, Preedit};
use super::input::{self, CharAssembler, KeyDown, WheelAccumulator};
use super::paint::{self, ChromeView, Fonts, PaneView};
use super::theme::Theme;
use super::util::{hiword, log, loword, lparam_point, pcwstr, wide, wparam_hiword_signed};
use super::{clipboard, frame};
use crate::chrome::{CaptionButton, ChromeHit, ChromeLayout, ChromeParams};
use crate::geometry::{Rect, Scale};
use crate::keys::{self, Action, KeyEvent};
use crate::layout::{Axis, PaneId, SplitTree};

pub const CLASS_NAME: PCWSTR = windows::core::w!("KukkaWindow");
const DEFAULT_SIZE_DIP: (f32, f32) = (1024.0, 640.0);
const MIN_SIZE_DIP: (f32, f32) = (480.0, 300.0);
const PANE_GAP_DIP: f32 = 2.0;
const QUAKE_HEIGHT_FRACTION: f32 = 0.4;
const PLACEHOLDER_LINES: usize = 14;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowKind {
    Normal,
    /// Global-hotkey dropdown window: docked to the top of the active monitor, no caption
    /// buttons, no taskbar button, hides when it loses focus.
    Quake,
}

struct Tab {
    tree: SplitTree,
    title: String,
}

struct Fullscreen {
    style: WINDOW_STYLE,
    placement: WINDOWPLACEMENT,
}

/// GPU-side objects for this window; rebuilt after device loss.
struct Gfx {
    gpu: Rc<Gpu>,
    tree: WindowTree,
    panes: HashMap<PaneId, Layer>,
    attached: HashSet<PaneId>,
    fonts: Fonts,
}

struct State {
    dpi: u32,
    size: (u32, u32),
    maximized: bool,
    fullscreen: Option<Fullscreen>,
    active: bool,
    theme: Theme,
    tabs: Vec<Tab>,
    selected: usize,
    chrome: ChromeLayout,
    hover: ChromeHit,
    pressed: ChromeHit,
    tracking_client: bool,
    tracking_nc: bool,
    gfx: Option<Gfx>,
    /// Placeholder pane contents until the core is wired (phase 2).
    notes: HashMap<PaneId, Vec<String>>,
    preedit: Preedit,
    chars: CharAssembler,
    wheel: WheelAccumulator,
}

impl State {
    fn scale(&self) -> Scale {
        Scale::from_dpi(self.dpi)
    }

    fn tab(&self) -> &Tab {
        &self.tabs[self.selected]
    }

    fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.selected]
    }

    fn content_rect(&self) -> Rect {
        let top = self.chrome.height();
        Rect::new(0.0, 0.0, self.size.0 as f32, (self.size.1 as f32 - top).max(0.0))
    }

    fn gap(&self) -> f32 {
        self.scale().px(PANE_GAP_DIP)
    }

    fn relayout(&mut self, kind: WindowKind) {
        self.chrome = ChromeLayout::compute(&ChromeParams {
            width: self.size.0 as f32,
            scale: self.scale(),
            tab_count: self.tabs.len(),
            selected: self.selected,
            caption_buttons: kind == WindowKind::Normal,
            visible: self.fullscreen.is_none(),
        });
    }

    /// Pane under a client-area point.
    fn pane_at(&self, x: f32, y: f32) -> Option<PaneId> {
        let top = self.chrome.height();
        let placement = self.tab().tree.place(self.content_rect(), self.gap());
        placement.panes.iter().find(|(_, r)| r.contains(x, y - top)).map(|(id, _)| *id)
    }

    fn note(&mut self, pane: PaneId, line: String) {
        let lines = self.notes.entry(pane).or_default();
        lines.push(line);
        let excess = lines.len().saturating_sub(PLACEHOLDER_LINES);
        lines.drain(..excess);
    }

    fn note_focused(&mut self, line: String) {
        let pane = self.tab().tree.focused();
        self.note(pane, line);
    }

    /// Client-pixel rect of the focused pane's text cursor (placeholder: below its heading).
    fn cursor_rect(&self) -> RECT {
        let s = self.scale();
        let focused = self.tab().tree.focused();
        let placement = self.tab().tree.place(self.content_rect(), self.gap());
        let pane = placement.panes.iter().find(|(id, _)| *id == focused).map_or(Rect::default(), |(_, r)| *r);
        let x = pane.x + s.px(16.0);
        let y = pane.y + self.chrome.height() + s.px(56.0);
        RECT { left: x as i32, top: y as i32, right: (x + s.px(9.0)) as i32, bottom: (y + s.px(20.0)) as i32 }
    }
}

pub struct Window {
    app: Rc<App>,
    kind: WindowKind,
    hwnd: Cell<HWND>,
    state: RefCell<State>,
    drop_target: RefCell<Option<IDropTarget>>,
}

impl Window {
    pub fn create(app: &Rc<App>, kind: WindowKind) -> Result<Rc<Self>> {
        let first_pane = app.next_pane_id();
        let mut notes = HashMap::new();
        notes.insert(first_pane, welcome_lines());
        let window = Rc::new(Self {
            app: app.clone(),
            kind,
            hwnd: Cell::new(HWND::default()),
            state: RefCell::new(State {
                dpi: 96,
                size: (0, 0),
                maximized: false,
                fullscreen: None,
                active: true,
                theme: Theme::system(),
                tabs: vec![Tab { tree: SplitTree::new(first_pane), title: "Terminal".into() }],
                selected: 0,
                chrome: ChromeLayout::default(),
                hover: ChromeHit::None,
                pressed: ChromeHit::None,
                tracking_client: false,
                tracking_nc: false,
                gfx: None,
                notes,
                preedit: Preedit::default(),
                chars: CharAssembler::default(),
                wheel: WheelAccumulator::default(),
            }),
            drop_target: RefCell::new(None),
        });

        let (style, ex_style) = match kind {
            WindowKind::Normal => (WS_OVERLAPPEDWINDOW, WS_EX_APPWINDOW | WS_EX_NOREDIRECTIONBITMAP),
            WindowKind::Quake => (WS_POPUP, WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP),
        };
        // The window procedure takes ownership of this reference in WM_NCCREATE and releases
        // it in WM_NCDESTROY.
        let raw = Rc::into_raw(window.clone());
        let title = wide("kukka");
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
                // WM_NCCREATE never ran (or failed) if we get here without a window.
                if window.hwnd.get().is_invalid() {
                    // SAFETY: reclaim the reference handed to CreateWindowExW.
                    drop(unsafe { Rc::from_raw(raw) });
                }
                return Err(err);
            }
        };

        let dpi = window.state.borrow().dpi;
        let dark = window.state.borrow().theme.dark;
        frame::apply_dwm(hwnd, dark, kind == WindowKind::Normal);
        window.register_drop_target();

        if kind == WindowKind::Normal {
            let s = Scale::from_dpi(dpi);
            // SAFETY: sizing our own window; SWP_FRAMECHANGED re-runs WM_NCCALCSIZE with our frame.
            unsafe {
                // Keep the taskbar visible: a captionless window can otherwise be treated as
                // "rude" fullscreen (https://devblogs.microsoft.com/oldnewthing/20250522-00/?p=111211).
                let _ = SetPropW(hwnd, windows::core::w!("NonRudeHWND"), Some(windows::Win32::Foundation::HANDLE(1 as _)));
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    s.px(DEFAULT_SIZE_DIP.0) as i32,
                    s.px(DEFAULT_SIZE_DIP.1) as i32,
                    SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
                let _ = ShowWindow(hwnd, SW_SHOWDEFAULT);
            }
        }
        window.update_title();
        log!("{kind:?} window created: dpi {dpi}, Windows build {}", frame::os_build());
        Ok(window)
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd.get()
    }

    pub fn kind(&self) -> WindowKind {
        self.kind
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
            st.tabs.get(st.selected).map_or_else(|| "kukka".to_owned(), |t| t.title.clone())
        };
        let w = wide(&title);
        // SAFETY: our own window; may send WM_SETTEXT re-entrantly (no borrow held).
        let _ = unsafe { SetWindowTextW(self.hwnd(), pcwstr(&w)) };
    }

    // ---- rendering -------------------------------------------------------------------------

    fn render(&self) {
        let gpu = match self.app.gpu() {
            Ok(gpu) => gpu,
            Err(err) => {
                log!("no GPU device: {err}");
                return;
            }
        };
        if let Err(err) = self.render_with(&gpu) {
            log!("render failed: {err}");
            if gpu.is_lost() {
                self.app.device_lost();
            }
        }
    }

    fn render_with(&self, gpu: &Rc<Gpu>) -> Result<()> {
        let mut guard = self.state.borrow_mut();
        let st = &mut *guard;
        if st.size.0 == 0 || st.size.1 == 0 {
            return Ok(());
        }
        let scale = st.scale();
        let rebuild = st.gfx.as_ref().is_none_or(|g| !Rc::ptr_eq(&g.gpu, gpu));
        if rebuild {
            st.gfx = None;
            st.gfx = Some(Gfx {
                gpu: gpu.clone(),
                tree: WindowTree::new(gpu, self.hwnd())?,
                panes: HashMap::new(),
                attached: HashSet::new(),
                fonts: Fonts::new(&gpu.dwrite, scale)?,
            });
        }
        let gfx = st.gfx.as_mut().expect("gfx just ensured");
        if gfx.fonts.scale != scale {
            gfx.fonts = Fonts::new(&gpu.dwrite, scale)?;
        }

        let palette = st.theme.palette();
        let (w, h) = st.size;
        let strip_h = st.chrome.height();
        let titles: Vec<String> = st.tabs.iter().map(|t| t.title.clone()).collect();

        if strip_h > 0.0 {
            let view = ChromeView {
                layout: &st.chrome,
                titles: &titles,
                selected: st.selected,
                hover: st.hover,
                pressed: st.pressed,
                active: st.active,
                maximized: st.maximized,
                palette: &palette,
            };
            gfx.tree.chrome.draw(gpu, w, strip_h as u32, |dc| paint::chrome(dc, &gpu.d2d_factory, &gfx.fonts, &view))?;
        } else {
            gfx.tree.chrome.clear()?;
        }

        let content = Rect::new(0.0, strip_h, w as f32, (h as f32 - strip_h).max(0.0));
        let gap = scale.px(PANE_GAP_DIP);
        let placement = st.tabs[st.selected].tree.place(Rect::new(0.0, 0.0, content.w, content.h), gap);
        gfx.tree.content.set_bounds(content)?;
        gfx.tree.content.draw(gpu, content.w as u32, content.h as u32, |dc| {
            paint::content(dc, (content.w, content.h), &placement.dividers, &palette)
        })?;

        // Keep a layer for every live pane (phase 2: each owns a renderer surface that must
        // survive tab switches); attach only the selected tab's panes.
        let live: HashSet<PaneId> = st.tabs.iter().flat_map(|t| t.tree.panes()).collect();
        let visible: HashSet<PaneId> = placement.panes.iter().map(|(id, _)| *id).collect();
        let dead: Vec<PaneId> = gfx.panes.keys().filter(|id| !live.contains(id)).copied().collect();
        for id in dead {
            if let Some(layer) = gfx.panes.remove(&id)
                && gfx.attached.remove(&id)
            {
                gfx.tree.remove_pane(&layer);
            }
        }
        let hidden: Vec<PaneId> = gfx.attached.iter().filter(|id| !visible.contains(id)).copied().collect();
        for id in hidden {
            gfx.attached.remove(&id);
            if let Some(layer) = gfx.panes.get(&id) {
                gfx.tree.remove_pane(layer);
            }
        }

        let focused = st.tabs[st.selected].tree.focused();
        for (id, rect) in &placement.panes {
            if !gfx.panes.contains_key(id) {
                gfx.panes.insert(*id, Layer::new(gpu)?);
            }
            let layer = gfx.panes.get_mut(id).expect("inserted above");
            if gfx.attached.insert(*id) {
                gfx.tree.add_pane(layer)?;
            }
            layer.set_bounds(*rect)?;
            let mut lines = st.notes.get(id).cloned().unwrap_or_default();
            if *id == focused && !st.preedit.text.is_empty() {
                lines.push(format!("IME composing: {}", st.preedit.text));
            }
            let view = PaneView {
                size: (rect.w, rect.h),
                focused: *id == focused && placement.panes.len() > 1,
                title: &format!("Pane {id}"),
                lines: &lines,
                palette: &palette,
            };
            let fonts = &gfx.fonts;
            layer.draw(gpu, rect.w as u32, rect.h as u32, |dc| paint::pane_placeholder(dc, fonts, &view))?;
        }
        drop(guard);
        gpu.commit();
        Ok(())
    }

    /// The system theme changed (or the device was lost): drop GPU state and repaint.
    pub fn reset_graphics(&self) {
        self.state.borrow_mut().gfx = None;
        self.invalidate();
    }

    // ---- actions ---------------------------------------------------------------------------

    /// Selected tab and its focused pane; IME composition belongs to this target.
    fn focus_target(&self) -> (usize, PaneId) {
        let st = self.state.borrow();
        (st.selected, st.tabs.get(st.selected).map_or(0, |t| t.tree.focused()))
    }

    /// Abandon an in-progress IME composition when keyboard focus moved to another pane.
    fn focus_changed_from(&self, before: (usize, PaneId)) {
        if self.focus_target() == before {
            return;
        }
        let composing = !std::mem::take(&mut self.state.borrow_mut().preedit).text.is_empty();
        if composing {
            ime::cancel(self.hwnd());
        }
    }

    fn perform(&self, action: Action) {
        let before = self.focus_target();
        self.perform_inner(action);
        self.focus_changed_from(before);
    }

    fn perform_inner(&self, action: Action) {
        let mut close_window = false;
        let mut title_changed = false;
        {
            let mut guard = self.state.borrow_mut();
            let st = &mut *guard;
            match action {
                Action::NewTab => {
                    let pane = self.app.next_pane_id();
                    st.notes.insert(pane, welcome_lines());
                    st.tabs.push(Tab { tree: SplitTree::new(pane), title: "Terminal".into() });
                    st.selected = st.tabs.len() - 1;
                    title_changed = true;
                }
                Action::NewWindow => {
                    drop(guard);
                    if let Err(err) = self.app.open_window() {
                        log!("failed to open window: {err}");
                    }
                    return;
                }
                Action::ClosePane => {
                    let pane = st.tab().tree.focused();
                    st.notes.remove(&pane);
                    if !st.tab_mut().tree.remove(pane) {
                        close_window = close_tab(st, st.selected);
                        title_changed = true;
                    }
                }
                Action::NextTab => {
                    st.selected = (st.selected + 1) % st.tabs.len();
                    title_changed = true;
                }
                Action::PrevTab => {
                    st.selected = (st.selected + st.tabs.len() - 1) % st.tabs.len();
                    title_changed = true;
                }
                Action::SelectTab(i) => {
                    if i < st.tabs.len() {
                        st.selected = i;
                        title_changed = true;
                    }
                }
                Action::Split(axis) => split(st, axis, self.app.next_pane_id()),
                Action::SplitAuto => {
                    let focused = st.tab().tree.focused();
                    let placement = st.tab().tree.place(st.content_rect(), st.gap());
                    let rect = placement.panes.iter().find(|(id, _)| *id == focused).map(|(_, r)| *r);
                    let axis = match rect {
                        Some(r) if r.h > r.w => Axis::Column,
                        _ => Axis::Row,
                    };
                    split(st, axis, self.app.next_pane_id());
                }
                Action::FocusPane(dir) => {
                    let (area, gap) = (st.content_rect(), st.gap());
                    if let Some(next) = st.tab().tree.neighbor(dir, area, gap) {
                        st.tab_mut().tree.set_focused(next);
                    }
                }
                Action::Copy => {
                    let text = st.notes.get(&st.tab().tree.focused()).map(|l| l.join("\r\n")).unwrap_or_default();
                    drop(guard);
                    if let Err(err) = clipboard::set_text(self.hwnd(), &text) {
                        log!("copy failed: {err}");
                    }
                    self.invalidate();
                    return;
                }
                Action::Paste => {
                    drop(guard);
                    let text = clipboard::get_text(self.hwnd());
                    let mut st = self.state.borrow_mut();
                    let line = match text {
                        Some(t) => format!("paste: {} chars: {}", t.chars().count(), first_line(&t)),
                        None => "paste: clipboard has no text".into(),
                    };
                    st.note_focused(line);
                    drop(st);
                    self.invalidate();
                    return;
                }
                Action::ToggleFullscreen => {
                    drop(guard);
                    self.toggle_fullscreen();
                    return;
                }
            }
            st.relayout(self.kind);
        }
        if close_window {
            // SAFETY: asynchronous close of our own window.
            let _ = unsafe { PostMessageW(Some(self.hwnd()), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            return;
        }
        if title_changed {
            self.update_title();
        }
        self.invalidate();
    }

    fn toggle_fullscreen(&self) {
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
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
                    );
                }
                None => {
                    let style = WINDOW_STYLE(GetWindowLongPtrW(hwnd, GWL_STYLE) as u32);
                    let mut placement = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                    let _ = GetWindowPlacement(hwnd, &mut placement);
                    let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                    if !GetMonitorInfoW(monitor, &mut info).as_bool() {
                        return;
                    }
                    self.state.borrow_mut().fullscreen = Some(Fullscreen { style, placement });
                    SetWindowLongPtrW(hwnd, GWL_STYLE, ((style & !WS_OVERLAPPEDWINDOW) | WS_POPUP).0 as isize);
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
        let mut st = self.state.borrow_mut();
        st.relayout(self.kind);
        drop(st);
        self.invalidate();
    }

    /// Quake window: show docked at the top of the monitor under the pointer, or hide.
    pub fn toggle_dropdown(&self) {
        let hwnd = self.hwnd();
        // SAFETY: visibility/position changes on our own window; no borrow held.
        unsafe {
            if IsWindowVisible(hwnd).as_bool() && GetForegroundWindow() == hwnd {
                let _ = ShowWindow(hwnd, SW_HIDE);
                return;
            }
            let mut cursor = POINT::default();
            let _ = GetCursorPos(&mut cursor);
            let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            if !GetMonitorInfoW(monitor, &mut info).as_bool() {
                return;
            }
            let work = info.rcWork;
            let height = ((work.bottom - work.top) as f32 * QUAKE_HEIGHT_FRACTION) as i32;
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                work.left,
                work.top,
                work.right - work.left,
                height,
                SWP_SHOWWINDOW | SWP_FRAMECHANGED,
            );
            let _ = SetForegroundWindow(hwnd);
        }
    }

    // ---- input -----------------------------------------------------------------------------

    fn on_key(&self, ev: KeyEvent) {
        if let Some(action) = keys::default_binding(&ev) {
            self.perform(action);
            return;
        }
        // Phase 2: hand to the focused pane's Session (key encoder in kukka-core).
        let mut st = self.state.borrow_mut();
        st.note_focused(format!("key {} text={:?}{}", keys::describe(&ev), ev.text, if ev.repeat { " (repeat)" } else { "" }));
        drop(st);
        self.invalidate();
    }

    fn on_text(&self, text: &str) {
        let mut st = self.state.borrow_mut();
        st.note_focused(format!("text {text:?}"));
        drop(st);
        self.invalidate();
    }

    fn on_drop(&self, dropped: Dropped) {
        let text = match dropped {
            Dropped::Paths(paths) => paths_as_text(&paths),
            Dropped::Text(text) => text,
        };
        let mut st = self.state.borrow_mut();
        st.note_focused(format!("drop: {}", first_line(&text)));
        drop(st);
        self.invalidate();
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
        let flag = if nonclient { &mut st.tracking_nc } else { &mut st.tracking_client };
        if *flag {
            return;
        }
        *flag = true;
        drop(st);
        let mut tme = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: if nonclient { TME_LEAVE | TME_NONCLIENT } else { TME_LEAVE },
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

    fn on_lbutton_down(&self, lp: LPARAM) {
        let before = self.focus_target();
        let (x, y) = Self::client_point(lp);
        let mut st = self.state.borrow_mut();
        let hit = st.chrome.hit(x, y);
        match hit {
            ChromeHit::Tab(i) => {
                // WinUI selects on press, not release.
                st.selected = i;
                st.pressed = hit;
                st.relayout(self.kind);
            }
            ChromeHit::TabClose(_) | ChromeHit::NewTab => st.pressed = hit,
            ChromeHit::None => {
                if let Some(pane) = st.pane_at(x, y) {
                    st.tab_mut().tree.set_focused(pane);
                }
            }
            ChromeHit::Caption | ChromeHit::Button(_) => {}
        }
        drop(st);
        // SAFETY: capture for our own window so the release is seen even off-window.
        unsafe { SetCapture(self.hwnd()) };
        self.focus_changed_from(before);
        self.update_title();
        self.invalidate();
    }

    fn on_lbutton_up(&self, lp: LPARAM) {
        // SAFETY: releasing our own capture.
        let _ = unsafe { ReleaseCapture() };
        let (x, y) = Self::client_point(lp);
        let (pressed, hit) = {
            let mut st = self.state.borrow_mut();
            let pressed = std::mem::take(&mut st.pressed);
            (pressed, st.chrome.hit(x, y))
        };
        match (pressed, hit) {
            (ChromeHit::TabClose(a), ChromeHit::TabClose(b)) if a == b => self.close_tab(a),
            (ChromeHit::NewTab, ChromeHit::NewTab) => self.perform(Action::NewTab),
            _ => self.invalidate(),
        }
    }

    fn close_tab(&self, index: usize) {
        let close_window = {
            let mut st = self.state.borrow_mut();
            let close = close_tab(&mut st, index);
            st.relayout(self.kind);
            close
        };
        if close_window {
            // SAFETY: asynchronous close of our own window.
            let _ = unsafe { PostMessageW(Some(self.hwnd()), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        } else {
            self.update_title();
            self.invalidate();
        }
    }

    fn on_wheel(&self, wp: WPARAM, horizontal: bool) {
        let delta = wparam_hiword_signed(wp);
        let mut st = self.state.borrow_mut();
        let amount = if horizontal { st.wheel.horizontal(delta) } else { st.wheel.vertical(delta) };
        if amount != 0 {
            // Phase 2: Session scrollback / mouse reporting.
            st.note_focused(format!("{} {amount:+}", if horizontal { "hscroll" } else { "scroll" }));
            drop(st);
            self.invalidate();
        }
    }

    fn refresh_theme(&self) {
        let theme = Theme::system();
        let changed = {
            let mut st = self.state.borrow_mut();
            let changed = st.theme != theme;
            st.theme = theme;
            changed
        };
        if changed {
            frame::apply_dwm(self.hwnd(), theme.dark, self.kind == WindowKind::Normal);
            self.invalidate();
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
                if fullscreen || self.kind == WindowKind::Quake {
                    return None;
                }
                // SAFETY: zoom state query; lp is the system's NCCALCSIZE_PARAMS.
                let maximized = unsafe { IsZoomed(hwnd) }.as_bool();
                Some(unsafe { frame::nc_calc_size(hwnd, wp, lp, maximized, dpi) })
            }
            WM_NCHITTEST => {
                let st = self.state.borrow();
                let params = frame::HitParams {
                    chrome: &st.chrome,
                    maximized: st.maximized,
                    fullscreen: st.fullscreen.is_some(),
                    dpi: st.dpi,
                    docked: self.kind == WindowKind::Quake,
                };
                // Cloned so the borrow is not held across DefWindowProc.
                let chrome = params.chrome.clone();
                let params = frame::HitParams { chrome: &chrome, ..params };
                drop(st);
                Some(frame::nc_hit_test(hwnd, wp, lp, params))
            }
            WM_NCMOUSEMOVE => {
                self.track_mouse(true);
                let hover = frame::button_for_hit(wp.0 as u32).map_or(ChromeHit::None, ChromeHit::Button);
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
                                let cmd = if IsZoomed(hwnd).as_bool() { SW_RESTORE } else { SW_MAXIMIZE };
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
                self.invalidate();
                // lParam -1 keeps DefWindowProc from repainting a classic non-client frame.
                // SAFETY: forwarding with the documented sentinel.
                Some(unsafe { DefWindowProcW(hwnd, msg, wp, LPARAM(-1)) })
            }
            WM_ACTIVATE => {
                if self.kind == WindowKind::Quake && loword(wp.0) as u32 == WA_INACTIVE {
                    // SAFETY: hide our own window.
                    let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
                }
                None
            }
            WM_MOUSEMOVE => {
                self.track_mouse(false);
                let (x, y) = Self::client_point(lp);
                let hit = self.state.borrow().chrome.hit(x, y);
                let hover = match hit {
                    ChromeHit::Tab(_) | ChromeHit::TabClose(_) | ChromeHit::NewTab => hit,
                    _ => ChromeHit::None,
                };
                self.set_hover(hover);
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                self.state.borrow_mut().tracking_client = false;
                if !matches!(self.state.borrow().hover, ChromeHit::Button(_)) {
                    self.set_hover(ChromeHit::None);
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                self.on_lbutton_down(lp);
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                self.on_lbutton_up(lp);
                Some(LRESULT(0))
            }
            WM_MBUTTONUP => {
                // Middle click closes a tab, as in browsers and Windows Terminal.
                let (x, y) = Self::client_point(lp);
                let hit = self.state.borrow().chrome.hit(x, y);
                if let ChromeHit::Tab(i) | ChromeHit::TabClose(i) = hit {
                    self.close_tab(i);
                }
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                self.on_wheel(wp, false);
                Some(LRESULT(0))
            }
            WM_MOUSEHWHEEL => {
                self.on_wheel(wp, true);
                Some(LRESULT(0))
            }
            WM_SETCURSOR if loword(lp.0 as usize) as u32 == HTCLIENT => {
                let mut pt = POINT::default();
                // SAFETY: cursor queries for our own window.
                unsafe {
                    let _ = GetCursorPos(&mut pt);
                    let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt);
                }
                let on_chrome = self.state.borrow().chrome.hit(pt.x as f32, pt.y as f32) != ChromeHit::None;
                let cursor = if on_chrome { IDC_ARROW } else { IDC_IBEAM };
                // SAFETY: loading a system cursor.
                unsafe {
                    if let Ok(c) = LoadCursorW(None, cursor) {
                        SetCursor(Some(c));
                    }
                }
                Some(LRESULT(1))
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let (mods, _) = input::mods_now();
                let vk = wp.0 as u16;
                // Alt+F4 closes, Alt+Space opens the system menu: leave both to Windows.
                if msg == WM_SYSKEYDOWN && mods.alt && (vk == VK_F4.0 || vk == VK_SPACE.0) {
                    return None;
                }
                match input::key_down(hwnd, wp, lp) {
                    KeyDown::Event(ev) => self.on_key(ev),
                    KeyDown::Dead => {}
                    KeyDown::Ignore if msg == WM_SYSKEYDOWN => {}
                    KeyDown::Ignore => return None,
                }
                Some(LRESULT(0))
            }
            // Swallowed so a lone Alt or F10 never enters menu mode (a terminal needs both).
            WM_SYSKEYUP | WM_KEYUP => Some(LRESULT(0)),
            WM_CHAR | WM_SYSCHAR => {
                let (mods, _) = input::mods_now();
                if msg == WM_SYSCHAR && mods.alt && wp.0 == ' ' as usize {
                    return None;
                }
                let c = self.state.borrow_mut().chars.push(wp.0 as u16);
                if let Some(c) = c {
                    self.on_text(c.encode_utf8(&mut [0; 4]));
                }
                Some(LRESULT(0))
            }
            WM_DEADCHAR | WM_SYSDEADCHAR => Some(LRESULT(0)),
            WM_UNICHAR => {
                if wp.0 as u32 == UNICODE_NOCHAR {
                    return Some(LRESULT(1));
                }
                if let Some(c) = char::from_u32(wp.0 as u32).filter(|c| !c.is_control()) {
                    self.on_text(c.encode_utf8(&mut [0; 4]));
                }
                Some(LRESULT(0))
            }
            WM_IME_SETCONTEXT => {
                // SAFETY: forwarding with the composition-window flag cleared.
                Some(unsafe { DefWindowProcW(hwnd, msg, wp, ime::set_context_lparam(lp)) })
            }
            WM_IME_STARTCOMPOSITION => {
                let rect = self.state.borrow().cursor_rect();
                ime::set_cursor_rect(hwnd, rect);
                Some(LRESULT(0))
            }
            WM_IME_COMPOSITION => {
                for item in ime::composition(hwnd, lp) {
                    match item {
                        Composition::Commit(text) => self.on_text(&text),
                        Composition::Preedit(p) => self.state.borrow_mut().preedit = p,
                    }
                }
                let rect = self.state.borrow().cursor_rect();
                ime::set_cursor_rect(hwnd, rect);
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_IME_ENDCOMPOSITION => {
                self.state.borrow_mut().preedit = Preedit::default();
                self.invalidate();
                None
            }
            WM_SIZE => {
                let (w, h) = (loword(lp.0 as usize) as u32, hiword(lp.0 as usize) as u32);
                {
                    let mut st = self.state.borrow_mut();
                    st.size = (w, h);
                    st.maximized = wp.0 as u32 == SIZE_MAXIMIZED;
                    st.relayout(self.kind);
                }
                // Draw synchronously so live resizing never shows stale content.
                if wp.0 as u32 != SIZE_MINIMIZED {
                    self.render();
                }
                Some(LRESULT(0))
            }
            WM_DPICHANGED => {
                {
                    let mut st = self.state.borrow_mut();
                    st.dpi = u32::from(hiword(wp.0));
                    st.relayout(self.kind);
                }
                // SAFETY: lParam is the suggested RECT supplied by the system.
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
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_GETMINMAXINFO => {
                let s = self.state.borrow().scale();
                // SAFETY: lParam is the system's MINMAXINFO.
                let info = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
                info.ptMinTrackSize = POINT { x: s.px(MIN_SIZE_DIP.0) as i32, y: s.px(MIN_SIZE_DIP.1) as i32 };
                Some(LRESULT(0))
            }
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_PAINT => {
                // SAFETY: validating our own window; there is no GDI surface to paint.
                let _ = unsafe { ValidateRect(Some(hwnd), None) };
                self.render();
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
                self.state.borrow_mut().wheel.reset();
                self.invalidate();
                None
            }
            WM_CLOSE if self.kind == WindowKind::Quake => {
                // SAFETY: hide our own window; the dropdown lives as long as the app.
                let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
                Some(LRESULT(0))
            }
            WM_DESTROY => {
                if self.drop_target.borrow_mut().take().is_some() {
                    // SAFETY: revoking the registration made in `register_drop_target`.
                    let _ = unsafe { RevokeDragDrop(hwnd) };
                }
                self.state.borrow_mut().gfx = None;
                self.app.window_destroyed(self);
                None
            }
            _ => None,
        }
    }
}

fn split(st: &mut State, axis: Axis, new_pane: PaneId) {
    let focused = st.tab().tree.focused();
    st.notes.insert(new_pane, welcome_lines());
    st.tab_mut().tree.split(focused, axis, new_pane);
}

/// Returns true when that was the last tab (the window should close).
fn close_tab(st: &mut State, index: usize) -> bool {
    if index >= st.tabs.len() {
        return false;
    }
    let tab = st.tabs.remove(index);
    for pane in tab.tree.panes() {
        st.notes.remove(&pane);
    }
    if st.tabs.is_empty() {
        return true;
    }
    if st.selected >= index && st.selected > 0 {
        st.selected -= 1;
    }
    false
}

fn welcome_lines() -> Vec<String> {
    vec![
        "Terminal core not wired yet (phase 2). Input events are echoed here.".into(),
        "Ctrl+Shift+T tab, Ctrl+Shift+W close, Ctrl+Tab next, Alt+Shift+D split".into(),
        "Alt+Arrows focus, Ctrl+Shift+C/V clipboard, F11 fullscreen, Win+Alt+` dropdown".into(),
    ]
}

fn first_line(s: &str) -> String {
    let line = s.lines().next().unwrap_or("");
    let mut out: String = line.chars().take(60).collect();
    if line.chars().count() > 60 || s.lines().nth(1).is_some() {
        out.push_str(" ...");
    }
    out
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
        window.handle(msg, wp, lp).unwrap_or_else(|| DefWindowProcW(hwnd, msg, wp, lp))
    }
}
