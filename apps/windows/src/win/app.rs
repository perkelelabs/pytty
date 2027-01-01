//! Process-level state: the `pytty_core::Workspace`, window classes, the shared GPU device,
//! the window list, frame pacing, the global hotkey and the UI-thread message loop.
//!
//! A message-only window (`HWND_MESSAGE`) receives the core's notifications (posted from any
//! thread by the notifier) and the global hotkey. Panes are drawn by the render thread
//! (`render.rs`), which the notifier wakes directly.
//! Workspace events are applied here and routed to the native windows, which mirror the
//! core's windows, tabs and splits.

use std::cell::{Cell, RefCell, RefMut};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::Arc;

use pytty_core::config::{ProblemBanner, ProblemFix};
use pytty_core::shell_quote::QuotedPaste;
use pytty_core::{
    ClipboardTarget, ConfigError, Event, FileToSend, NotificationId, Notify, PaneId, PasteOutcome,
    WindowId, Workspace, WorkspaceEvent,
};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::HBRUSH;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey};
use windows::Win32::UI::Shell::{ITaskbarList3, ShellExecuteW, TaskbarList};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DispatchMessageW,
    GWLP_USERDATA, GetForegroundWindow, GetMessageW, GetWindowLongPtrW, HWND_MESSAGE, IDC_ARROW,
    IDOK, IsDialogMessageW, KillTimer, LoadCursorW, LoadIconW, MB_DEFBUTTON2, MB_ICONERROR,
    MB_ICONWARNING, MB_OK, MB_OKCANCEL, MSG, MessageBoxW, PostMessageW, PostQuitMessage,
    RegisterClassExW, SW_SHOWNORMAL, SetTimer, SetWindowLongPtrW, TranslateMessage,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_HOTKEY, WM_NCCREATE, WM_TIMER, WNDCLASSEXW,
};
use windows::core::{PCWSTR, Result, w};

use super::clipboard::{self, Content};
use super::compositor::Gpu;
use super::hotkey;
use super::notify::{self, Toaster};
use super::relaunch::{self, Failure, Started};
use super::render::RenderThread;
use super::settings::Settings;
use super::theme;
use super::util::{log, pcwstr, wide};
use super::window::{self, Window, WindowKind};
use crate::settings_model;

const MESSAGE_CLASS: PCWSTR = w!("PyTTYMessages");
/// Core notification: wParam 0 = workspace, 1 = pane (lParam = pane id).
const WM_APP_NOTIFY: u32 = WM_APP + 1;
/// Posted once the first window is up: offer to import Windows Terminal's settings.
const WM_APP_OFFER_IMPORT: u32 = WM_APP + 2;
/// The installed build of Relaunch to Update answered, or it did not start (`App::start_relaunch`).
const WM_APP_RELAUNCH: u32 = WM_APP + 3;
const HOTKEY_DROPDOWN: i32 = 1;
const TIMER_SMOKE_EXIT: usize = 1;
const TIMER_CLOSE_REQUESTS: usize = 2;
/// How long close requests are collected to go to the core together: "Close all windows"
/// in the taskbar sends one to each window.
const CLOSE_REQUESTS_MS: u32 = 100;
/// `PYTTY_SMOKE_EXIT_MS=<ms>`: start even without a GPU, log the first pane's screen and quit
/// after that many milliseconds (Wine and CI smoke runs).
const SMOKE_EXIT_ENV: &str = "PYTTY_SMOKE_EXIT_MS";
/// Resource id of the icon group embedded by build/main.rs.
const IDI_APP: u16 = 1;

pub struct App {
    hinstance: HINSTANCE,
    workspace: RefCell<Option<Workspace>>,
    gpu: RefCell<Option<Rc<Gpu>>>,
    /// Test mode (smoke exit or debug script): a GPU failure is not fatal and not retried.
    smoke: bool,
    gpu_failed: Cell<bool>,
    windows: RefCell<Vec<Weak<Window>>>,
    dropdown: RefCell<Option<Weak<Window>>>,
    /// The next `WindowOpened` belongs to the hotkey window.
    dropdown_pending: Cell<bool>,
    message_hwnd: Cell<HWND>,
    renderer: RenderThread,
    /// Where the next new window goes (tab dragged out of a window), screen pixels.
    next_window_at: Cell<Option<POINT>>,
    taskbar: RefCell<Option<ITaskbarList3>>,
    /// Self-test script for the first window (`PYTTY_DEBUG_SCRIPT`).
    debug_script: RefCell<Option<window::Script>>,
    exit_code: Cell<i32>,
    toaster: RefCell<Option<Toaster>>,
    /// The registered `hotkey.shortcut`, to re-register only when it changes.
    hotkey: RefCell<String>,
    /// Why `hotkey.shortcut` is not registered, for the Settings window.
    hotkey_problem: RefCell<Option<String>>,
    settings: RefCell<Option<Rc<Settings>>>,
    /// Scripting server (`pytty-ipc`), polled on every notification.
    ipc: RefCell<Option<pytty_ipc::Server>>,
    /// The web page of `[web]` (docs/web.md).
    web: RefCell<pytty_web::Web>,
    /// Windows asked to close in the last `CLOSE_REQUESTS_MS` (`request_close`).
    closing: RefCell<Vec<WindowId>>,
    /// The config problem banner of each window (`ProblemBanner::of` the config problems),
    /// until the config has none.
    config_banner: RefCell<Option<ProblemBanner>>,
    /// The core's `activity_revision` after the last `pump`: an open activity list reads its
    /// rows again when it changes.
    activity_revision: Cell<u64>,
    /// The same for the core's `servers_revision` and an open server list.
    servers_revision: Cell<u64>,
    /// The same for the core's `agent_panes_revision` and the sidebar: it also counts the
    /// changes of the spaces and the machines.
    sidebar_revision: Cell<u64>,
    /// A notice about a machine that does not answer shows.
    machine_notice: Cell<bool>,
    /// Relaunch to Update: the installed build starts on a thread, which puts its result here.
    /// `None`: no relaunch is on its way.
    relaunch: RefCell<Option<RelaunchResult>>,
}

type RelaunchResult = Arc<std::sync::Mutex<Option<std::result::Result<Started, Failure>>>>;

