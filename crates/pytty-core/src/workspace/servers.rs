//! The server list: the machines whose `tyttyy` keeps terminal sessions, and the sessions
//! that run there, so that the user can go back to one without a command. The servers are the
//! `[[hosts]]` of the config and the hosts of `~/.ssh/config`. A server is contacted only
//! when the user picks it, on a worker thread: `ssh` can take seconds to answer or to fail.
//! [`Workspace::servers_revision`] tells the frontend to read the rows again.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::Mutex;
use pytty_pty::tyttyy::{Role, SessionLifecycle, SessionSummary, TyttyyConnection};

use super::processes::tyttyy_transport_command;
use super::{Action, Notify, PaneId, SpawnOptions, Workspace};
use crate::palette;
use crate::session::Result;

/// What picking a row of the server list does ([`Workspace::pick_server_row`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerPick {
    /// Connect to this server; the list stays open and shows its sessions when they are known.
    Connect(String),
    /// A new terminal on this server, in a new tab.
    NewSession(String),
    /// Session `id` of `host`: the pane that shows it here, else a new tab.
    Session { host: String, id: String },
    /// The row only tells something.
    Nothing,
}

/// A row of the server list ([`Workspace::server_rows`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerRow {
    pub title: String,
    pub subtitle: String,
    /// Character indices into `title` that matched the query, ascending (to embolden).
    pub matched: Vec<u32>,
    pub pick: ServerPick,
}

enum State {
    Connecting,
    Connected(Arc<TyttyyConnection>, Vec<SessionSummary>),
    Failed(String),
}

/// What the list knows about the servers that the user picked.
#[derive(Default)]
pub(super) struct Servers {
    states: Arc<Mutex<BTreeMap<String, State>>>,
    revision: Arc<AtomicU64>,
    /// The hosts of `~/.ssh/config` when the list opened.
    ssh_hosts: Vec<String>,
}

impl Workspace {
    /// The server list opens: read the names of the servers again, and the sessions of those
    /// that are connected.
    pub fn servers_start(&mut self) {
        let config = crate::config::expand_home("~/.ssh/config");
        self.servers.ssh_hosts = std::fs::read_to_string(config)
            .map(|text| ssh_config_hosts(&text))
            .unwrap_or_default();
        let connected: Vec<String> = self
            .server_names()
            .into_iter()
            .filter(|host| self.connected_server(host).is_some())
            .collect();
        for host in connected {
            self.connect_server(&host);
        }
    }

    /// A number that changes each time the rows can change: while the list shows, read them
    /// again when this number is different after [`Workspace::poll_events`].
    pub fn servers_revision(&self) -> u64 {
        self.servers.revision.load(Ordering::Acquire)
    }

    /// The rows of the server list: each server, and under a connected one its sessions and
    /// a new one. A query filters and ranks them by title and server name.
    pub fn server_rows(&self, query: &str) -> Vec<ServerRow> {
        let names = self.server_names();
        if names.is_empty() {
            return vec![row(
                "No servers",
                "Add a Host to ~/.ssh/config, or [[hosts]] to the config file",
                ServerPick::Nothing,
            )];
        }
        let states = self.servers.states.lock();
        let mut rows = Vec::new();
        for host in names {
            match states.get(&host) {
                Some(State::Connected(conn, sessions)) if conn.is_connected() => {
                    let running = sessions
                        .iter()
                        .filter(|session| session.state == SessionLifecycle::Running);
                    rows.extend(running.map(|session| {
                        let here = self.pane_of_server_session(&host, &session.id).is_some();
                        session_row(&host, session, here)
                    }));
                    rows.push(row(
                        format!("New terminal on {host}"),
                        "Runs on when pytty quits",
                        ServerPick::NewSession(host),
                    ));
                }
                Some(State::Connected(..)) => rows.push(row(
                    host.clone(),
                    "The connection was lost: connect again",
                    ServerPick::Connect(host),
                )),
                Some(State::Connecting) => {
                    rows.push(row(host, "Connecting…", ServerPick::Nothing));
                }
                Some(State::Failed(reason)) => {
                    rows.push(row(host.clone(), reason.clone(), ServerPick::Connect(host)));
                }
                None => rows.push(row(
                    host.clone(),
                    "Connect and show its sessions",
                    ServerPick::Connect(host),
                )),
            }
        }
        filter(rows, query)
    }

