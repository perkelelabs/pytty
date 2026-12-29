//! A watch that can only ask over HTTP, such as a Garmin (docs/garmin.md). To the app it is one
//! client that shows no panes. This keeps what that client hears, and answers each question of a
//! watch with a few kilobytes: the radio between a watch and its phone is slow.
//!
//! A question can wait for news (`wait`), so a watch sees a change at once without a WebSocket.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::io::{self, BufRead};
use std::net::TcpStream;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::app::{ClientId, Input, Output};
use crate::dictation;
use crate::http::{Request, respond};
use crate::server::next_client;
use crate::wake::Wake;

/// The client ends when no watch asked for this time.
const IDLE: Duration = Duration::from_secs(90);
/// The same for the conversation of one agent.
const TALK_IDLE: Duration = Duration::from_secs(60);
/// The longest wait for the words of a recording. A phone gives up on a request after some time.
const MOST_WAIT: u64 = 25;
/// The longest wait for news. A phone can take the requests of a watch one after the other, and
/// then what the user does next waits for the end of this one.
const NEWS_WAIT: u64 = 3;
/// The agents whose conversation is ready before the watch opens it.
const WARM: usize = 3;
/// How long a conversation or the list has to come the first time.
const FIRST: Duration = Duration::from_secs(4);
/// The same for a conversation. Some agents never have one, and show their terminal after this.
const FIRST_TALK: Duration = Duration::from_millis(1500);
/// How often a terminal is looked at while a watch waits for a change of it.
const LOOK: Duration = Duration::from_millis(500);
/// The items of a conversation that stay here.
const ITEMS: usize = 200;
/// Characters of a conversation in one answer, and the most that a watch can ask for.
const SIZE: usize = 2500;
const MOST_SIZE: usize = 9000;
const MOST_ROWS: usize = 30;
const MOST_SOUND: usize = 4 << 20;
const MOST_BODY: usize = 1 << 20;

/// One text of a conversation: `me`, `agent`, `tool` or `note`.
struct Item {
    is: &'static str,
    text: String,
}

/// The conversation of one agent.
struct Talk {
    since: Instant,
    used: Instant,
    /// `log`, `empty`, or why there is only the text of the terminal; nothing yet when empty.
    state: String,
    items: VecDeque<Item>,
    /// Changes with the items, so that a watch does not get them again.
    items_revision: u64,
    status: Value,
    text: String,
    revision: u64,
}

/// A recording that comes in parts.
struct Sound {
    since: Instant,
    parts: BTreeMap<u32, Vec<u8>>,
    /// The number of the last part.
    end: Option<u32>,
    started: bool,
    words: Option<Result<String, String>>,
}

