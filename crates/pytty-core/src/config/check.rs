//! The check of a config file against the schema (ADR 0004). pytty skips each entry that it
//! cannot use and applies the rest of the file: an unknown key or section, a value of the
//! wrong type, a number out of its range, a value that the kind of its option does not
//! take. Each skipped entry gets a problem with its location. Only a TOML syntax error
//! stops the whole file.
//!
//! The check has no list of keys of its own. serde reads each entry alone (the config
//! structs have `deny_unknown_fields`), and the schema gives the ranges of the numbers and
//! the words of a problem.

use toml::{Table, Value};

use super::diagnostic::dotted_key;
use super::problems::{Removal, RemovalKind, shown};
use super::profiles;
use super::schema::{ConfigValue, OptionKind, PercentOrCount, validate};
use super::{Config, ConfigDiagnostic};

/// An entry of the file that pytty skipped.
#[derive(Debug)]
pub(super) struct Skipped {
    /// Table names, then the key; an item of a list is its index (`triggers.2.colr`).
    pub keys: Vec<String>,
    pub message: String,
    /// What a fix of the problem removes: the entry, or the whole item of a list.
    pub removal: Removal,
}

/// What pytty skipped of a file.
#[derive(Debug, Default)]
pub(super) struct Skips {
    pub entries: Vec<Skipped>,
    /// The items that went from each list of tables (`triggers`, `links.rules`, `links.open`,
    /// `profiles.<name>.when`): the path of the list and the indexes in the file, in order.
    pub items: Vec<(Vec<String>, Vec<usize>)>,
}

/// A step from a table or a list into one of its entries.
#[derive(Clone, Debug)]
enum Step {
    Key(String),
    Item(usize),
}

/// Reads config `text` without the entries that pytty cannot use. Only a syntax error fails.
pub(super) fn read(text: &str) -> Result<(Config, Skips), ConfigDiagnostic> {
    let mut table: Table = toml::from_str(text)
        .map_err(|err| ConfigDiagnostic::at_span(err.message(), text, err.span()))?;
    let mut skips = Skips::default();
    if deserialize(&table).is_err() {
        check_table(&mut table, &mut Vec::new(), &mut skips);
    }
    let mut config = deserialize(&table)?;
    let out_of_range = out_of_range(&config, &table);
    if !out_of_range.is_empty() {
        for problem in out_of_range {
            remove(&mut table, &problem.removal.keys);
            skips.entries.push(problem);
        }
        config = deserialize(&table)?;
    }
    Ok((config, skips))
}

fn deserialize(table: &Table) -> Result<Config, ConfigDiagnostic> {
    // Through the text: a key of a table of numbers (`palette_overrides`) reads from TOML
    // text only.
    toml::from_str(&table.to_string()).map_err(|err| ConfigDiagnostic::new(err.message()))
}

/// Whether `Config` reads the entry `value` at `path` when the file has nothing else.
fn probe(path: &[Step], value: Value) -> Result<(), String> {
    let mut value = value;
    for step in path.iter().rev() {
        value = match step {
            Step::Key(key) => Value::Table(Table::from_iter([(key.clone(), value)])),
            Step::Item(_) => Value::Array(vec![value]),
        };
    }
    let Value::Table(table) = value else {
        return Ok(());
    };
    deserialize(&table).map(drop).map_err(|d| d.message)
}

/// Removes the entries of `table` at `path` that `Config` cannot read.
fn check_table(table: &mut Table, path: &mut Vec<Step>, skips: &mut Skips) {
    let keys: Vec<String> = table.keys().cloned().collect();
    for key in keys {
        path.push(Step::Key(key.clone()));
        if let Some(value) = table.get_mut(&key)
            && !check_entry(value, path, skips)
        {
            table.remove(&key);
        }
        path.pop();
    }
}

