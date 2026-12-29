//! pytty as a web page. A browser draws the panes with the renderer of pytty
//! (`apps/web/client`) and everything around them with `apps/web/page`.
//!
//! Each frontend has a [`Web`] next to its workspace and calls [`Web::poll`] in the place of
//! [`Workspace::poll_events`]. All work on the workspace happens in that call: the threads for
//! the network only send messages, and wake the frontend through the notifier of the workspace.

mod access;
mod app;
mod dictation;
mod forward;
mod http;
mod page;
mod port;
mod server;
mod socket;
mod state;
mod upload;
mod wake;
mod wrist;

use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use pytty_core::{Workspace, WorkspaceEvent};

use access::Machines;
use app::App;
use forward::Links;
use port::Port;
use server::{Door, Server};
use wake::Wake;

/// Another program can have the port for a moment, such as the pytty that this one replaces.
const RETRY: Duration = Duration::from_secs(5);

/// What the program sets, in the place of the config.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// The folder of the page; else [`page_folder`].
    pub page: Option<PathBuf>,
    /// The page is on, whatever the config says.
    pub on: bool,
    pub port: Option<u16>,
    /// Every program and user of this computer gets in: for tests.
    pub anyone: bool,
    /// Nobody sees the windows of this pytty, so its colours follow the browser.
    pub headless: bool,
}

/// The page of the installed app: `share/pytty/web` next to the folder of the program, in the
/// resources of the app on macOS, or `web` next to the program on Windows.
pub fn page_folder() -> Option<PathBuf> {
    let program = std::env::current_exe().ok()?.canonicalize().ok()?;
    let folder = program.parent()?;
    ["../share/pytty/web", "../Resources/web", "web"]
        .iter()
        .map(|place| folder.join(place))
        .find(|page| page.join("index.html").is_file())
}

/// What the config and the options ask for.
#[derive(Clone, Debug, PartialEq)]
struct Settings {
    port: u16,
    links: Option<RangeInclusive<u16>>,
    /// `[cluster] owner`; `None` lets everybody in.
    owner: Option<String>,
}

fn settings(ws: &Workspace, options: &Options) -> Result<Option<Settings>, String> {
    let web = &ws.config().web;
    if !web.enabled && !options.on {
        return Ok(None);
    }
    Ok(Some(Settings {
        port: options.port.unwrap_or(web.port),
        links: ports(&web.link_ports)?,
        owner: (!options.anyone).then(|| ws.config().cluster.owner.clone()),
    }))
}

/// `9001-9008`, one port, or nothing.
fn ports(text: &str) -> Result<Option<RangeInclusive<u16>>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let (first, last) = text.split_once('-').unwrap_or((text, text));
    match (first.trim().parse(), last.trim().parse()) {
        (Ok(first), Ok(last)) if 0 < first && first <= last && last - first < 100 => {
            Ok(Some(first..=last))
        }
        _ => Err(format!(
            "link_ports: {text:?} is not a range of ports such as 9001-9008"
        )),
    }
}

/// The web page of one pytty. It follows `[web]` in the config.
pub struct Web {
    options: Options,
    /// What runs, or what was tried last.
    settings: Option<Settings>,
    running: Option<Running>,
    retry: Option<Instant>,
    wake: Option<Arc<Wake>>,
    problem: Option<String>,
    /// Not told to the user yet.
    news: Option<String>,
}

struct Running {
    app: App,
    /// Dropped first to last: no new connections, then the clients end.
    _ports: Vec<Port>,
}

impl Web {
    pub fn new(options: Options) -> Self {
        Self {
            options,
            settings: None,
            running: None,
            retry: None,
            wake: None,
            problem: None,
            news: None,
        }
    }

    /// Where the page answers now.
    pub fn address(&self) -> Option<String> {
        self.running.as_ref()?;
        let port = self.settings.as_ref()?.port;
        Some(format!("http://127.0.0.1:{port}"))
    }

    /// Why the page is not there although it is on.
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// [`Web::problem`], once: tell the user.
    pub fn take_problem(&mut self) -> Option<String> {
        self.news.take()
    }

    /// [`Workspace::poll_events`], after the work for the browsers. The events are those for the
    /// frontend. Call it on each notification, on the thread of the workspace.
    pub fn poll(&mut self, ws: &mut Workspace) -> Vec<WorkspaceEvent> {
        self.follow_config(ws);
        match &mut self.running {
            Some(running) => running.app.poll(ws),
            None => ws.poll_events(),
        }
    }

    /// Ends the page: the browsers show that the connection is gone.
    pub fn stop(&mut self, ws: &mut Workspace) {
        if let Some(mut running) = self.running.take() {
            running.app.end(ws);
        }
        self.settings = None;
    }

    fn follow_config(&mut self, ws: &mut Workspace) {
        let wanted = settings(ws, &self.options);
        let again = self.retry.is_some_and(|at| at <= Instant::now());
        if matches!(&wanted, Ok(wanted) if *wanted == self.settings) && !again {
            return;
        }
        let known = self.problem.take();
        self.retry = None;
        self.stop(ws);
        let started = wanted.and_then(|wanted| {
            self.settings.clone_from(&wanted);
            wanted.map(|wanted| self.start(ws, &wanted)).transpose()
        });
        match started {
            Ok(running) => self.running = running,
            Err(problem) => {
                if known.as_ref() != Some(&problem) {
                    log::warn!("web page: {problem}");
                    self.news = Some(problem.clone());
                }
                self.problem = Some(problem);
                let at = Instant::now() + RETRY;
                self.retry = Some(at);
                self.wake(ws).at(at);
            }
        }
    }

    fn wake(&mut self, ws: &Workspace) -> Arc<Wake> {
        let wake = self.wake.get_or_insert_with(|| Wake::new(ws.notifier()));
        wake.clone()
    }

    fn start(&mut self, ws: &mut Workspace, settings: &Settings) -> Result<Running, String> {
        let page = self.options.page.clone().or_else(page_folder);
        let page = page.filter(|page| page.join("index.html").is_file());
        let page = page.ok_or("the files of the page are not installed")?;
        let wake = self.wake(ws);
        let (inputs, received) = channel();
        let machines = Arc::new(Machines::default());
        let busy = |port: u16, err: std::io::Error| format!("port {port}: {err}");
        let door = match &settings.owner {
            Some(_) => {
                log::warn!("web page: it lets in {}", pytty_pty::devices::describe());
                Door::owner(ws.config().clone())
            }
            None => Door::Anyone,
        };
        let (links, mut ports) = Links::listen(settings.links.clone(), &door, &machines)
            .map_err(|(port, err)| busy(port, err))?;
        let server = Server::new(page, door, links, machines.clone(), inputs, wake.clone());
        let main = Port::listen(settings.port, move |stream| server.serve(&stream))
            .map_err(|err| busy(settings.port, err))?;
        ports.insert(0, main);
        Ok(Running {
            app: App::new(received, wake, machines, self.options.headless),
            _ports: ports,
        })
    }
}

/// Whether a folder has the files of the page.
pub fn is_page(folder: &Path) -> bool {
    folder.join("index.html").is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_ports() {
        assert_eq!(ports(""), Ok(None));
        assert_eq!(ports("9001-9008"), Ok(Some(9001..=9008)));
        assert_eq!(ports(" 9001 "), Ok(Some(9001..=9001)));
        for bad in ["a", "9008-9001", "0-3", "1-65535", "9001-"] {
            assert!(ports(bad).is_err(), "{bad}");
        }
    }
}
