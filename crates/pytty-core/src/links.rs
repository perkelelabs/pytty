//! Links and smart selection: what the text under the pointer means. An OSC 8 hyperlink
//! first, then regex rules matched against the logical line through the cell: URLs, emails,
//! file paths with `:line:column` (semantic history, only when the file exists), web
//! addresses without a scheme, git hashes and IP addresses, after any configured rules. An
//! address that a program broke at the edge of the screen is one link ([`broken_url`]).

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use pytty_pty::PathKind;
use pytty_vt::{CellPoint, ScreenPoint, Vt};
use regex::{Captures, Regex};

use crate::action::Platform;
use crate::path_kinds::PathKinds;
use crate::session::Cwd;

/// What opening a match does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkAction {
    /// Open it as a URL; `www.` gets `https://`. A `file://` address of this machine opens
    /// as a file when the file exists.
    Url,
    /// A web address without its scheme (`example.com/docs`), opened with `https://`: the
    /// group `url` of the match, when its top-level domain (the group `tld`) is known.
    Domain,
    /// An email address, opened as `mailto:`.
    Email,
    /// A file path, optionally followed by `:line` or `:line:column`, relative to the pane's
    /// directory. Matches only when the file exists.
    File,
    /// Open this URL: `$0` is replaced by the whole match, `$1` to `$9` by its groups.
    Template(String),
    /// Nothing to open; the match is only selected (quadruple click).
    Select,
}

/// A smart selection rule.
#[derive(Clone, Debug)]
pub struct LinkRule {
    pub name: String,
    pub regex: Regex,
    pub action: LinkAction,
}

impl LinkRule {
    /// `Err` with the regex error for an invalid pattern.
    pub fn new(
        name: impl Into<String>,
        pattern: &str,
        action: LinkAction,
    ) -> Result<Self, regex::Error> {
        Ok(Self {
            name: name.into(),
            regex: Regex::new(pattern)?,
            action,
        })
    }
}

/// Rules in priority order: the first with a match covering the cell wins.
#[derive(Clone, Debug)]
pub struct LinkRules {
    rules: Vec<LinkRule>,
    handlers: BTreeMap<String, Vec<String>>,
    paths: Arc<PathKinds>,
}

impl LinkRules {
    /// `extra` (configured rules) first, then the built-in ones.
    pub fn with_defaults(extra: Vec<LinkRule>) -> Self {
        Self {
            rules: extra.into_iter().chain(BUILT_IN.iter().cloned()).collect(),
            handlers: BTreeMap::new(),
            paths: Arc::default(),
        }
    }

    pub(crate) fn with_handlers(mut self, handlers: BTreeMap<String, Vec<String>>) -> Self {
        self.handlers = handlers;
        self
    }

    fn hyperlink_target(&self, uri: String, cwd: Option<&Cwd>) -> LinkTarget {
        if let Some((scheme, _)) = uri.split_once(':')
            && let Some(command) = self.handlers.get(&scheme.to_ascii_lowercase())
            && let Some((program, args)) = command.split_first()
        {
            let mut argv = vec![program.clone()];
            argv.extend(args.iter().map(|arg| arg.replace("{url}", &uri)));
            if !args.iter().any(|arg| arg.contains("{url}")) {
                argv.push(uri);
            }
            LinkTarget::Handler(argv)
        } else {
            url_target(uri, cwd, &self.paths)
        }
    }

    pub fn rules(&self) -> &[LinkRule] {
        &self.rules
    }
}

impl Default for LinkRules {
    fn default() -> Self {
        Self::with_defaults(Vec::new())
    }
}

/// Top-level domains that make a name without `https://` a web address: those of the
/// countries, and generic ones that are common and not usual in code.
const TOP_LEVEL_DOMAINS: &str = "
    ad ae aero af ag agency ai al amsterdam ao app apple aq ar asia at au aw ax az ba bb
    bd be berlin bf bg bh bi biz bj blog bm bn bo br bs bt bv bw by bz ca cat cd cf cg
    ch chat ci ck cl cloud cm cn co com coop cr cu cv cw cx cy cz de design dev digital
    dj dk dm do dz ec edu ee eg er es et eu eus fi fj fk fm fo fr fun ga games gb gd ge
    gf gg gh gi gl gm gn google gov gp gq gr gs gt gu gw gy hk hm hn hr ht hu icu id ie
    il im info int io iq ir is it je jm jo jobs jp ke kg kh ki km kn kp kr kw ky kz lb
    lc li live lk london lr ls lt lu lv ly ma mc me mg mh microsoft mil mn mobi mp mq mr
    ms mt mu museum mv mw mx my mz na nc ne net news nf ng ni nl no np nr nu nyc nz om
    online org pa paris pe pf pg ph pk pn pr pro pt pw qa re ro ru rw sa sb sc sd se sg
    shop si site sj sk sl sm sn social software space sr ss st studio su sv sx sy sz tc
    td tech tg th tj tk tl tm tn to today tr tt tv tw tz ua ug uk us uy uz va vc ve vg
    vi vip vn vu wf wiki world ws xyz ye yt zm zw
