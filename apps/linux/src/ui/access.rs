//! What an agent in a koppi asks the user for (`docs/read.md`), as a card over its terminal. The
//! agent waits for the answer, so its pane counts as one that needs the user, in each space.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{glib, pango};
use pytty_core::{BlockedKind, PaneId, PaneStatus, ProgramState, ProgramStatusReport, Workspace};
use pytty_read::Session;
use pytty_read::access::{Access, Question, questions};
use serde_json::Value;

use super::app::{PyTTYApplication, with_ws};

/// The status record of a question (OSC 7501 has the same ids).
const RECORD: &str = "koppi";
/// A terminal can get its connection with no event.
const LOOK_AGAIN: Duration = Duration::from_secs(3);
/// A click that was on its way to something else is no answer.
const GUARD: Duration = Duration::from_millis(500);
const WIDEST: i32 = 620;
const HIGHEST_COMMAND: i32 = 260;

/// The session that a watch is for: the connection by its address, and the id.
type Key = (usize, String);

struct Watch {
    key: Key,
    access: Access,
    questions: Vec<Question>,
    problem: Option<String>,
}

#[derive(Default)]
struct Watches {
    panes: HashMap<PaneId, Watch>,
    /// The revision of the agents list, and when it was read.
    seen: Option<(u64, Instant)>,
    /// An agent has no session of `tyttyy` (yet).
    is_missing: bool,
}

thread_local! {
    static WATCHES: RefCell<Watches> = RefCell::default();
    static CARDS: RefCell<HashMap<PaneId, Weak<AccessCard>>> = RefCell::default();
}

/// Whether nothing but a question to the koppi blocks the pane.
pub fn is_only_block(status: &PaneStatus) -> bool {
    let mut blocked = status
        .records
        .iter()
        .filter(|record| record.state == ProgramState::Blocked)
        .peekable();
    blocked.peek().is_some() && blocked.all(|record| record.id.as_deref() == Some(RECORD))
}

/// The panes with an agent, also in the spaces that do not show.
fn agent_panes(ws: &Workspace) -> Vec<PaneId> {
    let mut panes = Vec::new();
    for window in ws.windows() {
        panes.extend(ws.pinned_panes(window));
        for space in ws.spaces(window).into_iter().flat_map(|w| w.spaces) {
            panes.extend(ws.panes_of_space(space.id));
        }
    }
    panes.retain(|&pane| ws.agent_pane(pane).is_some());
    panes
}

/// Watches the agents that are there now. Cheap when nothing changed.
pub fn sync() {
    let revision = with_ws(|ws| ws.agent_panes_revision());
    let is_same = WATCHES.with_borrow(|watches| {
        watches.seen.is_some_and(|(seen, at)| {
            seen == revision && !(watches.is_missing && at.elapsed() > LOOK_AGAIN)
        })
    });
    if is_same {
        return;
    }
    let mut is_missing = false;
    let mut agents = HashMap::new();
    with_ws(|ws| {
        for pane in agent_panes(ws) {
            match ws
                .session(pane)
                .and_then(pytty_core::Session::tyttyy_connection)
            {
                Some((connection, id)) => {
                    agents.insert(pane, Session { connection, id });
                }
                None => is_missing = true,
            }
        }
    });
    let gone = WATCHES.with_borrow_mut(|watches| {
        watches.seen = Some((revision, Instant::now()));
        watches.is_missing = is_missing;
        let mut gone = Vec::new();
        watches.panes.retain(|pane, watch| {
            let stays = agents.get(pane).is_some_and(|now| key(now) == watch.key);
            if !stays && !watch.questions.is_empty() {
                gone.push(*pane);
            }
            stays
        });
        for (pane, session) in agents {
            watches.panes.entry(pane).or_insert_with(|| {
                let key = key(&session);
                let from = key.clone();
                let access = Access::open(Box::new(session), move |state| {
                    let from = from.clone();
                    glib::MainContext::default().invoke(move || news(pane, &from, state));
                });
                Watch {
                    key,
                    access,
                    questions: Vec::new(),
                    problem: None,
                }
            });
        }
        gone
    });
    for pane in gone {
        report(pane, None);
        draw(pane);
    }
}

fn key(session: &Session) -> Key {
    (
        Arc::as_ptr(&session.connection) as usize,
        session.id.clone(),
    )
}

