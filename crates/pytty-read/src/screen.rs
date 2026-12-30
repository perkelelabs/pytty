//! What an agent shows only on its screen: what it does now, its questions, and how much of the
//! limits of the account is used. The programs change their screens, so nothing here decides
//! alone: where it finds nothing, the page shows the last rows of the terminal.

use std::collections::VecDeque;

use serde_json::{Value, json};

use crate::Agent;

/// The rows at the end of the screen that can have the line of the work: the prompt, a list of
/// tasks and queued messages can be below it.
const WORK_ROWS: usize = 40;
/// The rows at the end that can have the status line.
const STATUS_ROWS: usize = 8;
/// The most characters of the line of the work.
const MAX_WORK: usize = 80;
/// The signs in front of the place for a message, and of the chosen answer to a question.
const MARKS: [char; 4] = ['❯', '›', '>', '▸'];

/// The words of the agent for its work and what it adds to them: `Transmuting…`, `12s · ↓ 1k
/// tokens`.
pub fn work(agent: Agent, screen: &str) -> Option<(String, String)> {
    let rows = screen.trim_end().lines().rev().take(WORK_ROWS);
    rows.map(str::trim).find_map(|row| match agent {
        Agent::Claude => claude(row),
        Agent::Codex => codex(row),
        Agent::Antigravity => antigravity(row),
    })
}

/// The row without the sign of a spinner at its start.
fn after_sign(row: &str, is_sign: impl Fn(char) -> bool) -> Option<&str> {
    let mut chars = row.chars();
    chars.next().filter(|c| is_sign(*c))?;
    chars.as_str().strip_prefix(' ').map(str::trim_start)
}

fn whole(text: &str, about: &str) -> Option<(String, String)> {
    let fits = !text.is_empty() && text.chars().count() <= MAX_WORK;
    fits.then(|| (text.to_owned(), about.trim().to_owned()))
}

/// `✽ Transmuting… (14m 24s · ↓ 5.0k tokens)` or `✽ Transmuting... (4s)`
fn claude(row: &str) -> Option<(String, String)> {
    let row = after_sign(row, |c| "·✢✳✶✻✽*".contains(c))?;
    let (end, normalized) = match (row.find('…'), row.find("...")) {
        (Some(u), Some(a)) if a < u => (a + 3, format!("{}…", &row[..a])),
        (Some(u), _) => (u + '…'.len_utf8(), row[..u + '…'.len_utf8()].to_owned()),
        (None, Some(a)) => (a + 3, format!("{}…", &row[..a])),
        (None, None) => return None,
    };
    let rest = row[end..].trim();
    // Other text can have such a start and an ellipsis too, but it goes on after it.
    let about = match rest.strip_prefix('(') {
        Some(about) => about.strip_suffix(')').unwrap_or(about),
        None if rest.is_empty() => "",
        None => return None,
    };
    whole(&normalized, &without_hint(about))
}

/// `• Working (5s • esc to interrupt)`
fn codex(row: &str) -> Option<(String, String)> {
    let row = after_sign(row, |c| !c.is_alphanumeric())?;
    let (text, about) = row.split_once(" (")?;
    let about = about.split_once(')').map_or(about, |(about, _)| about);
    about.contains("to interrupt").then_some(())?;
    whole(text, &without_hint(about))
}

/// `⣾ Running command... 18s` or `⋮ Reading file...`
fn antigravity(row: &str) -> Option<(String, String)> {
    let (had_sign, row) = match after_sign(row, |c| !c.is_alphanumeric()) {
        Some(rest) => (true, rest),
        None => (false, row),
    };
    let (text, about) = row.split_once("...").or_else(|| row.split_once('…'))?;
    let text = text.trim();
    let about = about.trim().trim_matches(['(', ')']);
    let is_time = |word: &str| {
        word.ends_with(['h', 'm', 's']) && word.starts_with(|c: char| c.is_ascii_digit())
    };
    let is_work = !about.is_empty()
        && text.starts_with(char::is_uppercase)
        && about.split_whitespace().all(is_time);
    let is_plain_wait = about.is_empty()
        && (WAITS.contains(&text)
            || (had_sign
                && text.starts_with(char::is_uppercase)
                && !text.is_empty()
                && text.chars().all(|c| c.is_alphabetic() || c == ' ')
                && text.split_whitespace().count() <= 4));
    (is_work || is_plain_wait).then_some(())?;
    whole(&format!("{text}…"), about)
}

/// The lines of Antigravity that can come without a time.
const WAITS: [&str; 3] = ["Generating", "Thinking", "Working"];

/// The keys of the terminal are not those of the page.
fn without_hint(about: &str) -> String {
    let parts = about.split(['·', '•']).map(str::trim);
    let kept: Vec<&str> = parts
        .filter(|part| !part.contains("to interrupt"))
        .collect();
    kept.join(" · ")
}

