//! The app side: accept connections on a background thread, queue requests for the UI
//! thread, run them against the workspace in [`Server::process`], and answer.

use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{GenericFilePath, Listener, ListenerOptions, Stream};
use pytty_core::{
    Action, BlockedKind, ConfigValue, Direction, Notifier, Notify, OpenedTab, PaneId, ProgramState,
    ProgramStatusReport, SpaceId, SpawnOptions, Unavailable, Workspace,
};
use serde_json::{Value, json};

use crate::protocol::{
    ActivityInfo, Command, MigrateTarget, PROTOCOL_VERSION, PaneInfo, ReportKind, ReportState,
    Request, Response, SPACES_CAPABILITY, SpaceInfo, Spawn, SplitDirection, TabInfo, WindowInfo,
};

/// How long a connection waits for the UI thread before giving up on a request.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(30);

/// Something only the frontend can do, returned by [`Server::process`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppRequest {
    ToggleHotkeyWindow,
    /// Show a desktop notification.
    Notify {
        title: String,
        body: String,
    },
}

struct Pending {
    command: Command,
    reply: mpsc::Sender<Result<Value, String>>,
}

type Queue = Arc<parking_lot::Mutex<VecDeque<Pending>>>;

/// The running IPC server. Dropping it stops answering (the listener thread lives on until
/// the process exits; requests then time out).
pub struct Server {
    path: PathBuf,
    queue: Queue,
}

impl Server {
    /// Listen at [`crate::socket_path`]. Waiting requests wake the UI thread through the
    /// workspace's notifier (`Notify::Workspace`); new sessions get `PYTTY_SOCKET`. Fails
    /// with `AddrInUse` when another pytty is already serving there.
    pub fn start(ws: &mut Workspace) -> io::Result<Self> {
        let path = crate::socket_path().ok_or_else(|| io::Error::other("no home directory"))?;
        Self::start_at(path, ws)
    }

    /// Listen at `path` (a socket path, or `\\.\pipe\name` on Windows).
    pub fn start_at(path: PathBuf, ws: &mut Workspace) -> io::Result<Self> {
        let listener = bind(&path)?;
        ws.set_session_env(crate::SOCKET_ENV, &path.to_string_lossy());
        let notifier = ws.notifier();
        let queue: Queue = Arc::default();
        let accept_queue = queue.clone();
        std::thread::Builder::new()
            .name("pytty-ipc".into())
            .spawn(move || {
                for conn in listener.incoming().filter_map(Result::ok) {
                    let queue = accept_queue.clone();
                    let notifier = notifier.clone();
                    let _ = std::thread::Builder::new()
                        .name("pytty-ipc-conn".into())
                        .spawn(move || serve(conn, &queue, &notifier));
                }
            })?;
        Ok(Self { path, queue })
    }

    /// Where it listens (sessions get it as `PYTTY_SOCKET`).
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Run the queued requests against the workspace (UI thread; before `poll_events`, so
    /// their events come out of that). Returns what the frontend must do itself.
    pub fn process(&self, ws: &mut Workspace) -> Vec<AppRequest> {
        let pending: Vec<Pending> = self.queue.lock().drain(..).collect();
        let mut app = Vec::new();
        for Pending { command, reply } in pending {
            let _ = reply.send(execute(ws, command, &mut app));
        }
        app
    }
}

fn bind(path: &Path) -> io::Result<Listener> {
    // Only the user may reach the socket.
    if let Some(dir) = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty() && !cfg!(windows))
    {
        pytty_core::config::create_private_dir(dir)?;
    }
    let options = || -> io::Result<ListenerOptions<'static>> {
        let name = path
            .to_path_buf()
            .to_fs_name::<GenericFilePath>()?
            .into_owned();
        let options = ListenerOptions::new().name(name);
        #[cfg(windows)]
        let options = {
            use interprocess::os::windows::local_socket::ListenerOptionsExt;
            use interprocess::os::windows::security_descriptor::SecurityDescriptor;
            // Full access for the owner and SYSTEM, nobody else.
            let sddl = widestring::U16CString::from_str("D:P(A;;GA;;;OW)(A;;GA;;;SY)")
                .map_err(io::Error::other)?;
            options.security_descriptor(SecurityDescriptor::deserialize(&sddl)?)
        };
        Ok(options)
    };
    let listener = match options()?.create_sync() {
        Err(err) if err.kind() == io::ErrorKind::AddrInUse => {
            // A live server answers; a stale socket left by a crash does not.
            let name = path.to_path_buf().to_fs_name::<GenericFilePath>()?;
            if Stream::connect(name).is_ok() {
                return Err(err);
            }
            options()?.try_overwrite(true).create_sync()?
        }
        result => result?,
    };
    // Connecting needs write permission on the socket. (Setting the mode before bind is
    // not supported on macOS; the umask already denies others write access meanwhile.)
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(listener)
}

