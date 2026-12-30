//! The conversation of a coding agent as items to read, for a view next to its terminal. The
//! agent writes the conversation to a log while it works; the machine that it runs on says which
//! file that is ([`TyttyyConnection::agent_log`]). When that is not sure, the view gets the text
//! of the terminal, and the user learns why.
//!
//! A [`Reader`] sends JSON messages for `apps/web/page/read.js`, and has no window and no web
//! server, so each frontend can have the view (see `docs/read.md`).

mod items;
mod log;
mod screen;

use std::collections::VecDeque;
use std::io::{self, Read as _};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use pytty_pty::tyttyy::{AgentLog, LogCertainty, TyttyyConnection};
use serde_json::{Value, json};

use crate::log::{Log, Older};
use crate::screen::Question;
pub use crate::screen::{SendKey, SendKeyCode, send_now};

/// How long one question to the machine waits for news.
const WAIT: Duration = Duration::from_secs(15);
/// The same while the screen can change the answer.
const SHORT_WAIT: Duration = Duration::from_millis(700);
/// The time between two looks for a box.
const BOX_PAUSE: Duration = Duration::from_secs(3);
/// The machine does not answer. Without a connection a question fails at once and costs nothing,
/// so what is new shows soon after the connection is back.
const AWAY_PAUSE: Duration = Duration::from_millis(500);
/// How long a read that broke in the middle waits for the connection, to go on from there.
const AGAIN: Duration = Duration::from_secs(20);
/// The longest wait for the agent to take one key.
const KEY_WAIT: Duration = Duration::from_secs(3);
/// How long a streamed reply stays visible after work ends while waiting for the log flush.
const STREAM_HOLD: Duration = Duration::from_millis(1500);

/// An agent whose conversations can be read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Agent {
    #[default]
    Claude,
    Codex,
    Antigravity,
}

impl Agent {
    pub fn named(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "claude" | "claude code" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            "agy" | "antigravity" => Some(Self::Antigravity),
            _ => None,
        }
    }
}

/// Where the log of a session comes from.
pub trait Source: Send + Sync {
    /// The log now; waits until it is not `known` any more, for `wait` at most.
    fn log(&self, hint: &str, known: &AgentLog, wait: Duration) -> io::Result<AgentLog>;
    /// Up to `len` bytes of the `file` of the last [`Self::log`].
    fn read(&self, file: &str, from: u64, len: u64) -> io::Result<Vec<u8>>;
    /// A line for the program that keeps the agent in a box, and its answer, which can come
    /// `wait` later. Empty: there is no box.
    fn control(&self, _text: &str, _wait: Duration) -> io::Result<String> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// A session of `tyttyy`, on this machine or on another one.
pub struct Session {
    pub connection: Arc<TyttyyConnection>,
    pub id: String,
}

impl Source for Session {
    fn log(&self, hint: &str, known: &AgentLog, wait: Duration) -> io::Result<AgentLog> {
        let log = self.connection.agent_log(&self.id, hint, known, wait);
        self.checked(log)
    }

    fn read(&self, file: &str, from: u64, len: u64) -> io::Result<Vec<u8>> {
        let mut data = Vec::new();
        loop {
            let had = data.len();
            let Err(err) = self.read_on(file, from, len, &mut data) else {
                return Ok(data);
            };
            // What came is not lost. It goes on only while each attempt brings something.
            let goes_on = data.len() > had && self.connection.wait_connected(AGAIN) && {
                // A new connection knows only the logs that it told of.
                let log =
                    (self.connection).agent_log(&self.id, "", &AgentLog::default(), Duration::ZERO);
                log.is_ok_and(|log| log.file == file)
            };
            if !goes_on {
                return Err(err);
            }
        }
    }

    fn control(&self, text: &str, wait: Duration) -> io::Result<String> {
        self.connection.control(&self.id, text, wait)
    }
}

impl Session {
    /// Reads what `data` does not have yet of the `len` bytes at `from`.
    fn read_on(&self, file: &str, from: u64, len: u64, data: &mut Vec<u8>) -> io::Result<()> {
        let has = data.len() as u64;
        if has >= len {
            return Ok(());
        }
        let stream = (self.connection).read_log(&self.id, file, from + has, len - has);
        let stream = self.checked(stream)?;
        stream.set_read_timeout(Some(Duration::from_secs(20)));
        let read = stream.take(len - has).read_to_end(data);
        self.checked(read).map(|_| ())
    }

