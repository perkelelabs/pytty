use super::*;
use std::sync::mpsc::{Receiver, channel};

/// A machine whose answers the test sets.
#[derive(Default)]
struct Fake {
    now: Mutex<(AgentLog, String, bool)>,
    boxed: Mutex<String>,
    asked: Mutex<Vec<Value>>,
}

impl Fake {
    fn set(&self, certainty: LogCertainty, file: &str, text: &str) {
        let log = AgentLog {
            certainty,
            file: file.to_owned(),
            size: text.len() as u64,
            ..AgentLog::default()
        };
        *lock(&self.now) = (log, text.to_owned(), false);
    }
}

impl Source for Arc<Fake> {
    fn log(&self, _: &str, known: &AgentLog, wait: Duration) -> io::Result<AgentLog> {
        let until = Instant::now() + wait;
        loop {
            let (log, _, away) = &*lock(&self.now);
            if *away {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if log != known || Instant::now() >= until {
                return Ok(log.clone());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn read(&self, _: &str, from: u64, len: u64) -> io::Result<Vec<u8>> {
        let now = lock(&self.now);
        let data = now.1.as_bytes();
        let from = data.len().min(from as usize);
        Ok(data[from..data.len().min(from + len as usize)].to_vec())
    }

    fn control(&self, text: &str, _: Duration) -> io::Result<String> {
        let request: Value = serde_json::from_str(text)?;
        if request["do"] == "state" {
            return Ok(lock(&self.boxed).clone());
        }
        lock(&self.asked).push(request);
        Ok(r#"{"error":"no such address"}"#.into())
    }
}

fn open(agent: Agent, fake: &Arc<Fake>) -> (Reader, Receiver<Value>) {
    let (tx, rx) = channel();
    let source: Box<dyn Source> = Box::new(fake.clone());
    let reader = Reader::open(3, agent, Some(source), move |value| {
        let _ = tx.send(value);
    });
    (reader, rx)
}

/// The next message of the log: its state and texts.
fn next(rx: &Receiver<Value>) -> (String, Vec<String>, bool) {
    loop {
        let value = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        if value["t"] == "read" {
            let items = value["items"].as_array().unwrap();
            let texts = items.iter().map(|i| i["text"].as_str().unwrap().to_owned());
            let state = value["state"].as_str().unwrap().to_owned();
            return (state, texts.collect(), value["fresh"] == true);
        }
    }
}

#[test]
fn it_goes_on_where_it_was_when_the_machine_is_back() {
    let fake = Arc::new(Fake::default());
    let mut text = line("one");
    fake.set(LogCertainty::Sure, "a", &text);
    let (_reader, rx) = open(Agent::Claude, &fake);
    assert_eq!(next(&rx), ("log".into(), vec!["one".into()], true));
    let link = |away: bool| loop {
        let value = rx.recv_timeout(Duration::from_secs(20)).unwrap();
        assert_ne!(value["t"], "read", "the page keeps what it has");
        if value["t"] == "read_link" {
            assert_eq!(value["away"], away);
            return;
        }
    };
    lock(&fake.now).2 = true;
    link(true);
    // Much more than one step.
    let many: Vec<String> = (0..3000).map(|n| format!("message {n}")).collect();
    text.extend(many.iter().map(|text| line(text)));
    fake.set(LogCertainty::Sure, "a", &text);
    link(false);
    let mut got = Vec::new();
    let started = Instant::now();
    while got.len() < many.len() {
        let (state, texts, fresh) = next(&rx);
        assert_eq!((state.as_str(), fresh), ("log", false));
        got.extend(texts);
    }
    assert_eq!(got, many);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "no wait between the steps"
    );
}

fn line(text: &str) -> String {
    format!("{{\"type\":\"user\",\"message\":{{\"content\":\"{text}\"}}}}\n")
}

fn codex(text: &str) -> String {
    let item = json!({ "type": "AgentMessage", "content": [{ "text": text }] });
    let payload = json!({ "type": "item_completed", "item": item });
    json!({ "type": "event_msg", "payload": payload }).to_string() + "\n"
}

#[test]
fn the_view_goes_with_the_conversation_of_the_process() {
    let fake = Arc::new(Fake::default());
    fake.set(LogCertainty::Empty, "", "");
    let (reader, rx) = open(Agent::Claude, &fake);
    let is = |state: &str, texts: &[&str], fresh| {
        let texts: Vec<String> = texts.iter().map(|&text| text.to_owned()).collect();
        (state.to_owned(), texts, fresh)
    };
    assert_eq!(next(&rx), is("empty", &[], true));
    fake.set(LogCertainty::Sure, "a", &line("one"));
    assert_eq!(next(&rx), is("log", &["one"], true));
    fake.set(LogCertainty::Sure, "a", &(line("one") + &line("two")));
    assert_eq!(next(&rx), is("log", &["two"], false));
    fake.set(LogCertainty::Sure, "b", &line("after clear"));
    assert_eq!(next(&rx), is("log", &["after clear"], true));
    fake.set(LogCertainty::Unknown, "", "");
    assert_eq!(next(&rx), is("unknown", &[], true));
    assert!(reader.wants_text());
    fake.set(LogCertainty::Sure, "b", &line("again"));
    assert_eq!(next(&rx), is("log", &["again"], true));
    assert!(!reader.wants_text());
}

#[test]
fn a_likely_log_must_be_on_the_screen() {
    let fake = Arc::new(Fake::default());
    fake.set(
        LogCertainty::Likely,
        "a",
        &codex("The tomatoes need **two litres** each morning."),
    );
    let (reader, rx) = open(Agent::Codex, &fake);
    assert_eq!(next(&rx).0, "unknown");
    reader.screen("• Something else\n\n› Ask", None, 40, false, false);
    std::thread::sleep(Duration::from_millis(900));
    let read = rx.try_iter().find(|value| value["t"] == "read");
    assert_eq!(read, None);
    let shown = "• The tomatoes need two\n  litres each morning.\n\n› Ask";
    reader.screen(shown, None, 40, false, false);
    assert_eq!(next(&rx).0, "log");
}

#[test]
fn an_answer_goes_one_key_at_a_time_and_only_to_its_question() {
    let (tx, rx) = channel();
    let reader = Reader::open(3, Agent::Claude, None, move |value| {
        let _ = tx.send(value);
    });
    let ask = |marked: usize| {
        let row = |i: usize, text: &str| {
            let mark = if i == marked { "❯" } else { " " };
            format!(" {mark} {i}. {text}\n")
        };
        "Go on?\n".to_owned() + &row(1, "Yes") + &row(2, "Always") + &row(3, "No")
    };
    let screen = |text: &str| reader.screen(text, None, 80, false, false);
    let texts = ["Yes", "Always", "No"];
    assert_eq!(screen(&ask(1)), None);
    assert_eq!(reader.answer(&["Yes", "No"], 1), None, "another question");
    assert_eq!(reader.answer(&texts, 2), Some(Key::Down));
    assert_eq!(screen(&ask(1)), None, "the key is on its way");
    assert_eq!(screen(&ask(2)), Some(Key::Down));
    assert_eq!(screen(&ask(3)), Some(Key::Enter));
    assert_eq!(screen(&ask(3)), None);
    assert_eq!(reader.answer(&texts, 0), Some(Key::Up));
    assert_eq!(screen("Another thing"), None);
    assert_eq!(screen(&ask(2)), None, "it ended with its question");
    assert_eq!(reader.answer(&texts, 1), Some(Key::Enter));

    // What the page cannot understand shows as it is.
    screen("Press any key to go on");
    let last = rx.try_iter().filter(|v| v["t"] == "read_status").last();
    let last = last.unwrap();
    assert_eq!(last["tail"], "Press any key to go on");
    assert_eq!(last["question"], Value::Null);
}

#[test]
fn the_page_gets_the_state_of_the_box_and_answers_it() {
    let fake = Arc::new(Fake::default());
    let state = json!({ "is": "1", "project": "shop", "questions": [], "rights": [] });
    *lock(&fake.boxed) = state.to_string();
    let (reader, rx) = open(Agent::Claude, &fake);
    let next = |t: &str| {
        loop {
            let value = rx.recv_timeout(Duration::from_secs(10)).unwrap();
            if value["t"] == t {
                return value;
            }
        }
    };
    let first = next("read_box");
    assert_eq!(first["box"]["project"], "shop");
    assert!(first["box"].get("is").is_none());
    reader.change_box(&json!({ "do": "state" }));
    reader.change_box(&json!({
        "do": "answer", "number": 7, "yes": true, "always": false, "pane": 3, "t": "read_box",
    }));
    assert_eq!(next("read_box_done")["problem"], "no such address");
    let asked = json!({ "do": "answer", "number": 7, "yes": true, "always": false });
    assert_eq!(*lock(&fake.asked), [asked]);
    lock(&fake.boxed).clear();
    assert!(next("read_box")["box"].is_null());
}

#[test]
fn agent_named_is_case_insensitive_and_accepts_display_names() {
    assert_eq!(Agent::named("claude"), Some(Agent::Claude));
    assert_eq!(Agent::named("CLAUDE"), Some(Agent::Claude));
    assert_eq!(Agent::named("Claude Code"), Some(Agent::Claude));
    assert_eq!(Agent::named(" codex "), Some(Agent::Codex));
    assert_eq!(Agent::named("agy"), Some(Agent::Antigravity));
    assert_eq!(Agent::named("Antigravity"), Some(Agent::Antigravity));
    assert_eq!(Agent::named("zsh"), None);
}

fn claude_assistant(text: &str) -> String {
    json!({
        "type": "assistant",
        "message": { "content": [{ "type": "text", "text": text }] }
    })
    .to_string()
        + "\n"
}

fn next_status(rx: &Receiver<Value>) -> Value {
    loop {
        let value = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        if value["t"] == "read_status" {
            return value;
        }
    }
}

#[test]
fn live_stream_emits_updates_and_clears_when_log_commits() {
    let fake = Arc::new(Fake::default());
    let prompt = "Tell me about streaming";
    fake.set(LogCertainty::Sure, "s1", &line(prompt));
    let (reader, rx) = open(Agent::Claude, &fake);
    assert_eq!(next(&rx).0, "log");
    // Wait for the follow thread's initial read_status before pushing the first screen.
    let _initial = next_status(&rx);

    let screen1 = concat!(
        "❯ Tell me about streaming\n",
        "\n",
        "● Streaming starts immediately as\n",
        "\n",
        "✻ Writing… (1s)\n",
        "────────\n",
        "❯ \n",
        "────────\n",
    );
    reader.screen(screen1, None, 80, false, true);
    let st1 = next_status(&rx);
    assert_eq!(st1["stream"], "Streaming starts immediately as");
    assert!(reader.is_streaming());

    let reply = "Streaming starts immediately as tokens arrive on the screen.";
    let screen2 = format!(
        "❯ Tell me about streaming\n\n● {reply}\n\n✻ Writing… (2s)\n────────\n❯ \n────────\n"
    );
    reader.screen(&screen2, None, 80, false, true);
    let st2 = next_status(&rx);
    assert_eq!(st2["stream"], reply);
    assert!(reader.is_streaming());

    fake.set(
        LogCertainty::Sure,
        "s1",
        &(line(prompt) + &claude_assistant(reply)),
    );
    assert_eq!(next(&rx), ("log".to_owned(), vec![reply.to_owned()], false));
    let st3 = next_status(&rx);
    assert!(st3["stream"].is_null(), "got stream: {}", st3["stream"]);
    assert!(!reader.is_streaming());
}
