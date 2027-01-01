//! The config file on disk: loading, editing single options while keeping the user's
//! comments and formatting, atomic writes, and the hot-reload watcher.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use notify_debouncer_mini::notify::{RecommendedWatcher, RecursiveMode};
use notify_debouncer_mini::{DebounceEventResult, Debouncer, new_debouncer};
use parking_lot::Mutex;

use super::problems::FixChange;
use super::schema::validate;
use super::{Config, ConfigError, ConfigValue, OptionKind, TEMPLATE, schemes};
use crate::shortcuts::KeybindingEdit;

/// The config file. Cheap to clone; clones share what was last read or written, which is
/// how the watcher skips changes that leave the text as it was, including pytty's own
/// writes (no self-triggered reloads).
#[derive(Clone, Debug)]
pub struct ConfigFile {
    path: PathBuf,
    /// The text of the config in effect (or of the last failed attempt).
    seen: Arc<Mutex<Option<String>>>,
}

impl ConfigFile {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            seen: Arc::default(),
        }
    }

    /// The file at the platform location ([`Config::default_path`]).
    pub fn at_default_path() -> Option<Self> {
        Config::default_path().map(Self::new)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The colour scheme directory, `themes/` next to the file.
    pub fn themes_dir(&self) -> PathBuf {
        Config::themes_dir(&self.path)
    }

    /// Read and parse the file; a missing file is the default config.
    pub fn load(&self) -> Result<Config, ConfigError> {
        let text = self.read()?;
        *self.seen.lock() = text.clone();
        self.parse(text.as_deref())
    }

    /// Write the commented template unless the file exists.
    pub fn create_if_missing(&self) -> Result<(), ConfigError> {
        if self.path.exists() {
            return Ok(());
        }
        write_atomically(&self.path, TEMPLATE)
    }

    /// Set one option (`font.size`, `theme.dark`, a field of a profile such as
    /// `profiles.work.cwd`...) in the file, keeping its comments and
    /// formatting; [`ConfigValue::Unset`] removes the key, restoring the default. A missing
    /// file is created from the commented template first. The value is checked against the
    /// schema (a colour scheme or a profile that it names must exist); nothing is written
    /// otherwise. The entries that pytty skips ([`Config::load_problems`]) stay as they are,
    /// but for the entry of `key`: the new value replaces it. Returns the new config; apply
    /// it directly, the watcher will not report this write.
    pub fn set(&self, key: &str, value: impl Into<ConfigValue>) -> Result<Config, ConfigError> {
        if let Some((profile, field)) = super::profiles::split_profile_key(key) {
            return self.set_profile_field(key, &profile, &field, value.into());
        }
        let invalid = |message: String| ConfigError::Invalid {
            key: key.to_owned(),
            message,
        };
        let option = Config::schema()
            .into_iter()
            .find(|o| o.key == key)
            .ok_or_else(|| invalid("no such option".into()))?;
        let value = self.checked(option.kind, value.into()).map_err(invalid)?;

        let keys: Vec<&str> = key.split('.').collect();
        self.edit_document(|doc| {
            if option.kind == OptionKind::Profile
                && let Some(name) = value.as_str()
                && !super::profiles::has_profile(doc, name)
            {
                return Err(invalid(format!("no profile named `{name}`")));
            }
            edit(doc, &keys, value.to_toml()).map_err(invalid)
        })
    }

    /// Change entries of `[keybindings]` (see [`crate::shortcuts`]) like [`ConfigFile::set`]
    /// changes an option: comments and formatting stay, and so do the entries that pytty
    /// skips.
    /// A set entry goes to the end of the table (a later entry is shown first), below the
    /// comments that end the table, and keeps the comment after its value.
    pub fn set_keybindings(&self, edits: &[KeybindingEdit]) -> Result<Config, ConfigError> {
        self.edit_document(|doc| {
            for change in edits {
                let keys = ["keybindings", change.chord.as_str()];
                let invalid = |message| ConfigError::Invalid {
                    key: "keybindings".to_owned(),
                    message,
                };
                // A set entry goes to the end, with the comment after its value.
                let old_decor = keybinding_decor(doc, &change.chord);
                if old_decor.is_some() {
                    keep_comments_of(doc, &keys);
                    edit(doc, &keys, None).map_err(invalid)?;
                }
                if let Some(action) = change.action.as_deref() {
                    let mut value = toml_keybinding_value(action);
                    if let Some(decor) = old_decor {
                        *value.decor_mut() = decor;
                    }
                    edit(doc, &keys, Some(value)).map_err(invalid)?;
                    move_trailing_comments_to(doc, &keys);
                }
            }
            Ok(())
        })
    }

    /// Clear `[keybindings]` and reset `[keys] prefix` to its default. When `include_profiles`
    /// is true, also clear `[profiles.<name>.keybindings]` on every profile.
    pub fn reset_keybindings(&self, include_profiles: bool) -> Result<Config, ConfigError> {
        self.edit_document(|doc| {
            let invalid = |message| ConfigError::Invalid {
                key: "keybindings".to_owned(),
                message,
            };
            if doc.get("keybindings").is_some() {
                remove_entry(doc, &["keybindings".to_owned()]).map_err(invalid)?;
            }
            if doc
                .get("keys")
                .and_then(toml_edit::Item::as_table_like)
                .and_then(|t| t.get("prefix"))
                .is_some()
            {
                remove_entry(doc, &["keys".to_owned(), "prefix".to_owned()]).map_err(invalid)?;
            }
            if include_profiles {
                let profile_names: Vec<String> = doc
                    .get("profiles")
                    .and_then(toml_edit::Item::as_table_like)
                    .map(|t| t.iter().map(|(k, _)| k.to_owned()).collect())
                    .unwrap_or_default();
                for name in profile_names {
                    let has_kb = doc
                        .get("profiles")
                        .and_then(toml_edit::Item::as_table_like)
                        .and_then(|p| p.get(&name))
                        .and_then(toml_edit::Item::as_table_like)
                        .and_then(|p| p.get("keybindings"))
                        .is_some();
                    if has_kb {
                        remove_entry(
                            doc,
                            &["profiles".to_owned(), name, "keybindings".to_owned()],
                        )
                        .map_err(invalid)?;
                    }
                }
            }
            Ok(())
        })
    }

    /// Replace `config.toml` atomically with `config_template.toml` (`TEMPLATE`), keeping any
    /// custom colour schemes in `themes/`.
    pub fn reset_to_defaults(&self) -> Result<Config, ConfigError> {
        self.write_text(TEMPLATE)
    }

    /// `value` checked against `kind`: a colour scheme that it names must exist.
    pub(super) fn checked(
        &self,
        kind: OptionKind,
        value: ConfigValue,
    ) -> Result<ConfigValue, String> {
        let value = validate(kind, value)?;
        if kind == OptionKind::ColorScheme
            && let Some(name) = value.as_str()
        {
            schemes::find_scheme(name, Some(&self.themes_dir()))?;
        }
        Ok(value)
    }

    /// Read the file (the template when it is missing), change it with `change`, check that
    /// it loads, and write it. A file with a syntax error is never written.
    pub(super) fn edit_document(
        &self,
        change: impl FnOnce(&mut toml_edit::DocumentMut) -> Result<(), ConfigError>,
    ) -> Result<Config, ConfigError> {
        let mut seen = self.seen.lock();
        let current = self.read()?;
        let original = current.as_deref().unwrap_or(TEMPLATE);
        let mut doc: toml_edit::DocumentMut =
            original.parse().map_err(|err: toml_edit::TomlError| {
                ConfigError::Parse(
                    super::ConfigDiagnostic::at_span(err.message(), original, err.span())
                        .in_file(Some(&self.path)),
                )
            })?;
        change(&mut doc)?;
        let text = doc.to_string();
        let config = self.parse(Some(&text))?;
        write_atomically(&self.path, &text)?;
        *seen = Some(text);
        Ok(config)
    }

    /// Apply the fix of a config problem ([`super::ConfigProblem::fix`]): remove its entry
    /// from the file, as it is now. Only when the file still has that faulty entry at that
    /// place; else [`ConfigError::Changed`] and nothing is written. The comments and blank
    /// lines above the entry stay, and so does the rest of the file. Returns the new config;
    /// apply it directly, the watcher will not report this write.
    pub fn fix(&self, fix: &super::ProblemFix) -> Result<Config, ConfigError> {
        let removal = match &fix.change {
            FixChange::Remove(removal) => removal,
            FixChange::TurnPrefixOff => {
                let now = self.parse(self.read()?.as_deref())?;
                if now.prefix_problem().is_none() {
                    return Err(ConfigError::Changed);
                }
                return self.set("keys.prefix", ConfigValue::Text(String::new()));
            }
        };
        let invalid = |message: String| ConfigError::Invalid {
            key: removal.keys.join("."),
            message,
        };
        self.edit_document(|doc| {
            // The same check as a load, on the text that the edit changes.
            let now = Config::parse(&doc.to_string(), Some(&self.path))?;
            if !now.source.removals.contains(removal) {
                return Err(ConfigError::Changed);
            }
            remove_entry(doc, &removal.keys).map_err(invalid)
        })
    }

    /// Replace the whole file with `text`, which must load (have no syntax error); written
    /// atomically, and the watcher skips it like [`ConfigFile::set`]. Returns the new config.
    pub fn write_text(&self, text: &str) -> Result<Config, ConfigError> {
        let config = self.parse(Some(text))?;
        let mut seen = self.seen.lock();
        write_atomically(&self.path, text)?;
        *seen = Some(text.to_owned());
        Ok(config)
    }

    /// Watch the file and call `on_change` (on the watcher's thread) after its text
    /// changes, with the new config or the error (keep the old config then). Editors that
    /// save by writing a new file and renaming it over the old one are handled, and so is
    /// a config that is a symlink (e.g. into a dotfiles repository).
    pub fn watch(
        &self,
        on_change: impl Fn(Result<Config, ConfigError>) + Send + 'static,
    ) -> notify_debouncer_mini::notify::Result<ConfigWatcher> {
        let dir = parent(&self.path);
        std::fs::create_dir_all(&dir).map_err(notify_debouncer_mini::notify::Error::io)?;
        if self.seen.lock().is_none() {
            *self.seen.lock() = self.read().ok().flatten();
        }
        // Watch the directory (renames replace the file) and, for a symlink, the target's.
        let mut watched: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut add = |path: &Path| {
            let dir = parent(path);
            // Event paths are canonical on some platforms (e.g. /private/var on macOS).
            let canonical = dir.canonicalize().unwrap_or_else(|_| dir.clone());
            let name = PathBuf::from(path.file_name().unwrap_or_default());
            if !watched.iter().any(|(d, n)| *d == canonical && *n == name) {
                watched.push((canonical, name));
            }
        };
        add(&self.path);
        if let Ok(target) = std::fs::canonicalize(&self.path) {
            add(&target);
        }
        let matches = watched.clone();
        let file = self.clone();
        let mut debouncer = new_debouncer(
            Duration::from_millis(50),
            move |result: DebounceEventResult| {
                let Ok(events) = result else { return };
                let ours = events.iter().any(|event| {
                    let name = event.path.file_name().map(Path::new);
                    matches.iter().any(|(dir, file_name)| {
                        name == Some(file_name.as_path())
                            && event.path.parent().is_some_and(|parent| {
                                parent == dir || parent.canonicalize().is_ok_and(|p| p == *dir)
                            })
                    })
                });
                if ours && let Some(result) = file.reload_if_changed() {
                    on_change(result);
                }
            },
        )?;
        for (dir, _) in &watched {
            debouncer
                .watcher()
                .watch(dir, RecursiveMode::NonRecursive)?;
        }
        Ok(ConfigWatcher {
            _debouncer: debouncer,
        })
    }

    /// Load the file if its text differs from what was last seen.
    fn reload_if_changed(&self) -> Option<Result<Config, ConfigError>> {
        let mut seen = self.seen.lock();
        let text = match self.read() {
            Ok(text) => text,
            Err(err) => return Some(Err(err)),
        };
        if *seen == text {
            return None;
        }
        seen.clone_from(&text);
        Some(self.parse(text.as_deref()))
    }

    fn read(&self) -> Result<Option<String>, ConfigError> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => Ok(Some(text)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(source) => Err(ConfigError::Read {
                path: self.path.clone(),
                source,
            }),
        }
    }

    fn parse(&self, text: Option<&str>) -> Result<Config, ConfigError> {
        match text {
            Some(text) => Config::parse(text, Some(&self.path)),
            None => Ok(Config::default()),
        }
    }
}