/// The keys that make the agent read the messages that wait at once, as its screen names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendKeyCode {
    Enter,
    Escape,
    Tab,
    Letter(char),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SendKey {
    pub code: SendKeyCode,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// The keys that make the agent read the messages that wait at once, as its screen names them:
/// they can be other ones in the settings of the agent, and Claude Code has others for a terminal
/// that cannot report Ctrl+Enter. `None` when no message waits.
pub fn send_now(agent: Agent, screen: &str) -> Option<Vec<SendKey>> {
    // In a tall window Claude Code leaves most of the rows between the message and its field empty.
    let rows = screen.lines().rev().map(str::trim);
    let mut rows = rows.filter(|row| !row.is_empty()).take(WORK_ROWS);
    let keys = rows.find_map(|row| match agent {
        // `⎿  Queued · ctrl+enter to send now`
        Agent::Claude => {
            let hint = row.strip_prefix('⎿')?.trim().strip_prefix("Queued · ")?;
            hint.strip_suffix(" to send now")
        }
        // `Messages to be submitted after next tool call (press esc to interrupt and send
        // immediately)`
        Agent::Codex => {
            let (before, _) = row.split_once(" to interrupt and send immediately")?;
            Some(before.rsplit_once("press ")?.1)
        }
        // `▸ the message (alt+m to send immediately)`
        Agent::Antigravity => {
            let hint = row.strip_suffix(" to send immediately)")?;
            Some(hint.rsplit_once('(')?.1)
        }
    })?;
    keys.split_whitespace().map(chord).collect()
}

/// `ctrl+enter`, `alt+m`
fn chord(name: &str) -> Option<SendKey> {
    let name = name.to_lowercase();
    let mut parts: Vec<&str> = name.split('+').collect();
    let key = parts.pop()?;
    let (mut ctrl, mut alt, mut shift) = (false, false, false);
    for part in parts {
        match part {
            "ctrl" | "control" => ctrl = true,
            "alt" | "option" | "opt" | "meta" => alt = true,
            "shift" => shift = true,
            _ => return None,
        }
    }
    let code = match key {
        "enter" | "return" => SendKeyCode::Enter,
        "esc" | "escape" => SendKeyCode::Escape,
        "tab" => SendKeyCode::Tab,
        letter if letter.len() == 1 => {
            let ch = letter.chars().next()?;
            if !ch.is_ascii_lowercase() {
                return None;
            }
            SendKeyCode::Letter(ch)
        }
        _ => return None,
    };
    Some(SendKey {
        code,
        ctrl,
        alt,
        shift,
    })
}

/// The limits in a status line that shows them as `5h ▉░░░ 12% ↻3h31m` or `5h 12% resets in
/// 3h31m`, with the name of a group of models before the window for some agents: `gemini:7d`.
pub fn limits(screen: &str) -> Vec<Value> {
    let mut rows: Vec<&str> = screen.trim_end().lines().rev().take(STATUS_ROWS).collect();
    rows.reverse();
    let words: Vec<&str> = rows.iter().flat_map(|row| row.split_whitespace()).collect();
    let mut found = Vec::new();
    for (at, name) in words.iter().enumerate() {
        if !["5h", "7d"].contains(&name.rsplit(':').next().unwrap_or("")) {
            continue;
        }
        // A bar can be between the name and the number.
        let next = words[at + 1..].iter().take(2);
        let used = next.enumerate().find_map(|(i, word)| {
            let used: f64 = word.strip_suffix('%')?.parse().ok()?;
            Some((at + 1 + i, used))
        });
        let Some((at, used)) = used else { continue };
        let reset = match words.get(at + 1..at + 4) {
            Some(["resets", "in", time]) => Some(*time),
            _ => words.get(at + 1).and_then(|word| word.strip_prefix('↻')),
        };
        found.push(json!({ "name": name, "used": used, "reset": reset }));
    }
    found
}

/// The conversation that the status line of Codex names, with `thread-id` in it. On a narrow
/// screen the line has several rows, and can break after a `-` of the id or anywhere in it.
pub fn codex_conversation(screen: &str) -> Option<String> {
    let mut rows: Vec<&str> = screen.trim_end().lines().rev().take(STATUS_ROWS).collect();
    rows.reverse();
    let rows: Vec<&str> = rows.iter().map(|row| row.trim()).collect();
    let find = |line: &str| {
        let mut words = line.rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '-');
        words.find(|word| is_id(word)).map(str::to_owned)
    };
    find(&rows.join(" ").replace("- ", "-")).or_else(|| find(&rows.concat()))
}

/// A UUID of version 7, as Codex makes them.
fn is_id(word: &str) -> bool {
    word.len() == 36
        && word.bytes().enumerate().all(|(at, b)| match at {
            8 | 13 | 18 | 23 => b == b'-',
            14 => b == b'7',
            _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
        })
}

/// One answer that a question offers.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub text: String,
    pub about: String,
}

/// A question with a list of answers, one of them marked. The arrow keys move the mark, and Enter
/// takes the answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    pub rows: Vec<String>,
    pub choices: Vec<Choice>,
    pub marked: usize,
    /// Esc ends it without an answer, as its screen says.
    pub cancels: bool,
}

impl Question {
    /// What explains an answer can change while the question stays, such as `5 seconds ago`.
    pub fn same(&self, other: &Self) -> bool {
        let texts = |of: &Self| {
            of.choices
                .iter()
                .map(|c| c.text.clone())
                .collect::<Vec<_>>()
        };
        texts(self) == texts(other)
    }

    pub fn json(&self) -> Value {
        let choices = self.choices.iter().map(|choice| {
            let writes = ["Type something", "Other", "Write"]
                .iter()
                .any(|start| choice.text.starts_with(start));
            json!({ "text": choice.text, "about": choice.about, "writes": writes })
        });
        json!({ "text": self.rows.join("\n"), "choices": choices.collect::<Vec<_>>(), "marked": self.marked, "cancels": self.cancels })
    }
}

/// A row that is only a line or an empty part of a box.
fn is_rule(row: &str) -> bool {
    let row = row.trim();
    row.chars().count() > 5 && row.chars().all(|c| "─━═╌┄▔-╭╮╰╯┌┐└┘├┤".contains(c))
}

/// Without the sides of a box.
fn inner(row: &str) -> &str {
    let row = row.trim_end();
    let row = row.strip_suffix(['│', '┃']).unwrap_or(row).trim_end();
    let start = row.trim_start();
    start.strip_prefix(['│', '┃']).unwrap_or(row)
}

/// The marked sign, the number, and the text of a row such as `❯ 2. No`. The width is that of
/// what is before the text.
fn numbered(row: &str) -> Option<(bool, usize, &str, usize)> {
    let start = row.trim_start();
    let rest = start.strip_prefix(MARKS);
    let marked = rest.is_some_and(|rest| rest.starts_with([' ', '\u{a0}']));
    let rest = if marked { rest?.trim_start() } else { start };
    let (number, text) = rest.split_once(['.', ')'])?;
    let number = number.parse().ok().filter(|n| (1..30).contains(n))?;
    let text = text.strip_prefix(' ')?.trim();
    let width = row.trim_end().chars().count();
    let before = width - text.chars().count().min(width);
    (!text.is_empty()).then_some((marked, number, text, before))
}

/// The two columns of a row: what is after two spaces or more explains what is before them.
fn columns_of(text: &str) -> (&str, &str) {
    let (name, about) = text.split_once("  ").unwrap_or((text, ""));
    (name.trim_end(), about.trim_start())
}

/// `▸   More models`: a row in a list of numbered answers that opens or closes a part of it. The
/// marked sign, the text, and the column of its sign.
fn fold(row: &str) -> Option<(bool, &str, usize)> {
    let start = row.trim_start();
    let rest = start.strip_prefix('❯').map(str::trim_start);
    let sign = rest.unwrap_or(start);
    let text = sign.strip_prefix(['▸', '▾'])?.strip_prefix("  ")?.trim();
    let column = row.chars().count() - sign.chars().count();
    (!text.is_empty()).then_some((rest.is_some(), text, column))
}

fn indent(row: &str) -> usize {
    row.chars().take_while(|c| c.is_whitespace()).count()
}

fn join(to: &mut String, text: &str) {
    if !to.is_empty() && !text.is_empty() {
        to.push(' ');
    }
    to.push_str(text);
}

/// Whether the screen says that Esc ends the question.
fn cancels(rows: &[&str]) -> bool {
    let rows = rows.iter().rev().take(8).rev().map(|row| row.trim());
    let text = rows.collect::<Vec<_>>().join(" ").to_lowercase();
    text.contains("esc to cancel") || text.contains("esc to close")
}

/// The question at the end of the screen. `None` also when there is one that this cannot read
/// surely, such as one with several answers to tick. `columns` is the width of the terminal.
pub fn question(screen: &str, columns: usize) -> Option<Question> {
    let rows: Vec<&str> = screen.trim_end().lines().map(inner).collect();
    with_numbers(&rows, columns).or_else(|| without_numbers(&rows))
}