";

/// Top-level domains that are also file extensions (`main.rs`, `install.sh`) or names in
/// code (`self.page`): a web address only with a path (`docs.rs/regex`).
const AMBIGUOUS_TOP_LEVEL_DOMAINS: &str = "
    ac am as cc click email group help in la link md media mk ml mm mo network page pl
    pm ps py rs sh so store support systems tf tools top
";

static BUILT_IN: LazyLock<Vec<LinkRule>> = LazyLock::new(|| {
    [
        (
            "url",
            r#"(?i)(?:\b(?:https?|ftp|sftp|ssh|git|file)://|\bmailto:|\bwww\.)[^\s<>"'`\x00-\x1f]+"#,
            LinkAction::Url,
        ),
        (
            "email",
            r"[\w.+-]+@[\w-]+(?:\.[\w-]+)+",
            LinkAction::Email,
        ),
        (
            "file",
            r"(?:[A-Za-z]:[\\/]|~[\\/]|\.{1,2}[\\/]|[\\/])?(?:[\w.+@-]+[\\/])*[\w.+@-]+(?::\d+(?::\d+)?)?",
            LinkAction::File,
        ),
        // After `file`: a file that exists wins. The first character is not a part of the match:
        // the name does not start inside a path, an email address or a variable.
        (
            "domain",
            r#"(?:^|[^\w.@/\\~$-])(?<url>(?:[\p{L}\p{N}](?:[\p{L}\p{N}-]*[\p{L}\p{N}])?\.)+(?<tld>[A-Za-z]{2,})\b{end-half}(?::\d{1,5}\b)?(?<path>[/?#][^\s<>"'`\x00-\x1f]*)?)(?<call>\()?"#,
            LinkAction::Domain,
        ),
        ("git_hash", r"\b[0-9a-f]{7,40}\b", LinkAction::Select),
        (
            "ipv4",
            r"\b(?:\d{1,3}\.){3}\d{1,3}(?::\d{1,5})?\b",
            LinkAction::Select,
        ),
        (
            "ipv6",
            r"(?i)\b(?:[0-9a-f]{1,4}:){7}[0-9a-f]{1,4}\b|(?:[0-9a-f]{1,4}:){1,7}:(?:[0-9a-f]{1,4}(?::[0-9a-f]{1,4}){0,6})?",
            LinkAction::Select,
        ),
    ]
    .into_iter()
    .map(|(name, pattern, action)| LinkRule::new(name, pattern, action).expect("built-in rule"))
    .collect()
});

/// Where a link leads.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LinkTarget {
    Url(String),
    /// The configured program and arguments for an OSC 8 hyperlink.
    Handler(Vec<String>),
    File {
        path: PathBuf,
        line: Option<u32>,
        column: Option<u32>,
        /// The path is a folder.
        directory: bool,
    },
}

/// Text under the pointer that means something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    /// The matched text; the URI for a hyperlink.
    pub text: String,
    /// The first and last cell it covers. Screen coordinates, so they stay put when the
    /// viewport scrolls; `Session::to_viewport` converts.
    pub start: ScreenPoint,
    pub end: ScreenPoint,
    /// What opening it does; `None` for matches that are only selected.
    pub target: Option<LinkTarget>,
    /// The rule that matched; `osc8` for hyperlinks.
    pub rule: String,
}

/// The modifier that makes the pointer show and open links: Cmd on macOS, Ctrl elsewhere.
pub const fn link_modifier(platform: Platform) -> pytty_vt::Mods {
    match platform {
        Platform::MacOs => pytty_vt::Mods::SUPER,
        Platform::Windows | Platform::Linux => pytty_vt::Mods::CTRL,
    }
}

/// What is at viewport cell `at`: an OSC 8 hyperlink, else the first rule with a match
/// covering it. `openable_only` skips matches without a target (for hovering and opening).
pub(crate) fn hit_test(
    vt: &Vt,
    at: CellPoint,
    rules: &LinkRules,
    cwd: Option<&Cwd>,
    openable_only: bool,
) -> Option<Hit> {
    if let Some((uri, start, end)) = vt.hyperlink_span(at) {
        return Some(Hit {
            text: uri.clone(),
            start,
            end,
            target: Some(rules.hyperlink_target(uri, cwd)),
            rule: "osc8".to_owned(),
        });
    }
    if let Some(hit) = broken_url(vt, at, rules, cwd) {
        return Some(hit);
    }
    let (line, byte) = vt.line_at(at)?;
    let text = line.text();
    for rule in rules.rules() {
        if openable_only && rule.action == LinkAction::Select {
            continue;
        }
        for caps in rule.regex.captures_iter(text) {
            let whole = caps.get(0).expect("group 0");
            if whole.start() > byte {
                break;
            }
            if whole.end() <= byte {
                continue;
            }
            let Some((range, target)) = resolve(&rule.action, &caps, cwd, &rules.paths) else {
                continue;
            };
            if !range.contains(&byte) {
                continue;
            }
            let (start, end) = vt.line_cells(&line, range.clone())?;
            return Some(Hit {
                text: text[range].to_owned(),
                start,
                end,
                target,
                rule: rule.name.clone(),
            });
        }
    }
    None
}