/// Keeps a [`ConfigFile::watch`] running; dropping it stops watching.
pub struct ConfigWatcher {
    _debouncer: Debouncer<RecommendedWatcher>,
}

fn parent(path: &Path) -> PathBuf {
    match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// Format a keybinding string for TOML: use a single-quoted literal string (`'...'`) when it
/// contains a backslash (and no single quote or control character) so `send_text:` escapes do
/// not double.
pub(crate) fn toml_keybinding_value(value: &str) -> toml_edit::Value {
    if value.contains('\\')
        && !value.contains('\'')
        && !value.chars().any(|c| (c as u32) < 0x20 || c == '\x7f')
        && let Ok(parsed) = format!("'{value}'").parse::<toml_edit::Value>()
    {
        return parsed;
    }
    toml_edit::Value::from(value)
}

/// Set (or with `None` remove) `keys` in `doc`, creating tables on the way. A replaced
/// value keeps its comments and spacing.
pub(crate) fn edit(
    doc: &mut toml_edit::DocumentMut,
    keys: &[&str],
    value: Option<toml_edit::Value>,
) -> Result<(), String> {
    let (leaf, parents) = keys.split_last().ok_or("empty key")?;
    // Comments at the end of the file belong to the last table; a table appended for a new
    // section goes after them, not above them.
    let trailing = doc.trailing().as_str().unwrap_or_default().to_owned();
    let mut moved_trailing = false;
    let mut table: &mut dyn toml_edit::TableLike = doc.as_table_mut();
    for (depth, name) in parents.iter().enumerate() {
        if table.get(name).is_none() {
            if value.is_none() {
                return Ok(());
            }
            let mut new = toml_edit::Table::new();
            if depth == 0 && !trailing.trim().is_empty() {
                new.decor_mut().set_prefix(format!("{trailing}\n"));
                moved_trailing = true;
            }
            table.insert(name, toml_edit::Item::Table(new));
        }
        table = table
            .get_mut(name)
            .and_then(toml_edit::Item::as_table_like_mut)
            .ok_or_else(|| format!("`{name}` in the file is not a table"))?;
    }
    match value {
        None => {
            table.remove(leaf);
        }
        Some(mut value) => match table.get_mut(leaf) {
            Some(toml_edit::Item::Value(old)) => {
                *value.decor_mut() = old.decor().clone();
                *old = value;
            }
            _ => {
                table.insert(leaf, toml_edit::Item::Value(value));
            }
        },
    }
    if moved_trailing {
        doc.set_trailing("");
    }
    if parents.is_empty() {
        keep_header_on_top(doc, leaf);
    }
    Ok(())
}

/// A table, an inline table, a list of tables or a list of `doc`, on the way to an entry.
enum Node<'a> {
    Table(&'a mut toml_edit::Table),
    Inline(&'a mut toml_edit::InlineTable),
    Tables(&'a mut toml_edit::ArrayOfTables),
    Array(&'a mut toml_edit::Array),
}

impl<'a> Node<'a> {
    fn of_item(item: &'a mut toml_edit::Item) -> Option<Self> {
        match item {
            toml_edit::Item::Table(table) => Some(Self::Table(table)),
            toml_edit::Item::ArrayOfTables(tables) => Some(Self::Tables(tables)),
            toml_edit::Item::Value(value) => Self::of_value(value),
            toml_edit::Item::None => None,
        }
    }

    fn of_value(value: &'a mut toml_edit::Value) -> Option<Self> {
        match value {
            toml_edit::Value::InlineTable(table) => Some(Self::Inline(table)),
            toml_edit::Value::Array(array) => Some(Self::Array(array)),
            _ => None,
        }
    }

    /// The entry `key` of this node; an item of a list by its index.
    fn child(self, key: &str) -> Option<Self> {
        match self {
            Self::Table(table) => Self::of_item(table.get_mut(key)?),
            Self::Inline(table) => Self::of_value(table.get_mut(key)?),
            Self::Tables(tables) => Some(Self::Table(tables.get_mut(key.parse().ok()?)?)),
            Self::Array(array) => Self::of_value(array.get_mut(key.parse().ok()?)?),
        }
    }
}

/// The lines above an entry that went, which have no place in its table: they go above the
/// first table header after `after` (a header position; `None`: the top-level keys), or to
/// the end of the file.
struct Orphan {
    lines: String,
    after: Option<isize>,
}

/// Remove the entry at `keys` (table names, then the key; an item of a list is its index)
/// from `doc`, with the comment at the end of its line. The comments and blank lines above it
/// stay: they go above the next entry of its table, or above the next table header.
pub(crate) fn remove_entry(
    doc: &mut toml_edit::DocumentMut,
    keys: &[String],
) -> Result<(), String> {
    let (last, parents) = keys.split_last().ok_or("empty key")?;
    let mut node = Node::Table(doc.as_table_mut());
    // The header of the lines of `node`: a value goes with them.
    let mut header = None;
    for key in parents {
        node = node.child(key).ok_or("the entry is not in the file")?;
        if let Node::Table(table) = &node
            && !table.is_implicit()
            && !table.is_dotted()
        {
            header = table.position();
        }
    }
    let orphan = remove_child(node, last, header).ok_or("the entry is not in the file")?;
    let Some(orphan) = orphan.filter(|o| o.lines.contains('#')) else {
        return Ok(());
    };
    let next = following_header(doc.as_table(), orphan.after);
    match next.and_then(|position| table_at(doc.as_table_mut(), position)) {
        Some(table) => {
            let old = table
                .decor()
                .prefix()
                .and_then(|p| p.as_str())
                .unwrap_or_default();
            let prefix = format!("{}{old}", orphan.lines);
            table.decor_mut().set_prefix(prefix);
        }
        None => {
            let trailing = format!(
                "{}{}",
                orphan.lines,
                doc.trailing().as_str().unwrap_or_default()
            );
            doc.set_trailing(trailing);
        }
    }
    Ok(())
}

/// Remove entry `key` of `node`. The lines above a value go above the next value of its
/// table when there is one; else they are the `Orphan`, as the lines above a table header.
/// `None` when there is no such entry.
fn remove_child(node: Node<'_>, key: &str, header: Option<isize>) -> Option<Option<Orphan>> {
    match node {
        Node::Table(table) => {
            let names: Vec<String> = table.iter().map(|(name, _)| name.to_owned()).collect();
            let index = names.iter().position(|name| name == key)?;
            let is_line = |item: &toml_edit::Item| match item {
                toml_edit::Item::Value(_) => true,
                toml_edit::Item::Table(table) => table.is_dotted(),
                _ => false,
            };
            if !is_line(table.get(key)?) {
                let (lines, after) = match table.remove(key)? {
                    toml_edit::Item::Table(removed) => {
                        (lines_above(removed.decor()), removed.position())
                    }
                    toml_edit::Item::ArrayOfTables(removed) => removed
                        .get(0)
                        .map(|first| (lines_above(first.decor()), first.position()))
                        .unwrap_or_default(),
                    _ => return Some(None),
                };
                return Some(Some(Orphan { lines, after }));
            }
            let lines = first_line(table, key).map(lines_above).unwrap_or_default();
            table.remove(key);
            let next = names[index + 1..]
                .iter()
                .find(|name| table.get(name).is_some_and(is_line));
            match next.and_then(|name| first_line_mut(table, name)) {
                Some(mut next) => {
                    let old = next
                        .leaf_decor()
                        .prefix()
                        .and_then(|p| p.as_str())
                        .unwrap_or_default()
                        .to_owned();
                    next.leaf_decor_mut().set_prefix(joined(&lines, &old));
                    Some(None)
                }
                None => Some(Some(Orphan {
                    lines,
                    after: header,
                })),
            }
        }
        Node::Inline(table) => table.remove(key).map(|_| None),
        Node::Tables(tables) => {
            let index: usize = key.parse().ok()?;
            let removed = tables.get(index)?;
            let orphan = Orphan {
                lines: lines_above(removed.decor()),
                after: removed.position(),
            };
            tables.remove(index);
            Some(Some(orphan))
        }
        Node::Array(array) => {
            let index: usize = key.parse().ok()?;
            let prefix = array.get(index)?.decor().prefix().cloned();
            array.remove(index);
            // The first item keeps the space after `[` as it was.
            if index == 0
                && let Some(next) = array.get_mut(0)
            {
                next.decor_mut().set_prefix(prefix.unwrap_or_default());
            }
            Some(None)
        }
    }
}

/// The decor of the first line of entry `name` of `table`: of its key, or for a dotted key
/// (`colors.foreground = "red"`) of its last key, which has the decor of the line.
fn first_line<'a>(table: &'a toml_edit::Table, name: &str) -> Option<&'a toml_edit::Decor> {
    match table.get(name)? {
        toml_edit::Item::Table(dotted) => first_line(dotted, dotted.iter().next()?.0),
        _ => table.key(name).map(toml_edit::Key::leaf_decor),
    }
}

/// The key that has the decor of the first line of entry `name` (see [`first_line`]).
fn first_line_mut<'a>(
    table: &'a mut toml_edit::Table,
    name: &str,
) -> Option<toml_edit::KeyMut<'a>> {
    if table.get(name)?.is_table() {
        let dotted = table.get_mut(name)?.as_table_mut()?;
        let first = dotted.iter().next()?.0.to_owned();
        return first_line_mut(dotted, &first);
    }
    table.key_mut(name)
}

