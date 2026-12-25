//! The conversation of an agent as messages, for the chat of the page. The agents write each
//! conversation to a file while they work; a thread reads what is new in it.

mod agy;
mod codex;
mod screen;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};

use crate::access::{Found, Machine};
use crate::app::Output;

/// How much of the end of a long conversation the page gets.
const TAIL: u64 = 4 << 20;
const MAX_ITEMS: usize = 400;
/// The most characters of the input or the output of a tool.
const MAX_TOOL: usize = 3000;
const INTERVAL: Duration = Duration::from_millis(400);
const OFFLINE: Duration = Duration::from_secs(3);

/// The folders that Claude Code can keep its files in.
const CLAUDE: &[&str] = &["$CLAUDE_CONFIG_DIR", "~/.claude"];

/// An agent whose conversations the chat can read.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Agent {
    #[default]
    Claude,
    Codex,
    Antigravity,
}

impl Agent {
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            "agy" | "antigravity" => Some(Self::Antigravity),
            _ => None,
        }
    }
}

/// Sends the conversation of a program to a client until it is dropped.
pub struct Chat {
    pub pane: u64,
    agent: Agent,
    ended: Arc<AtomicBool>,
    /// The conversation that the screen of Codex names.
    shown: Arc<Mutex<Option<String>>>,
    outputs: Sender<Output>,
    /// What the page knows of the screen.
    status: RefCell<Value>,
}

impl Drop for Chat {
    fn drop(&mut self) {
        self.ended.store(true, Ordering::Relaxed);
    }
}

impl Chat {
    /// `pid` is the agent that runs in `pane`.
    pub fn open(
        pane: u64,
        agent: Agent,
        pid: u32,
        machine: Arc<dyn Machine>,
        outputs: Sender<Output>,
    ) -> Self {
        let chat = Self {
            pane,
            agent,
            ended: Arc::default(),
            shown: Arc::default(),
            outputs: outputs.clone(),
            status: RefCell::default(),
        };
        let (stop, shown) = (chat.ended.clone(), chat.shown.clone());
        std::thread::spawn(move || {
            let mut log = Log::default();
            let mut last = None;
            while !stop.load(Ordering::Relaxed) {
                let id = (shown.lock())
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                // `/clear` and `/resume` give the program another conversation.
                let machine = &*machine;
                let file = match (agent, &id) {
                    (Agent::Claude, _) => conversation(machine, CLAUDE, pid),
                    (Agent::Antigravity, _) => agy::conversation(machine, pid),
                    // The path of an id stays, and the search for it reads many folders.
                    (Agent::Codex, _) if log.path.is_some() && last == Some(id.clone()) => {
                        let path = log.path.as_deref().unwrap_or("");
                        machine.find(&[path]).map(|mut found| found.pop())
                    }
                    (Agent::Codex, Some(id)) => codex::conversation(machine, codex::FOLDERS, id),
                    (Agent::Codex, None) => Ok(None),
                };
                // The machine does not answer now: what the page has stays.
                let Ok(file) = file else {
                    std::thread::sleep(OFFLINE);
                    continue;
                };
                let path = file.as_ref().map(|file| file.path.clone());
                let size = file.map_or(0, |file| file.size);
                // A file that is shorter was written again.
                let new = path != log.path || last.as_ref() != Some(&id) || size < log.at;
                if new {
                    log = Log {
                        path,
                        agent,
                        ..Log::default()
                    };
                }
                let items = log.read(machine, size).unwrap_or_default();
                if new || !items.is_empty() {
                    let unknown = agent == Agent::Codex && id.is_none();
                    let value = json!({
                        "t": "chat", "pane": pane, "new": new, "items": items, "unknown": unknown,
                    });
                    if outputs.send(Output::Json(value)).is_err() {
                        return;
                    }
                }
                last = Some(id);
                std::thread::sleep(INTERVAL);
            }
        });
        chat
    }

    /// The text of the pane changed.
    pub fn screen(&self, text: &str) {
        // A screen without a status line, as while a list is open, changes nothing.
        if self.agent == Agent::Codex
            && let Some(id) = codex::shown(text)
        {
            *self.shown.lock().unwrap_or_else(PoisonError::into_inner) = Some(id);
        }
        let work = screen::work(self.agent, text);
        // The status line of Codex has what is left of its limits; its file has what is used.
        let limits = match self.agent {
            Agent::Codex => Vec::new(),
            Agent::Claude | Agent::Antigravity => screen::limits(text),
        };
        let status = json!({
            "t": "chat_status", "pane": self.pane, "limits": limits,
            "work": work.map(|(text, about)| json!({ "text": text, "about": about })),
        });
        if *self.status.borrow() != status {
            let _ = self.outputs.send(Output::Json(status.clone()));
            self.status.replace(status);
        }
    }
}

/// The first file that matches `rest` in one of `folders`.
fn first(machine: &dyn Machine, folders: &[&str], rest: &str) -> io::Result<Option<Found>> {
    let patterns: Vec<String> = folders.iter().map(|dir| format!("{dir}/{rest}")).collect();
    let patterns: Vec<&str> = patterns.iter().map(String::as_str).collect();
    Ok(machine.find(&patterns)?.into_iter().next())
}