    /// An answer that does not come can be the first sign of a dead connection.
    fn checked<T>(&self, result: io::Result<T>) -> io::Result<T> {
        if matches!(&result, Err(err) if err.kind() == io::ErrorKind::TimedOut) {
            self.connection.check_soon();
        }
        result
    }
}

/// A key for the terminal of the agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Enter,
}

/// What the user chose, on its way to the agent. Each key waits until the screen shows what the
/// one before it did, so an answer never goes to another question.
struct Answer {
    question: Question,
    to: usize,
    /// The mark goes there, and the user writes the rest.
    writes: bool,
    /// The place of the mark when the last key went out.
    pressed: Option<usize>,
    since: Instant,
}

#[derive(Default)]
struct Screen {
    text: String,
    stream_tail: Option<String>,
    log_tail: screen::StreamContext,
    stream_hold_until: Option<Instant>,
    columns: usize,
    blocked: bool,
    working: bool,
    status: Value,
    shown_text: String,
    answer: Option<Answer>,
}

type Sink = Box<dyn Fn(Value) + Send + Sync>;

struct Shared {
    pane: u64,
    agent: Agent,
    source: Box<dyn Source>,
    send: Sink,
    ended: AtomicBool,
    screen: Mutex<Screen>,
    /// The page shows the text of the terminal.
    text: AtomicBool,
    /// A live streaming reply is currently being emitted from the terminal screen.
    streaming: AtomicBool,
    /// What Claude Code says of itself.
    waits: AtomicBool,
    /// The part of the log before the one that the page has.
    older: Mutex<Option<Older>>,
    /// The page asks for it.
    asked: Mutex<VecDeque<()>>,
    changed: Condvar,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sends the conversation of the agent in a session until it is dropped.
pub struct Reader(Arc<Shared>);

impl Drop for Reader {
    fn drop(&mut self) {
        self.0.ended.store(true, Ordering::Relaxed);
        self.0.changed.notify_all();
    }
}

impl Reader {
    /// `send` gets the messages, on other threads too. `source`: `None` for a terminal that is
    /// not in `tyttyy`.
    pub fn open(
        pane: u64,
        agent: Agent,
        source: Option<Box<dyn Source>>,
        send: impl Fn(Value) + Send + Sync + 'static,
    ) -> Self {
        let has_source = source.is_some();
        let shared = Arc::new(Shared {
            pane,
            agent,
            source: source.unwrap_or_else(|| Box::new(Nothing)),
            send: Box::new(send),
            ended: AtomicBool::new(false),
            screen: Mutex::default(),
            text: AtomicBool::new(false),
            streaming: AtomicBool::new(false),
            waits: AtomicBool::new(false),
            older: Mutex::default(),
            asked: Mutex::default(),
            changed: Condvar::new(),
        });
        if has_source {
            let follow = shared.clone();
            std::thread::spawn(move || follow.follow());
            let older = shared.clone();
            std::thread::spawn(move || older.send_older());
            let boxed = shared.clone();
            std::thread::spawn(move || boxed.follow_box());
        } else {
            shared.show_text("old");
        }
        Self(shared)
    }

    /// The page shows the text of the terminal: [`Self::screen`] needs all of it then.
    pub fn wants_text(&self) -> bool {
        self.0.text.load(Ordering::Relaxed)
    }

    /// A live streaming reply is currently shown from the terminal screen.
    pub fn is_streaming(&self) -> bool {
        self.0.streaming.load(Ordering::Relaxed)
    }