/// The whole lines of a decor prefix: the comments and blank lines above an entry, without
/// the space before the entry on its own line.
fn lines_above(decor: &toml_edit::Decor) -> String {
    let prefix = decor.prefix().and_then(|p| p.as_str()).unwrap_or_default();
    prefix[..prefix.rfind('\n').map_or(0, |end| end + 1)].to_owned()
}

/// The prefix of the entry after a removed one: the lines above the removed entry, then its
/// own. A blank line above both stays one blank line.
fn joined(lines: &str, old: &str) -> String {
    if lines.contains('#') || !old.contains('\n') {
        format!("{lines}{old}")
    } else {
        old.to_owned()
    }
}

/// The position of the first table header after position `after` (`None`: the first one).
fn following_header(table: &toml_edit::Table, after: Option<isize>) -> Option<isize> {
    let mut positions = Vec::new();
    header_positions(table, &mut positions);
    positions
        .into_iter()
        .filter(|position| after.is_none_or(|after| *position > after))
        .min()
}

fn header_positions(table: &toml_edit::Table, out: &mut Vec<isize>) {
    for (_, item) in table.iter() {
        let tables: Vec<&toml_edit::Table> = match item {
            toml_edit::Item::Table(table) => vec![table],
            toml_edit::Item::ArrayOfTables(tables) => tables.iter().collect(),
            _ => Vec::new(),
        };
        for table in tables {
            if !table.is_implicit()
                && !table.is_dotted()
                && let Some(position) = table.position()
            {
                out.push(position);
            }
            header_positions(table, out);
        }
    }
}

