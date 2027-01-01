//! The windows: one task dialog whose page follows the job (TDM_NAVIGATE_PAGE): what will
//! happen, pytty is running, progress, done or failed. Task dialogs are the system's own
//! dialogs (Common Controls 6, per-monitor DPI aware through the manifest), so they look
//! like the rest of Windows 11. The work runs on a thread; the dialog's timer (TDN_TIMER,
//! about every 200 ms) polls it, and a running pytty while setup waits for it to close.

use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;

use anyhow::{Result, anyhow};
use windows::Win32::Foundation::{HWND, LPARAM, S_FALSE, S_OK, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    LoadIconWithScaleDown, TASKDIALOG_BUTTON, TASKDIALOG_COMMON_BUTTON_FLAGS, TASKDIALOG_FLAGS,
    TASKDIALOG_NOTIFICATIONS, TASKDIALOGCONFIG, TASKDIALOGCONFIG_0, TASKDIALOGCONFIG_1,
    TD_ERROR_ICON, TD_WARNING_ICON, TDCBF_CANCEL_BUTTON, TDCBF_CLOSE_BUTTON, TDE_CONTENT,
    TDF_ALLOW_DIALOG_CANCELLATION, TDF_CALLBACK_TIMER, TDF_ENABLE_HYPERLINKS,
    TDF_SHOW_MARQUEE_PROGRESS_BAR, TDF_SHOW_PROGRESS_BAR, TDF_USE_HICON_MAIN,
    TDF_VERIFICATION_FLAG_CHECKED, TDM_ENABLE_BUTTON, TDM_NAVIGATE_PAGE, TDM_SET_ELEMENT_TEXT,
    TDM_SET_PROGRESS_BAR_MARQUEE, TDM_SET_PROGRESS_BAR_POS, TDM_SET_PROGRESS_BAR_RANGE,
    TDN_BUTTON_CLICKED, TDN_CREATED, TDN_HYPERLINK_CLICKED, TDN_NAVIGATED, TDN_TIMER,
    TDN_VERIFICATION_CLICKED, TaskDialogIndirect,
};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
use windows::Win32::UI::WindowsAndMessaging::{HICON, IDCANCEL, SM_CXICON, SendMessageW};
use windows::core::{HRESULT, PCWSTR};

use super::install::{self, Installed, Plan, VERSION};
use super::log::{self, log};
use super::{Report, backup, exit_code, process, shell};
use crate::cli::Exit;
use crate::payload::Payload;
use crate::registry::URL;
use crate::version::Change;

const TITLE: &str = "pytty Setup";
const ID_GO: i32 = 100;
const ID_CLOSE_PYTTY: i32 = 101;
const ID_LAUNCH: i32 = 102;
const PROGRESS_MAX: usize = 1000;
/// In dialog units: the same width for every page, so the window does not jump.
const WIDTH: u32 = 250;

pub fn install(payload: Payload<'static>, plan: Plan) -> Exit {
    Wizard::run(Job::Install {
        payload: Arc::new(payload),
        plan,
    })
}

pub fn uninstall(installed: Installed) -> Exit {
    Wizard::run(Job::Uninstall { installed })
}

pub fn not_installed() {
    simple(
        Icon::App,
        "pytty is not installed",
        "There is nothing to remove.",
    );
}

pub fn error(message: &str) {
    simple(Icon::Error, "pytty Setup ran into a problem", message);
}

/// Text such as `--help`, when there is no console to print it to.
pub fn message(text: &str) {
    simple(Icon::App, "pytty Setup", text);
}

fn simple(icon: Icon, instruction: &str, content: &str) {
    let page = Page::new(&Spec {
        instruction,
        content,
        icon,
        common: TDCBF_CLOSE_BUTTON,
        ..Spec::default()
    });
    // SAFETY: the config and the strings it points to live in `page` during the call.
    let _ = unsafe { TaskDialogIndirect(&page.config, None, None, None) };
}

