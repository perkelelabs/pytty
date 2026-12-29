//! Draining `WorkspaceEvent`s into flat C structs.

use std::ffi::{CString, c_char, c_void};

use pytty_core::workspace::AppUi;
use pytty_core::{
    ClipboardTarget, Event, NotificationId, PaneId, ProgramState, Progress, TabMoveState, WindowId,
    WorkspaceEvent,
};

use crate::app::{PyTTYApp, app};
use crate::c_string;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PyTTYEventKind {
    /// Create the native window for `window`.
    WindowOpened,
    /// Close the native window for `window`.
    WindowClosed,
    /// Tabs, splits, ratios, zoom or focus of `window` changed: re-read its snapshot.
    LayoutChanged,
    /// `pane`'s title changed (`text`); the tab title may have too.
    TitleChanged,
    /// `pane`'s working directory (`text`, a path).
    CwdChanged,
    Bell,
    /// Desktop notification: `title`, `text` = body.
    Notification,
    /// `pane`'s program exited with `code` (-1: killed by a signal).
    ChildExited,
    /// OSC 9;4 progress of `pane`: `code` is a `PyTTYProgressState`, `index` the percent
    /// (0..=100, -1 when not given).
    Progress,
    /// Put `text` on the clipboard (`primary`: the selection clipboard, ignored on macOS).
    /// Also sent for OSC 52 writes from programs.
    CopyToClipboard,
    /// Read the clipboard and call `pytty_app_paste` for `pane`.
    PasteRequested,
    /// Show the find bar for `pane`.
    ShowFind,
    /// Search moved: `count` matches, `index` selected (-1: none).
    SearchUpdated,
    /// `window`'s font size is now `number` points: update its surfaces.
    FontSizeChanged,
    ToggleFullscreen,
    /// Open the config file at `text` in the user's editor.
    OpenConfig,
    /// The config was reloaded; `text` is one warning (sent once per warning, or once
    /// with NULL when there are none).
    ConfigReloaded,
    /// Startup config problem (`text`).
    ConfigWarning,
    /// The config failed to load (`text`); the old one stays in effect.
    ConfigFailed,
    Quit,
    /// `pane`'s profile (automatic switching) or badge changed: reload its font
    /// (`pytty_surface_reload_font`) and badge (`pytty_app_pane_badge`).
    PaneAppearanceChanged,
    /// Bring `window` to the front and give it keyboard focus (a search match there).
    ActivateWindow,
    /// `pytty toggle-hotkey-window` from the CLI.
    ToggleHotkeyWindow,
    /// `pytty notify`: show a desktop notification (`title`, `text` = body).
    AppNotification,
    /// Show a piece of app UI for `window`: `code` is a `PyTTYUi`.
    ShowUi,
    /// Open `text` (a URL) with the system's handler.
    OpenUrl,
    /// Open the file or folder `text` (`code` is 1 for a folder) with the system's default
    /// application. `count` is its line and `index` its column (0 / -1 when not given).
    OpenFile,
    /// What `pane`'s programs report changed (OSC 7501 / 21337 / 9;4): `code` is the
    /// `PyTTYProgramState` of the record that needs the user most, `title` its program,
    /// `text` its title or message, `index` its progress (-1: none).
    StatusChanged,
    /// A program asks to read the clipboard (OSC 52): ask the user when `code` is 1, then
    /// `pytty_app_answer_clipboard_read`.
    ClipboardRead,
    /// A program sent a file to save (OSC 1337 File, `inline=0`): `text` is its suggested
    /// name, `data` / `data_len` its bytes. Ask the user where to save it; never save
    /// silently.
    Download,
    /// Remove the desktop notification `count` (`pytty_app_register_notification`) from the
    /// desktop: its pane came into view or closed. One event for each notification.
    WithdrawNotification,
    /// Show `text` in the file manager: a folder (`code` is 1), or the folder of a file with
    /// the file selected. A link of `pane` was opened.
    ShowInFileManager,
    /// A program for `pane` (for a link, the editor) did not start: tell the user. `title` is
    /// the program, `text` the reason.
    ProgramFailed,
    /// Paste Escaped: read the clipboard and call `pytty_app_paste_escaped` for `pane`.
    PasteEscapedRequested,
    /// The folder that the Insert Path list of `pane` asked for is read: call
    /// `pytty_app_insert_path_items` again.
    InsertPathReady,
    /// A newer build of pytty is installed, or the notice changed: call
    /// `pytty_app_update_notice` and show its row in each terminal window, the hotkey window
    /// too, or hide the row when there is none. Comes again for each newer build, and when
    /// the installed build is not newer any more (`pytty_app_update_waits` changed).
    UpdateInstalled,
    /// A key sequence waits for its second key in `pane` (`code` is 1), or the wait ended
    /// (`code` is 0): show or hide the indicator of `window` (the pane can be gone when the
    /// wait ends), with the label of
    /// `pytty_app_pending_sequence_label`. While it waits (`pytty_app_prefix_pending`), send
    /// each key press to `pytty_app_key` before the input method and the menu bar.
    PrefixPending,
    /// Navigation mode of `window` started, ended or moved its selection
    /// (`navigate_sidebar`): read `pytty_app_sidebar_navigation` and
    /// `pytty_app_sidebar_shown` again. The mode needs a frontend that shows spaces
    /// (`pytty_app_set_shows_spaces`).
    SidebarNavigation,
    /// Toggle or focus the docked multi-line composer for `pane`.
    ToggleComposer,
    /// The files of `pytty_app_send_files` or `pytty_app_send_data` are where the program in
    /// `pane` can read them: paste `text`, their quoted paths. When `code` is 1, show it and
    /// ask first, as for `pytty_app_dropped_paths`.
    FilesReady,
    /// Files for `pane` could not be sent, and nothing was typed: tell the user. `text` is
    /// the reason.
    FilesFailed,
    /// A new terminal in `window` could not start, because the machine `text` does not
    /// answer: tell the user.
    MachineUnreachable,
    /// The move of a tab to another machine (`pytty_app_move_tab_to_machine`) in `window`.
    /// `title` is the title of the tab. `code` is 0 when it started and 1 when it is done, with
    /// the name of the machine in `text` and the space in `count` (0: not known yet). `code` is
    /// 2 when the tab stays, with the reason in `text`.
    TabMove,
}