/// The table with the header at `position`.
fn table_at(table: &mut toml_edit::Table, position: isize) -> Option<&mut toml_edit::Table> {
    for (_, item) in table.iter_mut() {
        let tables: Vec<&mut toml_edit::Table> = match item {
            toml_edit::Item::Table(table) => vec![table],
            toml_edit::Item::ArrayOfTables(tables) => tables.iter_mut().collect(),
            _ => Vec::new(),
        };
        for table in tables {
            if !table.is_implicit() && !table.is_dotted() && table.position() == Some(position) {
                return Some(table);
            }
            if let Some(found) = table_at(table, position) {
                return Some(found);
            }
        }
    }
    None
}

/// The decor of the value of `[keybindings]` entry `chord`, if the entry exists.
fn keybinding_decor(doc: &toml_edit::DocumentMut, chord: &str) -> Option<toml_edit::Decor> {
    doc.get("keybindings")?
        .as_table_like()?
        .get(chord)?
        .as_value()
        .map(|value| value.decor().clone())
}

/// Comments at the end of the file belong to the last table (the template ends with the
/// commented `[keybindings]`). A key added to that table goes below them, not above.
fn move_trailing_comments_to(doc: &mut toml_edit::DocumentMut, keys: &[&str; 2]) {
    let trailing = doc.trailing().as_str().unwrap_or_default().to_owned();
    if trailing.trim().is_empty() {
        return;
    }
    let last = doc
        .as_table()
        .iter()
        .filter_map(|(name, item)| Some((name, item.as_table()?.position()?)))
        .max_by_key(|(_, position)| *position)
        .map(|(name, _)| name.to_owned());
    if last.as_deref() != Some(keys[0]) {
        return;
    }
    let Some(table) = doc.get_mut(keys[0]).and_then(toml_edit::Item::as_table_mut) else {
        return;
    };
    let Some(mut key) = table.key_mut(keys[1]) else {
        return;
    };
    key.leaf_decor_mut().set_prefix(trailing);
    doc.set_trailing("");
}