enum Job {
    Install {
        payload: Arc<Payload<'static>>,
        plan: Plan,
    },
    Uninstall {
        installed: Installed,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Welcome,
    AskClose,
    Waiting,
    Working,
    Done,
    Failed,
}

/// Shared with the worker thread.
#[derive(Default)]
struct Work {
    step: Mutex<String>,
    fraction: Mutex<f64>,
    outcome: Mutex<Option<Result<(), (Exit, String)>>>,
}

impl Report for Work {
    fn step(&self, text: &str) {
        log!("{text}");
        *self.step.lock().unwrap_or_else(|e| e.into_inner()) = text.to_string();
    }

    fn fraction(&self, done: f64) {
        *self.fraction.lock().unwrap_or_else(|e| e.into_inner()) = done;
    }
}

impl Work {
    fn spawn(job: impl FnOnce(&Work) -> Result<()> + Send + 'static) -> Arc<Self> {
        let work = Arc::new(Self::default());
        let shared = work.clone();
        thread::spawn(move || {
            let result = catch_unwind(AssertUnwindSafe(|| {
                let _com = shell::Com::init()?;
                job(&shared)
            }))
            .unwrap_or_else(|_| Err(anyhow!("internal error (see the log)")));
            if let Err(err) = &result {
                log!("error: {err:#}");
            }
            *shared.outcome.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(result.map_err(|err| (exit_code(&err), format!("{err:#}"))));
        });
        work
    }
}

/// A message to send the dialog once the wizard is no longer borrowed (the dialog calls back
/// into it while handling some of them).
struct Msg(u32, usize, isize);

struct Wizard {
    job: Job,
    stage: Stage,
    context_menu: bool,
    work: Option<Arc<Work>>,
    shown_step: String,
    exit: Exit,
    /// Every page shown so far: the dialog points into them, so each is boxed (a stable
    /// address while the vector grows).
    #[allow(clippy::vec_box)]
    pages: Vec<Box<Page>>,
    /// Texts sent with TDM_SET_ELEMENT_TEXT, kept for the same reason.
    texts: Vec<Vec<u16>>,
    callback_data: isize,
}

impl Wizard {
    fn run(job: Job) -> Exit {
        let context_menu = match &job {
            Job::Install { plan, .. } => plan.context_menu,
            Job::Uninstall { .. } => false,
        };
        let wizard = RefCell::new(Wizard {
            job,
            stage: Stage::Welcome,
            context_menu,
            work: None,
            shown_step: String::new(),
            exit: Exit::Cancelled,
            pages: Vec::new(),
            texts: Vec::new(),
            callback_data: 0,
        });
        let first = {
            let mut w = wizard.borrow_mut();
            w.callback_data = &wizard as *const RefCell<Wizard> as isize;
            let page = w.welcome();
            w.pages.push(page);
            &w.pages[0].config as *const TASKDIALOGCONFIG
        };
        // SAFETY: the config lives in `wizard.pages`, which outlives the modal call; the
        // callback gets `wizard` through `callback_data`.
        if let Err(err) = unsafe { TaskDialogIndirect(first, None, None, None) } {
            log!("cannot show the setup window: {err}");
            return Exit::Failed;
        }
        wizard.into_inner().exit
    }

    /// The pytty processes that must end first.
    fn running(&self) -> Vec<process::Running> {
        process::running_in(&match &self.job {
            Job::Install { plan, .. } => plan.must_close(),
            Job::Uninstall { installed } => backup::with_leftovers(&installed.dir),
        })
    }