#[derive(Default)]
struct State {
    client: Option<ClientId>,
    used: Option<Instant>,
    /// The last number that a change got.
    revision: u64,
    agents: Vec<Value>,
    terminals: Vec<Value>,
    new_agent: bool,
    speech: String,
    dictation: String,
    /// `0` until the list came.
    list_revision: u64,
    talks: HashMap<u64, Talk>,
    /// The questions to the app that wait for an answer.
    asked: u64,
    replies: HashMap<u64, Value>,
    problem: Option<String>,
    sounds: HashMap<String, Sound>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

pub struct Wrist {
    inputs: Sender<Input>,
    wake: Arc<Wake>,
    shared: Arc<Shared>,
}

/// A status of HTTP and the answer.
type Answer = (&'static str, Value);

fn ok(value: Value) -> Answer {
    ("200 OK", value)
}

fn refuse(status: &'static str, why: &str) -> Answer {
    (status, json!({ "error": why }))
}

/// The text with only the signs that the fonts of a watch have. A line across the screen is short,
/// because it would wrap.
fn signs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut line = 0;
    for char in text.chars() {
        let sign = match char {
            '\u{2500}'..='\u{2501}'
            | '\u{2504}'..='\u{2505}'
            | '\u{2550}'
            | '\u{2581}'
            | '\u{2594}' => {
                line += 1;
                if line <= 3 {
                    out.push('\u{2013}');
                }
                continue;
            }
            '\n' | '\t' | ' '..='~' | '\u{a0}'..='\u{ff}' => char,
            '\u{2010}'..='\u{2026}' | '\u{2030}'..='\u{203a}' | '\u{20ac}' | '\u{2122}' => {
                match char {
                    '\u{203a}' => '>',
                    _ => char,
                }
            }
            '❯' | '▸' | '▶' | '►' | '➜' | '→' => '>',
            '←' | '◀' => '<',
            '●' | '⏺' | '◦' | '○' | '■' | '□' | '▪' | '◆' => '•',
            '✽' | '✻' | '✶' | '✳' | '✢' | '★' | '☆' => '*',
            '✓' | '✔' | '✅' | '☑' | '☒' => '+',
            '✗' | '✘' | '❌' | '✖' => '×',
            '⚠' => '!',
            '⎿' | '└' | '╰' => '\u{2013}',
            '│' | '┃' | '║' | '▏' | '▎' | '▌' => '|',
            '≤' => '<',
            '≥' => '>',
            _ if char.is_alphanumeric() => char,
            // Pictures, parts of frames and what only changes the sign before it.
            _ => continue,
        };
        line = 0;
        out.push(sign);
    }
    out
}

fn since(agent: &Value) -> u64 {
    agent["since"].as_u64().unwrap_or(0)
}

/// The number of the agent that began to need the user last.
fn newest(agents: &[Value]) -> u64 {
    agents.iter().map(since).max().unwrap_or(0)
}

/// The agents that began to need the user after the number.
fn later(agents: &[Value], after: u64) -> impl Iterator<Item = &Value> {
    agents.iter().filter(move |agent| since(agent) > after)
}

/// The answer with `signs` in all its texts.
fn readable(value: Value) -> Value {
    match value {
        Value::String(text) => Value::String(signs(&text)),
        Value::Array(all) => all.into_iter().map(readable).collect(),
        Value::Object(all) => all
            .into_iter()
            .map(|(key, value)| (key, readable(value)))
            .collect(),
        other => other,
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until `done` or `until`.
    fn wait<'a>(
        &'a self,
        mut state: MutexGuard<'a, State>,
        until: Instant,
        done: impl Fn(&State) -> bool,
    ) -> MutexGuard<'a, State> {
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() || done(&state) {
                return state;
            }
            let waited = self.changed.wait_timeout(state, left);
            state = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// Takes what the app sends to the client until no watch asks any more.
    fn follow(&self, client: ClientId, outputs: &Receiver<Output>, tell: &dyn Fn(Value)) {
        loop {
            match outputs.recv_timeout(Duration::from_secs(5)) {
                Ok(Output::Json(message)) => {
                    self.lock().take(&message);
                    self.changed.notify_all();
                }
                Ok(Output::Frame(_) | Output::Pong(_)) => {}
                Ok(Output::End) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
            let mut state = self.lock();
            if state.used.is_none_or(|used| used.elapsed() > IDLE) {
                break;
            }
            state
                .sounds
                .retain(|_, s| s.since.elapsed() < 4 * dictation::SPEECH_PATIENCE);
            state.talks.retain(|pane, talk| {
                let keeps = talk.used.elapsed() < TALK_IDLE;
                if !keeps {
                    tell(json!({ "t": "read", "pane": pane, "open": false }));
                }
                keeps
            });
        }
        let mut state = self.lock();
        if state.client == Some(client) {
            // The numbers go on, so that a watch never takes something old for news.
            let revision = state.revision + 1;
            *state = State {
                revision,
                sounds: std::mem::take(&mut state.sounds),
                ..State::default()
            };
        }
        drop(state);
        self.changed.notify_all();
    }

    /// Runs the commands of the user for a whole recording.
    fn recognize(&self, id: &str, sound: Vec<u8>, speech: &str, change: &str) {
        let words = dictation::run(speech, sound, dictation::SPEECH_PATIENCE).map(|heard| {
            if change.is_empty() {
                return heard;
            }
            dictation::change(change, &heard, dictation::PATIENCE).unwrap_or_else(|err| {
                log::warn!("watch: [web] dictation: {err}");
                heard
            })
        });
        if let Err(err) = &words {
            log::warn!("watch: [web] speech: {err}");
        }
        if let Some(sound) = self.lock().sounds.get_mut(id) {
            sound.words = Some(words);
        }
        self.changed.notify_all();
    }
}

impl State {
    fn next(&mut self) -> u64 {
        self.revision += 1;
        self.revision
    }

    /// A message of the app to its client.
    fn take(&mut self, message: &Value) {
        match message["t"].as_str().unwrap_or("") {
            "state" => {
                let state = &message["state"];
                let mut listed = false;
                for (key, list) in [
                    ("agents", &mut self.agents),
                    ("terminals", &mut self.terminals),
                ] {
                    if let Some(new) = state[key].as_array() {
                        list.clone_from(new);
                        listed = true;
                    }
                }
                for (key, text) in [
                    ("speech", &mut self.speech),
                    ("dictation", &mut self.dictation),
                ] {
                    if let Some(new) = state[key].as_str() {
                        new.clone_into(text);
                    }
                }
                if let Some(new) = state["new_agent"].as_bool() {
                    self.new_agent = new;
                }
                if listed {
                    self.list_revision = self.next();
                }
            }
            "reply" => {
                if let Some(number) = message["n"].as_u64() {
                    self.replies.insert(number, message["value"].clone());
                }
            }
            "toast" => self.problem = message["text"].as_str().map(str::to_owned),
            kind => {
                let next = self.revision + 1;
                let pane = message["pane"].as_u64().unwrap_or(0);
                if let Some(talk) = self.talks.get_mut(&pane)
                    && talk.take(kind, message, next)
                {
                    self.revision = next;
                }
            }
        }
    }
}

impl Talk {
    fn new() -> Self {
        Self {
            since: Instant::now(),
            used: Instant::now(),
            state: String::new(),
            items: VecDeque::new(),
            items_revision: 0,
            status: Value::Null,
            text: String::new(),
            revision: 0,
        }
    }

    /// Whether the message is news for a watch, which then has the number `next`.
    fn take(&mut self, kind: &str, message: &Value, next: u64) -> bool {
        match kind {
            "read" => {
                if message["fresh"] == true {
                    self.items.clear();
                }
                self.state = message["state"].as_str().unwrap_or("").to_owned();
                for item in message["items"].as_array().into_iter().flatten() {
                    self.items.extend(shown(item));
                }
                let more = self.items.len().saturating_sub(ITEMS);
                self.items.drain(..more);
                self.items_revision = next;
            }
            "read_text" => {
                let text = message["text"].as_str().unwrap_or("");
                text.clone_into(&mut self.text);
                self.items_revision = next;
            }
            "read_status" => {
                // The words of a reply that is not ready come with the next news: each of them
                // is not worth the battery.
                let same = ["question", "tail", "waits"]
                    .iter()
                    .all(|key| self.status[key] == message[key])
                    && self.status["work"]["text"] == message["work"]["text"];
                self.status = message.clone();
                if same {
                    return false;
                }
            }
            _ => return false,
        }
        self.revision = next;
        true
    }

    /// The end of the conversation, at most about `size` characters. The steps of the agent
    /// between two texts are one line.
    fn end(&self, size: usize) -> Vec<Value> {
        if !self.text.is_empty() && !matches!(self.state.as_str(), "log" | "empty") {
            return vec![json!(["screen", tail(&self.text, size)])];
        }
        let mut end = Vec::new();
        let (mut left, mut steps) = (size, 0);
        for (at, item) in self.items.iter().enumerate().rev() {
            if item.is == "tool" {
                steps += 1;
                if at > 0 && self.items[at - 1].is == "tool" {
                    continue;
                }
                let last = &self.items[at + steps - 1].text;
                let text = match steps {
                    1 => last.clone(),
                    _ => format!("{steps} × {last}"),
                };
                left = left.saturating_sub(text.len());
                end.push(json!(["tool", text]));
                steps = 0;
            } else {
                let text = match item.is {
                    // The start of the last text says the most.
                    "agent" if end.is_empty() => head(&item.text, left.max(200)),
                    _ => head(&item.text, left.clamp(200, size / 2)),
                };
                left = left.saturating_sub(text.chars().count());
                end.push(json!([item.is, text]));
            }
            if left == 0 {
                break;
            }
        }
        end.reverse();
        end
    }

    fn question(&self) -> Option<Value> {
        let question = &self.status["question"];
        let choices = question["choices"].as_array()?;
        let short = |choice: &Value| head(choice["text"].as_str().unwrap_or(""), 90);
        let writes = choices.iter().position(|choice| choice["writes"] == true);
        Some(json!({
            "id": question_id(question),
            "text": tail(question["text"].as_str().unwrap_or(""), 500),
            "choices": choices.iter().map(short).collect::<Vec<_>>(),
            "writes": writes,
        }))
    }

    /// Something can be shown.
    fn is_ready(&self) -> bool {
        !self.state.is_empty() && !self.status.is_null()
    }
}

/// The same question has the same number, also after a new start of the server.
fn question_id(question: &Value) -> String {
    let mut hasher = DefaultHasher::new();
    question["text"].as_str().hash(&mut hasher);
    for choice in question["choices"].as_array().into_iter().flatten() {
        choice["text"].as_str().hash(&mut hasher);
    }
    format!("{:x}", hasher.finish())
}

/// An item of `pytty-read`, when a watch shows it.
fn shown(item: &Value) -> Option<Item> {
    let text = item["text"].as_str().unwrap_or("");
    let (is, text) = match item["is"].as_str()? {
        "me" => ("me", text.trim().to_owned()),
        "agent" => ("agent", plain(text)),
        "note" => ("note", head(text.trim(), 300)),
        "tool" => {
            let about = item["about"].as_str().unwrap_or("");
            let name = item["name"].as_str().unwrap_or("");
            let text = if about.is_empty() { name } else { about };
            ("tool", head(text, 80))
        }
        _ => return None,
    };
    (!text.is_empty()).then_some(Item { is, text })
}

/// The start of a text, with a sign when more follows.
fn head(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.to_owned(),
    }
}

/// The end of a text, from the start of a line when there is one.
fn tail(text: &str, most: usize) -> String {
    let count = text.chars().count();
    let Some(skip) = count.checked_sub(most).filter(|skip| *skip > 0) else {
        return text.to_owned();
    };
    let start = text.char_indices().nth(skip).map_or(0, |(at, _)| at);
    let rest = &text[start..];
    let rest = rest.split_once('\n').map_or(rest, |(_, rest)| rest);
    format!("…{rest}")
}

/// Markdown as text for a small screen with one font.
fn plain(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut code = false;
    for line in text.trim().lines() {
        let start = line.trim_start();
        if start.starts_with("```") {
            code = !code;
            continue;
        }
        if code {
            out.push(line.trim_end().to_owned());
            continue;
        }
        if start.starts_with('|') {
            if start.chars().all(|c| "|-: ".contains(c)) {
                continue;
            }
            let cells = start.trim_matches('|').split('|').map(|c| inline(c.trim()));
            out.push(cells.collect::<Vec<_>>().join(" · "));
            continue;
        }
        let start = start.trim_start_matches('#').trim_start();
        let start = start.strip_prefix("> ").unwrap_or(start);
        let item = start.strip_prefix("- ").or(start.strip_prefix("* "));
        out.push(match item {
            Some(item) => match (item.strip_prefix("[x] "), item.strip_prefix("[ ] ")) {
                (Some(done), _) => format!("+ {}", inline(done)),
                (_, Some(open)) => format!("- {}", inline(open)),
                _ => format!("• {}", inline(item)),
            },
            None => inline(start),
        });
    }
    // One empty line is enough between two parts.
    out.dedup_by(|a, b| a.trim().is_empty() && b.trim().is_empty());
    out.join("\n").trim().to_owned()
}

/// Without the signs of bold text, code and links.
fn inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        if let Some(after) = rest.strip_prefix("**") {
            rest = after;
        } else if let Some(after) = rest.strip_prefix('`') {
            rest = after;
        } else if let Some((name, after)) = link(rest) {
            out.push_str(&inline(name));
            rest = after;
        } else {
            // The fonts of a watch have no pictures.
            if !matches!(first as u32, 0x1F000.. | 0xFE0F) {
                out.push(first);
            }
            rest = &rest[first.len_utf8()..];
        }
    }
    out
}