fn with_numbers(rows: &[&str], columns: usize) -> Option<Question> {
    let first = rows
        .iter()
        .rposition(|row| numbered(row).is_some_and(|(_, number, ..)| number == 1))?;
    // A question is the last thing on the screen.
    if rows.len() - first > 80 {
        return None;
    }
    let mut choices: Vec<Choice> = Vec::new();
    let mut marked = None;
    let mut numbers = 0;
    // Where the numbers, the text and what explains it start.
    let mut sign = 0;
    let mut column = 0;
    let mut second = None;
    let mut after = 0;
    let mut broken = false;
    let mut width = 0;
    for row in &rows[first..] {
        let before_it = std::mem::replace(&mut width, row.trim_end().chars().count());
        let part = fold(row).filter(|(.., at)| *at == sign && numbers > 0 && after == 0);
        let (mark, text) = if let Some((mark, text, _)) = part {
            (mark, text)
        } else if let Some((mark, number, text, before)) = numbered(row) {
            if number != numbers + 1 || broken {
                return None;
            }
            numbers = number;
            let start = row.trim_start().trim_start_matches(MARKS).trim_start();
            sign = row.chars().count() - start.chars().count();
            column = before;
            (mark, text)
        } else {
            let start = indent(row);
            let text = row.trim();
            if text.is_empty() || is_rule(row) {
                after += 1;
                continue;
            }
            // The place for a message is there again: the list above it is a part of the text.
            if text.starts_with(MARKS) {
                return None;
            }
            if after == 0 && start + 1 >= column {
                let last = choices.last_mut()?;
                // A text that did not fit goes on at the same column, and so does what explains it.
                if let Some(second) = second {
                    let (name, about) = if start + 1 >= second {
                        ("", text)
                    } else {
                        columns_of(text)
                    };
                    join(&mut last.text, name);
                    join(&mut last.about, about);
                    continue;
                }
                // The agents leave some columns free at the side.
                let word = text.split(' ').next().unwrap_or("").chars().count();
                let wrapped = last.about.is_empty() && before_it + 1 + word + 3 > columns;
                let to = if wrapped {
                    &mut last.text
                } else {
                    &mut last.about
                };
                join(to, text);
            } else {
                broken = true;
                after += 1;
                // Hints for the keys, not a text that goes on.
                if after > 8 {
                    return None;
                }
            }
            continue;
        };
        if mark && marked.replace(choices.len()).is_some() {
            return None;
        }
        let ticks = ["[ ]", "[x]", "[✓]", "[✔]", "☐", "☑", "☒"];
        if ticks.iter().any(|tick| text.starts_with(tick)) {
            return None;
        }
        let (name, about) = columns_of(text);
        let end = row.trim_end().chars().count();
        second = (!about.is_empty()).then(|| end - about.chars().count());
        choices.push(Choice {
            text: name.to_owned(),
            about: about.to_owned(),
        });
        after = 0;
    }
    if choices.len() < 2 {
        return None;
    }
    Some(Question {
        rows: text_above(rows, first),
        choices,
        marked: marked?,
        cancels: cancels(rows),
    })
}

/// A list where only the mark shows that it is one, so its last rows must name the keys for it:
/// `enter to confirm · esc to cancel`. One with a place to search, such as `/resume` of Claude
/// Code, has an empty row between its answers, and what explains each one is below it.
fn without_numbers(rows: &[&str]) -> Option<Question> {
    let end = rows.iter().rposition(|row| row.trim().is_empty())?;
    let hint: Vec<&str> = rows[end..].iter().map(|row| row.trim()).collect();
    let hint = hint.join(" ").to_lowercase();
    if !hint.contains("esc to ") {
        return None;
    }
    let text_of = |row: &str| {
        let text = row
            .trim_start()
            .strip_prefix('❯')?
            .strip_prefix(' ')?
            .trim();
        (!text.is_empty()).then(|| text.to_owned())
    };
    let mark = rows[..end].iter().rposition(|row| text_of(row).is_some())?;
    let column = indent(rows[mark]) + 2;
    let from = mark.saturating_sub(80);
    let search = rows[from..mark]
        .iter()
        .rposition(|row| row.trim_start().starts_with('⌕'))
        .map(|at| from + at);
    // A narrow terminal has no room for all keys.
    if search.is_none() && !hint.contains("enter to ") {
        return None;
    }
    let mut choices: Vec<Choice> = Vec::new();
    let mut marked = None;
    let is_answer =
        |at: usize| at == mark || (!rows[at].trim().is_empty() && indent(rows[at]) == column);
    let mut add = |at: usize, choices: &mut Vec<Choice>| {
        if at == mark {
            marked = Some(choices.len());
        }
        choices.push(Choice {
            text: text_of(rows[at]).unwrap_or_else(|| rows[at].trim().to_owned()),
            about: String::new(),
        });
    };
    let first = if let Some(search) = search {
        let mut starts = true;
        for (at, row) in rows.iter().enumerate().take(end).skip(search + 1) {
            if row.trim().is_empty() {
                starts = true;
            } else if starts && is_answer(at) {
                add(at, &mut choices);
                starts = false;
            } else if !starts {
                join(&mut choices.last_mut()?.about, row.trim());
            }
        }
        search
    } else {
        let first = (0..mark).rev().take_while(|&at| is_answer(at)).last();
        let first = first.unwrap_or(mark);
        for at in (first..end).take_while(|&at| is_answer(at)) {
            add(at, &mut choices);
        }
        first
    };
    if choices.len() < 2 {
        return None;
    }
    Some(Question {
        rows: text_above(rows, first),
        choices,
        marked: marked?,
        cancels: cancels(rows),
    })
}

/// What the question says above its answers, which start at `first`.
fn text_above(rows: &[&str], first: usize) -> Vec<String> {
    let from = first.saturating_sub(24);
    let above = &rows[from..first];
    let start = above.iter().rposition(|row| is_rule(row)).map(|at| at + 1);
    let start = start.unwrap_or_else(|| above.len().saturating_sub(8));
    let mut above: Vec<String> = above[start..]
        .iter()
        .map(|row| row.trim_end().to_owned())
        .collect();
    let edge = above.iter().filter(|row| !row.is_empty());
    let edge = edge
        .map(|row| row.chars().take_while(|c| *c == ' ').count())
        .min();
    for row in &mut above {
        *row = row.chars().skip(edge.unwrap_or(0)).collect();
    }
    let blank = |row: &String| row.is_empty();
    let skip = above.iter().take_while(|row| blank(row)).count();
    above.drain(..skip);
    while above.last().is_some_and(blank) {
        above.pop();
    }
    above
}

/// Whether the place for a message is at the end of the screen. A message that was sent looks
/// like one, so the place is empty, or has a line above it.
pub fn has_prompt(agent: Agent, screen: &str) -> bool {
    let rows: Vec<&str> = screen.trim_end().lines().rev().take(17).collect();
    rows.iter().enumerate().take(16).any(|(at, row)| {
        let Some(rest) = inner(row).trim_start().strip_prefix(MARKS) else {
            return false;
        };
        rest.trim().is_empty()
            || (rest.starts_with([' ', '\u{a0}'])
                && (agent == Agent::Codex || rows.get(at + 1).is_some_and(|row| is_rule(row))))
    })
}

