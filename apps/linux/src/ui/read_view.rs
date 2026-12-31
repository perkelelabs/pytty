//! `ReadView`: native Linux conversation view for coding agents (`docs/read.md`).
//!
//! Embeds `apps/web/page/read.html` in a WebKitGTK 6.0 web view using an ephemeral
//! `NetworkSession` and a custom `pytty-page://` URI scheme serving bundled assets, paired with
//! a native GTK 4 message bar backed by `ws.composer_draft` and `ws.send_composer`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use pytty_core::{AgentPaneState, KeyAction, KeyCode, KeyEvent, Mods, PaneId};
use pytty_read::{Agent, Key, Reader, SendKey, SendKeyCode, Session, Source};
use serde_json::Value;
use webkit6::prelude::*;

use super::app::{PyTTYApplication, with_ws};
use super::keys;

const SCHEME: &str = "pytty-page";
const START_URL: &str = "pytty-page://app/read.html";
const MAX_INPUT_HEIGHT: i32 = 190; // 8 lines
const STOP_GUARD: Duration = Duration::from_millis(600);
const SCREEN_COALESCE: Duration = Duration::from_millis(80);
const SCREEN_SETTLE: Duration = Duration::from_millis(500);
const MAX_WARM_VIEWS: usize = 1;
const PREWARM_DELAY: Duration = Duration::from_millis(800);
const POOL_EVICT_DELAY: Duration = Duration::from_secs(60);

fn debug_script_active() -> bool {
    static ACTIVE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ACTIVE.get_or_init(|| std::env::var_os("PYTTY_DEBUG_SCRIPT").is_some())
}

fn asset(path: &str) -> Option<(&'static str, &'static [u8])> {
    let trimmed = path.strip_prefix('/').unwrap_or(path);
    match trimmed {
        "read.html" => Some((
            "text/html; charset=utf-8",
            include_bytes!("../../../web/page/read.html"),
        )),
        "read.js" => Some((
            "text/javascript; charset=utf-8",
            include_bytes!("../../../web/page/read.js"),
        )),
        "read.css" => Some((
            "text/css; charset=utf-8",
            include_bytes!("../../../web/page/read.css"),
        )),
        "markdown.js" => Some((
            "text/javascript; charset=utf-8",
            include_bytes!("../../../web/page/markdown.js"),
        )),
        "box.js" => Some((
            "text/javascript; charset=utf-8",
            include_bytes!("../../../web/page/box.js"),
        )),
        "dom.js" => Some((
            "text/javascript; charset=utf-8",
            include_bytes!("../../../web/page/dom.js"),
        )),
        "icons/go-up.svg" => Some((
            "image/svg+xml",
            include_bytes!("../../../web/page/icons/go-up.svg"),
        )),
        "icons/go-down.svg" => Some((
            "image/svg+xml",
            include_bytes!("../../../web/page/icons/go-down.svg"),
        )),
        "icons/go-bottom.svg" => Some((
            "image/svg+xml",
            include_bytes!("../../../web/page/icons/go-bottom.svg"),
        )),
        "icons/pan-down.svg" => Some((
            "image/svg+xml",
            include_bytes!("../../../web/page/icons/pan-down.svg"),
        )),
        "icons/window-close.svg" => Some((
            "image/svg+xml",
            include_bytes!("../../../web/page/icons/window-close.svg"),
        )),
        "icons/list-add.svg" => Some((
            "image/svg+xml",
            include_bytes!("../../../web/page/icons/list-add.svg"),
        )),
        "icons/chat.svg" => Some((
            "image/svg+xml",
            include_bytes!("../../../web/page/icons/chat.svg"),
        )),
        _ => None,
    }
}

struct WarmWebView {
    web: webkit6::WebView,
    ucm: webkit6::UserContentManager,
    ready: Rc<Cell<bool>>,
    dead: Rc<Cell<bool>>,
    pool_ready_handler: RefCell<Option<glib::SignalHandlerId>>,
    pool_term_handler: RefCell<Option<glib::SignalHandlerId>>,
}

impl WarmWebView {
    fn disconnect_pool_handlers(&self) {
        if let Some(id) = self.pool_ready_handler.borrow_mut().take() {
            self.ucm.disconnect(id);
        }
        if let Some(id) = self.pool_term_handler.borrow_mut().take() {
            self.web.disconnect(id);
        }
    }
}

thread_local! {
    static SHARED_CONTEXT: RefCell<Option<webkit6::WebContext>> = const { RefCell::new(None) };
    static SHARED_SESSION: RefCell<Option<webkit6::NetworkSession>> = const { RefCell::new(None) };
    static READ_VIEWS: RefCell<HashMap<PaneId, Weak<ReadView>>> = RefCell::new(HashMap::new());
    static WARM_POOL: RefCell<Vec<WarmWebView>> = const { RefCell::new(Vec::new()) };
    static PREWARM_SCHEDULED: Cell<bool> = const { Cell::new(false) };
    static POOL_EVICT_TIMER: RefCell<Option<glib::SourceId>> = const { RefCell::new(None) };
    static SHUTTING_DOWN: Cell<bool> = const { Cell::new(false) };
}

/// O(1) check whether any `ReadView` is currently open.
pub fn has_open_views() -> bool {
    READ_VIEWS.with(|map| !map.borrow().is_empty())
}

/// O(1) screen-update notification for `pane`; early-returns when no `ReadView` is open.
pub fn notify_screen(pane: PaneId) {
    let view = READ_VIEWS.with(|map| {
        let map = map.borrow();
        if map.is_empty() {
            return None;
        }
        map.get(&pane).and_then(Weak::upgrade)
    });
    if let Some(view) = view {
        view.screen_changed();
    }
}

