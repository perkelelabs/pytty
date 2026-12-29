//! The browsers: what each one shows, and what its user does. All of it runs on the thread of the
//! workspace, a turn at a time.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pytty_core::frame_types::wire::{self, Images, Sent};
use pytty_core::{
    AgentPaneState, AppUi, Appearance, Axis, CellPoint, ClipboardTarget, CloseRequestId, Event,
    Frame, FrameReader, GridSize, KeyAction, KeyCode, KeyEvent, LayoutRects, Mods, MouseAction,
    MouseButton, MouseEvent, MouseOutcome, PaneId, PaneRect, PasteOutcome, Rect,
    SELECTION_AUTOSCROLL_INTERVAL, Scroll, SearchCase, SearchQuery, SearchStatus, SpaceId,
    SpawnOptions, SplitId, TabId, TabMoveState, WindowId, Workspace, WorkspaceEvent,
};
use pytty_read::{Agent, Key, Reader, SendKey, SendKeyCode, Session, Source};
use serde_json::{Map, Value, json};

use crate::access::Machines;
use crate::dictation;
use crate::state;
use crate::wake::Wake;

pub type ClientId = u64;

/// The [`App::server`] and the pane that a page had before.
pub type Place = (String, u64);

pub enum Input {
    /// The last one: the browser has a dark appearance.
    Open(ClientId, Sender<Output>, Option<Place>, bool),
    /// The watches that ask over HTTP ([`crate::wrist`]).
    Wrist(ClientId, Sender<Output>),
    Message(ClientId, Value),
    Closed(ClientId),
}

pub enum Output {
    Json(Value),
    Frame(Vec<u8>),
    Pong(Vec<u8>),
    End,
}

/// Height of a pane's title bar and thickness of a collapsed pane, in CSS pixels.
const TITLE_BAR: f32 = 25.0;
/// Frames on the way to a client. More would only make its picture older.
const MAX_FRAMES: u32 = 3;
/// The titles of agents change many times a second; the page does not have to follow each.
const STATE_INTERVAL: Duration = Duration::from_millis(60);
/// The least time between two pictures of the panes. The first one after a pause comes at once.
const FRAME_INTERVAL: Duration = Duration::from_millis(8);
const GLIDE: Duration = Duration::from_millis(16);
/// How long the screen of an agent has to show that a message waits, after the user sent it.
const URGE: Duration = Duration::from_secs(4);
/// An agent takes a pasted text and the Enter after it one after the other.
const URGE_DELAY: Duration = Duration::from_millis(300);
const URGE_INTERVAL: Duration = Duration::from_millis(50);
/// How often the text of a terminal is read for a watch.
const WRIST_INTERVAL: Duration = Duration::from_millis(400);

/// The user wants the agent to read a waiting message at once.
struct Urge {
    client: ClientId,
    from: Instant,
    until: Instant,
    /// The user pressed the button for a message that waits, so nothing to send is worth a word.
    asked: bool,
}

/// The room that a browser has for the panes.
#[derive(Clone, Copy, PartialEq)]
struct Room {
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
    /// Its view of the workspace: its own space, tab, focus and zoom.
    view: WindowId,
    room: Option<Room>,
    /// The browser has a dark appearance.
    dark: bool,
    /// It shows no panes, so it never gives them a size or the workspace an appearance.
    wrist: bool,
    focused: bool,
    layout: LayoutRects,
    title_bars: bool,
    sizes: HashMap<PaneId, GridSize>,
    panes: HashMap<PaneId, Sent>,
    /// The panes that changed since their last frame.
    behind: HashSet<PaneId>,
    frames: u32,
    state: Map<String, Value>,
    /// The conversations that the client reads in the place of their terminals.
    readers: HashMap<PaneId, Reader>,
}

impl Client {
    fn new(outputs: Sender<Output>, view: WindowId, dark: bool, wrist: bool) -> Self {
        Self {
            outputs,
            view,
            room: None,
            dark,
            wrist,
            focused: false,
            layout: LayoutRects::default(),
            title_bars: false,
            sizes: HashMap::new(),
            panes: HashMap::new(),
            behind: HashSet::new(),
            frames: 0,
            state: Map::new(),
            readers: HashMap::new(),
        }
    }

    fn shows(&self) -> impl Iterator<Item = PaneId> {
        let panes = self.layout.panes.iter();
        panes.filter(|p| p.collapsed.is_none()).map(|p| p.pane)
    }

    fn send(&self, value: Value) {
        let _ = self.outputs.send(Output::Json(value));
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.outputs.send(Output::End);
    }
}

#[derive(Default)]
struct Picture {
    frame: Frame,
    reader: FrameReader,
    images: Images,
}

