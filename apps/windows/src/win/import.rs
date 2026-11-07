//! "Import from Windows Terminal" (`kukka_core::import::windows_terminal`): offered once on
//! first launch, as the macOS app offers iTerm2's settings, and from Settings any time.
//! Windows Terminal's `settings.json` is only read; nothing is written before Import.

use std::path::Path;
use std::rc::Rc;

use kukka_core::import::windows_terminal::{self, Sources};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD, RegGetValueW, RegSetKeyValueW,
};
use windows::core::w;

use super::app::App;
use super::dialogs::{self, ImportChoice, ImportOffer};
use super::util::log;
use crate::import_model;

/// `HKCU\Software\kukka\WindowsTerminalImportDeclined` = 1 once the first-launch offer was
/// answered with Import or "Don't ask again" (kukka-setup removes the key on uninstall).
const KEY: windows::core::PCWSTR = w!("Software\\kukka");
const DECLINED: windows::core::PCWSTR = w!("WindowsTerminalImportDeclined");

/// Whether Windows Terminal's settings exist to import from.
pub fn available() -> bool {
    !Sources::detect().is_empty()
}

/// First launch: no config file yet, Windows Terminal settings to import, and the offer not
/// declined before.
pub fn should_offer(config_path: Option<&Path>) -> bool {
    config_path.is_some_and(|path| !path.exists()) && !declined() && available()
}

/// Plans the import and asks; on Import writes the config file (the watcher reloads it).
/// On first launch, a plan that fails stays quiet; from Settings it is shown.
pub fn run(app: &Rc<App>, owner: HWND, first_launch: bool) {
    let config_path = app.ws().config_path().map(Path::to_path_buf);
    let plan = match config_path {
        Some(path) => {
            windows_terminal::plan(&Sources::detect(), &path).map_err(|err| err.to_string())
        }
        None => Err("kukka has no config file location".to_owned()),
    };
    let plan = match plan {
        Ok(plan) => plan,
        Err(message) => {
            log!("Windows Terminal import: {message}");
            if !first_launch {
                dialogs::notice(owner, "Nothing to import", &message, true);
            }
            return;
        }
    };
    let summary = import_model::summary(&plan);
    let details = import_model::details(&plan.skipped);
    let show_changes = || {
        let path = std::env::temp_dir().join("kukka-windows-terminal-import.txt");
        match std::fs::write(&path, import_model::changes(&plan)) {
            Ok(()) => super::app::open_file(&path),
            Err(err) => log!("cannot write {}: {err}", path.display()),
        }
    };
    let offer = ImportOffer {
        instruction: "Import your Windows Terminal profiles, colours and key bindings?",
        summary: &summary,
        details: &details,
        show_changes: &show_changes,
        first_launch,
    };
    match dialogs::import_offer(owner, app.hinstance(), &offer) {
        ImportChoice::Import => {
            if first_launch {
                remember_declined();
            }
            match plan.apply() {
                Ok(_) => dialogs::notice(
                    owner,
                    "Imported from Windows Terminal",
                    "kukka now uses your Windows Terminal profiles; the config file has every setting.",
                    false,
                ),
                Err(err) => dialogs::notice(owner, "The import failed", &err.to_string(), true),
            }
        }
        ImportChoice::Never => remember_declined(),
        ImportChoice::Later => {}
    }
}

fn declined() -> bool {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: reads one DWORD into `value`, `size` says how big it is.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            KEY,
            DECLINED,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    result.is_ok() && value != 0
}

fn remember_declined() {
    let value = 1u32;
    // SAFETY: writes one DWORD from `value`.
    let result = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            KEY,
            DECLINED,
            REG_DWORD.0,
            Some((&raw const value).cast()),
            size_of::<u32>() as u32,
        )
    };
    if result.is_err() {
        log!("cannot remember the declined import: {result:?}");
    }
}