/// The state a tab indicator shows (`StatusChanged`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PyTTYProgramState {
    /// Nothing reported.
    None,
    Idle,
    Working,
    Done,
    Blocked,
    Error,
    /// An agent pane where no program reports a state (`pytty_app_agents_list`): the pane is
    /// an agent pane through the name of its program or an OSC 21337 status. Events never
    /// carry it.
    Unknown,
}

/// The app UI a `SHOW_UI` event asks for.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PyTTYUi {
    /// The Settings window.
    Preferences,
    /// The list of keyboard shortcuts.
    Shortcuts,
    CommandPalette,
    /// A find field over every pane.
    FindGlobally,
    ToggleHotkeyWindow,
    /// Import settings from another terminal (iTerm2 on macOS).
    ImportSettings,
    /// Ask before closing: `count` is the request for `pytty_app_close_request` and
    /// `pytty_app_confirm_close`.
    ConfirmClose,
    /// A menu at `pane` of what `pytty_app_broadcast_choices` lists (the broadcast shortcut
    /// is held down); perform the pick on the pane.
    BroadcastChooser,
    /// The activity list: the palette popup over `pytty_app_activity_items`. While it shows,
    /// read it again when `pytty_app_activity_revision` changes.
    Activity,
    /// The Insert Path list at the cursor of `pane`: start it with
    /// `pytty_app_insert_path_start`, which can give the reason why there is no list.
    InsertPath,
    /// Something newer than this library knows.
    Other,
    /// A text field for the name of the space `count` (`rename_space`), with the name of
    /// now (`pytty_app_spaces`); answer with `pytty_app_rename_space`.
    RenameSpace,
    /// The multi-column keybindings reference overlay (`show_shortcuts_overlay`, `prefix+?`).
    ShortcutsOverlay,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PyTTYProgressState {
    /// No progress any more.
    Remove,
    Set,
    Error,
    Indeterminate,
    Paused,
}

/// One event. Strings are valid only during the callback.
#[repr(C)]
pub struct PyTTYEvent {
    pub kind: PyTTYEventKind,
    pub window: u64,
    pub pane: u64,
    pub text: *const c_char,
    /// Byte length of `text` (it may contain anything for clipboard writes).
    pub text_len: usize,
    pub title: *const c_char,
    pub primary: bool,
    pub number: f32,
    pub count: u64,
    pub index: i64,
    pub code: i32,
    /// Binary payload (`Download`), NULL otherwise.
    pub data: *const u8,
    pub data_len: usize,
}

pub type PyTTYEventCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, event: *const PyTTYEvent)>;