/// Before the key `keys` goes: the comments above it go above the key after it, or above
/// the next table, or to the end of the file when its table is the last one.
fn keep_comments_of(doc: &mut toml_edit::DocumentMut, keys: &[&str; 2]) {
    let [table_name, key] = *keys;
    let next_table = following_table(doc, table_name);
    let Some(table) = doc
        .get_mut(table_name)
        .and_then(toml_edit::Item::as_table_mut)
    else {
        return;
    };
    let names: Vec<String> = table.iter().map(|(name, _)| name.to_owned()).collect();
    let Some(index) = names.iter().position(|name| name == key) else {
        return;
    };
    let comments = table
        .key(key)
        .and_then(|k| k.leaf_decor().prefix())
        .and_then(|p| p.as_str())
        .filter(|p| p.contains('#'))
        .map(str::to_owned);
    let Some(comments) = comments else { return };
    let prepend = |old: Option<&toml_edit::RawString>| {
        format!(
            "{comments}{}",
            old.and_then(|o| o.as_str()).unwrap_or_default()
        )
    };
    if let Some(next) = names.get(index + 1) {
        if let Some(mut next) = table.key_mut(next) {
            let prefix = prepend(next.leaf_decor().prefix());
            next.leaf_decor_mut().set_prefix(prefix);
        }
    } else if let Some(next_table) = next_table {
        if let Some(next) = doc
            .get_mut(&next_table)
            .and_then(toml_edit::Item::as_table_mut)
        {
            let prefix = prepend(next.decor().prefix());
            next.decor_mut().set_prefix(prefix);
        }
    } else {
        let trailing = prepend(Some(doc.trailing()));
        doc.set_trailing(trailing);
    }
}

