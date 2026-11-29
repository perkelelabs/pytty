//! The shell side: known folders, the Start-menu shortcut (with the AppUserModelID),
//! starting kukka, opening links.

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use windows::Win32::Foundation::{CloseHandle, HANDLE, RPC_E_CHANGED_MODE};
use windows::Win32::Security::{TOKEN_DUPLICATE, TOKEN_QUERY};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize, IPersistFile,
};
use windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, GetCurrentProcess, OpenProcessToken,
    PROCESS_INFORMATION, STARTUPINFOW,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, PSCoerceToCanonicalValue};
use windows::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_Programs, IShellLinkW, KF_FLAG_DEFAULT,
    SHGetKnownFolderPath, ShellExecuteW, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{GUID, HSTRING, Interface, PWSTR, w};

use crate::registry::AUMID;

/// COM for this thread while it lives (the shell objects want an STA).
pub struct Com(bool);

impl Com {
    pub fn init() -> Result<Self> {
        // SAFETY: paired with CoUninitialize in Drop when it succeeded.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr == RPC_E_CHANGED_MODE {
            // Already initialized as MTA on this thread: usable, not ours to undo.
            return Ok(Self(false));
        }
        hr.ok().context("COM initialization failed")?;
        Ok(Self(true))
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful CoInitializeEx above.
            unsafe { CoUninitialize() };
        }
    }
}

fn known_folder(id: &GUID) -> Result<PathBuf> {
    // SAFETY: the returned string is freed with CoTaskMemFree.
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).context("unknown folder")?;
        let text = path.to_string();
        CoTaskMemFree(Some(path.0 as *const c_void));
        Ok(PathBuf::from(text.context("folder path is not Unicode")?))
    }
}

pub fn local_app_data() -> Result<PathBuf> {
    known_folder(&FOLDERID_LocalAppData).context("cannot find %LOCALAPPDATA%")
}

/// `%APPDATA%\Microsoft\Windows\Start Menu\Programs\kukka.lnk`.
pub fn shortcut_path() -> Result<PathBuf> {
    Ok(known_folder(&FOLDERID_Programs)
        .context("cannot find the Start menu")?
        .join("kukka.lnk"))
}

/// Writes the Start-menu shortcut to `app`, carrying the AppUserModelID the app adopts, so
/// taskbar pins and toasts belong to the same app. Needs [`Com`] on this thread.
pub fn create_shortcut(lnk: &Path, app: &Path) -> Result<()> {
    // SAFETY: COM calls on interfaces created here; strings outlive the calls.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
            .context("cannot create a shell link")?;
        link.SetPath(&HSTRING::from(app.as_os_str()))?;
        link.SetDescription(w!("kukka terminal"))?;
        let store: IPropertyStore = link.cast()?;
        // From a BSTR to the property's canonical type (VT_LPWSTR).
        let mut id = PROPVARIANT::from(AUMID);
        PSCoerceToCanonicalValue(&PKEY_AppUserModel_ID, &mut id)?;
        store.SetValue(&PKEY_AppUserModel_ID, &id)?;
        store.Commit()?;
        let file: IPersistFile = link.cast()?;
        file.Save(&HSTRING::from(lnk.as_os_str()), true)
            .with_context(|| format!("cannot save {}", lnk.display()))?;
    }
    Ok(())
}

/// Starts kukka from the user's profile folder with a fresh environment, as Explorer would
/// after the PATH change (this process still has the old PATH).
pub fn launch(app: &Path) -> Result<()> {
    let home = known_folder(&FOLDERID_Profile)?;
    let app_w = HSTRING::from(app.as_os_str());
    let home_w = HSTRING::from(home.as_os_str());
    let mut command: Vec<u16> = format!("\"{}\"", app.display())
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: owned handles and the environment block are released below; the strings
    // outlive the calls.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY | TOKEN_DUPLICATE,
            &mut token,
        )?;
        let mut env: *mut c_void = std::ptr::null_mut();
        let made = CreateEnvironmentBlock(&mut env, Some(token), false);
        let _ = CloseHandle(token);
        made.context("cannot build the environment for kukka")?;
        let startup = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            ..Default::default()
        };
        let mut info = PROCESS_INFORMATION::default();
        let started = CreateProcessW(
            &app_w,
            Some(PWSTR(command.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_UNICODE_ENVIRONMENT,
            Some(env),
            &home_w,
            &startup,
            &mut info,
        );
        let _ = DestroyEnvironmentBlock(env);
        started.with_context(|| format!("cannot start {}", app.display()))?;
        let _ = CloseHandle(info.hThread);
        let _ = CloseHandle(info.hProcess);
    }
    Ok(())
}

/// Opens a link from a dialog in the default browser.
pub fn open(url: &str) {
    // SAFETY: NUL-terminated strings for the duration of the call.
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(url),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Com::STGM_READ;
    use windows::core::BSTR;

    use super::*;

    #[test]
    fn shortcut_carries_target_and_app_id() {
        let _com = Com::init().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let lnk = dir.path().join("kukka.lnk");
        let target = std::env::current_exe().unwrap();
        create_shortcut(&lnk, &target).unwrap();

        // SAFETY: COM calls on interfaces created here.
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.cast::<IPersistFile>()
                .unwrap()
                .Load(&HSTRING::from(lnk.as_os_str()), STGM_READ)
                .unwrap();
            let mut path = [0u16; 1024];
            link.GetPath(&mut path, std::ptr::null_mut(), 0).unwrap();
            let len = path.iter().position(|&c| c == 0).unwrap();
            assert_eq!(
                String::from_utf16_lossy(&path[..len]),
                target.display().to_string()
            );
            let id = link
                .cast::<IPropertyStore>()
                .unwrap()
                .GetValue(&PKEY_AppUserModel_ID)
                .unwrap();
            assert_eq!(BSTR::try_from(&id).unwrap().to_string(), AUMID);
        }
    }

    #[test]
    fn known_folders() {
        let local = local_app_data().unwrap();
        assert!(local.is_dir(), "{}", local.display());
        let lnk = shortcut_path().unwrap();
        assert!(
            lnk.ends_with(r"Start Menu\Programs\kukka.lnk"),
            "{}",
            lnk.display()
        );
    }
}