/// Drains everything that happened (layout, session events, clipboard, config reloads) and
/// calls `callback` for each. Call it on every notify with `pane` == 0 and after redrawing
/// a pane (session events ride on pane notifications).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `callback` is valid. The callback must not
/// free the app.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_poll_events(
    app: *mut PyTTYApp,
    callback: PyTTYEventCallback,
    userdata: *mut c_void,
) {
    let app = unsafe { self::app(app) };
    let Some(callback) = callback else { return };
    let emit = |e: &Builder| {
        let c = e.c();
        // SAFETY: guaranteed by the caller.
        unsafe { callback(userdata, &c) };
    };
    for warning in std::mem::take(&mut app.startup_warnings) {
        emit(&Builder::new(PyTTYEventKind::ConfigWarning).text(&warning));
    }
    // Scripting requests run first, so their effects arrive as events below.
    let requests = app
        .ipc
        .as_ref()
        .map(|ipc| ipc.process(&mut app.ws))
        .unwrap_or_default();
    for request in requests {
        match request {
            pytty_ipc::AppRequest::ToggleHotkeyWindow => {
                emit(&Builder::new(PyTTYEventKind::ToggleHotkeyWindow))
            }
            pytty_ipc::AppRequest::Notify { title, body } => {
                let mut e = Builder::new(PyTTYEventKind::AppNotification).text(&body);
                e.title = Some(c_string(&title));
                emit(&e);
            }
        }
    }
    let events = app.web.poll(&mut app.ws);
    if let Some(problem) = app.web.take_problem() {
        let mut e = Builder::new(PyTTYEventKind::AppNotification).text(&problem);
        e.title = Some(c_string("The web page is off"));
        emit(&e);
    }
    for event in events {
        let window_of = |pane: PaneId| app.ws.window_of(pane).map_or(0, WindowId::get);
        let builder = match event {
            WorkspaceEvent::WindowOpened(w) => Builder::new(PyTTYEventKind::WindowOpened).window(w),
            WorkspaceEvent::WindowClosed(w) => Builder::new(PyTTYEventKind::WindowClosed).window(w),
            WorkspaceEvent::LayoutChanged(w) => {
                Builder::new(PyTTYEventKind::LayoutChanged).window(w)
            }
            WorkspaceEvent::Pane { pane, event } => {
                let b = |kind| {
                    let mut b = Builder::new(kind);
                    b.pane = pane.get();
                    b.window = window_of(pane);
                    b
                };
                match event {
                    Event::TitleChanged(title) => b(PyTTYEventKind::TitleChanged).text(&title),
                    Event::CwdChanged(cwd) => {
                        b(PyTTYEventKind::CwdChanged).text(&cwd.path.to_string_lossy())
                    }
                    Event::Bell => b(PyTTYEventKind::Bell),
                    Event::Notification { title, body } => {
                        let mut e = b(PyTTYEventKind::Notification).text(&body);
                        e.title = Some(c_string(&title));
                        e
                    }
                    Event::ClipboardWrite { target, text } => {
                        let mut e = b(PyTTYEventKind::CopyToClipboard).text(&text);
                        e.primary = target == ClipboardTarget::Primary;
                        e
                    }
                    Event::OpenUrl(url) => b(PyTTYEventKind::OpenUrl).text(&url),
                    Event::OpenFile {
                        path,
                        line,
                        column,
                        directory,
                    } => {
                        let mut e = b(PyTTYEventKind::OpenFile).text(&path.to_string_lossy());
                        e.code = i32::from(directory);
                        e.count = u64::from(line.unwrap_or(0));
                        e.index = column.map_or(-1, i64::from);
                        e
                    }
                    Event::ShowInFileManager { path, directory } => {
                        let mut e =
                            b(PyTTYEventKind::ShowInFileManager).text(&path.to_string_lossy());
                        e.code = i32::from(directory);
                        e
                    }
                    Event::ProgramFailed { program, error } => {
                        log::error!("{program} did not start: {error}");
                        let mut e = b(PyTTYEventKind::ProgramFailed).text(&error);
                        e.title = Some(c_string(&program));
                        e
                    }
                    Event::StatusChanged(status) => {
                        let mut e = b(PyTTYEventKind::StatusChanged);
                        let record = status.attention();
                        e.code = record.map_or(PyTTYProgramState::None, |r| match r.state {
                            ProgramState::Working => PyTTYProgramState::Working,
                            ProgramState::Done => PyTTYProgramState::Done,
                            ProgramState::Blocked => PyTTYProgramState::Blocked,
                            ProgramState::Error => PyTTYProgramState::Error,
                            _ => PyTTYProgramState::Idle,
                        }) as i32;
                        if let Some(r) = record {
                            e.title = r.app.as_deref().map(c_string);
                            if let Some(text) = r.title.as_deref().or(r.msg.as_deref()) {
                                e = e.text(text);
                            }
                            e.index = r.progress.map_or(-1, i64::from);
                        } else if let Some(label) = status.label.as_deref() {
                            e = e.text(label);
                        }
                        e
                    }
                    Event::ClipboardReadRequest { target, confirm } => {
                        let mut e = b(PyTTYEventKind::ClipboardRead);
                        e.primary = target == ClipboardTarget::Primary;
                        e.code = i32::from(confirm);
                        e
                    }
                    Event::Download { name, data } => {
                        let mut e = b(PyTTYEventKind::Download).text(&name);
                        e.data = data;
                        e
                    }
                    Event::SearchUpdated(status) => {
                        let mut e = b(PyTTYEventKind::SearchUpdated);
                        e.count = status.total_matches as u64;
                        e.index = status.selected.map_or(-1, |i| i as i64);
                        e
                    }
                    Event::ChildExited(status) => {
                        let mut e = b(PyTTYEventKind::ChildExited);
                        e.code = status.code.unwrap_or(-1);
                        e
                    }
                    Event::Progress(progress) => {
                        let (state, percent) = match progress {
                            Progress::Remove => (PyTTYProgressState::Remove, None),
                            Progress::Set(p) => (PyTTYProgressState::Set, Some(p)),
                            Progress::Error(p) => (PyTTYProgressState::Error, p),
                            Progress::Indeterminate => (PyTTYProgressState::Indeterminate, None),
                            Progress::Paused(p) => (PyTTYProgressState::Paused, p),
                        };
                        let mut e = b(PyTTYEventKind::Progress);
                        e.code = state as i32;
                        e.index = percent.map_or(-1, i64::from);
                        e
                    }
                    // Shell-integration marks and OSC 1337 pass-through have no macOS UI yet.
                    _ => continue,
                }
            }
            WorkspaceEvent::CopyToClipboard { text, target } => {
                let mut e = Builder::new(PyTTYEventKind::CopyToClipboard).text(&text);
                e.primary = target == ClipboardTarget::Primary;
                e
            }
            WorkspaceEvent::PasteRequested { pane, target } => {
                let mut e = Builder::new(PyTTYEventKind::PasteRequested);
                e.pane = pane.get();
                e.primary = target == ClipboardTarget::Primary;
                e
            }
            WorkspaceEvent::PasteEscapedRequested { pane } => {
                let mut e = Builder::new(PyTTYEventKind::PasteEscapedRequested);
                e.pane = pane.get();
                e
            }
            WorkspaceEvent::ShowFind { pane } => {
                let mut e = Builder::new(PyTTYEventKind::ShowFind);
                e.pane = pane.get();
                e
            }
            WorkspaceEvent::ToggleComposer { pane } => {
                let mut e = Builder::new(PyTTYEventKind::ToggleComposer);
                e.pane = pane.get();
                e
            }
            WorkspaceEvent::SearchUpdated { pane, status } => {
                let mut e = Builder::new(PyTTYEventKind::SearchUpdated);
                e.pane = pane.get();
                e.count = status.total_matches as u64;
                e.index = status.selected.map_or(-1, |i| i as i64);
                e
            }
            WorkspaceEvent::FontSizeChanged { window, points } => {
                let mut e = Builder::new(PyTTYEventKind::FontSizeChanged).window(window);
                e.number = points;
                e
            }
            WorkspaceEvent::ToggleFullscreen(w) => {
                Builder::new(PyTTYEventKind::ToggleFullscreen).window(w)
            }
            WorkspaceEvent::OpenConfig(path) => {
                Builder::new(PyTTYEventKind::OpenConfig).text(&path.to_string_lossy())
            }
            WorkspaceEvent::ConfigReloaded { warnings } => {
                if warnings.is_empty() {
                    emit(&Builder::new(PyTTYEventKind::ConfigReloaded));
                }
                for warning in warnings {
                    emit(&Builder::new(PyTTYEventKind::ConfigReloaded).text(&warning.to_string()));
                }
                continue;
            }
            WorkspaceEvent::ConfigFailed(message) => {
                Builder::new(PyTTYEventKind::ConfigFailed).text(&message.to_string())
            }
            WorkspaceEvent::Quit => Builder::new(PyTTYEventKind::Quit),
            WorkspaceEvent::PaneAppearanceChanged { pane } => {
                let mut e = Builder::new(PyTTYEventKind::PaneAppearanceChanged);
                e.pane = pane.get();
                e.window = window_of(pane);
                e
            }
            WorkspaceEvent::Ui { window, ui } => {
                let mut e = Builder::new(PyTTYEventKind::ShowUi).window(window);
                e.code = match ui {
                    AppUi::Preferences => PyTTYUi::Preferences,
                    AppUi::Shortcuts => PyTTYUi::Shortcuts,
                    AppUi::ShortcutsOverlay => PyTTYUi::ShortcutsOverlay,
                    AppUi::CommandPalette => PyTTYUi::CommandPalette,
                    AppUi::FindGlobally => PyTTYUi::FindGlobally,
                    AppUi::ToggleHotkeyWindow => PyTTYUi::ToggleHotkeyWindow,
                    AppUi::ImportSettings => PyTTYUi::ImportSettings,
                    AppUi::ConfirmClose(id) => {
                        e.count = crate::features::register_close_request(
                            &mut app.close_requests,
                            &mut app.next_close_request,
                            id,
                        );
                        PyTTYUi::ConfirmClose
                    }
                    AppUi::BroadcastChooser(pane) => {
                        e.pane = pane.get();
                        PyTTYUi::BroadcastChooser
                    }
                    AppUi::Activity => PyTTYUi::Activity,
                    AppUi::InsertPath(pane) => {
                        e.pane = pane.get();
                        PyTTYUi::InsertPath
                    }
                    AppUi::RenameSpace(space) => {
                        e.count = space.get();
                        PyTTYUi::RenameSpace
                    }
                    _ => PyTTYUi::Other,
                } as i32;
                e
            }
            WorkspaceEvent::ActivateWindow(w) => {
                Builder::new(PyTTYEventKind::ActivateWindow).window(w)
            }
            WorkspaceEvent::WithdrawNotifications(ids) => {
                ids.into_iter().for_each(|id| emit(&withdraw(id)));
                continue;
            }
            WorkspaceEvent::InsertPathReady { pane } => {
                let mut e = Builder::new(PyTTYEventKind::InsertPathReady);
                e.pane = pane.get();
                e
            }
            WorkspaceEvent::FilesReady {
                pane,
                text,
                confirm,
            } => {
                let mut e = Builder::new(PyTTYEventKind::FilesReady).text(&text);
                e.pane = pane.get();
                e.code = i32::from(confirm);
                e
            }
            WorkspaceEvent::FilesFailed { pane, error } => {
                let mut e = Builder::new(PyTTYEventKind::FilesFailed).text(&error);
                e.pane = pane.get();
                e
            }
            WorkspaceEvent::UpdateInstalled => Builder::new(PyTTYEventKind::UpdateInstalled),
            WorkspaceEvent::PrefixPending {
                window,
                pane,
                pending,
            } => {
                let mut e = Builder::new(PyTTYEventKind::PrefixPending).window(window);
                e.pane = pane.get();
                e.code = i32::from(pending);
                e
            }
            WorkspaceEvent::MachineUnreachable { window, machine } => {
                Builder::new(PyTTYEventKind::MachineUnreachable)
                    .window(window)
                    .text(&machine)
            }
            WorkspaceEvent::TabMove {
                window,
                title,
                machine,
                state,
                ..
            } => {
                let mut e = Builder::new(PyTTYEventKind::TabMove).window(window);
                e.title = Some(c_string(&title));
                match state {
                    TabMoveState::Started => e.text(&machine),
                    TabMoveState::Done { space } => {
                        e.code = 1;
                        e.count = space.get();
                        e.text(&machine)
                    }
                    TabMoveState::Failed(reason) => {
                        e.code = 2;
                        e.text(&reason)
                    }
                }
            }
            WorkspaceEvent::SidebarNavigation(window) => {
                Builder::new(PyTTYEventKind::SidebarNavigation).window(window)
            }
        };
        emit(&builder);
    }
}