/// Checks the entry `value` at `path`: a table keeps its good entries, a list of tables its
/// good items, and any other entry that `Config` cannot read goes. Returns whether the entry
/// stays.
fn check_entry(value: &mut Value, path: &mut Vec<Step>, skips: &mut Skips) -> bool {
    let Err(error) = probe(path, value.clone()) else {
        return true;
    };
    let empty = match value {
        Value::Table(_) => Some(Value::Table(Table::new())),
        Value::Array(items) if !items.is_empty() && items.iter().all(Value::is_table) => {
            Some(Value::Array(Vec::new()))
        }
        _ => None,
    };
    if empty.is_some_and(|empty| probe(path, empty).is_ok()) {
        match value {
            Value::Table(table) => check_table(table, path, skips),
            Value::Array(items) => check_items(items, path, skips),
            _ => {}
        }
        return true;
    }
    let (message, kind) = describe(path, value, &error);
    skips.entries.push(Skipped {
        keys: keys(path),
        message,
        removal: Removal::new(keys(path), value, kind, None),
    });
    false
}

/// Removes the items of a list of tables that `Config` cannot read. An item with a fault goes
/// as a whole: a trigger or a rule without one of its settings does something other than its
/// author wrote, and can match more than they want.
fn check_items(items: &mut Vec<Value>, path: &mut Vec<Step>, skips: &mut Skips) {
    let mut skipped = Vec::new();
    for (index, item) in std::mem::take(items).into_iter().enumerate() {
        path.push(Step::Item(index));
        match probe(path, item.clone()) {
            Ok(()) => items.push(item),
            Err(error) => {
                skips.entries.push(item_problem(path, &item, &error));
                skipped.push(index);
            }
        }
        path.pop();
    }
    if !skipped.is_empty() {
        skips.items.push((keys(path), skipped));
    }
}

/// The problem of an item that goes: at its first field that `Config` cannot read alone. Its
/// fix removes the whole item.
fn item_problem(path: &mut Vec<Step>, item: &Value, error: &str) -> Skipped {
    let (noun, name) = item_name(path);
    let consequence = format!("pytty ignores this {noun}");
    let item_keys = keys(path);
    let removal = |fault: Option<&str>| {
        let kind = RemovalKind::Item {
            name: name.clone(),
            noun,
        };
        Removal::new(item_keys.clone(), item, kind, fault.map(str::to_owned))
    };
    let fields = item.as_table().into_iter().flatten();
    for (field, value) in fields {
        path.push(Step::Key(field.clone()));
        let fault = probe(path, value.clone()).err();
        let keys = keys(path);
        path.pop();
        if let Some(error) = fault {
            let message = if is_unknown(&error) {
                format!("unknown setting `{field}` in {name}: {consequence}")
            } else {
                format!(
                    "`{field}` in {name} {}: {consequence}",
                    plain(&error, value)
                )
            };
            return Skipped {
                keys,
                message,
                removal: removal(Some(field)),
            };
        }
    }
    Skipped {
        keys: keys(path),
        message: format!("{name} {}: {consequence}", plain(error, item)),
        removal: removal(None),
    }
}

/// The noun of the items of the list that holds the item at `path`, and the name of the
/// item: ("trigger", "trigger 2").
fn item_name(path: &[Step]) -> (&'static str, String) {
    let Some((Step::Item(index), list)) = path.split_last() else {
        return ("item", "the item".to_owned());
    };
    let number = index + 1;
    match str_keys(list).as_slice() {
        ["triggers"] => ("trigger", format!("trigger {number}")),
        ["links", "rules"] => ("link rule", format!("link rule {number}")),
        ["links", "open"] => ("rule", format!("rule {number} of Open Links")),
        ["profiles", name, "when"] => (
            "rule",
            format!("rule {number} of {}", header(&["profiles", name])),
        ),
        names => ("item", format!("item {number} of {}", header(names))),
    }
}