/// Answer the requests of one connection, in order.
fn serve(conn: Stream, queue: &Queue, notifier: &Notifier) {
    #[cfg(unix)]
    {
        // Defence in depth on top of the socket's permissions.
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        if conn
            .peer_creds()
            .ok()
            .and_then(|c| c.euid())
            .is_some_and(|uid| uid != me)
        {
            return;
        }
    }
    let mut reader = BufReader::new(conn);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        if line.trim().is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Request>(&line) {
            Err(err) => {
                let id = serde_json::from_str::<Value>(&line)
                    .ok()
                    .and_then(|v| v.get("id").and_then(Value::as_u64))
                    .unwrap_or(0);
                Response::new(id, Err(format!("bad request: {err}")))
            }
            Ok(request) if request.v != PROTOCOL_VERSION => Response::new(
                request.id,
                Err(format!(
                    "protocol version {} is not supported; this pytty speaks {PROTOCOL_VERSION}",
                    request.v
                )),
            ),
            Ok(request) => {
                let (reply, answer) = mpsc::channel();
                queue.lock().push_back(Pending {
                    command: request.command,
                    reply,
                });
                notifier(Notify::Workspace);
                let result = answer
                    .recv_timeout(ANSWER_TIMEOUT)
                    .unwrap_or_else(|_| Err("pytty did not answer in time".into()));
                Response::new(request.id, result)
            }
        };
        let Ok(mut text) = serde_json::to_string(&response) else {
            return;
        };
        text.push('\n');
        if reader.get_mut().write_all(text.as_bytes()).is_err() {
            return;
        }
    }
}

