//! Task dialogs (the Windows dialog for questions with real choices).

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, WPARAM};
use windows::Win32::UI::Controls::{
    TASKDIALOG_BUTTON, TASKDIALOG_NOTIFICATIONS, TASKDIALOGCONFIG, TASKDIALOGCONFIG_0,
    TD_ERROR_ICON, TD_INFORMATION_ICON, TD_WARNING_ICON, TDCBF_CANCEL_BUTTON, TDCBF_OK_BUTTON,
    TDF_ALLOW_DIALOG_CANCELLATION, TDF_ENABLE_HYPERLINKS, TDF_POSITION_RELATIVE_TO_WINDOW,
    TDN_HYPERLINK_CLICKED, TaskDialogIndirect,
};
use windows::Win32::UI::WindowsAndMessaging::IDCANCEL;
use windows::core::{HRESULT, PCWSTR};

use super::util::{log, pcwstr, wide};

const ID_CLOSE: i32 = 100;
const ID_IMPORT: i32 = 101;
const ID_NOT_NOW: i32 = 102;
const ID_NEVER: i32 = 103;
const ID_ALLOW: i32 = 104;
const ID_DENY: i32 = 105;
const ID_DELETE: i32 = 106;

/// Shows `config` with the window title "kukka"; the pressed button, or None if the dialog
/// failed.
fn show(mut config: TASKDIALOGCONFIG) -> Option<i32> {
    let title = wide("kukka");
    config.cbSize = size_of::<TASKDIALOGCONFIG>() as u32;
    config.pszWindowTitle = pcwstr(&title);
    // By value: TASKDIALOGCONFIG is packed, `|=` would borrow the field unaligned.
    let flags = config.dwFlags;
    config.dwFlags = flags | TDF_ALLOW_DIALOG_CANCELLATION | TDF_POSITION_RELATIVE_TO_WINDOW;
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

/// "Delete “<name>”?" with what else the delete changes (`ProfileUses::delete_text`). True
/// when the user chose to delete.
pub fn confirm_delete_profile(owner: Option<HWND>, name: &str, text: &str) -> bool {
    confirm_destructive(owner, &format!("Delete “{name}”?"), text, "Delete")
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
pub fn confirm_fix(owner: Option<HWND>, confirm: &kukka_core::config::FixConfirmation) -> bool {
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

/// "Close <what>?" with the programs that would end. True when the user chose to close.
pub fn confirm_close(owner: Option<HWND>, what: &str, count: usize, programs: &[String]) -> bool {
    let instruction = wide(&format!("Close {what}?"));
    let running = if count == 1 {
        "A program is still running".to_owned()
    } else {
        format!("{count} programs are still running")
    };
    let list = if programs.is_empty() {
        String::new()
    } else {
        format!(": {}", programs.join(", "))
    };
    let content = wide(&format!(
        "{running}{list}. Closing ends {}.",
        if count == 1 { "it" } else { "them" }
    ));
    let close_label = wide(&format!("Close {what}"));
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

/// Asks whether to import; the app icon, since the question is about kukka itself.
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