/// The koppi of `pane` has another state.
fn news(pane: PaneId, from: &Key, state: Option<Value>) {
    let now = questions(state.as_ref());
    let first = now.first().cloned();
    let was = WATCHES.with_borrow_mut(|watches| {
        let watch = watches.panes.get_mut(&pane)?;
        if watch.key != *from || watch.questions == now {
            return None;
        }
        watch.problem = None;
        Some(std::mem::replace(&mut watch.questions, now.clone()))
    });
    let Some(was) = was else {
        return;
    };
    report(pane, first.as_ref());
    draw(pane);
    let new = now.iter().find(|question| !was.contains(question));
    if let (Some(question), Some(app)) = (new, PyTTYApplication::get()) {
        let (tells, name) = with_ws(|ws| {
            let tells = ws.config().notifications.desktop && !ws.pane_in_view(pane);
            (tells, agent_name(ws, pane))
        });
        if tells {
            app.pane_notification(pane, &format!("{name} asks for access"), &line(question));
        }
        app.pump();
    }
}

/// The pane needs the user while there is a question.
fn report(pane: PaneId, question: Option<&Question>) {
    with_ws(|ws| {
        if let Some(session) = ws.session(pane) {
            session.report_status(ProgramStatusReport {
                id: Some(RECORD.to_owned()),
                state: match question {
                    Some(_) => ProgramState::Blocked,
                    None => ProgramState::Clear,
                },
                kind: question.map(|_| BlockedKind::Permission),
                progress: None,
                app: None,
                title: None,
                msg: question.map(line),
            });
        }
    });
}

/// A question in one line. A command stays out of it: the user reads all of that on the card.
fn line(question: &Question) -> String {
    let does = question.does();
    match (question.is_command(), question.why()) {
        (true, Some(why)) => format!("{does}: {why}"),
        (true, None) => does.to_owned(),
        (false, _) => format!("{does} {}", question.what()),
    }
}

fn agent_name(ws: &Workspace, pane: PaneId) -> String {
    let name = ws.agent_pane(pane).map(|agent| agent.name);
    match name.as_deref().and_then(pytty_read::Agent::named) {
        Some(agent) => super::read_view::agent_display_name(agent).to_owned(),
        None => name.unwrap_or_else(|| "The agent".to_owned()),
    }
}

fn draw(pane: PaneId) {
    let card = CARDS.with_borrow(|cards| cards.get(&pane).and_then(Weak::upgrade));
    if let Some(card) = card {
        card.draw();
    }
}

/// Clicks the button `title` of the card of `pane` (debug scripts).
pub fn debug_press(pane: PaneId, title: &str) -> bool {
    let card = CARDS.with_borrow(|cards| cards.get(&pane).and_then(Weak::upgrade));
    let buttons = card.and_then(|card| card.inside.last_child());
    let mut next = buttons.and_then(|buttons| buttons.first_child());
    while let Some(button) = next.and_downcast::<gtk::Button>() {
        if button.label().as_deref() == Some(title) {
            button.emit_clicked();
            return true;
        }
        next = button.next_sibling();
    }
    false
}

fn answer(pane: PaneId, question: &Question, yes: bool, always: bool) {
    let from = WATCHES.with_borrow(|watches| {
        let watch = watches.panes.get(&pane)?;
        // It can have gone while the click was on its way.
        watch
            .questions
            .contains(question)
            .then(|| watch.key.clone())
    });
    let Some(from) = from else {
        draw(pane);
        return;
    };
    WATCHES.with_borrow(|watches| {
        let done = move |problem: Option<String>| {
            glib::MainContext::default().invoke(move || {
                let is_known = WATCHES.with_borrow_mut(|watches| {
                    let watch = watches.panes.get_mut(&pane).filter(|w| w.key == from);
                    watch.map(|watch| watch.problem.clone_from(&problem))
                });
                // The question goes with the next state when it worked.
                if is_known.is_some() && problem.is_some() {
                    draw(pane);
                }
            });
        };
        watches.panes[&pane]
            .access
            .change(question.answer(yes, always), done);
    });
}

/// The first question of the agent in a pane, over its terminal.
pub struct AccessCard {
    pane: PaneId,
    root: adw::Clamp,
    inside: gtk::Box,
    shown: RefCell<Option<Question>>,
    since: Cell<Option<Instant>>,
}

