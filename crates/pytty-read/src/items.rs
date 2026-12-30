//! The items of a conversation, made from the entries of the logs. An item is JSON for the page:
//! `is` says what it is (`me`, `agent`, `thought`, `tool`, `result`, `note`, `queue`, `limits`),
//! `at` when it was, as the log writes it.

use serde_json::{Map, Value, json};

/// The most characters of the input or the output of a tool.
const MAX_TOOL: usize = 6000;

pub type Items = Vec<Value>;

/// The text of a content, which is a text or a list of parts.
pub fn text_of(content: &Value) -> String {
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

fn line(text: &str) -> String {
    short(text.trim().lines().next().unwrap_or(""), 160)
}

/// Adds a text of somebody, when there is one.
pub fn say(items: &mut Items, who: &str, at: &Value, text: &str) {
    let text = text.trim();
    if !text.is_empty() {
        items.push(json!({ "is": who, "at": at, "text": text }));
    }
}

pub fn note(items: &mut Items, at: &Value, text: &str, error: bool) {
    items.push(json!({ "is": "note", "at": at, "text": short(text.trim(), 600), "error": error }));
}

/// What a tool works on, for its one line.
fn about(input: &Value) -> String {
    const KEYS: [&str; 20] = [
        "description",
        "toolSummary",
        "command",
        "CommandLine",
        "file_path",
        "notebook_path",
        "Path",
        "path",
        "pattern",
        "query",
        "url",
        "prompt",
        "Prompt",
        "question",
        "reason",
        "skill",
        "Action",
        "subject",
        "to",
        "summary",
    ];
    if let Some(text) = KEYS.iter().find_map(|key| input[key].as_str()) {
        return line(text);
    }
    let first = &input["questions"][0]["question"];
    line(first.as_str().unwrap_or(""))
}

/// The input as text to read, not as JSON.
fn input_text(input: &Value) -> String {
    let Some(fields) = input.as_object() else {
        return input.as_str().unwrap_or("").to_owned();
    };
    let mut command = String::new();
    let mut rest = Vec::new();
    for (key, value) in fields {
        let text = match value {
            Value::String(text) => text.clone(),
            Value::Object(_) | Value::Array(_) => {
                serde_json::to_string_pretty(value).unwrap_or_default()
            }
            other => other.to_string(),
        };
        let signed = |sign: &str| {
            let lines: Vec<String> = text.lines().map(|line| format!("{sign}{line}")).collect();
            lines.join("\n")
        };
        match key.as_str() {
            "command" | "CommandLine" => command = text,
            "description" | "toolSummary" => {}
            "old_string" | "Target" => rest.insert(0, signed("- ")),
            "new_string" | "Replacement" => rest.push(signed("+ ")),
            _ if text.contains('\n') => rest.push(format!("{key}:\n{text}")),
            _ => rest.push(format!("{key}: {text}")),
        }
    }
    // The rest of a command, such as its time limit, says nothing to a reader.
    if !command.is_empty() {
        return command;
    }
    rest.join("\n")
}

/// One name for the same thing in each agent.
fn label(name: &str) -> &str {
    match name {
        "Bash" | "run_command" => "Run",
        "read_file" => "Read",
        "write_file" => "Write",
        "edit_file" | "MultiEdit" => "Edit",
        "search_web" | "WebSearch" => "Search",
        "WebFetch" => "Fetch",
        "AskUserQuestion" | "ask_question" => "Question",
        "update_steps" | "TodoWrite" => "Steps",
        "invoke_subagent" => "Agent",
        "manage_task" => "Task",
        other => other,
    }
}

pub fn tool(items: &mut Items, at: &Value, id: &Value, name: &str, input: &Value) {
    // A plan is for the user to read.
    if let ("ExitPlanMode" | "exit_plan_mode", Some(plan)) = (name, input["plan"].as_str()) {
        say(items, "agent", at, plan);
        return;
    }
    items.push(json!({
        "is": "tool", "at": at, "id": id, "name": label(name), "about": about(input),
        "text": short(&input_text(input), MAX_TOOL),
    }));
}

pub fn result(items: &mut Items, id: &Value, text: &str, error: bool) {
    items.push(json!({
        "is": "result", "id": id, "text": short(text.trim_matches('\n'), MAX_TOOL), "error": error,
    }));
}

pub mod claude {
    use super::*;

    fn tag<'a>(text: &'a str, name: &str) -> Option<&'a str> {
        let start = text.split_once(&format!("<{name}>"))?.1;
        Some(start.split_once(&format!("</{name}>"))?.0.trim())
    }

    /// Text of the "user" that Claude Code wrote itself, or that is a command. `true`: it is done.
    fn special(text: &str, at: &Value, items: &mut Items) -> bool {
        if text.starts_with("[Request interrupted") {
            note(items, at, "Interrupted", false);
            return true;
        }
        if !text.starts_with('<') {
            return false;
        }
        if let Some(name) = tag(text, "command-name") {
            let name = name.trim_start_matches('/');
            let args = tag(text, "command-args").unwrap_or("");
            say(items, "me", at, &format!("/{name} {args}"));
        } else if let Some(command) = tag(text, "bash-input") {
            say(items, "me", at, &format!("! {command}"));
        } else if let Some(output) =
            tag(text, "local-command-stdout").or_else(|| tag(text, "bash-stdout"))
        {
            let error = tag(text, "bash-stderr").unwrap_or("");
            if !output.is_empty() || !error.is_empty() {
                note(items, at, &format!("{output}\n{error}"), false);
            }
        } else if text.starts_with("<task-notification>") {
            let summary = tag(text, "summary").unwrap_or("A task in the background ended");
            note(items, at, summary, false);
        } else {
            return ["<local-command-", "<command-message>", "<system-reminder>"]
                .iter()
                .any(|start| text.starts_with(start));
        }
        true
    }

    fn pictures(content: &Value) -> usize {
        let parts = content.as_array().into_iter().flatten();
        parts.filter(|part| part["type"] == "image").count()
    }

    fn mine(content: &Value, at: &Value, items: &mut Items) {
        let text = text_of(content);
        let pictures = pictures(content);
        if special(&text, at, items) || (text.is_empty() && pictures == 0) {
            return;
        }
        let text = without_paste_marks(&text);
        items.push(json!({ "is": "me", "at": at, "text": text, "pictures": pictures }));
    }

    /// Claude Code puts `<pasted_content id="d49c">` and `</pasted_content id="d49c">` around text
    /// that came as a paste, as a message of many lines does.
    fn without_paste_marks(text: &str) -> String {
        const START: &str = "<pasted_content id=\"";
        let (mut made, mut rest) = (String::new(), text);
        while let Some((before, after)) = rest.split_once(START) {
            let Some((id, after)) = after.split_once("\">") else {
                break;
            };
            let Some((inside, after)) = after.split_once(&format!("</pasted_content id=\"{id}\">"))
            else {
                break;
            };
            made.push_str(before);
            made.push_str(inside.trim_matches('\n'));
            rest = after;
        }
        if made.is_empty() {
            return text.to_owned();
        }
        made.push_str(rest);
        made.trim().to_owned()
    }

    pub fn entry(entry: &Value, items: &mut Items) {
        let at = &entry["timestamp"];
        let is = |key: &str| entry[key] == true;
        if entry["type"] == "system" && entry["subtype"] == "compact_boundary" {
            note(items, at, "The conversation was compacted", false);
            return;
        }
        // The work of a subagent, texts for the model, and the summary of a long conversation
        // are not a part of what the user and the agent said.
        if is("isMeta") || is("isSidechain") || is("isCompactSummary") {
            return;
        }
        let content = &entry["message"]["content"];
        match entry["type"].as_str() {
            Some("user") => {
                let mut results = false;
                for part in content.as_array().into_iter().flatten() {
                    if part["type"] == "tool_result" {
                        results = true;
                        let mut text = text_of(&part["content"]);
                        if text.is_empty() && pictures(&part["content"]) > 0 {
                            text = "(a picture)".to_owned();
                        }
                        result(items, &part["tool_use_id"], &text, part["is_error"] == true);
                    }
                }
                match entry["origin"]["kind"].as_str() {
                    _ if results => {}
                    None | Some("human") => mine(content, at, items),
                    Some(_) => {
                        let text = text_of(content);
                        if !special(&text, at, items) {
                            note(items, at, &text, false);
                        }
                    }
                }
            }
            // A message that waits while the agent works. Notices for the agent wait there too.
            Some("queue-operation") => {
                let text = without_paste_marks(&text_of(&entry["content"]));
                items.push(json!({
                    "is": "queue", "does": entry["operation"], "text": text,
                    "hidden": text.starts_with('<'),
                }));
            }
            // The agent has read a message that waited.
            Some("attachment") => {
                let sent = &entry["attachment"];
                if sent["type"] == "queued_command"
                    && sent["commandMode"] == "prompt"
                    && sent["origin"]["kind"] == "human"
                {
                    mine(&sent["prompt"], at, items);
                }
            }
            Some("assistant") => {
                if let Some(text) = content.as_str() {
                    say(items, "agent", at, text);
                }
                for part in content.as_array().into_iter().flatten() {
                    let of = |key: &str| part[key].as_str().unwrap_or("");
                    match part["type"].as_str() {
                        Some("text") if is("isApiErrorMessage") => {
                            note(items, at, of("text"), true);
                        }
                        Some("text") => say(items, "agent", at, of("text")),
                        Some("thinking") => say(items, "thought", at, of("thinking")),
                        Some("tool_use") => {
                            tool(items, at, &part["id"], of("name"), &part["input"]);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

pub mod codex {
    use super::*;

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

    pub fn entry(entry: &Value, items: &mut Items) {
        if entry["type"] == "compacted" {
            let at = &entry["timestamp"];
            note(items, at, "The conversation was compacted", false);
            return;
        }
        if entry["type"] != "event_msg" {
            return;
        }
        let payload = &entry["payload"];
        let at = match &payload["completed_at_ms"] {
            Value::Null => &entry["timestamp"],
            time => time,
        };
        match payload["type"].as_str() {
            Some("token_count") => {
                let limits = limits(&payload["rate_limits"]);
                if !limits.is_empty() {
                    items.push(json!({ "is": "limits", "limits": limits }));
                }
            }
            Some("turn_aborted") => note(items, at, "Interrupted", false),
            Some("error") => note(items, at, payload["message"].as_str().unwrap_or(""), true),
            Some("item_completed") => item(&payload["item"], at, items),
            _ => {}
        }
    }

    fn item(item: &Value, at: &Value, items: &mut Items) {
        let of = |key: &str| item[key].as_str().unwrap_or("");
        let failed = item["status"] == "failed" || item["status"] == "declined";
        let mut done = |name: &str, about: &str, input: &str, output: &str| {
            items.push(json!({
                "is": "tool", "at": at, "id": item["id"], "name": name, "about": line(about),
                "text": short(input, MAX_TOOL),
            }));
            result(items, &item["id"], output, failed);
        };
        match item["type"].as_str() {
            Some("UserMessage") => {
                let parts = item["content"].as_array().into_iter().flatten();
                let images = parts.filter(|part| {
                    let kind = part["type"].as_str().unwrap_or("");
                    kind.contains("image") || kind.contains("Image")
                });
                let (text, pictures) = (text_of(&item["content"]), images.count());
                if !text.is_empty() || pictures > 0 {
                    items.push(json!({ "is": "me", "at": at, "text": text, "pictures": pictures }));
                }
            }
            Some("AgentMessage") => say(items, "agent", at, &text_of(&item["content"])),
            Some("Plan") => say(items, "agent", at, of("text")),
            Some("Reasoning") => {
                let parts = item["summary_text"].as_array().into_iter().flatten();
                let texts: Vec<&str> = parts.filter_map(Value::as_str).collect();
                say(items, "thought", at, &texts.join("\n"));
            }
            Some("CommandExecution") => {
                // The last argument is the command for the shell: `zsh -lc "..."`.
                let words = item["command"].as_array();
                let command = words.and_then(|words| words.last()?.as_str());
                let command = command.unwrap_or("");
                done("Run", command, command, of("aggregated_output"));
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
            Some("ImageView") => done("Picture", of("path"), of("path"), ""),
            Some("McpToolCall") => {
                let input = input_text(&item["arguments"]);
                done(of("tool"), of("server"), &input, "");
            }
            Some("ContextCompaction") => {
                note(items, at, "The conversation was compacted", false);
            }
            _ => {}
        }
    }
}

pub mod agy {
    use super::*;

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

    fn steps(input: &Value) -> Option<String> {
        let steps = input["steps"].as_array()?.iter().map(|step| {
            let status = step["status"].as_str().unwrap_or("").to_lowercase();
            let sign = match status.as_str() {
                s if s.contains("progress") || s.contains("running") => '\u{25cf}',
                s if s.contains("done") || s.contains("complete") => '\u{2713}',
                _ => '\u{25cb}',
            };
            format!("{sign} {}", step["title"].as_str().unwrap_or(""))
        });
        Some(steps.collect::<Vec<_>>().join("\n"))
    }

    pub fn entry(entry: &Value, items: &mut Items) {
        let of = |key: &str| entry[key].as_str().unwrap_or("");
        let at = &entry["created_at"];
        let step = entry["step_index"].as_u64().unwrap_or(0);
        match entry["type"].as_str() {
            Some("USER_INPUT") => {
                let text = request(of("content"));
                let pictures = entry["media"].as_array().map_or(0, Vec::len);
                if !text.is_empty() || pictures > 0 {
                    items.push(json!({ "is": "me", "at": at, "text": text, "pictures": pictures }));
                }
            }
            Some("PLANNER_RESPONSE") => {
                say(items, "thought", at, of("thinking"));
                say(items, "agent", at, of("content"));
                if !of("error").is_empty() {
                    note(items, at, of("error"), true);
                }
                let calls = entry["tool_calls"].as_array().into_iter().flatten();
                // The results are the next steps, in the order of the calls.
                for (id, call) in (step + 1..).zip(calls) {
                    let input = arguments(&call["args"]);
                    let name = call["name"].as_str().unwrap_or("");
                    tool(items, at, &json!(id), name, &input);
                    if let (Some(steps), Some(last)) = (steps(&input), items.last_mut()) {
                        let now = steps.lines().find(|line| line.starts_with('\u{25cf}'));
                        last["about"] = json!(now.map_or("", |now| now[3..].trim()));
                        last["text"] = json!(steps);
                    }
                }
            }
            Some("GENERIC") => {
                let failed = entry["status"] == "ERROR"
                    || entry["exit_code"].as_i64().is_some_and(|code| code != 0);
                let text = [of("content"), of("error")].join("\n");
                result(items, &json!(step), text.trim_end(), failed);
            }
            Some("ERROR_MESSAGE") => {
                let text = [of("error"), of("content"), "The agent had an error"];
                let text = text.into_iter().find(|text| !text.is_empty());
                note(items, at, text.unwrap_or(""), true);
            }
            Some("CHECKPOINT") => note(items, at, "The conversation was compacted", false),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(entry: fn(&Value, &mut Items), entries: &[Value]) -> Vec<String> {
        let mut items = Vec::new();
        for each in entries {
            entry(each, &mut items);
        }
        let of = |item: &Value, key: &str| match &item[key] {
            Value::Null => String::new(),
            Value::String(text) => format!(" {text}"),
            other => format!(" {other}"),
        };
        let tell = |item: &Value| {
            let parts = ["id", "name", "about", "text"].map(|key| of(item, key));
            let error = if item["error"] == true { " !" } else { "" };
            format!("{}{}{error}", item["is"].as_str().unwrap(), parts.concat())
        };
        items.iter().map(tell).collect()
    }

    #[test]
    fn a_paste_shows_without_its_marks() {
        let user = |text: &str| json!({ "type": "user", "message": { "content": text } });
        let paste = "\n\n<pasted_content id=\"d49c\">\none\n\ntwo\n</pasted_content id=\"d49c\">\n";
        let entries = [
            user(paste),
            user(&format!("look at{paste}and tell")),
            // Not a whole paste: the user wrote it.
            user("what is <pasted_content id=\"1\"> for"),
            json!({ "type": "queue-operation", "operation": "enqueue", "content": paste }),
        ];
        let told = told(claude::entry, &entries);
        let expected = [
            "me one\n\ntwo",
            "me look at\n\none\n\ntwo\nand tell",
            "me what is <pasted_content id=\"1\"> for",
            "queue one\n\ntwo",
        ];
        assert_eq!(told, expected);
    }

    #[test]
    fn claude_shows_what_the_two_said() {
        let user = |content: Value| json!({ "type": "user", "message": { "content": content } });
        let with = |mut entry: Value, key: &str, value: Value| {
            entry[key] = value;
            entry
        };
        let task = "<task-notification><summary>Tests ended</summary></task-notification>";
        let entries = [
            user(json!("hello")),
            with(user(json!("for the model")), "isMeta", json!(true)),
            with(user(json!("for a subagent")), "isSidechain", json!(true)),
            with(user(json!("all of it")), "isCompactSummary", json!(true)),
            user(json!(
                "<command-name>/model</command-name><command-args>opus</command-args>"
            )),
            with(
                user(json!(task)),
                "origin",
                json!({ "kind": "task-notification" }),
            ),
            json!({ "type": "assistant", "message": { "content": [
                { "type": "thinking", "thinking": "" },
                { "type": "text", "text": "hi" },
                { "type": "tool_use", "id": "1", "name": "Bash",
                    "input": { "command": "ls\npwd", "description": "List", "timeout": 5 } },
            ] } }),
            user(json!([{ "type": "tool_result", "tool_use_id": "1", "content": "done" }])),
            json!({ "type": "attachment", "attachment": { "type": "queued_command",
                "commandMode": "prompt", "origin": { "kind": "human" }, "prompt": "and more" } }),
            json!({ "type": "system", "subtype": "compact_boundary" }),
            user(json!([{ "type": "text", "text": "[Request interrupted by user]" }])),
            user(json!("<b>is my text</b>")),
            json!({ "type": "api-request" }),
        ];
        assert_eq!(
            told(claude::entry, &entries),
            [
                "me hello",
                "me /model opus",
                "note Tests ended",
                "agent hi",
                "tool 1 Run List ls\npwd",
                "result 1 done",
                "me and more",
                "note The conversation was compacted",
                "note Interrupted",
                "me <b>is my text</b>",
            ]
        );
    }

    #[test]
    fn codex_items_of_a_turn() {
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
            json!({ "type": "event_msg", "payload": { "type": "turn_aborted" } }),
        ];
        assert_eq!(
            told(codex::entry, &entries),
            [
                "me hello",
                "tool 1 Run ls ls",
                "result 1 no !",
                "tool 2 Edit b.rs /a/b.rs\n+x",
                "result 2 ",
                "agent hi",
                "note Interrupted",
            ]
        );
        let limits = json!({ "type": "event_msg", "payload": { "type": "token_count",
            "rate_limits": { "primary": { "used_percent": 12.5, "window_minutes": 300,
                "resets_at": 1798160000 }, "secondary": null } } });
        let mut items = Vec::new();
        codex::entry(&limits, &mut items);
        let five = json!([{ "name": "5h", "used": 12.5, "reset": 1798160000 }]);
        assert_eq!(items, [json!({ "is": "limits", "limits": five })]);
    }

    #[test]
    fn agy_results_go_to_their_tools() {
        let call = |line: &str| json!({ "name": "run_command", "args": { "CommandLine": line, "Wait": "5" } });
        let steps = r#"[{"title":"Look","status":"DONE"},{"title":"Fix","status":"IN_PROGRESS"}]"#;
        let entries = [
            json!({ "type": "USER_INPUT", "step_index": 0, "content":
                "<USER_REQUEST>\nhello\n</USER_REQUEST>\n<ADDITIONAL_METADATA>x</ADDITIONAL_METADATA>" }),
            json!({ "type": "SYSTEM_MESSAGE", "step_index": 1, "content": "for the model" }),
            json!({ "type": "PLANNER_RESPONSE", "step_index": 2, "thinking": "hm",
                "tool_calls": [call("\"ls\""), call("\"false\"")] }),
            json!({ "type": "GENERIC", "step_index": 3, "status": "DONE", "content": "a" }),
            json!({ "type": "GENERIC", "step_index": 4, "exit_code": 1, "content": "b" }),
            json!({ "type": "PLANNER_RESPONSE", "step_index": 5, "content": "hi", "tool_calls": [
                { "name": "update_steps", "args": { "steps": steps } }] }),
            json!({ "type": "ERROR_MESSAGE", "step_index": 7, "error": "no network" }),
        ];
        assert_eq!(
            told(agy::entry, &entries),
            [
                "me hello",
                "thought hm",
                "tool 3 Run ls ls",
                "tool 4 Run false false",
                "result 3 a",
                "result 4 b !",
                "agent hi",
                "tool 6 Steps Fix \u{2713} Look\n\u{25cf} Fix",
                "note no network !",
            ]
        );
    }

    #[test]
    fn long_text_ends_between_characters() {
        assert_eq!(short("äö", 2), "äö");
        assert_eq!(short("äöå", 2), "äö\u{2026}");
    }
}