    /// Do what `pick` says; `target` is the pane whose window gets a new tab.
    pub fn pick_server_row(&mut self, pick: &ServerPick, target: PaneId) -> Result<()> {
        let (host, session) = match pick {
            ServerPick::Nothing => return Ok(()),
            ServerPick::Connect(host) => {
                self.connect_server(host);
                return Ok(());
            }
            ServerPick::NewSession(host) => (host, None),
            ServerPick::Session { host, id } => (host, Some(id)),
        };
        if let Some(pane) = session.and_then(|id| self.pane_of_server_session(host, id)) {
            self.focus_pane(pane);
            return self.take_keyboard(pane);
        }
        // The tab uses the connection of the list instead of a new one.
        if let Some(conn) = self.connected_server(host) {
            self.processes.tyttyy_hosts.insert(host.clone(), conn);
        }
        let spawn = SpawnOptions {
            host: Some(host.clone()),
            session: session.cloned(),
            ..SpawnOptions::default()
        };
        self.perform_with(Action::NewTab, target, &spawn)?;
        let opened = session.and_then(|id| self.pane_of_server_session(host, id));
        opened.map_or(Ok(()), |pane| self.take_keyboard(pane))
    }

    /// The user picked the session of `pane` to work in it: when another client has the
    /// keyboard (the app on another computer, or a connection that was lost), take it.
    fn take_keyboard(&self, pane: PaneId) -> Result<()> {
        match self.session(pane) {
            Some(session) if session.tyttyy_role() == Some(Role::Viewer) => session
                .tyttyy_takeover_writer()
                .map_err(crate::Error::Spawn),
            _ => Ok(()),
        }
    }

    /// The `[[hosts]]` of the config, then the hosts of `~/.ssh/config`, each once.
    fn server_names(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        self.config
            .hosts
            .iter()
            .map(|host| &host.name)
            .chain(&self.servers.ssh_hosts)
            // `ssh` would read a leading `-` as an option.
            .filter(|name| !name.is_empty() && !name.starts_with('-') && *name != "local")
            .filter(|name| seen.insert(name.as_str()))
            .cloned()
            .collect()
    }

    fn pane_of_server_session(&self, host: &str, id: &str) -> Option<PaneId> {
        self.panes
            .iter()
            .find(|(_, state)| {
                (state.session.tyttyy_running_identity())
                    .is_some_and(|(on, session)| on == host && session == id)
            })
            .map(|(pane, _)| *pane)
    }

    /// The connection to `host` of the list, or of a pane.
    fn known_server(&self, host: &str) -> Option<Arc<TyttyyConnection>> {
        let of_panes = self.processes.tyttyy_hosts.get(host).cloned();
        of_panes.or_else(|| match self.servers.states.lock().get(host) {
            Some(State::Connected(conn, _)) => Some(conn.clone()),
            _ => None,
        })
    }

    fn connected_server(&self, host: &str) -> Option<Arc<TyttyyConnection>> {
        self.known_server(host).filter(|conn| conn.is_connected())
    }

    /// Connect to `host` when needed and read its sessions, on a worker thread. A lost
    /// connection connects again, and the panes that use it go on.
    fn connect_server(&mut self, host: &str) {
        let known = self.known_server(host);
        {
            let mut states = self.servers.states.lock();
            if matches!(states.get(host), Some(State::Connecting)) {
                return;
            }
            // The sessions of a connected server stay in the list until the new ones come.
            if !known.as_ref().is_some_and(|conn| conn.is_connected())
                || !matches!(states.get(host), Some(State::Connected(..)))
            {
                states.insert(host.to_owned(), State::Connecting);
            }
        }
        self.servers.revision.fetch_add(1, Ordering::AcqRel);
        let transport = tyttyy_transport_command(
            host,
            self.config.hosts.iter().find(|h| h.name == host),
            Self::find_tyttyy().as_deref(),
            pytty_pty::in_flatpak_sandbox(),
        );
        let states = self.servers.states.clone();
        let revision = self.servers.revision.clone();
        let notifier = self.notifier.clone();
        let pending = self.notify_pending.clone();
        let name = host.to_owned();
        let work = move || {
            let state = match sessions(known, &name, transport) {
                Ok((conn, sessions)) => State::Connected(conn, sessions),
                Err(err) => {
                    log::warn!("server {name}: {err}");
                    State::Failed(failure(&err))
                }
            };
            states.lock().insert(name, state);
            revision.fetch_add(1, Ordering::AcqRel);
            if !pending.swap(true, Ordering::AcqRel) {
                notifier(Notify::Workspace);
            }
        };
        if let Err(err) = std::thread::Builder::new()
            .name("pytty-server".into())
            .spawn(work)
        {
            let state = State::Failed(err.to_string());
            self.servers.states.lock().insert(host.to_owned(), state);
        }
    }
}