    fn on(
        &mut self,
        msg: TASKDIALOG_NOTIFICATIONS,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> (HRESULT, Vec<Msg>) {
        match msg {
            TDN_CREATED | TDN_NAVIGATED => (S_OK, self.prepare_page()),
            TDN_BUTTON_CLICKED => self.clicked(wparam.0 as i32),
            TDN_TIMER => (S_OK, self.tick()),
            TDN_VERIFICATION_CLICKED => {
                self.context_menu = wparam.0 != 0;
                (S_OK, Vec::new())
            }
            TDN_HYPERLINK_CLICKED => {
                // SAFETY: the dialog passes the link's NUL-terminated href.
                if let Ok(url) = unsafe { PCWSTR(lparam.0 as *const u16).to_string() } {
                    shell::open(&url);
                }
                (S_OK, Vec::new())
            }
            _ => (S_OK, Vec::new()),
        }
    }

    /// Progress bar setup for the page just shown.
    fn prepare_page(&mut self) -> Vec<Msg> {
        // Also what CI waits for when it drives the dialog (apps/windows/packaging/test-install.ps1).
        log!("page: {:?}", self.stage);
        match self.stage {
            Stage::Waiting => vec![Msg(TDM_SET_PROGRESS_BAR_MARQUEE.0 as u32, 1, 30)],
            Stage::Working => vec![
                Msg(
                    TDM_SET_PROGRESS_BAR_RANGE.0 as u32,
                    0,
                    (PROGRESS_MAX << 16) as isize,
                ),
                Msg(TDM_SET_PROGRESS_BAR_POS.0 as u32, 0, 0),
                // Nothing may interrupt the swap; a failure rolls back by itself.
                Msg(TDM_ENABLE_BUTTON.0 as u32, IDCANCEL.0 as usize, 0),
            ],
            _ => Vec::new(),
        }
    }

    /// S_OK closes the dialog, S_FALSE keeps it.
    fn clicked(&mut self, id: i32) -> (HRESULT, Vec<Msg>) {
        match (self.stage, id) {
            (Stage::Working, _) => (S_FALSE, Vec::new()),
            (Stage::Welcome, ID_GO) => {
                let running = self.running();
                if running.is_empty() {
                    (S_FALSE, self.start())
                } else {
                    self.stage = Stage::AskClose;
                    let page = self.ask_close(&running);
                    (S_FALSE, vec![self.navigate(page)])
                }
            }
            (Stage::AskClose, ID_CLOSE_PYTTY) => {
                let running = self.running();
                log!("asked {} pytty windows to close", process::close(&running));
                self.stage = Stage::Waiting;
                let page = self.waiting();
                (S_FALSE, vec![self.navigate(page)])
            }
            (Stage::Done, ID_LAUNCH) => {
                if let Job::Install { plan, .. } = &self.job
                    && let Err(err) = shell::launch(&plan.app())
                {
                    log!("{err:#}");
                }
                (S_OK, Vec::new())
            }
            (Stage::Welcome | Stage::AskClose | Stage::Waiting, _) => {
                log!("cancelled");
                self.exit = Exit::Cancelled;
                (S_OK, Vec::new())
            }
            _ => (S_OK, Vec::new()),
        }
    }

    fn tick(&mut self) -> Vec<Msg> {
        match self.stage {
            Stage::Waiting if self.running().is_empty() => self.start(),
            Stage::Working => self.progress(),
            _ => Vec::new(),
        }
    }

    fn start(&mut self) -> Vec<Msg> {
        let work = match &self.job {
            Job::Install { payload, plan } => {
                let payload = payload.clone();
                let mut plan = plan.clone();
                plan.context_menu = self.context_menu;
                Work::spawn(move |report| install::install(&payload, &plan, report))
            }
            Job::Uninstall { installed } => {
                let installed = installed.clone();
                Work::spawn(move |report| super::uninstall::uninstall(&installed, report))
            }
        };
        self.work = Some(work);
        self.stage = Stage::Working;
        let page = self.working();
        vec![self.navigate(page)]
    }

    fn progress(&mut self) -> Vec<Msg> {
        let Some(work) = self.work.clone() else {
            return Vec::new();
        };
        if let Some(outcome) = work
            .outcome
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let page = match outcome {
                Ok(()) => {
                    self.exit = Exit::Ok;
                    self.stage = Stage::Done;
                    self.done()
                }
                Err((exit, mut message)) => {
                    // Every other failure says itself what is installed now.
                    if exit == Exit::InUse {
                        message.push_str("\n\nNothing was changed.");
                    }
                    self.exit = exit;
                    self.stage = Stage::Failed;
                    self.failed(&message)
                }
            };
            return vec![self.navigate(page)];
        }
        let fraction = *work.fraction.lock().unwrap_or_else(|e| e.into_inner());
        let mut sends = vec![Msg(
            TDM_SET_PROGRESS_BAR_POS.0 as u32,
            (fraction.clamp(0.0, 1.0) * PROGRESS_MAX as f64) as usize,
            0,
        )];
        let step = work.step.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if step != self.shown_step {
            let text = wide(&step);
            sends.push(Msg(
                TDM_SET_ELEMENT_TEXT.0 as u32,
                TDE_CONTENT.0 as usize,
                text.as_ptr() as isize,
            ));
            self.texts.push(text);
            self.shown_step = step;
        }
        sends
    }

