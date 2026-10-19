//! Task dialogs (the Windows dialog for questions with real choices).

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Controls::{
    TASKDIALOG_BUTTON, TASKDIALOGCONFIG, TASKDIALOGCONFIG_0, TDCBF_CANCEL_BUTTON,
    TDF_ALLOW_DIALOG_CANCELLATION, TDF_POSITION_RELATIVE_TO_WINDOW, TaskDialogIndirect,
};
use windows::core::PCWSTR;

use super::util::{log, pcwstr, wide};

/// `TD_WARNING_ICON`: `MAKEINTRESOURCEW(-1)`.
const WARNING_ICON: PCWSTR = PCWSTR(std::ptr::without_provenance(0xFFFF));
const ID_CLOSE: i32 = 100;

/// "Close <what>?" with the programs that would end. True when the user chose to close.
pub fn confirm_close(owner: Option<HWND>, what: &str, count: usize, programs: &[String]) -> bool {
    let title = wide("kukka");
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
    let config = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: owner.unwrap_or_default(),
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_POSITION_RELATIVE_TO_WINDOW,
        dwCommonButtons: TDCBF_CANCEL_BUTTON,
        pszWindowTitle: pcwstr(&title),
        Anonymous1: TASKDIALOGCONFIG_0 {
            pszMainIcon: WARNING_ICON,
        },
        pszMainInstruction: pcwstr(&instruction),
        pszContent: pcwstr(&content),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        // Cancel is the default: Enter must not end programs by accident.
        nDefaultButton: windows::Win32::UI::WindowsAndMessaging::IDCANCEL.0,
        ..Default::default()
    };
    let mut pressed = 0;
    // SAFETY: modal dialog; every string and the button array outlive the call.
    match unsafe { TaskDialogIndirect(&config, Some(&mut pressed), None, None) } {
        Ok(()) => pressed == ID_CLOSE,
        Err(err) => {
            log!("task dialog failed: {err}");
            false
        }
    }
}