/// Rows that an address of [`broken_url`] can have.
const URL_ROWS: u16 = 12;
/// A program can leave this many columns free at the right edge.
const EDGE: u16 = 2;

/// Whether `word` at the start of a row can be the rest of an address that filled the row above.
/// A plain word is the next word of the text.
fn continues_url(word: &str) -> bool {
    let word = word.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '"', '\'']);
    let marks = |c: char| c.is_ascii_digit() || "/-_.~%?#&=+:@".contains(c);
    let inner = |c: char| c.is_ascii_uppercase();
    word.is_ascii()
        && (word.contains(marks) || word.get(1..).is_some_and(|rest| rest.contains(inner)))
}

/// The address at viewport cell `at` that a program broke over more than one row. An agent wraps
/// its text itself, so the terminal does not know that the rows belong together: the address goes
/// to the right edge, and the next row starts with more of it, after the indent.
fn broken_url(vt: &Vt, at: CellPoint, rules: &LinkRules, cwd: Option<&Cwd>) -> Option<Hit> {
    let size = vt.size();
    let point = ScreenPoint::new(at.col, vt.viewport_top() + u64::from(at.row));
    let edge = |end: ScreenPoint| end.col + 1 + EDGE >= size.cols;
    let row = |row: u16| Some(vt.line_at(CellPoint { col: 0, row })?.0);
    for top in (at.row.saturating_sub(URL_ROWS)..=at.row).rev() {
        let Some(first) = row(top) else { break };
        let text = first.text().trim_end();
        let found = rules
            .rules()
            .iter()
            .filter(|rule| rule.action == LinkAction::Url)
            .find_map(|rule| {
                let found = rule.regex.find_iter(text).last()?;
                // The expression leaves out a mark at the end, which belongs to a longer address.
                let rest = &text[found.end()..];
                (!rest.contains(char::is_whitespace)).then_some((rule, found.start()))
            });
        let Some((rule, from)) = found else { continue };
        let (start, mut end) = vt.line_cells(&first, from..text.len())?;
        let mut url = text[from..].to_owned();
        let mut next = top + 1;
        while edge(end) && next < size.rows && next - top < URL_ROWS {
            let Some(line) = row(next) else { break };
            let text = line.text();
            let indent = text.len() - text.trim_start().len();
            let word = text[indent..].split_whitespace().next().unwrap_or("");
            if !continues_url(word) {
                break;
            }
            url.push_str(word);
            end = vt.line_cells(&line, indent..indent + word.len())?.1;
            next += 1;
        }
        if next == top + 1 {
            return None;
        }
        let caps = rule.regex.captures(&url)?;
        let (range, target) = resolve(&rule.action, &caps, cwd, &rules.paths)?;
        end.col = end.col.saturating_sub((url.len() - range.end) as u16);
        let key = |p: ScreenPoint| (p.row, p.col);
        return (range.start == 0 && key(start) <= key(point) && key(point) <= key(end)).then(
            || Hit {
                text: url[range].to_owned(),
                start,
                end,
                target,
                rule: rule.name.clone(),
            },
        );
    }
    None
}

/// The non-whitespace token covering viewport cell `at`: fallback for quadruple click
/// when no smart selection rule matches.
pub(crate) fn non_whitespace_span(vt: &Vt, at: CellPoint) -> Option<(ScreenPoint, ScreenPoint)> {
    let (line, byte) = vt.line_at(at)?;
    let text = line.text();
    let ch = text.get(byte..)?.chars().next()?;
    if ch.is_whitespace() {
        return None;
    }
    let start = text[..byte]
        .char_indices()
        .rev()
        .find(|&(_, c)| c.is_whitespace())
        .map_or(0, |(i, c)| i + c.len_utf8());
    let end = text[byte..]
        .char_indices()
        .find(|&(_, c)| c.is_whitespace())
        .map_or(text.len(), |(i, _)| byte + i);
    vt.line_cells(&line, start..end)
}