impl App {
    fn new(smoke: bool) -> Result<Rc<Self>> {
        // SAFETY: handle of our own executable.
        let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None)? }.into();
        let app = Rc::new(Self {
            hinstance,
            workspace: RefCell::new(None),
            gpu: RefCell::new(None),
            smoke,
            gpu_failed: Cell::new(false),
            windows: RefCell::new(Vec::new()),
            dropdown: RefCell::new(None),
            dropdown_pending: Cell::new(false),
            message_hwnd: Cell::new(HWND::default()),
            renderer: RenderThread::spawn(),
            next_window_at: Cell::new(None),
            taskbar: RefCell::new(None),
            debug_script: RefCell::new(window::Script::from_env()),
            exit_code: Cell::new(0),
            toaster: RefCell::new(None),
            hotkey: RefCell::new(String::new()),
            hotkey_problem: RefCell::new(None),
            settings: RefCell::new(None),
            ipc: RefCell::new(None),
            web: RefCell::new(pytty_web::Web::new(pytty_web::Options::default())),
            closing: RefCell::new(Vec::new()),
            config_banner: RefCell::new(None),
            activity_revision: Cell::new(0),
            servers_revision: Cell::new(0),
            sidebar_revision: Cell::new(0),
            machine_notice: Cell::new(false),
            relaunch: RefCell::new(None),
        });
        notify::register(hinstance);
        app.register_classes()?;
        app.create_message_window()?;
        app.load_workspace();
        app.register_hotkey();
        Ok(app)
    }

    fn load_workspace(&self) {
        let target = self.message_hwnd.get().0 as isize;
        let render = self.renderer.signal();
        let notifier: pytty_core::Notifier = Arc::new(move |what: Notify| {
            let (wp, lp) = match what {
                Notify::Workspace => (0, 0),
                Notify::Pane(pane) => {
                    // New output: the render thread picks it up via needs_render().
                    render.wake();
                    (1, pane.get() as isize)
                }
            };
            // SAFETY: posting to the UI thread's message window from any thread.
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(target as _)),
                    WM_APP_NOTIFY,
                    WPARAM(wp),
                    LPARAM(lp),
                )
            };
        });
        let (mut workspace, diagnostics) = Workspace::load(None, notifier);
        workspace.set_appearance(theme::system_appearance());
        // Before the restore in `run_app`. The machines also start to connect here.
        workspace.set_shows_spaces(true);
        workspace.set_shows_machines(true);
        workspace.set_opens_machine_ports(true);
        // Scripting: `pytty <command>` from any terminal talks to us over a named pipe.
        match pytty_ipc::Server::start(&mut workspace) {
            Ok(server) => *self.ipc.borrow_mut() = Some(server),
            Err(err) => log!("scripting server unavailable: {err}"),
        }
        workspace.watch_installed_build(pytty_version::VERSION);
        *self.workspace.borrow_mut() = Some(workspace);
        self.set_config_problems(&diagnostics);
    }

    /// The workspace if it is not borrowed right now (for messages that can arrive while a
    /// workspace call is on the stack, such as `WM_WINDOWPOSCHANGED` during window creation).
    pub fn try_ws(&self) -> Option<RefMut<'_, Workspace>> {
        RefMut::filter_map(self.workspace.try_borrow_mut().ok()?, |w| w.as_mut()).ok()
    }

    /// The workspace, borrowed briefly. Never hold it across Win32 calls that send messages.
    pub fn ws(&self) -> RefMut<'_, Workspace> {
        RefMut::map(self.workspace.borrow_mut(), |w| {
            w.as_mut().expect("workspace loaded at startup")
        })
    }

    pub fn hinstance(&self) -> HINSTANCE {
        self.hinstance
    }

    /// The shared device, created on first use and after device loss.
    pub fn gpu(&self) -> Result<Rc<Gpu>> {
        if let Some(gpu) = self.gpu.borrow().as_ref() {
            return Ok(gpu.clone());
        }
        if self.gpu_failed.get() {
            return Err(windows::core::Error::from_hresult(
                windows::Win32::Foundation::E_NOTIMPL,
            ));
        }
        match Gpu::new() {
            Ok(gpu) => {
                let gpu = Rc::new(gpu);
                *self.gpu.borrow_mut() = Some(gpu.clone());
                Ok(gpu)
            }
            Err(err) => {
                if self.smoke {
                    log!("smoke test: no GPU ({err}); continuing without rendering");
                    self.gpu_failed.set(true);
                }
                Err(err)
            }
        }
    }

    /// Drop the device; every window rebuilds its visual tree on the next paint.
    pub fn device_lost(&self) {
        log!("graphics device lost; recreating");
        *self.gpu.borrow_mut() = None;
        for window in self.live_windows() {
            window.reset_graphics();
        }
    }

    pub fn renderer(&self) -> &RenderThread {
        &self.renderer
    }

    /// Input or layout changed something visible: let the render thread look.
    pub fn wake_renderer(&self) {
        self.renderer.wake();
    }

    /// The Settings window (one per app): bring it forward or open it.
    pub fn open_settings(self: &Rc<Self>) {
        let existing = self.settings.borrow().clone();
        if let Some(settings) = existing {
            settings.bring_to_front();
            return;
        }
        match Settings::open(self, self.settings_dark()) {
            Ok(settings) => *self.settings.borrow_mut() = Some(settings),
            Err(err) => log!("settings window failed: {err}"),
        }
    }

    /// Opens the settings on the Profiles page ("Manage profiles…" of the profile menus).
    pub fn open_profiles(self: &Rc<Self>) {
        self.open_settings();
        let settings = self.settings.borrow().clone();
        if let Some(settings) = settings {
            settings.show_profiles();
        }
    }

    pub fn settings_closed(&self) {
        *self.settings.borrow_mut() = None;
    }

    /// The Settings window follows the same appearance as the terminal chrome.
    pub fn settings_dark(&self) -> bool {
        theme::Theme::from_config(self.ws().config(), false).dark
    }

    pub fn settings_window(&self) -> Option<HWND> {
        self.settings_hwnd()
    }

    fn settings_hwnd(&self) -> Option<HWND> {
        self.settings.borrow().as_ref().map(|s| s.hwnd())
    }

    /// The `open_config` action (writes the template if the file is missing).
    /// "Import from Windows Terminal" over `owner`: the first-launch offer, or asked for from
    /// Settings or the `import_settings` action.
    pub fn import_windows_terminal(self: &Rc<Self>, owner: Option<HWND>, first_launch: bool) {
        super::import::run(self, owner.unwrap_or_default(), first_launch);
        self.pump();
    }

    pub fn open_config(self: &Rc<Self>) {
        let pane = {
            let ws = self.ws();
            ws.windows().into_iter().find_map(|w| ws.focused_pane(w))
        };
        match pane {
            Some(pane) => {
                let result = self.ws().perform_id("open_config", pane);
                if let Err(err) = result {
                    log!("open_config failed: {err}");
                }
                self.pump();
            }
            None => {
                let path = self.ws().config_path().map(std::path::Path::to_path_buf);
                if let Some(path) = path {
                    open_file(&path);
                }
            }
        }
    }

    /// Restore the last session's windows (`Workspace::restore_on_launch` applies
    /// `[restore]`); whether any came back. Debug-script runs always start fresh, except
    /// after a relaunch.
    fn restore_session(&self, relaunched: bool) -> bool {
        if !relaunched && std::env::var_os("PYTTY_DEBUG_SCRIPT").is_some() {
            return false;
        }
        let restored = self.ws().restore_on_launch();
        match restored {
            // A relaunch with only the hotkey window opens no other one.
            Ok(windows) => !windows.is_empty() || self.ws().waiting_hotkey_window().is_some(),
            Err(err) => {
                log!("session restore failed: {err}");
                false
            }
        }
    }

    /// Save the session for the next launch (on quit, after the last window closed, at
    /// logoff); `Workspace::save_on_quit` applies `[restore]`. With no window open, the
    /// core saves the last window that the user closed.
    pub fn save_session(&self) {
        if let Err(err) = self.ws().save_on_quit() {
            log!("saving the session failed: {err}");
        }
    }

    /// The core held a close because programs still run there (`window.confirm_close`):
    /// ask with a task dialog, then let the core close or keep them.
    fn confirm_close_request(
        self: &Rc<Self>,
        window: WindowId,
        id: pytty_core::workspace::CloseRequestId,
    ) {
        let Some(prompt) = self.ws().close_prompt(id) else {
            return;
        };
        let owner = self.window(window).map(|w| w.hwnd());
        let proceed = super::dialogs::confirm_close(owner, &prompt);
        self.ws().confirm_close(id, proceed);
        self.pump();
    }

    /// Relaunch to Update, after the question about running programs: starts the installed
    /// build on a thread. Nothing closes before it answers (`relaunch_answered`). A second
    /// request in this time does nothing.
    fn start_relaunch(&self) {
        if self.relaunch.borrow().is_some() {
            return;
        }
        let result = RelaunchResult::default();
        *self.relaunch.borrow_mut() = Some(result.clone());
        let target = self.message_hwnd.get().0 as isize;
        // The path of the start: there setup put the new build.
        let exe = std::env::current_exe();
        let run = {
            let result = result.clone();
            move || {
                let started = exe
                    .map_err(|err| Failure::Start("pytty.exe".into(), err))
                    .and_then(|exe| relaunch::start(&exe, relaunch::ANSWER_LIMIT));
                *lock(&result) = Some(started);
                post(target, WM_APP_RELAUNCH);
            }
        };
        let thread = std::thread::Builder::new()
            .name("pytty-relaunch".into())
            .spawn(run);
        if let Err(err) = thread {
            *lock(&result) = Some(Err(Failure::Start("pytty.exe".into(), err)));
            post(target, WM_APP_RELAUNCH);
        }
    }

    /// The installed build answered and waits for the end of this process: save the session and
    /// close. When it did not start, or the save fails, the windows stay and the user sees why.
    fn relaunch_answered(&self) {
        let Some(result) = self.relaunch.take() else {
            return;
        };
        let Some(started) = lock(&result).take() else {
            return;
        };
        let failure = match started {
            Ok(started) => match self.save_for_relaunch() {
                Ok(()) => {
                    log!("relaunch: the installed build takes over");
                    started.allow_foreground();
                    return self.quit(0);
                }
                Err(err) => {
                    started.stop();
                    Failure::Save(err)
                }
            },
            Err(failure) => failure,
        };
        self.ws().cancel_restart();
        let text = failure.text();
        log!("relaunch failed: {text}");
        // SAFETY: plain query.
        let front = self.window_by_hwnd(unsafe { GetForegroundWindow() });
        if let Some(window) = front.or_else(|| self.live_windows().into_iter().next()) {
            super::dialogs::notice(window.hwnd(), Failure::HEADING, &text, true);
        }
    }

    /// The installed build starts now: the button of the row does nothing.
    pub fn relaunching(&self) -> bool {
        self.relaunch.borrow().is_some()
    }

    fn save_for_relaunch(&self) -> std::io::Result<()> {
        let hotkey = self.dropdown.borrow().as_ref().and_then(Weak::upgrade);
        let shown = hotkey.is_some_and(|window| window.is_shown());
        let mut ws = self.ws();
        ws.set_hotkey_window_shown(shown);
        ws.save_for_restart()
    }

    /// Shows or removes the row of a newer installed build in each window, the hotkey window
    /// too, and the item of the window menu.
    fn update_notice_changed(&self) {
        let notice = self.ws().update_notice();
        for window in self.live_windows() {
            window.show_update_notice(notice.clone());
        }
    }

    /// "Dismiss" of that row, in each window.
    pub fn dismiss_update_notice(&self, never_again: bool) {
        self.ws().dismiss_update_notice(never_again);
        self.update_notice_changed();
    }

    pub fn take_debug_script(&self) -> Option<window::Script> {
        self.debug_script.borrow_mut().take()
    }

    /// Close every window and leave the message loop with `code`.
    pub fn quit(&self, code: i32) {
        self.exit_code.set(code);
        for window in self.live_windows() {
            window.destroy();
        }
        // SAFETY: ends our own message loop.
        unsafe { PostQuitMessage(code) };
    }

    pub fn take_next_window_position(&self) -> Option<POINT> {
        self.next_window_at.take()
    }

    pub fn set_next_window_position(&self, at: POINT) {
        self.next_window_at.set(Some(at));
    }

    /// Our window whose top-level HWND is `hwnd`.
    pub fn window_by_hwnd(&self, hwnd: HWND) -> Option<Rc<Window>> {
        self.live_windows().into_iter().find(|w| w.hwnd() == hwnd)
    }

    /// The config problem banner of each window; `None` without problems.
    pub fn config_banner(&self) -> Option<ProblemBanner> {
        self.config_banner.borrow().clone()
    }

    /// Log each config problem and show the banner of the problems of the workspace in each
    /// window (the hotkey window too); none removes the banners.
    fn set_config_problems(&self, problems: &[pytty_core::ConfigDiagnostic]) {
        for problem in problems {
            log!("config: {problem}");
        }
        let banner = ProblemBanner::of(&self.ws().config_problems());
        *self.config_banner.borrow_mut() = banner.clone();
        for window in self.live_windows() {
            window.show_config_banner(banner.clone());
        }
    }

    /// Applies `fix` of a config problem for a button in `owner`; asks first when the fix
    /// removes settings without a fault. `Ok(false)`: the user cancelled. `ConfigReloaded`
    /// updates the banner of each window and the Problems page of the settings.
    pub fn fix_config_problem(
        self: &Rc<Self>,
        owner: HWND,
        fix: &ProblemFix,
    ) -> std::result::Result<bool, ConfigError> {
        if let Some(confirm) = &fix.confirm
            && !super::dialogs::confirm_fix(Some(owner), confirm)
        {
            return Ok(false);
        }
        let result = self.ws().fix_config_problem(fix);
        self.pump();
        result.map(|()| true)
    }

    /// Opens the settings on the Problems page (the "Show Problems" button of the banner).
    pub fn show_problems(self: &Rc<Self>) {
        self.open_settings();
        let settings = self.settings.borrow().clone();
        if let Some(settings) = settings {
            settings.show_problems();
        }
    }

    pub fn live_windows(&self) -> Vec<Rc<Window>> {
        self.windows
            .borrow()
            .iter()
            .filter_map(Weak::upgrade)
            .collect()
    }

    fn window(&self, id: WindowId) -> Option<Rc<Window>> {
        self.live_windows().into_iter().find(|w| w.core_id() == id)
    }

    fn window_of_pane(&self, pane: PaneId) -> Option<Rc<Window>> {
        let id = self.ws().window_of(pane)?;
        self.window(id)
    }

    pub fn toggle_dropdown(self: &Rc<Self>) {
        let existing = self.dropdown.borrow().as_ref().and_then(Weak::upgrade);
        if let Some(window) = existing {
            window.toggle_dropdown();
            return;
        }
        if self.dropdown_pending.replace(true) {
            return;
        }
        let opened = self.ws().open_hotkey_window();
        if let Err(err) = opened {
            log!("failed to open dropdown window: {err}");
            self.dropdown_pending.set(false);
        }
        self.pump();
    }

    /// The user or the desktop asks to close window `id` (WM_CLOSE). The requests of a short
    /// time go to the core together: "Close all windows" in the taskbar asks every window,
    /// and the core takes that as a quit.
    pub fn request_close(&self, id: WindowId) {
        let mut closing = self.closing.borrow_mut();
        if closing.contains(&id) {
            return;
        }
        closing.push(id);
        if closing.len() == 1 {
            // SAFETY: a timer on our own message window.
            unsafe {
                SetTimer(
                    Some(self.message_hwnd.get()),
                    TIMER_CLOSE_REQUESTS,
                    CLOSE_REQUESTS_MS,
                    None,
                )
            };
        }
    }

    fn close_requested(self: &Rc<Self>) {
        // SAFETY: the timer of `request_close` on our own message window.
        let _ = unsafe { KillTimer(Some(self.message_hwnd.get()), TIMER_CLOSE_REQUESTS) };
        let windows = self.closing.take();
        let closed = self.ws().close_windows(&windows);
        if let Err(err) = closed {
            log!("closing windows failed: {err}");
        }
        self.pump();
    }

    pub fn window_destroyed(&self, window: &Window) {
        let hwnd = window.hwnd();
        self.windows
            .borrow_mut()
            .retain(|w| w.upgrade().is_some_and(|w| w.hwnd() != hwnd));
        // Closed natively (not through the core): tell the core so its sessions hang up.
        let id = window.core_id();
        let known = self.ws().windows().contains(&id);
        if known {
            self.ws().close_window(id);
        }
        let normal_left = self
            .live_windows()
            .iter()
            .any(|w| w.kind() == WindowKind::Normal && w.hwnd() != hwnd);
        if window.kind() == WindowKind::Normal && !normal_left {
            // The core closed the last window (close button, last tab): the app ends with
            // it. A quit saved before it destroyed the windows.
            if !known {
                self.save_session();
            }
            // SAFETY: ends our own message loop.
            unsafe { PostQuitMessage(0) };
        }
    }

    // ---- core notifications ------------------------------------------------------------

    /// Pane notifications only matter here for their session events (title, bell...);
    /// drawing happens on the render thread.
    fn on_notify(self: &Rc<Self>) {
        self.pump();
    }

    /// Apply everything the workspace queued.
    pub fn pump(self: &Rc<Self>) {
        // Scripting requests first: their workspace changes show up in this poll.
        let requests = match self.ipc.borrow().as_ref() {
            Some(ipc) => ipc.process(&mut self.ws()),
            None => Vec::new(),
        };
        for request in requests {
            self.app_request(request);
        }
        let events = self.web.borrow_mut().poll(&mut self.ws());
        let problem = self.web.borrow_mut().take_problem();
        if let Some(body) = problem {
            let title = "The web page is off".into();
            self.app_request(pytty_ipc::AppRequest::Notify { title, body });
        }
        for event in events {
            self.apply(event);
        }
        let revision = self.ws().activity_revision();
        if self.activity_revision.replace(revision) != revision {
            for window in self.live_windows() {
                window.activity_changed();
            }
        }
        let revision = self.ws().servers_revision();
        if self.servers_revision.replace(revision) != revision {
            for window in self.live_windows() {
                window.servers_changed();
            }
        }
        let revision = self.ws().agent_panes_revision();
        if self.sidebar_revision.replace(revision) != revision {
            for window in self.live_windows() {
                window.sidebar_changed();
            }
        }
    }

    /// An action asked for platform UI.
    fn show_ui(self: &Rc<Self>, window: WindowId, ui: pytty_core::workspace::AppUi) {
        use super::palette::Mode;
        use pytty_core::workspace::AppUi;
        let mode = match ui {
            AppUi::Preferences => return self.open_settings(),
            AppUi::ToggleHotkeyWindow => return self.toggle_dropdown(),
            AppUi::ConfirmClose(id) => return self.confirm_close_request(window, id),
            AppUi::BroadcastChooser(pane) => {
                if let Some(window) = self.window(window) {
                    window.show_broadcast_chooser(pane);
                }
                return;
            }
            AppUi::RenameSpace(space) => {
                if let Some(window) = self.window(window) {
                    window.rename_space(space);
                }
                return;
            }
            AppUi::InsertPath(pane) => {
                if let Some(window) = self.window(window) {
                    window.show_insert_path(pane);
                }
                return;
            }
            AppUi::CommandPalette => Mode::Commands,
            AppUi::Shortcuts => Mode::Shortcuts,
            AppUi::ShortcutsOverlay => {
                if let Some(window) = self.window(window) {
                    window.show_shortcuts_overlay();
                }
                return;
            }
            AppUi::FindGlobally => Mode::FindGlobally,
            AppUi::Activity => Mode::Activity,
            AppUi::ImportSettings => {
                let owner = self.window(window).map(|w| w.hwnd());
                return self.import_windows_terminal(owner, false);
            }
            other => return log!("{other:?} is not implemented on Windows yet"),
        };
        if let Some(window) = self.window(window) {
            window.show_palette(mode);
        }
    }

    /// What a script asked of the app itself (not of the workspace).
    fn app_request(self: &Rc<Self>, request: pytty_ipc::AppRequest) {
        match request {
            pytty_ipc::AppRequest::ToggleHotkeyWindow => self.toggle_dropdown(),
            pytty_ipc::AppRequest::Notify { title, body } => {
                let target = self.live_windows().into_iter().next();
                let Some(window) = target else { return };
                let pane = self.ws().focused_pane(window.core_id());
                let Some(pane) = pane else { return };
                let tag = format!("pane-{}", pane.get());
                if let Err(err) = self.toast(&title, &body, window.hwnd(), pane, &tag) {
                    log!("toast failed: {err}");
                    window.request_attention();
                }
            }
        }
    }

    fn apply(self: &Rc<Self>, event: WorkspaceEvent) {
        match event {
            WorkspaceEvent::WindowOpened(id) => self.open_native_window(id),
            WorkspaceEvent::WindowClosed(id) => {
                log!("window {} closed by the core", id.get());
                if let Some(window) = self.window(id) {
                    window.destroy();
                }
            }
            WorkspaceEvent::LayoutChanged(id) => {
                if let Some(window) = self.window(id) {
                    window.layout_changed();
                }
            }
            WorkspaceEvent::Pane { pane, event } => self.pane_event(pane, event),
            WorkspaceEvent::CopyToClipboard {
                text,
                target: ClipboardTarget::Standard,
            } => {
                if let Err(err) = clipboard::set_text(self.message_hwnd.get(), &text) {
                    log!("copy failed: {err}");
                }
            }
            // Windows has no primary selection: Shift+Insert (`paste_selection`) pastes the
            // clipboard, as in other Windows programs.
            WorkspaceEvent::PasteRequested { pane, .. } => {
                match clipboard::get_content(self.message_hwnd.get()) {
                    Some(Content::Files(paths)) => self.paste_files(pane, paths),
                    Some(Content::Text(text)) => self.paste(pane, &text),
                    Some(Content::Image(data)) => {
                        let name = "image.png".to_owned();
                        self.ws()
                            .send_files(pane, vec![FileToSend::Data { name, data }]);
                    }
                    None => {}
                }
            }
            WorkspaceEvent::CopyToClipboard { .. } => {}
            WorkspaceEvent::PasteEscapedRequested { pane } => {
                if let Some(text) = clipboard::get_text(self.message_hwnd.get()) {
                    let outcome = self.ws().paste_escaped(pane, &text);
                    self.paste_quoted(pane, outcome);
                }
            }
            WorkspaceEvent::FilesReady {
                pane,
                text,
                confirm,
            } => self.paste_confirmed(pane, &text, confirm),
            WorkspaceEvent::FilesFailed { pane, error } => {
                log!("sending a file failed: {error}");
                if let Some(window) = self.window_of_pane(pane) {
                    super::dialogs::notice(window.hwnd(), "Cannot send the file", &error, true);
                }
            }
            WorkspaceEvent::InsertPathReady { pane } => {
                if let Some(window) = self.window_of_pane(pane) {
                    window.insert_path_ready(pane);
                }
            }
            WorkspaceEvent::UpdateInstalled => self.update_notice_changed(),
            WorkspaceEvent::PrefixPending {
                window, pending, ..
            } => {
                if let Some(window) = self.window(window) {
                    let first = self.ws().pending_sequence_label().filter(|_| pending);
                    window.show_key_sequence(first);
                }
            }
            // The sidebar does not show the selection of navigation mode yet. The mode would
            // take the keys from the terminal with nothing on screen, so it ends at once.
            WorkspaceEvent::SidebarNavigation(_) => self.ws().end_sidebar_navigation(),
            WorkspaceEvent::MachineUnreachable { window, machine } => {
                self.machine_unreachable(window, &machine);
            }
            // Only the web page moves a tab to another machine here, and it tells the user.
            WorkspaceEvent::TabMove { .. } => {}
            WorkspaceEvent::ShowFind { pane } => {
                if let Some(window) = self.window_of_pane(pane) {
                    window.show_find(pane);
                }
            }
            WorkspaceEvent::ToggleComposer { pane } => {
                if let Some(window) = self.window_of_pane(pane) {
                    window.toggle_composer(pane);
                }
            }
            WorkspaceEvent::SearchUpdated { pane, status } => {
                if let Some(window) = self.window_of_pane(pane) {
                    window.find_status(pane, &status);
                }
                // Find in All Panes spans windows: whichever has the palette open refreshes.
                for window in self.live_windows() {
                    window.palette_results_changed();
                }
            }
            WorkspaceEvent::FontSizeChanged { window, .. } => {
                if let Some(window) = self.window(window) {
                    window.font_changed();
                }
            }
            WorkspaceEvent::Ui { window, ui } => self.show_ui(window, ui),
            WorkspaceEvent::ActivateWindow(id) => {
                if let Some(window) = self.window(id) {
                    window.activate();
                } else if self.ws().waiting_hotkey_window() == Some(id) {
                    // The hotkey window of a relaunch, before its first show.
                    self.toggle_dropdown();
                }
            }
            WorkspaceEvent::ToggleFullscreen(id) => {
                if let Some(window) = self.window(id) {
                    window.toggle_fullscreen();
                }
            }
            WorkspaceEvent::OpenConfig(path) => open_file(&path),
            WorkspaceEvent::ConfigReloaded { warnings } => {
                self.set_config_problems(&warnings);
                self.register_hotkey();
                for window in self.live_windows() {
                    window.config_changed();
                }
                let settings = self.settings.borrow().clone();
                if let Some(settings) = settings {
                    settings.set_dark(self.settings_dark());
                    settings.config_reloaded();
                }
            }
            // The previous config stays in effect; the banner says what is wrong with the file.
            WorkspaceEvent::ConfigFailed(problem) => {
                self.set_config_problems(std::slice::from_ref(&problem));
                let settings = self.settings.borrow().clone();
                if let Some(settings) = settings {
                    settings.config_failed(&problem.to_string());
                }
            }
            // The core already asked (`AppUi::ConfirmClose`) when programs were running.
            WorkspaceEvent::Quit if self.ws().restarting() => self.start_relaunch(),
            WorkspaceEvent::Quit => {
                self.save_session();
                self.quit(0);
            }
            WorkspaceEvent::PaneAppearanceChanged { pane } => {
                if let Some(window) = self.window_of_pane(pane) {
                    window.pane_appearance_changed(pane);
                }
            }
            WorkspaceEvent::WithdrawNotifications(ids) => remove_toasts(&ids),
        }
    }

    /// A new terminal could not start on `machine`. One notice at a time: each press of New
    /// Tab sends the event again.
    fn machine_unreachable(&self, window: WindowId, machine: &str) {
        let window_id = window;
        if super::util::capturing_logs() {
            // A debug script: nobody is there to close a dialog.
            return log!("machine does not answer");
        }
        let Some(window) = self.window(window) else {
            return;
        };
        if self.machine_notice.replace(true) {
            return;
        }
        let error = self
            .ws()
            .machines(window_id)
            .into_iter()
            .find(|row| row.machine.as_deref() == Some(machine) || row.name == machine)
            .and_then(|row| row.error);
        let detail = match error {
            Some(err) => format!(
                "{err}\n\nNo terminal opened. pytty tries to connect again until the machine answers."
            ),
            None => "No terminal opened. pytty tries to connect again until the machine answers."
                .to_owned(),
        };
        super::dialogs::notice(
            window.hwnd(),
            &format!("{machine} does not answer"),
            &detail,
            false,
        );
        self.machine_notice.set(false);
    }

    fn open_native_window(self: &Rc<Self>, id: WindowId) {
        if self.window(id).is_some() {
            return;
        }
        let kind = if self.dropdown_pending.replace(false) {
            WindowKind::Quake
        } else {
            WindowKind::Normal
        };
        match Window::create(self, kind, id) {
            Ok(window) => {
                self.windows.borrow_mut().push(Rc::downgrade(&window));
                if kind == WindowKind::Quake {
                    *self.dropdown.borrow_mut() = Some(Rc::downgrade(&window));
                    self.ws().set_hotkey_window(id);
                    window.toggle_dropdown();
                }
            }
            Err(err) => {
                log!("failed to create window: {err}");
                self.ws().close_window(id);
            }
        }
    }

    fn pane_event(&self, pane: PaneId, event: Event) {
        let window = self.window_of_pane(pane);
        match event {
            Event::TitleChanged(_) | Event::CwdChanged(_) => {
                if let Some(window) = window {
                    window.layout_changed();
                }
            }
            Event::Bell => {
                if super::util::capturing_logs() {
                    log!("pane {} rang the bell", pane.get());
                }
                if let Some(window) = window {
                    let cfg = self.ws().config().notifications.clone();
                    window.bell(cfg.bell, cfg.bell_attention);
                }
            }
            Event::Notification { title, body } => {
                let Some(window) = window else { return };
                let cfg = self.ws().config().notifications.clone();
                if !cfg.desktop || (cfg.only_when_unfocused && self.ws().pane_in_view(pane)) {
                    return;
                }
                // The core removes the toast when the pane comes into view (ADR 0002).
                let Some(id) = self.ws().register_notification(pane) else {
                    return;
                };
                let tag = toast_tag(id);
                if let Err(err) = self.toast(&title, &body, window.hwnd(), pane, &tag) {
                    log!("toast failed ({err}); flashing the taskbar instead");
                    window.request_attention();
                }
            }
            Event::Progress(progress) => {
                if let Some(window) = window {
                    self.set_progress(window.hwnd(), progress);
                }
            }
            Event::ChildExited(status) => log!("pane {} exited: {status:?}", pane.get()),
            // Shell integration, logged for debug scripts (`expectlog`).
            Event::Semantic(mark) if super::util::capturing_logs() => {
                log!("pane {} mark {mark:?}", pane.get())
            }
            Event::CommandFinished {
                exit_code,
                duration,
                command_line,
            } if super::util::capturing_logs() => {
                log!(
                    "pane {} command finished: exit {exit_code:?} after {duration:?}: {command_line:?}",
                    pane.get()
                );
            }
            Event::OpenUrl(url) => shell_open(&url, None),
            Event::Download { name, data } => {
                let owner = window.as_ref().map(|w| w.hwnd());
                match super::download::ask_save_path(owner, &name) {
                    Ok(Some(path)) => {
                        if let Err(err) = std::fs::write(&path, &data) {
                            log!("saving {} failed: {err}", path.display());
                        }
                    }
                    Ok(None) => {}
                    Err(err) => log!("save dialog failed: {err}"),
                }
            }
            Event::OpenFile { path, .. } => shell_open(&path.display().to_string(), None),
            Event::ShowInFileManager { path, directory } => super::explorer::show(path, directory),
            Event::ProgramFailed { program, error } => {
                let owner = window.map(|w| w.hwnd()).unwrap_or_default();
                let heading = format!("Cannot start {program}");
                super::dialogs::notice(owner, &heading, &error, true);
            }
            Event::ClipboardReadRequest { target, confirm } => {
                self.clipboard_read(pane, target, confirm)
            }
            Event::StatusChanged(status) => {
                if let Some(window) = window {
                    // OSC 9;4 / OSC 7501 progress on the taskbar button; the tab shows a dot.
                    if let Some(progress) = status.progress {
                        self.set_progress(window.hwnd(), progress);
                    } else if let Some(record) = status.attention() {
                        self.set_progress(window.hwnd(), record_progress(record));
                    } else {
                        self.set_progress(window.hwnd(), pytty_core::Progress::Remove);
                    }
                    window.pane_status_changed(pane, status);
                }
            }
            // `clipboard.osc52_write` is applied by the core (refused writes never arrive).
            Event::ClipboardWrite {
                target: ClipboardTarget::Standard,
                text,
            } => {
                if let Err(err) = clipboard::set_text(self.message_hwnd.get(), &text) {
                    log!("OSC 52 clipboard write failed: {err}");
                }
            }
            _ => {}
        }
    }

    /// OSC 52 read: ask first when the policy says so (`clipboard.osc52_read = "ask"`).
    fn clipboard_read(&self, pane: PaneId, target: ClipboardTarget, confirm: bool) {
        let Some(session) = self.ws().session_handle(pane) else {
            return;
        };
        if target != ClipboardTarget::Standard {
            // Windows has no primary selection.
            session.answer_clipboard_read(target, None);
            return;
        }
        if confirm {
            let owner = self.window_of_pane(pane).map(|w| w.hwnd());
            if !super::dialogs::allow_clipboard_read(owner) {
                session.answer_clipboard_read(target, None);
                return;
            }
        }
        let text = clipboard::get_text(self.message_hwnd.get());
        session.answer_clipboard_read(target, Some(text.as_deref().unwrap_or("")));
    }

    fn toast(&self, title: &str, body: &str, hwnd: HWND, pane: PaneId, tag: &str) -> Result<()> {
        if self.toaster.borrow().is_none() {
            *self.toaster.borrow_mut() = Some(Toaster::new()?);
        }
        let toaster = self.toaster.borrow();
        toaster
            .as_ref()
            .expect("created above")
            .show(title, body, hwnd, pane.get(), tag)
    }

    /// Paste with the core's safety check; risky text asks first.
    pub fn paste(&self, pane: PaneId, text: &str) {
        self.paste_confirmed(pane, text, false);
    }

    /// Like `paste`; with `confirm` always asks first, saying why (dropped paths the core
    /// flags).
    pub fn paste_confirmed(&self, pane: PaneId, text: &str, dropped: bool) {
        let outcome = if dropped {
            Ok(PasteOutcome::NeedsConfirmation)
        } else {
            self.ws().paste(pane, text)
        };
        match outcome {
            Ok(PasteOutcome::Pasted) => {}
            Ok(PasteOutcome::NeedsConfirmation) => {
                let owner = self.window_of_pane(pane).map(|w| w.hwnd());
                let why = if dropped {
                    pytty_core::shell_quote::WARNING
                } else {
                    "The text you are pasting contains line breaks or control characters and could run commands."
                };
                let preview = pytty_core::shell_quote::preview(text);
                let message = wide(&format!("{why}\n\n{preview}\n\nPaste anyway?"));
                // SAFETY: modal message box; no borrows are held.
                let answer = unsafe {
                    MessageBoxW(
                        owner,
                        pcwstr(&message),
                        w!("pytty"),
                        MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2,
                    )
                };
                if answer == IDOK
                    && let Err(err) = self.ws().paste_unchecked(pane, text)
                {
                    log!("paste failed: {err}");
                }
            }
            Err(err) => log!("paste failed: {err}"),
        }
    }

    /// Pastes the paths of `paths`, quoted for the shell. For a pane on another machine the
    /// core copies the files there first, and `FilesReady` has their paths.
    pub fn paste_files(&self, pane: PaneId, paths: Vec<PathBuf>) {
        let files = paths.iter().cloned().map(FileToSend::Path).collect();
        if self.ws().send_files(pane, files) {
            return;
        }
        // A name that is not valid Unicode would reach the shell as another name.
        let paths: Vec<&str> = paths.iter().filter_map(|p| p.to_str()).collect();
        if !paths.is_empty() {
            let dropped = self.ws().dropped_paths(pane, paths);
            self.paste_confirmed(pane, &dropped.text, dropped.confirm);
        }
    }

    /// What `paste_escaped` or `insert_path_commit` did: a quoted text that needs a
    /// confirmation asks as dropped paths do, then goes to `paste_unchecked`.
    pub fn paste_quoted(&self, pane: PaneId, outcome: pytty_core::session::Result<QuotedPaste>) {
        match outcome {
            Ok(QuotedPaste::Pasted) => {}
            Ok(QuotedPaste::NeedsConfirmation(quoted)) => self.paste_confirmed(pane, &quoted, true),
            Err(err) => log!("paste failed: {err}"),
        }
    }

    /// OSC 9;4 progress on the taskbar button.
    fn set_progress(&self, hwnd: HWND, progress: pytty_core::Progress) {
        use pytty_core::Progress;
        use windows::Win32::UI::Shell::{
            TBPF_ERROR, TBPF_INDETERMINATE, TBPF_NOPROGRESS, TBPF_NORMAL, TBPF_PAUSED,
        };
        if self.taskbar.borrow().is_none() {
            // SAFETY: in-proc COM activation on the STA UI thread.
            let created: Result<ITaskbarList3> =
                unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER) };
            match created.and_then(|t| unsafe { t.HrInit() }.map(|()| t)) {
                Ok(taskbar) => *self.taskbar.borrow_mut() = Some(taskbar),
                Err(err) => {
                    log!("taskbar progress unavailable: {err}");
                    return;
                }
            }
        }
        let taskbar = self.taskbar.borrow();
        let Some(taskbar) = taskbar.as_ref() else {
            return;
        };
        let (state, value) = match progress {
            Progress::Remove => (TBPF_NOPROGRESS, None),
            Progress::Set(v) => (TBPF_NORMAL, Some(v)),
            Progress::Error(v) => (TBPF_ERROR, v.or(Some(100))),
            Progress::Indeterminate => (TBPF_INDETERMINATE, None),
            Progress::Paused(v) => (TBPF_PAUSED, v.or(Some(100))),
        };
        // SAFETY: calls on a live taskbar object for our own window.
        unsafe {
            let _ = taskbar.SetProgressState(hwnd, state);
            if let Some(v) = value {
                let _ = taskbar.SetProgressValue(hwnd, u64::from(v.min(100)), 100);
            }
        }
    }

    // ---- setup -------------------------------------------------------------------------

    fn register_classes(&self) -> Result<()> {
        // SAFETY: registering classes for this module with static class names and valid procs.
        unsafe {
            let icon = LoadIconW(Some(self.hinstance), PCWSTR(IDI_APP as usize as *const u16)).ok();
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(window::wndproc),
                hInstance: self.hinstance,
                hIcon: icon.unwrap_or_default(),
                hIconSm: icon.unwrap_or_default(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                hbrBackground: HBRUSH::default(),
                lpszClassName: window::CLASS_NAME,
                ..Default::default()
            };
            if RegisterClassExW(&class) == 0 {
                return Err(windows::core::Error::from_thread());
            }
            let messages = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(message_wndproc),
                hInstance: self.hinstance,
                lpszClassName: MESSAGE_CLASS,
                ..Default::default()
            };
            if RegisterClassExW(&messages) == 0 {
                return Err(windows::core::Error::from_thread());
            }
            super::findbar::FindBar::register_class(self.hinstance)?;
            super::composer::ComposerBar::register_class(self.hinstance)?;
            Settings::register_classes(self.hinstance)?;
            super::palette::Palette::register_class(self.hinstance)?;
            super::shortcuts_overlay::ShortcutsOverlay::register_class(self.hinstance)?;
        }
        Ok(())
    }

    fn create_message_window(self: &Rc<Self>) -> Result<()> {
        // The App outlives the message loop (it lives on `run`'s stack), so a plain borrowed
        // pointer in GWLP_USERDATA is sound; it is cleared before the App is dropped.
        let ptr = Rc::as_ptr(self);
        // SAFETY: message-only window of our registered class.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                MESSAGE_CLASS,
                PCWSTR::null(),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(self.hinstance),
                Some(ptr.cast()),
            )?
        };
        self.message_hwnd.set(hwnd);
        Ok(())
    }

    /// (Re-)register `hotkey.shortcut` as the global dropdown hotkey; empty turns it off.
    fn register_hotkey(&self) {
        let shortcut = self.ws().config().hotkey.shortcut.clone();
        if *self.hotkey.borrow() == shortcut {
            return;
        }
        let hwnd = self.message_hwnd.get();
        // SAFETY: (un)registering a hotkey on our own message window.
        let _ = unsafe { UnregisterHotKey(Some(hwnd), HOTKEY_DROPDOWN) };
        *self.hotkey.borrow_mut() = shortcut.clone();
        *self.hotkey_problem.borrow_mut() = None;
        if shortcut.trim().is_empty() {
            return;
        }
        let label = settings_model::hotkey_label(&shortcut);
        let Some((mods, vk)) = hotkey::to_win32(&shortcut) else {
            log!("hotkey.shortcut `{shortcut}` has no key on this keyboard layout");
            *self.hotkey_problem.borrow_mut() = Some(format!(
                "The hotkey {label} has no key on this keyboard layout. Record another one."
            ));
            return;
        };
        // SAFETY: as above.
        if let Err(err) =
            unsafe { RegisterHotKey(Some(hwnd), HOTKEY_DROPDOWN, mods | MOD_NOREPEAT, vk) }
        {
            log!("global hotkey `{shortcut}` unavailable (another app owns it?): {err}");
            *self.hotkey_problem.borrow_mut() = Some(format!(
                "The hotkey {label} does not work: another app uses it. Record another one."
            ));
        }
    }

    /// Why the hotkey does not work, if it does not: the Settings window shows it.
    pub fn hotkey_problem(&self) -> Option<String> {
        self.hotkey_problem.borrow().clone()
    }

    fn smoke_report(&self) {
        let ws = self.ws();
        for id in ws.windows() {
            let Some(pane) = ws.focused_pane(id) else {
                continue;
            };
            let Some(session) = ws.session(pane) else {
                continue;
            };
            let mut frame = pytty_core::Frame::default();
            match session.fill_frame(&mut frame) {
                Ok(_) => {
                    let lines: Vec<String> = frame
                        .rows
                        .iter()
                        .map(|row| {
                            row.cells
                                .iter()
                                .map(|c| {
                                    if c.text.is_empty() {
                                        " "
                                    } else {
                                        c.text.as_str()
                                    }
                                })
                                .collect::<String>()
                        })
                        .map(|line| line.trim_end().to_owned())
                        .filter(|line| !line.is_empty())
                        .take(8)
                        .collect();
                    log!(
                        "smoke test: pane {} ({}x{}, pid {}): {:?}",
                        pane.get(),
                        frame.cols,
                        frame.rows.len(),
                        session.child_pid(),
                        lines
                    );
                }
                Err(err) => log!("smoke test: fill_frame failed: {err}"),
            }
        }
    }

    fn shutdown(&self) {
        // No toast stays for a pane that is gone.
        let toasts = self.ws().take_notifications();
        remove_toasts(&toasts);
        // The dropdown window outlives the last normal window; destroy it so its drop target
        // is revoked before OLE shuts down.
        for window in self.live_windows() {
            window.destroy();
        }
        let hwnd = self.message_hwnd.get();
        // SAFETY: tearing down our own registrations before the App is dropped.
        unsafe {
            let _ = UnregisterHotKey(Some(hwnd), HOTKEY_DROPDOWN);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        }
        *self.taskbar.borrow_mut() = None;
        // Dropping the workspace hangs up every session.
        *self.workspace.borrow_mut() = None;
    }
}