/// The problem of an entry that goes, which is not an item of a list, and what kind of entry
/// its fix removes.
fn describe(path: &[Step], value: &Value, error: &str) -> (String, RemovalKind) {
    let Some((Step::Key(name), parent)) = path.split_last() else {
        return (plain(error, value), RemovalKind::Entry);
    };
    if is_unknown(error) {
        let message = match (parent.is_empty(), value) {
            (true, Value::Table(_)) => {
                format!("unknown section [{name}]: pytty ignores it and the settings in it")
            }
            (true, _) => format!("unknown setting `{name}`: pytty ignores it"),
            (false, _) => {
                let key = dotted_key(&str_keys(path));
                let hint = REPLACED
                    .iter()
                    .find(|(replaced, _)| *replaced == key)
                    .map(|(_, hint)| format!("; {hint}"))
                    .unwrap_or_default();
                format!(
                    "unknown setting `{name}` in {}: pytty ignores it{hint}",
                    header(&str_keys(parent))
                )
            }
        };
        return (message, RemovalKind::Unknown);
    }
    let what = what(path);
    // The one table whose keys are numbers.
    if str_keys(parent).last() == Some(&"palette_overrides") && name.parse::<u8>().is_err() {
        let message = format!("{what} is not a colour of the palette, 0 to 255: pytty ignores it");
        return (message, RemovalKind::Entry);
    }
    match option_kind(path) {
        Some((kind, consequence)) => (
            format!("{what} {}: {consequence}", reason(kind, value)),
            RemovalKind::Option {
                profile: is_profile(path),
            },
        ),
        None => (
            format!("{what} {}: pytty ignores it", plain(error, value)),
            RemovalKind::Entry,
        ),
    }
}

/// Whether `path` is in a profile.
fn is_profile(path: &[Step]) -> bool {
    matches!(path.first(), Some(Step::Key(key)) if key == "profiles")
}

/// The entry at `path` as a person finds it in the file: `` `size` in [font] ``.
fn what(path: &[Step]) -> String {
    let names = str_keys(path);
    match names.split_last() {
        Some((name, [])) => format!("`{name}`"),
        Some((name, parent)) => format!("`{name}` in {}", header(parent)),
        None => String::new(),
    }
}

/// Keys that pytty once had, with what replaces them.
const REPLACED: &[(&str, &str)] = &[("hotkey.size", "use height and width in its place")];

/// Whether serde says that the key is not a field of its table.
fn is_unknown(error: &str) -> bool {
    error.starts_with("unknown field")
}

/// The kind of the option at `path` and what applies when pytty skips it: an option of a
/// section or a field of a profile.
fn option_kind(path: &[Step]) -> Option<(OptionKind, &'static str)> {
    let names = str_keys(path);
    if let ["profiles", _, field @ ..] = names.as_slice() {
        let (kind, general) = profiles::field_kind(&field.join("."))?;
        let consequence = if general {
            "the profile uses the general setting"
        } else {
            "pytty ignores it"
        };
        return Some((kind, consequence));
    }
    let key = names.join(".");
    let option = Config::schema().into_iter().find(|o| o.key == key)?;
    Some((option.kind, "pytty uses the default"))
}

/// Why `value` does not fit an option of `kind`.
fn reason(kind: OptionKind, value: &Value) -> String {
    if let OptionKind::PercentOrCount { .. } = kind
        && let Some(Err(message)) = config_value(value).map(|v| PercentOrCount::from_value(&v))
    {
        return format!("is wrong ({message})");
    }
    format!("must be {}, not {}", expected(kind), shown(value))
}

/// What a value of an option of `kind` is, in plain words.
fn expected(kind: OptionKind) -> String {
    match kind {
        OptionKind::Bool => "true or false".into(),
        OptionKind::Integer { min, max } => format!("a whole number from {min} to {max}"),
        OptionKind::Float { min, max } => format!("a number from {min} to {max}"),
        OptionKind::Choice(choices) => {
            let names: Vec<String> = choices.iter().map(|c| format!("\"{}\"", c.value)).collect();
            format!("one of {}", names.join(", "))
        }
        OptionKind::TextList | OptionKind::ColorList => {
            "a list in square brackets, such as [\"a\", \"b\"]".into()
        }
        OptionKind::Table | OptionKind::Environment => {
            "a table in braces, such as { NAME = \"value\" }".into()
        }
        OptionKind::PercentOrCount { unit } => {
            format!("a percentage in quotes such as \"40%\", or a number of {unit} such as 30")
        }
        OptionKind::Text
        | OptionKind::Color
        | OptionKind::FontFamily
        | OptionKind::Shortcut
        | OptionKind::ColorScheme
        | OptionKind::Profile => "text in quotes".into(),
    }
}