/// The name of the table after table `name` in the file.
fn following_table(doc: &toml_edit::DocumentMut, name: &str) -> Option<String> {
    let mut tables: Vec<(isize, &str)> = doc
        .as_table()
        .iter()
        .filter_map(|(n, item)| Some((item.as_table()?.position()?, n)))
        .collect();
    tables.sort();
    let index = tables.iter().position(|(_, n)| *n == name)?;
    tables.get(index + 1).map(|(_, n)| (*n).to_owned())
}

/// A top-level key is written above the first table. When it is the only one, move the
/// comments that open the file (they sat above that table) above the key, so the file
/// still starts with them.
fn keep_header_on_top(doc: &mut toml_edit::DocumentMut, key: &str) {
    let root = doc.as_table_mut();
    if root.iter().filter(|(_, item)| item.is_value()).count() != 1 {
        return;
    }
    let first = root
        .iter_mut()
        .filter_map(|(_, item)| item.as_table_mut())
        .min_by_key(|table| table.position().unwrap_or(isize::MAX));
    let Some(first) = first else { return };
    let Some(header) = first
        .decor()
        .prefix()
        .and_then(|p| p.as_str())
        .map(str::to_owned)
    else {
        return;
    };
    if header.trim().is_empty() {
        return;
    }
    first.decor_mut().set_prefix("\n");
    if let Some(mut key) = root.key_mut(key) {
        key.leaf_decor_mut().set_prefix(header);
    }
}