/// The last rows with text.
pub fn tail(screen: &str) -> String {
    let rows: Vec<&str> = screen.trim_end().lines().collect();
    let mut kept: Vec<&str> = Vec::new();
    for row in rows.iter().rev().map(|row| row.trim_end()) {
        let blank = row.is_empty() || is_rule(row);
        if blank && kept.last().is_none_or(|last| last.is_empty()) {
            continue;
        }
        kept.push(if blank { "" } else { row });
        if kept.len() == 16 {
            break;
        }
    }
    kept.reverse();
    kept.join("\n").trim_matches('\n').to_owned()
}

/// The letters and digits of a text, to compare it with one that was laid out in another way.
pub fn squash(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The text of a terminal without the line ends that only its width made.
pub fn reflow(text: &str, columns: usize) -> String {
    let mut out = String::new();
    let mut before: Option<&str> = None;
    for row in text.trim_end().lines().map(str::trim_end) {
        let start = row.trim_start();
        let joins = before.is_some_and(|before| {
            let word = start.split(' ').next().unwrap_or("").chars().count();
            let is_text = |row: &str| !row.trim().is_empty() && !is_rule(row);
            let begins = start.starts_with(['•', '●', '⏺', '⎿', '-', '*', '│', '|', '#'])
                || start.starts_with(MARKS)
                || numbered(row).is_some();
            is_text(before)
                && is_text(row)
                && !begins
                && before.chars().count() + 1 + word > columns.saturating_sub(3)
                && !before.trim_start().starts_with(['│', '|'])
        });
        if joins {
            let full = before.is_some_and(|before| before.chars().count() >= columns);
            out.push_str(if full { "" } else { " " });
            out.push_str(start);
        } else {
            if before.is_some() {
                out.push('\n');
            }
            out.push_str(if is_rule(row) { "---" } else { row });
        }
        before = Some(row);
    }
    out
}

/// Recent committed log context used to anchor and deduplicate live screen streaming.
#[derive(Default)]
pub struct StreamContext {
    pub active: bool,
    pub recent_agents: VecDeque<(String, String)>,
    pub last_me: Option<String>,
    pub agent_after_me: bool,
}

/// Strips markdown link/image targets (`[label](url)` -> `label`) in linear time and squashes.
pub fn squash_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let is_image = open > 0 && rest.as_bytes()[open - 1] == b'!';
        if is_image {
            out.push_str(&rest[..open - 1]);
        } else {
            out.push_str(&rest[..open]);
        }
        let after_open = &rest[open + 1..];
        if let Some(close) = find_link_close(after_open) {
            let label = &after_open[..close];
            let after_close = &after_open[close + 1..];
            if let Some(target_rest) = after_close.strip_prefix('(')
                && let Some(end_paren) = find_balanced_paren(target_rest)
            {
                let target = target_rest[..end_paren].trim();
                let is_link_target = target.starts_with("http://")
                    || target.starts_with("https://")
                    || target.starts_with("file://")
                    || (!target.is_empty() && !target.contains('\n'));
                if is_link_target {
                    out.push_str(label);
                    rest = &target_rest[end_paren + 1..];
                    continue;
                }
            }
        }
        if is_image {
            out.push('!');
        }
        out.push('[');
        rest = after_open;
    }
    out.push_str(rest);
    squash(&out)
}

fn find_link_close(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut escaped = false;
    for (idx, ch) in text.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '[' => depth += 1,
            ']' if depth == 0 => return Some(idx),
            ']' => depth -= 1,
            '\n' => return None,
            _ => {}
        }
    }
    None
}

fn find_balanced_paren(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (idx, ch) in text.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' if depth == 0 => return Some(idx),
            ')' => depth -= 1,
            '\n' => return None,
            _ => {}
        }
    }
    None
}

fn fence_marker(line: &str) -> Option<(char, usize)> {
    let trimmed = line.trim_start();
    let ch = trimmed.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let count = trimmed.chars().take_while(|c| *c == ch).count();
    (count >= 3).then_some((ch, count))
}

fn is_box_border_row(row: &str) -> bool {
    let trimmed = row.trim();
    trimmed.chars().count() > 2 && trimmed.chars().all(|c| "┌┬┐├┼┤└┴┘─━═╌┄-".contains(c))
}

fn is_table_row(row: &str) -> bool {
    let trimmed = row.trim();
    trimmed.contains('|') || trimmed.contains('│') || is_box_border_row(trimmed)
}

fn is_markdown_block_start(row: &str) -> bool {
    let start = row.trim_start();
    start.starts_with(['•', '●', '⏺', '⎿', '#', '>'])
        || start.starts_with("- ")
        || start.starts_with("* ")
        || start.starts_with("+ ")
        || start.starts_with(MARKS)
        || numbered(row).is_some()
        || is_rule(row)
        || is_table_row(row)
}

fn reflow_markdown(text: &str, columns: usize) -> String {
    let mut out = String::new();
    let mut before: Option<&str> = None;
    let mut fence: Option<(char, usize)> = None;
    for row in text.trim_end().lines().map(str::trim_end) {
        if let Some((fc, fcount)) = fence {
            if before.is_some() {
                out.push('\n');
            }
            out.push_str(row);
            if let Some((c, n)) = fence_marker(row)
                && c == fc
                && n >= fcount
                && row.trim_start()[n..].trim().is_empty()
            {
                fence = None;
            }
            before = Some(row);
            continue;
        }
        if let Some((c, n)) = fence_marker(row) {
            if before.is_some() {
                out.push('\n');
            }
            out.push_str(row);
            fence = Some((c, n));
            before = Some(row);
            continue;
        }
        let start = row.trim_start();
        let joins = before.is_some_and(|prev| {
            let word = start.split(' ').next().unwrap_or("").chars().count();
            let is_prose = |r: &str| {
                !r.trim().is_empty() && !is_rule(r) && !is_table_row(r) && fence_marker(r).is_none()
            };
            let prev_start = prev.trim_start();
            let prev_breaks =
                prev_start.starts_with('#') || prev_start.starts_with('>') || is_table_row(prev);
            is_prose(prev)
                && is_prose(row)
                && !prev_breaks
                && !is_markdown_block_start(row)
                && prev.chars().count() + 1 + word > columns.saturating_sub(3)
        });
        if joins {
            let full = before.is_some_and(|prev| prev.chars().count() >= columns);
            out.push_str(if full { "" } else { " " });
            out.push_str(start);
        } else {
            if before.is_some() {
                out.push('\n');
            }
            out.push_str(if is_rule(row) { "---" } else { row });
        }
        before = Some(row);
    }
    out
}

fn is_scroll_indicator(trimmed: &str) -> bool {
    trimmed.starts_with('↓') && trimmed.contains("line")
}