fn sessions(
    known: Option<Arc<TyttyyConnection>>,
    host: &str,
    transport: Vec<String>,
) -> std::io::Result<(Arc<TyttyyConnection>, Vec<SessionSummary>)> {
    let conn = match known {
        Some(conn) => {
            if !conn.is_connected() {
                conn.reconnect()?;
            }
            conn
        }
        None => TyttyyConnection::connect(host, transport)?,
    };
    let sessions = conn.sessions()?;
    Ok((conn, sessions))
}

/// Why a server cannot be used, in one line: the last line that `ssh` or the server wrote.
fn failure(err: &std::io::Error) -> String {
    let text = err.to_string();
    let lower = text.to_lowercase();
    if lower.contains("tyttyy: command not found") || lower.contains("tyttyy: not found") {
        return "tyttyy is not installed on this server".to_owned();
    }
    if lower.contains("host key verification failed") {
        return "ssh does not know this server's key yet: connect with ssh once".to_owned();
    }
    let last = text.lines().map(str::trim).rfind(|line| !line.is_empty());
    last.unwrap_or("The connection failed").to_owned()
}

fn row(title: impl Into<String>, subtitle: impl Into<String>, pick: ServerPick) -> ServerRow {
    ServerRow {
        title: title.into(),
        subtitle: subtitle.into(),
        matched: Vec::new(),
        pick,
    }
}

fn session_row(host: &str, session: &SessionSummary, here: bool) -> ServerRow {
    let program = (session.foreground_process.as_deref())
        .or_else(|| session.command.first().map(String::as_str))
        .map(|program| program.rsplit('/').next().unwrap_or(program));
    let title = [
        session.name.as_deref(),
        Some(session.title.as_str()),
        program,
    ]
    .into_iter()
    .flatten()
    .find(|text| !text.trim().is_empty())
    .unwrap_or(&session.id);
    let place = if here {
        Some("open here")
    } else if session.has_writer {
        Some("open elsewhere")
    } else {
        None
    };
    let subtitle: Vec<&str> = [
        Some(host),
        program.filter(|program| *program != title),
        session.cwd.as_deref(),
        place,
    ]
    .into_iter()
    .flatten()
    .collect();
    let pick = ServerPick::Session {
        host: host.to_owned(),
        id: session.id.clone(),
    };
    row(title, subtitle.join(" · "), pick)
}

/// The rows whose title or server matches `query`, best first.
fn filter(rows: Vec<ServerRow>, query: &str) -> Vec<ServerRow> {
    let query = query.trim();
    if query.is_empty() {
        return rows;
    }
    let texts: Vec<String> = rows
        .iter()
        .map(|row| match &row.pick {
            ServerPick::Session { host, .. } => format!("{} {host}", row.title),
            _ => row.title.clone(),
        })
        .collect();
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    palette::rank_titles(&texts, query, |_| true)
        .into_iter()
        .map(|(index, matched)| {
            let row = rows[index].clone();
            let chars = row.title.chars().count();
            let in_title = |&at: &u32| usize::try_from(at).is_ok_and(|at| at < chars);
            ServerRow {
                matched: matched.into_iter().filter(in_title).collect(),
                ..row
            }
        })
        .collect()
}

/// The hosts that an OpenSSH client config names, in order: not the patterns (`*`, `?`,
/// `!`), and not the hosts for `git`, which give no shell. `Include` files are not read.
fn ssh_config_hosts(text: &str) -> Vec<String> {
    let mut hosts: Vec<String> = Vec::new();
    let mut block = 0;
    for line in text.lines() {
        let line = line.trim();
        let Some((key, value)) = line.split_once(|c: char| c.is_whitespace() || c == '=') else {
            continue;
        };
        let value = value.trim_start_matches(|c: char| c.is_whitespace() || c == '=');
        if key.eq_ignore_ascii_case("host") {
            block = hosts.len();
            let names = value.split_whitespace().map(|name| name.trim_matches('"'));
            for name in names.filter(|name| !name.contains(['*', '?', '!', '#'])) {
                if !name.is_empty() && !hosts.iter().any(|known| known == name) {
                    hosts.push(name.to_owned());
                }
            }
        } else if key.eq_ignore_ascii_case("match") {
            block = hosts.len();
        } else if key.eq_ignore_ascii_case("user") && value.trim() == "git" {
            hosts.truncate(block);
        }
    }
    hosts
}