/// The tag of a pane's toast: one tag for each notification, so a second toast of a pane
/// does not replace the first.
fn toast_tag(id: NotificationId) -> String {
    format!("pane-notification-{}", id.get())
}

/// Take pane toasts away from the notification center: their pane came into view or
/// closed, or pytty quits.
fn remove_toasts(ids: &[NotificationId]) {
    for &id in ids {
        if let Err(err) = notify::remove(&toast_tag(id)) {
            log!("removing a toast failed: {err}");
        }
    }
}

pub(super) fn open_file(path: &std::path::Path) {
    // No association for .toml is common: fall back to Notepad.
    shell_open(&path.display().to_string(), Some("notepad.exe"));
}

/// Open a URL or file with its registered handler (`ShellExecute` "open"); with `fallback`,
/// open it with that program when nothing is registered.
fn shell_open(target: &str, fallback: Option<&str>) {
    let file = wide(target);
    // SAFETY: shell activation with NUL-terminated strings. Values <= 32 are errors.
    unsafe {
        let result = ShellExecuteW(
            None,
            w!("open"),
            pcwstr(&file),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
        if result.0 as usize > 32 {
            return;
        }
        match fallback {
            Some(program) => {
                let program = wide(program);
                ShellExecuteW(
                    None,
                    w!("open"),
                    pcwstr(&program),
                    pcwstr(&file),
                    PCWSTR::null(),
                    SW_SHOWNORMAL,
                );
            }
            None => log!("nothing opens `{target}`"),
        }
    }
}

/// A program record's progress for the taskbar button.
fn record_progress(record: &pytty_core::ProgramRecord) -> pytty_core::Progress {
    use pytty_core::{ProgramState, Progress};
    match record.state {
        ProgramState::Working => record
            .progress
            .map_or(Progress::Indeterminate, Progress::Set),
        ProgramState::Blocked => Progress::Paused(record.progress),
        ProgramState::Error => Progress::Error(record.progress),
        ProgramState::Done | ProgramState::Idle | ProgramState::Clear => Progress::Remove,
    }
}

unsafe extern "system" fn message_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: GWLP_USERDATA is either 0 or the App pointer installed at WM_NCCREATE, which
    // stays valid until `App::shutdown` clears it.
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lp.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const App;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        Rc::increment_strong_count(ptr);
        let app = Rc::from_raw(ptr);
        match msg {
            WM_APP_NOTIFY => app.on_notify(),
            WM_APP_OFFER_IMPORT => {
                let owner = app
                    .live_windows()
                    .into_iter()
                    .find(|w| w.kind() == WindowKind::Normal)
                    .map(|w| w.hwnd());
                app.import_windows_terminal(owner, true);
            }
            WM_APP_RELAUNCH => app.relaunch_answered(),
            WM_HOTKEY if wp.0 as i32 == HOTKEY_DROPDOWN => app.toggle_dropdown(),
            WM_TIMER if wp.0 == TIMER_CLOSE_REQUESTS => app.close_requested(),
            WM_TIMER if wp.0 == TIMER_SMOKE_EXIT => {
                app.smoke_report();
                log!("smoke test: exiting");
                PostQuitMessage(0);
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        LRESULT(0)
    }
}

/// Runs the app and returns its exit code; the error is a user-facing message.
pub fn run(launch: crate::launch::Launch) -> std::result::Result<i32, String> {
    run_app(launch).map_err(|err| err.message())
}

fn run_app(launch: crate::launch::Launch) -> Result<i32> {
    crate::old_versions::leave_install_folder();
    let relaunched = launch.relaunched_from.is_some();
    if let Some(old) = launch.relaunched_from {
        // Before the first thread, and before the scripting pipe, the session and the hotkey,
        // which the two processes share.
        window::take_second_script();
        if std::env::var_os("PYTTY_DEBUG_SCRIPT").is_some() {
            super::util::capture_logs();
        }
        if !relaunch::wait_for_old(old, relaunch::END_LIMIT, relaunch::ask_to_wait) {
            return Ok(1);
        }
    }
    crate::old_versions::remove();
    // SAFETY: process/thread initialisation before any window exists.
    unsafe {
        // Normally already set by the manifest (then this fails harmlessly).
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // STA + OLE: required for drag and drop, the clipboard helpers and WinRT UISettings.
        OleInitialize(None)?;
    }
    let smoke_exit_ms = std::env::var(SMOKE_EXIT_ENV)
        .ok()
        .and_then(|v| v.parse::<u32>().ok());
    // Test runs (smoke exit or a debug script) keep going without a GPU and log instead.
    let scripted = std::env::var_os("PYTTY_DEBUG_SCRIPT").is_some();
    if scripted {
        super::util::capture_logs();
    }
    let testing = smoke_exit_ms.is_some() || scripted;
    let app = App::new(testing)?;
    if testing {
        let _ = app.gpu();
    } else {
        // Fail fast with a message box if Direct3D/DirectComposition are unavailable.
        drop(app.gpu()?);
    }
    if let Some(ms) = smoke_exit_ms {
        // SAFETY: timer on our own message window.
        unsafe { SetTimer(Some(app.message_hwnd.get()), TIMER_SMOKE_EXIT, ms, None) };
    }
    // A hotkey window, or a window in the directory asked for ("Open PyTTY here"), else the
    // last session's windows (`[restore]`), else one new window.
    let opened = if launch.hotkey_window {
        app.toggle_dropdown();
        Ok(())
    } else if let Some(cwd) = launch.cwd {
        let options = pytty_core::workspace::SpawnOptions {
            cwd: Some(cwd),
            ..Default::default()
        };
        app.ws().open_window_with(None, &options).map(drop)
    } else if app.restore_session(relaunched) {
        Ok(())
    } else {
        app.ws().open_window(None).map(drop)
    };
    if let Err(err) = opened {
        // Not `Error::new`: it calls RoOriginateErrorW, which Wine does not implement.
        log!("could not start a shell: {err}");
        fatal(&format!("could not start a shell: {err}"));
        app.shutdown();
        return Ok(1);
    }
    app.pump();
    // After the other windows opened. A hotkey window that was hidden at the relaunch waits for
    // the hotkey.
    let hotkey_shows = app.ws().hotkey_was_shown();
    if hotkey_shows {
        app.toggle_dropdown();
    }
    if let Err(err) = app.ws().finish_startup() {
        log!("startup command: {err}");
    }
    // First launch with Windows Terminal installed: offer its settings once the window is up.
    if !testing && super::import::should_offer(app.ws().config_path()) {
        // SAFETY: posting to our own message window.
        let _ = unsafe {
            PostMessageW(
                Some(app.message_hwnd.get()),
                WM_APP_OFFER_IMPORT,
                WPARAM(0),
                LPARAM(0),
            )
        };
    }

    let mut msg = MSG::default();
    // SAFETY: standard message loop on the UI thread.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            // Tab / Enter / Esc navigation between the Settings window's controls.
            if let Some(settings) = app.settings_hwnd()
                && IsDialogMessageW(settings, &msg).as_bool()
            {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    let code = app.exit_code.get();
    app.shutdown();
    drop(app);
    // SAFETY: balances OleInitialize on this thread.
    unsafe { OleUninitialize() };
    Ok(code)
}

fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Posts a message without parameters to the message window `target`, from any thread.
fn post(target: isize, message: u32) {
    // SAFETY: a post to a window of the UI thread; after its end the post just fails.
    let _ = unsafe { PostMessageW(Some(HWND(target as _)), message, WPARAM(0), LPARAM(0)) };
}

pub fn fatal(message: &str) {
    log!("fatal: {message}");
    let text = wide(&format!("pytty could not start:\n\n{message}"));
    // SAFETY: modal message box with NUL-terminated strings.
    unsafe { MessageBoxW(None, pcwstr(&text), w!("pytty"), MB_OK | MB_ICONERROR) };
}
