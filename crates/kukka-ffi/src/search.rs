//! The find bar: literal or regex search of a pane's screen and scrollback.

use std::ffi::c_char;

use kukka_core::{SearchCase, SearchCover, SearchQuery, SearchStatus};

use crate::app::{KukkaApp, app, pane};
use crate::read_str;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KukkaSearchCase {
    /// Ignore case unless the pattern has an uppercase letter.
    Smart,
    Sensitive,
    Insensitive,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct KukkaSearchStatus {
    pub total_matches: u64,
    /// Selected match counted from the newest (0 is the newest); -1 for none.
    pub selected: i64,
    /// More than 100 000 matches; only the newest are kept.
    pub truncated: bool,
}

impl From<SearchStatus> for KukkaSearchStatus {
    fn from(s: SearchStatus) -> Self {
        Self {
            total_matches: s.total_matches as u64,
            selected: s.selected.map_or(-1, |i| i as i64),
            truncated: s.truncated,
        }
    }
}

/// Searches `pane` for `pattern` and highlights every match (drawn by the renderer); an
/// empty pattern closes the search. Call it on every edit of the find field. An invalid
/// regex returns false and, when `error` is not NULL, an owned message there
/// (`kukka_string_free`); the previous search stays.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread); `pattern` is a valid string; `status` and
/// `error` are NULL or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_search(
    app: *mut KukkaApp,
    pane: u64,
    pattern: *const c_char,
    regex: bool,
    case: KukkaSearchCase,
    status: *mut KukkaSearchStatus,
    error: *mut *mut c_char,
) -> bool {
    let app = unsafe { self::app(app) };
    let query = SearchQuery {
        pattern: unsafe { read_str(pattern) }.unwrap_or_default().to_owned(),
        regex,
        case: match case {
            KukkaSearchCase::Smart => SearchCase::Smart,
            KukkaSearchCase::Sensitive => SearchCase::Sensitive,
            KukkaSearchCase::Insensitive => SearchCase::Insensitive,
        },
    };
    match app.ws.search_query(self::pane(pane), &query) {
        Ok(s) => {
            if !status.is_null() {
                // SAFETY: guaranteed by the caller.
                unsafe { *status = s.into() };
            }
            true
        }
        Err(err) => {
            let message = match err {
                kukka_core::Error::Vt(kukka_vt_error) => kukka_vt_error.to_string(),
                other => other.to_string(),
            };
            // SAFETY: guaranteed by the caller.
            unsafe { crate::fail(error, &message) }
        }
    }
}

/// The match count and selection now, including matches in output that arrived since the
/// search started. Cheap when nothing new arrived; call it after frames while the bar is open.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_search_status(
    app: *mut KukkaApp,
    pane: u64,
) -> KukkaSearchStatus {
    unsafe { self::app(app) }
        .ws
        .session(self::pane(pane))
        .and_then(|s| s.search_status().ok())
        .map(Into::into)
        .unwrap_or(KukkaSearchStatus {
            total_matches: 0,
            selected: -1,
            truncated: false,
        })
}

/// The find bar shows over the top right corner of `pane` (ADR 0003): it hides what is right
/// of `left` and above `bottom`, in device pixels from the top left corner of the pane's
/// surface. Find next and previous then scroll the selected match clear of it where the
/// scrollback permits. `present` false (the bar closed) clears the cover.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_set_search_cover(
    app: *mut KukkaApp,
    pane: u64,
    left: u32,
    bottom: u32,
    present: bool,
) {
    if let Some(session) = unsafe { self::app(app) }.ws.session(self::pane(pane)) {
        session.set_search_cover(present.then_some(SearchCover { left, bottom }));
    }
}

/// The selected match of `pane` shows under the find bar: the frontend makes the bar
/// translucent. Check it after a search update, a new query, a new cover and a scroll.
///
/// # Safety
/// `app` is a live `KukkaApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_app_search_match_covered(app: *mut KukkaApp, pane: u64) -> bool {
    unsafe { self::app(app) }
        .ws
        .session(self::pane(pane))
        .is_some_and(|s| s.search_match_covered())
}
