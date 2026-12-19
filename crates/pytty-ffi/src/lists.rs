//! List options for settings UIs: what the items are called, and the items of a value.

use std::ffi::{c_char, c_void};

use pytty_core::ConfigValue;
use pytty_core::config::schema::ListLabels;

use crate::{c_string, owned_string, read_str};

pub type PyTTYListItemCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, item: *const c_char)>;

/// The title of item `index` (from 0) of the list option `key`: "Path to command", then
/// "Argument 1", "Argument 2" for a command (`terminal.command`, `profiles.<name>.command`),
/// "Family 1" for `font.fallback`, "Item 1" for an unknown key (owned,
/// `pytty_string_free`).
///
/// # Safety
/// `key` is NULL or a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_list_item_title(key: *const c_char, index: usize) -> *mut c_char {
    let key = unsafe { read_str(key) }.unwrap_or_default();
    owned_string(&ListLabels::of(key).title(index))
}

/// The label of the button that adds an item to the `count` items of the list option `key`:
/// "Add Path to Command" for an empty command, "Add Argument" (owned, `pytty_string_free`).
///
/// # Safety
/// `key` is NULL or a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_list_add_label(key: *const c_char, count: usize) -> *mut c_char {
    let key = unsafe { read_str(key) }.unwrap_or_default();
    owned_string(&ListLabels::of(key).add(count))
}

/// Calls `callback` with each item of `literal`, a list of strings as a TOML literal, as
/// `PyTTYConfigOption` gives values (`["/bin/zsh", "-l"]`); the item is valid during the
/// call. Nothing for another value.
///
/// # Safety
/// `literal` is NULL or a valid string; `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_list_items(
    literal: *const c_char,
    callback: PyTTYListItemCallback,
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
/// `pytty_app_set_config`; owned, `pytty_string_free`. NULL items are skipped.
///
/// # Safety
/// `items` points to `count` strings (each NULL or NUL-terminated); `default_value` is NULL
/// or a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_list_value(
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
    owned_string(&pytty_core::config::schema::list_value(&items, &default).to_string())
}

/// Calls `callback` with the name and the value of each variable of `literal`, a table of
/// strings as a TOML literal, as `PyTTYConfigOption` gives values of the `ENVIRONMENT` kind
/// (`{ EDITOR = "vim" }`); both valid during the call. Nothing for another value.
///
/// # Safety
/// `literal` is NULL or a valid string; `callback` is valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_table_items(
    literal: *const c_char,
    callback: crate::PyTTYTextPairCallback,
    userdata: *mut c_void,
) {
    let (Some(literal), Some(callback)) = (unsafe { read_str(literal) }, callback) else {
        return;
    };
    let Some(pairs) = ConfigValue::parse(literal)
        .ok()
        .and_then(|value| value.as_variables())
    else {
        return;
    };
    for (name, value) in pairs {
        let (name, value) = (c_string(&name), c_string(&value));
        // SAFETY: guaranteed by the caller.
        unsafe { callback(userdata, name.as_ptr(), value.as_ptr()) };
    }
}

/// The TOML literal of a table of strings with `count` `names` and `values`, for
/// `pytty_app_set_config`: `{ EDITOR = "vim" }` (owned, `pytty_string_free`). Empty for no
/// variable, which removes the key.
///
/// # Safety
/// `names` and `values` point to `count` valid strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_table_literal(
    names: *const *const c_char,
    values: *const *const c_char,
    count: usize,
) -> *mut c_char {
    let pairs = (0..count)
        .map(|i| {
            // SAFETY: guaranteed by the caller.
            let (name, value) = unsafe { (read_str(*names.add(i)), read_str(*values.add(i))) };
            (
                name.unwrap_or_default().to_owned(),
                value.unwrap_or_default().to_owned(),
            )
        })
        .collect::<Vec<_>>();
    if pairs.is_empty() {
        return owned_string("");
    }
    owned_string(&ConfigValue::variables(pairs).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_goes_to_a_literal() {
        let names = [c"A".as_ptr(), c"B-C".as_ptr()];
        let values = [c"1".as_ptr(), c"say \"hi\"".as_ptr()];
        let raw = unsafe { pytty_table_literal(names.as_ptr(), values.as_ptr(), 2) };
        let text = unsafe { std::ffi::CStr::from_ptr(raw) }
            .to_str()
            .unwrap()
            .to_owned();
        unsafe { crate::pytty_string_free(raw) };
        assert_eq!(
            ConfigValue::parse(&text),
            Ok(ConfigValue::Table(vec![
                ("A".into(), "1".into()),
                ("B-C".into(), "say \"hi\"".into())
            ]))
        );
    }
}