/// Where `text` (a selection) leads when it is a link as a whole: the first rule that
/// matches all of it and can be opened.
pub(crate) fn text_target(text: &str, rules: &LinkRules, cwd: Option<&Cwd>) -> Option<LinkTarget> {
    let text = text.trim();
    rules
        .rules()
        .iter()
        .filter(|rule| rule.action != LinkAction::Select)
        .find_map(|rule| {
            let caps = rule.regex.captures(text)?;
            let whole = caps.get(0)?;
            if whole.range() != (0..text.len()) {
                return None;
            }
            resolve(&rule.action, &caps, cwd, &rules.paths)?.1
        })
}

/// Whether viewport cell `at` lies inside the current selection.
pub fn selection_contains(vt: &Vt, at: CellPoint) -> bool {
    let Some((start, end, is_rect)) = vt.selection_range() else {
        return false;
    };
    let p = ScreenPoint::new(at.col, vt.viewport_top() + u64::from(at.row));
    if is_rect {
        p.row >= start.row && p.row <= end.row && p.col >= start.col && p.col <= end.col
    } else {
        p >= start && p <= end
    }
}

/// Google Search URL for `query`, collapsing whitespace and percent-encoding UTF-8 bytes.
pub fn google_search_url(query: &str) -> Option<String> {
    let normalized = query.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        return None;
    }
    let mut url = String::from("https://www.google.com/search?q=");
    for byte in normalized.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                url.push(byte as char);
            }
            b' ' => url.push('+'),
            other => {
                url.push('%');
                url.push(HEX[(other >> 4) as usize] as char);
                url.push(HEX[(other & 0x0f) as usize] as char);
            }
        }
    }
    Some(url)
}

const HEX: &[u8; 16] = b"0123456789ABCDEF";

/// Target for selected text: a matching link rule (URL, email, file) if one covers the whole
/// selection, otherwise a Google search URL.
pub fn selection_target(text: &str, rules: &LinkRules, cwd: Option<&Cwd>) -> Option<LinkTarget> {
    text_target(text, rules, cwd).or_else(|| google_search_url(text).map(LinkTarget::Url))
}

/// A hoverable/clickable hit covering the current selection when `at` is inside it.
pub fn selection_hit(vt: &Vt, at: CellPoint, rules: &LinkRules, cwd: Option<&Cwd>) -> Option<Hit> {
    if !selection_contains(vt, at) {
        return None;
    }
    let (start, end, _) = vt.selection_range()?;
    let text = vt.selection_text()?;
    let target = selection_target(&text, rules, cwd)?;
    Some(Hit {
        text,
        start,
        end,
        target: Some(target),
        rule: "selection".into(),
    })
}

/// The part of a match that counts and where opening it leads; `None` when it does not
/// qualify (a path that does not exist).
fn resolve(
    action: &LinkAction,
    caps: &Captures<'_>,
    cwd: Option<&Cwd>,
    paths: &PathKinds,
) -> Option<(Range<usize>, Option<LinkTarget>)> {
    let whole = caps.get(0)?;
    let text = whole.as_str();
    let at = |len: usize| whole.start()..whole.start() + len;
    Some(match action {
        LinkAction::Url => {
            let url = trim_url(text);
            let full = if url.len() >= 4 && url[..4].eq_ignore_ascii_case("www.") {
                format!("https://{url}")
            } else {
                url.to_owned()
            };
            (at(url.len()), Some(url_target(full, cwd, paths)))
        }
        LinkAction::Domain => {
            let url = caps.name("url")?;
            let path = caps.name("path").map_or("", |path| trim_url(path.as_str()));
            // `object.is(` is code.
            if caps.name("call").is_some() || !is_web_domain(caps.name("tld")?.as_str(), path) {
                return None;
            }
            let text = trim_url(url.as_str());
            (
                url.start()..url.start() + text.len(),
                Some(LinkTarget::Url(format!("https://{text}"))),
            )
        }
        LinkAction::Email => {
            let email = text.trim_end_matches('.');
            (
                at(email.len()),
                Some(LinkTarget::Url(format!("mailto:{email}"))),
            )
        }
        LinkAction::File => {
            if cwd.is_some_and(|c| !c.is_local()) {
                return None;
            }
            let (len, target) = file_target(text, cwd.map(|c| c.path.as_path()), paths)?;
            (at(len), Some(target))
        }
        LinkAction::Template(template) => {
            let mut url = String::new();
            caps.expand(template, &mut url);
            (at(text.len()), Some(url_target(url, cwd, paths)))
        }
        LinkAction::Select => (at(text.len()), None),
    })
}

/// `tld` ends the name of a web server, and not that of a file or of something in code.
fn is_web_domain(tld: &str, path: &str) -> bool {
    let is_in = |list: &str| {
        list.split_ascii_whitespace()
            .any(|known| known.eq_ignore_ascii_case(tld))
    };
    is_in(TOP_LEVEL_DOMAINS) || (path.len() > 1 && is_in(AMBIGUOUS_TOP_LEVEL_DOMAINS))
}