    fn navigate(&mut self, page: Box<Page>) -> Msg {
        let config = &page.config as *const TASKDIALOGCONFIG as isize;
        self.pages.push(page);
        Msg(TDM_NAVIGATE_PAGE.0 as u32, 0, config)
    }

    fn page(&self, spec: Spec) -> Box<Page> {
        let mut page = Page::new(&spec);
        // The config is packed: copy, change, store (no references to its fields).
        let flags = page.config.dwFlags;
        page.config.dwFlags = flags | TDF_CALLBACK_TIMER;
        page.config.pfCallback = Some(callback);
        page.config.lpCallbackData = self.callback_data;
        page
    }

    fn welcome(&self) -> Box<Page> {
        match &self.job {
            Job::Install { plan, .. } => {
                let old = plan
                    .installed
                    .as_ref()
                    .and_then(|i| i.version.clone())
                    .unwrap_or_else(|| "?".into());
                let (instruction, button) = match plan.change {
                    Change::Fresh => (format!("Install pytty {VERSION}"), "Install"),
                    Change::Upgrade => (format!("Update pytty {old} to {VERSION}"), "Update"),
                    Change::Same => (format!("Reinstall pytty {VERSION}"), "Reinstall"),
                    Change::Downgrade => (
                        format!("Replace pytty {old} with the older {VERSION}?"),
                        "Replace",
                    ),
                };
                let kept = if plan.installed.is_some() {
                    " Your settings stay."
                } else {
                    ""
                };
                let content = format!(
                    "For you only, no administrator rights needed:\n{}\n\nSetup adds pytty to the Start menu and the pytty command to your PATH.{kept}",
                    plan.dir.display()
                );
                let footer = format!(
                    "Free software under the GPL v2 license: <a href=\"{URL}\">github.com/perkelelabs/pytty</a>"
                );
                self.page(Spec {
                    instruction: &instruction,
                    content: &content,
                    buttons: &[(ID_GO, button)],
                    common: TDCBF_CANCEL_BUTTON,
                    verification: Some((
                        "Add \"Open PyTTY here\" to folder context menus",
                        plan.context_menu,
                    )),
                    footer: Some(&footer),
                    ..Spec::default()
                })
            }
            Job::Uninstall { installed } => {
                let version = installed.version.as_deref().unwrap_or("");
                let content = format!(
                    "Removes pytty from {}, its Start menu shortcut, the pytty command from your PATH and \"Open PyTTY here\".\n\nYour settings and history in %APPDATA%\\pytty and %LOCALAPPDATA%\\pytty stay.",
                    installed.dir.display()
                );
                self.page(Spec {
                    instruction: &format!("Uninstall pytty {version}?"),
                    content: &content,
                    buttons: &[(ID_GO, "Uninstall")],
                    common: TDCBF_CANCEL_BUTTON,
                    ..Spec::default()
                })
            }
        }
    }

    fn ask_close(&self, running: &[process::Running]) -> Box<Page> {
        let content = format!(
            "pytty is running ({}). Setup can close its windows: pytty keeps your session, and asks first about tabs where programs still run.",
            process::describe(running)
        );
        self.page(Spec {
            instruction: "Close pytty to continue",
            content: &content,
            icon: Icon::Warning,
            buttons: &[(ID_CLOSE_PYTTY, "Close pytty")],
            common: TDCBF_CANCEL_BUTTON,
            ..Spec::default()
        })
    }