/// The file of the conversation that the Claude Code with this `pid` has open. There is none
/// before the first message.
fn conversation(machine: &dyn Machine, folders: &[&str], pid: u32) -> io::Result<Option<Found>> {
    let Some(session) = first(machine, folders, &format!("sessions/{pid}.json"))? else {
        return Ok(None);
    };
    let mut text = Vec::new();
    let file = machine.read(&session.path, 0)?;
    file.take(TAIL).read_to_end(&mut text)?;
    // It can be half written.
    let session: Value = serde_json::from_slice(&text).unwrap_or_default();
    let Some(id) = session["sessionId"].as_str() else {
        return Ok(None);
    };
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Ok(None);
    }
    // The folder has the name of the directory where the conversation started, which is not
    // always the one of the program now.
    first(machine, folders, &format!("projects/*/{id}.jsonl"))
}

#[derive(Default)]
struct Log {
    path: Option<String>,
    agent: Agent,
    /// The tools of Antigravity that wait for their result.
    waiting: VecDeque<String>,
    at: u64,
    /// The start of a line that is not complete yet.
    rest: Vec<u8>,
}

impl Log {
    /// The items that are new since the last call.
    fn read(&mut self, machine: &dyn Machine, size: u64) -> io::Result<Vec<Value>> {
        let Some(path) = &self.path else {
            return Ok(Vec::new());
        };
        if size <= self.at {
            return Ok(Vec::new());
        }
        let skips = self.at == 0 && size > TAIL;
        let from = if skips { size - TAIL } else { self.at };
        let file = machine.read(path, from)?;
        let mut new = Vec::new();
        // After an error the next look reads the same part again.
        file.take(size - from).read_to_end(&mut new)?;
        self.at = from + new.len() as u64;
        self.rest.extend(new);
        if skips {
            // The first line is not whole.
            let line = self.rest.iter().position(|b| *b == b'\n');
            self.rest.drain(..line.map_or(self.rest.len(), |at| at + 1));
        }
        let whole = self.rest.iter().rposition(|b| *b == b'\n');
        let lines: Vec<u8> = self.rest.drain(..whole.map_or(0, |at| at + 1)).collect();
        let mut items = Vec::new();
        for line in lines.split(|b| *b == b'\n') {
            if let Ok(entry) = serde_json::from_slice(line) {
                match self.agent {
                    Agent::Claude => entry_items(&entry, &mut items),
                    Agent::Codex => codex::entry_items(&entry, &mut items),
                    Agent::Antigravity => agy::entry_items(&entry, &mut self.waiting, &mut items),
                }
            }
        }
        items.drain(..items.len().saturating_sub(MAX_ITEMS));
        Ok(items)
    }
}

/// The text of a content, which is a text or a list of parts.
fn text_of(content: &Value) -> String {
    if let Some(text) = content.as_str() {
        return text.trim().to_owned();
    }
    let parts = content.as_array().into_iter().flatten();
    let texts: Vec<&str> = parts.filter_map(|part| part["text"].as_str()).collect();
    texts.join("\n").trim().to_owned()
}

fn short(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}\u{2026}", &text[..end]),
        None => text.to_owned(),
    }
}

/// Whether Claude Code wrote this text of the "user" itself: the output of a command, a notice.
fn is_notice(text: &str) -> bool {
    [
        "<local-command-",
        "<command-name>",
        "<command-message>",
        "<task-notification>",
        "<system-reminder>",
    ]
    .iter()
    .any(|start| text.starts_with(start))
}

/// What a tool works on, for its line in the chat.
fn about(input: &Value) -> &str {
    let keys = [
        "description",
        "toolSummary",
        "file_path",
        "Path",
        "command",
        "CommandLine",
        "pattern",
        "query",
        "url",
    ];
    let found = keys.iter().find_map(|key| input[key].as_str());
    found.unwrap_or("")
}

fn tool(id: &Value, name: &str, about: &str, input: &str) -> Value {
    let line = short(about.trim().lines().next().unwrap_or(""), 120);
    json!({ "is": "tool", "id": id, "name": name, "about": line, "text": short(input, MAX_TOOL) })
}

