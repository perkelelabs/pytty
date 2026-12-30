//! `[restore] show_new_sessions`: a terminal that another client of `tyttyy` starts (the web
//! version, pytty on another computer) gets a tab here too. `tyttyy` tells each client about a
//! new session, and after a (re)connection the list gives what started before.
//!
//! The end needs nothing here: a session that ends closes its pane in each client.

use super::{SpawnOptions, WindowId, Workspace};
use crate::layout::PaneId;
use crate::session::Result;

impl Workspace {
    /// Whether terminals that start elsewhere get a tab. Not when quitting ends the programs:
    /// it would end the terminals of the other clients too.
    pub(super) fn shows_new_sessions(&self) -> bool {
        let restore = &self.config.restore;
        self.is_clustered() || restore.show_new_sessions && restore.enabled && restore.processes
    }

    /// In `poll_events`: open a tab for each session that started elsewhere.
    pub(super) fn show_new_sessions(&mut self) {
        let follow = self.shows_new_sessions();
        if follow != self.processes.follows_machines {
            self.processes.follows_machines = follow;
            if follow {
                self.connect_machines();
            } else {
                self.processes.new_sessions.clear();
                for conn in self.processes.tyttyy_hosts.values() {
                    conn.unfollow_sessions();
                    if !self.shows_machines {
                        conn.keep_for_sessions();
                    }
                }
            }
        }
        if !follow {
            return;
        }
        // This computer has a connection only when a pane needed one.
        #[cfg(unix)]
        self.local_tyttyy_connection();
        let mut found = Vec::new();
        for (host, conn) in &self.processes.tyttyy_hosts {
            if !conn.follows_sessions() {
                let (notifier, pending) = (self.notifier.clone(), self.notify_pending.clone());
                conn.follow_sessions(move || super::space_name::wake(&notifier, &pending));
            }
            for session in conn.take_found_sessions() {
                found.push((host.clone(), session));
            }
        }
        if self.found_shared_sessions(&found) {
            return;
        }
        for (host, session) in found {
            let session = (host, session.id);
            if !self.processes.new_sessions.contains(&session) {
                self.processes.new_sessions.push(session);
            }
        }
        // A tab that moves to another machine attaches to its new sessions at the end.
        if self.processes.new_sessions.is_empty() || self.moves_tabs() {
            return;
        }
        // Before the first window, a restore can still bring the panes of these sessions.
        let Some(window) = self.window_for_new_sessions() else {
            return;
        };
        for (host, id) in std::mem::take(&mut self.processes.new_sessions) {
            // A lost host tells its sessions again when it is back.
            let hosts = &self.processes.tyttyy_hosts;
            let up = hosts.get(&host).is_some_and(|conn| conn.is_connected());
            if !up || self.has_session(&host, &id) {
                continue;
            }
            if let Err(err) = self.open_new_session(window, &host, &id) {
                log::warn!("tyttyy session {host}/{id} gets no tab: {err}");
            }
        }
    }

    /// Whether a pane shows the session, or showed it and Undo Close can bring it back.
    pub(super) fn has_session(&self, host: &str, id: &str) -> bool {
        let panes = self.panes.values().map(|pane| &*pane.session);
        panes.chain(self.undo.sessions()).any(|session| {
            session
                .tyttyy_identity()
                .is_some_and(|(on, session)| on == host && session == id)
        })
    }

    /// The window with the keyboard, else the first one; never the hotkey window.
    fn window_for_new_sessions(&self) -> Option<WindowId> {
        let usable = |w: &&super::Window| Some(w.id) != self.hotkey_window && !w.layout.is_empty();
        let mut windows = self.windows.iter().filter(usable);
        let first = windows.clone().next()?;
        Some(windows.find(|w| w.focused).unwrap_or(first).id)
    }

    /// Open a tab for the session at the end of the space with the terminals of `host`, else
    /// in a new space. What is on screen stays.
    fn open_new_session(&mut self, window: WindowId, host: &str, id: &str) -> Result<()> {
        let Some(pane) = self.focused_pane(window) else {
            return Ok(());
        };
        let machine = Some(host)
            .filter(|host| *host != "local" && self.has_machines(window))
            .map(str::to_owned);
        let space = if self.has_machines(window) {
            self.space_of_machine(window, machine.as_deref())
        } else {
            self.space_with_host(window, host)
        };
        let new_space = space.is_none() && self.spaces_unavailable(window).is_none();
        let spawn = SpawnOptions {
            host: Some(host.to_owned()),
            session: Some(id.to_owned()),
            ..SpawnOptions::default()
        };
        let Some((tab, _)) = self.spawn_tab(machine.clone(), window, pane, &spawn)? else {
            return Ok(());
        };
        // The list of machines names the machine already.
        let name = (machine.is_none() && host != "local").then(|| host.to_owned());
        self.change_layout(window, |layout| {
            let shown = layout.active_space_index();
            if new_space {
                let index = layout.add_space_on(machine, tab);
                layout.space_mut(index).expect("the new space").name = name;
                layout.select_space(shown);
            } else {
                let index = space.and_then(|space| layout.space_index(space));
                layout.append_tab(index.unwrap_or(shown), tab);
            }
            true
        });
        Ok(())
    }

    /// The first space of `window` with a terminal of `host`.
    fn space_with_host(&self, window: WindowId, host: &str) -> Option<crate::layout::SpaceId> {
        let on_host = |pane: PaneId| {
            let identity = self.session(pane).and_then(|s| s.tyttyy_identity());
            identity.is_some_and(|(on, _)| on == host)
        };
        let spaces = self.window(window)?.layout.spaces().iter();
        let mut spaces = spaces.filter(|space| {
            let mut panes = space.tabs().iter().flat_map(|tab| tab.panes());
            panes.any(on_host)
        });
        spaces.next().map(|space| space.id())
    }
}