/// Replace `path` with `text` without a window where it is missing or half-written: write
/// a temporary file next to it, then rename it over. Symlinks are followed, so the link
/// survives and its target is updated; permissions are kept.
pub(crate) fn write_atomically(path: &Path, text: &str) -> Result<(), ConfigError> {
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let error = |source| ConfigError::Write {
        path: target.clone(),
        source,
    };
    let dir = parent(&target);
    std::fs::create_dir_all(&dir).map_err(error)?;
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let result = (|| {
        std::fs::write(&tmp, text)?;
        if let Ok(meta) = std::fs::metadata(&target) {
            std::fs::set_permissions(&tmp, meta.permissions())?;
        }
        std::fs::rename(&tmp, &target)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map_err(error)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::config::Appearance;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pytty-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn set_keeps_comments_and_formatting() {
        let dir = temp_dir("set");
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "# mine\n[font]\nsize = 12.0   # small\n\n[window]\n# hi\nrows = 20\n",
        )
        .unwrap();
        let file = ConfigFile::new(path.clone());
        let config = file.set("font.size", 14.5).unwrap();
        assert!((config.font.size - 14.5).abs() < f32::EPSILON);
        file.set("window.blur", true).unwrap();
        file.set("hotkey.position", "bottom").unwrap();
        file.set("window.rows", ConfigValue::Unset).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            text,
            "# mine\n[font]\nsize = 14.5   # small\n\n[window]\nblur = true\n\n[hotkey]\nposition = \"bottom\"\n",
            "a removed key takes its comment along"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_keybindings_keeps_comments_and_adds_below_them() {
        let dir = temp_dir("set-keybindings");
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "[font]\nsize = 12.0\n\n[keybindings]\n\"alt+x\" = \"copy\"  # mine\n# actions: copy paste\n",
        )
        .unwrap();
        let file = ConfigFile::new(path.clone());
        let edit = |chord: &str, action: Option<&str>| KeybindingEdit {
            chord: chord.to_owned(),
            action: action.map(str::to_owned),
        };
        let config = file
            .set_keybindings(&[
                edit("alt+x", Some("paste")),
                edit("super+d", Some("unbind")),
            ])
            .unwrap();
        assert_eq!(
            config.keybindings.get("super+d").map(String::as_str),
            Some("unbind")
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[font]\nsize = 12.0\n\n[keybindings]\n# actions: copy paste\n\"alt+x\" = \"paste\"  # mine\n\"super+d\" = \"unbind\"\n",
            "a changed entry goes to the end with its comment"
        );
        file.set_keybindings(&[edit("alt+x", None), edit("super+d", None)])
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[font]\nsize = 12.0\n\n[keybindings]\n# actions: copy paste\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_sections_go_after_trailing_comments() {
        let dir = temp_dir("set-trailing");
        let path = dir.join("config.toml");
        std::fs::write(&path, "[keybindings]\n# actions: copy paste\n").unwrap();
        ConfigFile::new(path.clone())
            .set("light_colors.cursor", "red")
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[keybindings]\n# actions: copy paste\n\n[light_colors]\ncursor = \"red\"\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_rejects_bad_values_and_creates_the_file() {
        let dir = temp_dir("set-new");
        let path = dir.join("sub").join("config.toml");
        let file = ConfigFile::new(path.clone());
        assert!(matches!(
            file.set("font.sise", 1),
            Err(ConfigError::Invalid { .. })
        ));
        assert!(file.set("font.size", 200).is_err());
        assert!(file.set("terminal.cursor_style", "triangle").is_err());
        assert!(file.set("colors.foreground", "#zz").is_err());
        assert!(file.set("theme.dark", "no-such-scheme").is_err());
        assert!(file.set("terminal.env", "x").is_err());
        assert!(!path.exists(), "nothing written for invalid values");

        let config = file.set("theme.dark", "dracula").unwrap();
        assert_eq!(config.theme.dark, "dracula");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.starts_with("# pytty configuration"),
            "from the template"
        );
        assert!(text.contains("dark = \"dracula\""));
        assert_eq!(Config::load(&path).unwrap(), config);

        // A broken file is never overwritten.
        std::fs::write(&path, "[font\n").unwrap();
        assert!(matches!(
            file.set("font.size", 12),
            Err(ConfigError::Parse(_))
        ));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[font\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A settings window can write while the file has entries that pytty skips: the write
    /// keeps them. A valid value or a reset of a faulty entry removes its problem; an
    /// invalid value is still refused.
    #[test]
    fn writes_work_while_the_file_has_skipped_entries() {
        let dir = temp_dir("set-skipped");
        let path = dir.join("config.toml");
        let text = "[hotkey]\nsize = 40\n\n[font]\nsize = \"big\"\n\n[window]\ncolumns = 5\n";
        std::fs::write(&path, text).unwrap();
        let file = ConfigFile::new(path.clone());
        let keys = |config: &Config| -> Vec<String> {
            config
                .load_problems()
                .iter()
                .filter_map(|p| p.key.clone())
                .collect()
        };
        assert_eq!(
            keys(&file.load().unwrap()),
            ["hotkey.size", "font.size", "window.columns"]
        );

        let config = file.set("window.rows", 40).unwrap();
        assert_eq!(config.window.rows, 40);
        assert_eq!(
            keys(&config),
            ["hotkey.size", "font.size", "window.columns"]
        );
        let written = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            written,
            text.replace("columns = 5\n", "columns = 5\nrows = 40\n"),
            "the faulty entries stay as the user wrote them"
        );

        assert!(matches!(
            file.set("font.size", 200),
            Err(ConfigError::Invalid { .. })
        ));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), written);

        let config = file.set("font.size", 14).unwrap();
        assert_eq!(config.font.size, 14.0);
        assert_eq!(keys(&config), ["hotkey.size", "window.columns"]);
        let config = file.set("window.columns", ConfigValue::Unset).unwrap();
        assert_eq!(keys(&config), ["hotkey.size"], "the reset arrow");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[hotkey]\nsize = 40\n\n[font]\nsize = 14.0\n\n[window]\nrows = 40\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn profile_options_take_only_existing_profiles() {
        let dir = temp_dir("set-profile");
        let path = dir.join("config.toml");
        let file = ConfigFile::new(path.clone());
        let text = "default_profile = \"Petrus\"\n\n[profiles.work]\n";
        std::fs::write(&path, text).unwrap();
        let Err(ConfigError::Invalid { message, .. }) = file.set("hotkey.profile", "Petrus") else {
            panic!("a missing profile is rejected");
        };
        assert_eq!(message, "no profile named `Petrus`");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);

        let config = file.set("hotkey.profile", "work").unwrap();
        assert_eq!(config.hotkey.profile.as_deref(), Some("work"));
        // The built-in profile has no table.
        let config = file.set("hotkey.profile", "Default").unwrap();
        assert_eq!(config.hotkey.profile.as_deref(), Some("Default"));
        // "None" repairs an option that names a missing profile.
        let config = file.set("default_profile", ConfigValue::Unset).unwrap();
        assert_eq!(config.default_profile, None);
        assert!(config.diagnostics(crate::Platform::Linux).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_option_round_trips() {
        let dir = temp_dir("round-trip");
        let file = ConfigFile::new(dir.join("config.toml"));
        // A profile for the options that name one.
        std::fs::write(dir.join("config.toml"), "[profiles.work]\n").unwrap();
        for option in Config::schema() {
            if option.kind == OptionKind::Table {
                continue;
            }
            let value = other_value(&option);
            let config = file
                .set(&option.key, value.clone())
                .unwrap_or_else(|e| panic!("{}: {e}", option.key));
            assert_eq!(
                config.option(&option.key).unwrap().value,
                value,
                "{}",
                option.key
            );
            let reloaded = file.load().unwrap();
            assert_eq!(
                reloaded.option(&option.key).unwrap().value,
                value,
                "{}",
                option.key
            );
            let config = file.set(&option.key, ConfigValue::Unset).unwrap();
            let unset = match option.kind {
                // Its default follows another option (the hotkey position): no value.
                OptionKind::PercentOrCount { .. } => ConfigValue::Unset,
                _ => option.default,
            };
            assert_eq!(
                config.option(&option.key).unwrap().value,
                unset,
                "{}",
                option.key
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A value of the kind of `option` other than its default where possible, so that a
    /// write is observable.
    pub(crate) fn other_value(option: &crate::config::ConfigOption) -> ConfigValue {
        match option.kind {
            OptionKind::Bool => ConfigValue::Bool(option.default != ConfigValue::Bool(true)),
            OptionKind::Integer { min, .. } => ConfigValue::Integer(min),
            OptionKind::Float { max, .. } => ConfigValue::Float(max),
            OptionKind::Choice(choices) => ConfigValue::from(choices[choices.len() - 1].value),
            OptionKind::Color => "#123456".into(),
            OptionKind::ColorList => ConfigValue::List(vec!["#010203".into(); 16]),
            OptionKind::ColorScheme => "solarized-light".into(),
            OptionKind::Shortcut => "ctrl+shift+f12".into(),
            OptionKind::FontFamily | OptionKind::Text => "Menlo".into(),
            OptionKind::Profile => "work".into(),
            OptionKind::TextList => ConfigValue::List(vec!["a".into(), "b".into()]),
            OptionKind::Environment => ConfigValue::Table(vec![("A".into(), "b c".into())]),
            OptionKind::Table => ConfigValue::Table(vec![("1".into(), "#010203".into())]),
            OptionKind::PercentOrCount { .. } => ConfigValue::Integer(30),
        }
    }

    /// Wine (on macOS) delivers no directory change notifications.
    #[cfg(windows)]
    fn under_wine() -> bool {
        use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
        use windows::core::{s, w};
        // SAFETY: both names are static NUL-terminated strings; ntdll is always loaded.
        unsafe {
            GetModuleHandleW(w!("ntdll.dll"))
                .is_ok_and(|ntdll| GetProcAddress(ntdll, s!("wine_get_version")).is_some())
        }
    }

    #[cfg(not(windows))]
    fn under_wine() -> bool {
        false
    }

    #[test]
    fn watcher_reports_changes_but_not_own_writes() {
        if under_wine() {
            eprintln!("skipped: Wine has no directory change notifications");
            return;
        }
        let dir = temp_dir("watch");
        let path = dir.join("config.toml");
        let file = ConfigFile::new(path.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        let _watcher = file
            .watch(move |result| {
                let _ = tx.send(result.map(|c| c.font.size));
            })
            .unwrap();
        // Our own write is not reported.
        file.set("font.size", 15).unwrap();
        // Save the way editors do: write elsewhere, rename over the file.
        let tmp = dir.join("config.toml.tmp");
        std::fs::write(&tmp, "[font]\nsize = 20\n").unwrap();
        std::fs::rename(&tmp, &path).unwrap();
        let size = rx.recv_timeout(Duration::from_secs(10)).unwrap().unwrap();
        assert!(
            (size - 20.0).abs() < f32::EPSILON,
            "got {size}, not our own write"
        );
        // A save with a syntax error is reported with its location; fixing it reloads.
        // (Saved by rename: a plain write can be seen half done, as an empty file.)
        let save = |text: &str| {
            std::fs::write(&tmp, text).unwrap();
            std::fs::rename(&tmp, &path).unwrap();
        };
        save("[font]\nsize = 20\n[window\n");
        let Err(ConfigError::Parse(d)) = rx.recv_timeout(Duration::from_secs(10)).unwrap() else {
            panic!("expected a parse error");
        };
        assert_eq!(d.line, Some(3));
        // A value of the wrong type is skipped: the file loads with the default font size.
        save("[font]\nsize = \"big\"\n");
        let size = rx.recv_timeout(Duration::from_secs(10)).unwrap().unwrap();
        assert_eq!(size, Config::default().font.size);
        save("[font]\nsize = 20\n");
        let size = rx.recv_timeout(Duration::from_secs(10)).unwrap().unwrap();
        assert!((size - 20.0).abs() < f32::EPSILON);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn writes_through_symlinks() {
        let dir = temp_dir("symlink");
        let real = dir.join("dotfiles").join("pytty.toml");
        std::fs::create_dir_all(real.parent().unwrap()).unwrap();
        std::fs::write(&real, "[font]\nsize = 12\n").unwrap();
        let link = dir.join("config.toml");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        ConfigFile::new(link.clone()).set("font.size", 13).unwrap();
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::read_to_string(&real).unwrap(),
            "[font]\nsize = 13.0\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn user_schemes_resolve_from_the_themes_dir() {
        let dir = temp_dir("themes");
        let path = dir.join("config.toml");
        std::fs::create_dir_all(dir.join("themes")).unwrap();
        std::fs::write(
            dir.join("themes").join("mine.toml"),
            "background = \"#123456\"\n",
        )
        .unwrap();
        std::fs::write(&path, "[theme]\ndark = \"mine\"\n").unwrap();
        let config = ConfigFile::new(path).load().unwrap();
        let (theme, problems) = config.theme(Appearance::Dark, None);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(theme.background, pytty_frame::Rgb::new(0x12, 0x34, 0x56));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
