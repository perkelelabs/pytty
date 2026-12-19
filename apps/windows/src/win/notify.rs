//! Toast notifications (OSC 9 / OSC 777) for an unpackaged app, without the Windows App SDK.
//!
//! Windows only shows toasts for a registered AppUserModelID. Packaged apps get one from their
//! manifest; unpackaged apps used to need a Start-menu shortcut carrying it. The current
//! shortcut-free registration (what the Windows App SDK's `AppNotificationManager` does for
//! unpackaged apps, see `dev/AppNotifications/AppNotificationUtility.cpp`) is a per-user key
//! `HKCU\Software\Classes\AppUserModelId\<AUMID>` with `DisplayName` and `IconUri`; the process
//! adopts the id with `SetCurrentProcessExplicitAppUserModelID` and shows toasts through WinRT
//! `ToastNotificationManager::CreateToastNotifierWithId`. Clicks are handled in-process with
//! `ToastNotification::Activated` (enough while pytty runs, which is when terminals notify); a
//! COM activator for clicks after exit would need `CustomActivator` too.

use std::path::PathBuf;

use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager, ToastNotifier};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::{
    FindResourceW, LoadResource, LockResource, SizeofResource,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, RT_ICON, WM_APP};
use windows::core::{HSTRING, IInspectable, PCWSTR, Result};

use super::util::{log, pcwstr, wide};

pub const AUMID: &str = "PerkeleLabs.PyTTY";
/// The group of pytty's toasts in the notification center (a removal names tag and group).
const GROUP: &str = "pytty";
/// Posted to a window when the user clicks a toast (wParam: pane id).
pub const WM_APP_TOAST: u32 = WM_APP + 4;
/// `RT_ICON` id of the 256 px PNG: the last of `ICON_SIZES` in build/main.rs.
const ICON_256_ID: u16 = 8;

/// Adopt the app id (also groups taskbar buttons) and register it for toasts.
pub fn register(hinstance: HINSTANCE) {
    let id = wide(AUMID);
    // SAFETY: NUL-terminated id; affects only this process.
    if let Err(err) = unsafe { SetCurrentProcessExplicitAppUserModelID(pcwstr(&id)) } {
        log!("SetCurrentProcessExplicitAppUserModelID failed: {err}");
    }
    let key = wide(&format!("Software\\Classes\\AppUserModelId\\{AUMID}"));
    set_value(&key, "DisplayName", "pytty");
    if let Some(icon) = write_icon(hinstance) {
        set_value(&key, "IconUri", &icon.display().to_string());
    }
}

fn set_value(key: &[u16], name: &str, value: &str) {
    let name = wide(name);
    let data = wide(value);
    // SAFETY: NUL-terminated key, name and data; the size includes the terminator.
    let status = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            pcwstr(key),
            pcwstr(&name),
            REG_SZ.0,
            Some(data.as_ptr().cast()),
            (data.len() * 2) as u32,
        )
    };
    if status.is_err() {
        log!("registering the notification app id failed: {status:?}");
    }
}

/// The toast icon must be a file: copy the embedded 256 px PNG to `%LOCALAPPDATA%\pytty`.
fn write_icon(hinstance: HINSTANCE) -> Option<PathBuf> {
    // SAFETY: resource lookups in our own module; the locked data lives as long as the module.
    let png = unsafe {
        let res = FindResourceW(
            Some(hinstance.into()),
            PCWSTR(ICON_256_ID as usize as *const u16),
            RT_ICON,
        );
        if res.is_invalid() {
            return None;
        }
        let size = SizeofResource(Some(hinstance.into()), res) as usize;
        let data = LoadResource(Some(hinstance.into()), res).ok()?;
        let ptr = LockResource(data) as *const u8;
        if ptr.is_null() {
            return None;
        }
        std::slice::from_raw_parts(ptr, size)
    };
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("pytty");
    let path = dir.join("pytty.png");
    if std::fs::read(&path).ok().as_deref() != Some(png) {
        std::fs::create_dir_all(&dir).ok()?;
        std::fs::write(&path, png).ok()?;
    }
    Some(path)
}

pub struct Toaster {
    notifier: ToastNotifier,
}

impl Toaster {
    pub fn new() -> Result<Self> {
        Ok(Self {
            notifier: ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID))?,
        })
    }

    /// Show a toast; a click posts [`WM_APP_TOAST`] with `pane` to `window`. A newer toast
    /// with the same `tag` replaces the older one, and [`remove`] takes it away.
    pub fn show(&self, title: &str, body: &str, window: HWND, pane: u64, tag: &str) -> Result<()> {
        let xml = format!(
            "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>",
            escape(if title.is_empty() { "pytty" } else { title }),
            escape(body),
        );
        let doc = XmlDocument::new()?;
        doc.LoadXml(&HSTRING::from(xml))?;
        let toast = ToastNotification::CreateToastNotification(&doc)?;
        toast.SetTag(&HSTRING::from(tag))?;
        toast.SetGroup(&HSTRING::from(GROUP))?;
        let target = window.0 as isize;
        toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
            move |_, _| {
                // Runs on a WinRT thread: hand over to the UI thread.
                // SAFETY: posting to a window owned by the UI thread; a stale HWND just fails.
                let _ = unsafe {
                    PostMessageW(
                        Some(HWND(target as _)),
                        WM_APP_TOAST,
                        WPARAM(pane as usize),
                        LPARAM(0),
                    )
                };
                Ok(())
            },
        ))?;
        self.notifier.Show(&toast)
    }
}

/// Take the toast with `tag` away from the notification center. An app without a package
/// names its AppUserModelID (the Windows Community Toolkit does the same).
pub fn remove(tag: &str) -> Result<()> {
    ToastNotificationManager::History()?.RemoveGroupedTagWithId(
        &HSTRING::from(tag),
        &HSTRING::from(GROUP),
        &HSTRING::from(AUMID),
    )
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
