//! The app: one core window, shown by every browser that is connected.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use pytty_core::frame_types::wire::{self, Images, Sent};
use pytty_core::{
    AppUi, Appearance, Axis, CellPoint, ClipboardTarget, CloseRequestId, Event, Frame, GridSize,
    KeyAction, KeyCode, KeyEvent, LayoutRects, Mods, MouseAction, MouseButton, MouseEvent,
    MouseOutcome, Notify, PaneId, PaneRect, PasteOutcome, Rect, SELECTION_AUTOSCROLL_INTERVAL,
    SearchCase, SearchQuery, SearchStatus, SessionLifecycle, SessionSummary, SpaceId, SpawnOptions,
    SplitId, TabId, TabMoveState, WindowId, Workspace, WorkspaceEvent,
};
use serde_json::{Map, Value, json};

use crate::chat::{Agent, Chat, screen};
use crate::state;

pub type ClientId = u64;

pub enum Input {
    /// The core has events or a new picture.
    Core,
    Open(ClientId, Sender<Output>),
    Message(ClientId, Value),
    Closed(ClientId),
    /// The sessions of this computer, also those of other programs.
    Sessions(Vec<SessionSummary>),
}

pub enum Output {
    Json(Value),
    Frame(Vec<u8>),
    Pong(Vec<u8>),
}

/// Height of a pane's title bar and thickness of a collapsed pane, in CSS pixels.
const TITLE_BAR: f32 = 25.0;
/// Frames on the way to a client. More would only make its picture older.
const MAX_FRAMES: u32 = 3;
/// The titles of agents change many times a second; the page does not have to follow each.
const STATE_INTERVAL: Duration = Duration::from_millis(60);
const HELD_FRAME: Duration = Duration::from_millis(8);
const GLIDE: Duration = Duration::from_millis(16);
/// How often to look for the sessions of other programs, while a browser is connected.
const LIST_INTERVAL: Duration = Duration::from_secs(2);

/// How long the screen of an agent has to show that a message waits, after the user sent it.
const URGE: Duration = Duration::from_secs(4);
/// An agent takes a pasted text and the Enter after it one after the other.
const URGE_DELAY: Duration = Duration::from_millis(300);
const URGE_INTERVAL: Duration = Duration::from_millis(50);

/// The user wants the agent to read a waiting message at once.
struct Urge {
    from: Instant,
    until: Instant,
    /// The user pressed the button for a message that waits, so nothing to send is worth a word.
    asked: bool,
}

/// The room that a browser has for the panes.
#[derive(Clone, Copy, PartialEq)]
struct View {
    /// In CSS pixels.
    width: f32,
    height: f32,
    scale: f32,
    /// A cell in device pixels.
    cell: (u32, u32),
    /// Only the pane with the focus shows (a phone).
    one: bool,
}

struct Client {
    outputs: Sender<Output>,
    view: Option<View>,
    /// The browser has a dark appearance.
    dark: bool,
    focused: bool,
    panes: HashMap<PaneId, Sent>,
    /// The panes that changed since their last frame.
    behind: HashSet<PaneId>,
    frames: u32,
    state: Map<String, Value>,
    /// The conversation that the client shows as a chat.
    chat: Option<Chat>,
}

#[derive(Default)]
struct Picture {
    frame: Frame,
    images: Images,
}

struct App {
    ws: Workspace,
    window: WindowId,
    /// The command that starts an agent (`--agent`).
    agent: Option<String>,
    clients: BTreeMap<ClientId, Client>,
    /// The client that the user used last: the panes have its size.
    active: Option<ClientId>,
    /// The appearance that the core has from the active client.
    dark: Option<bool>,
    pictures: HashMap<PaneId, Picture>,
    layout: LayoutRects,
    title_bars: bool,
    sizes: HashMap<PaneId, GridSize>,
    /// The sessions of other programs that have had their tab, by id.
    known: HashSet<String>,
    /// The panes of such sessions with their size before: they get it back when the last browser
    /// goes, for the other program that shows them.
    guests: HashMap<PaneId, GridSize>,
    listed: Option<Instant>,
    inputs: Sender<Input>,
    /// Panes whose program holds its frame back.
    held: bool,
    glides: HashMap<PaneId, Instant>,
    autoscroll: Option<PaneId>,
    urges: HashMap<PaneId, Urge>,
    state_sent: Instant,
    state_waits: bool,
    /// The questions about a close that wait for an answer, with their number for the page.
    asked: Vec<(u64, CloseRequestId)>,
    asks: u64,
    quit: bool,
}