pub struct App {
    received: Receiver<Input>,
    wake: Arc<Wake>,
    machines: Arc<Machines>,
    /// The colours follow the browser: the workspace has no window that the user sees.
    headless: bool,
    /// Not the same after a new start, which gives the panes other numbers.
    server: String,
    clients: BTreeMap<ClientId, Client>,
    /// The client that the user used last.
    active: Option<ClientId>,
    /// The appearance that the core has from a browser.
    dark: Option<bool>,
    /// The panes that a client shows.
    pictures: HashMap<PaneId, Picture>,
    drawn: Instant,
    glides: HashMap<PaneId, Instant>,
    autoscroll: Option<PaneId>,
    urges: HashMap<PaneId, Urge>,
    state_sent: Instant,
    wrist_read: Instant,
    /// The questions about a close that wait for an answer, with their number for the page.
    asked: Vec<(u64, CloseRequestId)>,
    asks: u64,
    /// Events that are for the frontend.
    events: Vec<WorkspaceEvent>,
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

fn press_send_keys(ws: &mut Workspace, pane: PaneId, keys: &[SendKey]) -> pytty_core::Result<()> {
    for key in keys {
        let mut mods = Mods::empty();
        if key.ctrl {
            mods |= Mods::CTRL;
        }
        if key.alt {
            mods |= Mods::ALT;
        }
        if key.shift {
            mods |= Mods::SHIFT;
        }
        let (code, text, unshifted) = match key.code {
            SendKeyCode::Enter => (KeyCode::Enter, None, None),
            SendKeyCode::Escape => (KeyCode::Escape, None, None),
            SendKeyCode::Tab => (KeyCode::Tab, None, None),
            SendKeyCode::Letter(ch) => {
                let Some(code) = KeyCode::from_w3c(&format!("Key{}", ch.to_ascii_uppercase()))
                else {
                    continue;
                };
                (code, Some(ch.to_string()), Some(ch))
            }
        };
        for action in [KeyAction::Press, KeyAction::Release] {
            let event = KeyEvent {
                action,
                code,
                mods,
                text: text.clone(),
                unshifted,
                ..KeyEvent::default()
            };
            ws.key(pane, &event)?;
        }
    }
    Ok(())
}

fn press(ws: &mut Workspace, pane: PaneId, key: Key) {
    let code = match key {
        Key::Up => KeyCode::ArrowUp,
        Key::Down => KeyCode::ArrowDown,
        Key::Enter => KeyCode::Enter,
    };
    for action in [KeyAction::Press, KeyAction::Release] {
        let event = KeyEvent {
            action,
            code,
            ..KeyEvent::default()
        };
        if let Err(err) = ws.key(pane, &event) {
            log::warn!("the answer to an agent: {err}");
        }
    }
}

fn glide_ends(result: pytty_core::Result<bool>) -> bool {
    !result.unwrap_or(false)
}

impl App {
    pub fn new(
        received: Receiver<Input>,
        wake: Arc<Wake>,
        machines: Arc<Machines>,
        headless: bool,
    ) -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        Self {
            received,
            wake,
            machines,
            headless,
            server: format!("{:x}", now.unwrap_or_default().as_nanos()),
            clients: BTreeMap::new(),
            active: None,
            dark: None,
            pictures: HashMap::new(),
            drawn: Instant::now(),
            glides: HashMap::new(),
            autoscroll: None,
            urges: HashMap::new(),
            state_sent: Instant::now(),
            wrist_read: Instant::now(),
            asked: Vec::new(),
            asks: 0,
            events: Vec::new(),
        }
    }

    /// One turn: what the browsers sent, the events, and what the browsers get. The answer is the
    /// events for the frontend.
    pub fn poll(&mut self, ws: &mut Workspace) -> Vec<WorkspaceEvent> {
        self.wake.came();
        while let Ok(input) = self.received.try_recv() {
            self.input(ws, input);
        }
        self.take_events(ws, None);
        if !self.clients.is_empty() {
            self.tick(ws);
            self.show(ws);
        }
        std::mem::take(&mut self.events)
    }

    /// The page goes: the views close, and the panes have one reader again.
    pub fn end(&mut self, ws: &mut Workspace) {
        for client in std::mem::take(&mut self.clients).into_values() {
            ws.close_view(client.view);
        }
        self.forget_pictures(ws);
    }

    fn input(&mut self, ws: &mut Workspace, input: Input) {
        match input {
            Input::Open(id, outputs, place, dark) => match ws.open_view() {
                Ok(view) => {
                    if let Some((_, pane)) = place.filter(|(server, _)| *server == self.server) {
                        let pane = PaneId::from_raw(pane);
                        if ws.session(pane).is_some() {
                            ws.use_view(view);
                            ws.activate_pane(pane);
                        }
                    }
                    self.clients
                        .insert(id, Client::new(outputs, view, dark, false));
                    self.active.get_or_insert(id);
                }
                Err(err) => {
                    log::warn!("web page: no terminal: {err}");
                    let text = format!("No terminal: {err}");
                    let _ = outputs.send(Output::Json(json!({ "t": "toast", "text": text })));
                    let _ = outputs.send(Output::End);
                }
            },
            Input::Wrist(id, outputs) => match ws.open_view() {
                Ok(view) => {
                    self.clients
                        .insert(id, Client::new(outputs, view, true, true));
                }
                Err(err) => {
                    log::warn!("watch: no terminal: {err}");
                    let _ = outputs.send(Output::End);
                }
            },
            Input::Closed(id) => {
                if let Some(client) = self.clients.remove(&id) {
                    ws.set_window_focused(client.view, false);
                    ws.close_view(client.view);
                }
                if self.active == Some(id) {
                    let mut browsers = self.clients.iter().filter(|(_, client)| !client.wrist);
                    self.active = browsers.next_back().map(|(id, _)| *id);
                }
                self.forget_pictures(ws);
            }
            Input::Message(id, message) => {
                if self.clients.contains_key(&id) {
                    self.message(ws, id, &message);
                }
            }
        }
    }

    fn client(&self, id: ClientId) -> Option<&Client> {
        self.clients.get(&id)
    }

    fn client_of(&self, view: WindowId) -> Option<ClientId> {
        let mut clients = self.clients.iter();
        clients.find(|(_, c)| c.view == view).map(|(id, _)| *id)
    }

    /// The client that the user uses now; `None` when it is a window of the app.
    fn current(&self, ws: &Workspace) -> Option<ClientId> {
        self.client_of(ws.current_view()?)
    }

    fn reader(&self, client: ClientId, pane: Option<PaneId>) -> Option<&Reader> {
        self.client(client)?.readers.get(&pane?)
    }

