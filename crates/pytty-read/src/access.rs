//! What an agent in a koppi asks the user for (`docs/read.md`), with or without the view of its
//! conversation: a terminal shows the same questions.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::Source;

/// How long one question to the machine waits for news.
const WAIT: Duration = Duration::from_secs(15);
/// The time between two looks for a koppi.
const PAUSE: Duration = Duration::from_secs(3);
/// The same without a view that the user looks at. Most agents never get into a koppi later.
const LONGEST_PAUSE: Duration = Duration::from_secs(30);
/// The time between two answers of a koppi.
const SHORT_PAUSE: Duration = Duration::from_millis(175);

/// One question of an agent, as the user reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub number: u64,
    kind: String,
    what: String,
}

impl Question {
    fn of(value: &Value) -> Option<Self> {
        Some(Self {
            number: value["number"].as_u64()?,
            kind: value["kind"].as_str()?.to_owned(),
            what: value["what"].as_str()?.to_owned(),
        })
    }

    /// What a yes gives, for a text such as "Connect to example.org".
    pub fn does(&self) -> &str {
        match self.kind.as_str() {
            "net" => "Connect to",
            "repo" => "Read and push the GitHub repository",
            "pass" => "Read the password",
            "token" => "Use an access token of",
            "file" => "Read the file",
            "mail" => "Read the mail of",
            "web" => "Use the browser profile",
            "run" => "Run a command outside of the koppi",
            "do" => "Do this for you",
            other => other,
        }
    }

    /// The command and the reason, which are the words of the agent: `why -- command`.
    fn command(&self) -> Option<(&str, &str)> {
        let (why, command) = self.what.split_once(" -- ")?;
        let (why, command) = (why.trim(), command.trim());
        (self.kind == "run" && !why.is_empty() && !command.is_empty()).then_some((why, command))
    }

    /// The address, name or command. A command has each of its steps on its own line.
    pub fn what(&self) -> String {
        match self.command() {
            Some((_, command)) => steps(command),
            None if self.kind == "run" => steps(&self.what),
            None => self.what.clone(),
        }
    }

    /// Why the agent wants to run a command, in its own words.
    pub fn why(&self) -> Option<&str> {
        self.command().map(|(why, _)| why)
    }

    pub fn is_command(&self) -> bool {
        self.kind == "run"
    }

    /// Whether the project can have this for good. A command is asked each time.
    pub fn can_stay(&self) -> bool {
        !matches!(self.kind.as_str(), "run" | "do")
    }

    /// How long a yes counts that is not for good.
    pub fn lasts(&self) -> &'static str {
        match self.kind.as_str() {
            "net" | "repo" => "Until the agent ends",
            _ => "This time",
        }
    }

    /// The request that answers it ([`Access::change`]).
    pub fn answer(&self, yes: bool, always: bool) -> Value {
        json!({ "do": "answer", "number": self.number, "yes": yes, "always": always })
    }
}

/// Each step of a command on a line of its own. A `;` in quotes ends nothing.
fn steps(line: &str) -> String {
    let mut out = String::new();
    let (mut quote, mut escaped) = (None, false);
    let mut letters = line.chars().peekable();
    while let Some(c) = letters.next() {
        out.push(c);
        match (quote, c) {
            _ if escaped => escaped = false,
            (None | Some('"'), '\\') => escaped = true,
            (Some(open), _) if open == c => quote = None,
            (None, '"' | '\'') => quote = Some(c),
            (None, ';') if letters.next_if_eq(&' ').is_some() => out.push('\n'),
            _ => {}
        }
    }
    out
}

/// The questions in a state of [`Access`].
pub fn questions(state: Option<&Value>) -> Vec<Question> {
    let all = state.and_then(|state| state["questions"].as_array());
    all.into_iter().flatten().filter_map(Question::of).collect()
}

/// Gives each question the words for the page.
fn explain(state: &mut Value) {
    let all = state["questions"].as_array_mut();
    for value in all.into_iter().flatten() {
        if let Some(question) = Question::of(value) {
            value["does"] = question.does().into();
            value["shows"] = question.what().into();
            value["why"] = question.why().into();
            value["command"] = question.is_command().into();
            value["lasts"] = question.lasts().into();
            value["stays"] = question.can_stay().into();
        }
    }
}

/// `None`: the agent is in no koppi.
fn ask(source: &dyn Source, request: &Value, wait: Duration) -> io::Result<Option<Value>> {
    let answer = source.control(&request.to_string(), wait)?;
    if answer.is_empty() {
        return Ok(None);
    }
    let answer: Value = serde_json::from_str(&answer)?;
    Ok(answer.is_object().then_some(answer))
}

