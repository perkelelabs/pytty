//! Config problems for the banner of each terminal window and for the problem list of the
//! Settings window. The core decides the words, the fix of each problem and the buttons of
//! the banner (`kukka_core::config::ConfigProblem`, `ProblemBanner`), so every frontend shows
//! the same.

use std::ffi::{CString, c_char, c_void};

use kukka_core::config::{BannerMore, ConfigProblem, ProblemBanner};

use crate::app::{KukkaApp, app};
use crate::{c_string, read_str};

/// One config problem. Strings valid during the callback; an empty string means "none".
#[repr(C)]
pub struct KukkaConfigProblem {
    /// `path:line:column: message`, as the banner shows it. It names the problem for
    /// `kukka_app_fix_config_problem`.
    pub text: *const c_char,
    /// The problem in the problem list: the message with a capital letter.
    pub title: *const c_char,
    /// The line below the title in the list, such as "Line 5: `size = 40`".
    pub subtitle: *const c_char,
    /// The label of the fix button: "Remove", "Reset to the Default" or "Reset to the General
    /// Setting". Empty: the problem has no fix (show no button).
    pub fix_label: *const c_char,
    /// What the fix removes, for the tooltip of its button.
    pub fix_description: *const c_char,
    /// Not empty: ask with this heading, `confirm_body` and a button `confirm_accept`
    /// (destructive) next to Cancel before the fix.
    pub confirm_heading: *const c_char,
    pub confirm_body: *const c_char,
    pub confirm_accept: *const c_char,
    /// The key of the option that the problem is about (`font.size`,
    /// `profiles.work.font_size`): the problem list leads to its row. Empty: none.
    pub option: *const c_char,
}

/// The second button of the config problem banner.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KukkaBannerMore {
    /// Open the config file (`open_config`): the banner has the only problem.
    OpenConfiguration,
    /// Show the problem list of the Settings window: there are more problems.
    ShowProblems,
}

/// The config problem banner. Strings valid during the callback.
#[repr(C)]
pub struct KukkaConfigBanner {
    /// The first problem, and "(and N more)" for the others.
    pub text: *const c_char,
    /// The first problem: its fix is the fix button of the banner.
    pub first: KukkaConfigProblem,
    pub more: KukkaBannerMore,
    /// "Open Configuration" or "Show Problems".
    pub more_label: *const c_char,
}

pub type KukkaConfigProblemCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, problem: *const KukkaConfigProblem)>;

pub type KukkaConfigBannerCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, banner: *const KukkaConfigBanner)>;

/// The strings of one `KukkaConfigProblem`, alive while it is in use.
struct ProblemStrings([CString; 9]);

impl ProblemStrings {
    fn of(problem: &ConfigProblem) -> Self {
        let fix = problem.fix.as_ref();
        let confirm = fix.and_then(|fix| fix.confirm.as_ref());
        Self([
            c_string(&problem.text()),
            c_string(&problem.title()),
            c_string(&problem.subtitle().unwrap_or_default()),
            c_string(fix.map_or("", |fix| fix.label)),
            c_string(fix.map_or("", |fix| fix.description.as_str())),
            c_string(confirm.map_or("", |c| c.heading.as_str())),
            c_string(confirm.map_or("", |c| c.body.as_str())),
            c_string(confirm.map_or("", |c| c.accept)),
            c_string(problem.option.as_deref().unwrap_or_default()),
        ])
    }

    fn c(&self) -> KukkaConfigProblem {
        let [
            text,
            title,
            subtitle,
            fix_label,
            fix_description,
            confirm_heading,
            confirm_body,
            confirm_accept,
            option,
        ] = &self.0;
        KukkaConfigProblem {
            text: text.as_ptr(),
            title: title.as_ptr(),
            subtitle: subtitle.as_ptr(),
            fix_label: fix_label.as_ptr(),
            fix_description: fix_description.as_ptr(),
            confirm_heading: confirm_heading.as_ptr(),
            confirm_body: confirm_body.as_ptr(),
            confirm_accept: confirm_accept.as_ptr(),
            option: option.as_ptr(),
        }
    }
}

