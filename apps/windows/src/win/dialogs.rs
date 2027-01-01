//! Task dialogs (the Windows dialog for questions with real choices).

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, WPARAM};
use windows::Win32::UI::Controls::{
    TASKDIALOG_BUTTON, TASKDIALOG_NOTIFICATIONS, TASKDIALOGCONFIG, TASKDIALOGCONFIG_0,
    TD_ERROR_ICON, TD_INFORMATION_ICON, TD_WARNING_ICON, TDCBF_CANCEL_BUTTON, TDCBF_OK_BUTTON,
    TDF_ALLOW_DIALOG_CANCELLATION, TDF_CALLBACK_TIMER, TDF_ENABLE_HYPERLINKS,
    TDF_POSITION_RELATIVE_TO_WINDOW, TDN_HYPERLINK_CLICKED, TDN_TIMER, TaskDialogIndirect,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IDCANCEL, SetForegroundWindow};
use windows::core::{HRESULT, PCWSTR};

use super::util::{log, no_activate, pcwstr, wide};

const ID_CLOSE: i32 = 100;
const ID_IMPORT: i32 = 101;
const ID_NOT_NOW: i32 = 102;
const ID_NEVER: i32 = 103;
const ID_ALLOW: i32 = 104;
const ID_DENY: i32 = 105;
const ID_DELETE: i32 = 106;

/// Shows `config` with the window title "pytty"; the pressed button, or None if the dialog
/// failed.
fn show(mut config: TASKDIALOGCONFIG) -> Option<i32> {
    let title = wide("pytty");
    config.cbSize = size_of::<TASKDIALOGCONFIG>() as u32;
    config.pszWindowTitle = pcwstr(&title);
    // By value: TASKDIALOGCONFIG is packed, `|=` would borrow the field unaligned.
    let flags = config.dwFlags;
    config.dwFlags = flags | TDF_ALLOW_DIALOG_CANCELLATION | TDF_POSITION_RELATIVE_TO_WINDOW;
    let callback = config.pfCallback;
    if no_activate() && callback.is_none() {
        // Windows gives the focus to a new dialog: the callback gives it back at once.
        let flags = config.dwFlags;
        config.dwFlags = flags | TDF_CALLBACK_TIMER;
        config.pfCallback = Some(give_focus_back);
        // SAFETY: plain query.
        config.lpCallbackData = unsafe { GetForegroundWindow() }.0 as isize;
    }
    let mut pressed = 0;
    // SAFETY: modal dialog; the caller's strings and buttons and `title` outlive the call.
    match unsafe { TaskDialogIndirect(&config, Some(&mut pressed), None, None) } {
        Ok(()) => Some(pressed),
        Err(err) => {
            log!("task dialog failed: {err}");
            None
        }
    }
}

/// The task dialog callback of a debug script that must not take the focus. `data`: the window
/// that had it.
unsafe extern "system" fn give_focus_back(
    hwnd: HWND,
    msg: TASKDIALOG_NOTIFICATIONS,
    _wparam: WPARAM,
    _lparam: LPARAM,
    data: isize,
) -> HRESULT {
    // SAFETY: plain calls with a window handle; one that is gone gives an error.
    unsafe {
        if msg == TDN_TIMER && GetForegroundWindow() == hwnd {
            let _ = SetForegroundWindow(HWND(data as _));
        }
    }
    HRESULT(0)
}

/// "Delete “<name>”?" with what else the delete changes (`ProfileUses::delete_text`). True
/// when the user chose to delete.
pub fn confirm_delete_profile(owner: Option<HWND>, name: &str, text: &str) -> bool {
    confirm_destructive(owner, &format!("Delete “{name}”?"), text, "Delete")
}

/// Confirm resetting profile `name` back to general settings.
pub fn confirm_reset_profile(owner: Option<HWND>, name: &str) -> bool {
    confirm_destructive(
        owner,
        &format!("Reset “{name}” to General Settings?"),
        "All field overrides, automatic switching rules, and per-profile keybindings will be cleared. The profile name stays intact and inherits the general settings.",
        "Reset Profile",
    )
}

