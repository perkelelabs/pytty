//! Codex. One process of the user writes the files of all its conversations, so the program of a
//! pane has none open. Its status line can name the conversation: `thread-id`.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{MAX_TOOL, folder, short, text_of, tool};

/// The most rows at the end of the screen that can have the status line, on a narrow screen too.
const ROWS: usize = 8;

/// The conversation that the status line on a screen names. On a narrow screen the line has
/// several rows and can break after each `-` of the id.
pub fn shown(screen: &str) -> Option<String> {
    let mut rows: Vec<&str> = screen.trim_end().lines().rev().take(ROWS).collect();
    rows.reverse();
    let mut line = String::new();
    for row in rows {
        if !line.ends_with('-') {
            line.push(' ');
        }
        line.push_str(row.trim());
    }
    let mut words = line.rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '-');
    words.find(|word| is_id(word)).map(str::to_owned)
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

/// The file of a conversation. There is none before the first message.
pub fn conversation(id: &str) -> Option<PathBuf> {
    find(&folder("CODEX_HOME", ".codex")?.join("sessions"), id, 3)
}

/// The files are in folders for the year, the month and the day, where the newest is the last.
fn find(folder: &Path, id: &str, depth: usize) -> Option<PathBuf> {
    let entries = fs::read_dir(folder).ok()?;
    let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    paths.sort_unstable();
    if depth > 0 {
        return paths
            .iter()
            .rev()
            .find_map(|path| find(path, id, depth - 1));
    }
    let end = format!("-{id}.jsonl");
    let is_it = |path: &PathBuf| path.to_string_lossy().ends_with(&end);
    paths.into_iter().find(is_it)
}

/// The windows of the account: 300 minutes are `5h`. `reset` is in seconds since 1970.
fn limits(limits: &Value) -> Vec<Value> {
    let windows = ["primary", "secondary"].map(|key| &limits[key]);
    let each = windows.into_iter().filter_map(|window| {
        let minutes = window["window_minutes"].as_u64()?;
        let name = match minutes {
            m if m >= 1440 => format!("{}d", m / 1440),
            m => format!("{}h", m.div_ceil(60)),
        };
        let used = window["used_percent"].as_f64()?;
        Some(json!({ "name": name, "used": used, "reset": window["resets_at"] }))
    });
    each.collect()
}

/// Adds what an entry of the file shows in the chat.
pub fn entry_items(entry: &Value, items: &mut Vec<Value>) {
    if entry["type"] == "event_msg" && entry["payload"]["type"] == "token_count" {
        let limits = limits(&entry["payload"]["rate_limits"]);
        if !limits.is_empty() {
            items.push(json!({ "is": "limits", "limits": limits }));
        }
        return;
    }
    let item = &entry["payload"]["item"];
    if entry["type"] != "event_msg" || entry["payload"]["type"] != "item_completed" {
        return;
    }
    let of = |key: &str| item[key].as_str().unwrap_or("").trim();
    let failed = item["status"] == "failed" || item["status"] == "declined";
    let mut done = |name: &str, about: &str, input: &str, output: &str| {
        items.push(tool(&item["id"], name, about, input));
        items.push(json!({
            "is": "result", "id": item["id"], "text": short(output, MAX_TOOL), "error": failed,
        }));
    };
    match item["type"].as_str() {
        Some("UserMessage") => say("me", text_of(&item["content"]), items),
        Some("AgentMessage") => say("agent", text_of(&item["content"]), items),
        Some("Plan") => say("agent", of("text").to_owned(), items),
        Some("Reasoning") => {
            let parts = item["summary_text"].as_array().into_iter().flatten();
            let texts: Vec<&str> = parts.filter_map(Value::as_str).collect();
            say("thought", texts.join("\n").trim().to_owned(), items);
        }
        Some("CommandExecution") => {
            // The last argument is the command for the shell: `zsh -lc "..."`.
            let words = item["command"].as_array();
            let command = words.and_then(|words| words.last()?.as_str()).unwrap_or("");
            done("Shell", command, command, of("aggregated_output"));
        }
        Some("FileChange") => {
            let changes = item["changes"].as_object().into_iter().flatten();
            let (mut names, mut texts) = (Vec::new(), Vec::new());
            for (path, change) in changes {
                names.push(path.rsplit(['/', '\\']).next().unwrap_or(path));
                let diff = change["unified_diff"].as_str();
                let diff = diff.or_else(|| change["content"].as_str()).unwrap_or("");
                texts.push(format!("{path}\n{diff}"));
            }
            done("Edit", &names.join(", "), &texts.join("\n"), of("stderr"));
        }
        Some("Extension") => done(of("kind"), of("query"), of("query"), ""),
        Some("ImageView") => done("View Image", of("path"), of("path"), ""),
        Some("McpToolCall") => {
            let input = serde_json::to_string_pretty(&item["arguments"]).unwrap_or_default();
            done(of("tool"), of("server"), &input, "");
        }
        _ => {}
    }
}