pub fn run(agent: Option<String>, inputs: Sender<Input>, received: &Receiver<Input>) {
    let notifier = {
        let inputs = inputs.clone();
        Arc::new(move |_: Notify| drop(inputs.send(Input::Core)))
    };
    let (mut ws, problems) = Workspace::load(None, notifier);
    for problem in problems {
        eprintln!("config: {problem}");
    }
    ws.set_shows_spaces(true);
    ws.set_shows_machines(true);
    ws.enable_local_tyttyy();
    let opened = ws.restore_on_launch().unwrap_or_else(|err| {
        eprintln!("the last session did not come back: {err}");
        Vec::new()
    });
    let window = match opened.first() {
        Some(window) => *window,
        None => ws.open_window(None).unwrap_or_else(|err| {
            eprintln!("no terminal: {err}");
            std::process::exit(1);
        }),
    };
    let mut app = App {
        ws,
        window,
        agent,
        clients: BTreeMap::new(),
        active: None,
        dark: None,
        pictures: HashMap::new(),
        layout: LayoutRects::default(),
        title_bars: false,
        sizes: HashMap::new(),
        known: HashSet::new(),
        guests: HashMap::new(),
        listed: None,
        inputs,
        held: false,
        glides: HashMap::new(),
        autoscroll: None,
        urges: HashMap::new(),
        state_sent: Instant::now(),
        state_waits: false,
        asked: Vec::new(),
        asks: 0,
        quit: false,
    };
    if let Err(err) = app.ws.finish_startup() {
        eprintln!("startup command: {err}");
    }
    while !app.quit {
        let mut next = match app.timeout() {
            Some(wait) => match received.recv_timeout(wait) {
                Ok(input) => Some(input),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            },
            None => match received.recv() {
                Ok(input) => Some(input),
                Err(_) => break,
            },
        };
        while let Some(input) = next {
            app.input(input);
            next = received.try_recv().ok();
        }
        app.turn();
    }
    if let Err(err) = app.ws.save_on_quit() {
        eprintln!("the session is not saved: {err}");
    }
}

fn pane_of(message: &Value) -> Option<PaneId> {
    message["pane"].as_u64().map(PaneId::from_raw)
}

fn text<'a>(message: &'a Value, key: &str) -> &'a str {
    message[key].as_str().unwrap_or("")
}

fn number(message: &Value, key: &str) -> f32 {
    let value = message[key].as_f64().unwrap_or(0.0) as f32;
    if value.is_finite() { value } else { 0.0 }
}

/// The bits of `Mods`: Shift 1, Ctrl 2, Alt 4, Super 8, Caps Lock 16, Num Lock 32.
fn mods(message: &Value, key: &str) -> Mods {
    Mods::from_bits_truncate(message[key].as_u64().unwrap_or(0) as u16 & 0x3f)
}

fn key_event(message: &Value) -> KeyEvent {
    KeyEvent {
        action: match text(message, "action") {
            "repeat" => KeyAction::Repeat,
            "release" => KeyAction::Release,
            _ => KeyAction::Press,
        },
        code: KeyCode::from_w3c(text(message, "code")).unwrap_or_default(),
        mods: mods(message, "mods"),
        consumed_mods: mods(message, "consumed"),
        text: message["text"].as_str().map(str::to_owned),
        unshifted: text(message, "plain").chars().next(),
        composing: false,
    }
}

fn mouse_event(message: &Value) -> MouseEvent {
    MouseEvent {
        action: match text(message, "action") {
            "press" => MouseAction::Press,
            "release" => MouseAction::Release,
            _ => MouseAction::Motion,
        },
        // `MouseEvent.button` of the browser.
        button: match message["button"].as_u64() {
            Some(0) => Some(MouseButton::Left),
            Some(1) => Some(MouseButton::Middle),
            Some(2) => Some(MouseButton::Right),
            Some(3) => Some(MouseButton::Back),
            Some(4) => Some(MouseButton::Forward),
            _ => None,
        },
        mods: mods(message, "mods"),
        x: number(message, "x"),
        y: number(message, "y"),
    }
}

fn search_status(status: &SearchStatus) -> Value {
    json!({
        "total": status.total_matches,
        "selected": status.selected,
        "complete": status.complete,
        "truncated": status.truncated,
    })
}

fn glide_ends(result: pytty_core::Result<bool>) -> bool {
    !result.unwrap_or(false)
}