/// Drops pooled WebViews and prevents recycling during application shutdown.
pub fn shutdown() {
    SHUTTING_DOWN.with(|flag| flag.set(true));
    cancel_pool_eviction();
    WARM_POOL.with(|pool| {
        for entry in pool.borrow_mut().drain(..) {
            entry.disconnect_pool_handlers();
            entry.ucm.unregister_script_message_handler("read", None);
        }
    });
}

fn cancel_pool_eviction() {
    POOL_EVICT_TIMER.with(|slot| {
        if let Some(id) = slot.borrow_mut().take() {
            id.remove();
        }
    });
}

fn schedule_pool_eviction() {
    if SHUTTING_DOWN.with(Cell::get)
        || has_open_views()
        || WARM_POOL.with(|pool| pool.borrow().is_empty())
    {
        return;
    }
    cancel_pool_eviction();
    let id = glib::timeout_add_local_once(POOL_EVICT_DELAY, || {
        POOL_EVICT_TIMER.with(|slot| {
            slot.borrow_mut().take();
        });
        if has_open_views() {
            return;
        }
        WARM_POOL.with(|pool| {
            for entry in pool.borrow_mut().drain(..) {
                entry.disconnect_pool_handlers();
                entry.ucm.unregister_script_message_handler("read", None);
            }
        });
    });
    POOL_EVICT_TIMER.with(|slot| {
        slot.borrow_mut().replace(id);
    });
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn spawn_warm_web_view() -> WarmWebView {
    let ucm = webkit6::UserContentManager::new();
    ucm.register_script_message_handler("read", None);

    let web = webkit6::WebView::builder()
        .web_context(&web_context())
        .network_session(&network_session())
        .user_content_manager(&ucm)
        .hexpand(true)
        .vexpand(true)
        .build();
    web.set_background_color(&gdk::RGBA::new(0.0, 0.0, 0.0, 0.0));
    if let Some(settings) = webkit6::prelude::WebViewExt::settings(&web) {
        settings.set_enable_developer_extras(cfg!(debug_assertions));
        settings.set_enable_write_console_messages_to_stdout(false);
    }

    // Restrict navigation strictly to our bundled page URL once per WebView.
    web.connect_decide_policy(|_, decision, kind| {
        if kind == webkit6::PolicyDecisionType::NavigationAction
            && let Some(nav) = decision.downcast_ref::<webkit6::NavigationPolicyDecision>()
            && let Some(action) = nav.navigation_action()
            && let Some(req) = action.request()
            && let Some(uri) = req.uri()
            && uri.as_str() != START_URL
        {
            decision.ignore();
            return true;
        }
        false
    });

    let ready = Rc::new(Cell::new(false));
    let dead = Rc::new(Cell::new(false));
    let ready_for_msg = Rc::clone(&ready);
    let pool_ready_handler = ucm.connect_script_message_received(Some("read"), move |_, value| {
        let text = value.to_str();
        if serde_json::from_str::<Value>(&text)
            .ok()
            .is_some_and(|msg| msg["t"].as_str() == Some("ready"))
        {
            ready_for_msg.set(true);
        }
    });
    let ready_for_term = Rc::clone(&ready);
    let dead_for_term = Rc::clone(&dead);
    let pool_term_handler = web.connect_web_process_terminated(move |_, _| {
        dead_for_term.set(true);
        ready_for_term.set(false);
    });

    web.load_uri(START_URL);
    WarmWebView {
        web,
        ucm,
        ready,
        dead,
        pool_ready_handler: RefCell::new(Some(pool_ready_handler)),
        pool_term_handler: RefCell::new(Some(pool_term_handler)),
    }
}

/// Prewarms a hidden `WebView` once an agent pane is present so opening conversation mode is
/// instant without spawning WebKitGTK for terminal-only sessions.
pub fn schedule_prewarm() {
    if SHUTTING_DOWN.with(Cell::get)
        || debug_script_active()
        || gdk::Display::default().is_none()
        || has_open_views()
    {
        return;
    }
    if PREWARM_SCHEDULED.get() || WARM_POOL.with(|pool| !pool.borrow().is_empty()) {
        return;
    }
    PREWARM_SCHEDULED.set(true);
    glib::timeout_add_local_once(PREWARM_DELAY, || {
        PREWARM_SCHEDULED.set(false);
        if SHUTTING_DOWN.with(Cell::get) || has_open_views() {
            return;
        }
        let needs_spawn = WARM_POOL.with(|pool| {
            let mut pool = pool.borrow_mut();
            let mut keep = Vec::with_capacity(pool.len());
            for entry in pool.drain(..) {
                if entry.dead.get() {
                    entry.disconnect_pool_handlers();
                    entry.ucm.unregister_script_message_handler("read", None);
                } else {
                    keep.push(entry);
                }
            }
            *pool = keep;
            pool.is_empty()
        });
        if needs_spawn {
            let warm = spawn_warm_web_view();
            WARM_POOL.with(|pool| pool.borrow_mut().push(warm));
            schedule_pool_eviction();
        }
    });
}

fn acquire_web_view() -> (webkit6::WebView, webkit6::UserContentManager, bool) {
    cancel_pool_eviction();
    let acquired = WARM_POOL.with(|pool| {
        let mut pool = pool.borrow_mut();
        while let Some(entry) = pool.pop() {
            entry.disconnect_pool_handlers();
            if entry.dead.get() {
                entry.ucm.unregister_script_message_handler("read", None);
                continue;
            }
            return Some((entry.web, entry.ucm, entry.ready.get()));
        }
        None
    });
    match acquired {
        Some(pair) => pair,
        None => {
            let warm = spawn_warm_web_view();
            warm.disconnect_pool_handlers();
            (warm.web, warm.ucm, false)
        }
    }
}

fn web_context() -> webkit6::WebContext {
    SHARED_CONTEXT.with(|slot| {
        if let Some(ctx) = slot.borrow().clone() {
            return ctx;
        }
        let ctx = webkit6::WebContext::new();
        ctx.register_uri_scheme(SCHEME, |request| {
            let uri = request.uri().map(|u| u.to_string()).unwrap_or_default();
            let path = uri
                .strip_prefix("pytty-page://app/")
                .unwrap_or("")
                .split(['?', '#'])
                .next()
                .unwrap_or("");
            match asset(path) {
                Some((mime, bytes)) => {
                    let stream =
                        gio::MemoryInputStream::from_bytes(&glib::Bytes::from_static(bytes));
                    request.finish(&stream, bytes.len() as i64, Some(mime));
                }
                None => {
                    let mut err = glib::Error::new(
                        gio::IOErrorEnum::NotFound,
                        &format!("Unknown page asset: {path}"),
                    );
                    request.finish_error(&mut err);
                }
            }
        });
        slot.replace(Some(ctx.clone()));
        ctx
    })
}

fn network_session() -> webkit6::NetworkSession {
    SHARED_SESSION.with(|slot| {
        if let Some(session) = slot.borrow().clone() {
            return session;
        }
        let session = webkit6::NetworkSession::new_ephemeral();
        slot.replace(Some(session.clone()));
        session
    })
}

pub fn agent_display_name(agent: Agent) -> &'static str {
    match agent {
        Agent::Claude => "Claude",
        Agent::Codex => "Codex",
        Agent::Antigravity => "Antigravity",
    }
}