/// Run one command on the UI thread.
fn execute(
    ws: &mut Workspace,
    command: Command,
    app: &mut Vec<AppRequest>,
) -> Result<Value, String> {
    let err = |e: pytty_core::Error| e.to_string();
    match command {
        Command::Hello => Ok(json!({
            "version": pytty_version::VERSION,
            "protocol": PROTOCOL_VERSION,
            "pid": std::process::id(),
            "capabilities": [SPACES_CAPABILITY],
        })),
        Command::List => Ok(serde_json::to_value(list(ws)).map_err(|e| e.to_string())?),
        Command::Activity => Ok(serde_json::to_value(activity(ws)).map_err(|e| e.to_string())?),
        Command::NewWindow { spawn } => {
            let window = ws
                .open_window_with(None, &spawn_options(spawn))
                .map_err(err)?;
            Ok(json!({ "window": window.get(), "pane": ws.focused_pane(window).map(PaneId::get) }))
        }
        Command::NewTab { pane, space, spawn } => {
            let target = target(ws, pane)?;
            if space.is_some() {
                shows_spaces(ws)?;
            }
            // The new tab can be in a space that does not show: then it is not the tab on
            // screen.
            let space_id = space.map(SpaceId::from_raw);
            let opened = ws
                .new_tab(target, space_id, &spawn_options(spawn))
                .map_err(err)?;
            if let Some(opened) = opened {
                return Ok(opened_json(opened));
            }
            if let Some(space) = space {
                return Err(format!("no space {space}"));
            }
            // tmux makes the tab of its pane later: the answer is the tab on screen.
            let window = ws.window_of(target);
            let pane = window.and_then(|w| ws.focused_pane(w));
            let tab = pane.and_then(|pane| ws.tab_showing(pane));
            Ok(json!({
                "space": pane.and_then(|pane| ws.space_showing(pane)).map(SpaceId::get),
                "tab": tab.map(pytty_core::TabId::get),
                "pane": pane.map(PaneId::get),
            }))
        }
        Command::NewSpace { pane, name, spawn } => {
            let target = target(ws, pane)?;
            if let Some(why) = ws.action_info(Action::NewSpace, target).unavailable {
                return Err(not_available(why));
            }
            let opened = ws
                .new_space(target, &spawn_options(spawn), name)
                .map_err(err)?;
            opened
                .map(opened_json)
                .ok_or_else(|| "could not open the space".into())
        }
        Command::RenameSpace { pane, space, name } => {
            shows_spaces(ws)?;
            let space = match space {
                Some(space) => SpaceId::from_raw(space),
                None => ws.space_showing(target(ws, pane)?).ok_or("no such pane")?,
            };
            if ws.window_of_space(space).is_none() {
                return Err(format!("no space {}", space.get()));
            }
            ws.rename_space(space, name);
            Ok(Value::Null)
        }
        Command::Split {
            pane,
            direction,
            spawn,
        } => {
            let target = target(ws, pane)?;
            let direction = match direction {
                SplitDirection::Right => Direction::Right,
                SplitDirection::Down => Direction::Down,
                SplitDirection::Left => Direction::Left,
                SplitDirection::Up => Direction::Up,
            };
            if !ws
                .perform_with(Action::Split(direction), target, &spawn_options(spawn))
                .map_err(err)?
            {
                return Err("could not split the pane".into());
            }
            let pane = ws.window_of(target).and_then(|w| ws.focused_pane(w));
            Ok(json!({ "pane": pane.map(PaneId::get) }))
        }
        Command::SendText { pane, text, paste } => {
            let target = target(ws, pane)?;
            // Only to the pane addressed, also while it broadcasts input.
            let session = ws.session(target).ok_or("no such pane")?;
            if paste {
                session.paste_unchecked(&text).map_err(err)?;
            } else {
                session.write(text.as_bytes());
            }
            Ok(Value::Null)
        }
        Command::Focus { pane, space } => {
            let target = match space {
                Some(space) => {
                    shows_spaces(ws)?;
                    ws.space_pane(SpaceId::from_raw(space))
                        .ok_or_else(|| format!("no space {space}"))?
                }
                None => target(ws, pane)?,
            };
            ws.activate_pane(target);
            Ok(Value::Null)
        }
        Command::SetTitle { pane, title } => {
            let target = target(ws, pane)?;
            let tab = ws.tab_showing(target).ok_or("no such pane")?;
            ws.set_tab_title(tab, title);
            Ok(Value::Null)
        }
        Command::SetPaneTitle { pane, title } => {
            let target = target(ws, pane)?;
            ws.set_pane_reported_title(target, title).map_err(|e| {
                if e == "pane has no running program" {
                    format!("pane {} has no running program", target.get())
                } else {
                    e.to_owned()
                }
            })?;
            Ok(Value::Null)
        }
        Command::SetBadge { pane, badge } => {
            let target = target(ws, pane)?;
            ws.set_pane_badge(target, badge);
            Ok(Value::Null)
        }
        Command::SetRestoreCommand { pane, command, pid } => {
            let target = target(ws, pane)?;
            ws.set_pane_restore_command(target, command, pid)
                .map_err(str::to_owned)?;
            Ok(Value::Null)
        }
        Command::GetText { pane, scrollback } => {
            let target = target(ws, pane)?;
            let text = ws
                .session(target)
                .ok_or("no such pane")?
                .text(scrollback)
                .map_err(err)?;
            Ok(json!({ "text": text }))
        }
        Command::GetConfig { key } => {
            let options = ws.config().options();
            let options: Vec<Value> = options
                .iter()
                .filter(|o| key.as_ref().is_none_or(|k| *k == o.key))
                .map(|o| {
                    json!({
                        "key": o.key,
                        "value": to_json(&o.value),
                        "default": to_json(&o.default),
                        "title": o.title,
                        "help": o.help,
                    })
                })
                .collect();
            match (key, options.len()) {
                (Some(key), 0) => Err(format!("{key}: no such option")),
                (Some(_), _) => Ok(options.into_iter().next().unwrap_or_default()),
                (None, _) => Ok(Value::Array(options)),
            }
        }
        Command::SetConfig { key, value } => {
            let value = from_json(value)?;
            ws.set_config(&key, value).map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
        Command::Perform { pane, action } => {
            let target = target(ws, pane)?;
            let done = ws.perform_id(&action, target).map_err(err)?;
            Ok(json!({ "performed": done }))
        }
        Command::ToggleHotkeyWindow => {
            app.push(AppRequest::ToggleHotkeyWindow);
            Ok(Value::Null)
        }
        Command::Notify { title, body } => {
            app.push(AppRequest::Notify { title, body });
            Ok(Value::Null)
        }
        Command::Diagnostics { reset } => {
            serde_json::to_value(ws.diagnostics(reset)).map_err(|e| e.to_string())
        }
        Command::Report {
            pane,
            state,
            kind,
            app,
            msg,
        } => {
            let session = ws.session(target(ws, Some(pane))?).ok_or("no such pane")?;
            // No prompt and no program exit comes any more to end the record.
            if session.exit_status().is_some() {
                return Err(format!("pane {pane} has no running program"));
            }
            let state = match state {
                ReportState::Idle => ProgramState::Idle,
                ReportState::Working => ProgramState::Working,
                ReportState::Done => ProgramState::Done,
                ReportState::Blocked => ProgramState::Blocked,
                ReportState::Error => ProgramState::Error,
                ReportState::Clear => ProgramState::Clear,
            };
            let kind = kind.map(|kind| match kind {
                ReportKind::Permission => BlockedKind::Permission,
                ReportKind::Question => BlockedKind::Question,
                ReportKind::Auth => BlockedKind::Auth,
            });
            let report = ProgramStatusReport::new(state, kind, app.as_deref(), msg.as_deref())?;
            session.report_status(report);
            Ok(Value::Null)
        }
        Command::Migrate { target } => {
            let target = match target {
                MigrateTarget::Tyttyy => pytty_core::SessionBackend::Tyttyy,
                MigrateTarget::Ptyd => pytty_core::SessionBackend::Ptyd,
            };
            let report = ws.migrate_sessions(target);
            Ok(json!({
                "migrated": report.migrated,
                "skipped_already": report.skipped_already,
                "skipped_remote": report.skipped_remote,
                "failed": report.failed,
            }))
        }
    }
}

/// The pane a request names, else the focused pane of the focused (or first) window.
fn target(ws: &Workspace, pane: Option<u64>) -> Result<PaneId, String> {
    match pane {
        Some(id) => {
            let pane = PaneId::from_raw(id);
            ws.session(pane)
                .map(|_| pane)
                .ok_or_else(|| format!("no pane {id}"))
        }
        None => ws
            .focused_window()
            .or_else(|| ws.windows().first().copied())
            .and_then(|w| ws.focused_pane(w))
            .ok_or_else(|| "no window is open".into()),
    }
}

/// The answer of `new-tab` and `new-space`: the ids of what opened.
fn opened_json(opened: OpenedTab) -> Value {
    json!({
        "space": opened.space.get(),
        "tab": opened.tab.get(),
        "pane": opened.pane.get(),
    })
}

/// The error of a space command that cannot run.
fn not_available(why: Unavailable) -> String {
    match why {
        Unavailable::NoSpaces => "not available: this pytty does not show spaces yet".into(),
        why => format!("not available: {why}"),
    }
}

/// The space commands need a frontend that shows spaces.
fn shows_spaces(ws: &Workspace) -> Result<(), String> {
    if ws.shows_spaces() {
        Ok(())
    } else {
        Err(not_available(Unavailable::NoSpaces))
    }
}

fn panes_of(tab: &pytty_core::TabSnapshot) -> Vec<PaneId> {
    tab.nodes
        .iter()
        .filter_map(|node| match node.kind {
            pytty_core::LayoutNodeKind::Pane(pane) => Some(pane),
            pytty_core::LayoutNodeKind::Split { .. } => None,
        })
        .collect()
}

fn list(ws: &Workspace) -> Vec<WindowInfo> {
    let focused_window = ws.focused_window();
    ws.windows()
        .into_iter()
        .filter_map(|window| Some((ws.snapshot(window)?, ws.spaces(window)?)))
        .map(|(snapshot, all)| {
            let pane_info = |tab: &pytty_core::TabSnapshot, pane: PaneId| {
                let session = ws.session(pane)?;
                let size = session.size();
                let agent = ws.agent_pane(pane);
                Some(PaneInfo {
                    id: pane.get(),
                    title: ws.pane_title(pane),
                    focused: tab.focused == pane,
                    pinned: snapshot.pinned.contains(&pane),
                    cwd: session.cwd().map(|c| c.path.to_string_lossy().into_owned()),
                    pid: session.child_pid(),
                    columns: size.cols,
                    rows: size.rows,
                    profile: ws.pane_profile(pane).map(str::to_owned),
                    badge: ws.pane_badge(pane).map(str::to_owned),
                    prompt_marks: ws.pane_reports_prompts(pane),
                    agent_state: agent.as_ref().map(|a| a.state.id().to_owned()),
                    agent: agent.map(|a| a.name),
                })
            };
            let spaces = all.spaces.iter().enumerate();
            // One flat list of the tabs of all spaces: a client from before the spaces
            // reads all tabs, and `active` is the one tab on screen.
            let tabs = spaces.clone().flat_map(|(at, space)| {
                let on_screen = at == all.active_space;
                let pane_info = &pane_info;
                space.tabs.iter().enumerate().map(move |(index, tab)| {
                    let active_in_space = index == space.active_tab;
                    let panes = panes_of(tab).into_iter();
                    TabInfo {
                        id: tab.id.get(),
                        title: tab.title.clone(),
                        active: on_screen && active_in_space,
                        space: Some(space.id.get()),
                        active_in_space,
                        panes: panes.filter_map(|pane| pane_info(tab, pane)).collect(),
                    }
                })
            });
            WindowInfo {
                id: snapshot.id.get(),
                focused: focused_window == Some(snapshot.id),
                sidebar: ws.sidebar_shown(snapshot.id),
                tabs: tabs.collect(),
                spaces: spaces
                    .map(|(at, space)| SpaceInfo {
                        id: space.id.get(),
                        name: space.name.clone(),
                        machine: space.machine.clone(),
                        number: space.number,
                        active: at == all.active_space,
                        status: ws
                            .space_state(snapshot.id, space.id)
                            .map(|state| state.id().to_owned()),
                    })
                    .collect(),
            }
        })
        .collect()
}

fn activity(ws: &Workspace) -> Vec<ActivityInfo> {
    ws.activity()
        .into_iter()
        .map(|entry| ActivityInfo {
            pane: entry.pane.get(),
            window: entry.window.get(),
            tab: entry.tab.map(|tab| tab.get()),
            space: entry.space.map(|space| space.get()),
            group: entry.group.id().to_owned(),
            subtitle: entry.subtitle(),
            title: entry.title,
            cwd: entry.cwd.map(|cwd| cwd.to_string_lossy().into_owned()),
        })
        .collect()
}

fn spawn_options(spawn: Spawn) -> SpawnOptions {
    SpawnOptions {
        cwd: spawn.cwd.map(PathBuf::from),
        command: spawn.command,
        profile: spawn.profile,
        env: spawn.env.into_iter().collect(),
        env_remove: spawn.env_remove,
        host: spawn.host,
        session: spawn.session,
        viewer: spawn.viewer,
    }
}

fn to_json(value: &ConfigValue) -> Value {
    match value {
        ConfigValue::Unset => Value::Null,
        ConfigValue::Bool(b) => json!(b),
        ConfigValue::Integer(i) => json!(i),
        ConfigValue::Float(f) => json!(f),
        ConfigValue::Text(s) => json!(s),
        ConfigValue::List(items) => json!(items),
        ConfigValue::Table(pairs) => {
            Value::Object(pairs.iter().map(|(k, v)| (k.clone(), to_json(v))).collect())
        }
    }
}

fn from_json(value: Value) -> Result<ConfigValue, String> {
    Ok(match value {
        Value::Null => ConfigValue::Unset,
        Value::Bool(b) => ConfigValue::Bool(b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => ConfigValue::Integer(i),
            None => ConfigValue::Float(n.as_f64().ok_or("number out of range")?),
        },
        Value::String(s) => ConfigValue::Text(s),
        Value::Array(items) => ConfigValue::List(
            items
                .into_iter()
                .map(|v| match v {
                    Value::String(s) => Ok(s),
                    other => Err(format!("expected strings in the list, got {other}")),
                })
                .collect::<Result<_, _>>()?,
        ),
        Value::Object(_) => return Err("tables are edited in the config file".into()),
    })
}
