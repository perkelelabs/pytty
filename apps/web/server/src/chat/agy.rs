//! Antigravity CLI. It keeps a file open whose name has the id of the conversation.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::{MAX_TOOL, about, short, tool};

/// The file of the conversation that the program with this `pid` has open. There is none before
/// the first message.
pub fn conversation(pid: u32) -> Option<PathBuf> {
    let logs = open_files(pid).into_iter().filter_map(|path| log_of(&path));
    let written = logs.filter_map(|path| Some((fs::metadata(&path).ok()?.modified().ok()?, path)));
    written.max().map(|(_, path)| path)
}

/// `<data>/presence/<id>.lock` is open while the program shows a conversation.
fn log_of(open: &Path) -> Option<PathBuf> {
    let folder = open.parent()?;
    if open.extension()? != "lock" || folder.file_name()? != "presence" {
        return None;
    }
    let brain = folder.parent()?.join("brain").join(open.file_stem()?);
    Some(brain.join(".system_generated/logs/transcript.jsonl"))
}

#[cfg(target_os = "linux")]
fn open_files(pid: u32) -> Vec<PathBuf> {
    let files = fs::read_dir(format!("/proc/{pid}/fd"));
    let files = files.into_iter().flatten().flatten();
    files.filter_map(|f| fs::read_link(f.path()).ok()).collect()
}

#[cfg(target_os = "macos")]
fn open_files(pid: u32) -> Vec<PathBuf> {
    let pid = pid.to_string();
    let output = std::process::Command::new("/usr/sbin/lsof")
        .args(["-n", "-P", "-Fn", "-p", &pid])
        .output();
    let output = output.map(|output| output.stdout).unwrap_or_default();
    let lines = String::from_utf8_lossy(&output);
    let names = lines.lines().filter_map(|line| line.strip_prefix('n'));
    names.map(PathBuf::from).collect()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn open_files(_pid: u32) -> Vec<PathBuf> {
    Vec::new()
}

/// Adds what an entry of the file shows in the chat. The results come in the order of the tools
/// and do not name them: `waiting` has the ids of the tools without one.
pub fn entry_items(entry: &Value, waiting: &mut VecDeque<String>, items: &mut Vec<Value>) {
    let of = |key: &str| entry[key].as_str().unwrap_or("").trim();
    match entry["type"].as_str() {
        Some("USER_INPUT") => {
            let text = request(of("content"));
            if !text.is_empty() {
                items.push(json!({ "is": "me", "text": text }));
            }
        }
        Some("PLANNER_RESPONSE") => {
            for (is, key) in [("thought", "thinking"), ("agent", "content")] {
                if !of(key).is_empty() {
                    items.push(json!({ "is": is, "text": of(key) }));
                }
            }
            waiting.clear();
            let calls = entry["tool_calls"].as_array().into_iter().flatten();
            for (at, call) in calls.enumerate() {
                let id = format!("{}-{at}", entry["step_index"]);
                let input = arguments(&call["args"]);
                let all = serde_json::to_string_pretty(&input).unwrap_or_default();
                let name = call["name"].as_str().unwrap_or("");
                items.push(tool(&json!(id), name, about(&input), &all));
                waiting.push_back(id);
            }
        }
        Some("GENERIC") => {
            if let Some(id) = waiting.pop_front() {
                let failed = entry["status"] == "ERROR"
                    || entry["exit_code"].as_i64().is_some_and(|code| code != 0);
                items.push(json!({
                    "is": "result", "id": id, "text": short(of("content"), MAX_TOOL),
                    "error": failed,
                }));
            }
        }
        _ => {}
    }
}

/// What the user wrote, without what the program adds for the model.
fn request(content: &str) -> &str {
    let (start, end) = ("<USER_REQUEST>", "</USER_REQUEST>");
    let inner = content.split_once(start).map(|(_, rest)| rest);
    let inner = inner.map(|rest| rest.rsplit_once(end).map_or(rest, |(text, _)| text));
    inner.unwrap_or(content).trim()
}

/// Each argument is JSON in a text.
fn arguments(args: &Value) -> Value {
    let args = args.as_object().into_iter().flatten();
    let plain = args.map(|(key, value)| {
        let inner = value.as_str().and_then(|v| serde_json::from_str(v).ok());
        (key.clone(), inner.unwrap_or_else(|| value.clone()))
    });
    Value::Object(plain.collect::<Map<_, _>>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_open_file_names_the_conversation() {
        let log = "/h/agy/brain/ab-1/.system_generated/logs/transcript.jsonl";
        let of = |path: &str| log_of(Path::new(path));
        assert_eq!(of("/h/agy/presence/ab-1.lock"), Some(PathBuf::from(log)));
        assert_eq!(of("/h/agy/conversations/ab-1.db"), None);
        assert_eq!(of("/dev/null"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_log_of_a_running_program() {
        let folder = std::env::temp_dir().join(format!("pytty-agy-{}", std::process::id()));
        let logs = folder.join("brain/ab-1/.system_generated/logs");
        fs::create_dir_all(&logs).unwrap();
        fs::create_dir_all(folder.join("presence")).unwrap();
        let _lock = fs::File::create(folder.join("presence/ab-1.lock")).unwrap();
        assert_eq!(conversation(std::process::id()), None);
        let log = logs.join("transcript.jsonl");
        fs::write(&log, "").unwrap();
        assert_eq!(conversation(std::process::id()), Some(log));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn results_go_to_their_tools() {
        let call = |line: &str| json!({ "name": "run_command", "args": { "CommandLine": line, "Wait": "5" } });
        let entries = [
            json!({ "type": "USER_INPUT", "content":
                "<USER_REQUEST>\nhello\n</USER_REQUEST>\n<ADDITIONAL_METADATA>x</ADDITIONAL_METADATA>" }),
            json!({ "type": "SYSTEM_MESSAGE", "content": "for the model" }),
            json!({ "type": "PLANNER_RESPONSE", "step_index": 2, "thinking": "hm",
                "tool_calls": [call("\"ls\""), call("\"false\"")] }),
            json!({ "type": "GENERIC", "status": "DONE", "content": "a" }),
            json!({ "type": "GENERIC", "status": "DONE", "exit_code": 1, "content": "b" }),
            json!({ "type": "GENERIC", "status": "DONE", "content": "of no tool" }),
            json!({ "type": "PLANNER_RESPONSE", "step_index": 6, "content": "hi" }),
        ];
        let (mut waiting, mut items) = (VecDeque::new(), Vec::new());
        for each in &entries {
            entry_items(each, &mut waiting, &mut items);
        }
        let input = |line: &str| format!("{{\n  \"CommandLine\": \"{line}\",\n  \"Wait\": 5\n}}");
        let run = |id: &str, line: &str| json!({ "is": "tool", "id": id, "name": "run_command", "about": line, "text": input(line) });
        assert_eq!(
            items,
            [
                json!({ "is": "me", "text": "hello" }),
                json!({ "is": "thought", "text": "hm" }),
                run("2-0", "ls"),
                run("2-1", "false"),
                json!({ "is": "result", "id": "2-0", "text": "a", "error": false }),
                json!({ "is": "result", "id": "2-1", "text": "b", "error": true }),
                json!({ "is": "agent", "text": "hi" }),
            ]
        );
    }
}
