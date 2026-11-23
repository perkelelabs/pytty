//! List options for settings UIs: what the items are called, and the items of a value.

use std::ffi::{c_char, c_void};

use kukka_core::ConfigValue;
use kukka_core::config::schema::ListLabels;

use crate::{c_string, owned_string, read_str};

pub type KukkaListItemCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, item: *const c_char)>;

/// The title of item `index` (from 0) of the list option `key`: "Path to command", then
/// "Argument 1", "Argument 2" for a command (`terminal.command`, `profiles.<name>.command`),
/// "Family 1" for `font.fallback`, "Item 1" for an unknown key (owned,
/// `kukka_string_free`).
///
/// # Safety
/// `key` is NULL or a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_list_item_title(key: *const c_char, index: usize) -> *mut c_char {
    let key = unsafe { read_str(key) }.unwrap_or_default();
    owned_string(&ListLabels::of(key).title(index))
}

/// The label of the button that adds an item to the `count` items of the list option `key`:
/// "Add Path to Command" for an empty command, "Add Argument" (owned, `kukka_string_free`).
///
/// # Safety
/// `key` is NULL or a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_list_add_label(key: *const c_char, count: usize) -> *mut c_char {
    let key = unsafe { read_str(key) }.unwrap_or_default();
    owned_string(&ListLabels::of(key).add(count))
}

/// Calls `callback` with each item of `literal`, a list of strings as a TOML literal, as
/// `KukkaConfigOption` gives values (`["/bin/zsh", "-l"]`); the item is valid during the
/// call. Nothing for another value.
///
/// # Safety
/// `literal` is NULL or a valid string; `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_list_items(
    literal: *const c_char,
    callback: KukkaListItemCallback,
    userdata: *mut c_void,
) {
    let (Some(literal), Some(callback)) = (unsafe { read_str(literal) }, callback) else {
        return;
    };
    let Ok(ConfigValue::List(items)) = ConfigValue::parse(literal) else {
        return;
    };
    for item in items {
        let item = c_string(&item);
        // SAFETY: guaranteed by the caller.
        unsafe { callback(userdata, item.as_ptr()) };
    }
}