fn locale_tag() -> String {
    let lang = glib::language_names()
        .into_iter()
        .next()
        .map(|s| s.replace('_', "-"))
        .unwrap_or_else(|| "en".to_owned());
    let base = lang.split('.').next().unwrap_or("en");
    if base.is_empty() || base == "C" || base == "POSIX" {
        "en-US".to_owned()
    } else {
        base.to_owned()
    }
}

fn quote_arg(path: &str) -> String {
    if path.is_empty()
        || path.bytes().any(|b| {
            !matches!(
                b,
                b'a'..=b'z'
                    | b'A'..=b'Z'
                    | b'0'..=b'9'
                    | b'/'
                    | b'.'
                    | b'_'
                    | b'-'
                    | b':'
                    | b'@'
                    | b'+'
            )
        })
    {
        format!("'{}'", path.replace('\'', "'\\''"))
    } else {
        path.to_owned()
    }
}

fn press_key(pane: PaneId, key: Key) {
    let code = match key {
        Key::Up => KeyCode::ArrowUp,
        Key::Down => KeyCode::ArrowDown,
        Key::Enter => KeyCode::Enter,
    };
    with_ws(|ws| {
        for action in [KeyAction::Press, KeyAction::Release] {
            let event = KeyEvent {
                action,
                code,
                ..KeyEvent::default()
            };
            if let Err(err) = ws.key(pane, &event) {
                log::warn!("read answer key: {err}");
            }
        }
    });
}

fn press_send_keys(pane: PaneId, keys: &[SendKey]) {
    with_ws(|ws| {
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
                    log::warn!("read send_now key: {err}");
                }
            }
        }
    });
}

fn press_escape(pane: PaneId) {
    with_ws(|ws| {
        for action in [KeyAction::Press, KeyAction::Release] {
            let event = KeyEvent {
                action,
                code: KeyCode::Escape,
                ..KeyEvent::default()
            };
            if let Err(err) = ws.key(pane, &event) {
                log::warn!("read escape key: {err}");
            }
        }
    });
}

/// Embedded conversation view for a single pane.
pub struct ReadView {
    pub root: gtk::Box,
    id: u64,
    pane: PaneId,
    agent: Cell<Agent>,
    web: webkit6::WebView,
    ucm: webkit6::UserContentManager,
    input: gtk::TextView,
    buffer: gtk::TextBuffer,
    placeholder: gtk::Label,
    action: gtk::Button,
    reader: RefCell<Option<Reader>>,
    ready: Cell<bool>,
    web_dead: Cell<bool>,
    closed: Cell<bool>,
    recycled: Cell<bool>,
    syncing: Cell<bool>,
    working: Cell<bool>,
    screen_dirty: Cell<bool>,
    last_content_gen: Cell<Option<u64>>,
    last_blocked: Cell<bool>,
    last_working: Cell<bool>,
    last_cols: Cell<u16>,
    last_wants_text: Cell<bool>,
    last_streaming: Cell<bool>,
    last_submit: Cell<Option<Instant>>,
    waiting: RefCell<Vec<String>>,
    coalesce_timer: RefCell<Option<glib::SourceId>>,
    settle_timer: RefCell<Option<glib::SourceId>>,
    style_handlers: RefCell<Vec<glib::SignalHandlerId>>,
    ucm_handler: RefCell<Option<glib::SignalHandlerId>>,
    term_handler: RefCell<Option<glib::SignalHandlerId>>,
    on_terminal: RefCell<Option<Box<dyn Fn()>>>,
}

impl Drop for ReadView {
    fn drop(&mut self) {
        if !self.closed.get() {
            self.close_internal(false);
        }
    }
}