fn say(who: &str, text: String, items: &mut Vec<Value>) {
    if !text.is_empty() {
        items.push(json!({ "is": who, "text": text }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "01a2a979-287c-70f0-b250-da16011ecc19";

    #[test]
    fn the_status_line_names_the_conversation() {
        let other = "01a2a978-53b0-7083-9806-d0a2f0d4e834";
        let screen = format!("see {other}\n\n> Ask\n  ~/a \u{b7} main \u{b7} {ID} \u{b7} gpt\n\n");
        assert_eq!(shown(&screen).as_deref(), Some(ID));
        let far = format!("{other}\n{}", "row\n".repeat(ROWS));
        assert_eq!(shown(&far), None);
        let (start, end) = ID.split_at(24);
        let narrow = format!("> Ask\n\n  ~/a \u{b7} {start}   \n  {end} \u{b7} gpt\n  ? for help");
        assert_eq!(shown(&narrow).as_deref(), Some(ID));
        assert_eq!(shown(&format!("a{ID}")), None);
        assert_eq!(shown("01a2a979-287c-70f0-b250-da1601"), None);
    }

    #[test]
    fn the_file_has_the_name_of_the_conversation() {
        let folder = std::env::temp_dir().join(format!("pytty-codex-{}", std::process::id()));
        let day = folder.join("2026/12/24");
        fs::create_dir_all(&day).unwrap();
        fs::create_dir_all(folder.join("2026/12/25")).unwrap();
        assert_eq!(find(&folder, ID, 3), None);
        let path = day.join(format!("rollout-2026-12-24T21-13-39-{ID}.jsonl"));
        fs::write(&path, "").unwrap();
        assert_eq!(find(&folder, ID, 3), Some(path));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_limits_of_the_account() {
        let entry = json!({ "type": "event_msg", "payload": { "type": "token_count", "info": null,
            "rate_limits": {
                "primary": { "used_percent": 12.5, "window_minutes": 300, "resets_at": 1798160000 },
                "secondary": { "used_percent": 40.0, "window_minutes": 10080, "resets_at": null } } } });
        let mut items = Vec::new();
        entry_items(&entry, &mut items);
        let limits = json!([
            { "name": "5h", "used": 12.5, "reset": 1798160000 },
            { "name": "7d", "used": 40.0, "reset": null },
        ]);
        assert_eq!(items, [json!({ "is": "limits", "limits": limits })]);
        items.clear();
        let none = json!({ "type": "event_msg", "payload": { "type": "token_count", "rate_limits": null } });
        entry_items(&none, &mut items);
        assert!(items.is_empty());
    }

    #[test]
    fn items_of_a_turn() {
        let entry = |item: Value| json!({ "type": "event_msg", "payload": { "type": "item_completed", "item": item } });
        let entries = [
            json!({ "type": "response_item", "payload": { "type": "message", "role": "user",
                "content": [{ "type": "input_text", "text": "for the model" }] } }),
            entry(json!({ "type": "UserMessage", "content": [
                { "type": "local_image", "path": "/a.png" }, { "type": "text", "text": "hello" }] })),
            entry(json!({ "type": "Reasoning", "summary_text": [] })),
            entry(
                json!({ "type": "CommandExecution", "id": "1", "command": ["zsh", "-lc", "ls"],
                "status": "failed", "aggregated_output": "no\n" }),
            ),
            entry(
                json!({ "type": "FileChange", "id": "2", "status": "completed", "stderr": "",
                "changes": { "/a/b.rs": { "type": "update", "unified_diff": "+x" } } }),
            ),
            entry(json!({ "type": "AgentMessage", "content": [{ "type": "Text", "text": "hi" }] })),
        ];
        let mut items = Vec::new();
        for each in &entries {
            entry_items(each, &mut items);
        }
        assert_eq!(
            items,
            [
                json!({ "is": "me", "text": "hello" }),
                json!({ "is": "tool", "id": "1", "name": "Shell", "about": "ls", "text": "ls" }),
                json!({ "is": "result", "id": "1", "text": "no", "error": true }),
                json!({ "is": "tool", "id": "2", "name": "Edit", "about": "b.rs", "text": "/a/b.rs\n+x" }),
                json!({ "is": "result", "id": "2", "text": "", "error": false }),
                json!({ "is": "agent", "text": "hi" }),
            ]
        );
    }
}
