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

/// The value to write for the `count` items of a list option whose default is the TOML
/// literal `default_value` (`config::schema::list_value`): the items trimmed, without empty
/// ones. A TOML literal (`["/bin/zsh", "-l"]`, or `[]` when the default has items and no
/// item is left), or an empty string for no items: the key goes. Pass it to
/// `kukka_app_set_config`; owned, `kukka_string_free`. NULL items are skipped.
///
/// # Safety
/// `items` points to `count` strings (each NULL or NUL-terminated); `default_value` is NULL
/// or a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn kukka_list_value(
    items: *const *const c_char,
    count: usize,
    default_value: *const c_char,
) -> *mut c_char {
    let items: Vec<String> = (0..count)
        .filter_map(|i| unsafe { read_str(*items.add(i)) }.map(str::to_owned))
        .collect();
    let default = unsafe { read_str(default_value) }
        .and_then(|d| ConfigValue::parse(d).ok())
        .unwrap_or(ConfigValue::Unset);
    owned_string(&kukka_core::config::schema::list_value(&items, &default).to_string())
}