/// The name of a link such as `[name](address)`, and what is after it.
fn link(text: &str) -> Option<(&str, &str)> {
    let (name, rest) = text.strip_prefix('[')?.split_once("](")?;
    let (address, rest) = rest.split_once(')')?;
    (!name.contains('[') && !address.contains(' ')).then_some((name, rest))
}

/// A key by its short name, as the page would send it.
fn key(name: &str) -> Option<(String, u8, Option<String>)> {
    const CTRL: u8 = 2;
    Some(match name {
        "esc" => ("Escape".into(), 0, None),
        "enter" => ("Enter".into(), 0, None),
        "tab" => ("Tab".into(), 0, None),
        "shift_tab" => ("Tab".into(), 1, None),
        "backspace" => ("Backspace".into(), 0, None),
        "up" => ("ArrowUp".into(), 0, None),
        "down" => ("ArrowDown".into(), 0, None),
        "left" => ("ArrowLeft".into(), 0, None),
        "right" => ("ArrowRight".into(), 0, None),
        "space" => ("Space".into(), 0, Some(" ".into())),
        name => {
            let letter = name.strip_prefix("ctrl_")?;
            let mut chars = letter.chars();
            let letter = chars.next().filter(char::is_ascii_lowercase)?;
            if chars.next().is_some() {
                return None;
            }
            let code = format!("Key{}", letter.to_ascii_uppercase());
            (code, CTRL, Some(letter.into()))
        }
    })
}

