//! Config problems with their location in the file, for a non-modal banner.

use std::fmt;
use std::ops::Range;
use std::path::{Path, PathBuf};

/// `keys` (table names, then the key) as one dotted TOML key, with each part that is not a
/// bare TOML key quoted: `profiles."My Work".command`, `keybindings."cmd+t"`. Option keys
/// and the keys of problems are written this way, so a frontend can match them.
pub(crate) fn dotted_key(keys: &[&str]) -> String {
    let keys: Vec<String> = keys
        .iter()
        .map(|key| toml_edit::Key::new(*key).to_string())
        .collect();
    keys.join(".")
}

/// A problem in the config file: an error that kept the previous config in effect, or a
/// warning about an entry that was ignored. `line` and `column` are 1-based (the column
/// counts characters) and point at the offending key or value when known.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfigDiagnostic {
    pub message: String,
    /// Dotted key it concerns, e.g. `colors.foreground`, written as [`dotted_key`] writes
    /// it: the same as the key of the option (`profiles."My Work".command`).
    pub key: Option<String>,
    pub path: Option<PathBuf>,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

impl ConfigDiagnostic {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            ..Self::default()
        }
    }

    /// A problem at a byte range of `text`.
    pub(crate) fn at_span(
        message: impl Into<String>,
        text: &str,
        span: Option<Range<usize>>,
    ) -> Self {
        let mut diagnostic = Self::new(message);
        if let Some(span) = span {
            diagnostic.set_position(text, span.start);
        }
        diagnostic
    }

    /// A problem with the entry at `keys` (table names, then the key) in `text`. When the
    /// entry is missing (e.g. a default), the deepest table that exists is used.
    pub(crate) fn at_key(message: impl Into<String>, text: Option<&str>, keys: &[&str]) -> Self {
        let mut diagnostic = Self::new(message);
        diagnostic.key = Some(dotted_key(keys));
        if let Some((text, offset)) = text.and_then(|text| Some((text, key_offset(text, keys)?))) {
            diagnostic.set_position(text, offset);
        }
        diagnostic
    }

    pub(crate) fn in_file(mut self, path: Option<&Path>) -> Self {
        self.path = path.map(Path::to_path_buf);
        self
    }

    fn set_position(&mut self, text: &str, offset: usize) {
        let before = &text[..floor_char_boundary(text, offset)];
        let line_start = before.rfind('\n').map_or(0, |i| i + 1);
        self.line = u32::try_from(before.matches('\n').count() + 1).ok();
        self.column = u32::try_from(before[line_start..].chars().count() + 1).ok();
    }
}

impl fmt::Display for ConfigDiagnostic {
    /// `path:line:column: message`, leaving out what is unknown.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(path) = &self.path {
            write!(f, "{}:", path.display())?;
        }
        if let Some(line) = self.line {
            write!(f, "{line}:")?;
            if let Some(column) = self.column {
                write!(f, "{column}:")?;
            }
        }
        if self.path.is_some() || self.line.is_some() {
            f.write_str(" ")?;
        }
        f.write_str(&self.message)
    }
}

fn floor_char_boundary(text: &str, mut offset: usize) -> usize {
    offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

/// Byte offset of the deepest key of `keys` present in `text`. Numeric keys index arrays,
/// including arrays of tables (`triggers.2.regex`).
fn key_offset(text: &str, keys: &[&str]) -> Option<usize> {
    use toml_edit::{Item, Value};

    enum Node<'a> {
        Table(&'a dyn toml_edit::TableLike),
        Tables(&'a toml_edit::ArrayOfTables),
        Array(&'a toml_edit::Array),
    }
    fn node(item: &Item) -> Option<Node<'_>> {
        match item {
            Item::ArrayOfTables(tables) => Some(Node::Tables(tables)),
            Item::Value(Value::Array(array)) => Some(Node::Array(array)),
            other => other.as_table_like().map(Node::Table),
        }
    }

    let doc = toml_edit::Document::parse(text).ok()?;
    let mut current = Node::Table(doc.as_table());
    let mut found = None;
    for key in keys {
        let index = key.parse::<usize>().ok();
        let (offset, next) = match (&current, index) {
            (Node::Table(table), _) => {
                let Some((k, item)) = table.get_key_value(key) else {
                    break;
                };
                (k.span().map(|s| s.start), node(item))
            }
            (Node::Tables(tables), Some(i)) => {
                let Some(table) = tables.get(i) else { break };
                (table.span().map(|s| s.start), Some(Node::Table(table)))
            }
            (Node::Array(array), Some(i)) => {
                let Some(value) = array.get(i) else { break };
                let next = match value {
                    Value::InlineTable(t) => Some(Node::Table(t)),
                    Value::Array(a) => Some(Node::Array(a)),
                    _ => None,
                };
                (value.span().map(|s| s.start), next)
            }
            _ => break,
        };
        found = offset.or(found);
        match next {
            Some(next) => current = next,
            None => break,
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locates_keys() {
        let text = "[font]\nsize = 3\n\n[colors]\n  foreground = \"x\"\n";
        let d = ConfigDiagnostic::at_key("bad", Some(text), &["colors", "foreground"]);
        assert_eq!((d.line, d.column), (Some(5), Some(3)));
        let d = ConfigDiagnostic::at_key("bad", Some(text), &["font", "family"]);
        assert_eq!(
            (d.line, d.column),
            (Some(1), Some(2)),
            "falls back to the table"
        );
        let d = ConfigDiagnostic::at_key("bad", Some("a = { b = 1 }"), &["a", "b"]);
        assert_eq!(
            (d.line, d.column),
            (Some(1), Some(7)),
            "inside inline tables"
        );
        assert_eq!(
            d.in_file(Some(Path::new("c.toml"))).to_string(),
            "c.toml:1:7: bad"
        );
        assert_eq!(ConfigDiagnostic::new("plain").to_string(), "plain");
    }

    #[test]
    fn locates_keys_in_arrays() {
        let text = "[[t]]\nx = 1\n\n[[t]]\nx = 2\ny = [1, { z = 3 }]\n";
        let at = |keys: &[&str]| {
            let d = ConfigDiagnostic::at_key("bad", Some(text), keys);
            (d.line, d.column)
        };
        assert_eq!(at(&["t", "1", "x"]), (Some(5), Some(1)), "arrays of tables");
        assert_eq!(
            at(&["t", "1", "y", "1", "z"]),
            (Some(6), Some(11)),
            "inline arrays"
        );
        assert_eq!(
            at(&["t", "5", "x"]),
            (Some(1), Some(3)),
            "falls back to the array"
        );
    }
}
