//! The Program field of a rule of Open Links: the installed programs for a kind of link, and
//! the command for a program that the user chose. The table of programs is
//! `pytty_core::link_programs`. `pytty_editor_problem` checks a command.

use std::ffi::{c_char, c_void};

use pytty_core::Platform;
use pytty_core::config::{LinkKind, LinkOpener};
use pytty_core::link_programs::{self, ProgramChoice};

use crate::editors::program_state;
use crate::{c_string, read_str};

/// One program. Strings valid during the callback.
#[repr(C)]
pub struct PyTTYLinkProgram {
    /// The name in the menu; NULL for a program that is not known.
    pub name: *const c_char,
    /// The `program` of the rule.
    pub command: *const c_char,
    /// The `open` of the rule. NULL: keep the current value (it is not known if the program
    /// needs a terminal).
    pub open: *const c_char,
}

pub type PyTTYLinkProgramCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, program: *const PyTTYLinkProgram)>;

/// The fields of a `PyTTYLinkProgram`.
struct Program {
    name: Option<&'static str>,
    command: String,
    open: Option<&'static str>,
}

impl From<ProgramChoice> for Program {
    fn from(choice: ProgramChoice) -> Self {
        Self {
            name: Some(choice.name),
            open: Some(choice.open()),
            command: choice.command,
        }
    }
}

/// The program that the user chose: a known program, or the command that starts `path`.
fn chosen(platform: Platform, kind: LinkKind, path: &str) -> Program {
    if let Some(choice) = link_programs::program_for_path(platform, kind, path) {
        return choice.into();
    }
    let command = link_programs::chosen_command(platform, path);
    let is_app = command != pytty_core::editors::program_command(path);
    Program {
        name: None,
        command,
        open: is_app.then_some(LinkOpener::Program.as_str()),
    }
}

/// # Safety
/// `callback` is valid.
unsafe fn call(
    callback: unsafe extern "C" fn(*mut c_void, *const PyTTYLinkProgram),
    userdata: *mut c_void,
    program: &Program,
) {
    let name = program.name.map(c_string);
    let command = c_string(&program.command);
    let open = program.open.map(c_string);
    let c = PyTTYLinkProgram {
        name: name.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
        command: command.as_ptr(),
        open: open.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
    };
    // SAFETY: guaranteed by the caller.
    unsafe { callback(userdata, &c) };
}

/// The kind of link of a rule that has `kind` (NULL: its default).
///
/// # Safety
/// `kind` is NULL or a valid string.
unsafe fn link_kind(kind: *const c_char) -> Option<LinkKind> {
    match unsafe { read_str(kind) } {
        Some(kind) => LinkKind::from_value(kind),
        None => Some(LinkKind::default()),
    }
}

/// Calls `callback` for each known program that is installed (found in `PATH` or at its usual
/// place), in the order of the menu. `kind` is the `kind` of the rule (NULL: its default);
/// nothing for another text.
///
/// # Safety
/// `kind` is NULL or a valid string; `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_installed_link_programs(
    kind: *const c_char,
    callback: PyTTYLinkProgramCallback,
    userdata: *mut c_void,
) {
    let (Some(kind), Some(callback)) = (unsafe { link_kind(kind) }, callback) else {
        return;
    };
    for choice in link_programs::installed_programs(Platform::current(), kind, program_state) {
        // SAFETY: guaranteed by the caller.
        unsafe { call(callback, userdata, &choice.into()) };
    }
}

/// Calls `callback` once with the values of the rule for `program`, a path or an app bundle that
/// the user chose: those of the known program for this `kind`, else the command that starts it
/// (`name` NULL). A command without a placeholder gets the link at its end. `kind` as for
/// `pytty_installed_link_programs`.
///
/// # Safety
/// `kind` and `program` are NULL or valid strings; `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_link_program_for_path(
    kind: *const c_char,
    program: *const c_char,
    callback: PyTTYLinkProgramCallback,
    userdata: *mut c_void,
) {
    let (kind, program) = unsafe { (link_kind(kind), read_str(program)) };
    if let (Some(kind), Some(program), Some(callback)) = (kind, program, callback) {
        let program = chosen(Platform::current(), kind, program);
        // SAFETY: guaranteed by the caller.
        unsafe { call(callback, userdata, &program) };
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::CStr;

    use super::*;

    /// The name, the command and the `open` of a program.
    type Values = (Option<String>, String, Option<String>);

    unsafe extern "C" fn collect(userdata: *mut c_void, program: *const PyTTYLinkProgram) {
        let text = |s: *const c_char| {
            (!s.is_null()).then(|| unsafe { CStr::from_ptr(s) }.to_str().unwrap().to_owned())
        };
        let found = unsafe { &mut *userdata.cast::<Vec<Values>>() };
        let program = unsafe { &*program };
        found.push((
            text(program.name),
            text(program.command).unwrap(),
            text(program.open),
        ));
    }

    fn installed(kind: Option<&CStr>) -> Vec<Values> {
        let mut found: Vec<Values> = Vec::new();
        let kind = kind.map_or(std::ptr::null(), CStr::as_ptr);
        unsafe { pytty_installed_link_programs(kind, Some(collect), (&raw mut found).cast()) };
        found
    }

    fn for_path(kind: &CStr, program: &CStr) -> Vec<Values> {
        let mut found: Vec<Values> = Vec::new();
        unsafe {
            pytty_link_program_for_path(
                kind.as_ptr(),
                program.as_ptr(),
                Some(collect),
                (&raw mut found).cast(),
            )
        };
        found
    }

    fn values(name: Option<&str>, command: &str, open: Option<&str>) -> Values {
        (
            name.map(str::to_owned),
            command.to_owned(),
            open.map(str::to_owned),
        )
    }

    #[test]
    fn the_installed_programs_of_a_kind() {
        let files = installed(Some(c"file"));
        let less = values(Some("less"), "less -+F {path}", Some("window"));
        assert!(files.contains(&less), "{files:?}");
        assert_eq!(installed(Some(c"folder")), []);
        assert_eq!(installed(Some(c"page")), [], "not a kind");
        assert_eq!(installed(None), installed(Some(c"web")));
    }

    #[test]
    fn the_values_for_a_chosen_program() {
        let glow = c"/opt/homebrew/bin/glow";
        assert_eq!(
            for_path(c"file", glow),
            [values(
                Some("Glow (Markdown)"),
                "/opt/homebrew/bin/glow -p {path}",
                Some("window")
            )]
        );
        assert_eq!(
            for_path(c"web", glow),
            [values(None, "/opt/homebrew/bin/glow", None)],
            "not known for this kind"
        );
        assert_eq!(for_path(c"page", glow), [], "not a kind");
    }

    #[test]
    fn a_chosen_app_is_no_program_of_the_terminal() {
        let chosen = |kind, path| {
            let program = chosen(Platform::MacOs, kind, path);
            (program.name, program.command, program.open)
        };
        assert_eq!(
            chosen(LinkKind::Web, "/Applications/Safari.app"),
            (
                Some("Safari"),
                "open -a /Applications/Safari.app {url}".to_owned(),
                Some("program")
            )
        );
        assert_eq!(
            chosen(LinkKind::File, "/Applications/My App.app"),
            (
                None,
                "open -a '/Applications/My App.app'".to_owned(),
                Some("program")
            )
        );
    }
}