/// Confirm resetting all settings in `config.toml` to defaults.
pub fn confirm_reset_all_settings(owner: Option<HWND>) -> bool {
    confirm_destructive(
        owner,
        "Reset All Settings to Defaults?",
        "All settings, profiles, triggers, link rules, and keybindings in config.toml will be replaced with defaults. Custom colour scheme files in themes/ are kept. This cannot be undone.",
        "Reset All",
    )
}

/// Confirm resetting send-to-terminal bindings (global or per-profile).
pub fn confirm_reset_send_bindings(owner: Option<HWND>, profile: Option<&str>) -> bool {
    match profile {
        Some(name) => confirm_destructive(
            owner,
            "Reset Profile Keybindings?",
            &format!("All send-to-terminal keybindings in profile “{name}” will be removed."),
            "Reset",
        ),
        None => confirm_destructive(
            owner,
            "Reset Send Bindings?",
            "All custom send-to-terminal bindings will be removed and the default Ctrl+Left and Ctrl+Right word movement bindings will be restored. Other custom keyboard shortcuts will be kept.",
            "Reset",
        ),
    }
}

/// Confirm resetting `[keybindings]` and `[keys] prefix`. When `profile_count > 0`, shows a
/// checkbox "Also reset keybindings in all profiles (N)" (unchecked by default). Returns
/// `Some(include_profiles)` when confirmed, `None` when cancelled.
pub fn confirm_reset_keybindings(owner: Option<HWND>, profile_count: usize) -> Option<bool> {
    let title = wide("pytty");
    let instruction = wide("Reset Keybindings to Defaults?");
    let content = wide(
        "All entries in [keybindings] will be cleared and the prefix key will be reset to its default.",
    );
    let accept = wide("Reset Keybindings");
    let verify = (profile_count > 0).then(|| {
        let suffix = if profile_count == 1 {
            "1 profile".to_owned()
        } else {
            format!("{profile_count} profiles")
        };
        wide(&format!(
            "Also reset keybindings in all profiles ({suffix})"
        ))
    });
    let buttons = [TASKDIALOG_BUTTON {
        nButtonID: ID_DELETE,
        pszButtonText: pcwstr(&accept),
    }];
    let config = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: owner.unwrap_or_default(),
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_POSITION_RELATIVE_TO_WINDOW,
        dwCommonButtons: TDCBF_CANCEL_BUTTON,
        pszWindowTitle: pcwstr(&title),
        Anonymous1: TASKDIALOGCONFIG_0 {
            pszMainIcon: TD_WARNING_ICON,
        },
        pszMainInstruction: pcwstr(&instruction),
        pszContent: pcwstr(&content),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: IDCANCEL.0,
        pszVerificationText: verify.as_ref().map_or(PCWSTR::null(), |v| pcwstr(v)),
        ..Default::default()
    };
    let mut pressed = 0;
    let mut checked = windows::core::BOOL(0);
    // SAFETY: modal dialog; all wide buffers outlive the call.
    match unsafe {
        TaskDialogIndirect(
            &config,
            Some(&mut pressed),
            None,
            verify.is_some().then_some(&mut checked),
        )
    } {
        Ok(()) if pressed == ID_DELETE => Some(checked.as_bool()),
        _ => None,
    }
}

/// The question before an entry of a list goes (`remove_entry_text`). True when the user chose
/// to remove it.
pub fn confirm_remove(owner: Option<HWND>, heading: &str, text: &str) -> bool {
    confirm_destructive(owner, heading, text, "Remove")
}

/// A warning with the button `accept` and Cancel, which is the default.
fn confirm_destructive(owner: Option<HWND>, heading: &str, text: &str, accept: &str) -> bool {
    let instruction = wide(heading);
    let content = wide(text);
    let delete_label = wide(accept);
    let buttons = [TASKDIALOG_BUTTON {
        nButtonID: ID_DELETE,
        pszButtonText: pcwstr(&delete_label),
    }];
    let pressed = show(TASKDIALOGCONFIG {
        hwndParent: owner.unwrap_or_default(),
        dwCommonButtons: TDCBF_CANCEL_BUTTON,
        Anonymous1: TASKDIALOGCONFIG_0 {
            pszMainIcon: TD_WARNING_ICON,
        },
        pszMainInstruction: pcwstr(&instruction),
        pszContent: pcwstr(&content),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        // Cancel is the default: Enter must not delete by accident.
        nDefaultButton: IDCANCEL.0,
        ..Default::default()
    });
    pressed == Some(ID_DELETE)
}