/// serde's words for a value that `Config` cannot read, in plain words, for an entry that is
/// not an option (an entry of `[keybindings]`, a field of a trigger).
fn plain(error: &str, value: &Value) -> String {
    if let Some(rest) = error.strip_prefix("invalid type: ")
        && let Some((_, wanted)) = rest.split_once(", expected ")
    {
        let wanted = match wanted {
            "a string" => "text in quotes",
            "a boolean" => "true or false",
            "a sequence" => "a list in square brackets",
            "u8" | "u16" | "u32" | "u64" | "i64" => "a whole number",
            "f32" | "f64" => "a number",
            other if other == "a map" || other.starts_with("struct ") => "a table",
            other => other,
        };
        return format!("must be {wanted}, not {}", shown(value));
    }
    // "unknown variant `notfiy`, expected one of `highlight`, `notify`"
    if error.starts_with("unknown variant ") {
        let names: Vec<String> = error
            .split('`')
            .skip(1)
            .step_by(2)
            .skip(1)
            .map(|name| format!("\"{name}\""))
            .collect();
        return format!("must be one of {}, not {}", names.join(", "), shown(value));
    }
    format!("cannot be read ({error})")
}

fn config_value(value: &Value) -> Option<ConfigValue> {
    ConfigValue::parse(&value.to_string()).ok()
}

/// The numbers of the file that are outside the range of their option, as problems. serde
/// reads the type; only the schema knows the range.
fn out_of_range(config: &Config, table: &Table) -> Vec<Skipped> {
    let general = config.options().into_iter().map(|option| {
        let keys: Vec<String> = option.key.split('.').map(str::to_owned).collect();
        (keys, option.kind, option.value, "pytty uses the default")
    });
    let profile = config.profiles.keys().flat_map(|name| {
        config.profile_options(name).into_iter().map(move |option| {
            let (_, field) = profiles::split_profile_key(&option.key).unwrap_or_default();
            let keys = ["profiles", name.as_str()]
                .into_iter()
                .chain(field.split('.'))
                .map(str::to_owned)
                .collect();
            (
                keys,
                option.kind,
                option.value,
                "the profile uses the general setting",
            )
        })
    });
    let mut out = Vec::new();
    for (keys, kind, value, consequence) in general.chain(profile) {
        if !matches!(kind, OptionKind::Integer { .. } | OptionKind::Float { .. }) {
            continue;
        }
        let Some(written) = get(table, &keys) else {
            continue;
        };
        if validate(kind, value).is_err() {
            let path: Vec<Step> = keys.iter().cloned().map(Step::Key).collect();
            let fix = RemovalKind::Option {
                profile: is_profile(&path),
            };
            out.push(Skipped {
                message: format!("{} {}: {consequence}", what(&path), reason(kind, written)),
                removal: Removal::new(keys.clone(), written, fix, None),
                keys,
            });
        }
    }
    out
}

fn get<'a>(table: &'a Table, keys: &[String]) -> Option<&'a Value> {
    let (last, parents) = keys.split_last()?;
    let mut table = table;
    for key in parents {
        table = table.get(key)?.as_table()?;
    }
    table.get(last)
}

fn remove(table: &mut Table, keys: &[String]) {
    let Some((last, parents)) = keys.split_last() else {
        return;
    };
    let mut table = table;
    for key in parents {
        match table.get_mut(key).and_then(Value::as_table_mut) {
            Some(inner) => table = inner,
            None => return,
        }
    }
    table.remove(last);
}

fn keys(path: &[Step]) -> Vec<String> {
    path.iter()
        .map(|step| match step {
            Step::Key(key) => key.clone(),
            Step::Item(index) => index.to_string(),
        })
        .collect()
}

fn str_keys(path: &[Step]) -> Vec<&str> {
    path.iter()
        .map(|step| match step {
            Step::Key(key) => key.as_str(),
            Step::Item(_) => "",
        })
        .collect()
}

/// A table as its header in the file: `[hotkey]`, `[profiles."My Work"]`.
fn header(names: &[&str]) -> String {
    format!("[{}]", dotted_key(names))
}