impl ReadView {
    pub fn new(pane: PaneId, agent: Agent, on_terminal: impl Fn() + 'static) -> Rc<Self> {
        let (web, ucm, initially_ready) = acquire_web_view();

        let name = agent_display_name(agent);
        let attach_button = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text("Attach Files")
            .focus_on_click(false)
            .valign(gtk::Align::End)
            .css_classes(["flat", "pytty-read-attach"])
            .build();
        attach_button.update_property(&[gtk::accessible::Property::Label("Attach Files")]);

        let buffer = gtk::TextBuffer::new(None);
        let input = gtk::TextView::builder()
            .buffer(&buffer)
            .wrap_mode(gtk::WrapMode::WordChar)
            .accepts_tab(false)
            .left_margin(6)
            .right_margin(6)
            .top_margin(7)
            .bottom_margin(7)
            .pixels_above_lines(2)
            .pixels_below_lines(2)
            .pixels_inside_wrap(4)
            .hexpand(true)
            .css_classes(["pytty-read-input"])
            .build();
        input.update_property(&[gtk::accessible::Property::Label(&format!(
            "Message to {name}"
        ))]);

        // External, not Automatic: a hidden overlay scrollbar still forces a 58 px min height.
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::External)
            .propagate_natural_height(true)
            .max_content_height(MAX_INPUT_HEIGHT)
            .min_content_height(36)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .child(&input)
            .css_classes(["pytty-read-scroll", "undershoot-top", "undershoot-bottom"])
            .build();

        let placeholder = gtk::Label::builder()
            .label(format!("Message to {name}"))
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .margin_start(6)
            .margin_end(6)
            .valign(gtk::Align::Center)
            .can_target(false)
            .css_classes(["pytty-read-placeholder"])
            .build();

        let input_overlay = gtk::Overlay::builder().hexpand(true).child(&scroll).build();
        input_overlay.add_overlay(&placeholder);

        let action = gtk::Button::builder()
            .icon_name("pytty-send-symbolic")
            .tooltip_text("Send (Enter; Shift+Enter for newline; Ctrl+Enter sends now)")
            .focus_on_click(false)
            .valign(gtk::Align::End)
            .sensitive(false)
            .css_classes(["suggested-action", "pytty-read-action"])
            .build();
        action.update_property(&[gtk::accessible::Property::Label("Send")]);

        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .hexpand(true)
            .vexpand(false)
            .css_classes(["pytty-read-card"])
            .build();
        card.append(&attach_button);
        card.append(&input_overlay);
        card.append(&action);

        // Matching tightening threshold turns off AdwClamp easing so it mirrors CSS max-width.
        let dock = adw::Clamp::builder()
            .maximum_size(780)
            .tightening_threshold(780)
            .unit(adw::LengthUnit::Sp)
            .child(&card)
            .build();

        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(0)
            .hexpand(true)
            .vexpand(true)
            .css_classes(["pytty-read-root"])
            .build();
        root.append(&web);
        root.append(&dock);

        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let view = Rc::new(Self {
            root,
            id,
            pane,
            agent: Cell::new(agent),
            web,
            ucm,
            input,
            buffer,
            placeholder,
            action,
            reader: RefCell::new(None),
            ready: Cell::new(initially_ready),
            web_dead: Cell::new(false),
            closed: Cell::new(false),
            recycled: Cell::new(false),
            syncing: Cell::new(false),
            working: Cell::new(false),
            screen_dirty: Cell::new(false),
            last_content_gen: Cell::new(None),
            last_blocked: Cell::new(false),
            last_working: Cell::new(false),
            last_cols: Cell::new(0),
            last_wants_text: Cell::new(false),
            last_streaming: Cell::new(false),
            last_submit: Cell::new(None),
            waiting: RefCell::new(Vec::new()),
            coalesce_timer: RefCell::new(None),
            settle_timer: RefCell::new(None),
            style_handlers: RefCell::new(Vec::new()),
            ucm_handler: RefCell::new(None),
            term_handler: RefCell::new(None),
            on_terminal: RefCell::new(Some(Box::new(on_terminal))),
        });