#[cfg(test)]
mod tests {
    use pytty_pty::PtySize;

    use super::*;
    use crate::config::{Config, HostConfig};

    fn summary(id: &str, title: &str) -> SessionSummary {
        SessionSummary {
            id: id.to_owned(),
            name: None,
            command: vec!["/bin/bash".to_owned()],
            cwd: Some("/srv/app".to_owned()),
            size: PtySize::new(80, 24),
            tags: Vec::new(),
            created_unix_ms: 0,
            state: SessionLifecycle::Running,
            has_writer: false,
            viewer_count: 0,
            status: None,
            status_unix_ms: 0,
            offset: 0,
            title: title.to_owned(),
            foreground_process: Some("claude".to_owned()),
            echo_enabled: true,
        }
    }

    fn workspace(hosts: &[&str]) -> Workspace {
        let mut config = Config::default();
        config.hosts = hosts
            .iter()
            .map(|name| HostConfig {
                name: (*name).to_owned(),
                transport: Some(vec!["pytty-no-such-program".to_owned()]),
                ..HostConfig::default()
            })
            .collect();
        Workspace::new(config, Arc::new(|_| {})).0
    }

    #[test]
    fn the_ssh_config_gives_the_hosts_with_a_shell() {
        let text = "\
# Host commented
Host web db
    HostName 192.0.2.1
Host *
    ServerAliveInterval 30
host=\"quoted\"
  User admin
Host forge
  HostName forge.example
  User git
Host !no web* web last
Match host x
  User git
";
        assert_eq!(ssh_config_hosts(text), ["web", "db", "quoted", "last"]);
    }

    #[test]
    fn each_server_is_listed_once_and_no_name_is_an_ssh_option() {
        let mut ws = workspace(&["web", "-oProxyCommand=x", "local"]);
        ws.servers.ssh_hosts = vec!["db".into(), "web".into()];
        assert_eq!(ws.server_names(), ["web", "db"]);
        assert_eq!(
            ws.server_rows("db")[0].pick,
            ServerPick::Connect("db".into())
        );
    }

    #[test]
    fn no_server_is_a_row_that_tells_how_to_add_one() {
        let rows = workspace(&[]).server_rows("");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].pick, ServerPick::Nothing);
    }

    #[test]
    fn a_server_that_cannot_be_reached_says_why_and_can_be_picked_again() {
        let mut ws = workspace(&["web"]);
        let before = ws.servers_revision();
        ws.connect_server("web");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while matches!(ws.servers.states.lock()["web"], State::Connecting) {
            assert!(std::time::Instant::now() < deadline, "still connecting");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_ne!(ws.servers_revision(), before);
        let rows = ws.server_rows("");
        assert_eq!(rows[0].pick, ServerPick::Connect("web".into()));
        assert!(!rows[0].subtitle.is_empty());
    }

    #[test]
    fn failures_are_one_line() {
        let text = |text: &str| failure(&std::io::Error::other(text.to_owned()));
        assert_eq!(
            text("bash: line 1: tyttyy: command not found (tyttyy transport closed)"),
            "tyttyy is not installed on this server"
        );
        assert_eq!(text("banner\nPermission denied\n\n"), "Permission denied");
        assert!(text("Host key verification failed.").contains("connect with ssh once"));
    }

    #[test]
    fn a_session_row_names_the_program_and_the_place() {
        let row = session_row("web", &summary("s1", "Fix the build"), false);
        assert_eq!(row.title, "Fix the build");
        assert_eq!(row.subtitle, "web · claude · /srv/app");
        let untitled = SessionSummary {
            has_writer: true,
            ..summary("s2", "")
        };
        let row = session_row("web", &untitled, false);
        assert_eq!(row.title, "claude");
        assert_eq!(row.subtitle, "web · /srv/app · open elsewhere");
        assert!(
            session_row("web", &untitled, true)
                .subtitle
                .ends_with("open here")
        );
    }

    #[test]
    fn a_query_finds_sessions_by_server_and_marks_only_the_title() {
        let rows = vec![
            session_row("web", &summary("s1", "build"), false),
            session_row("db", &summary("s2", "backup"), false),
        ];
        let found = filter(rows, "web");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title, "build");
        assert!(found[0].matched.is_empty());
    }
}