/// The question of the core before a fix of a config problem that removes settings without a
/// fault (`FixConfirmation`). True when the user chose to remove.
pub fn confirm_fix(owner: Option<HWND>, confirm: &pytty_core::config::FixConfirmation) -> bool {
    let instruction = wide(&confirm.heading);
    let content = wide(&confirm.body);
    let accept = wide(confirm.accept);
    let buttons = [TASKDIALOG_BUTTON {
        nButtonID: ID_DELETE,
        pszButtonText: pcwstr(&accept),
    }];
    let pressed = show(TASKDIALOGCONFIG {
        hwndParent: owner.unwrap_or_default(),
        dwCommonButtons: TDCBF_CANCEL_BUTTON,
        Anonymous1: TASKDIALOGCONFIG_0 {
            pszMainIcon: TD_WARNING_ICON,
        },
        pszMainInstruction: pcwstr(&instruction),
        pszContent: pcwstr(&content),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        // Cancel is the default: Enter must not remove by accident.
        nDefaultButton: IDCANCEL.0,
        ..Default::default()
    });
    pressed == Some(ID_DELETE)
}

/// The question of the core before a close ends running programs (`ClosePrompt`). True
/// when the user chose to proceed.
pub fn confirm_close(owner: Option<HWND>, prompt: &pytty_core::ClosePrompt) -> bool {
    let instruction = wide(&prompt.heading);
    let content = wide(&prompt.body);
    let close_label = wide(prompt.confirm);
    let buttons = [TASKDIALOG_BUTTON {
        nButtonID: ID_CLOSE,
        pszButtonText: pcwstr(&close_label),
    }];
    let pressed = show(TASKDIALOGCONFIG {
        hwndParent: owner.unwrap_or_default(),
        dwCommonButtons: TDCBF_CANCEL_BUTTON,
        Anonymous1: TASKDIALOGCONFIG_0 {
            pszMainIcon: TD_WARNING_ICON,
        },
        pszMainInstruction: pcwstr(&instruction),
        pszContent: pcwstr(&content),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        // Cancel is the default: Enter must not end programs by accident.
        nDefaultButton: IDCANCEL.0,
        ..Default::default()
    });
    pressed == Some(ID_CLOSE)
}

/// "Allow Reading the Clipboard?" for an OSC 52 read. True when the user chose Allow;
/// Esc and closing the dialog deny.
pub fn allow_clipboard_read(owner: Option<HWND>) -> bool {
    let instruction = wide("Allow Reading the Clipboard?");
    let content = wide("A program in this terminal asks to read your clipboard (OSC 52).");
    let allow = wide("Allow");
    let deny = wide("Deny");
    let buttons = [
        TASKDIALOG_BUTTON {
            nButtonID: ID_ALLOW,
            pszButtonText: pcwstr(&allow),
        },
        TASKDIALOG_BUTTON {
            nButtonID: ID_DENY,
            pszButtonText: pcwstr(&deny),
        },
    ];
    let pressed = show(TASKDIALOGCONFIG {
        hwndParent: owner.unwrap_or_default(),
        Anonymous1: TASKDIALOGCONFIG_0 {
            pszMainIcon: TD_WARNING_ICON,
        },
        pszMainInstruction: pcwstr(&instruction),
        pszContent: pcwstr(&content),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        // Deny is the default: Enter must not give the clipboard away by accident.
        nDefaultButton: ID_DENY,
        ..Default::default()
    });
    pressed == Some(ID_ALLOW)
}

/// The answer to an import offer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportChoice {
    Import,
    /// Not now (also closing the dialog).
    Later,
    /// Never offer it again (first launch only).
    Never,
}