        READ_VIEWS.with(|map| {
            map.borrow_mut().insert(pane, Rc::downgrade(&view));
        });
        view.connect_signals(&attach_button, &card);
        view.sync_draft();
        if initially_ready {
            view.send_look();
            view.open_page();
        }
        view.start_reader();
        view
    }

    pub fn agent(&self) -> Agent {
        self.agent.get()
    }

    pub fn set_agent(self: &Rc<Self>, agent: Agent) {
        if self.agent.replace(agent) == agent {
            return;
        }
        let name = agent_display_name(agent);
        self.placeholder.set_label(&format!("Message to {name}"));
        self.input
            .update_property(&[gtk::accessible::Property::Label(&format!(
                "Message to {name}"
            ))]);
        self.start_reader();
        if self.ready.get() {
            self.open_page();
        }
    }

    pub fn grab_focus(&self) {
        self.input.grab_focus();
    }

    pub fn contains(&self, widget: &gtk::Widget) -> bool {
        widget == self.root.upcast_ref::<gtk::Widget>() || widget.is_ancestor(&self.root)
    }

    pub fn close(&self) {
        self.close_internal(true);
    }

    fn close_internal(&self, allow_recycle: bool) {
        if self.closed.replace(true) {
            return;
        }
        READ_VIEWS.with(|map| {
            let mut map = map.borrow_mut();
            if map
                .get(&self.pane)
                .and_then(Weak::upgrade)
                .is_none_or(|v| v.id == self.id)
            {
                map.remove(&self.pane);
            }
        });
        if gdk::Display::default().is_some() {
            let style = adw::StyleManager::default();
            for handler in self.style_handlers.borrow_mut().drain(..) {
                style.disconnect(handler);
            }
        } else {
            self.style_handlers.borrow_mut().clear();
        }
        if let Some(id) = self.ucm_handler.borrow_mut().take() {
            self.ucm.disconnect(id);
        }
        if let Some(id) = self.term_handler.borrow_mut().take() {
            self.web.disconnect(id);
        }
        self.cancel_timers();
        self.reader.borrow_mut().take();
        self.waiting.borrow_mut().clear();
        if allow_recycle {
            self.root.remove(&self.web);
        }

        let can_recycle = allow_recycle
            && !SHUTTING_DOWN.with(Cell::get)
            && gdk::Display::default().is_some()
            && !self.web_dead.get()
            && self.ready.get()
            && WARM_POOL.with(|pool| pool.borrow().len() < MAX_WARM_VIEWS);
        if can_recycle {
            self.recycled.set(true);
            self.web.evaluate_javascript(
                "window.pyttyRead && window.pyttyRead.close && window.pyttyRead.close();",
                None,
                None,
                gio::Cancellable::NONE,
                |_| {},
            );
            let ready = Rc::new(Cell::new(true));
            let dead = Rc::new(Cell::new(false));
            let ready_for_term = Rc::clone(&ready);
            let dead_for_term = Rc::clone(&dead);
            let pool_term_handler = self.web.connect_web_process_terminated(move |_, _| {
                dead_for_term.set(true);
                ready_for_term.set(false);
            });
            WARM_POOL.with(|pool| {
                pool.borrow_mut().push(WarmWebView {
                    web: self.web.clone(),
                    ucm: self.ucm.clone(),
                    ready,
                    dead,
                    pool_ready_handler: RefCell::new(None),
                    pool_term_handler: RefCell::new(Some(pool_term_handler)),
                });
            });
            schedule_pool_eviction();
        } else if !self.recycled.get() {
            self.ucm.unregister_script_message_handler("read", None);
        }
    }

    pub fn screen_changed(self: &Rc<Self>) {
        if self.closed.get() {
            return;
        }
        if !self.root.is_mapped() {
            self.screen_dirty.set(true);
            return;
        }
        if let Some(id) = self.settle_timer.borrow_mut().take() {
            id.remove();
        }
        let weak = Rc::downgrade(self);
        let settle = glib::timeout_add_local_once(SCREEN_SETTLE, move || {
            if let Some(view) = weak.upgrade() {
                view.settle_timer.borrow_mut().take();
                view.push_screen();
            }
        });
        self.settle_timer.replace(Some(settle));

        if self.coalesce_timer.borrow().is_some() {
            return;
        }
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local_once(SCREEN_COALESCE, move || {
            if let Some(view) = weak.upgrade() {
                view.coalesce_timer.borrow_mut().take();
                view.push_screen();
            }
        });
        self.coalesce_timer.replace(Some(timer));
    }

    fn cancel_timers(&self) {
        if let Some(id) = self.coalesce_timer.borrow_mut().take() {
            id.remove();
        }
        if let Some(id) = self.settle_timer.borrow_mut().take() {
            id.remove();
        }
    }

    fn start_reader(self: &Rc<Self>) {
        self.reader.borrow_mut().take();
        if self.closed.get() {
            return;
        }
        self.working.set(false);
        self.last_content_gen.set(None);
        self.sync_action();
        let pane = self.pane;
        let agent = self.agent.get();
        let source = with_ws(|ws| {
            ws.session(pane)
                .and_then(pytty_core::Session::tyttyy_connection)
                .map(|(connection, id)| -> Box<dyn Source> { Box::new(Session { connection, id }) })
        });
        let id = self.id;
        let reader = Reader::open(pane.get(), agent, source, move |msg| {
            let working_update =
                (msg["t"].as_str() == Some("read_status")).then(|| !msg["work"].is_null());
            let text = msg.to_string();
            glib::MainContext::default().invoke(move || {
                let view = READ_VIEWS.with(|map| map.borrow().get(&pane).and_then(Weak::upgrade));
                if let Some(view) = view
                    && view.id == id
                {
                    view.deliver_message(text, working_update);
                }
            });
        });
        self.reader.replace(Some(reader));
        self.push_screen();
    }

    fn push_screen(&self) {
        if self.closed.get() {
            return;
        }
        if !self.root.is_mapped() {
            self.screen_dirty.set(true);
            return;
        }
        let reader_ref = self.reader.borrow();
        let Some(reader) = reader_ref.as_ref() else {
            return;
        };
        let wants_text = reader.wants_text();
        let is_streaming = reader.is_streaming();
        let pane = self.pane;
        let snapshot = with_ws(|ws| {
            let session = ws.session(pane)?;
            let content_gen = session.content_generation();
            let state = ws.agent_pane(pane).map(|a| a.state);
            // The page has a card for what the agent asks of its koppi.
            let blocked = state == Some(AgentPaneState::Blocked)
                && !super::access::is_only_block(&session.status());
            let working = state == Some(AgentPaneState::Working);
            let columns = session.size().cols;
            if self.last_content_gen.get() == Some(content_gen)
                && self.last_blocked.get() == blocked
                && self.last_working.get() == working
                && self.last_cols.get() == columns
                && self.last_wants_text.get() == wants_text
                && self.last_streaming.get() == is_streaming
            {
                return None;
            }
            self.last_content_gen.set(Some(content_gen));
            self.last_blocked.set(blocked);
            self.last_working.set(working);
            self.last_cols.set(columns);
            self.last_wants_text.set(wants_text);
            self.last_streaming.set(is_streaming);
            let text = session.text(false).unwrap_or_default();
            let all = if wants_text {
                Some(session.text_tail(200_000).unwrap_or_default())
            } else if working || is_streaming {
                Some(session.text_tail(16_384).unwrap_or_default())
            } else {
                None
            };
            Some((text, all, usize::from(columns), blocked, working))
        });
        let key = snapshot.and_then(|(text, all, columns, blocked, working)| {
            reader.screen(&text, all.as_deref(), columns, blocked, working)
        });
        drop(reader_ref);
        if let Some(key) = key {
            press_key(pane, key);
        }
    }

    fn deliver_message(&self, json_text: String, working_update: Option<bool>) {
        if self.closed.get() {
            return;
        }
        if let Some(working) = working_update
            && self.working.replace(working) != working
        {
            self.sync_action();
        }
        if !self.ready.get() {
            self.waiting.borrow_mut().push(json_text);
            return;
        }
        self.eval_message(&json_text);
    }

    fn send_look(&self) {
        let style = adw::StyleManager::default();
        let dark = style.is_dark();
        let look = serde_json::json!({
            "dark": dark,
            "accent": style.accent_color_rgba().to_str().as_str(),
            "link": style.accent_color().to_standalone_rgba(dark).to_str().as_str(),
            "contrast": style.is_high_contrast(),
        });
        let js = format!("window.pyttyRead && window.pyttyRead.look({look});");
        self.web
            .evaluate_javascript(&js, None, None, gio::Cancellable::NONE, |_| {});
    }

    fn open_page(&self) {
        let name = serde_json::to_string(agent_display_name(self.agent.get()))
            .unwrap_or_else(|_| "\"Agent\"".to_owned());
        let locale =
            serde_json::to_string(&locale_tag()).unwrap_or_else(|_| "\"en-US\"".to_owned());
        let js = format!("window.pyttyRead && window.pyttyRead.open({name}, {locale});");
        self.web
            .evaluate_javascript(&js, None, None, gio::Cancellable::NONE, |_| {});
    }

    fn eval_message(&self, json_text: &str) {
        if let Ok(quoted) = serde_json::to_string(json_text) {
            let js = format!("window.pyttyRead && window.pyttyRead.message(JSON.parse({quoted}));");
            self.web
                .evaluate_javascript(&js, None, None, gio::Cancellable::NONE, |_| {});
        }
    }

    fn eval_sent(&self, text: &str) {
        if let Ok(quoted) = serde_json::to_string(text) {
            let js = format!("window.pyttyRead && window.pyttyRead.sent({quoted});");
            self.web
                .evaluate_javascript(&js, None, None, gio::Cancellable::NONE, |_| {});
        }
    }

    fn connect_signals(self: &Rc<Self>, attach_button: &gtk::Button, card: &gtk::Box) {
        let weak = Rc::downgrade(self);
        self.root.connect_map(move |_| {
            if let Some(view) = weak.upgrade()
                && view.screen_dirty.replace(false)
            {
                view.push_screen();
            }
        });
        // Keep the web page synchronized with Adwaita dark/light, accent, and contrast settings.
        let style = adw::StyleManager::default();
        let mut handlers = self.style_handlers.borrow_mut();
        let weak = Rc::downgrade(self);
        handlers.push(style.connect_dark_notify(move |_| {
            if let Some(view) = weak.upgrade()
                && view.ready.get()
            {
                view.send_look();
            }
        }));
        let weak = Rc::downgrade(self);
        handlers.push(style.connect_accent_color_notify(move |_| {
            if let Some(view) = weak.upgrade()
                && view.ready.get()
            {
                view.send_look();
            }
        }));
        let weak = Rc::downgrade(self);
        handlers.push(style.connect_high_contrast_notify(move |_| {
            if let Some(view) = weak.upgrade()
                && view.ready.get()
            {
                view.send_look();
            }
        }));
        drop(handlers);

        // Clicking card padding focuses the text field so there are no dead zones.
        let card_click = gtk::GestureClick::new();
        let weak = Rc::downgrade(self);
        card_click.connect_released(move |_, _, _, _| {
            if let Some(view) = weak.upgrade() {
                view.input.grab_focus();
            }
        });
        card.add_controller(card_click);
        let weak = Rc::downgrade(self);
        let term_handler = self.web.connect_web_process_terminated(move |web, _| {
            if let Some(view) = weak.upgrade()
                && !view.closed.get()
            {
                view.web_dead.set(true);
                view.ready.set(false);
                web.load_uri(START_URL);
                view.start_reader();
            }
        });
        self.term_handler.replace(Some(term_handler));

        let weak = Rc::downgrade(self);
        let ucm_handler =
            self.ucm
                .connect_script_message_received(Some("read"), move |_, value| {
                    let Some(view) = weak.upgrade() else {
                        return;
                    };
                    if view.closed.get() {
                        return;
                    }
                    let text = value.to_str();
                    view.handle_page_message(&text);
                });
        self.ucm_handler.replace(Some(ucm_handler));

        let weak = Rc::downgrade(self);
        self.buffer.connect_changed(move |_| {
            if let Some(view) = weak.upgrade() {
                let text = view.text();
                view.placeholder.set_visible(text.is_empty());
                view.sync_action();
                if !view.syncing.get() {
                    let pane = view.pane;
                    with_ws(|ws| ws.set_composer_draft(pane, text));
                }
            }
        });

        let weak = Rc::downgrade(self);
        self.action.connect_clicked(move |_| {
            if let Some(view) = weak.upgrade() {
                if view.working.get() && view.text().trim().is_empty() {
                    let guarded = view
                        .last_submit
                        .get()
                        .is_some_and(|at| at.elapsed() < STOP_GUARD);
                    if !guarded {
                        press_escape(view.pane);
                    }
                } else {
                    view.submit(false);
                }
            }
        });

        let weak = Rc::downgrade(self);
        attach_button.connect_clicked(move |btn| {
            let Some(view) = weak.upgrade() else {
                return;
            };
            let dialog = gtk::FileDialog::builder().title("Attach Files").build();
            let window = btn.root().and_downcast::<gtk::Window>();
            let weak_view = Rc::downgrade(&view);
            dialog.open_multiple(window.as_ref(), gio::Cancellable::NONE, move |res| {
                let Ok(files) = res else {
                    return;
                };
                let Some(view) = weak_view.upgrade() else {
                    return;
                };
                let mut paths = Vec::new();
                for i in 0..files.n_items() {
                    if let Some(file) = files.item(i).and_downcast::<gio::File>()
                        && let Some(path) = file.path()
                    {
                        paths.push(quote_arg(&path.to_string_lossy()));
                    }
                }
                if !paths.is_empty() {
                    view.insert_text(&format!("{} ", paths.join(" ")));
                }
            });
        });

        // Capture-phase key handling for Enter, Shift+Enter, Ctrl+Enter, Escape, and clipboard.
        let key_ctl = gtk::EventControllerKey::new();
        key_ctl.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        key_ctl.connect_key_pressed(move |ctl, keyval, _, mods| {
            let Some(view) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let is_enter = matches!(keyval, gdk::Key::Return | gdk::Key::KP_Enter);
            let clean_mods = mods
                & (gdk::ModifierType::CONTROL_MASK
                    | gdk::ModifierType::ALT_MASK
                    | gdk::ModifierType::SUPER_MASK
                    | gdk::ModifierType::SHIFT_MASK);

            if keyval == gdk::Key::Escape && clean_mods.is_empty() {
                press_escape(view.pane);
                return glib::Propagation::Stop;
            }
            if is_enter && clean_mods.is_empty() {
                view.submit(false);
                return glib::Propagation::Stop;
            }
            if is_enter && clean_mods == gdk::ModifierType::CONTROL_MASK {
                view.submit(true);
                return glib::Propagation::Stop;
            }
            if is_enter && clean_mods == gdk::ModifierType::SHIFT_MASK {
                return glib::Propagation::Proceed;
            }
            if let Some(event) = ctl
                .current_event()
                .and_then(|e| e.downcast::<gdk::KeyEvent>().ok())
            {
                let key = keys::key_event(&event, KeyAction::Press);
                if let Some(action) = with_ws(|ws| ws.lookup_key(&key)) {
                    match action {
                        pytty_core::Action::Copy => {
                            view.input.emit_by_name::<()>("copy-clipboard", &[]);
                            return glib::Propagation::Stop;
                        }
                        pytty_core::Action::Paste => {
                            view.input.emit_by_name::<()>("paste-clipboard", &[]);
                            return glib::Propagation::Stop;
                        }
                        pytty_core::Action::SelectAll => {
                            let (start, end) = view.buffer.bounds();
                            view.buffer.select_range(&start, &end);
                            return glib::Propagation::Stop;
                        }
                        _ => {}
                    }
                }
            }
            glib::Propagation::Proceed
        });
        self.input.add_controller(key_ctl);

        let focus_ctl = gtk::EventControllerFocus::new();
        let pane = self.pane;
        focus_ctl.connect_enter(move |_| {
            let already =
                with_ws(|ws| ws.window_of(pane).and_then(|w| ws.focused_pane(w)) == Some(pane));
            if !already {
                with_ws(|ws| ws.focus_pane(pane));
                if let Some(app) = PyTTYApplication::get() {
                    app.pump();
                }
            }
        });
        self.input.add_controller(focus_ctl);
    }

    fn handle_page_message(self: &Rc<Self>, raw: &str) {
        let Ok(msg) = serde_json::from_str::<Value>(raw) else {
            return;
        };
        match msg["t"].as_str() {
            Some("ready") => {
                self.web_dead.set(false);
                self.ready.set(true);
                self.send_look();
                self.open_page();
                let waiting: Vec<String> = self.waiting.borrow_mut().drain(..).collect();
                for each in waiting {
                    self.eval_message(&each);
                }
            }
            Some("open_link") => {
                if let Some(url) = msg["url"].as_str()
                    && (url.starts_with("http://") || url.starts_with("https://"))
                {
                    let win = self.root.root().and_downcast::<gtk::Window>();
                    gtk::UriLauncher::new(url).launch(win.as_ref(), gio::Cancellable::NONE, |_| {});
                }
            }
            Some("open_path") => {
                if let Some(path) = msg["path"].as_str() {
                    self.show_path_menu(path);
                }
            }
            Some("copy") => {
                if let Some(text) = msg["text"].as_str()
                    && let Some(display) = gdk::Display::default()
                {
                    display.clipboard().set_text(text);
                }
            }
            Some("terminal") => {
                if let Some(cb) = self.on_terminal.borrow().as_ref() {
                    cb();
                }
            }
            Some("write") => {
                self.input.grab_focus();
            }
            Some("stop") => press_escape(self.pane),
            Some("read_screen") => {
                self.last_content_gen.set(None);
                self.push_screen();
            }
            Some("read_older") => {
                if let Some(reader) = self.reader.borrow().as_ref() {
                    reader.older();
                }
            }
            Some("read_box") => {
                if let Some(reader) = self.reader.borrow().as_ref() {
                    reader.change_box(&msg);
                }
            }
            Some("read_answer") => {
                let choices: Vec<&str> = msg["choices"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                let to = msg["to"].as_u64().and_then(|v| usize::try_from(v).ok());
                let key = {
                    let reader_ref = self.reader.borrow();
                    reader_ref
                        .as_ref()
                        .and_then(|r| to.and_then(|to| r.answer(&choices, to)))
                };
                if let Some(key) = key {
                    press_key(self.pane, key);
                }
            }
            Some("read_send_now") => {
                let keys = self.reader.borrow().as_ref().and_then(Reader::send_now);
                if let Some(keys) = keys {
                    press_send_keys(self.pane, &keys);
                }
            }
            _ => {}
        }
    }

    fn show_path_menu(self: &Rc<Self>, path: &str) {
        let box_view = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .margin_top(4)
            .margin_bottom(4)
            .margin_start(4)
            .margin_end(4)
            .build();
        let header = gtk::Label::builder()
            .label(path)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .max_width_chars(44)
            .xalign(0.0)
            .margin_start(8)
            .margin_end(8)
            .margin_top(4)
            .margin_bottom(4)
            .css_classes(["dim-label", "caption"])
            .build();
        box_view.append(&header);

        let popover = gtk::Popover::builder().child(&box_view).build();
        popover.set_parent(&self.input);

        let copy_btn = gtk::Button::builder()
            .label("Copy Path")
            .halign(gtk::Align::Fill)
            .css_classes(["flat"])
            .build();
        let path_owned = path.to_owned();
        let pop_weak = popover.downgrade();
        copy_btn.connect_clicked(move |_| {
            if let Some(display) = gdk::Display::default() {
                display.clipboard().set_text(&path_owned);
            }
            if let Some(pop) = pop_weak.upgrade() {
                pop.popdown();
            }
        });
        box_view.append(&copy_btn);

        let insert_btn = gtk::Button::builder()
            .label("Add to the Message")
            .halign(gtk::Align::Fill)
            .css_classes(["flat"])
            .build();
        let path_owned = path.to_owned();
        let view_weak = Rc::downgrade(self);
        let pop_weak = popover.downgrade();
        insert_btn.connect_clicked(move |_| {
            if let Some(view) = view_weak.upgrade() {
                view.insert_text(&format!("{} ", quote_arg(&path_owned)));
            }
            if let Some(pop) = pop_weak.upgrade() {
                pop.popdown();
            }
        });
        box_view.append(&insert_btn);

        let open_btn = gtk::Button::builder()
            .label("Open File")
            .halign(gtk::Align::Fill)
            .css_classes(["flat"])
            .build();
        let path_buf = std::path::PathBuf::from(path);
        let pane = self.pane;
        let pop_weak = popover.downgrade();
        open_btn.connect_clicked(move |_| {
            if let Some(app) = PyTTYApplication::get() {
                app.open_path(pane, &path_buf);
            }
            if let Some(pop) = pop_weak.upgrade() {
                pop.popdown();
            }
        });
        box_view.append(&open_btn);

        popover.connect_closed(|pop| {
            glib::idle_add_local_once(glib::clone!(
                #[strong]
                pop,
                move || pop.unparent()
            ));
        });
        popover.popup();
    }

    fn text(&self) -> String {
        let (start, end) = self.buffer.bounds();
        self.buffer.text(&start, &end, true).into()
    }

    fn sync_draft(&self) {
        let pane = self.pane;
        let draft = with_ws(|ws| ws.composer_draft(pane).to_owned());
        self.syncing.set(true);
        self.buffer.set_text(&draft);
        let end = self.buffer.end_iter();
        self.buffer.place_cursor(&end);
        self.placeholder.set_visible(draft.is_empty());
        self.sync_action();
        self.syncing.set(false);
    }

    fn sync_action(&self) {
        let has_text = !self.text().trim().is_empty();
        let stops = self.working.get() && !has_text;
        let (icon, label, tip) = if stops {
            ("media-playback-stop-symbolic", "Stop", "Stop (Esc)")
        } else {
            (
                "pytty-send-symbolic",
                "Send",
                "Send (Enter; Shift+Enter for newline; Ctrl+Enter sends now)",
            )
        };
        self.action.set_icon_name(icon);
        self.action.set_tooltip_text(Some(tip));
        self.action
            .update_property(&[gtk::accessible::Property::Label(label)]);
        if stops {
            self.action.remove_css_class("suggested-action");
        } else {
            self.action.add_css_class("suggested-action");
        }
        self.action.set_sensitive(stops || has_text);
    }

    fn insert_text(&self, text: &str) {
        self.input.grab_focus();
        self.buffer.insert_at_cursor(text);
    }

    fn submit(&self, send_now: bool) {
        let text = self.text();
        if text.trim().is_empty() {
            if send_now {
                let keys = self.reader.borrow().as_ref().and_then(Reader::send_now);
                if let Some(keys) = keys {
                    press_send_keys(self.pane, &keys);
                }
            }
            return;
        }
        let pane = self.pane;
        let sent = with_ws(|ws| ws.send_composer(pane, &text, true));
        if let Err(err) = sent {
            log::warn!("read send: {err}");
            return;
        }
        self.last_submit.set(Some(Instant::now()));
        self.eval_sent(&text);
        self.syncing.set(true);
        self.buffer.set_text("");
        self.placeholder.set_visible(true);
        self.sync_action();
        self.syncing.set(false);
        with_ws(|ws| ws.set_composer_draft(pane, String::new()));
    }
}