impl Wrist {
    pub fn new(inputs: Sender<Input>, wake: Arc<Wake>) -> Self {
        Self {
            inputs,
            wake,
            shared: Arc::default(),
        }
    }

    pub fn answer(
        &self,
        stream: &TcpStream,
        request: &Request,
        reader: &mut impl BufRead,
    ) -> io::Result<()> {
        let since = Instant::now();
        // Another site in a browser of the user cannot send this header without asking first,
        // and nobody answers that question.
        let (status, value) = if request.header("x-pytty") == Some("wrist") {
            self.reply(request, reader)?
        } else {
            refuse("403 Forbidden", "This is for a watch.")
        };
        let kind = [
            ("Content-Type", "application/json"),
            ("Cache-Control", "no-store"),
        ];
        // The words of a recording come back as a message, so they stay as they are.
        let value = match request.path.as_str() {
            "/wrist/heard" => value,
            _ => readable(value),
        };
        let body = value.to_string();
        let sent = respond(stream, status, &kind, body.as_bytes());
        // To see where the time goes: the way through the phone is much slower than all else.
        if std::env::var_os("PYTTY_WRIST_LOG").is_some() {
            let (path, took, size) = (&request.path, since.elapsed().as_millis(), body.len());
            eprintln!(
                "{path} {status}: {took} ms, {size} bytes, sent {}",
                sent.is_ok()
            );
        }
        sent
    }