    fn waiting(&self) -> Box<Page> {
        self.page(Spec {
            instruction: "Waiting for pytty to close",
            content: "If pytty asks about programs still running, answer it to go on.",
            common: TDCBF_CANCEL_BUTTON,
            progress: Progress::Marquee,
            ..Spec::default()
        })
    }

    fn working(&self) -> Box<Page> {
        let instruction = match &self.job {
            Job::Install { plan, .. } if plan.change == Change::Upgrade => {
                format!("Updating pytty to {VERSION}")
            }
            Job::Install { .. } => format!("Installing pytty {VERSION}"),
            Job::Uninstall { .. } => "Uninstalling pytty".to_string(),
        };
        self.page(Spec {
            instruction: &instruction,
            content: "Preparing",
            common: TDCBF_CANCEL_BUTTON,
            progress: Progress::Bar,
            ..Spec::default()
        })
    }

    fn done(&self) -> Box<Page> {
        match &self.job {
            Job::Install { plan, .. } => {
                let instruction = match plan.change {
                    Change::Upgrade => format!("pytty is updated to {VERSION}"),
                    _ => format!("pytty {VERSION} is installed"),
                };
                // Only with --replace-running.
                let old = !plan.still_running().is_empty();
                self.page(Spec {
                    instruction: &instruction,
                    content: if old {
                        "The pytty that runs now continues with the old version. To use the new one, select Relaunch to Update in its window, or quit it and start it again. This ends the programs in its panes."
                    } else {
                        "Start it from the Start menu, or type pytty in a new terminal window."
                    },
                    buttons: if old { &[] } else { &[(ID_LAUNCH, "Launch pytty")] },
                    common: TDCBF_CLOSE_BUTTON,
                    ..Spec::default()
                })
            }
            Job::Uninstall { .. } => self.page(Spec {
                instruction: "pytty is uninstalled",
                content: "Your settings stay in %APPDATA%\\pytty, in case you come back.",
                common: TDCBF_CLOSE_BUTTON,
                ..Spec::default()
            }),
        }
    }

    fn failed(&self, message: &str) -> Box<Page> {
        let instruction = match &self.job {
            Job::Install { .. } => "pytty could not be installed",
            Job::Uninstall { .. } => "pytty could not be uninstalled",
        };
        let details = log::text();
        self.page(Spec {
            instruction,
            content: message,
            icon: Icon::Error,
            common: TDCBF_CLOSE_BUTTON,
            expanded: Some(&details),
            ..Spec::default()
        })
    }
}

unsafe extern "system" fn callback(
    hwnd: HWND,
    msg: TASKDIALOG_NOTIFICATIONS,
    wparam: WPARAM,
    lparam: LPARAM,
    data: isize,
) -> HRESULT {
    // SAFETY: `data` is the RefCell<Wizard> that Wizard::run keeps alive during the dialog.
    let wizard = unsafe { &*(data as *const RefCell<Wizard>) };
    let handled = catch_unwind(AssertUnwindSafe(|| {
        // Busy: a call that pumps messages (ShellExecute) let the timer in; it ticks again.
        let Ok(mut borrowed) = wizard.try_borrow_mut() else {
            return S_OK;
        };
        let (result, sends) = borrowed.on(msg, wparam, lparam);
        drop(borrowed);
        for Msg(message, w, l) in sends {
            // SAFETY: task dialog messages to our own dialog; pointers in `l` point into
            // the wizard's pages and texts, which outlive the dialog.
            unsafe { SendMessageW(hwnd, message, Some(WPARAM(w)), Some(LPARAM(l))) };
        }
        result
    }));
    handled.unwrap_or_else(|_| {
        log!("internal error in the setup window");
        S_OK
    })
}

#[derive(Clone, Copy, Default)]
enum Icon {
    #[default]
    App,
    Warning,
    Error,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Progress {
    #[default]
    None,
    Bar,
    Marquee,
}

#[derive(Default)]
struct Spec<'a> {
    instruction: &'a str,
    content: &'a str,
    icon: Icon,
    buttons: &'a [(i32, &'a str)],
    common: TASKDIALOG_COMMON_BUTTON_FLAGS,
    verification: Option<(&'a str, bool)>,
    progress: Progress,
    footer: Option<&'a str>,
    expanded: Option<&'a str>,
}