/// Calls `callback` for each config problem, in the order of the banner, for the problem
/// list of the Settings window (`Workspace::config_problems`). While the file has a syntax
/// error there is only that problem. Call it again after `CONFIG_RELOADED` and
/// `CONFIG_FAILED`: the list updates live.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread); `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_config_problems(
    app: *mut KukkaApp,
    callback: KukkaConfigProblemCallback,
    userdata: *mut c_void,
) {
    let app = unsafe { self::app(app) };
    let Some(callback) = callback else { return };
    for problem in app.ws.config_problems() {
        let strings = ProblemStrings::of(&problem);
        let c = strings.c();
        // SAFETY: guaranteed by the caller.
        unsafe { callback(userdata, &c) };
    }
}

/// Calls `callback` once with the config problem banner of every terminal window (the
/// hotkey window too); not at all when the config has no problems: hide the banner then.
/// Call it after `CONFIG_RELOADED` and `CONFIG_FAILED`.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread); `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_config_banner(
    app: *mut KukkaApp,
    callback: KukkaConfigBannerCallback,
    userdata: *mut c_void,
) {
    let app = unsafe { self::app(app) };
    let Some(callback) = callback else { return };
    let problems = app.ws.config_problems();
    let Some(banner) = ProblemBanner::of(&problems) else {
        return;
    };
    let first = ProblemStrings::of(&problems[0]);
    let text = c_string(&banner.text);
    let more_label = c_string(banner.more.label());
    let c = KukkaConfigBanner {
        text: text.as_ptr(),
        first: first.c(),
        more: match banner.more {
            BannerMore::OpenConfiguration => KukkaBannerMore::OpenConfiguration,
            BannerMore::ShowProblems => KukkaBannerMore::ShowProblems,
        },
        more_label: more_label.as_ptr(),
    };
    // SAFETY: guaranteed by the caller.
    unsafe { callback(userdata, &c) };
}

/// Applies the fix of the config problem whose `KukkaConfigProblem::text` is `problem`: it
/// removes the entry from the config file and applies the file (`CONFIG_RELOADED` follows,
/// for the banner of every window and the problem list). Ask first when the problem has a
/// `confirm_heading`. On failure returns false and, if `error` is not NULL, stores an owned
/// message there (`kukka_string_free`): the problem is gone, or the file changed since the
/// problem was shown (kukka then reads the file again and writes nothing).
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread); `problem` is a valid string; `error` is NULL or
/// writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_fix_config_problem(
    app: *mut KukkaApp,
    problem: *const c_char,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    // SAFETY: guaranteed by the caller.
    let fail = |message: &str| unsafe { crate::fail(error, message) };
    let Some(text) = (unsafe { read_str(problem) }) else {
        return fail("the problem must be UTF-8");
    };
    let fix = app
        .ws
        .config_problems()
        .into_iter()
        .find(|p| p.text() == text)
        .and_then(|p| p.fix);
    let Some(fix) = fix else {
        return fail("this problem is gone or has no fix");
    };
    match app.ws.fix_config_problem(&fix) {
        Ok(()) => true,
        Err(err) => fail(&err.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::CStr;

    use super::*;

    #[test]
    fn a_problem_crosses_with_its_fix() {
        let config = kukka_core::Config::parse(
            "[[triggers]]\nregex = 'x'\naction = \"notfiy\"\n",
            Some(std::path::Path::new("c.toml")),
        )
        .unwrap();
        let problem = config.problem(&config.load_problems()[0]);
        let strings = ProblemStrings::of(&problem);
        let c = strings.c();
        let read = |p: *const c_char| unsafe { CStr::from_ptr(p) }.to_str().unwrap().to_owned();
        assert_eq!(read(c.text), problem.text());
        assert_eq!(read(c.fix_label), "Remove");
        assert_eq!(read(c.confirm_heading), "Remove trigger 1?");
        assert_eq!(read(c.confirm_accept), "Remove");
        assert_eq!(read(c.option), "");
    }
}