    /// The conversation of the agent in `pane`.
    fn open_reader(&self, ws: &Workspace, client: ClientId, pane: PaneId) -> Option<Reader> {
        let agent = Agent::named(&ws.agent_pane(pane)?.name)?;
        // The machine and the session are those of the pane, whatever its space says.
        let source = ws.session(pane)?.tyttyy_connection();
        let source = source
            .map(|(connection, id)| -> Box<dyn Source> { Box::new(Session { connection, id }) });
        let outputs = self.client(client)?.outputs.clone();
        Some(Reader::open(pane.get(), agent, source, move |value| {
            let _ = outputs.send(Output::Json(value));
        }))
    }

    /// The text of a terminal goes to those who read its conversation, and what they chose to
    /// the terminal.
    fn read_screen(&self, ws: &mut Workspace, pane: PaneId) {
        let readers = self.clients.values().filter_map(|c| c.readers.get(&pane));
        let readers: Vec<&Reader> = readers.collect();
        if readers.is_empty() {
            return;
        }
        let state = ws.agent_pane(pane).map(|a| a.state);
        let blocked = state == Some(AgentPaneState::Blocked);
        let working = state == Some(AgentPaneState::Working);
        let Some(session) = ws.session(pane) else {
            return;
        };
        let columns = session.size().cols.into();
        let text = session.text(false).unwrap_or_default();
        let all = if readers.iter().any(|reader| reader.wants_text()) {
            Some(session.text_tail(200_000).unwrap_or_default())
        } else if working || readers.iter().any(|reader| reader.is_streaming()) {
            Some(session.text_tail(16_384).unwrap_or_default())
        } else {
            None
        };
        let keys: Vec<Key> = readers
            .iter()
            .filter_map(|reader| reader.screen(&text, all.as_deref(), columns, blocked, working))
            .collect();
        for key in keys {
            press(ws, pane, key);
        }
    }

    fn send(&self, client: ClientId, value: Value) {
        if let Some(client) = self.client(client) {
            client.send(value);
        }
    }

    fn toast(&self, client: ClientId, text: impl Into<String>) {
        self.send(client, json!({ "t": "toast", "text": text.into() }));
    }

    /// An error of an action is for the user; the core has no other place for it.
    fn check<T>(&self, client: ClientId, result: pytty_core::Result<T>) -> Option<T> {
        result
            .map_err(|err| self.toast(client, err.to_string()))
            .ok()
    }