impl App {
    /// How long the app can wait for the next input.
    fn timeout(&self) -> Option<Duration> {
        let state = self
            .state_waits
            .then(|| STATE_INTERVAL.saturating_sub(self.state_sent.elapsed()));
        [
            state,
            self.held.then_some(HELD_FRAME),
            (!self.glides.is_empty()).then_some(GLIDE),
            self.autoscroll.map(|_| SELECTION_AUTOSCROLL_INTERVAL),
            (!self.urges.is_empty()).then_some(URGE_INTERVAL),
            (!self.clients.is_empty()).then(|| {
                let passed = self.listed.map_or(LIST_INTERVAL, |at| at.elapsed());
                LIST_INTERVAL.saturating_sub(passed)
            }),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn input(&mut self, input: Input) {
        match input {
            Input::Core => {}
            Input::Open(id, outputs) => {
                let client = Client {
                    outputs,
                    view: None,
                    dark: true,
                    focused: false,
                    panes: HashMap::new(),
                    behind: HashSet::new(),
                    frames: 0,
                    state: Map::new(),
                    chat: None,
                };
                self.clients.insert(id, client);
            }
            Input::Closed(id) => {
                self.clients.remove(&id);
                if self.active == Some(id) {
                    self.active = self.clients.keys().next_back().copied();
                }
                if self.clients.is_empty() {
                    self.sizes.clear();
                    for (pane, size) in &self.guests {
                        if let Some(session) = self.ws.session(*pane) {
                            let _ = session.resize(*size);
                        }
                    }
                }
                self.focus_changed();
            }
            Input::Sessions(sessions) => self.show_sessions(&sessions),
            Input::Message(id, message) => {
                if self.clients.contains_key(&id) {
                    self.message(id, &message);
                }
            }
        }
    }

    /// Asks for the sessions of this computer, in a thread: the daemon can take its time.
    fn list_sessions(&mut self) {
        if self.clients.is_empty() || self.listed.is_some_and(|at| at.elapsed() < LIST_INTERVAL) {
            return;
        }
        self.listed = Some(Instant::now());
        let Some(connection) = self.ws.local_sessions() else {
            return;
        };
        let inputs = self.inputs.clone();
        std::thread::spawn(move || {
            if let Ok(sessions) = connection.sessions() {
                let _ = inputs.send(Input::Sessions(sessions));
            }
        });
    }

    /// Each session that another program started gets a tab, once.
    fn show_sessions(&mut self, sessions: &[SessionSummary]) {
        for session in sessions {
            if session.state != SessionLifecycle::Running || !self.known.insert(session.id.clone())
            {
                continue;
            }
            match self.ws.show_session(self.window, session) {
                Ok(Some(pane)) => {
                    let size = GridSize::new(session.size.cols, session.size.rows);
                    self.guests.insert(pane, size);
                }
                Ok(None) => {}
                Err(err) => eprintln!("session {}: {err}", session.id),
            }
        }
    }

    /// The conversation of the Claude Code in `pane`. The files of another machine are not here,
    /// and the number of its process can be that of another program on this computer.
    fn chat(&self, client: ClientId, pane: PaneId) -> Option<Chat> {
        if !state::is_here(&self.ws, self.window, pane) {
            return None;
        }
        let agent = Agent::named(&self.ws.agent_pane(pane)?.name)?;
        let session = self.ws.session(pane)?;
        let pid = session.foreground_process()?.pid;
        let outputs = self.clients.get(&client)?.outputs.clone();
        Some(Chat::open(pane.get(), agent, pid, outputs))
    }

    /// Gives the chats the screens of their agents.
    fn read_screens(&self) {
        for chat in self.clients.values().filter_map(|c| c.chat.as_ref()) {
            let session = self.ws.session(PaneId::from_raw(chat.pane));
            if let Some(text) = session.and_then(|session| session.text(false).ok()) {
                chat.screen(&text);
            }
        }
    }

    fn urge(&mut self, pane: PaneId, delay: Duration, asked: bool) {
        let from = Instant::now() + delay;
        let until = from + if asked { Duration::from_secs(1) } else { URGE };
        self.urges.insert(pane, Urge { from, until, asked });
    }

    /// Presses the keys that send a waiting message at once, when the screen of the agent names
    /// them. An agent that reads the message without them never does.
    fn press_send_now(&mut self) {
        let now = Instant::now();
        let ready: Vec<PaneId> = (self.urges.iter())
            .filter(|(_, urge)| now >= urge.from)
            .map(|(pane, _)| *pane)
            .collect();
        for pane in ready {
            let agent = (self.ws.agent_pane(pane)).and_then(|agent| Agent::named(&agent.name));
            let screen = (self.ws.session(pane)).and_then(|session| session.text(false).ok());
            let keys = agent
                .zip(screen)
                .and_then(|(agent, screen)| screen::send_now(agent, &screen));
            if let Some(keys) = keys {
                self.urges.remove(&pane);
                for mut key in keys {
                    for action in [KeyAction::Press, KeyAction::Release] {
                        key.action = action;
                        let result = self.ws.key(pane, &key);
                        self.check(result);
                    }
                }
            } else if self.urges.get(&pane).is_some_and(|urge| now >= urge.until)
                && self.urges.remove(&pane).is_some_and(|urge| urge.asked)
            {
                self.toast("The agent shows no message that waits");
            }
        }
    }

    fn focus_changed(&mut self) {
        let focused = self.clients.values().any(|c| c.focused);
        self.ws.set_window_focused(self.window, focused);
    }

    fn send(&self, client: ClientId, value: Value) {
        if let Some(client) = self.clients.get(&client) {
            let _ = client.outputs.send(Output::Json(value));
        }
    }

    /// To the client that the user uses: a dialog, the clipboard.
    fn send_active(&self, value: Value) {
        if let Some(active) = self.active {
            self.send(active, value);
        }
    }

    fn toast(&self, text: impl Into<String>) {
        self.send_active(json!({ "t": "toast", "text": text.into() }));
    }

    /// An error of an action is for the user; the core has no other place for it.
    fn check<T>(&self, result: pytty_core::Result<T>) -> Option<T> {
        result.map_err(|err| self.toast(err.to_string())).ok()
    }

    fn message(&mut self, client: ClientId, message: &Value) {
        let kind = text(message, "t");
        let focused = self.ws.focused_pane(self.window);
        let pane = pane_of(message).or(focused);
        let space = || message["space"].as_u64().map(SpaceId::from_raw);
        let tab = || message["tab"].as_u64().map(TabId::from_raw);
        // Input from a client makes the panes its size.
        if !matches!(kind, "ack" | "view" | "blur" | "hover" | "answer") {
            self.active = Some(client);
        }
        match kind {
            "ack" => {
                if let Some(client) = self.clients.get_mut(&client) {
                    client.frames = client.frames.saturating_sub(1);
                }
            }
            "view" => {
                let cell = |i: usize| message["cell"][i].as_u64().unwrap_or(0).clamp(1, 999) as u32;
                let view = View {
                    width: number(message, "width").clamp(1.0, 20_000.0),
                    height: number(message, "height").clamp(1.0, 20_000.0),
                    scale: number(message, "scale").clamp(0.25, 8.0),
                    cell: (cell(0), cell(1)),
                    one: message["one"] == true,
                };
                if let Some(client) = self.clients.get_mut(&client) {
                    client.view = Some(view);
                    client.dark = message["dark"] == true;
                }
                self.active.get_or_insert(client);
            }
            "focus" | "blur" => {
                if let Some(client) = self.clients.get_mut(&client) {
                    client.focused = kind == "focus";
                }
                self.focus_changed();
            }
            "key" => {
                if let Some(pane) = pane {
                    let event = key_event(message);
                    self.glides.remove(&pane);
                    if event.action == KeyAction::Release {
                        self.ws.held_key_released(event.code);
                    }
                    let result = self.ws.key(pane, &event);
                    self.check(result);
                }
            }
            "preedit" => {
                if let Some(session) = pane.and_then(|p| self.ws.session(p)) {
                    let text = text(message, "text");
                    session.set_preedit((!text.is_empty()).then_some((text, text.len())));
                }
            }
            "mouse" => self.mouse(pane, &mouse_event(message)),
            "scroll" => {
                if let Some(pane) = pane {
                    self.glides.remove(&pane);
                    self.ws.scroll_glide_stop(pane);
                    let result = self.ws.scroll(pane, f64::from(number(message, "lines")));
                    self.check(result);
                }
            }
            "glide" => {
                if let Some(pane) = pane
                    && (self.ws).scroll_glide_start(pane, f64::from(number(message, "speed")))
                {
                    self.glides.insert(pane, Instant::now());
                }
            }
            "hover" => {
                if let Some(pane) = pane {
                    let hit = self.ws.set_hover(pane, cell(message));
                    self.send(client, json!({ "t": "hover", "link": hit.is_some() }));
                }
            }
            "link" => {
                if let Some(pane) = pane {
                    self.ws.open_link(pane, cell(message));
                }
            }
            "paste" => {
                if let Some(pane) = pane {
                    let text = text(message, "text");
                    if message["sure"] == true {
                        let result = self.ws.paste_unchecked(pane, text);
                        self.check(result);
                    } else {
                        let result = self.ws.paste(pane, text);
                        if self.check(result) == Some(PasteOutcome::NeedsConfirmation) {
                            self.send(
                                client,
                                json!({ "t": "ask_paste", "pane": pane.get(), "text": text }),
                            );
                        }
                    }
                }
            }
            // The text to type for files, as when they are dropped on the window of an app.
            "files" => {
                if let Some(pane) = pane {
                    let paths = message["paths"].as_array().into_iter().flatten();
                    let paths: Vec<&str> = paths.filter_map(Value::as_str).collect();
                    let dropped = self.ws.dropped_paths(pane, paths);
                    // The space at the end lets the user type on.
                    let text = format!("{} ", dropped.text);
                    let result = self.ws.paste(pane, &text);
                    self.check(result);
                }
            }
            "chat" => {
                let open = (message["open"] == true)
                    .then(|| self.chat(client, pane?))
                    .flatten();
                if let Some(client) = self.clients.get_mut(&client) {
                    client.chat = open;
                }
            }
            "compose" => {
                if let Some(pane) = pane {
                    let submit = message["submit"] == true;
                    let result = self.ws.send_composer(pane, text(message, "text"), submit);
                    if self.check(result).is_some() && submit && message["now"] == true {
                        self.urge(pane, URGE_DELAY, false);
                    }
                }
            }
            "send_now" => {
                if let Some(pane) = pane {
                    self.urge(pane, Duration::ZERO, true);
                }
            }
            "answer" => {
                if let Some(session) = pane.and_then(|p| self.ws.session(p)) {
                    session
                        .answer_clipboard_read(ClipboardTarget::Standard, message["text"].as_str());
                }
            }
            "do" => {
                if let Some(pane) = pane {
                    let result = self.ws.perform_id(text(message, "id"), pane);
                    self.check(result);
                }
            }
            "actions" => {
                if let Some(pane) = pane {
                    let actions = state::actions(&self.ws, pane);
                    let reply = json!({ "t": "reply", "n": message["n"], "value": actions });
                    self.send(client, reply);
                }
            }
            "tab" => {
                if let Some(tab) = tab() {
                    self.ws.select_tab(self.window, tab);
                }
            }
            "go" => {
                if let Some(pane) = pane {
                    self.ws.end_sidebar_navigation();
                    self.ws.activate_pane(pane);
                }
            }
            "space" => {
                if let Some(space) = space() {
                    self.ws.end_sidebar_navigation();
                    self.ws.select_space(space);
                }
            }
            "machine" => {
                self.ws.end_sidebar_navigation();
                let machine = message["name"].as_str();
                // The core sends the event that tells the user when it does not answer.
                let _ = self.ws.select_machine(self.window, machine);
            }
            "name_space" => {
                if let Some(space) = space() {
                    let name = text(message, "name").trim();
                    let name = (!name.is_empty()).then(|| name.to_owned());
                    self.ws.rename_space(space, name);
                }
            }
            "name_tab" => {
                if let Some(tab) = tab() {
                    let name = text(message, "name").trim();
                    let name = (!name.is_empty()).then(|| name.to_owned());
                    self.ws.set_tab_title(tab, name);
                }
            }
            "move_space" => {
                if let (Some(space), Some(index)) = (space(), message["index"].as_u64()) {
                    self.ws.move_space_to(space, index as usize);
                }
            }
            "close_space" => {
                if let Some(pane) = space().and_then(|space| self.ws.space_pane(space)) {
                    let result = self.ws.perform_id("close_space", pane);
                    self.check(result);
                }
            }
            "move_tab" => {
                let target = message["target"].as_u64().map(TabId::from_raw);
                if let (Some(tab), Some(target)) = (tab(), target) {
                    self.ws.reorder_tab_to_tab(tab, target);
                }
            }
            "tab_to_space" => {
                if let (Some(tab), Some(space)) = (tab(), space())
                    && !self.ws.move_tab_to_space(tab, space)
                    && let Some(reason) = self.ws.move_tab_to_space_unavailable(tab, space)
                {
                    self.toast(reason.to_string());
                }
            }
            "tab_to_machine" => self.tab_to_machine(client, tab(), message),
            "ratio" => {
                if let Some(split) = message["split"].as_u64() {
                    self.ws
                        .set_split_ratio(SplitId::from_raw(split), number(message, "ratio"));
                }
            }
            "sidebar" => {
                let width = number(message, "width") as u32;
                self.ws.set_sidebar_width(self.window, width);
            }
            "palette" | "activity" => {
                let query = text(message, "query");
                let items = if kind == "palette" {
                    self.ws.palette_items(query)
                } else {
                    self.ws.activity_items(query)
                };
                let items: Vec<Value> = items.iter().map(state::palette_item).collect();
                let reply = json!({ "t": "reply", "n": message["n"], "value": items });
                self.send(client, reply);
            }
            "run" => {
                if let Err(err) = self.ws.run_palette_item(text(message, "id")) {
                    self.toast(err.to_string());
                }
            }
            "find" => {
                if let Some(pane) = pane {
                    let query = SearchQuery {
                        pattern: text(message, "query").to_owned(),
                        regex: message["regex"] == true,
                        case: if message["case"] == true {
                            SearchCase::Sensitive
                        } else {
                            SearchCase::Smart
                        },
                    };
                    let value = match self.ws.search_query(pane, &query) {
                        Ok(status) => search_status(&status),
                        Err(err) => json!({ "error": err.to_string() }),
                    };
                    self.send(
                        client,
                        json!({ "t": "found", "pane": pane.get(), "status": value }),
                    );
                }
            }
            "confirm" => {
                let id = message["id"].as_u64();
                let id = self.asked.iter().position(|asked| Some(asked.0) == id);
                if let Some(index) = id {
                    let (_, request) = self.asked.remove(index);
                    self.ws.confirm_close(request, message["yes"] == true);
                }
            }
            "new_agent" => self.new_agent(pane),
            "option" => {
                let result =
                    state::set_option(&mut self.ws, text(message, "key"), &message["value"]);
                if let Err(err) = result {
                    self.toast(err);
                }
            }
            "options" => {
                let options = state::options(&self.ws, text(message, "query"));
                let reply = json!({ "t": "reply", "n": message["n"], "value": options });
                self.send(client, reply);
            }
            "overlay" => {
                let groups = state::shortcuts(&self.ws);
                let reply = json!({ "t": "reply", "n": message["n"], "value": groups });
                self.send(client, reply);
            }
            _ => log::warn!("unknown message {kind:?}"),
        }
    }

    /// A tab with the agent of `--agent`, on the machine and in the directory of `pane`. The
    /// shell stays after it.
    fn new_agent(&mut self, pane: Option<PaneId>) {
        let (Some(pane), Some(command)) = (pane, &self.agent) else {
            return;
        };
        let shell = "${SHELL:-/bin/sh}";
        let script = format!("{shell} -ilc \"$0\"; exec {shell} -il");
        let spawn = SpawnOptions {
            command: Some(vec!["/bin/sh".into(), "-c".into(), script, command.clone()]),
            // A command with no host starts on this computer.
            host: state::machine_of(&self.ws, self.window, pane),
            ..SpawnOptions::default()
        };
        let result = self.ws.new_tab(pane, None, &spawn);
        if let Some(Some(opened)) = self.check(result) {
            self.ws.activate_pane(opened.pane);
        }
    }

    fn mouse(&mut self, pane: Option<PaneId>, event: &MouseEvent) {
        let Some(pane) = pane else { return };
        self.glides.remove(&pane);
        if event.action == MouseAction::Release {
            self.autoscroll = None;
        }
        if event.action == MouseAction::Press {
            self.ws.end_key_sequence();
            self.ws.focus_pane(pane);
        }
        let result = self.ws.mouse(pane, event);
        if self.check(result) == Some(MouseOutcome::Selection)
            && self.ws.selection_autoscrolling(pane)
        {
            self.autoscroll = Some(pane);
        }
    }

    fn tab_to_machine(&mut self, client: ClientId, tab: Option<TabId>, message: &Value) {
        let Some(tab) = tab else { return };
        let machine = message["name"].as_str();
        let window = self.window;
        if let Some(reason) = (self.ws).move_tab_to_machine_unavailable(tab, window, machine) {
            self.toast(reason.to_string());
        } else if message["sure"] != true
            && let Some(question) = self.ws.move_tab_to_machine_question(tab, machine)
        {
            let ask = json!({
                "t": "ask_move", "tab": tab.get(), "name": machine, "question": question,
            });
            self.send(client, ask);
        } else {
            self.ws.move_tab_to_machine(tab, window, machine, None);
        }
    }

    /// One turn after inputs: events, sizes, frames and the state of the page.
    fn turn(&mut self) {
        loop {
            let events = self.ws.poll_events();
            if events.is_empty() {
                break;
            }
            for event in events {
                self.event(event);
            }
        }
        if self.quit {
            return;
        }
        self.list_sessions();
        self.tick();
        self.read_screens();
        self.press_send_now();
        self.lay_out();
        self.fill();
        self.send_frames();
        self.send_state();
    }

    fn tick(&mut self) {
        let ws = &self.ws;
        self.glides.retain(|pane, last| {
            let now = Instant::now();
            let step = now - std::mem::replace(last, now);
            !glide_ends(ws.scroll_glide_tick(*pane, step))
        });
        if let Some(pane) = self.autoscroll
            && glide_ends(self.ws.selection_autoscroll_tick(pane))
        {
            self.autoscroll = None;
        }
    }

    fn event(&mut self, event: WorkspaceEvent) {
        match event {
            // A page has one window: what the core opens in another one shows here.
            WorkspaceEvent::WindowOpened(window) if window != self.window => {
                let tabs: Vec<TabId> = self
                    .ws
                    .snapshot(window)
                    .map(|w| w.tabs.iter().map(|tab| tab.id).collect())
                    .unwrap_or_default();
                for tab in tabs {
                    self.ws.move_tab_to(tab, Some(self.window), usize::MAX);
                }
            }
            WorkspaceEvent::WindowClosed(window) if window == self.window => {
                // The last tab ended. A server without a window has no use: open a new one.
                match self.ws.open_window(None) {
                    Ok(window) => self.window = window,
                    Err(err) => {
                        eprintln!("no terminal: {err}");
                        self.quit = true;
                    }
                }
            }
            WorkspaceEvent::Pane { pane, event } => self.pane_event(pane, event),
            WorkspaceEvent::CopyToClipboard { text, target } => self.copy(&text, target),
            WorkspaceEvent::PasteRequested { pane, .. }
            | WorkspaceEvent::PasteEscapedRequested { pane } => {
                self.send_active(json!({ "t": "paste", "pane": pane.get() }));
            }
            WorkspaceEvent::ShowFind { pane } => {
                self.send_active(json!({ "t": "show_find", "pane": pane.get() }));
            }
            WorkspaceEvent::SearchUpdated { pane, status } => self.send_active(
                json!({ "t": "found", "pane": pane.get(), "status": search_status(&status) }),
            ),
            WorkspaceEvent::ToggleComposer { pane } => {
                self.send_active(json!({ "t": "composer", "pane": pane.get() }));
            }
            WorkspaceEvent::MachineUnreachable { machine, .. } => {
                self.toast(format!("{machine} does not answer"));
            }
            WorkspaceEvent::TabMove {
                title,
                machine,
                state,
                ..
            } => {
                let value = match state {
                    TabMoveState::Started => {
                        json!({ "t": "toast", "text": format!("Moving “{title}” to {machine}…"),
                                "stays": true })
                    }
                    TabMoveState::Done { space } => {
                        json!({ "t": "toast", "text": format!("“{title}” is on {machine}"),
                                "space": space.get() })
                    }
                    TabMoveState::Failed(reason) => json!({
                        "t": "alert", "title": format!("“{title}” did not move"), "text": reason,
                    }),
                };
                self.send_active(value);
            }
            WorkspaceEvent::ToggleFullscreen(_) => self.send_active(json!({ "t": "fullscreen" })),
            WorkspaceEvent::ConfigFailed(problem) => self.toast(problem.to_string()),
            WorkspaceEvent::Quit => self.quit = true,
            WorkspaceEvent::Ui { ui, .. } => self.ui(ui),
            _ => {}
        }
    }

    fn copy(&self, text: &str, target: ClipboardTarget) {
        // A browser has no primary selection.
        if target == ClipboardTarget::Standard {
            self.send_active(json!({ "t": "copy", "text": text }));
        }
    }

    fn ui(&mut self, ui: AppUi) {
        let value = match ui {
            AppUi::Preferences | AppUi::Shortcuts => json!({ "t": "ui", "ui": "preferences" }),
            AppUi::ShortcutsOverlay => json!({ "t": "ui", "ui": "shortcuts" }),
            AppUi::CommandPalette => json!({ "t": "ui", "ui": "palette" }),
            AppUi::Activity => json!({ "t": "ui", "ui": "activity" }),
            AppUi::RenameSpace(space) => {
                json!({ "t": "ui", "ui": "rename_space", "space": space.get() })
            }
            AppUi::ConfirmClose(request) => {
                let Some(prompt) = self.ws.close_prompt(request) else {
                    return;
                };
                self.asks += 1;
                self.asked.push((self.asks, request));
                json!({
                    "t": "ask_close", "id": self.asks, "heading": prompt.heading,
                    "body": prompt.body, "confirm": prompt.confirm,
                })
            }
            _ => {
                self.toast("This part of pytty is not in the web version");
                return;
            }
        };
        self.send_active(value);
    }

    fn pane_event(&mut self, pane: PaneId, event: Event) {
        match event {
            Event::Bell if !self.ws.pane_in_view(pane) => {
                let title = self.ws.pane_title(pane);
                self.notify(pane, "Bell", &title);
            }
            Event::Notification { title, body } => {
                if self.ws.config().notifications.desktop {
                    self.notify(pane, &title, &body);
                }
            }
            Event::OpenUrl(url) => self.send_active(json!({ "t": "open", "url": url })),
            Event::ClipboardWrite { target, text } => self.copy(&text, target),
            Event::ClipboardReadRequest { confirm, .. } => self.send_active(json!({
                "t": "read_clipboard", "pane": pane.get(), "confirm": confirm,
            })),
            Event::ProgramFailed { program, error } => {
                self.toast(format!("{program} did not start: {error}"));
            }
            Event::OpenFile { path, .. } | Event::ShowInFileManager { path, .. } => {
                self.toast(format!("{} is on the server", path.display()));
            }
            _ => {}
        }
    }

    fn notify(&self, pane: PaneId, title: &str, body: &str) {
        let value = json!({ "t": "notify", "pane": pane.get(), "title": title, "body": body });
        for client in self.clients.keys() {
            self.send(*client, value.clone());
        }
    }

    fn view(&self) -> Option<View> {
        self.clients.get(&self.active?)?.view
    }

    /// Gives the panes on screen their places and sizes.
    fn lay_out(&mut self) {
        let Some(view) = self.view() else { return };
        let dark = self
            .active
            .and_then(|id| self.clients.get(&id))
            .is_none_or(|c| c.dark);
        if self.dark != Some(dark) {
            self.dark = Some(dark);
            (self.ws).set_appearance(if dark {
                Appearance::Dark
            } else {
                Appearance::Light
            });
        }
        let Some(window) = self.ws.snapshot(self.window) else {
            return;
        };
        let Some(tab) = window.tabs.get(window.active_tab) else {
            return;
        };
        let area = Rect::new(0.0, 0.0, view.width, view.height);
        self.title_bars = tab.title_bars && !view.one;
        self.layout = if view.one {
            // The panes on both sides are ready too: a swipe shows them at once.
            let row: Vec<PaneId> = state::row(&self.ws, self.window)
                .into_iter()
                .map(|place| place.pane)
                .collect();
            let here = row.iter().position(|pane| *pane == tab.focused);
            let near = here.map_or(&[][..], |i| &row[i.saturating_sub(1)..row.len().min(i + 2)]);
            let mut panes = vec![tab.focused];
            panes.extend(near.iter().filter(|pane| **pane != tab.focused));
            let panes = panes.into_iter().map(|pane| PaneRect {
                pane,
                rect: area,
                collapsed: None,
            });
            LayoutRects {
                panes: panes.collect(),
                dividers: Vec::new(),
            }
        } else {
            self.ws
                .layout_rects(tab.id, area, 1.0, TITLE_BAR)
                .unwrap_or_default()
        };
        let padding = (f32::from(self.ws.config().window.padding) * view.scale).round() as u32;
        for place in &mut self.layout.panes {
            // Whole pixels, so that the text of a pane stays sharp.
            let snap = |v: f32| (v * view.scale).round() / view.scale;
            let (x, y) = (snap(place.rect.x), snap(place.rect.y));
            place.rect = Rect::new(
                x,
                y,
                snap(place.rect.x + place.rect.width) - x,
                snap(place.rect.y + place.rect.height) - y,
            );
            if place.collapsed.is_some() {
                continue;
            }
            let bar = if self.title_bars { TITLE_BAR } else { 0.0 };
            let cells = |length: f32, cell: u32| {
                let room = (length * view.scale).round() as u32;
                (room.saturating_sub(2 * padding) / cell).clamp(1, u32::from(u16::MAX)) as u16
            };
            let size = GridSize {
                cols: cells(place.rect.width, view.cell.0),
                rows: cells(place.rect.height - bar, view.cell.1),
                cell_width: view.cell.0,
                cell_height: view.cell.1,
                padding_x: padding,
                padding_y: padding,
            };
            if self.sizes.get(&place.pane) != Some(&size)
                && let Some(session) = self.ws.session(place.pane)
                && session.resize(size).is_ok()
            {
                self.sizes.insert(place.pane, size);
            }
        }
    }

    /// Reads the new contents of the panes on screen.
    fn fill(&mut self) {
        self.held = false;
        if self.clients.is_empty() {
            return;
        }
        for place in self.layout.panes.iter().filter(|p| p.collapsed.is_none()) {
            let Some(session) = self.ws.session(place.pane) else {
                continue;
            };
            let picture = self.pictures.entry(place.pane).or_default();
            if session.needs_render() || picture.frame.rows.is_empty() {
                let changed = session.fill_frame(&mut picture.frame).unwrap_or(false);
                self.held |= session.needs_render();
                if changed {
                    picture.images.update(&picture.frame);
                    for client in self.clients.values_mut() {
                        client.behind.insert(place.pane);
                    }
                }
            }
            for client in self.clients.values_mut() {
                if !client.panes.contains_key(&place.pane) {
                    client.behind.insert(place.pane);
                }
            }
        }
        let ws = &self.ws;
        self.pictures.retain(|pane, _| ws.session(*pane).is_some());
        self.sizes.retain(|pane, _| ws.session(*pane).is_some());
        self.guests.retain(|pane, _| ws.session(*pane).is_some());
        for client in self.clients.values_mut() {
            client.panes.retain(|pane, _| ws.session(*pane).is_some());
            client.behind.retain(|pane| ws.session(*pane).is_some());
        }
    }

    fn send_frames(&mut self) {
        for client in self.clients.values_mut() {
            for place in &self.layout.panes {
                let pane = place.pane;
                if place.collapsed.is_some()
                    || client.frames >= MAX_FRAMES
                    || !client.behind.remove(&pane)
                {
                    continue;
                }
                let Some(picture) = self.pictures.get(&pane) else {
                    continue;
                };
                let mut out = pane.get().to_le_bytes().to_vec();
                let sent = client.panes.entry(pane).or_default();
                wire::encode(&picture.frame, &picture.images, sent, &mut out);
                client.frames += 1;
                let _ = client.outputs.send(Output::Frame(out));
            }
        }
    }

    fn send_state(&mut self) {
        let new_client = self.clients.values().any(|c| c.state.is_empty());
        if !new_client && self.state_sent.elapsed() < STATE_INTERVAL {
            self.state_waits = true;
            return;
        }
        self.state_waits = false;
        self.state_sent = Instant::now();
        if self.clients.is_empty() {
            return;
        }
        let mut state = state::window(&self.ws, self.window);
        state.insert("layout".into(), self.layout_json());
        state.insert("new_agent".into(), json!(self.agent.is_some()));
        for (id, client) in &mut self.clients {
            let mut changes = Map::new();
            let active = json!(self.active == Some(*id));
            for (key, value) in state.iter().chain([(&"active".to_owned(), &active)]) {
                if client.state.get(key) != Some(value) {
                    changes.insert(key.clone(), value.clone());
                    client.state.insert(key.clone(), value.clone());
                }
            }
            if !changes.is_empty() {
                let value = json!({ "t": "state", "state": changes });
                let _ = client.outputs.send(Output::Json(value));
            }
        }
    }

    fn layout_json(&self) -> Value {
        let axis = |axis: Axis| match axis {
            Axis::Horizontal => "x",
            Axis::Vertical => "y",
        };
        let view = self.view();
        let one = view.is_some_and(|v| v.one);
        let place = |r: Rect| json!([r.x, r.y, r.width, r.height]);
        let panes: Vec<Value> = self
            .layout
            .panes
            .iter()
            .map(|p| {
                let picture = self.pictures.get(&p.pane).filter(|_| one);
                let mut pane = state::pane(&self.ws, p.pane, picture.map(|p| &p.frame));
                pane["rect"] = place(p.rect);
                pane["strip"] = json!(p.collapsed.map(axis));
                pane
            })
            .collect();
        let dividers: Vec<Value> = self
            .layout
            .dividers
            .iter()
            .map(|d| {
                json!({
                    "split": d.split.get(), "axis": axis(d.axis), "rect": place(d.rect),
                    "whole": place(d.split_rect), "drag": d.draggable,
                })
            })
            .collect();
        json!({
            "panes": panes, "dividers": dividers, "bars": self.title_bars,
            "size": view.map(|v| [v.width, v.height]), "one": one,
        })
    }
}

fn cell(message: &Value) -> Option<CellPoint> {
    Some(CellPoint {
        col: u16::try_from(message["col"].as_u64()?).ok()?,
        row: u16::try_from(message["row"].as_u64()?).ok()?,
    })
}
