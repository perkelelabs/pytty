//! `[[links.open]]`: the ordered list of rules that select the program that opens a link
//! (ADR 0020). `[[links.rules]]` finds the text of a link; this list says what opens it. The
//! first rule that matches wins, and [`Config::open_with`] gives the answer for one link.

use std::path::{Component, Path, PathBuf, is_separator};

use globset::{GlobMatcher, GlobSet};
use serde::{Deserialize, Serialize};

use super::auto::{name_glob, path_globs};
use super::schema::{ConfigValue, OptionKind, Setting, choice};
use super::{Config, ConfigDiagnostic, expand_home};
use crate::editors::command_program;

choice! {
    /// The kind of link that a rule is for. Each link has one kind, but a rule for
    /// `Executable` is for the links of the kind `File` that this user can run.
    pub enum LinkKind {
        Web => "web", "Web address";
        Folder => "folder", "Folder";
        Image => "image", "Image";
        FileLine => "file_line", "File with a line number";
        Executable => "executable", "Executable file";
        File => "file", "Other file";
    }
}

choice! {
    /// What opens the links of a rule.
    pub enum LinkOpener {
        Program => "program", "Program";
        Window => "window", "Program in a new window";
        Tab => "tab", "Program in a new tab";
        SplitRight => "split_right", "Program in a pane to the right";
        SplitDown => "split_down", "Program in a pane below";
        Editor => "editor", "Editor";
        FileManager => "file_manager", "File manager";
        System => "system", "System default";
    }
}

choice! {
    /// What happens to the pane of a link rule when its program ends.
    pub enum LinkExit {
        Close => "close", "Close";
        Stay => "stay", "Keep open";
        Shell => "shell", "Start login shell";
    }
}

/// One `[[links.open]]` entry.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct LinkOpenConfig {
    /// What a settings window calls the rule.
    pub name: Option<String>,
    pub kind: LinkKind,
    /// A glob for the address or the file; unset: all links of the kind.
    pub pattern: Option<String>,
    pub open: LinkOpener,
    /// For `program`, `window`, `tab`, `split_right` and `split_down`: the command, with
    /// `{url}`, or with `{path}`, `{line}` and `{column}`.
    pub program: Option<String>,
    /// For `window`, `tab`, `split_right` and `split_down`: what happens when the program ends.
    pub on_exit: Option<LinkExit>,
}

impl LinkKind {
    pub const ALL: [Self; 6] = [
        Self::Web,
        Self::Folder,
        Self::Image,
        Self::FileLine,
        Self::Executable,
        Self::File,
    ];

    /// The kind that the file and a settings form write as `value`.
    pub fn from_value(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == value)
    }
}

impl Setting for Vec<LinkOpenConfig> {
    const KIND: OptionKind = OptionKind::Table;
    fn to_value(&self) -> ConfigValue {
        ConfigValue::Table(
            self.iter()
                .map(|rule| {
                    let name = rule.name.clone().unwrap_or_default();
                    (name, rule.open.to_value())
                })
                .collect(),
        )
    }
}

/// A link that the user opens: the question to [`Config::open_with`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenItem<'a> {
    /// A URI. Only `http` and `https` addresses have rules.
    Address(&'a str),
    /// A file or folder. `path` is absolute.
    File {
        path: &'a Path,
        line: Option<u32>,
        column: Option<u32>,
        directory: bool,
        /// The user can run the file ([`pytty_pty::is_executable`]). Only the rules for
        /// executable files read it ([`Config::opens_executables`]).
        executable: bool,
    },
}

/// What opens a link: the answer of [`Config::open_with`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenWith {
    /// The system's default application.
    System,
    /// The file manager: it shows a folder, and the folder of a file with the file selected.
    FileManager,
    /// Start the editor `argv`, in a tab with `links.editor_in_terminal`.
    Editor { argv: Vec<String> },
    /// Start `argv` (the program and its arguments, not for a shell) at `place`.
    Command {
        argv: Vec<String>,
        place: OpenPlace,
        on_exit: LinkExit,
    },
}

/// Where the program of [`OpenWith::Command`] runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenPlace {
    /// A process of its own, with no terminal.
    Detached,
    /// A new pytty window.
    Window,
    /// A new pytty tab.
    Tab,
    /// A split pane to the right of the pane.
    SplitRight,
    /// A split pane below the pane.
    SplitDown,
}