    fn reply(&self, request: &Request, reader: &mut impl BufRead) -> io::Result<Answer> {
        let number = |key: &str| request.query(key).parse::<u64>().unwrap_or(0);
        let most = match request.path.as_str() {
            "/wrist/heard" => MOST_WAIT,
            _ => NEWS_WAIT,
        };
        let wait = Duration::from_secs(number("wait").min(most));
        let pane = number("pane");
        Ok(match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/wrist/agents") => self.agents(number("seen"), wait),
            ("GET", "/wrist/read") => {
                let size = number("size") as usize;
                let size = if size == 0 { SIZE } else { size.min(MOST_SIZE) };
                self.read(pane, number("seen"), number("items"), size, wait)
            }
            ("GET", "/wrist/screen") => self.screen(pane, request.query("seen"), wait),
            ("GET", "/wrist/news") => self.news(request.query("after").parse().ok()),
            ("GET", "/wrist/heard") => self.heard(request.query("id"), wait),
            ("POST", "/wrist/hear") => {
                let Some(part) = body(request, reader)? else {
                    return Ok(refuse("413 Content Too Large", "The part is too large."));
                };
                let end = request.query("end") == "1";
                self.hear(request.query("id"), number("part") as u32, end, part)
            }
            ("POST", "/wrist/do") => {
                let message = body(request, reader)?;
                match message.and_then(|body| serde_json::from_slice(&body).ok()) {
                    Some(message) => self.act(&message),
                    None => refuse("400 Bad Request", "Not a message."),
                }
            }
            _ => refuse("404 Not Found", "Unknown."),
        })
    }

    fn tell(&self, message: Value) {
        let client = self.shared.lock().client;
        if let Some(client) = client {
            self.send(Input::Message(client, message));
        }
    }

    fn send(&self, input: Input) {
        let _ = self.inputs.send(input);
        self.wake.now();
    }

    /// The state, with a client of the app that fills it.
    fn state(&self) -> MutexGuard<'_, State> {
        let mut state = self.shared.lock();
        state.used = Some(Instant::now());
        if state.client.is_some() {
            return state;
        }
        let client = next_client();
        state.client = Some(client);
        let (outputs, received) = channel();
        self.send(Input::Wrist(client, outputs));
        let (shared, inputs, wake) = (self.shared.clone(), self.inputs.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let send = |input| {
                let _ = inputs.send(input);
                wake.now();
            };
            let tell = |message| send(Input::Message(client, message));
            shared.follow(client, &received, &tell);
            send(Input::Closed(client));
        });
        state
    }

    /// The state when the list is there.
    fn listed(&self) -> MutexGuard<'_, State> {
        let state = self.state();
        let until = Instant::now() + FIRST;
        self.shared.wait(state, until, |s| s.list_revision > 0)
    }

    /// Keeps the conversation of `pane` here, or begins to.
    fn open(&self, state: &mut State, pane: u64) {
        if let Some(talk) = state.talks.get_mut(&pane) {
            talk.used = Instant::now();
            return;
        }
        state.talks.insert(pane, Talk::new());
        if let Some(client) = state.client {
            let open = json!({ "t": "read", "pane": pane, "open": true });
            self.send(Input::Message(client, open));
        }
    }

    /// The state with the conversation of `pane`, when its agent has one.
    fn talk(&self, pane: u64) -> MutexGuard<'_, State> {
        let mut state = self.listed();
        if !state.agents.iter().any(|agent| agent["pane"] == pane) {
            return state;
        }
        self.open(&mut state, pane);
        let since = state.talks.get(&pane).map(|talk| talk.since);
        let until = since.unwrap_or_else(Instant::now) + FIRST_TALK;
        self.shared.wait(state, until, |state| {
            state.talks.get(&pane).is_none_or(Talk::is_ready)
        })
    }

    /// `GET agents`: the list. After `wait` without news the answer has only the number.
    fn agents(&self, seen: u64, wait: Duration) -> Answer {
        let mut state = self.listed();
        let first: Vec<u64> = state
            .agents
            .iter()
            .take(WARM)
            .filter_map(|a| a["pane"].as_u64())
            .collect();
        for pane in first {
            self.open(&mut state, pane);
        }
        let until = Instant::now() + wait;
        let state = self
            .shared
            .wait(state, until, |state| state.list_revision != seen);
        if state.list_revision == seen && seen != 0 {
            return ok(json!({ "seen": seen }));
        }
        let row = |row: &Value| {
            let text = |key: &str, most| head(row[key].as_str().unwrap_or(""), most);
            json!([
                row["pane"],
                text("name", 60),
                text("place", 60),
                row["state"]
            ])
        };
        let rows = |rows: &[Value]| rows.iter().take(MOST_ROWS).map(row).collect::<Vec<_>>();
        ok(json!({
            "seen": state.list_revision,
            "agents": rows(&state.agents),
            "terminals": rows(&state.terminals),
            "speech": !state.speech.is_empty(),
            "new_agent": state.new_agent,
            "after": newest(&state.agents),
        }))
    }

    /// `GET read`: the end of a conversation, what the agent does, and what it asks. `items` is
    /// the number of the items that the watch has; it does not get those again.
    fn read(&self, pane: u64, seen: u64, items: u64, size: usize, wait: Duration) -> Answer {
        let state = self.talk(pane);
        let until = Instant::now() + wait;
        let state = self.shared.wait(state, until, |state| {
            let talk = state.talks.get(&pane);
            talk.is_none_or(|talk| talk.revision != seen)
        });
        let Some(talk) = state.talks.get(&pane) else {
            return refuse("404 Not Found", "The agent is gone.");
        };
        if talk.revision == seen && seen != 0 {
            return ok(json!({ "seen": seen }));
        }
        if !talk.is_ready() {
            let (seen, items) = (talk.revision, talk.items_revision);
            drop(state);
            let (status, screen) = self.screen(pane, "", Duration::ZERO);
            if let Some(text) = screen["text"].as_str() {
                let talk = json!([["screen", text]]);
                return ok(
                    json!({ "seen": seen, "items": items, "work": null, "ask": null, "talk": talk }),
                );
            }
            return (status, screen);
        }
        let status = &talk.status;
        let mut answer = json!({
            "seen": talk.revision,
            "items": talk.items_revision,
            "work": status["work"]["text"],
            "ask": talk.question(),
        });
        if talk.items_revision != items {
            answer["talk"] = json!(talk.end(size));
        }
        if let Some(text) = status["stream"].as_str() {
            answer["now"] = json!(tail(&plain(text), 600));
        }
        // What the agent shows and nobody here understands. The user sees it as it is.
        if let Some(text) = status["tail"].as_str() {
            answer["screen"] = json!(tail(text, 700));
        }
        ok(answer)
    }

    /// `GET screen`: the text of a terminal. `seen` is a number for the text that the watch has.
    fn screen(&self, pane: u64, seen: &str, wait: Duration) -> Answer {
        let until = Instant::now() + wait;
        loop {
            let mut state = self.listed();
            state.asked += 1;
            let asked = state.asked;
            drop(state);
            self.tell(json!({ "t": "text", "pane": pane, "n": asked }));
            let state = self.shared.lock();
            let until_reply = Instant::now() + FIRST;
            let mut state = self.shared.wait(state, until_reply, |state| {
                state.replies.contains_key(&asked)
            });
            let reply = state.replies.remove(&asked);
            drop(state);
            let Some(Value::String(text)) = reply else {
                return refuse("404 Not Found", "The terminal is gone.");
            };
            let rows: Vec<&str> = text.trim_end().lines().map(str::trim_end).collect();
            let text = tail(&rows.join("\n"), SIZE);
            let mut hasher = DefaultHasher::new();
            text.hash(&mut hasher);
            let now = format!("{:x}", hasher.finish());
            if now != seen {
                return ok(json!({ "seen": now, "text": text }));
            }
            if Instant::now() + LOOK > until {
                return ok(json!({ "seen": now }));
            }
            std::thread::sleep(LOOK);
        }
    }

    /// `GET news`: the agents that began to need the user after the number `after`, with what they
    /// ask or said last. For a watch that looks from time to time while its app is closed, and has
    /// little memory then. Without a number, or with one from before a restart of pytty, the watch
    /// gets only the number: what waits already is no news.
    fn news(&self, after: Option<u64>) -> Answer {
        let state = self.listed();
        let newest = newest(&state.agents);
        let agents: Vec<Value> = later(&state.agents, after.unwrap_or(u64::MAX))
            .take(4)
            .cloned()
            .collect();
        drop(state);
        let mut news = Vec::new();
        for agent in agents {
            let pane = agent["pane"].as_u64().unwrap_or(0);
            let state = self.talk(pane);
            let talk = state.talks.get(&pane);
            let ask = talk.and_then(Talk::question);
            let said = talk.and_then(|talk| talk.items.iter().rev().find(|i| i.is == "agent"));
            let text = match &ask {
                Some(ask) => tail(ask["text"].as_str().unwrap_or(""), 160),
                None => said.map_or_else(String::new, |item| head(&item.text, 160)),
            };
            news.push(json!({
                "pane": pane,
                "name": head(agent["name"].as_str().unwrap_or(""), 40),
                "state": agent["state"],
                "text": text,
                "ask": ask.as_ref().map(|ask| &ask["id"]),
                "choices": ask.as_ref().map(|ask| {
                    let choices = ask["choices"].as_array().into_iter().flatten();
                    let writes = ask["writes"].as_u64();
                    choices
                        .enumerate()
                        .filter(|(at, _)| Some(*at as u64) != writes)
                        .take(4)
                        .map(|(at, text)| json!([at, head(text.as_str().unwrap_or(""), 30)]))
                        .collect::<Vec<_>>()
                }),
            }));
        }
        ok(json!({ "after": newest, "news": news }))
    }

    /// `POST do`: what the user does.
    fn act(&self, message: &Value) -> Answer {
        let pane = message["pane"].as_u64().unwrap_or(0);
        let mut state = self.listed();
        state.problem = None;
        let rows = state.agents.iter().chain(&state.terminals);
        let known = rows.clone().any(|row| row["pane"] == pane);
        let first = rows.map(|row| row["pane"].clone()).next();
        drop(state);
        let what = message["do"].as_str().unwrap_or("");
        if !known && what != "new" {
            return refuse("404 Not Found", "The terminal is gone.");
        }
        match what {
            "say" => {
                let text = message["text"].as_str().unwrap_or("").trim();
                if text.is_empty() {
                    return refuse("400 Bad Request", "Nothing to send.");
                }
                self.tell(json!({ "t": "compose", "pane": pane, "text": text, "submit": true }));
            }
            "answer" => {
                let state = self.talk(pane);
                let question = state.talks.get(&pane).map(|talk| &talk.status["question"]);
                let same = question.filter(|q| {
                    q.is_object() && Some(question_id(q).as_str()) == message["ask"].as_str()
                });
                let to = message["to"].as_u64().unwrap_or(u64::MAX);
                // An answer never goes to another question than the one on the watch.
                let Some(choices) = same.and_then(|q| q["choices"].as_array()) else {
                    return refuse("409 Conflict", "The question is not there any more.");
                };
                if to >= choices.len() as u64 {
                    return refuse("400 Bad Request", "No such answer.");
                }
                let choices: Vec<Value> = choices.iter().map(|c| c["text"].clone()).collect();
                drop(state);
                self.tell(
                    json!({ "t": "read_answer", "pane": pane, "choices": choices, "to": to }),
                );
            }
            "key" => {
                let Some((code, mods, text)) = key(message["key"].as_str().unwrap_or("")) else {
                    return refuse("400 Bad Request", "No such key.");
                };
                for action in ["press", "release"] {
                    self.tell(json!({
                        "t": "key", "pane": pane, "action": action, "code": code, "mods": mods,
                        "text": text, "plain": text,
                    }));
                }
            }
            "now" => self.tell(json!({ "t": "read_send_now", "pane": pane })),
            "new" => {
                let near = if known { json!(pane) } else { json!(first) };
                self.tell(json!({ "t": "new_agent", "pane": near }));
            }
            _ => return refuse("400 Bad Request", "Unknown."),
        }
        // The app answers only when something went wrong. This question comes after it in the row.
        let mut state = self.shared.lock();
        state.asked += 1;
        let asked = state.asked;
        drop(state);
        self.tell(json!({ "t": "text", "n": asked }));
        let state = self.shared.lock();
        let until = Instant::now() + FIRST;
        let mut state = self
            .shared
            .wait(state, until, |state| state.replies.contains_key(&asked));
        state.replies.remove(&asked);
        match state.problem.take() {
            Some(problem) => refuse("500 Internal Server Error", &problem),
            None => ok(json!({ "ok": true })),
        }
    }

    /// `POST hear`: a part of a recording. The parts can come in any order, and one can come
    /// again after a lost answer.
    fn hear(&self, id: &str, number: u32, end: bool, part: Vec<u8>) -> Answer {
        let mut state = self.listed();
        if state.speech.is_empty() {
            return refuse("501 Not Implemented", "Set speech in [web] of the config.");
        }
        if id.is_empty() || id.len() > 40 {
            return refuse("400 Bad Request", "No number.");
        }
        let commands = (state.speech.clone(), state.dictation.clone());
        let sound = state.sounds.entry(id.to_owned()).or_insert_with(|| Sound {
            since: Instant::now(),
            parts: BTreeMap::new(),
            end: None,
            started: false,
            words: None,
        });
        let size: usize = sound.parts.values().map(Vec::len).sum();
        if size + part.len() > MOST_SOUND {
            return refuse("413 Content Too Large", "The recording is too long.");
        }
        sound.parts.insert(number, part);
        if end {
            sound.end = Some(number);
        }
        let whole = sound
            .end
            .is_some_and(|end| (0..=end).all(|n| sound.parts.contains_key(&n)));
        if whole && !sound.started {
            sound.started = true;
            let data: Vec<u8> = std::mem::take(&mut sound.parts)
                .into_values()
                .flatten()
                .collect();
            let (shared, id) = (self.shared.clone(), id.to_owned());
            std::thread::spawn(move || shared.recognize(&id, data, &commands.0, &commands.1));
        }
        ok(json!({ "ok": true }))
    }

    /// `GET heard`: the words of a recording, or nothing yet.
    fn heard(&self, id: &str, wait: Duration) -> Answer {
        let state = self.state();
        let state = self.shared.wait(state, Instant::now() + wait, |state| {
            state.sounds.get(id).is_none_or(|s| s.words.is_some())
        });
        match state.sounds.get(id).map(|sound| &sound.words) {
            Some(Some(Ok(words))) => ok(json!({ "text": words })),
            Some(Some(Err(err))) => refuse("500 Internal Server Error", &format!("Speech: {err}")),
            Some(None) => ok(json!({})),
            None => refuse("404 Not Found", "Unknown recording."),
        }
    }
}