/// A URL without the punctuation that usually ends the sentence around it: trailing
/// `.,;:!?'"` and closing brackets that have no opening one inside.
fn trim_url(url: &str) -> &str {
    let mut end = url.len();
    while let Some(c) = url[..end].chars().next_back() {
        let unbalanced = |open: char, close: char| {
            let t = &url[..end];
            t.matches(open).count() < t.matches(close).count()
        };
        let trim = match c {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' => true,
            ')' => unbalanced('(', ')'),
            ']' => unbalanced('[', ']'),
            '}' => unbalanced('{', '}'),
            _ => false,
        };
        if !trim {
            break;
        }
        end -= c.len_utf8();
    }
    &url[..end]
}

/// The file of a `file://` address of this machine when it exists, else the address.
fn url_target(url: String, cwd: Option<&Cwd>, paths: &PathKinds) -> LinkTarget {
    file_url_target(&url, cwd, paths).unwrap_or(LinkTarget::Url(url))
}

fn file_url_target(url: &str, cwd: Option<&Cwd>, paths: &PathKinds) -> Option<LinkTarget> {
    if !url.get(..7)?.eq_ignore_ascii_case("file://") {
        return None;
    }
    let address = Cwd::parse(url)?;
    // In a remote directory, an address without a host is a file of that machine.
    if !address.is_local() || cwd.is_some_and(|c| !c.is_local()) {
        return None;
    }
    let mut path = address.path.to_str()?;
    if cfg!(windows) {
        // `file:///C:/x` names `C:/x`.
        path = path.trim_start_matches('/');
    }
    file_target(path, None, paths).map(|(_, target)| target)
}

/// An existing file named by `text` (`path`, `path:line` or `path:line:column`, a trailing
/// period allowed), resolved against `cwd` and the home directory. Returns the length of
/// the text that names it.
fn file_target(text: &str, cwd: Option<&Path>, paths: &PathKinds) -> Option<(usize, LinkTarget)> {
    // `:column` and `:line` from the end, so a drive letter (`C:\x`) stays in the path.
    let mut path = text;
    let mut numbers = Vec::new();
    while numbers.len() < 2
        && let Some((head, tail)) = path.rsplit_once(':')
        && !tail.is_empty()
        && tail.bytes().all(|b| b.is_ascii_digit())
    {
        numbers.insert(0, tail.parse().ok()?);
        path = head;
    }
    let path = if numbers.is_empty() {
        path.trim_end_matches('.')
    } else {
        path
    };
    if path.is_empty() {
        return None;
    }
    let (resolved, directory) = resolve_path(path, cwd, paths)?;
    let len = if numbers.is_empty() {
        path.len()
    } else {
        text.len()
    };
    Some((
        len,
        LinkTarget::File {
            path: resolved,
            line: numbers.first().copied(),
            column: numbers.get(1).copied(),
            directory,
        },
    ))
}