fn is_finished_summary(trimmed: &str) -> bool {
    if trimmed.starts_with("* recap:")
        || trimmed.starts_with("✻ recap:")
        || trimmed.starts_with(":: Compacted")
        || (trimmed.starts_with("copied ") && trimmed.ends_with("to clipboard"))
    {
        return true;
    }
    let Some(rest) = after_sign(trimmed, |c| "·✢✳✶✻✽*".contains(c)) else {
        return false;
    };
    rest.starts_with(char::is_uppercase) && rest.contains(" for ")
}

fn is_tool_call_header(first: &str) -> bool {
    let Some((head, _)) = first.split_once('(') else {
        return false;
    };
    !head.is_empty()
        && head
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b'-'))
}

fn is_counted_tool_summary(trimmed: &str) -> bool {
    const VERBS: [&str; 6] = ["Ran ", "Read ", "Edited ", "Updated ", "Wrote ", "Running "];
    VERBS.iter().any(|verb| {
        trimmed
            .strip_prefix(verb)
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
    })
}

fn is_claude_tool_status(first: &str, single_line: bool) -> bool {
    if first.is_empty()
        || first.starts_with("Background command \"")
        || is_tool_call_header(first)
        || is_counted_tool_summary(first)
    {
        return true;
    }
    if !single_line {
        return false;
    }
    const PREFIXES: [&str; 8] = [
        "Running ",
        "Reading ",
        "Searching ",
        "Editing ",
        "Writing ",
        "Updating ",
        "Fetching ",
        "Exploring ",
    ];
    let has_prefix = PREFIXES.iter().any(|p| first.starts_with(p));
    if !has_prefix {
        return false;
    }
    first.ends_with('…')
        || first.ends_with("...")
        || ["shell command", "file", "task", "agent"]
            .iter()
            .any(|word| first.contains(word))
}

fn is_codex_tool_bullet(first: &str) -> bool {
    const PREFIXES: [&str; 10] = [
        "Ran ",
        "Explored ",
        "Edited ",
        "Created ",
        "Deleted ",
        "Read ",
        "Called ",
        "Working (",
        "Thinking",
        "Messages to be submitted",
    ];
    PREFIXES.iter().any(|p| first.starts_with(p))
}

fn unindent_two(row: &str) -> &str {
    row.strip_prefix("  ").unwrap_or(row)
}

fn matches_committed(cand_sq: &str, committed: &str, newest: bool) -> bool {
    if committed.is_empty() {
        return false;
    }
    if cand_sq == committed {
        return true;
    }
    if newest {
        if cand_sq.len() >= 16 && (committed.ends_with(cand_sq) || committed.starts_with(cand_sq)) {
            return true;
        }
        if committed.len() >= 32 && cand_sq.ends_with(committed) {
            return true;
        }
        if cand_sq.chars().count() >= 40 && committed.chars().count() >= 40 {
            let prefix: String = cand_sq.chars().take(20).collect();
            let suffix: String = cand_sq
                .chars()
                .rev()
                .take(20)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            if committed.contains(&prefix) && committed.contains(&suffix) {
                return true;
            }
        }
    } else if cand_sq.len() >= 24 && committed.ends_with(cand_sq) {
        return true;
    }
    false
}