/// The body of a request; `None` when it is too large.
fn body(request: &Request, reader: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let length = request.header("content-length").unwrap_or("0");
    let length: usize = length.parse().map_err(io::Error::other)?;
    if length > MOST_BODY {
        return Ok(None);
    }
    let mut data = vec![0; length];
    reader.read_exact(&mut data)?;
    Ok(Some(data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_began_later_is_news() {
        let agent = |pane: u64, since: u64| json!({ "pane": pane, "since": since });
        let agents = [agent(1, 7), agent(2, 5), agent(3, 0)];
        let panes = |after| -> Vec<u64> {
            let all = later(&agents, after);
            all.filter_map(|agent| agent["pane"].as_u64()).collect()
        };
        assert_eq!(newest(&agents), 7);
        assert_eq!(panes(5), [1]);
        assert_eq!(panes(4), [1, 2]);
        assert_eq!(panes(7), [0; 0]);
    }

    #[test]
    fn a_watch_gets_only_signs_of_its_fonts() {
        let screen = "────────\n❯ yes · ok\n⏺ Größe 🍅\u{fe0f}→ 5\n│ ✅ ⎿ x";
        assert_eq!(signs(screen), "–––\n> yes · ok\n• Größe > 5\n| + – x");
        let answer = json!({ "seen": 4, "ask": null, "talk": [["me", "❯ a"]] });
        let right = json!({ "seen": 4, "ask": null, "talk": [["me", "> a"]] });
        assert_eq!(readable(answer), right);
    }

    fn read(items: Value) -> Value {
        json!({ "t": "read", "pane": 7, "state": "log", "fresh": true, "items": items })
    }

    #[test]
    fn markdown_becomes_text() {
        let text = "## Watering\n\n\nUse **two** `litres`, see [the guide](https://a.b/c).\n\n\
                    | Plant | Litres |\n|---|---:|\n| Bean | 1.5 |\n\n- [x] done\n- [ ] open\n* on\n\
                    ```rust\nlet a = b[0](1); // **x**\n```\n🍅 [x] a[1] (b)";
        assert_eq!(
            plain(text),
            "Watering\n\nUse two litres, see the guide.\n\nPlant · Litres\nBean · 1.5\n\n\
             + done\n- open\n• on\nlet a = b[0](1); // **x**\n [x] a[1] (b)"
        );
    }

    #[test]
    fn a_text_is_cut_at_its_characters() {
        assert_eq!(head("äöå", 3), "äöå");
        assert_eq!(head("äöå", 2), "äö…");
        assert_eq!(tail("eka\ntoka\nkolmas", 9), "…kolmas");
        assert_eq!(tail("äöå", 2), "…öå");
    }

    #[test]
    fn the_steps_between_two_texts_are_one_line() {
        let mut talk = Talk::new();
        let tool = |about: &str| json!({ "is": "tool", "name": "Bash", "about": about });
        let items = json!([
            { "is": "me", "text": "go" }, tool("a"), { "is": "result", "text": "x" }, tool("b"),
            tool("c"), { "is": "agent", "text": "**ready**" }, tool("d"),
        ]);
        assert!(talk.take("read", &read(items), 1));
        let end = Value::from(talk.end(1000));
        let wanted = json!([
            ["me", "go"],
            ["tool", "3 × c"],
            ["agent", "ready"],
            ["tool", "d"]
        ]);
        assert_eq!(end, wanted);
    }

    #[test]
    fn a_long_conversation_gives_its_end() {
        let mut talk = Talk::new();
        let long: Vec<Value> = (0..500)
            .map(|n| json!({ "is": "agent", "text": format!("{n} {}", "word ".repeat(100)) }))
            .collect();
        talk.take("read", &read(Value::from(long)), 1);
        assert_eq!(talk.items.len(), ITEMS);
        let end = talk.end(SIZE);
        assert!(end.last().unwrap()[1].as_str().unwrap().starts_with("499"));
        let size: usize = end.iter().map(|i| i[1].as_str().unwrap().len()).sum();
        assert!(size < 2 * SIZE, "{size}");
    }

    #[test]
    fn the_time_of_a_spinner_is_no_news() {
        let mut talk = Talk::new();
        let status = |about: &str, stream: &str| {
            json!({ "work": { "text": "Thinking…", "about": about }, "question": null,
                    "tail": null, "waits": false, "stream": stream })
        };
        assert!(talk.take("read_status", &status("1s", ""), 1));
        assert!(!talk.take("read_status", &status("2s", "some words"), 2));
        assert_eq!(talk.status["stream"], "some words");
        let mut asks = status("3s", "");
        asks["question"] = json!({ "text": "Sure?", "choices": [
            { "text": "Yes" }, { "text": "Type something", "writes": true } ] });
        assert!(talk.take("read_status", &asks, 3));
        let question = talk.question().unwrap();
        assert_eq!(question["choices"], json!(["Yes", "Type something"]));
        assert_eq!(question["writes"], 1);
        let first = question["id"].clone();
        asks["question"]["choices"][0]["text"] = json!("No");
        talk.take("read_status", &asks, 4);
        assert_ne!(talk.question().unwrap()["id"], first);
    }

    #[test]
    fn keys_have_names() {
        assert_eq!(key("esc"), Some(("Escape".into(), 0, None)));
        assert_eq!(key("ctrl_c"), Some(("KeyC".into(), 2, Some("c".into()))));
        for bad in ["", "ctrl_", "ctrl_cc", "ctrl_1", "f"] {
            assert_eq!(key(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_recording_comes_in_parts() {
        let (inputs, _received) = channel();
        let wrist = Wrist::new(inputs, Wake::new(Arc::new(|_| {})));
        {
            let mut state = wrist.shared.lock();
            state.client = Some(1);
            state.list_revision = 1;
        }
        let refused = wrist.hear("a", 0, true, Vec::new());
        assert_eq!(refused.0, "501 Not Implemented");
        #[cfg(unix)]
        {
            {
                let mut state = wrist.shared.lock();
                state.speech = "cat".into();
                state.dictation = "sed s/comic/commit/".into();
            }
            wrist.hear("a", 2, true, b"comic".to_vec());
            wrist.hear("a", 0, false, b"laita ".to_vec());
            assert_eq!(wrist.heard("a", Duration::ZERO), ok(json!({})));
            wrist.hear("a", 1, false, b"se ".to_vec());
            let heard = wrist.heard("a", Duration::from_secs(10));
            assert_eq!(heard, ok(json!({ "text": "laita se commit" })));
        }
        assert_eq!(wrist.heard("b", Duration::ZERO).0, "404 Not Found");
    }
}