    /// The text of the terminal changed. `text` is what shows, `all` also what was before it,
    /// for [`Self::wants_text`] or live streaming tail while working. `blocked`: the agent says
    /// that it waits for the user. `working`: the agent reports that it is currently working. The
    /// answer is a key that the terminal gets now.
    pub fn screen(
        &self,
        text: &str,
        all: Option<&str>,
        columns: usize,
        blocked: bool,
        working: bool,
    ) -> Option<Key> {
        let wants_text = self.wants_text();
        let stream_tail = (!wants_text).then_some(all).flatten();
        let mut screen = lock(&self.0.screen);
        let same = !screen.status.is_null()
            && screen.text == text
            && screen.stream_tail.as_deref() == stream_tail
            && screen.columns == columns
            && screen.blocked == blocked
            && screen.working == working;
        let key = if same && screen.answer.is_none() {
            None
        } else {
            if !same {
                text.clone_into(&mut screen.text);
                screen.stream_tail = stream_tail.map(str::to_owned);
                screen.columns = columns;
                screen.blocked = blocked;
                screen.working = working;
            }
            let question = screen::question(text, columns);
            let key = step(&mut screen.answer, question.as_ref());
            if !same {
                self.0.send_status(&mut screen, question.as_ref());
            }
            key
        };
        if let Some(all) = all.filter(|_| wants_text) {
            let text = screen::reflow(last_part(all), columns);
            if text != screen.shown_text {
                (self.0.send)(json!({ "t": "read_text", "pane": self.0.pane, "text": text }));
                screen.shown_text = text;
            }
        }
        key
    }

    /// The user chose an answer of the question that the page shows. `texts` are all its answers:
    /// when the terminal has another question now, nothing happens.
    pub fn answer(&self, texts: &[&str], to: usize) -> Option<Key> {
        let mut screen = lock(&self.0.screen);
        let question = screen::question(&screen.text, screen.columns)?;
        let same = question
            .choices
            .iter()
            .map(|c| c.text.as_str())
            .eq(texts.iter().copied());
        if !same || to >= texts.len() {
            return None;
        }
        let writes = question.json()["choices"][to]["writes"] == true;
        screen.answer = Some(Answer {
            question: question.clone(),
            to,
            writes,
            pressed: None,
            since: Instant::now(),
        });
        step(&mut screen.answer, Some(&question))
    }

    /// The keys that make the agent read queued messages at once, as its screen names them.
    pub fn send_now(&self) -> Option<Vec<SendKey>> {
        let screen = lock(&self.0.screen);
        screen::send_now(self.0.agent, &screen.text)
    }

    /// The user answers a question of the box, gives it a right or ends it: `message` of the page.
    pub fn change_box(&self, message: &Value) {
        let mut request = json!({});
        for key in ["do", "number", "yes", "always", "right", "what"] {
            if let Some(value) = message.get(key) {
                request[key] = value.clone();
            }
        }
        // The state is only for `follow_box`.
        if !matches!(request["do"].as_str(), Some("answer" | "give" | "kill")) {
            return;
        }
        let shared = self.0.clone();
        std::thread::spawn(move || {
            let problem = match shared.ask_box(&request, Duration::ZERO) {
                Ok(None) => Some("The koppi has ended.".to_owned()),
                Ok(Some(answer)) => answer["error"].as_str().map(str::to_owned),
                Err(err) => Some(err.to_string()),
            };
            (shared.send)(json!({
                "t": "read_box_done", "pane": shared.pane, "problem": problem,
            }));
        });
    }

    /// The page wants what was before the messages that it has.
    pub fn older(&self) {
        let mut asked = lock(&self.0.asked);
        if asked.is_empty() {
            asked.push_back(());
        }
        self.0.changed.notify_all();
    }
}

/// The next key for an answer, when the last one did its work.
fn step(answer: &mut Option<Answer>, question: Option<&Question>) -> Option<Key> {
    let now = answer.as_mut()?;
    let late = now.since.elapsed() > KEY_WAIT;
    let same = question.filter(|question| question.same(&now.question) && !late);
    let Some(question) = same else {
        *answer = None;
        return None;
    };
    if now.pressed == Some(question.marked) {
        return None;
    }
    if question.marked == now.to {
        let writes = now.writes;
        *answer = None;
        return (!writes).then_some(Key::Enter);
    }
    now.pressed = Some(question.marked);
    now.since = Instant::now();
    Some(if question.marked < now.to {
        Key::Down
    } else {
        Key::Up
    })
}

/// The end of a long text, from the start of a line.
fn last_part(text: &str) -> &str {
    const MOST: usize = 200_000;
    let Some(from) = text.len().checked_sub(MOST) else {
        return text;
    };
    let rest = (from..text.len()).find(|at| text.is_char_boundary(*at));
    let rest = rest.map_or("", |at| &text[at..]);
    rest.split_once('\n').map_or(rest, |(_, rest)| rest)
}

struct Nothing;

impl Source for Nothing {
    fn log(&self, _: &str, _: &AgentLog, _: Duration) -> io::Result<AgentLog> {
        Err(io::ErrorKind::Unsupported.into())
    }