/// An "Import from ..." question.
pub struct ImportOffer<'a> {
    pub instruction: &'a str,
    pub summary: &'a str,
    /// Under "Show details".
    pub details: &'a str,
    /// Called when the "Show the exact changes" link is clicked.
    pub show_changes: &'a dyn Fn(),
    /// First launch: offers "Don't ask again" and says where to find the import later.
    pub first_launch: bool,
}

/// Asks whether to import; the app icon, since the question is about pytty itself.
pub fn import_offer(owner: HWND, hinstance: HINSTANCE, offer: &ImportOffer<'_>) -> ImportChoice {
    let instruction = wide(offer.instruction);
    let content = if offer.first_launch {
        format!("{}\n\nYou can import later from Settings.", offer.summary)
    } else {
        offer.summary.to_owned()
    };
    let content = wide(&content);
    let details = wide(offer.details);
    let show_details = wide("Show details");
    let hide_details = wide("Hide details");
    let footer = wide("<a href=\"changes\">Show the exact changes</a>");
    let (import, later, never) = (wide("Import"), wide("Not now"), wide("Don't ask again"));
    let mut buttons = vec![
        TASKDIALOG_BUTTON {
            nButtonID: ID_IMPORT,
            pszButtonText: pcwstr(&import),
        },
        TASKDIALOG_BUTTON {
            nButtonID: ID_NOT_NOW,
            pszButtonText: pcwstr(&later),
        },
    ];
    if offer.first_launch {
        buttons.push(TASKDIALOG_BUTTON {
            nButtonID: ID_NEVER,
            pszButtonText: pcwstr(&never),
        });
    }
    let pressed = show(TASKDIALOGCONFIG {
        hwndParent: owner,
        hInstance: hinstance,
        dwFlags: TDF_ENABLE_HYPERLINKS,
        Anonymous1: TASKDIALOGCONFIG_0 {
            // MAKEINTRESOURCE(IDI_APP) from `hInstance`.
            pszMainIcon: PCWSTR(std::ptr::without_provenance(1)),
        },
        pszMainInstruction: pcwstr(&instruction),
        pszContent: pcwstr(&content),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: ID_IMPORT,
        pszExpandedInformation: pcwstr(&details),
        pszExpandedControlText: pcwstr(&hide_details),
        pszCollapsedControlText: pcwstr(&show_details),
        pszFooter: pcwstr(&footer),
        pfCallback: Some(link_clicked),
        // The callback's `lprefdata`: points at `offer.show_changes`, alive for the call.
        lpCallbackData: &raw const offer.show_changes as isize,
        ..Default::default()
    });
    match pressed {
        Some(ID_IMPORT) => ImportChoice::Import,
        Some(ID_NEVER) => ImportChoice::Never,
        _ => ImportChoice::Later,
    }
}

/// The task dialog callback of `import_offer`: runs `show_changes` for the footer link.
unsafe extern "system" fn link_clicked(
    _hwnd: HWND,
    msg: TASKDIALOG_NOTIFICATIONS,
    _wparam: WPARAM,
    _lparam: LPARAM,
    data: isize,
) -> HRESULT {
    if msg == TDN_HYPERLINK_CLICKED {
        // SAFETY: `data` is `lpCallbackData` from `import_offer`, a `&&dyn Fn()` that outlives
        // the modal dialog.
        let show_changes = unsafe { *(data as *const &dyn Fn()) };
        show_changes();
    }
    HRESULT(0)
}

/// A message with an OK button: an error, else information.
pub fn notice(owner: HWND, instruction: &str, content: &str, error: bool) {
    let instruction = wide(instruction);
    let content = wide(content);
    show(TASKDIALOGCONFIG {
        hwndParent: owner,
        dwCommonButtons: TDCBF_OK_BUTTON,
        Anonymous1: TASKDIALOGCONFIG_0 {
            pszMainIcon: if error {
                TD_ERROR_ICON
            } else {
                TD_INFORMATION_ICON
            },
        },
        pszMainInstruction: pcwstr(&instruction),
        pszContent: pcwstr(&content),
        ..Default::default()
    });
}