/// Extracts the live in-progress assistant reply from the bottom of the terminal screen,
/// anchored against the latest user prompt and deduplicated against committed log items.
pub fn stream(agent: Agent, screen: &str, columns: usize, log: &StreamContext) -> Option<String> {
    if !log.active {
        return None;
    }
    let rows: Vec<&str> = screen.trim_end().lines().collect();
    if rows.is_empty() {
        return None;
    }

    // 1. Strip bottom prompt box and chrome.
    let mut end = rows.len();
    let search_from = rows.len().saturating_sub(20);
    let prompt_at = (search_from..rows.len()).rev().find(|&at| {
        let Some(rest) = inner(rows[at]).trim_start().strip_prefix(MARKS) else {
            return false;
        };
        rest.trim().is_empty()
            || (rest.starts_with([' ', '\u{a0}'])
                && (agent == Agent::Codex || (at > 0 && is_rule(rows[at - 1]))))
    });
    if let Some(at) = prompt_at {
        end = at;
        while end > 0 {
            let trimmed = rows[end - 1].trim();
            if trimmed.is_empty() || is_rule(rows[end - 1]) || is_scroll_indicator(trimmed) {
                end -= 1;
            } else {
                break;
            }
        }
    }

    while end > 0 {
        let row = rows[end - 1];
        let trimmed = row.trim();
        let is_queued = (trimmed.starts_with('⎿') && trimmed.contains("Queued ·"))
            || trimmed.contains("to send now")
            || trimmed.contains("to send immediately)")
            || trimmed.contains("to interrupt and send immediately")
            || trimmed.starts_with("↳ ");
        if is_queued {
            end -= 1;
            while end > 0 && rows[end - 1].trim().is_empty() {
                end -= 1;
            }
            if end > 0 {
                let prev = rows[end - 1].trim_start();
                if prev.starts_with("❯ ") || prev.starts_with("▸ ") {
                    end -= 1;
                }
            }
            continue;
        }
        let strip = trimmed.is_empty()
            || is_rule(row)
            || work(agent, row).is_some()
            || (trimmed.starts_with('⎿') && trimmed.contains("Tip:"))
            || is_finished_summary(trimmed)
            || is_scroll_indicator(trimmed)
            || trimmed.starts_with("⏵⏵")
            || trimmed.contains("esc to interrupt")
            || trimmed.contains("ctrl+o to expand")
            || !limits(row).is_empty();
        if strip {
            end -= 1;
        } else {
            break;
        }
    }
    if end == 0 {
        return None;
    }

    // 2. Extract the trailing candidate assistant block.
    let (start, unindented) = match agent {
        Agent::Claude => {
            let last_trimmed = rows[end - 1].trim();
            if is_counted_tool_summary(last_trimmed)
                || (last_trimmed.starts_with("… +") && last_trimmed.contains("line"))
            {
                return None;
            }
            let mut found = None;
            for i in (0..end).rev() {
                let row = rows[i];
                if let Some(rest) = row.strip_prefix("● ").or_else(|| row.strip_prefix("⏺ ")) {
                    found = Some((i, rest));
                    break;
                }
                let trimmed = row.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if trimmed.starts_with('⎿') || !row.starts_with("  ") {
                    return None;
                }
            }
            let (start, first_raw) = found?;
            let first = first_raw.trim();
            let single_line =
                start + 1 == end || rows[start + 1..end].iter().all(|row| row.trim().is_empty());
            if is_claude_tool_status(first, single_line) {
                return None;
            }
            let mut lines = Vec::with_capacity(end - start);
            lines.push(first_raw);
            for row in &rows[start + 1..end] {
                lines.push(unindent_two(row));
            }
            (start, lines.join("\n"))
        }
        Agent::Codex => {
            let mut found = None;
            for i in (0..end).rev() {
                let row = rows[i];
                if let Some(rest) = row.strip_prefix("• ") {
                    found = Some((i, rest));
                    break;
                }
                let trimmed = row.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if trimmed.starts_with(['└', '│']) || !row.starts_with("  ") {
                    return None;
                }
            }
            let (start, first_raw) = found?;
            let first = first_raw.trim();
            if first.is_empty() || is_codex_tool_bullet(first) {
                return None;
            }
            let mut lines = Vec::with_capacity(end - start);
            lines.push(first_raw);
            for row in &rows[start + 1..end] {
                lines.push(unindent_two(row));
            }
            (start, lines.join("\n"))
        }
        Agent::Antigravity => {
            let mut block_start = end;
            while block_start > 0 {
                let row = rows[block_start - 1];
                if row.trim().is_empty() || row.starts_with("  ") {
                    block_start -= 1;
                } else {
                    break;
                }
            }
            let start = (block_start..end).find(|&i| !rows[i].trim().is_empty())?;
            let first = rows[start].trim();
            if first.starts_with("● [")
                || first.starts_with("Ran ")
                || first.starts_with("Read ")
                || first.starts_with("Edited ")
            {
                return None;
            }
            let lines: Vec<&str> = rows[start..end]
                .iter()
                .map(|row| unindent_two(row))
                .collect();
            (start, lines.join("\n"))
        }
    };

    // 3. Ensure the block comes after the user's latest prompt when no agent message followed it.
    if !log.agent_after_me
        && let Some(me) = log.last_me.as_deref()
        && me.len() >= 8
    {
        let prefix: String = me.chars().take(32).collect();
        let needle = if prefix.len() >= 8 { &prefix } else { me };
        let me_row = (0..end).rev().find(|&i| {
            let sq = squash(rows[i]);
            if sq.len() >= 8 && (sq.contains(needle) || me.starts_with(&sq)) {
                return true;
            }
            if i + 1 < end {
                let joined = format!("{}{}", sq, squash(rows[i + 1]));
                return joined.len() >= 8 && joined.contains(needle);
            }
            false
        });
        if let Some(me_row) = me_row
            && start <= me_row
        {
            return None;
        }
    }

    // 4. Reflow markdown and deduplicate against last_me and recent_agents.
    let candidate = reflow_markdown(&unindented, columns.saturating_sub(2))
        .trim()
        .to_owned();
    let cand_sq = squash(&candidate);
    if cand_sq.is_empty() {
        return None;
    }
    if let Some(me) = log.last_me.as_deref()
        && (cand_sq == me || (cand_sq.len() >= 12 && me.contains(&cand_sq)))
    {
        return None;
    }
    let last_idx = log.recent_agents.len().checked_sub(1);
    for (idx, (raw_sq, plain_sq)) in log.recent_agents.iter().enumerate() {
        let newest = Some(idx) == last_idx;
        if matches_committed(&cand_sq, raw_sq, newest)
            || matches_committed(&cand_sq, plain_sq, newest)
        {
            return None;
        }
    }
    Some(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(text: &str, about: &str) -> Option<(String, String)> {
        Some((text.to_owned(), about.to_owned()))
    }

    #[test]
    fn the_words_of_claude() {
        let screen = "● Done… (not this)\n\n❯ next\n  ⎿  Queued · ctrl+enter to send now\n\n\
            ✽ Transmuting… (14m 24s · ↓ 5.0k tokens)\n  ⎿  Tip: Use /btw\n\n────\n❯ Press up\n────\n  ~ │ x\n";
        let is = pair("Transmuting…", "14m 24s · ↓ 5.0k tokens");
        assert_eq!(work(Agent::Claude, screen), is);
        let hint = "✻ Fixing the bug… (3s · esc to interrupt)";
        assert_eq!(work(Agent::Claude, hint), pair("Fixing the bug…", "3s"));
        assert_eq!(work(Agent::Claude, "* Musing…"), pair("Musing…", ""));
        assert_eq!(work(Agent::Claude, "✻ Worked for 3m 2s"), None);
        assert_eq!(work(Agent::Claude, "* a list… that goes on"), None);
    }

    #[test]
    fn the_words_of_codex_and_antigravity() {
        let codex = "• Ran ls (ok)\n\n◦ Exploring the code (1m 05s • esc to interrupt)\n\n› Ask";
        assert_eq!(
            work(Agent::Codex, codex),
            pair("Exploring the code", "1m 05s")
        );
        assert_eq!(work(Agent::Codex, "• Ran ls (ok)"), None);
        let agy = "⣾ Running command... 1m 18s\n> ";
        assert_eq!(
            work(Agent::Antigravity, agy),
            pair("Running command…", "1m 18s")
        );
        assert_eq!(
            work(Agent::Antigravity, "Generating..."),
            pair("Generating…", "")
        );
        assert_eq!(
            work(Agent::Antigravity, "⋮ Reading file..."),
            pair("Reading file…", "")
        );
        assert_eq!(
            work(Agent::Antigravity, "⋮ Running command..."),
            pair("Running command…", "")
        );
        assert_eq!(
            work(Agent::Antigravity, "⋮ Loading..."),
            pair("Loading…", "")
        );
        assert_eq!(work(Agent::Antigravity, "Wait... what is this"), None);
    }

    #[test]
    fn the_keys_that_send_now() {
        let key = |code, ctrl, alt, shift| SendKey {
            code,
            ctrl,
            alt,
            shift,
        };
        let claude = "❯ next\n  ⎿  Queued · ctrl+enter to send now\n────\n❯ \n";
        assert_eq!(
            send_now(Agent::Claude, claude),
            Some(vec![key(SendKeyCode::Enter, true, false, false)])
        );
        let two = "❯ next\n  ⎿  Queued · ctrl+x ctrl+s to send now\n";
        assert_eq!(
            send_now(Agent::Claude, two),
            Some(vec![
                key(SendKeyCode::Letter('x'), true, false, false),
                key(SendKeyCode::Letter('s'), true, false, false),
            ])
        );
        let agy = "▸ Say (it) now. (alt+m to send immediately)\n────\n>";
        assert_eq!(
            send_now(Agent::Antigravity, agy),
            Some(vec![key(SendKeyCode::Letter('m'), false, true, false)])
        );
        let codex = "• Messages to be submitted after next tool call (press esc to interrupt and \
            send immediately)\n  ↳ next";
        assert_eq!(
            send_now(Agent::Codex, codex),
            Some(vec![key(SendKeyCode::Escape, false, false, false)])
        );
        let tall = format!(
            "❯ next\n  ⎿  Queued · ctrl+enter to send now\n{}❯ \n",
            "\n".repeat(80)
        );
        assert_eq!(
            send_now(Agent::Claude, &tall),
            send_now(Agent::Claude, claude)
        );
        // A text about it is not a message that waits.
        assert_eq!(
            send_now(Agent::Claude, "press ctrl+enter to send now"),
            None
        );
        assert_eq!(
            send_now(Agent::Codex, "• Working (5s • esc to interrupt)"),
            None
        );
    }

    #[test]
    fn the_limits_of_a_status_line() {
        let claude = "a 5h trip costs 9%\n1\n2\n3\n4\n5\n6\n7\n  Opus │ ▉▉ 77% 307k/1M │ 5h ▉░░░ 12% resets in 3h31m · 7d ▉▉░░ 40% resets in 4d18h │ $6";
        assert_eq!(
            limits(claude),
            [
                json!({ "name": "5h", "used": 12.0, "reset": "3h31m" }),
                json!({ "name": "7d", "used": 40.0, "reset": "4d18h" }),
            ]
        );
        assert_eq!(
            limits("G │ 3p:5h ░░░ 0% · gemini:7d ↻3d8h 60%"),
            [
                json!({ "name": "3p:5h", "used": 0.0, "reset": null }),
                json!({ "name": "gemini:7d", "used": 60.0, "reset": null }),
            ]
        );
        assert!(limits("in 5h we meet").is_empty());
    }

    #[test]
    fn the_status_line_of_codex_names_the_conversation() {
        let id = "01a2a979-287c-70f0-b250-da16011ecc19";
        let other = "01a2a978-53b0-7083-9806-d0a2f0d4e834";
        let screen = format!("see {other}\n\n> Ask\n  ~/a \u{b7} main \u{b7} {id} \u{b7} gpt\n\n");
        assert_eq!(codex_conversation(&screen).as_deref(), Some(id));
        let far = format!("{other}\n{}", "row\n".repeat(STATUS_ROWS));
        assert_eq!(codex_conversation(&far), None);
        let (start, end) = id.split_at(24);
        let narrow = format!("> Ask\n\n  ~/a \u{b7} {start}   \n  {end} \u{b7} gpt\n  ? for help");
        assert_eq!(codex_conversation(&narrow).as_deref(), Some(id));
        assert_eq!(codex_conversation(&format!("a{id}")), None);
    }

    fn texts(question: &Question) -> Vec<&str> {
        question.choices.iter().map(|c| c.text.as_str()).collect()
    }

    #[test]
    fn a_question_with_its_answers() {
        let claude = "● I run it now.\n\n──────────────────────\n Bash command\n\n   rm -r build\n   Delete the build\n\n \
            Do you want to proceed?\n ❯ 1. Yes\n   2. Yes, and don't ask again for rm\n      commands in ~/work\n   3. No, and tell Claude what to do (esc)\n\n Esc to cancel · Tab to amend\n";
        let is = question(claude, 80).unwrap();
        assert_eq!(is.marked, 0);
        assert_eq!(
            texts(&is),
            [
                "Yes",
                "Yes, and don't ask again for rm",
                "No, and tell Claude what to do (esc)"
            ]
        );
        assert_eq!(is.choices[1].about, "commands in ~/work");
        assert_eq!(
            is.rows.first().map(String::as_str),
            Some("Bash command"),
            "{:?}",
            is.rows
        );
        assert_eq!(
            is.rows.last().map(String::as_str),
            Some("Do you want to proceed?")
        );

        let boxed =
            "╭────────────╮\n│ Run it?    │\n│   1. Yes   │\n│ > 2. No    │\n╰────────────╯";
        let is = question(boxed, 80).unwrap();
        assert_eq!(
            (texts(&is), is.marked, is.rows.clone()),
            (vec!["Yes", "No"], 1, vec!["Run it?".to_owned()])
        );

        let codex = "  Would you like to run the following command?\n\n  $ touch x\n\n› 1. Yes, proceed (y)\n  2. No (esc)\n\n  Press enter to confirm or esc to cancel";
        assert_eq!(question(codex, 80).unwrap().marked, 0);
    }

    #[test]
    fn the_models_of_claude() {
        let wide = "❯ /model\n▔▔▔▔▔▔▔▔▔▔▔▔\n  Select model\n  Your pick is the default.\n\n    1.  Default (recommended)  Opus 5.6 · For everyday tasks\n  ❯ 2.  Opus 5.6 ✔             For everyday tasks\n    ▸   More models\n\n  ◐ Medium effort (default) ←/→ to adjust\n\n  ↑/↓ to navigate · enter to save · esc to cancel";
        let is = question(wide, 80).unwrap();
        assert_eq!(
            texts(&is),
            ["Default (recommended)", "Opus 5.6 ✔", "More models"]
        );
        assert_eq!(is.choices[0].about, "Opus 5.6 · For everyday tasks");
        assert_eq!((is.marked, is.cancels), (1, true));
        assert_eq!(is.rows, ["Select model", "Your pick is the default."]);

        let open = "    1.  Default  For all\n  ❯ ▾   More models\n    2.  Opus 5   For more\n\n  esc to cancel";
        let is = question(open, 80).unwrap();
        assert_eq!(texts(&is), ["Default", "More models", "Opus 5"]);
        assert_eq!(is.marked, 1);

        let narrow = "  Select model\n\n    1.  Default        Opus 5.6\n        (recommended)\n  ❯ 2.  Opus 5.6 ✔     For complex\n                       work\n    ▸   More models\n\n  enter to save · esc to\n  cancel";
        let is = question(narrow, 37).unwrap();
        assert_eq!(
            texts(&is),
            ["Default (recommended)", "Opus 5.6 ✔", "More models"]
        );
        assert_eq!(is.choices[1].about, "For complex work");
        assert!(is.cancels);
    }

    #[test]
    fn a_list_without_numbers() {
        let resume = "❯ /resume\n▔▔▔▔▔▔▔▔▔▔▔▔\n  Resume session\n\n  ⌕ type to search\n\n    Water the tomatoes\n    3 seconds ago · main\n\n  ❯ A new fence\n    1 day ago · main ·\n    /garden\n\n    Seeds\n    2 days ago · main\n\n  ↑/↓ to navigate · enter to resume · esc\n  to close";
        let is = question(resume, 80).unwrap();
        assert_eq!(texts(&is), ["Water the tomatoes", "A new fence", "Seeds"]);
        assert_eq!(is.choices[1].about, "1 day ago · main · /garden");
        assert_eq!((is.marked, is.cancels), (1, true));
        assert_eq!(is.rows, ["Resume session"]);
        let later = question(&resume.replace("3 seconds", "4 seconds"), 80).unwrap();
        assert!(is.same(&later));
        let one =
            "  ⌕ type to search\n\n  ❯ Seeds\n    2 days ago\n\n  enter to resume · esc to close";
        assert_eq!(question(one, 80), None, "its time is no answer");

        let trust = " Trust this folder?\n\n Files here can run code.\n\n ❯ No, exit\n   Yes, I trust this folder\n\n enter to confirm · esc to cancel";
        let is = question(trust, 80).unwrap();
        assert_eq!(texts(&is), ["No, exit", "Yes, I trust this folder"]);
        assert_eq!(is.marked, 0);

        let message = "❯ a message\n  its second row\n\n  Press any key";
        assert_eq!(question(message, 80), None);
        let place = "────────\n❯ a draft\n  goes on\n────────\n  ~ │ Opus";
        assert_eq!(question(place, 80), None);
    }

    #[test]
    fn what_is_no_question_or_not_a_sure_one() {
        let list = "Plan:\n❯ 1. Look\n  2. Fix\n\n────────\n❯ \n────────\n  ~ │ Opus";
        assert_eq!(question(list, 80), None, "a message with a list");
        assert_eq!(
            question("  1. Look\n  2. Fix", 80),
            None,
            "nothing is marked"
        );
        assert_eq!(question("❯ 1. [ ] One\n  2. [ ] Two", 80), None, "ticks");
        assert_eq!(question("❯ 1. One\n  3. Three", 80), None);
        assert_eq!(question("❯ 1. One", 80), None);
        assert!(has_prompt(Agent::Claude, list));
        let written = list.replace("❯ \n", "❯ a draft\n");
        assert!(has_prompt(Agent::Claude, &written));
        let sent = "❯ a message\n\nPress any key";
        assert!(!has_prompt(Agent::Claude, sent));
        let narrow = "❯ 1. Yes, and do not ask again for\n     water\n  2. No\n     Stop";
        let choices = question(narrow, 40).unwrap().choices;
        assert_eq!(choices[0].text, "Yes, and do not ask again for water");
        assert_eq!(
            (choices[1].text.as_str(), choices[1].about.as_str()),
            ("No", "Stop")
        );
        assert_eq!(tail("a\n\n\n──────────\n\nb  \n\n"), "a\n\nb");
    }

    #[test]
    fn rows_of_a_narrow_terminal_join() {
        let narrow = "  Kaikki tallennettu ja\n  kansioon\n  dev/lab/esox/sdr-radio\n  /README.md\n\n• Ensimmäinen asia on\n  tässä\n• Toinen\n──────────\n> ";
        assert_eq!(
            reflow(narrow, 24),
            "  Kaikki tallennettu ja kansioon dev/lab/esox/sdr-radio/README.md\n\n• Ensimmäinen asia on tässä\n• Toinen\n---\n>"
        );
    }

    fn active_ctx() -> StreamContext {
        StreamContext {
            active: true,
            ..Default::default()
        }
    }

    #[test]
    fn stream_extracts_claude_markdown_and_reflows_safely() {
        let screen = concat!(
            "❯ explain streaming in bubble mode\n",
            "\n",
            "● Here is how live streaming works in practice when output\n",
            "  arrives faster than the JSONL log flushes.\n",
            "\n",
            "  ```rust\n",
            "  let a = 1;\n",
            "  let b = 2;\n",
            "  ```\n",
            "\n",
            "  - First item\n",
            "  - Second item\n",
            "\n",
            "✻ Writing… (4s · ↓ 512 tokens)\n",
            "────────────────────────────────────────────────────\n",
            "❯ \n",
            "────────────────────────────────────────────────────\n",
            "  ~/dev/pytty │ Opus 5.6\n",
        );
        let got = stream(Agent::Claude, screen, 60, &active_ctx()).expect("stream text");
        assert!(got.contains(
            "Here is how live streaming works in practice when output arrives faster than the JSONL log flushes."
        ));
        assert!(got.contains("```rust\nlet a = 1;\nlet b = 2;\n```"));
        assert!(got.contains("- First item\n- Second item"));
        assert!(!got.contains("Writing…"));
        assert!(!got.contains("Opus 5.6"));
    }

    #[test]
    fn stream_rejects_claude_tool_and_status_bullets() {
        let ctx = active_ctx();
        let cases = [
            "● Running 1 shell command…\n\n✻ Twisting… (3s)\n────────\n❯ \n────────\n",
            "● Bash(ls -la)\n  ⎿  total 8\n\n✻ Working… (2s)\n────────\n❯ \n────────\n",
            "● Background command \"Rebuild parts\" completed (exit code 0)\n\n✻ Working… (1s)\n────────\n❯ \n────────\n",
            "  Ran 1 shell command\n\n✻ Working… (1s)\n────────\n❯ \n────────\n",
            "● Reading config file…\n\n✻ Working… (1s)\n────────\n❯ \n────────\n",
        ];
        for screen in cases {
            assert_eq!(stream(Agent::Claude, screen, 80, &ctx), None, "{screen}");
        }
    }

    #[test]
    fn stream_anchors_against_latest_user_prompt() {
        let mut ctx = active_ctx();
        ctx.last_me = Some(squash("Explain the new streaming behavior now"));
        ctx.agent_after_me = false;
        let screen = concat!(
            "● Old reply from the previous turn that must not\n",
            "  stream again while waiting.\n",
            "\n",
            "❯ Explain the new streaming behavior now\n",
            "\n",
            "✻ Thinking… (2s)\n",
            "────────\n",
            "❯ \n",
            "────────\n",
        );
        assert_eq!(stream(Agent::Claude, screen, 80, &ctx), None);
    }

    #[test]
    fn stream_deduplicates_markdown_links_against_recent_agent() {
        let raw = "Check [QEMU:n microvm](https://qemu.org/docs/microvm) for details.";
        let mut ctx = active_ctx();
        ctx.recent_agents
            .push_back((squash(raw), squash_markdown(raw)));
        ctx.agent_after_me = true;
        let screen = concat!(
            "● Check QEMU:n microvm for details.\n",
            "\n",
            "✻ Finishing… (1s)\n",
            "────────\n",
            "❯ \n",
            "────────\n",
        );
        assert_eq!(stream(Agent::Claude, screen, 80, &ctx), None);
    }

    #[test]
    fn stream_extracts_codex_and_rejects_codex_tools() {
        let ctx = active_ctx();
        let reply = concat!(
            "• Working on the fix now and writing\n",
            "  a summary of the root cause.\n",
            "\n",
            "• Working (5s • esc to interrupt)\n",
            "› Ask\n",
        );
        assert_eq!(
            stream(Agent::Codex, reply, 39, &ctx).as_deref(),
            Some("Working on the fix now and writing a summary of the root cause.")
        );
        let tool = concat!(
            "• Ran ls -la\n",
            "  └ total 4\n",
            "\n",
            "• Working (5s • esc to interrupt)\n",
            "› Ask\n",
        );
        assert_eq!(stream(Agent::Codex, tool, 80, &ctx), None);
    }

    #[test]
    fn stream_extracts_antigravity_and_excludes_bg_task_below_prompt() {
        let ctx = active_ctx();
        let screen = concat!(
            "● Ran 2 commands\n",
            "\n",
            "  The build succeeded and the new binary is ready\n",
            "  for final verification on the device.\n",
            "\n",
            "Generating...\n",
            "────────────────────────────────────────────────────\n",
            ">\n",
            "────────────────────────────────────────────────────\n",
            "  ● [21:43:47] echo \"bg task\" running\n",
            "────────────────────────────────────────────────────\n",
            "~ │ demo │ Orchestrator\n",
        );
        let got = stream(Agent::Antigravity, screen, 52, &ctx).expect("agy stream");
        assert_eq!(
            got,
            "The build succeeded and the new binary is ready for final verification on the device."
        );
    }
}