/// At quit: calls `callback` with a `WITHDRAW_NOTIFICATION` event for each desktop
/// notification that is still on the desktop. Remove them before the app ends.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_take_notifications(
    app: *mut PyTTYApp,
    callback: PyTTYEventCallback,
    userdata: *mut c_void,
) {
    let app = unsafe { self::app(app) };
    let Some(callback) = callback else { return };
    for id in app.ws.take_notifications() {
        // SAFETY: guaranteed by the caller.
        unsafe { callback(userdata, &withdraw(id).c()) };
    }
}

fn withdraw(id: NotificationId) -> Builder {
    let mut e = Builder::new(PyTTYEventKind::WithdrawNotification);
    e.count = id.get();
    e
}

/// Owns the strings of one event while the callback runs.
struct Builder {
    kind: PyTTYEventKind,
    window: u64,
    pane: u64,
    text: Option<CString>,
    text_len: usize,
    title: Option<CString>,
    primary: bool,
    number: f32,
    count: u64,
    index: i64,
    code: i32,
    data: Vec<u8>,
}

impl Builder {
    fn new(kind: PyTTYEventKind) -> Self {
        Self {
            kind,
            window: 0,
            pane: 0,
            text: None,
            text_len: 0,
            title: None,
            primary: false,
            number: 0.0,
            count: 0,
            index: -1,
            code: 0,
            data: Vec::new(),
        }
    }