    fn message(&mut self, ws: &mut Workspace, client: ClientId, message: &Value) {
        let Some((view, wrist)) = self.client(client).map(|c| (c.view, c.wrist)) else {
            return;
        };
        let kind = text(message, "t");
        let focused = ws.focused_pane(view);
        let pane = pane_of(message).or(focused);
        let space = || message["space"].as_u64().map(SpaceId::from_raw);
        let tab = || message["tab"].as_u64().map(TabId::from_raw);
        // What the user does here is for this view, and gives the panes its size.
        if wrist {
            if kind == "new_agent" {
                ws.use_view(view);
            }
        } else if !matches!(kind, "ack" | "view" | "blur" | "hover" | "answer" | "text") {
            self.active = Some(client);
            ws.use_view(view);
        }
        match kind {
            "ack" => {
                if let Some(client) = self.clients.get_mut(&client) {
                    client.frames = client.frames.saturating_sub(1);
                }
            }
            "view" => {
                let cell = |i: usize| message["cell"][i].as_u64().unwrap_or(0).clamp(1, 999) as u32;
                let room = Room {
                    width: number(message, "width").clamp(1.0, 20_000.0),
                    height: number(message, "height").clamp(1.0, 20_000.0),
                    scale: number(message, "scale").clamp(0.25, 8.0),
                    cell: (cell(0), cell(1)),
                    one: message["one"] == true,
                };
                if let Some(client) = self.clients.get_mut(&client) {
                    client.room = Some(room);
                    client.dark = message["dark"] == true;
                }
                self.active.get_or_insert(client);
            }
            "focus" | "blur" => {
                if let Some(client) = self.clients.get_mut(&client) {
                    client.focused = kind == "focus";
                }
                ws.set_window_focused(view, kind == "focus");
            }
            "key" => {
                if let Some(pane) = pane {
                    let event = key_event(message);
                    self.glides.remove(&pane);
                    if event.action == KeyAction::Release {
                        ws.held_key_released(event.code);
                    }
                    let result = ws.key(pane, &event);
                    self.check(client, result);
                }
            }
            "preedit" => {
                if let Some(session) = pane.and_then(|p| ws.session(p)) {
                    let text = text(message, "text");
                    session.set_preedit((!text.is_empty()).then_some((text, text.len())));
                }
            }
            "mouse" => self.mouse(ws, client, pane, &mouse_event(message)),
            "scroll" => {
                if let Some(pane) = pane {
                    self.glides.remove(&pane);
                    ws.scroll_glide_stop(pane);
                    let result = ws.scroll(pane, f64::from(number(message, "lines")));
                    self.check(client, result);
                }
            }
            "scroll_to" => {
                if let (Some(session), Some(row)) = (
                    pane.and_then(|pane| ws.session(pane)),
                    message["row"].as_i64(),
                ) {
                    let offset = session.scrollbar().offset as isize;
                    session.scroll(Scroll::Lines(row as isize - offset));
                }
            }
            "glide" => {
                if let Some(pane) = pane
                    && ws.scroll_glide_start(pane, f64::from(number(message, "speed")))
                {
                    self.glides.insert(pane, Instant::now());
                }
            }
            "hover" => {
                if let Some(pane) = pane {
                    let hit = ws.set_hover(pane, cell(message));
                    self.send(client, json!({ "t": "hover", "link": hit.is_some() }));
                }
            }
            "link" => {
                if let Some(pane) = pane {
                    ws.open_link(pane, cell(message));
                }
            }
            "paste" => {
                if let Some(pane) = pane {
                    let text = text(message, "text");
                    if message["sure"] == true {
                        let result = ws.paste_unchecked(pane, text);
                        self.check(client, result);
                    } else {
                        let result = ws.paste(pane, text);
                        if self.check(client, result) == Some(PasteOutcome::NeedsConfirmation) {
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
                    let dropped = ws.dropped_paths(pane, paths);
                    // The space at the end lets the user type on.
                    let text = format!("{} ", dropped.text);
                    let result = ws.paste(pane, &text);
                    self.check(client, result);
                }
            }
            "read" => {
                if let Some(pane) = pane {
                    let reader = (message["open"] == true)
                        .then(|| self.open_reader(ws, client, pane))
                        .flatten();
                    if let Some(client) = self.clients.get_mut(&client) {
                        // The old one ends before the new one sends anything.
                        client.readers.remove(&pane);
                        client.readers.extend(reader.map(|reader| (pane, reader)));
                    }
                    self.read_screen(ws, pane);
                }
            }
            // The page shows the text of the terminal from now on.
            "read_screen" => {
                if let Some(pane) = pane {
                    self.read_screen(ws, pane);
                }
            }
            "read_older" => {
                if let Some(reader) = self.reader(client, pane) {
                    reader.older();
                }
            }
            "read_box" => {
                if let Some(reader) = self.reader(client, pane) {
                    reader.change_box(message);
                }
            }
            "read_answer" => {
                let choices = message["choices"].as_array().into_iter().flatten();
                let choices: Vec<&str> = choices.filter_map(Value::as_str).collect();
                let to = message["to"].as_u64().unwrap_or(u64::MAX) as usize;
                let reader = self.reader(client, pane);
                let key = reader.and_then(|reader| reader.answer(&choices, to));
                if let (Some(key), Some(pane)) = (key, pane) {
                    press(ws, pane, key);
                }
            }
            "read_send_now" => {
                if let Some(pane) = pane {
                    self.urge(client, pane, Duration::ZERO, true);
                }
            }
            "compose" => {
                if let Some(pane) = pane {
                    let submit = message["submit"] == true;
                    let result = ws.send_composer(pane, text(message, "text"), submit);
                    if self.check(client, result).is_some() && submit && message["now"] == true {
                        self.urge(client, pane, URGE_DELAY, false);
                    }
                }
            }
            "answer" => {
                if let Some(session) = pane.and_then(|p| ws.session(p)) {
                    session
                        .answer_clipboard_read(ClipboardTarget::Standard, message["text"].as_str());
                }
            }
            "do" => {
                if let Some(pane) = pane {
                    let result = ws.perform_id(text(message, "id"), pane);
                    self.check(client, result);
                }
            }
            "actions" => {
                if let Some(pane) = pane {
                    let actions = state::actions(ws, pane);
                    let reply = json!({ "t": "reply", "n": message["n"], "value": actions });
                    self.send(client, reply);
                }
            }
            // For the tests of the page: there the terminal is only a picture.
            "text" => {
                let text = pane.and_then(|pane| ws.session(pane)?.text(false).ok());
                let reply = json!({ "t": "reply", "n": message["n"], "value": text });
                self.send(client, reply);
            }
            "tab" => {
                if let Some(tab) = tab() {
                    ws.select_tab(view, tab);
                }
            }
            "go" => {
                if let Some(pane) = pane {
                    ws.end_sidebar_navigation();
                    ws.activate_pane(pane);
                }
            }
            "space" => {
                if let Some(space) = space() {
                    ws.end_sidebar_navigation();
                    ws.select_space(space);
                }
            }
            "machine" => {
                ws.end_sidebar_navigation();
                let machine = message["name"].as_str();
                // The core sends the event that tells the user when it does not answer.
                let _ = ws.select_machine(view, machine);
            }
            "name_space" => {
                if let Some(space) = space() {
                    let name = text(message, "name").trim();
                    let name = (!name.is_empty()).then(|| name.to_owned());
                    ws.rename_space(space, name);
                }
            }
            "name_tab" => {
                if let Some(tab) = tab() {
                    let name = text(message, "name").trim();
                    let name = (!name.is_empty()).then(|| name.to_owned());
                    ws.set_tab_title(tab, name);
                }
            }
            "move_space" => {
                if let (Some(space), Some(index)) = (space(), message["index"].as_u64()) {
                    ws.move_space_to(space, index as usize);
                }
            }
            "close_space" => {
                if let Some(pane) = space().and_then(|space| ws.space_pane(space)) {
                    let result = ws.perform_id("close_space", pane);
                    self.check(client, result);
                }
            }
            "move_tab" => {
                let target = message["target"].as_u64().map(TabId::from_raw);
                if let (Some(tab), Some(target)) = (tab(), target) {
                    ws.reorder_tab_to_tab(tab, target);
                }
            }
            "tab_to_space" => {
                if let (Some(tab), Some(space)) = (tab(), space())
                    && !ws.move_tab_to_space(tab, space)
                    && let Some(reason) = ws.move_tab_to_space_unavailable(tab, space)
                {
                    self.toast(client, reason.to_string());
                }
            }
            "tab_to_machine" => self.tab_to_machine(ws, client, tab(), message),
            "ratio" => {
                if let Some(split) = message["split"].as_u64() {
                    ws.set_split_ratio(SplitId::from_raw(split), number(message, "ratio"));
                }
            }
            "sidebar" => {
                let width = number(message, "width") as u32;
                ws.set_sidebar_width(view, width);
            }
            "palette" | "activity" => {
                let query = text(message, "query");
                let items = if kind == "palette" {
                    ws.palette_items(query)
                } else {
                    ws.activity_items(query)
                };
                let items: Vec<Value> = items.iter().map(state::palette_item).collect();
                let reply = json!({ "t": "reply", "n": message["n"], "value": items });
                self.send(client, reply);
            }
            "run" => {
                if let Err(err) = ws.run_palette_item(text(message, "id")) {
                    self.toast(client, err.to_string());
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
                    let value = match ws.search_query(pane, &query) {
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
                    ws.confirm_close(request, message["yes"] == true);
                }
            }
            "new_agent" => self.new_agent(ws, client, pane),
            "dictated" => self.dictated(ws, client, message),
            "option" => {
                let result = state::set_option(ws, text(message, "key"), &message["value"]);
                if let Err(err) = result {
                    self.toast(client, err);
                }
            }
            "options" => {
                let options = state::options(ws, text(message, "query"));
                let reply = json!({ "t": "reply", "n": message["n"], "value": options });
                self.send(client, reply);
            }
            "overlay" => {
                let groups = state::shortcuts(ws);
                let reply = json!({ "t": "reply", "n": message["n"], "value": groups });
                self.send(client, reply);
            }
            _ => log::warn!("unknown message {kind:?}"),
        }
        // What this did is for this client. These make no events, or many and slowly.
        if !matches!(
            kind,
            "ack"
                | "view"
                | "hover"
                | "scroll"
                | "scroll_to"
                | "glide"
                | "actions"
                | "options"
                | "palette"
                | "text"
        ) {
            self.take_events(ws, Some(client));
        }
    }

    /// A tab with the agent of `[web] agent`, on the machine and in the directory of `pane`. The
    /// shell stays after it.
    /// The command of `[web] dictation` can take seconds, so it does not run on this thread.
    fn dictated(&self, ws: &Workspace, client: ClientId, message: &Value) {
        let command = ws.config().web.dictation.trim().to_owned();
        let Some(client) = self.clients.get(&client).filter(|_| !command.is_empty()) else {
            return;
        };
        let (outputs, id) = (client.outputs.clone(), message["id"].clone());
        let heard = text(message, "text").to_owned();
        std::thread::spawn(move || {
            let changed = dictation::change(&command, &heard, dictation::PATIENCE);
            let changed = changed.unwrap_or_else(|err| {
                log::warn!("web page: [web] dictation: {err}");
                heard
            });
            let _ = outputs.send(Output::Json(
                json!({ "t": "dictated", "id": id, "text": changed }),
            ));
        });
    }

    fn new_agent(&mut self, ws: &mut Workspace, client: ClientId, pane: Option<PaneId>) {
        let command = ws.config().web.agent.trim().to_owned();
        let (Some(pane), Some(view)) = (pane, self.client(client).map(|c| c.view)) else {
            return;
        };
        if command.is_empty() {
            return;
        }
        let shell = "${SHELL:-/bin/sh}";
        let script = format!("{shell} -ilc \"$0\"; exec {shell} -il");
        let spawn = SpawnOptions {
            command: Some(vec!["/bin/sh".into(), "-c".into(), script, command]),
            // A command with no host starts on this computer.
            host: state::machine(ws, view),
            ..SpawnOptions::default()
        };
        let result = ws.new_tab(pane, None, &spawn);
        if let Some(Some(opened)) = self.check(client, result) {
            ws.activate_pane(opened.pane);
        }
    }

    fn mouse(
        &mut self,
        ws: &mut Workspace,
        client: ClientId,
        pane: Option<PaneId>,
        event: &MouseEvent,
    ) {
        let Some(pane) = pane else { return };
        self.glides.remove(&pane);
        if event.action == MouseAction::Release {
            self.autoscroll = None;
        }
        if event.action == MouseAction::Press {
            ws.end_key_sequence();
            ws.focus_pane(pane);
        }
        let result = ws.mouse(pane, event);
        if self.check(client, result) == Some(MouseOutcome::Selection)
            && ws.selection_autoscrolling(pane)
        {
            self.autoscroll = Some(pane);
        }
    }

    fn tab_to_machine(
        &mut self,
        ws: &mut Workspace,
        client: ClientId,
        tab: Option<TabId>,
        message: &Value,
    ) {
        let (Some(tab), Some(window)) = (tab, self.client(client).map(|c| c.view)) else {
            return;
        };
        let machine = message["name"].as_str();
        if let Some(reason) = ws.move_tab_to_machine_unavailable(tab, window, machine) {
            self.toast(client, reason.to_string());
        } else if message["sure"] != true
            && let Some(question) = ws.move_tab_to_machine_question(tab, machine)
        {
            let ask = json!({
                "t": "ask_move", "tab": tab.get(), "name": machine, "question": question,
            });
            self.send(client, ask);
        } else {
            ws.move_tab_to_machine(tab, window, machine, None);
        }
    }

    fn urge(&mut self, client: ClientId, pane: PaneId, delay: Duration, asked: bool) {
        let from = Instant::now() + delay;
        let until = from + if asked { Duration::from_secs(1) } else { URGE };
        self.urges.insert(
            pane,
            Urge {
                client,
                from,
                until,
                asked,
            },
        );
        self.wake.at(from);
    }

    /// Presses the keys that send a waiting message at once, when the screen of the agent names
    /// them. An agent that reads the message without them never does.
    fn press_send_now(&mut self, ws: &mut Workspace) {
        let now = Instant::now();
        let ready: Vec<PaneId> = self
            .urges
            .iter()
            .filter(|(_, urge)| now >= urge.from)
            .map(|(pane, _)| *pane)
            .collect();
        for pane in ready {
            let agent = ws
                .agent_pane(pane)
                .and_then(|agent| Agent::named(&agent.name));
            let screen = ws
                .session(pane)
                .and_then(|session| session.text(false).ok());
            let keys = agent
                .zip(screen)
                .and_then(|(agent, screen)| pytty_read::send_now(agent, &screen));
            if let Some(keys) = keys {
                if let Some(urge) = self.urges.remove(&pane) {
                    let result = press_send_keys(ws, pane, &keys);
                    self.check(urge.client, result);
                }
            } else if self.urges.get(&pane).is_some_and(|urge| now >= urge.until)
                && let Some(urge) = self.urges.remove(&pane)
                && urge.asked
            {
                self.toast(urge.client, "The agent shows no message that waits");
            }
        }
    }

    fn tick(&mut self, ws: &mut Workspace) {
        self.glides.retain(|pane, last| {
            let now = Instant::now();
            let step = now - std::mem::replace(last, now);
            !glide_ends(ws.scroll_glide_tick(*pane, step))
        });
        if let Some(pane) = self.autoscroll
            && glide_ends(ws.selection_autoscroll_tick(pane))
        {
            self.autoscroll = None;
        }
        self.press_send_now(ws);
        let now = Instant::now();
        if !self.glides.is_empty() {
            self.wake.at(now + GLIDE);
        }
        if self.autoscroll.is_some() {
            self.wake.at(now + SELECTION_AUTOSCROLL_INTERVAL);
        }
        if !self.urges.is_empty() {
            self.wake.at(now + URGE_INTERVAL);
        }
    }

    /// Takes the events of the workspace. `from` is the client whose action made them.
    fn take_events(&mut self, ws: &mut Workspace, from: Option<ClientId>) {
        for event in ws.poll_events() {
            self.event(ws, from, event);
        }
    }

    /// Does what an event asks of a browser, and keeps for the frontend what is not only for
    /// browsers.
    fn event(&mut self, ws: &mut Workspace, from: Option<ClientId>, event: WorkspaceEvent) {
        let window = match &event {
            WorkspaceEvent::WindowOpened(window)
            | WorkspaceEvent::WindowClosed(window)
            | WorkspaceEvent::LayoutChanged(window)
            | WorkspaceEvent::ActivateWindow(window)
            | WorkspaceEvent::ToggleFullscreen(window)
            | WorkspaceEvent::SidebarNavigation(window)
            | WorkspaceEvent::MachineUnreachable { window, .. }
            | WorkspaceEvent::TabMove { window, .. }
            | WorkspaceEvent::Ui { window, .. }
            | WorkspaceEvent::FontSizeChanged { window, .. }
            | WorkspaceEvent::PrefixPending { window, .. } => Some(*window),
            _ => None,
        };
        // Else the user that the event is for is the one who uses pytty now.
        let client = match window {
            Some(window) if ws.is_view(window) => self.client_of(window),
            Some(_) => from,
            None => from.or_else(|| self.current(ws)),
        };
        let mut taken = window.is_some_and(|window| ws.is_view(window));
        if let WorkspaceEvent::Pane { pane, event } = &event {
            taken = self.pane_event(ws, client, *pane, event);
        } else if let WorkspaceEvent::WindowClosed(view) = &event {
            // The last tab ended. The browser connects again, and has a new terminal then.
            self.clients.retain(|_, client| client.view != *view);
        } else if let Some(client) = client {
            taken |= self.client_event(ws, client, &event);
        }
        if !taken {
            self.events.push(event);
        }
    }

    /// Whether the event was only for `client`.
    fn client_event(&mut self, ws: &Workspace, client: ClientId, event: &WorkspaceEvent) -> bool {
        let value = match event {
            WorkspaceEvent::CopyToClipboard { text, target } => {
                return self.copy(client, text, *target);
            }
            WorkspaceEvent::PasteRequested { pane, .. }
            | WorkspaceEvent::PasteEscapedRequested { pane } => {
                json!({ "t": "paste", "pane": pane.get() })
            }
            WorkspaceEvent::ShowFind { pane } => json!({ "t": "show_find", "pane": pane.get() }),
            WorkspaceEvent::SearchUpdated { pane, status } => {
                let status = search_status(status);
                self.send(
                    client,
                    json!({ "t": "found", "pane": pane.get(), "status": status }),
                );
                return false;
            }
            WorkspaceEvent::ToggleComposer { pane } => {
                json!({ "t": "composer", "pane": pane.get() })
            }
            WorkspaceEvent::MachineUnreachable { machine, .. } => {
                json!({ "t": "toast", "text": format!("{machine} does not answer") })
            }
            WorkspaceEvent::TabMove {
                title,
                machine,
                state,
                ..
            } => match state {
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
            },
            WorkspaceEvent::ToggleFullscreen(_) => json!({ "t": "fullscreen" }),
            WorkspaceEvent::ConfigFailed(problem) => {
                self.toast(client, problem.to_string());
                return false;
            }
            WorkspaceEvent::Ui { ui, .. } => match self.ui(ws, *ui) {
                Some(value) => value,
                None => return true,
            },
            _ => return false,
        };
        self.send(client, value);
        true
    }

    /// Whether the browser took the text.
    fn copy(&self, client: ClientId, text: &str, target: ClipboardTarget) -> bool {
        // A browser has no primary selection.
        if target == ClipboardTarget::Standard {
            self.send(client, json!({ "t": "copy", "text": text }));
        }
        true
    }

    fn ui(&mut self, ws: &Workspace, ui: AppUi) -> Option<Value> {
        Some(match ui {
            AppUi::Preferences | AppUi::Shortcuts => json!({ "t": "ui", "ui": "preferences" }),
            AppUi::ShortcutsOverlay => json!({ "t": "ui", "ui": "shortcuts" }),
            AppUi::CommandPalette => json!({ "t": "ui", "ui": "palette" }),
            AppUi::Activity => json!({ "t": "ui", "ui": "activity" }),
            AppUi::RenameSpace(space) => {
                json!({ "t": "ui", "ui": "rename_space", "space": space.get() })
            }
            AppUi::ConfirmClose(request) => {
                let prompt = ws.close_prompt(request)?;
                self.asks += 1;
                self.asked.push((self.asks, request));
                json!({
                    "t": "ask_close", "id": self.asks, "heading": prompt.heading,
                    "body": prompt.body, "confirm": prompt.confirm,
                })
            }
            _ => json!({ "t": "toast", "text": "This part of pytty is not on the web page" }),
        })
    }

    /// Whether the event was only for `client`, the one that the user uses now.
    fn pane_event(
        &self,
        ws: &Workspace,
        client: Option<ClientId>,
        pane: PaneId,
        event: &Event,
    ) -> bool {
        match event {
            Event::Bell if !ws.pane_in_view(pane) => {
                self.notify(pane, "Bell", &ws.pane_title(pane));
                return false;
            }
            Event::Notification { title, body } => {
                if ws.config().notifications.desktop {
                    self.notify(pane, title, body);
                }
                return false;
            }
            _ => {}
        }
        let Some(client) = client else { return false };
        match event {
            Event::OpenUrl(url) => self.send(
                client,
                json!({ "t": "open", "url": url, "pane": pane.get() }),
            ),
            Event::ClipboardWrite { target, text } => return self.copy(client, text, *target),
            Event::ClipboardReadRequest { confirm, .. } => self.send(
                client,
                json!({ "t": "read_clipboard", "pane": pane.get(), "confirm": confirm }),
            ),
            Event::ProgramFailed { program, error } => {
                self.toast(client, format!("{program} did not start: {error}"));
            }
            Event::OpenFile { path, .. } | Event::ShowInFileManager { path, .. } => {
                self.toast(client, format!("{} is on the computer", path.display()));
            }
            _ => return false,
        }
        true
    }

    fn notify(&self, pane: PaneId, title: &str, body: &str) {
        let value = json!({ "t": "notify", "pane": pane.get(), "title": title, "body": body });
        for client in self.clients.values() {
            client.send(value.clone());
        }
    }

    /// Brings the browsers up to date.
    fn show(&mut self, ws: &mut Workspace) {
        if self.headless
            && let Some(dark) = self.active.and_then(|id| self.client(id)).map(|c| c.dark)
            && self.dark != Some(dark)
        {
            self.dark = Some(dark);
            let dark = [Appearance::Light, Appearance::Dark][usize::from(dark)];
            ws.set_appearance(dark);
        }
        for client in self.clients.values_mut() {
            client.lay_out(ws);
        }
        self.forget_pictures(ws);
        self.fill(ws);
        self.send_frames();
        self.read_for_wrist(ws);
        self.send_state(ws);
    }

    /// The panes that only a watch reads have no picture that tells when their text changes.
    fn read_for_wrist(&mut self, ws: &mut Workspace) {
        let clients = self.clients.values().filter(|client| client.wrist);
        let panes: HashSet<PaneId> = clients.flat_map(|c| c.readers.keys().copied()).collect();
        if panes.is_empty() {
            return;
        }
        let next = self.wrist_read + WRIST_INTERVAL;
        if Instant::now() < next {
            self.wake.at(next);
            return;
        }
        self.wrist_read = Instant::now();
        self.wake.at(self.wrist_read + WRIST_INTERVAL);
        for pane in panes {
            self.read_screen(ws, pane);
        }
    }

    /// The panes that no client shows any more have one reader again.
    fn forget_pictures(&mut self, ws: &Workspace) {
        let shown: HashSet<PaneId> = self.clients.values().flat_map(Client::shows).collect();
        self.pictures.retain(|pane, _| {
            let keeps = shown.contains(pane);
            if !keeps && let Some(session) = ws.session(*pane) {
                session.unwatch();
            }
            keeps
        });
        for client in self.clients.values_mut() {
            // The page keeps what it has of a pane until it hears this: the next frame has only the
            // rows that changed since.
            let outputs = &client.outputs;
            client.panes.retain(|pane, _| {
                let keeps = ws.session(*pane).is_some();
                if !keeps {
                    let _ = outputs.send(Output::Json(json!({ "t": "gone", "pane": pane.get() })));
                }
                keeps
            });
            client.behind.retain(|pane| shown.contains(pane));
        }
    }

    /// Reads the new contents of the panes that a client shows and can take now.
    fn fill(&mut self, ws: &mut Workspace) {
        let next = self.drawn + FRAME_INTERVAL;
        let early = Instant::now() < next;
        let mut later = false;
        let takers = self.clients.values().filter(|c| c.frames < MAX_FRAMES);
        let wanted: HashSet<PaneId> = takers.flat_map(Client::shows).collect();
        let mut changed_text = Vec::new();
        for pane in wanted {
            let Some(session) = ws.session(pane) else {
                continue;
            };
            let known = self.pictures.contains_key(&pane);
            if known && session.watched_needs_render() {
                if early {
                    later = true;
                    continue;
                }
                self.drawn = Instant::now();
            }
            if !known || session.watched_needs_render() {
                let picture = self.pictures.entry(pane).or_default();
                let changed = session
                    .fill_watched(&mut picture.frame, &mut picture.reader)
                    .unwrap_or(false);
                // The program holds its picture back.
                later |= session.watched_needs_render();
                if changed {
                    picture.images.update(&picture.frame);
                    let shows = |client: &&mut Client| client.shows().any(|shown| shown == pane);
                    for client in self.clients.values_mut().filter(shows) {
                        client.behind.insert(pane);
                    }
                    changed_text.push(pane);
                }
            }
            for client in self.clients.values_mut() {
                if !client.panes.contains_key(&pane) && client.shows().any(|shown| shown == pane) {
                    client.behind.insert(pane);
                }
            }
        }
        for pane in changed_text {
            self.read_screen(ws, pane);
        }
        if later {
            self.wake.at(next.max(Instant::now() + FRAME_INTERVAL / 2));
        }
    }

    fn send_frames(&mut self) {
        for client in self.clients.values_mut() {
            for pane in client.shows().collect::<Vec<_>>() {
                if client.frames >= MAX_FRAMES || !client.behind.contains(&pane) {
                    continue;
                }
                let Some(picture) = self.pictures.get(&pane) else {
                    continue;
                };
                client.behind.remove(&pane);
                let mut out = pane.get().to_le_bytes().to_vec();
                let sent = client.panes.entry(pane).or_default();
                wire::encode(&picture.frame, &picture.images, sent, &mut out);
                client.frames += 1;
                let _ = client.outputs.send(Output::Frame(out));
            }
        }
    }

    fn send_state(&mut self, ws: &mut Workspace) {
        let new_client = self.clients.values().any(|c| c.state.is_empty());
        let next = self.state_sent + STATE_INTERVAL;
        if !new_client && Instant::now() < next {
            self.wake.at(next);
            return;
        }
        self.state_sent = Instant::now();
        self.machines.follow(ws);
        let new_agent = json!(!ws.config().web.agent.trim().is_empty());
        let dictation = json!(!ws.config().web.dictation.trim().is_empty());
        for client in self.clients.values_mut() {
            let mut state = if client.wrist {
                state::wrist(ws, client.view)
            } else {
                let mut state = state::window(ws, client.view);
                state.insert("layout".into(), layout_json(ws, client, &self.pictures));
                state.insert("dictation".into(), dictation.clone());
                state.insert("server".into(), json!(self.server));
                state
            };
            state.insert("new_agent".into(), new_agent.clone());
            let mut changes = Map::new();
            for (key, value) in state {
                if client.state.get(&key) != Some(&value) {
                    client.state.insert(key.clone(), value.clone());
                    changes.insert(key, value);
                }
            }
            if !changes.is_empty() {
                client.send(json!({ "t": "state", "state": changes }));
            }
        }
    }
}

impl Client {
    /// Gives the panes that show their places and sizes.
    fn lay_out(&mut self, ws: &mut Workspace) {
        let Some(room) = self.room else { return };
        let Some(window) = ws.snapshot(self.view) else {
            return;
        };
        let Some(tab) = window.tabs.get(window.active_tab) else {
            return;
        };
        let area = Rect::new(0.0, 0.0, room.width, room.height);
        self.title_bars = tab.title_bars && !room.one;
        self.layout = if room.one {
            // The panes on both sides are ready too: a swipe shows them at once.
            let row: Vec<PaneId> = state::row(ws, self.view)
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
            ws.layout_rects(tab.id, area, 1.0, TITLE_BAR)
                .unwrap_or_default()
        };
        let padding = (f32::from(ws.config().window.padding) * room.scale).round() as u32;
        for place in &mut self.layout.panes {
            // Whole pixels, so that the text of a pane stays sharp.
            let snap = |v: f32| (v * room.scale).round() / room.scale;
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
                let room = (length * room.scale).round() as u32;
                (room.saturating_sub(2 * padding) / cell).clamp(1, u32::from(u16::MAX)) as u16
            };
            let size = GridSize {
                cols: cells(place.rect.width, room.cell.0),
                rows: cells(place.rect.height - bar, room.cell.1),
                cell_width: room.cell.0,
                cell_height: room.cell.1,
                padding_x: padding,
                padding_y: padding,
            };
            if self.sizes.get(&place.pane) != Some(&size)
                && ws.set_view_size(self.view, place.pane, size).is_ok()
            {
                self.sizes.insert(place.pane, size);
            }
        }
        self.sizes.retain(|pane, _| ws.session(*pane).is_some());
    }
}

fn layout_json(ws: &Workspace, client: &Client, pictures: &HashMap<PaneId, Picture>) -> Value {
    let axis = |axis: Axis| match axis {
        Axis::Horizontal => "x",
        Axis::Vertical => "y",
    };
    let one = client.room.is_some_and(|room| room.one);
    let place = |r: Rect| json!([r.x, r.y, r.width, r.height]);
    let panes = client.layout.panes.iter().map(|p| {
        let picture = pictures.get(&p.pane).filter(|_| one);
        let mut pane = state::pane(ws, p.pane, picture.map(|p| &p.frame));
        pane["rect"] = place(p.rect);
        pane["strip"] = json!(p.collapsed.map(axis));
        pane
    });
    let dividers = client.layout.dividers.iter().map(|d| {
        json!({
            "split": d.split.get(), "axis": axis(d.axis), "rect": place(d.rect),
            "whole": place(d.split_rect), "drag": d.draggable,
        })
    });
    json!({
        "panes": panes.collect::<Vec<_>>(), "dividers": dividers.collect::<Vec<_>>(),
        "bars": client.title_bars, "one": one,
    })
}

fn cell(message: &Value) -> Option<CellPoint> {
    Some(CellPoint {
        col: u16::try_from(message["col"].as_u64()?).ok()?,
        row: u16::try_from(message["row"].as_u64()?).ok()?,
    })
}