impl OpenItem<'_> {
    /// The kind of the link; `None` for an address that is not `http` or `https`.
    fn kind(&self) -> Option<LinkKind> {
        match self {
            Self::Address(address) => split_address(address).map(|_| LinkKind::Web),
            Self::File {
                directory: true, ..
            } => Some(LinkKind::Folder),
            Self::File { line: Some(_), .. } => Some(LinkKind::FileLine),
            Self::File { path, .. } if is_image(path) => Some(LinkKind::Image),
            Self::File { .. } => Some(LinkKind::File),
        }
    }
}

/// The extensions of the files that [`LinkKind::Image`] is for.
const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "tif", "tiff", "avif", "heic", "ico", "jxl",
];

fn is_image(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        IMAGE_EXTENSIONS
            .iter()
            .any(|image| extension.eq_ignore_ascii_case(image))
    })
}

/// The scheme, the host (with its port) and the path with all that follows it (without its first
/// `/`) of an `http` or `https` address, as a browser reads them: what is before an `@` is a
/// user, and `\` ends the host as `/` does.
fn split_address(address: &str) -> Option<(&str, &str, &str)> {
    let (scheme, rest) = address.split_once("://")?;
    if !["http", "https"]
        .iter()
        .any(|s| scheme.eq_ignore_ascii_case(s))
    {
        return None;
    }
    let end = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    Some((scheme, host, path.strip_prefix('/').unwrap_or(path)))
}

/// `path` without `.`, `..` and a separator at its end: the place that it names.
fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

/// A compiled `pattern`.
#[derive(Clone, Debug)]
enum Pattern {
    /// A web address. `None`: each scheme, each path.
    Address {
        scheme: Option<String>,
        host: GlobMatcher,
        path: Option<GlobMatcher>,
    },
    /// The name of a file or a folder.
    Name(GlobMatcher),
    /// The full path of a file or a folder.
    Path(GlobSet),
}

impl Pattern {
    fn new(kind: LinkKind, text: &str) -> Result<Self, String> {
        match kind {
            LinkKind::Web => Self::address(text),
            _ => Self::file(kind, text),
        }
    }

    fn address(text: &str) -> Result<Self, String> {
        let (scheme, rest) = match text.split_once("://") {
            Some((scheme, rest)) if !scheme.contains('/') => (scheme, rest),
            _ => ("*", text),
        };
        let scheme = match scheme.to_ascii_lowercase().as_str() {
            "*" => None,
            scheme @ ("http" | "https") => Some(scheme.to_owned()),
            _ => return Err("A web address starts with https:// or http://".to_owned()),
        };
        let (host, path) = match rest.split_once('/') {
            Some((host, path)) => (host, Some(path)),
            None => (rest, None),
        };
        Ok(Self::Address {
            scheme,
            host: name_glob(host, true).map_err(invalid)?,
            path: path
                .map(|path| name_glob(path, true))
                .transpose()
                .map_err(invalid)?,
        })
    }

    fn file(kind: LinkKind, text: &str) -> Result<Self, String> {
        let text = match text.strip_suffix(is_separator) {
            Some(folder) if kind == LinkKind::Folder => folder,
            Some(_) => {
                return Err(format!(
                    "This pattern names a folder: write {text}** for the files in it"
                ));
            }
            None => text,
        };
        if kind == LinkKind::File && is_image(Path::new(text)) {
            return Err("Images have a kind of their own: select the kind Image".to_owned());
        }
        if text != "~" && !text.contains(is_separator) {
            return Ok(Self::Name(name_glob(text, false).map_err(invalid)?));
        }
        if !is_full_path(text) {
            return Err(
                "A pattern with a / is the full path: start it with /, ~/ or **/".to_owned(),
            );
        }
        let full = clean(&expand_home(text));
        Ok(Self::Path(
            path_globs(&full.to_string_lossy()).map_err(invalid)?,
        ))
    }

    fn matches(&self, item: &OpenItem) -> bool {
        match (self, item) {
            (Self::Address { scheme, host, path }, OpenItem::Address(address)) => {
                let Some((its_scheme, its_host, its_path)) = split_address(address) else {
                    return false;
                };
                scheme
                    .as_ref()
                    .is_none_or(|scheme| scheme.eq_ignore_ascii_case(its_scheme))
                    && host.is_match(its_host)
                    && path.as_ref().is_none_or(|path| path.is_match(its_path))
            }
            (Self::Name(name), OpenItem::File { path, .. }) => clean(path)
                .file_name()
                .is_some_and(|its_name| name.is_match(its_name)),
            (Self::Path(full), OpenItem::File { path, .. }) => full.is_match(clean(path)),
            _ => false,
        }
    }
}

fn invalid(err: globset::Error) -> String {
    format!("Invalid pattern: {}", err.kind())
}