/// The full path, and whether it is a folder; `None` when nothing is there.
fn resolve_path(path: &str, cwd: Option<&Path>, paths: &PathKinds) -> Option<(PathBuf, bool)> {
    let candidate = if let Some(rest) = path.strip_prefix("~/").or(path.strip_prefix("~\\")) {
        etcetera::home_dir().ok()?.join(rest)
    } else {
        let path = Path::new(path);
        if path.is_absolute() {
            path.to_owned()
        } else {
            cwd?.join(path)
        }
    };
    match paths.kind(&candidate)? {
        PathKind::Missing => None,
        kind => Some((candidate, kind == PathKind::Folder)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_sentence_punctuation_from_urls() {
        assert_eq!(trim_url("https://a.b/c."), "https://a.b/c");
        assert_eq!(trim_url("https://a.b/c),"), "https://a.b/c");
        assert_eq!(
            trim_url("https://en.wikipedia.org/wiki/Rust_(language)"),
            "https://en.wikipedia.org/wiki/Rust_(language)"
        );
        assert_eq!(trim_url("https://a.b/x?y=1!"), "https://a.b/x?y=1");
    }

    #[test]
    fn files_need_to_exist() {
        let dir = std::env::temp_dir().join(format!("pytty-links-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/main.rs"), "").unwrap();
        let paths = PathKinds::default();
        let target = |text: &str| file_target(text, Some(&dir), &paths);
        assert_eq!(
            target("src/main.rs:12:5"),
            Some((
                16,
                LinkTarget::File {
                    path: dir.join("src/main.rs"),
                    line: Some(12),
                    column: Some(5),
                    directory: false,
                }
            ))
        );
        assert!(matches!(
            target("src"),
            Some((
                3,
                LinkTarget::File {
                    directory: true,
                    ..
                }
            ))
        ));
        // End of a sentence.
        assert_eq!(target("src/main.rs.").map(|t| t.0), Some(11));
        assert_eq!(target("src/missing.rs:3"), None);
        assert_eq!(
            file_target("src/main.rs", None, &paths),
            None,
            "relative without a cwd"
        );
        let absolute = dir.join("src/main.rs");
        assert!(file_target(absolute.to_str().unwrap(), None, &paths).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The Flatpak: the paths are those of the host, which the sandbox does not have.
    #[cfg(unix)]
    #[test]
    fn the_lookup_tells_what_a_path_is() {
        let paths = PathKinds::with_lookup(|path| match path.to_str() {
            Some("/host/notes.md") => Ok(PathKind::File),
            Some("/host/folder") => Ok(PathKind::Folder),
            Some("/host/slow") => Err(std::io::ErrorKind::TimedOut.into()),
            _ => Ok(PathKind::Missing),
        });
        let cwd = Path::new("/host");
        for (text, line, directory) in [
            ("/host/notes.md", None, Some(false)),
            ("notes.md:7", Some(7), Some(false)),
            ("folder", None, Some(true)),
            ("/host/slow", None, None),
            // The file system of this process has it, the host does not.
            (env!("CARGO_MANIFEST_DIR"), None, None),
        ] {
            let target = file_target(text, Some(cwd), &paths).map(|(_, target)| target);
            let expected = directory.map(|directory| LinkTarget::File {
                path: cwd.join(text.split(':').next().unwrap()),
                line,
                column: None,
                directory,
            });
            assert_eq!(target, expected, "{text}");
        }
    }

    #[test]
    fn remote_directory_disables_file_rules_until_a_local_directory_report() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let rules = LinkRules::default();
        let mut vt = Vt::new(80, 3).unwrap();
        vt.feed(b"Cargo.toml \x1b]8;;issue:42\x07Cargo.toml\x1b]8;;\x07");
        for (host, local) in [("other.invalid", false), ("localhost", true), ("", true)] {
            vt.feed(
                format!(
                    "\x1b]7;file://{host}/tmp\x07\x1b]1337;CurrentDir={}\x07",
                    path.parent().unwrap().display()
                )
                .as_bytes(),
            );
            let cwd = Cwd::reported(&vt);
            assert_eq!(
                hit_test(
                    &vt,
                    CellPoint { col: 1, row: 0 },
                    &rules,
                    cwd.as_ref(),
                    false
                )
                .is_some(),
                local
            );
            assert_eq!(
                text_target(path.to_str().unwrap(), &rules, cwd.as_ref()).is_some(),
                local
            );
            assert_eq!(
                hit_test(
                    &vt,
                    CellPoint { col: 12, row: 0 },
                    &rules,
                    cwd.as_ref(),
                    true
                )
                .unwrap()
                .target,
                Some(LinkTarget::Url("issue:42".into()))
            );
        }
    }

    #[test]
    fn an_address_that_a_program_broke_over_rows_is_one_link() {
        let hit = |rows: &[&str], col: u16, row: u16| {
            let mut vt = Vt::new(20, 6).unwrap();
            vt.feed(rows.join("\r\n").as_bytes());
            let rules = LinkRules::default();
            let hit = hit_test(&vt, CellPoint { col, row }, &rules, None, true)?;
            Some((hit.text, hit.start.row, hit.end.row, hit.end.col))
        };
        let rows = [
            "  see https://a.test",
            "  /PFz3r8vmGX6YPwiLU",
            "  kZzH. Then more",
        ];
        let whole = "https://a.test/PFz3r8vmGX6YPwiLUkZzH";
        for (col, row) in [(8, 0), (2, 1), (5, 2)] {
            assert_eq!(hit(&rows, col, row), Some((whole.into(), 0, 2, 5)));
        }
        assert_eq!(hit(&rows, 8, 2), None);
        // The next word of the text, a row that is not full, and the next item of a list.
        let short = Some(("https://a.test".to_owned(), 0, 0, 19));
        assert_eq!(
            hit(&["  see https://a.test", "  and then /more"], 8, 0),
            short
        );
        let early = Some(("https://a.test".to_owned(), 0, 0, 13));
        assert_eq!(hit(&["https://a.test", "/more"], 3, 0), early);
    }

    #[test]
    fn templates_fill_in_groups() {
        let rule = LinkRule::new(
            "ticket",
            r"\b([A-Z]+)-(\d+)\b",
            LinkAction::Template("https://issues.example/$1/$2".into()),
        )
        .unwrap();
        let caps = rule.regex.captures("see KUK-42 now").unwrap();
        let (range, target) = resolve(&rule.action, &caps, None, &PathKinds::default()).unwrap();
        assert_eq!(range, 4..10);
        assert_eq!(
            target,
            Some(LinkTarget::Url("https://issues.example/KUK/42".into()))
        );
    }

    #[test]
    fn handlers_only_apply_to_explicit_hyperlinks() {
        let config = crate::Config::from_toml(
            r#"
            [links.handlers]
            "test+issue" = ["viewer", "uri={url}", "{url}"]
            https = ["web viewer"]
            empty = []
        "#,
        )
        .unwrap();
        assert_eq!(config.link_diagnostics().len(), 1);
        let rules = config.link_rules();
        let uri = "TeSt+Issue:open/a%20b?x=$HOME&y=2";
        let mut vt = Vt::new(80, 4).unwrap();
        vt.feed(format!("\x1b]8;;{uri}\x07issue\x1b]8;;\x07 https://example.org").as_bytes());
        let target = |col| {
            hit_test(&vt, CellPoint { col, row: 0 }, &rules, None, true)
                .unwrap()
                .target
                .unwrap()
        };
        assert_eq!(
            target(1),
            LinkTarget::Handler(vec!["viewer".into(), format!("uri={uri}"), uri.into()])
        );
        assert_eq!(target(9), LinkTarget::Url("https://example.org".into()));
        assert_eq!(
            rules.hyperlink_target("https:x".into(), None),
            LinkTarget::Handler(vec!["web viewer".into(), "https:x".into()])
        );
        for uri in ["other:foo", "empty:foo"] {
            assert_eq!(
                rules.hyperlink_target(uri.into(), None),
                LinkTarget::Url(uri.into())
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn file_addresses_of_this_machine_lead_to_files() {
        let host = pytty_pty::hostname().unwrap();
        let paths = PathKinds::with_lookup(|path| match path.to_str() {
            Some("/host/a b.md") => Ok(PathKind::File),
            Some("/host/folder") => Ok(PathKind::Folder),
            _ => Ok(PathKind::Missing),
        });
        let rules = LinkRules {
            paths: Arc::new(paths),
            ..LinkRules::default()
        };
        let file = |line, column| LinkTarget::File {
            path: "/host/a b.md".into(),
            line,
            column,
            directory: false,
        };
        let folder = LinkTarget::File {
            path: "/host/folder".into(),
            line: None,
            column: None,
            directory: true,
        };
        let url = |url: &str| LinkTarget::Url(url.into());
        let here = Cwd::parse("file://localhost/host").unwrap();
        let elsewhere = Cwd::parse("file://other.invalid/host").unwrap();
        for (address, cwd, expected) in [
            ("file:///host/a%20b.md", &here, file(None, None)),
            ("FILE://LocalHost/host/a%20b.md", &here, file(None, None)),
            ("file:///host/folder", &here, folder.clone()),
            (&format!("file://{host}/host/folder"), &here, folder),
            // As Node.js prints them.
            ("file:///host/a%20b.md:3:7", &here, file(Some(3), Some(7))),
            // Not there, or not here.
            ("file:///host/none", &here, url("file:///host/none")),
            (
                "file://other.invalid/host/folder",
                &here,
                url("file://other.invalid/host/folder"),
            ),
            (
                "file:///host/folder",
                &elsewhere,
                url("file:///host/folder"),
            ),
            (
                "ssh://localhost/host/folder",
                &here,
                url("ssh://localhost/host/folder"),
            ),
        ] {
            assert_eq!(
                rules.hyperlink_target(address.into(), Some(cwd)),
                expected,
                "OSC 8 {address}"
            );
            assert_eq!(
                text_target(address, &rules, Some(cwd)),
                Some(expected),
                "printed {address}"
            );
        }
        // A handler of the scheme comes first, for OSC 8 only.
        let rules = rules.with_handlers([("file".into(), vec!["viewer".into()])].into());
        assert_eq!(
            rules.hyperlink_target("file:///host/folder".into(), Some(&here)),
            LinkTarget::Handler(vec!["viewer".into(), "file:///host/folder".into()])
        );
        assert!(matches!(
            text_target("file:///host/folder", &rules, Some(&here)),
            Some(LinkTarget::File { .. })
        ));
    }

    #[test]
    fn web_addresses_need_no_scheme() {
        let link = |line: &str, inside: &str| {
            let mut vt = Vt::new(80, 2).unwrap();
            vt.feed(line.as_bytes());
            let col = line[..line.find(inside).unwrap()].chars().count() as u16;
            let at = CellPoint { col, row: 0 };
            hit_test(&vt, at, &LinkRules::default(), None, true)
                .map(|hit| (hit.text, hit.target.unwrap()))
        };
        for (line, text) in [
            ("kakka.yle.fi", "kakka.yle.fi"),
            ("see yle.fi, hs.fi.", "yle.fi"),
            ("(example.com)", "example.com"),
            ("url=example.com:8080/a?b=1.", "example.com:8080/a?b=1"),
            ("EXAMPLE.COM", "EXAMPLE.COM"),
            ("hyv\u{e4}.fi", "hyv\u{e4}.fi"),
            ("docs.rs/regex", "docs.rs/regex"),
            ("foo.vercel.app", "foo.vercel.app"),
        ] {
            let url = LinkTarget::Url(format!("https://{text}"));
            assert_eq!(link(line, text), Some((text.to_owned(), url)), "{line}");
        }
        let second = link("yle.fi hs.fi", "hs.fi").unwrap();
        assert_eq!(second.0, "hs.fi", "names next to each other");
        for (line, inside) in [
            ("main.rs:12:5", "main"),
            ("install.sh", "install"),
            ("foo.test.py", "test"),
            ("README.md.", "README"),
            ("server.log", "server"),
            ("src/example.com", "example"),
            ("./example.com", "example"),
            ("Object.is(a, b)", "Object"),
            ("version 1.2.3", "1.2"),
            ("com.perkelelabs.PyTTY", "perkelelabs"),
        ] {
            assert_eq!(link(line, inside), None, "{line}");
        }
        let mail = link("me@yle.fi", "yle").unwrap();
        assert_eq!(mail.1, LinkTarget::Url("mailto:me@yle.fi".into()));
    }

    #[test]
    fn a_file_wins_over_a_web_address() {
        let paths = PathKinds::with_lookup(|_| Ok(PathKind::File));
        let rules = LinkRules {
            paths: Arc::new(paths),
            ..LinkRules::default()
        };
        let cwd = Cwd::parse("file:///tmp").unwrap();
        assert!(matches!(
            text_target("example.com", &rules, Some(&cwd)),
            Some(LinkTarget::File { .. })
        ));
        assert_eq!(
            text_target("example.com", &LinkRules::default(), None),
            Some(LinkTarget::Url("https://example.com".into()))
        );
    }

    #[test]
    fn built_in_rules_compile() {
        let names: Vec<_> = LinkRules::default()
            .rules()
            .iter()
            .map(|r| r.name.clone())
            .collect();
        assert_eq!(
            names,
            ["url", "email", "file", "domain", "git_hash", "ipv4", "ipv6"]
        );
    }

    #[test]
    fn non_whitespace_span_selects_the_surrounding_token() {
        let mut vt = Vt::new(30, 4).unwrap();
        vt.feed(b"a key:value PATH=/a:/b \xc3\xa4\xc3\xb6:\xc3\xbc\xc3\xb6");
        let token_at = |vt: &mut Vt, col, row| {
            let (start, end) = non_whitespace_span(vt, CellPoint { col, row })?;
            vt.select_cells(start, end, false).unwrap();
            vt.selection_text()
        };
        for col in 2..=10 {
            assert_eq!(
                token_at(&mut vt, col, 0).as_deref(),
                Some("key:value"),
                "col {col}"
            );
        }
        for col in 12..=21 {
            assert_eq!(
                token_at(&mut vt, col, 0).as_deref(),
                Some("PATH=/a:/b"),
                "col {col}"
            );
        }
        assert_eq!(token_at(&mut vt, 25, 0).as_deref(), Some("äö:üö"));
        assert_eq!(non_whitespace_span(&vt, CellPoint { col: 1, row: 0 }), None);
        assert_eq!(
            non_whitespace_span(&vt, CellPoint { col: 29, row: 0 }),
            None
        );

        // Across a soft wrap.
        let mut wrapped = Vt::new(10, 3).unwrap();
        wrapped.feed(b"x PATH=/aaa:/bbb y");
        assert_eq!(
            token_at(&mut wrapped, 5, 0).as_deref(),
            Some("PATH=/aaa:/bbb")
        );
        assert_eq!(
            token_at(&mut wrapped, 2, 1).as_deref(),
            Some("PATH=/aaa:/bbb")
        );
    }

    #[test]
    fn google_search_url_encodes_whitespace_punctuation_and_utf8() {
        assert_eq!(google_search_url("   \n\t  "), None);
        assert_eq!(
            google_search_url("hello   world\nline"),
            Some("https://www.google.com/search?q=hello+world+line".into())
        );
        assert_eq!(
            google_search_url("a&b?c#d+e%f=g"),
            Some("https://www.google.com/search?q=a%26b%3Fc%23d%2Be%25f%3Dg".into())
        );
        assert_eq!(
            google_search_url("päivä öljy å"),
            Some("https://www.google.com/search?q=p%C3%A4iv%C3%A4+%C3%B6ljy+%C3%A5".into())
        );
    }

    #[test]
    fn selection_target_prefers_links_and_falls_back_to_google() {
        let rules = LinkRules::default();
        assert_eq!(
            selection_target("www.example.org", &rules, None),
            Some(LinkTarget::Url("https://www.example.org".into()))
        );
        assert_eq!(
            selection_target("rust borrow checker", &rules, None),
            Some(LinkTarget::Url(
                "https://www.google.com/search?q=rust+borrow+checker".into()
            ))
        );
        assert_eq!(selection_target("  ", &rules, None), None);
    }
}
