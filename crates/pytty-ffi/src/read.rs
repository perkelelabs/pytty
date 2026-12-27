//! The conversation of the coding agent of a pane, for `read.html` in a web view of the app
//! (docs/read.md).

use std::ffi::{c_char, c_void};

use pytty_core::{AgentPaneState, KeyAction, KeyCode, KeyEvent, Mods, PaneId, Workspace};
use pytty_read::{Agent, Key, Reader, SendKey, SendKeyCode, Session, Source};
use serde_json::Value;

use crate::app::{PyTTYApp, SendPtr, app, pane};
use crate::{c_string, owned_string, read_str};

/// Gets each message for the page of `pytty_app_read_open` as JSON text, valid during the
/// call. Runs on any thread, also for a moment after the end.
pub type PyTTYReadCallback =
    Option<unsafe extern "C" fn(userdata: *mut c_void, message: *const c_char)>;

/// The name of the agent in `pane` whose conversation can be read. NULL without one. Owned
/// (free with `pytty_string_free`).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_read_agent(app: *mut PyTTYApp, pane: u64) -> *mut c_char {
    let app = unsafe { self::app(app) };
    match agent(&app.ws, self::pane(pane)) {
        Some(Agent::Claude) => owned_string("Claude"),
        Some(Agent::Codex) => owned_string("Codex"),
        Some(Agent::Antigravity) => owned_string("Antigravity"),
        None => std::ptr::null_mut(),
    }
}

/// The machine and the session of `pane` in `tyttyy`, to remember something about it: unlike
/// its number this stays after a restart. NULL without one. Owned (free with
/// `pytty_string_free`).
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_pane_session(app: *mut PyTTYApp, pane: u64) -> *mut c_char {
    let session = unsafe { self::app(app) }.ws.session(self::pane(pane));
    match session.and_then(pytty_core::Session::tyttyy_identity) {
        Some((host, id)) => owned_string(&format!("{host}/{id}")),
        None => std::ptr::null_mut(),
    }
}

/// Follows the conversation of the agent in `pane` until `pytty_app_read_close`, from its
/// start. False without an agent.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `callback` can be called with `userdata` from any
/// thread at any time.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_read_open(
    app: *mut PyTTYApp,
    pane: u64,
    callback: PyTTYReadCallback,
    userdata: *mut c_void,
) -> bool {
    let app = unsafe { self::app(app) };
    let id = self::pane(pane);
    // The old one ends before the new one sends anything.
    app.readers.remove(&id);
    let (Some(agent), Some(callback)) = (agent(&app.ws, id), callback) else {
        return false;
    };
    let source = (app.ws.session(id)).and_then(pytty_core::Session::tyttyy_connection);
    let source =
        source.map(|(connection, id)| -> Box<dyn Source> { Box::new(Session { connection, id }) });
    let userdata = SendPtr(userdata);
    let reader = Reader::open(pane, agent, source, move |message| {
        let message = c_string(&message.to_string());
        // SAFETY: guaranteed by the caller of `pytty_app_read_open`.
        unsafe { callback(userdata.get(), message.as_ptr()) };
    });
    app.readers.insert(id, reader);
    show_screen(app, id);
    true
}

/// Ends `pytty_app_read_open`.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_read_close(app: *mut PyTTYApp, pane: u64) {
    unsafe { self::app(app) }.readers.remove(&self::pane(pane));
}

/// The terminal of an open conversation changed. Call it soon after each output: the status and
/// the question of the agent come from the screen, and each step of an answer waits for it.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_read_screen(app: *mut PyTTYApp, pane: u64) {
    show_screen(unsafe { self::app(app) }, self::pane(pane));
}

/// A message of the page (JSON) for the conversation: `read_screen`, `read_older` or
/// `read_answer`. The others are for the app.
///
/// # Safety
/// `app` is a live `PyTTYApp` (main thread); `message` is NULL or a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pytty_app_read_message(
    app: *mut PyTTYApp,
    pane: u64,
    message: *const c_char,
) {
    let app = unsafe { self::app(app) };
    let pane = self::pane(pane);
    let message = unsafe { read_str(message) }.unwrap_or_default();
    let message: Value = serde_json::from_str(message).unwrap_or_default();
    let Some(reader) = app.readers.get(&pane) else {
        return;
    };
    match message["t"].as_str() {
        Some("read_screen") => show_screen(app, pane),
        Some("read_older") => reader.older(),
        Some("read_box") => reader.change_box(&message),
        Some("read_answer") => {
            let choices = message["choices"].as_array().into_iter().flatten();
            let choices: Vec<&str> = choices.filter_map(Value::as_str).collect();
            let to = message["to"].as_u64().and_then(|to| to.try_into().ok());
            if let Some(key) = to.and_then(|to| reader.answer(&choices, to)) {
                press(&mut app.ws, pane, key);
            }
        }
        Some("read_send_now") => {
            if let Some(keys) = reader.send_now() {
                press_send_keys(&mut app.ws, pane, &keys);
            }
        }
        _ => {}
    }
}

fn agent(ws: &Workspace, pane: PaneId) -> Option<Agent> {
    Agent::named(&ws.agent_pane(pane)?.name)
}

fn show_screen(app: &mut PyTTYApp, pane: PaneId) {
    let (Some(reader), Some(session)) = (app.readers.get(&pane), app.ws.session(pane)) else {
        return;
    };
    session.expect_output();
    let state = app.ws.agent_pane(pane).map(|a| a.state);
    let blocked = state == Some(AgentPaneState::Blocked);
    let working = state == Some(AgentPaneState::Working);
    let text = session.text(false).unwrap_or_default();
    let all = if reader.wants_text() {
        Some(session.text_tail(200_000).unwrap_or_default())
    } else if working || reader.is_streaming() {
        Some(session.text_tail(16_384).unwrap_or_default())
    } else {
        None
    };
    let columns = session.size().cols.into();
    if let Some(key) = reader.screen(&text, all.as_deref(), columns, blocked, working) {
        press(&mut app.ws, pane, key);
    }
}

fn press_send_keys(ws: &mut Workspace, pane: PaneId, keys: &[SendKey]) {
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
            if let Err(err) = ws.key(pane, &event) {
                log::warn!("send now to an agent: {err}");
            }
        }
    }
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