impl Drop for AccessCard {
    fn drop(&mut self) {
        // Another view of the pane can be there already.
        let _ = CARDS.try_with(|cards| {
            let mut cards = cards.borrow_mut();
            if cards.get(&self.pane).is_some_and(|c| c.strong_count() == 0) {
                cards.remove(&self.pane);
            }
        });
    }
}

impl AccessCard {
    pub fn new(pane: PaneId) -> Rc<Self> {
        let inside = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .css_classes(["pytty-access"])
            .accessible_role(gtk::AccessibleRole::Group)
            .build();
        inside.set_cursor_from_name(Some("default"));
        let root = adw::Clamp::builder()
            .maximum_size(WIDEST)
            .valign(gtk::Align::Start)
            .child(&inside)
            .visible(false)
            .build();
        let card = Rc::new(Self {
            pane,
            root,
            inside,
            shown: RefCell::default(),
            since: Cell::default(),
        });
        CARDS.with_borrow_mut(|cards| cards.insert(pane, Rc::downgrade(&card)));
        card.draw();
        card
    }

    pub fn root(&self) -> &adw::Clamp {
        &self.root
    }

    fn draw(&self) {
        let (question, count, problem) = WATCHES.with_borrow(|watches| {
            watches.panes.get(&self.pane).map_or((None, 0, None), |w| {
                (
                    w.questions.first().cloned(),
                    w.questions.len(),
                    w.problem.clone(),
                )
            })
        });
        while let Some(child) = self.inside.first_child() {
            self.inside.remove(&child);
        }
        self.root.set_visible(question.is_some());
        if *self.shown.borrow() != question {
            self.since.set(Some(Instant::now()));
            self.shown.replace(question.clone());
        }
        if let Some(question) = question {
            self.fill(&question, count, problem.as_deref());
        }
    }

    fn fill(&self, question: &Question, count: usize, problem: Option<&str>) {
        let text = |text: &str, classes: &[&str]| {
            gtk::Label::builder()
                .label(text)
                .xalign(0.0)
                .wrap(true)
                .wrap_mode(pango::WrapMode::WordChar)
                .css_classes(classes.to_vec())
                .build()
        };
        let name = with_ws(|ws| agent_name(ws, self.pane));
        let mut title = format!("{name} asks for access");
        if count > 1 {
            title.push_str(&format!(" (1 of {count})"));
        }
        self.inside.append(&text(&title, &["heading"]));
        self.inside
            .update_property(&[gtk::accessible::Property::Label(&title)]);
        self.inside.append(&text(question.does(), &[]));

        // All of what a yes allows can be read here, also when it is long.
        let what = text(&question.what(), &["monospace"]);
        what.set_selectable(true);
        what.set_focusable(false);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(HIGHEST_COMMAND)
            .overlay_scrolling(false)
            .css_classes(["pytty-access-command"])
            .child(&what)
            .build();
        self.inside.append(&scroll);
        if let Some(why) = question.why() {
            self.inside
                .append(&text(&format!("Its reason: {why}"), &["dim-label"]));
        }
        if let Some(problem) = problem {
            self.inside
                .append(&text(&format!("That did not work: {problem}"), &["error"]));
        }

        let buttons = adw::WrapBox::builder()
            .child_spacing(8)
            .line_spacing(8)
            .build();
        let add = |title: &str, about: &str, yes: bool, always: bool| {
            let button = gtk::Button::builder()
                .label(title)
                .tooltip_text(about)
                .focus_on_click(false)
                .build();
            if yes && !always {
                button.add_css_class("suggested-action");
            }
            let (pane, question, since) = (self.pane, question.clone(), self.since.get());
            let all = buttons.clone();
            button.connect_clicked(move |_| {
                if since.is_some_and(|since| since.elapsed() < GUARD) {
                    return;
                }
                all.set_sensitive(false);
                answer(pane, &question, yes, always);
            });
            buttons.append(&button);
        };
        add("Allow", question.lasts(), true, false);
        if question.can_stay() {
            add("Always Allow", "Each agent in this project", true, true);
        }
        add("Do Not Allow", "The agent gets a no", false, false);
        self.inside.append(&buttons);
    }
}
