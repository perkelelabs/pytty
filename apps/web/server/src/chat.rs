//! The conversation of an agent as messages, for the chat of the page. Claude Code writes each
//! conversation to a file while it works; a thread reads what is new in it.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::Duration;

use serde_json::{Value, json};

use crate::app::Output;

/// How much of the end of a long conversation the page gets.
const TAIL: u64 = 4 << 20;
const MAX_ITEMS: usize = 400;
/// The most characters of the input or the output of a tool.
const MAX_TOOL: usize = 3000;
const INTERVAL: Duration = Duration::from_millis(400);

/// Sends the conversation of a program to a client until it is dropped.
pub struct Chat(Arc<AtomicBool>);

impl Drop for Chat {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Chat {
    /// `pid` is the Claude Code that runs in `pane`.
    pub fn open(pane: u64, pid: u32, outputs: Sender<Output>) -> Self {
        let ended = Arc::new(AtomicBool::new(false));
        let stop = ended.clone();
        std::thread::spawn(move || {
            let Some(folder) = claude_folder() else {
                return;
            };
            let mut log = Log::default();
            let mut first = true;
            while !stop.load(Ordering::Relaxed) {
                // `/clear` and `/resume` give the program another conversation.
                let path = conversation(&folder, pid);
                let changed = path != log.path;
                if changed {
                    log = Log {
                        path,
                        ..Log::default()
                    };
                }
                let items = log.read().unwrap_or_default();
                if first || changed || !items.is_empty() {
                    let new = first || changed;
                    let value = json!({ "t": "chat", "pane": pane, "new": new, "items": items });
                    if outputs.send(Output::Json(value)).is_err() {
                        return;
                    }
                    first = false;
                }
                std::thread::sleep(INTERVAL);
            }
        });
        Self(ended)
    }
}

fn claude_folder() -> Option<PathBuf> {
    let set = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty());
    let home = || Some(PathBuf::from(std::env::var_os("HOME")?).join(".claude"));
    set.map(PathBuf::from).or_else(home)
}

/// The file of the conversation that the Claude Code with this `pid` has open. There is none
/// before the first message.
fn conversation(folder: &Path, pid: u32) -> Option<PathBuf> {
    let session = fs::read(folder.join(format!("sessions/{pid}.json"))).ok()?;
    let session: Value = serde_json::from_slice(&session).ok()?;
    let id = session["sessionId"].as_str()?;
    if !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return None;
    }
    // The folder has the name of the directory where the conversation started, which is not
    // always the one of the program now.
    let name = format!("{id}.jsonl");
    let projects = fs::read_dir(folder.join("projects")).ok()?;
    projects
        .flatten()
        .map(|project| project.path().join(&name))
        .find(|path| path.is_file())
}

#[derive(Default)]
struct Log {
    path: Option<PathBuf>,
    at: u64,
    /// The start of a line that is not complete yet.
    rest: Vec<u8>,
}

impl Log {
    /// The items that are new since the last call.
    fn read(&mut self) -> io::Result<Vec<Value>> {
        let Some(path) = &self.path else {
            return Ok(Vec::new());
        };
        let mut file = File::open(path)?;
        let size = file.metadata()?.len();
        if size <= self.at {
            return Ok(Vec::new());
        }
        let skips = self.at == 0 && size > TAIL;
        let from = if skips { size - TAIL } else { self.at };
        file.seek(SeekFrom::Start(from))?;
        file.take(size - from).read_to_end(&mut self.rest)?;
        self.at = size;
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
                entry_items(&entry, &mut items);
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
fn about(input: &Value) -> String {
    let keys = [
        "description",
        "file_path",
        "command",
        "pattern",
        "query",
        "url",
    ];
    let found = keys.iter().find_map(|key| input[key].as_str());
    let line = found.and_then(|text| text.lines().next()).unwrap_or("");
    short(line, 120)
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
        // A message that the user sent while the agent worked.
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
                        items.push(json!({
                            "is": "tool", "id": part["id"], "name": part["name"],
                            "about": about(input), "text": short(&all, MAX_TOOL),
                        }));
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
        assert_eq!(conversation(&folder, 7), None);
        let path = folder.join("projects/-a/ab-1.jsonl");
        let line = r#"{"type":"user","message":{"content":"ä"}}"#;
        let (start, end) = line.as_bytes().split_at(36);
        let mut file = File::create(&path).unwrap();
        assert_eq!(conversation(&folder, 7).as_deref(), Some(path.as_path()));
        fs::write(folder.join("sessions/8.json"), r#"{"sessionId":"../a"}"#).unwrap();
        assert_eq!(conversation(&folder, 8), None);

        let mut log = Log {
            path: Some(path),
            ..Log::default()
        };
        file.write_all(start).unwrap();
        assert!(log.read().unwrap().is_empty());
        file.write_all(end).unwrap();
        file.write_all(b"\n").unwrap();
        assert_eq!(log.read().unwrap(), [json!({ "is": "me", "text": "ä" })]);
        assert!(log.read().unwrap().is_empty());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn long_text_ends_between_characters() {
        assert_eq!(short("äö", 2), "äö");
        assert_eq!(short("äöå", 2), "äö\u{2026}");
    }
}