/// Answers a question, gives a right or ends the koppi: `message` of the page. The result is
/// why it did not work. It waits for the machine.
pub(crate) fn change(source: &dyn Source, message: &Value) -> Option<String> {
    let mut request = json!({});
    for key in ["do", "number", "yes", "always", "right", "what"] {
        if let Some(value) = message.get(key) {
            request[key] = value.clone();
        }
    }
    match ask(source, &request, Duration::ZERO) {
        Ok(None) => Some("The koppi has ended.".to_owned()),
        Ok(Some(answer)) => answer["error"].as_str().map(str::to_owned),
        Err(err) => Some(err.to_string()),
    }
}

/// Whether a message of the page may go to the koppi. Its state is only for [`follow`].
pub(crate) fn is_change(message: &Value) -> bool {
    matches!(message["do"].as_str(), Some("answer" | "give" | "kill"))
}

/// Gives each new state of the koppi to `send` until `ended`; `None`: there is none.
/// `patient`: it looks less often for a koppi when there was none for some time.
pub(crate) fn follow(
    source: &dyn Source,
    ended: &AtomicBool,
    patient: bool,
    send: impl Fn(Option<Value>),
) {
    let ended = || ended.load(Ordering::Relaxed);
    let mut known = Value::Null;
    let mut pause = PAUSE;
    while !ended() {
        let wait = if known.is_null() {
            Duration::ZERO
        } else {
            WAIT
        };
        let request = json!({ "do": "state", "known": known, "wait": wait.as_millis() as u64 });
        let state = match ask(source, &request, wait) {
            Ok(state) => state.filter(|state| state["is"].is_string()),
            Err(err) => {
                ::log::debug!("the koppi of an agent: {err}");
                // Each question that shows can be old then.
                None
            }
        };
        let is = state.as_ref().map_or(Value::Null, |s| s["is"].clone());
        if is != known {
            let mut state = state;
            if let Some(state) = &mut state {
                explain(state);
                state.as_object_mut().map(|state| state.remove("is"));
            }
            send(state);
            known = is;
            pause = PAUSE;
        }
        // An agent can go into a koppi later.
        let time = if known.is_null() { pause } else { SHORT_PAUSE };
        if known.is_null() && patient {
            pause = (pause * 2).min(LONGEST_PAUSE);
        }
        let until = Instant::now() + time;
        while !ended() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50).min(time));
        }
    }
}

/// Follows the koppi of the agent in a session until it is dropped.
pub struct Access {
    source: Arc<dyn Source>,
    ended: Arc<AtomicBool>,
}

impl Drop for Access {
    fn drop(&mut self) {
        self.ended.store(true, Ordering::Relaxed);
    }
}

impl Access {
    /// `send` gets each new state on another thread; `None`: the agent is in no koppi.
    pub fn open(source: Box<dyn Source>, send: impl Fn(Option<Value>) + Send + 'static) -> Self {
        let source: Arc<dyn Source> = source.into();
        let ended = Arc::new(AtomicBool::new(false));
        let (from, end) = (source.clone(), ended.clone());
        std::thread::spawn(move || follow(&*from, &end, true, send));
        Self { source, ended }
    }

    /// Sends the answer of the user. `done` gets on another thread why it did not work.
    pub fn change(&self, request: Value, done: impl FnOnce(Option<String>) + Send + 'static) {
        let source = self.source.clone();
        std::thread::spawn(move || done(change(&*source, &request)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(kind: &str, what: &str) -> Question {
        Question::of(&json!({ "number": 1, "kind": kind, "what": what })).unwrap()
    }

    #[test]
    fn a_command_shows_its_reason_and_each_step() {
        let run = question("run", "install it -- set -e; echo 'a; b' \\; c; ls -- x");
        assert_eq!(run.why(), Some("install it"));
        assert_eq!(run.what(), "set -e;\necho 'a; b' \\; c;\nls -- x");
        assert!(run.is_command() && !run.can_stay());
        // Without a reason, all of it is the command.
        let bare = question("run", "a; b");
        assert_eq!((bare.why(), bare.what().as_str()), (None, "a;\nb"));
    }

    #[test]
    fn only_a_command_is_split() {
        let file = question("file", "/home/me/a -- b; c");
        assert_eq!(
            (file.why(), file.what().as_str()),
            (None, "/home/me/a -- b; c")
        );
        assert!(file.can_stay());
    }

    #[test]
    fn a_state_without_questions_has_none() {
        assert!(questions(None).is_empty());
        assert!(questions(Some(&json!({ "questions": [{ "number": "x" }] }))).is_empty());
        let state = json!({ "questions": [{ "number": 2, "kind": "net", "what": "a.b" }] });
        let all = questions(Some(&state));
        assert_eq!(
            (all[0].does(), all[0].what().as_str()),
            ("Connect to", "a.b")
        );
        assert_eq!(
            all[0].answer(true, false),
            json!({ "do": "answer", "number": 2, "yes": true, "always": false })
        );
    }
}