    fn read(&self, _: &str, _: u64, _: u64) -> io::Result<Vec<u8>> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

impl Shared {
    fn ended(&self) -> bool {
        self.ended.load(Ordering::Relaxed)
    }

    /// Waits, but not after the end.
    fn rest(&self, time: Duration) {
        let until = Instant::now() + time;
        while !self.ended() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn send_status(&self, screen: &mut Screen, question: Option<&Question>) {
        let text = &screen.text;
        let waits = screen.blocked || self.waits.load(Ordering::Relaxed);
        let work = screen::work(self.agent, text).or_else(|| {
            (screen.working && !waits && question.is_none())
                .then(|| ("Working…".to_owned(), String::new()))
        });
        // The status line of Codex has what is left of its limits; its log has what is used.
        let limits = match self.agent {
            Agent::Codex => Vec::new(),
            Agent::Claude | Agent::Antigravity => screen::limits(text),
        };
        // The user never answers blind: whatever this does not understand shows as it is.
        let unclear = waits || (work.is_none() && !screen::has_prompt(self.agent, text));
        let tail =
            (question.is_none() && unclear && !text.trim().is_empty()).then(|| screen::tail(text));
        let now = Instant::now();
        let allow_stream = screen.log_tail.active
            && question.is_none()
            && !waits
            && (work.is_some() || screen.stream_hold_until.is_some_and(|until| now < until));
        let source = screen.stream_tail.as_deref().unwrap_or(text);
        let stream = allow_stream
            .then(|| screen::stream(self.agent, source, screen.columns, &screen.log_tail))
            .flatten();
        if work.is_some() && stream.is_some() {
            screen.stream_hold_until = Some(now + STREAM_HOLD);
        } else if stream.is_none() {
            screen.stream_hold_until = None;
        }
        self.streaming.store(stream.is_some(), Ordering::Relaxed);
        let status = json!({
            "t": "read_status", "pane": self.pane, "limits": limits, "tail": tail, "waits": waits,
            "question": question.map(Question::json),
            "work": work.map(|(text, about)| json!({ "text": text, "about": about })),
            "stream": stream,
        });
        if screen.status != status {
            (self.send)(status.clone());
            screen.status = status;
        }
    }

    /// The page shows the text of the terminal, and says why.
    fn show_text(&self, why: &str) {
        self.text.store(true, Ordering::Relaxed);
        self.streaming.store(false, Ordering::Relaxed);
        *lock(&self.older) = None;
        let mut screen = lock(&self.screen);
        screen.shown_text.clear();
        screen.log_tail = screen::StreamContext::default();
        screen.stream_hold_until = None;
        screen.stream_tail = None;
        drop(screen);
        (self.send)(json!({
            "t": "read", "pane": self.pane, "state": why, "fresh": true, "items": [], "more": false,
        }));
    }

    fn show(&self, state: &str, items: Vec<Value>, fresh: bool, more: bool) {
        self.text.store(false, Ordering::Relaxed);
        {
            let mut screen = lock(&self.screen);
            if fresh {
                screen.log_tail = screen::StreamContext {
                    active: true,
                    ..Default::default()
                };
                screen.stream_hold_until = None;
            } else {
                screen.log_tail.active = true;
            }
            for item in &items {
                match item["is"].as_str() {
                    Some("me") => {
                        let text = item["text"].as_str().unwrap_or("");
                        screen.log_tail.last_me = Some(screen::squash(text));
                        screen.log_tail.agent_after_me = false;
                        screen.stream_hold_until = None;
                    }
                    Some("agent") => {
                        let text = item["text"].as_str().unwrap_or("");
                        if screen.log_tail.recent_agents.len() >= 8 {
                            screen.log_tail.recent_agents.pop_front();
                        }
                        screen
                            .log_tail
                            .recent_agents
                            .push_back((screen::squash(text), screen::squash_markdown(text)));
                        screen.log_tail.agent_after_me = true;
                        screen.stream_hold_until = None;
                    }
                    Some("note") => {
                        screen.stream_hold_until = None;
                    }
                    _ => {}
                }
            }
        }
        (self.send)(json!({
            "t": "read", "pane": self.pane, "state": state, "fresh": fresh, "items": items,
            "more": more,
        }));
        let mut screen = lock(&self.screen);
        let question = screen::question(&screen.text, screen.columns);
        self.send_status(&mut screen, question.as_ref());
    }

    /// The page keeps what the user sent while the machine does not answer.
    fn tell_away(&self, was: &mut bool, away: bool) {
        if *was != away {
            *was = away;
            (self.send)(json!({ "t": "read_link", "pane": self.pane, "away": away }));
        }
    }

    /// The screen shows a text of the conversation.
    fn is_on_screen(&self, items: &[Value]) -> bool {
        let screen = screen::squash(&lock(&self.screen).text);
        let said = items
            .iter()
            .rev()
            .filter(|i| i["is"] == "me" || i["is"] == "agent");
        said.take(4).any(|item| {
            let text = screen::squash(item["text"].as_str().unwrap_or(""));
            let chars: Vec<char> = text.chars().collect();
            let part = |chars: &[char]| chars.iter().collect::<String>();
            chars.len() >= 8
                && (screen.contains(&part(&chars[..chars.len().min(30)]))
                    || screen.contains(&part(&chars[chars.len().saturating_sub(30)..])))
        })
    }

    fn follow(&self) {
        let mut known = AgentLog::default();
        let mut log = Log::new(self.agent);
        // What the page shows now.
        let mut shows = "";
        let mut first = true;
        let mut away = false;
        while !self.ended() {
            let hint = match self.agent {
                Agent::Codex => screen::codex_conversation(&lock(&self.screen).text),
                Agent::Claude | Agent::Antigravity => None,
            };
            let wait = match (first, shows, self.agent) {
                (true, ..) => Duration::ZERO,
                (_, "log", Agent::Claude | Agent::Antigravity) => WAIT,
                _ => SHORT_WAIT,
            };
            first = false;
            let now = match self.source.log(&hint.unwrap_or_default(), &known, wait) {
                Ok(now) => {
                    self.tell_away(&mut away, false);
                    now
                }
                Err(err) => {
                    // What the page has stays while the machine is away.
                    let old = err.kind() == io::ErrorKind::Unsupported;
                    if shows.is_empty() || (old && shows != "old") {
                        shows = if old { "old" } else { "offline" };
                        self.show_text(shows);
                    }
                    self.tell_away(&mut away, !old);
                    ::log::debug!("the log of an agent: {err}");
                    self.rest(if old { BOX_PAUSE } else { AWAY_PAUSE });
                    continue;
                }
            };
            if self.waits.swap(now.status == "waiting", Ordering::Relaxed)
                != (now.status == "waiting")
            {
                let mut screen = lock(&self.screen);
                let question = screen::question(&screen.text, screen.columns);
                self.send_status(&mut screen, question.as_ref());
            }
            // `None`: the same as before.
            let state = match now.certainty {
                LogCertainty::Sure | LogCertainty::Likely => None,
                LogCertainty::Empty => Some("empty"),
                LogCertainty::NoAgent => Some("none"),
                LogCertainty::Unknown => Some("unknown"),
            };
            known = now;
            if let Some(state) = state {
                log = Log::new(self.agent);
                if shows != state {
                    match state {
                        "empty" => self.show(state, Vec::new(), true, false),
                        _ => self.show_text(state),
                    }
                    shows = state;
                } else {
                    // `NoAgent` and others have no news to wait for.
                    self.rest(Duration::from_millis(200));
                }
                continue;
            }
            let news = log.news(&*self.source, &known);
            // The machine only tells what is not `known`, and this is not read yet.
            if news.is_ok() && log.is_behind(&known) {
                known.size = 0;
            }
            match news {
                Ok(Some(news)) => {
                    if news.fresh
                        && known.certainty == LogCertainty::Likely
                        && !self.is_on_screen(&news.items)
                    {
                        log = Log::new(self.agent);
                        if shows != "unknown" {
                            shows = "unknown";
                            self.show_text(shows);
                        }
                        self.rest(SHORT_WAIT);
                        continue;
                    }
                    let more = news.older.is_some();
                    if news.fresh {
                        *lock(&self.older) = news.older;
                    }
                    self.show("log", news.items, news.fresh || shows != "log", more);
                    shows = "log";
                }
                Ok(None) => {}
                // It is another file already, or the machine is away.
                Err(err) => {
                    ::log::debug!("the log of an agent: {err}");
                    known = AgentLog::default();
                    self.rest(Duration::from_millis(300));
                }
            }
        }
    }

    /// `None`: the agent is in no box.
    fn ask_box(&self, request: &Value, wait: Duration) -> io::Result<Option<Value>> {
        let answer = self.source.control(&request.to_string(), wait)?;
        if answer.is_empty() {
            return Ok(None);
        }
        let answer: Value = serde_json::from_str(&answer)?;
        Ok(answer.is_object().then_some(answer))
    }

    /// Sends what the box of the agent asks and may do.
    fn follow_box(&self) {
        let mut known = Value::Null;
        while !self.ended() {
            let wait = if known.is_null() {
                Duration::ZERO
            } else {
                WAIT
            };
            let request = json!({ "do": "state", "known": known, "wait": wait.as_millis() as u64 });
            let state = match self.ask_box(&request, wait) {
                Ok(state) => state.filter(|state| state["is"].is_string()),
                Err(err) => {
                    ::log::debug!("the box of an agent: {err}");
                    // Each question of the page can be old then.
                    None
                }
            };
            let is = state.as_ref().map_or(Value::Null, |s| s["is"].clone());
            if is != known {
                let mut state = state;
                if let Some(state) = state.as_mut().and_then(Value::as_object_mut) {
                    state.remove("is");
                }
                (self.send)(json!({ "t": "read_box", "pane": self.pane, "box": state }));
                known = is;
            }
            // An agent can go into a box later.
            self.rest(if known.is_null() {
                BOX_PAUSE
            } else {
                SHORT_WAIT / 4
            });
        }
    }

    fn send_older(&self) {
        loop {
            let mut asked = lock(&self.asked);
            while asked.pop_front().is_none() {
                if self.ended() {
                    return;
                }
                asked = (self.changed.wait(asked)).unwrap_or_else(PoisonError::into_inner);
            }
            drop(asked);
            let Some(older) = lock(&self.older).clone() else {
                continue;
            };
            let Ok((items, before)) = older.read(&*self.source, self.agent) else {
                // The page asks again.
                (self.send)(json!({
                    "t": "read_older", "pane": self.pane, "items": [], "more": true, "failed": true,
                }));
                continue;
            };
            let mut now = lock(&self.older);
            // The page got another conversation meanwhile.
            if now.as_ref() != Some(&older) {
                continue;
            }
            let more = before.is_some();
            *now = before;
            drop(now);
            (self.send)(json!({
                "t": "read_older", "pane": self.pane, "items": items, "more": more,
            }));
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod cache_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn screen_skips_duplicate_status_when_unchanged() {
        let sent = Arc::new(AtomicUsize::new(0));
        let sent_cb = sent.clone();
        let reader = Reader::open(1, Agent::Claude, None, move |v| {
            if v["t"] == "read_status" {
                sent_cb.fetch_add(1, Ordering::Relaxed);
            }
        });
        assert_eq!(reader.screen("hello", None, 80, false, false), None);
        assert_eq!(sent.load(Ordering::Relaxed), 1);
        // Repeating the identical screen skips resending/recomputing status.
        assert_eq!(reader.screen("hello", None, 80, false, false), None);
        assert_eq!(sent.load(Ordering::Relaxed), 1);
        // Changing blocked triggers status recomputation.
        assert_eq!(reader.screen("hello", None, 80, true, false), None);
        assert_eq!(sent.load(Ordering::Relaxed), 2);
        // Changing working triggers status recomputation.
        assert_eq!(reader.screen("hello", None, 80, false, true), None);
        assert_eq!(sent.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn screen_keeps_working_status_without_spinner_row() {
        let (tx, rx) = std::sync::mpsc::channel();
        let reader = Reader::open(2, Agent::Claude, None, move |v| {
            let _ = tx.send(v);
        });
        assert_eq!(reader.screen("plain output", None, 80, false, true), None);
        let status = rx
            .try_iter()
            .find(|v| v["t"] == "read_status")
            .expect("read_status");
        assert_eq!(status["work"]["text"], "Working…");
        assert_eq!(status["work"]["about"], "");
    }
}