/// Whether a file pattern can match an absolute path: it starts with `/`, `~/`, a drive (`C:`) or
/// a wildcard, or is `~`.
fn is_full_path(pattern: &str) -> bool {
    pattern.starts_with(['/', '\\', '*', '?', '[', '{'])
        || pattern == "~"
        || pattern.starts_with("~/")
        || pattern.starts_with("~\\")
        || pattern.as_bytes().get(1) == Some(&b':')
}

/// A rule that can run.
#[derive(Clone, Debug)]
struct OpenRule {
    kind: LinkKind,
    pattern: Option<Pattern>,
    opener: Opener,
}

#[derive(Clone, Debug)]
enum Opener {
    System,
    FileManager,
    Editor,
    /// The words of the command, with placeholders.
    Command {
        words: Vec<String>,
        place: OpenPlace,
        on_exit: LinkExit,
    },
}

/// What is wrong with a field.
type Problem = (&'static str, String);

impl OpenRule {
    fn compile(rule: &LinkOpenConfig) -> Result<Self, Vec<Problem>> {
        let pattern = rule
            .pattern
            .as_deref()
            .filter(|pattern| !pattern.is_empty())
            .map(|pattern| Pattern::new(rule.kind, pattern))
            .transpose()
            .map_err(|message| ("pattern", message));
        match (pattern, Opener::compile(rule)) {
            (Ok(pattern), Ok(opener)) => Ok(Self {
                kind: rule.kind,
                pattern,
                opener,
            }),
            (pattern, opener) => Err(pattern.err().into_iter().chain(opener.err()).collect()),
        }
    }

    fn matches(&self, kind: LinkKind, item: &OpenItem) -> bool {
        let runs = self.kind == LinkKind::Executable
            && kind == LinkKind::File
            && matches!(
                item,
                OpenItem::File {
                    executable: true,
                    ..
                }
            );
        (self.kind == kind || runs)
            && self
                .pattern
                .as_ref()
                .is_none_or(|pattern| pattern.matches(item))
    }
}

impl Opener {
    fn compile(rule: &LinkOpenConfig) -> Result<Self, Problem> {
        let opener = match rule.open {
            LinkOpener::Program => return Self::command(rule, OpenPlace::Detached),
            LinkOpener::Window => return Self::command(rule, OpenPlace::Window),
            LinkOpener::Tab => return Self::command(rule, OpenPlace::Tab),
            LinkOpener::SplitRight => return Self::command(rule, OpenPlace::SplitRight),
            LinkOpener::SplitDown => return Self::command(rule, OpenPlace::SplitDown),
            LinkOpener::Editor => Self::Editor,
            LinkOpener::FileManager => Self::FileManager,
            LinkOpener::System => Self::System,
        };
        if rule.kind == LinkKind::Web && !matches!(opener, Self::System) {
            return Err((
                "open",
                "This opens only files and folders: for a web address, select a program or the system default"
                    .to_owned(),
            ));
        }
        if rule.program.is_some() {
            return Err((
                "program",
                format!(
                    "`program` is not used when `open` is `{}`",
                    rule.open.as_str()
                ),
            ));
        }
        if rule.on_exit.is_some() {
            return Err((
                "on_exit",
                format!(
                    "`on_exit` is not used when `open` is `{}`",
                    rule.open.as_str()
                ),
            ));
        }
        Ok(opener)
    }

    fn command(rule: &LinkOpenConfig, place: OpenPlace) -> Result<Self, Problem> {
        if place == OpenPlace::Detached && rule.on_exit.is_some() {
            return Err((
                "on_exit",
                "`on_exit` is only for a rule that runs in a window, tab or split pane".to_owned(),
            ));
        }
        let command = rule.program.as_deref().unwrap_or_default();
        let problem = |message: String| ("program", message);
        let program = command_program(command)
            .map_err(problem)?
            .ok_or_else(|| problem("Select the program that opens these links".to_owned()))?;
        if let Some(placeholder) = PLACEHOLDERS
            .into_iter()
            .find(|placeholder| program.contains(placeholder))
        {
            return Err(problem(format!(
                "The command starts with the name of a program, not with {placeholder}"
            )));
        }
        let (target, others): (_, &[&str]) = match rule.kind {
            LinkKind::Web => (URL, &[PATH, LINE, COLUMN]),
            _ => (PATH, &[URL]),
        };
        if let Some(wrong) = others.iter().find(|other| command.contains(**other)) {
            return Err(problem(format!(
                "{wrong} is not for this kind of link: use {target}"
            )));
        }
        Ok(Self::Command {
            words: shlex::split(command).unwrap_or_default(),
            place,
            on_exit: rule.on_exit.unwrap_or_default(),
        })
    }
}

const URL: &str = "{url}";
const PATH: &str = "{path}";
const LINE: &str = "{line}";
const COLUMN: &str = "{column}";
/// The placeholders of the `program` of a rule.
pub(crate) const PLACEHOLDERS: [&str; 4] = [URL, PATH, LINE, COLUMN];

/// The arguments of the command `words` for a file: `{path}`, `{line}` and `{column}` filled in
/// (a line and a column that are not known are 1), and the path at the end when no word has
/// `{path}`.
pub(super) fn fill_path(
    words: &[String],
    path: &Path,
    line: Option<u32>,
    column: Option<u32>,
) -> Vec<String> {
    let (line, column) = (
        line.unwrap_or(1).to_string(),
        column.unwrap_or(1).to_string(),
    );
    let words: Vec<String> = words
        .iter()
        .map(|word| word.replace(LINE, &line).replace(COLUMN, &column))
        .collect();
    fill(&words, PATH, &path.to_string_lossy())
}

/// `words` with `target` in place of `placeholder`, or at the end when no word has it.
fn fill(words: &[String], placeholder: &str, target: &str) -> Vec<String> {
    let mut argv: Vec<String> = words
        .iter()
        .map(|word| word.replace(placeholder, target))
        .collect();
    if !words.iter().any(|word| word.contains(placeholder)) {
        argv.push(target.to_owned());
    }
    argv
}

/// What is wrong with `rule`: `(field, message)`. A rule with a problem is not used.
pub(crate) fn check_rule(rule: &LinkOpenConfig) -> Vec<Problem> {
    OpenRule::compile(rule).err().unwrap_or_default()
}

/// The compiled rules of a config, and what was wrong with them.
#[derive(Clone, Debug)]
pub(crate) struct CompiledOpen {
    rules: Vec<OpenRule>,
    problems: Vec<ConfigDiagnostic>,
}

impl CompiledOpen {
    pub(crate) fn compile(config: &Config) -> Self {
        let mut rules = Vec::new();
        let mut problems = Vec::new();
        for (index, rule) in config.links.open.iter().enumerate() {
            match OpenRule::compile(rule) {
                Ok(rule) => rules.push(rule),
                Err(found) => problems.extend(found.into_iter().map(|(field, message)| {
                    config.diagnostic(
                        &["links", "open", &index.to_string(), field],
                        format!("{message}: pytty ignores this rule"),
                    )
                })),
            }
        }
        Self { rules, problems }
    }
}

impl Config {
    /// What opens `item`: the first rule of `[[links.open]]` that matches, else the default of
    /// its kind.
    pub fn open_with(&self, item: &OpenItem) -> OpenWith {
        let Some(kind) = item.kind() else {
            return OpenWith::System;
        };
        let rules = &self.source.open(self).rules;
        let default = match kind {
            LinkKind::Web | LinkKind::Image => Opener::System,
            LinkKind::Folder => Opener::FileManager,
            LinkKind::FileLine | LinkKind::Executable | LinkKind::File => Opener::Editor,
        };
        let opener = rules
            .iter()
            .find(|rule| rule.matches(kind, item))
            .map_or(&default, |rule| &rule.opener);
        match (opener, *item) {
            (Opener::System, _) => OpenWith::System,
            (Opener::FileManager, _) => OpenWith::FileManager,
            (
                Opener::Command {
                    words,
                    place,
                    on_exit,
                },
                OpenItem::Address(address),
            ) => OpenWith::Command {
                argv: fill(words, URL, address),
                place: *place,
                on_exit: *on_exit,
            },
            (
                Opener::Command {
                    words,
                    place,
                    on_exit,
                },
                OpenItem::File {
                    path, line, column, ..
                },
            ) => OpenWith::Command {
                argv: fill_path(words, path, line, column),
                place: *place,
                on_exit: *on_exit,
            },
            (
                Opener::Editor,
                OpenItem::File {
                    path, line, column, ..
                },
            ) => match self.editor_command(path, line, column) {
                Some(argv) => OpenWith::Editor { argv },
                None => OpenWith::System,
            },
            // The check of the rules lets no web address go to the editor.
            (Opener::Editor, OpenItem::Address(_)) => OpenWith::System,
        }
    }

    /// Whether a rule is for executable files: only then a click must find out if a file is one.
    pub(crate) fn opens_executables(&self) -> bool {
        let rules = &self.source.open(self).rules;
        rules.iter().any(|rule| rule.kind == LinkKind::Executable)
    }

    pub(crate) fn link_open_diagnostics(&self) -> Vec<ConfigDiagnostic> {
        self.source.open(self).problems.clone()
    }
}

#[cfg(test)]
mod tests;