    fn window(mut self, window: WindowId) -> Self {
        self.window = window.get();
        self
    }

    fn text(mut self, text: &str) -> Self {
        let c = c_string(text);
        self.text_len = c.as_bytes().len();
        self.text = Some(c);
        self
    }

    fn c(&self) -> PyTTYEvent {
        PyTTYEvent {
            kind: self.kind,
            window: self.window,
            pane: self.pane,
            text: self.text.as_ref().map_or(std::ptr::null(), |t| t.as_ptr()),
            text_len: self.text_len,
            title: self.title.as_ref().map_or(std::ptr::null(), |t| t.as_ptr()),
            primary: self.primary,
            number: self.number,
            count: self.count,
            index: self.index,
            code: self.code,
            data: if self.data.is_empty() {
                std::ptr::null()
            } else {
                self.data.as_ptr()
            },
            data_len: self.data.len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::c_void;

    fn string(s: *const c_char) -> String {
        if s.is_null() {
            return String::new();
        }
        unsafe { std::ffi::CStr::from_ptr(s) }
            .to_string_lossy()
            .into_owned()
    }

    unsafe extern "C" fn collect(userdata: *mut c_void, event: *const PyTTYEvent) {
        let out = unsafe { &mut *userdata.cast::<Vec<(PyTTYEventKind, String)>>() };
        let e = unsafe { &*event };
        let mut text = string(e.text);
        if e.kind == PyTTYEventKind::ProgramFailed {
            text = format!("{}: {text}", string(e.title));
        }
        out.push((e.kind, text));
    }

    /// The events of a click on a folder in a pane, with `rules` in the config: what asks the
    /// frontend for something about a link.
    fn click_on_a_folder(name: &str, rules: &str) -> (String, Vec<(PyTTYEventKind, String)>) {
        let dir = std::env::temp_dir().join(format!("pytty-ffi-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let config = format!(
            "[terminal]\ncommand = [\"/bin/sh\", \"-c\", \"echo {}; read x\"]\n{rules}",
            dir.display()
        );
        std::fs::write(&path, config).unwrap();
        let c_path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let window = unsafe { crate::pytty_app_open_window(app) };
        let pane = unsafe { crate::pytty_app_focused_pane(app, window) };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !unsafe { crate::pytty_app_open_link(app, pane, 0.0, 0.0) } {
            assert!(std::time::Instant::now() < deadline, "no link");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut events: Vec<(PyTTYEventKind, String)> = Vec::new();
        // The second poll has what the first one pushed for the session.
        for _ in 0..2 {
            unsafe { pytty_app_poll_events(app, Some(collect), (&raw mut events).cast()) };
        }
        assert!(
            !unsafe { crate::pytty_app_open_file(app, pane, c_path.as_ptr(), 0, 0) },
            "the frontend opens the file"
        );
        unsafe { crate::pytty_app_free(app) };
        let _ = std::fs::remove_dir_all(&dir);
        events.retain(|(kind, _)| {
            matches!(
                kind,
                PyTTYEventKind::OpenFile
                    | PyTTYEventKind::ShowInFileManager
                    | PyTTYEventKind::ProgramFailed
            )
        });
        (dir.to_str().unwrap().to_owned(), events)
    }

    /// The core decides: no `OPEN_FILE` comes for a folder.
    #[test]
    fn a_click_on_a_folder_asks_for_the_file_manager() {
        let (dir, events) = click_on_a_folder("folder", "");
        assert_eq!(events, [(PyTTYEventKind::ShowInFileManager, dir)]);
    }

    #[test]
    fn a_program_that_does_not_start_is_an_event() {
        let rule = "[[links.open]]\nkind = \"folder\"\nprogram = \"/no/such/viewer\"\n";
        let (_, events) = click_on_a_folder("failed", rule);
        let [(PyTTYEventKind::ProgramFailed, text)] = &events[..] else {
            panic!("{events:?}");
        };
        let reason = text.strip_prefix("/no/such/viewer: ");
        assert!(reason.is_some_and(|reason| !reason.is_empty()), "{text}");
    }

    unsafe extern "C" fn collect_codes(userdata: *mut c_void, event: *const PyTTYEvent) {
        let out = unsafe { &mut *userdata.cast::<Vec<(PyTTYEventKind, i32)>>() };
        let e = unsafe { &*event };
        out.push((e.kind, e.code));
    }

    unsafe extern "C" fn collect_rows(userdata: *mut c_void, item: *const crate::PyTTYPaletteItem) {
        let out = unsafe { &mut *userdata.cast::<Vec<(String, crate::PyTTYPaletteKind, bool)>>() };
        let item = unsafe { &*item };
        out.push((string(item.id), item.kind, item.enabled));
    }

    /// `show_activity` asks for `PYTTY_UI_ACTIVITY`, the rows go to the panes, and the
    /// revision changes when the frontend registers a notification after a poll, as Swift
    /// does when it handles the events.
    #[test]
    fn the_activity_list_has_its_ui_its_rows_and_its_revision() {
        let dir = std::env::temp_dir().join(format!("pytty-ffi-act-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "[terminal]\ncommand = [\"/bin/sh\", \"-c\", \"read x\"]\n",
        )
        .unwrap();
        let c_path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let window = unsafe { crate::pytty_app_open_window(app) };
        let pane = unsafe { crate::pytty_app_focused_pane(app, window) };
        unsafe { crate::pytty_app_set_window_focused(app, window, false) };
        let poll = || {
            let mut events: Vec<(PyTTYEventKind, i32)> = Vec::new();
            unsafe { pytty_app_poll_events(app, Some(collect_codes), (&raw mut events).cast()) };
            events
        };
        let revision = || unsafe { crate::pytty_app_activity_revision(app) };
        poll();
        let before = revision();
        poll();
        assert_eq!(revision(), before, "nothing changed");
        assert_ne!(
            unsafe { crate::pytty_app_register_notification(app, pane) },
            0
        );
        assert_ne!(
            revision(),
            before,
            "a notification of the pane, with no poll"
        );

        let mut rows: Vec<(String, crate::PyTTYPaletteKind, bool)> = Vec::new();
        unsafe {
            crate::pytty_app_activity_items(
                app,
                c"".as_ptr(),
                Some(collect_rows),
                (&raw mut rows).cast(),
            )
        };
        assert_eq!(
            rows,
            [(format!("pane:{pane}"), crate::PyTTYPaletteKind::Pane, true)]
        );
        assert!(unsafe { crate::pytty_app_perform(app, c"show_activity".as_ptr(), pane) });
        assert!(poll().contains(&(PyTTYEventKind::ShowUi, PyTTYUi::Activity as i32)));
        unsafe { crate::pytty_app_free(app) };
        let _ = std::fs::remove_dir_all(&dir);
    }

    unsafe extern "C" fn collect_paths(userdata: *mut c_void, item: *const crate::PyTTYPathItem) {
        let out = unsafe { &mut *userdata.cast::<Vec<(String, bool, usize)>>() };
        let item = unsafe { &*item };
        out.push((string(item.name), item.folder, item.matched_count));
    }

    /// `insert_path` asks for the list; the folder of the shell is read on a worker thread,
    /// an event says when; the pick is typed, or comes back to be confirmed.
    #[test]
    fn insert_path_lists_the_folder_of_the_shell() {
        let dir = std::env::temp_dir().join(format!("pytty-ffi-insert-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a folder")).unwrap();
        let dir = std::fs::canonicalize(dir).unwrap();
        std::fs::write(dir.join("it's $x"), "").unwrap();
        std::fs::write(dir.join(".hidden"), "").unwrap();
        let path = dir.join("config.toml");
        let script = format!(
            "printf '\\033]7;file://localhost{}\\007'; read x",
            dir.display()
        );
        let config = format!("[terminal]\ncommand = [\"/bin/sh\", \"-c\", {script:?}]\n");
        std::fs::write(&path, config).unwrap();
        let c_path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let window = unsafe { crate::pytty_app_open_window(app) };
        let pane = unsafe { crate::pytty_app_focused_pane(app, window) };
        let mut events: Vec<(PyTTYEventKind, i32)> = Vec::new();
        let poll = |events: &mut Vec<(PyTTYEventKind, i32)>| unsafe {
            pytty_app_poll_events(app, Some(collect_codes), (&raw mut *events).cast())
        };
        assert!(unsafe { crate::pytty_app_perform(app, c"insert_path".as_ptr(), pane) });
        poll(&mut events);
        assert!(events.contains(&(PyTTYEventKind::ShowUi, PyTTYUi::InsertPath as i32)));

        // The folder that the shell reports (OSC 7), once the pane read it.
        let start = || {
            let mut reason = std::ptr::null_mut();
            let folder = unsafe { crate::pytty_app_insert_path_start(app, pane, &mut reason) };
            let found = (!folder.is_null()).then(|| string(folder));
            for owned in [folder, reason].into_iter().filter(|p| !p.is_null()) {
                unsafe { crate::pytty_string_free(owned) };
            }
            found
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let folder = loop {
            poll(&mut events);
            match start() {
                Some(folder) if folder == dir.to_str().unwrap() => break folder,
                _ if std::time::Instant::now() > deadline => panic!("no folder: {:?}", start()),
                _ => std::thread::sleep(std::time::Duration::from_millis(10)),
            }
        };
        let c_folder = std::ffi::CString::new(folder).unwrap();
        let items = |query: &std::ffi::CStr| {
            let mut rows: Vec<(String, bool, usize)> = Vec::new();
            let mut failure = std::ptr::null_mut();
            let state = unsafe {
                crate::pytty_app_insert_path_items(
                    app,
                    pane,
                    c_folder.as_ptr(),
                    query.as_ptr(),
                    Some(collect_paths),
                    (&raw mut rows).cast(),
                    &mut failure,
                )
            };
            assert!(failure.is_null());
            (state, rows)
        };
        assert_eq!(items(c"").0, crate::PyTTYPathList::Loading);
        events.clear();
        while items(c"").0 == crate::PyTTYPathList::Loading {
            assert!(std::time::Instant::now() < deadline, "not read");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        poll(&mut events);
        assert!(events.contains(&(PyTTYEventKind::InsertPathReady, 0)));
        let all = items(c"").1;
        let names: Vec<(&str, bool)> = all.iter().map(|(n, f, _)| (n.as_str(), *f)).collect();
        assert_eq!(
            names,
            [
                ("a folder", true),
                ("config.toml", false),
                ("it's $x", false)
            ]
        );
        assert_eq!(items(c".hid").1, [(".hidden".into(), false, 4)]);

        let complete = |query: &std::ffi::CStr, selected: usize| {
            let mut text = std::ptr::null_mut();
            let kind = unsafe {
                crate::pytty_app_insert_path_complete(
                    app,
                    c_folder.as_ptr(),
                    query.as_ptr(),
                    selected,
                    &mut text,
                )
            };
            let owned = (!text.is_null()).then(|| {
                let value = string(text);
                unsafe { crate::pytty_string_free(text) };
                value
            });
            (kind, owned)
        };
        assert_eq!(
            complete(c"it", 0),
            (crate::PyTTYPathCompletion::Query, Some("it's $x".into()))
        );
        assert_eq!(
            complete(c"it's $x", 0),
            (crate::PyTTYPathCompletion::None, None)
        );
        assert_eq!(
            complete(c"a", 0),
            (
                crate::PyTTYPathCompletion::Folder,
                Some(dir.join("a folder").to_string_lossy().into_owned())
            )
        );
        assert_eq!(
            complete(c"", 2),
            (crate::PyTTYPathCompletion::Query, Some("it's $x".into()))
        );

        let commit = |name: &str| {
            let path = std::ffi::CString::new(dir.join(name).to_str().unwrap()).unwrap();
            let quoted = unsafe { crate::pytty_app_insert_path_commit(app, pane, path.as_ptr()) };
            (!quoted.is_null()).then(|| {
                let owned = string(quoted);
                unsafe { crate::pytty_string_free(quoted) };
                owned
            })
        };
        assert_eq!(commit("it's $x"), None, "typed at once");
        assert_eq!(commit("a\nb").as_deref(), Some("'a\nb'"), "to confirm");
        // The list closed: the next one reads the folder again.
        unsafe { crate::pytty_app_insert_path_end(app, pane) };
        assert_eq!(items(c"").0, crate::PyTTYPathList::Loading);
        unsafe { crate::pytty_app_free(app) };
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Why there is no list comes in `reason`, why a folder cannot be listed in `failure`;
    /// NULL for either is permitted.
    #[test]
    fn insert_path_gives_its_reasons() {
        let dir = std::env::temp_dir().join(format!("pytty-ffi-reason-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let script = r"printf '\033]7;file://elsewhere.example/srv\007'; read x";
        let config = format!("[terminal]\ncommand = [\"/bin/sh\", \"-c\", {script:?}]\n");
        std::fs::write(&path, config).unwrap();
        let c_path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let window = unsafe { crate::pytty_app_open_window(app) };
        let pane = unsafe { crate::pytty_app_focused_pane(app, window) };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let reason = loop {
            let mut events: Vec<(PyTTYEventKind, i32)> = Vec::new();
            unsafe { pytty_app_poll_events(app, Some(collect_codes), (&raw mut events).cast()) };
            let mut reason = std::ptr::null_mut();
            let folder = unsafe { crate::pytty_app_insert_path_start(app, pane, &mut reason) };
            if !folder.is_null() {
                unsafe { crate::pytty_string_free(folder) };
            }
            let text = (!reason.is_null()).then(|| string(reason));
            if !reason.is_null() {
                unsafe { crate::pytty_string_free(reason) };
            }
            match text {
                Some(text) if text != "Needs the folder of the shell" => break text,
                _ if std::time::Instant::now() > deadline => panic!("no reason: {text:?}"),
                _ => std::thread::sleep(std::time::Duration::from_millis(10)),
            }
        };
        assert_eq!(reason, "Needs a shell on this machine");
        let folder = unsafe { crate::pytty_app_insert_path_start(app, pane, std::ptr::null_mut()) };
        assert!(folder.is_null());

        let missing = std::ffi::CString::new(dir.join("gone").to_str().unwrap()).unwrap();
        let list = |failure: *mut *mut c_char| unsafe {
            crate::pytty_app_insert_path_items(
                app,
                pane,
                missing.as_ptr(),
                c"".as_ptr(),
                None,
                std::ptr::null_mut(),
                failure,
            )
        };
        while list(std::ptr::null_mut()) == crate::PyTTYPathList::Loading {
            assert!(std::time::Instant::now() < deadline, "not read");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut failure = std::ptr::null_mut();
        assert_eq!(list(&mut failure), crate::PyTTYPathList::Failed);
        let text = string(failure);
        unsafe { crate::pytty_string_free(failure) };
        assert!(text.starts_with("The list is not available: "), "{text}");
        unsafe { crate::pytty_app_free(app) };
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `paste_escaped` asks for the clipboard; the quoted text goes to the pane, or comes back
    /// to be confirmed.
    #[test]
    fn paste_escaped_asks_for_the_clipboard_and_quotes_it() {
        let dir = std::env::temp_dir().join(format!("pytty-ffi-esc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "[terminal]\ncommand = [\"/bin/sh\", \"-c\", \"read x\"]\n",
        )
        .unwrap();
        let c_path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let window = unsafe { crate::pytty_app_open_window(app) };
        let pane = unsafe { crate::pytty_app_focused_pane(app, window) };
        let mut events: Vec<(PyTTYEventKind, i32)> = Vec::new();
        unsafe { pytty_app_poll_events(app, Some(collect_codes), (&raw mut events).cast()) };
        assert!(unsafe { crate::pytty_app_perform(app, c"paste_escaped".as_ptr(), pane) });
        events.clear();
        unsafe { pytty_app_poll_events(app, Some(collect_codes), (&raw mut events).cast()) };
        assert!(events.contains(&(PyTTYEventKind::PasteEscapedRequested, 0)));

        let paste = |text: &str| {
            let quoted = unsafe {
                crate::pytty_app_paste_escaped(app, pane, text.as_ptr().cast(), text.len())
            };
            if quoted.is_null() {
                return None;
            }
            let owned = string(quoted);
            unsafe { crate::pytty_string_free(quoted) };
            Some(owned)
        };
        assert_eq!(paste("a b"), None, "pasted at once");
        assert_eq!(paste(""), None);
        assert_eq!(paste("a\nb").as_deref(), Some("'a\nb'"), "to confirm");
        unsafe { crate::pytty_app_free(app) };
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn composer_event_and_draft_round_trip_through_ffi() {
        let dir = std::env::temp_dir().join(format!("pytty-ffi-comp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "[terminal]\ncommand = [\"/bin/sh\", \"-c\", \"read x\"]\n",
        )
        .unwrap();
        let c_path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let window = unsafe { crate::pytty_app_open_window(app) };
        let pane = unsafe { crate::pytty_app_focused_pane(app, window) };
        let mut events: Vec<(PyTTYEventKind, i32)> = Vec::new();
        unsafe { pytty_app_poll_events(app, Some(collect_codes), (&raw mut events).cast()) };
        assert!(unsafe { crate::pytty_app_perform(app, c"toggle_composer".as_ptr(), pane) });
        events.clear();
        unsafe { pytty_app_poll_events(app, Some(collect_codes), (&raw mut events).cast()) };
        assert!(events.contains(&(PyTTYEventKind::ToggleComposer, 0)));

        assert!(!unsafe { crate::pytty_app_composer_open(app, pane) });
        unsafe { crate::pytty_app_set_composer_open(app, pane, true) };
        assert!(unsafe { crate::pytty_app_composer_open(app, pane) });

        let draft = "hello\nworld";
        unsafe {
            crate::pytty_app_set_composer_draft(app, pane, draft.as_ptr().cast(), draft.len())
        };
        let got = unsafe { crate::pytty_app_composer_draft(app, pane) };
        assert_eq!(string(got), draft);
        unsafe { crate::pytty_string_free(got) };

        assert!(unsafe {
            crate::pytty_app_send_composer(app, pane, draft.as_ptr().cast(), draft.len(), true)
        });
        assert!(!unsafe { crate::pytty_app_composer_open(app, pane) });
        let cleared = unsafe { crate::pytty_app_composer_draft(app, pane) };
        assert_eq!(string(cleared), "");
        unsafe { crate::pytty_string_free(cleared) };

        unsafe { crate::pytty_app_free(app) };
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn broken_config_is_reported_on_first_poll() {
        let dir = std::env::temp_dir().join(format!("pytty-ffi-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "[font]\nsize = \"big\"\n").unwrap();
        let c_path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        let app = unsafe { crate::pytty_app_new(c_path.as_ptr(), None, std::ptr::null_mut()) };
        let mut events: Vec<(PyTTYEventKind, String)> = Vec::new();
        unsafe { pytty_app_poll_events(app, Some(collect), (&raw mut events).cast()) };
        unsafe { crate::pytty_app_free(app) };
        assert!(
            events
                .iter()
                .any(|(k, t)| *k == PyTTYEventKind::ConfigWarning && t.contains("big")),
            "{events:?}"
        );
    }
}