/// Adds what an entry of the file shows in the chat.
fn entry_items(entry: &Value, items: &mut Vec<Value>) {
    // The work of a subagent, texts for the model, and the summary of a long conversation are
    // not a part of what the user and the agent said.
    if ["isMeta", "isSidechain", "isCompactSummary"]
        .iter()
        .any(|key| entry[key] == true)
    {
        return;
    }
    let content = &entry["message"]["content"];
    match entry["type"].as_str() {
        Some("user") => {
            for part in content.as_array().into_iter().flatten() {
                if part["type"] == "tool_result" {
                    items.push(json!({
                        "is": "result", "id": part["tool_use_id"],
                        "text": short(&text_of(&part["content"]), MAX_TOOL),
                        "error": part["is_error"] == true,
                    }));
                }
            }
            let text = text_of(content);
            if !text.is_empty() && !is_notice(&text) {
                items.push(json!({ "is": "me", "text": text }));
            }
        }
        // A message that waits while the agent works. Notices for the agent wait there too.
        Some("queue-operation") => {
            let text = text_of(&entry["content"]);
            items.push(json!({
                "is": "queue", "does": entry["operation"], "hidden": is_notice(&text), "text": text,
            }));
        }
        // The agent has read a message that waited.
        Some("attachment") => {
            let sent = &entry["attachment"];
            if sent["type"] == "queued_command"
                && sent["commandMode"] == "prompt"
                && sent["origin"]["kind"] == "human"
            {
                let text = text_of(&sent["prompt"]);
                if !text.is_empty() {
                    items.push(json!({ "is": "me", "text": text }));
                }
            }
        }
        Some("assistant") => {
            for part in content.as_array().into_iter().flatten() {
                let of = |key: &str| part[key].as_str().unwrap_or("").trim().to_owned();
                match part["type"].as_str() {
                    Some("text") if !of("text").is_empty() => {
                        items.push(json!({ "is": "agent", "text": of("text") }));
                    }
                    Some("thinking") if !of("thinking").is_empty() => {
                        items.push(json!({ "is": "thought", "text": of("thinking") }));
                    }
                    Some("tool_use") => {
                        let input = &part["input"];
                        let all = serde_json::to_string_pretty(input).unwrap_or_default();
                        let name = part["name"].as_str().unwrap_or("");
                        items.push(tool(&part["id"], name, about(input), &all));
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::tests::here;
    use std::fs::{self, File};
    use std::io::Write as _;

    fn kinds(lines: &[Value]) -> Vec<String> {
        let mut items = Vec::new();
        for line in lines {
            entry_items(line, &mut items);
        }
        let kind = |i: &Value| format!("{} {}", i["is"].as_str().unwrap(), text_of(&i["text"]));
        items.iter().map(kind).collect()
    }

    #[test]
    fn only_what_the_two_said() {
        let user = |content: Value| json!({ "type": "user", "message": { "content": content } });
        let mut meta = user(json!("for the model"));
        meta["isMeta"] = json!(true);
        let mut side = user(json!("for a subagent"));
        side["isSidechain"] = json!(true);
        let lines = [
            user(json!("hello")),
            meta,
            side,
            user(json!("<command-name>/clear</command-name>")),
            json!({ "type": "assistant", "message": { "content": [
                { "type": "thinking", "thinking": "" },
                { "type": "text", "text": "hi" },
                { "type": "tool_use", "id": "1", "name": "Bash", "input": {} },
            ] } }),
            user(json!([{ "type": "tool_result", "tool_use_id": "1", "content": "done" }])),
            json!({ "type": "attachment", "attachment": { "type": "queued_command",
                "commandMode": "prompt", "origin": { "kind": "human" }, "prompt": "and more" } }),
            json!({ "type": "summary" }),
        ];
        assert_eq!(
            kinds(&lines),
            [
                "me hello",
                "agent hi",
                "tool {}",
                "result done",
                "me and more"
            ]
        );
    }

    #[test]
    fn a_line_comes_when_it_is_whole() {
        let folder = std::env::temp_dir().join(format!("pytty-chat-{}", std::process::id()));
        fs::create_dir_all(folder.join("sessions")).unwrap();
        fs::create_dir_all(folder.join("projects/-a")).unwrap();
        fs::write(folder.join("sessions/7.json"), r#"{"sessionId":"ab-1"}"#).unwrap();
        let (machine, place) = (here(), folder.to_string_lossy().into_owned());
        let of = |pid| conversation(&*machine, &["$PYTTY_NOT_SET", &place], pid).unwrap();
        assert_eq!(of(7), None);
        let path = folder.join("projects/-a/ab-1.jsonl");
        let line = r#"{"type":"user","message":{"content":"ä"}}"#;
        let (start, end) = line.as_bytes().split_at(36);
        let mut file = File::create(&path).unwrap();
        let found = of(7).unwrap();
        assert_eq!(found.path, path.to_string_lossy());
        fs::write(folder.join("sessions/8.json"), r#"{"sessionId":"../a"}"#).unwrap();
        assert_eq!(of(8), None);

        let mut log = Log {
            path: Some(found.path),
            ..Log::default()
        };
        let read = |log: &mut Log| {
            let size = fs::metadata(&path).unwrap().len();
            log.read(&*machine, size).unwrap()
        };
        file.write_all(start).unwrap();
        assert!(read(&mut log).is_empty());
        file.write_all(end).unwrap();
        file.write_all(b"\n").unwrap();
        assert_eq!(read(&mut log), [json!({ "is": "me", "text": "ä" })]);
        assert!(read(&mut log).is_empty());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn long_text_ends_between_characters() {
        assert_eq!(short("äö", 2), "äö");
        assert_eq!(short("äöå", 2), "äö\u{2026}");
    }
}