/// A task dialog page and the strings and buttons its config points to.
struct Page {
    config: TASKDIALOGCONFIG,
    _strings: Vec<Vec<u16>>,
    _buttons: Vec<TASKDIALOG_BUTTON>,
}

impl Page {
    fn new(spec: &Spec) -> Box<Self> {
        let mut strings = Vec::new();
        let mut text = |s: &str| {
            let buf = wide(s);
            let ptr = PCWSTR(buf.as_ptr());
            strings.push(buf);
            ptr
        };
        let buttons: Vec<TASKDIALOG_BUTTON> = spec
            .buttons
            .iter()
            .map(|&(id, label)| TASKDIALOG_BUTTON {
                nButtonID: id,
                pszButtonText: text(label),
            })
            .collect();
        let mut flags = TDF_ALLOW_DIALOG_CANCELLATION;
        if spec.footer.is_some() {
            // Only where a link is: elsewhere text like `<DIR>` (from --help) stays text.
            flags |= TDF_ENABLE_HYPERLINKS;
        }
        let icon = match spec.icon {
            Icon::App => {
                flags |= TDF_USE_HICON_MAIN;
                TASKDIALOGCONFIG_0 {
                    hMainIcon: app_icon(),
                }
            }
            Icon::Warning => TASKDIALOGCONFIG_0 {
                pszMainIcon: TD_WARNING_ICON,
            },
            Icon::Error => TASKDIALOGCONFIG_0 {
                pszMainIcon: TD_ERROR_ICON,
            },
        };
        flags |= match spec.progress {
            Progress::None => TASKDIALOG_FLAGS(0),
            Progress::Bar => TDF_SHOW_PROGRESS_BAR,
            Progress::Marquee => TDF_SHOW_MARQUEE_PROGRESS_BAR,
        };
        let verification = match spec.verification {
            Some((label, checked)) => {
                if checked {
                    flags |= TDF_VERIFICATION_FLAG_CHECKED;
                }
                text(label)
            }
            None => PCWSTR::null(),
        };
        let config = TASKDIALOGCONFIG {
            cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
            dwFlags: flags,
            dwCommonButtons: spec.common,
            pszWindowTitle: text(TITLE),
            Anonymous1: icon,
            pszMainInstruction: text(spec.instruction),
            pszContent: text(spec.content),
            cButtons: buttons.len() as u32,
            pButtons: if buttons.is_empty() {
                std::ptr::null()
            } else {
                buttons.as_ptr()
            },
            nDefaultButton: spec.buttons.first().map_or(0, |b| b.0),
            pszVerificationText: verification,
            pszExpandedInformation: spec.expanded.map_or(PCWSTR::null(), &mut text),
            Anonymous2: TASKDIALOGCONFIG_1::default(),
            pszFooter: spec.footer.map_or(PCWSTR::null(), &mut text),
            cxWidth: WIDTH,
            ..Default::default()
        };
        Box::new(Self {
            config,
            _strings: strings,
            _buttons: buttons,
        })
    }
}

/// pytty's icon from this exe's resources, at the size the dialog draws it (loaded once).
fn app_icon() -> HICON {
    static ICON: OnceLock<isize> = OnceLock::new();
    let icon = *ICON.get_or_init(|| {
        // SAFETY: plain queries; the icon belongs to our own module and is never freed.
        unsafe {
            let size = GetSystemMetricsForDpi(SM_CXICON, GetDpiForSystem());
            GetModuleHandleW(None)
                .and_then(|module| {
                    LoadIconWithScaleDown(
                        Some(module.into()),
                        PCWSTR(std::ptr::without_provenance(1)),
                        size,
                        size,
                    )
                })
                .map_or(0, |icon| icon.0 as isize)
        }
    });
    HICON(icon as *mut _)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
