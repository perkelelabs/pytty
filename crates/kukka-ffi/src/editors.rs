//! The editor chooser of a settings window (`links.editor`): the installed editors, the
//! check of a command, and the command for a program that the user chose. The table of
//! editors is `kukka_core::editors`; programs are looked for in this process's `PATH`.

use std::ffi::{c_char, c_void};

use kukka_core::Platform;
use kukka_core::editors::{self, EditorChoice};

use crate::{c_string, owned_string, read_str};

/// One editor. Strings valid during the callback.
#[repr(C)]
pub struct KukkaEditor {
    /// The name in the menu; NULL for a program that is no known editor.
    pub name: *const c_char,
    /// The `links.editor` value.
    pub command: *const c_char,
    /// The `links.editor_in_terminal` value. Not for a program that is no known editor:
    /// keep the current value then.
    pub in_terminal: bool,
}

pub type KukkaEditorCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, editor: *const KukkaEditor)>;

pub(crate) fn program_state(program: &str) -> editors::ProgramState {
    editors::program_state(program, std::env::var_os("PATH").as_deref())
}

/// Calls `callback` with `name` (NULL when `None`), `command` and `in_terminal`.
///
/// # Safety
/// `callback` is valid.
unsafe fn call(
    callback: unsafe extern "C" fn(*mut c_void, *const KukkaEditor),
    userdata: *mut c_void,
    name: Option<&str>,
    command: &str,
    in_terminal: bool,
) {
    let name = name.map(c_string);
    let command = c_string(command);
    let editor = KukkaEditor {
        name: name.as_ref().map_or(std::ptr::null(), |n| n.as_ptr()),
        command: command.as_ptr(),
        in_terminal,
    };
    // SAFETY: guaranteed by the caller.
    unsafe { callback(userdata, &editor) };
}

/// Calls `callback` for each known editor that is installed (found in `PATH` or at its
/// usual place), in the order of the menu.
///
/// # Safety
/// `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_installed_editors(
    callback: KukkaEditorCallback,
    userdata: *mut c_void,
) {
    let Some(callback) = callback else { return };
    for EditorChoice {
        name,
        command,
        in_terminal,
    } in editors::installed_editors(Platform::current(), program_state)
    {
        // SAFETY: guaranteed by the caller.
        unsafe { call(callback, userdata, Some(name), &command, in_terminal) };
    }
}

/// Why `command` cannot be the `links.editor` value or the `program` of a rule of Open Links, for
/// example "Cannot find the program “x”" (owned, `kukka_string_free`); NULL when it can run (or it
/// is empty: the system's handler).
///
/// # Safety
/// `command` is NULL or a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_editor_problem(command: *const c_char) -> *mut c_char {
    let command = unsafe { read_str(command) }.unwrap_or_default();
    match editors::check_command(command, program_state) {
        Ok(()) => std::ptr::null_mut(),
        Err(problem) => owned_string(&problem),
    }
}

/// Calls `callback` once with the `links.editor` value for `program`, a path that the user
/// chose: the command of the known editor with a program of that name (with its
/// `in_terminal`), else the quoted program alone (`name` NULL). Nothing for NULL.
///
/// # Safety
/// `program` is NULL or a valid string; `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_editor_for_program(
    program: *const c_char,
    callback: KukkaEditorCallback,
    userdata: *mut c_void,
) {
    let (Some(program), Some(callback)) = (unsafe { read_str(program) }, callback) else {
        return;
    };
    // SAFETY: guaranteed by the caller.
    unsafe {
        match editors::editor_for_program(Platform::current(), program) {
            Some(choice) => call(
                callback,
                userdata,
                Some(choice.name),
                &choice.command,
                choice.in_terminal,
            ),
            None => call(
                callback,
                userdata,
                None,
                &editors::program_command(program),
                false,
            ),
        }
    }
}
