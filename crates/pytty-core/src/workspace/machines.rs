//! The machines of a window: the level above its spaces (ADR 0037). Each space belongs to one
//! machine, this computer or a remote one that runs `tyttyy`, and its new tabs start there.
//! The spaces list shows the spaces of one machine: that of the space on screen. So the
//! machine on screen is no state of its own, and a jump to a pane also changes the machine.
//!
//! The machines are this computer, the `[[hosts]]` of the config in their order, and each
//! other machine that has a space. Only a frontend that shows them
//! ([`Workspace::set_shows_machines`]) has spaces of another machine.

use super::{AgentPaneState, SpawnOptions, Workspace, WorkspaceEvent};
use crate::layout::{SpaceId, WindowId, WindowLayout};
use crate::session::{Error, Result};

/// The connection to a machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MachineLink {
    /// This computer: no connection.
    Here,
    Connected,
    /// The first attempt did not end yet.
    Connecting,
    /// The machine does not answer. pytty tries again until it does.
    Offline,
    /// The machine is there, but refuses the connection. pytty tries again until it does not.
    Refused,
}

/// A row of the machines list ([`Workspace::machines`]).
#[derive(Clone, Debug, PartialEq)]
pub struct MachineRow {
    /// The name of a `[[hosts]]` entry or an SSH host; `None` is this computer.
    pub machine: Option<String>,
    /// The name for people: for this computer its host name.
    pub name: String,
    /// The space on screen is a space of this machine.
    pub active: bool,
    pub link: MachineLink,
    /// Why the last connection attempt failed, while disconnected.
    pub error: Option<String>,
    /// The most urgent state of its spaces in the window ([`Workspace::space_state`]).
    pub state: Option<AgentPaneState>,
}

/// The machine of a computer that cannot start terminals itself ([`Workspace::set_own_machine`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnMachine {
    /// Its `[[hosts]]` entry.
    pub host: String,
    /// The name for people and for the other pyttys.
    pub name: String,
}

/// `host` as the machine of a space: `None` for this computer.
pub(super) fn machine_of_host(host: &str) -> Option<String> {
    let host = host.trim();
    (!host.is_empty() && host != "local").then(|| host.to_owned())
}

impl Workspace {
    /// The frontend shows the machines ([`Workspace::machines`]) above the spaces. Call it one
    /// time at start, before a restore, after [`Workspace::set_shows_spaces`]. Without it all
    /// spaces are spaces of this computer. It starts the connections to the `[[hosts]]`.
    pub fn set_shows_machines(&mut self, shows: bool) {
        self.shows_machines = shows;
        self.connect_machines();
    }

    /// An iPhone app cannot start programs: its terminals are those of a virtual machine, a
    /// `[[hosts]]` entry, which takes the place of this computer. Call it before
    /// [`Workspace::set_shows_machines`], and again when the name changes. The list then has
    /// this machine also when it is the only one, and when there is no window yet.
    pub fn set_own_machine(&mut self, own: Option<OwnMachine>) {
        self.own_machine = own;
        self.spaces_revision += 1;
    }

    /// The network is there (again), or is another one: connect to the machines now, not at the
    /// next attempt, and find the connections that died without a sign.
    pub fn reconnect_machines(&mut self) {
        self.connect_machines();
        for conn in self.processes.tyttyy_hosts.values() {
            conn.check_soon();
        }
        self.redial_members();
    }

    /// Whether the frontend shows machines ([`Workspace::set_shows_machines`]).
    pub fn shows_machines(&self) -> bool {
        self.shows_machines
    }

    /// Whether `window` can have spaces of another machine.
    pub(super) fn has_machines(&self, window: WindowId) -> bool {
        (self.shows_machines || self.is_clustered()) && self.spaces_unavailable(window).is_none()
    }

    /// The machines of the config and of the open spaces, this computer first.
    fn known_machines(&self) -> Vec<Option<String>> {
        let hosts = self.config.hosts.iter();
        let own = self.own_machine.as_ref();
        let mut known = vec![own.map(|own| own.host.clone())];
        let spaces = self.windows.iter().flat_map(|w| w.layout.spaces());
        let spaces = spaces.map(|space| space.machine().map(str::to_owned));
        let members = self.member_machines().into_iter().map(Some);
        let hosts = hosts.map(|host| machine_of_host(&host.name));
        for machine in hosts.chain(members).chain(spaces) {
            if !known.contains(&machine) {
                known.push(machine);
            }
        }
        known
    }

    /// The machines list of `window`. Empty when there is only this computer, and in a window
    /// that has no spaces (but see [`Workspace::set_own_machine`]). Read it again when
    /// [`Workspace::spaces_revision`] or [`Workspace::agent_panes_revision`] changes.
    pub fn machines(&self, window: WindowId) -> Vec<MachineRow> {
        let layout = self.window(window).map(|w| &w.layout);
        let known = self.known_machines();
        let shows = match (layout, &self.own_machine) {
            (Some(_), own) => (known.len() > 1 || own.is_some()) && self.has_machines(window),
            (None, own) => own.is_some() && self.shows_machines,
        };
        if !shows {
            return Vec::new();
        }
        let shown = layout.map(|layout| layout.active_space().machine());
        let row = |machine: Option<String>| {
            let states = layout.into_iter().flat_map(|layout| {
                let spaces = layout.spaces_of_machine(machine.as_deref());
                spaces
                    .into_iter()
                    .filter_map(|at| self.space_state(window, layout.spaces()[at].id()))
            });
            MachineRow {
                name: self.machine_name(machine.as_deref()),
                active: shown == Some(machine.as_deref()),
                link: self.machine_link(machine.as_deref()),
                error: self.machine_error(machine.as_deref()),
                state: states.min(),
                machine,
            }
        };
        known.into_iter().map(row).collect()
    }

    /// The name of a machine for people: for this computer its host name with no domain.
    pub fn machine_name(&self, machine: Option<&str>) -> String {
        if let Some(name) = machine {
            let own = self.own_machine.as_ref().filter(|own| own.host == name);
            return own.map_or(name, |own| &own.name).to_owned();
        }
        let host = pytty_pty::hostname().unwrap_or_default();
        match host.split('.').next() {
            Some(name) if !name.is_empty() => name.to_owned(),
            _ => "This Computer".to_owned(),
        }
    }

    /// The space of `machine` that `window` showed last, else its first one.
    pub(super) fn space_of_machine(
        &self,
        window: WindowId,
        machine: Option<&str>,
    ) -> Option<SpaceId> {
        let w = self.window(window)?;
        let spaces = w.layout.spaces_of_machine(machine).into_iter();
        let mut spaces = spaces.map(|at| w.layout.spaces()[at].id());
        let first = spaces.next()?;
        let last = w.machine_spaces.get(&machine.map(str::to_owned));
        Some(match last {
            Some(&last) if spaces.any(|space| space == last) => last,
            _ => first,
        })
    }

    /// The layout of `window` changed: keep the space on screen as the last one of its
    /// machine.
    pub(super) fn remember_machine_space(&mut self, window: WindowId) {
        let Some(w) = self.window_mut(window).filter(|w| !w.layout.is_empty()) else {
            return;
        };
        let space = w.layout.active_space();
        let (machine, id) = (space.machine().map(str::to_owned), space.id());
        w.machine_spaces.insert(machine, id);
    }

    /// Show `machine` in `window` (a click on its row): the space of it that the window showed
    /// last. A machine with no space gets one, with a tab in its home folder. `false` when it
    /// shows already. An error, with [`WorkspaceEvent::MachineUnreachable`], when it needs a
    /// new tab and does not answer.
    pub fn select_machine(&mut self, window: WindowId, machine: Option<&str>) -> Result<bool> {
        self.end_first_agent_cycle();
        let Some(w) = self.window(window).filter(|_| self.has_machines(window)) else {
            return Ok(false);
        };
        if w.layout.active_space().machine() == machine {
            return Ok(false);
        }
        if let Some(space) = self.space_of_machine(window, machine) {
            return Ok(self.select_space(space));
        }
        let Some(pane) = self.focused_pane(window) else {
            return Ok(false);
        };
        let machine = machine.map(str::to_owned);
        let spawn = SpawnOptions::default();
        let opened = self.new_space_on(machine, window, pane, &spawn, None)?;
        Ok(opened.is_some())
    }

    /// `next_machine` and `previous_machine`: show the next machine of the machines list,
    /// wrapping around.
    pub(super) fn cycle_machine(&mut self, window: WindowId, forward: bool) -> Result<bool> {
        let machines = self.machines(window);
        let Some(at) = machines.iter().position(|row| row.active) else {
            return Ok(false);
        };
        let step = if forward { 1 } else { machines.len() - 1 };
        let next = &machines[(at + step) % machines.len()];
        self.select_machine(window, next.machine.as_deref())
    }

    /// The machine where a new tab with `spawn` starts, for a pane in a space of `here`: the
    /// host that `spawn` names. A command, a directory or a session with no host is of this
    /// computer, as the programs that ask for it. Else `here`.
    pub(super) fn machine_of_spawn(here: Option<&str>, spawn: &SpawnOptions) -> Option<String> {
        if let Some(host) = &spawn.host {
            return machine_of_host(host);
        }
        let local = spawn.command.is_some() || spawn.cwd.is_some() || spawn.session.is_some();
        here.filter(|_| !local).map(str::to_owned)
    }

    /// Where a new tab for `window` goes: its machine, and the space, or none when the machine
    /// has no space yet. `space` is the space that the caller named, `here` the space of the
    /// pane.
    pub(super) fn place_for_tab(
        &self,
        window: WindowId,
        space: Option<SpaceId>,
        here: SpaceId,
        spawn: &SpawnOptions,
    ) -> Result<(Option<String>, Option<SpaceId>)> {
        let of = |id: SpaceId| {
            let layout = &self.window(window)?.layout;
            layout.spaces()[layout.space_index(id)?].machine()
        };
        if let Some(space) = space {
            let machine = of(space).map(str::to_owned);
            let asked = spawn.host.as_deref().map(machine_of_host);
            if asked.is_some_and(|asked| asked != machine) && self.has_machines(window) {
                let name = self.machine_name(machine.as_deref());
                return Err(Error::OtherMachine(name));
            }
            return Ok((machine, Some(space)));
        }
        if !self.has_machines(window) {
            return Ok((None, Some(here)));
        }
        let machine = Self::machine_of_spawn(of(here), spawn);
        let space = if machine.as_deref() == of(here) {
            Some(here)
        } else {
            self.space_of_machine(window, machine.as_deref())
        };
        Ok((machine, space))
    }

    /// `machine` did not answer: tell the user in `window`.
    pub(super) fn machine_unreachable(&mut self, window: WindowId, machine: &str) -> Error {
        self.push(WorkspaceEvent::MachineUnreachable {
            window,
            machine: machine.to_owned(),
        });
        Error::Machine(machine.to_owned())
    }

    /// In `poll_events`: a connection that came or went changes the machines list.
    pub(super) fn check_machine_links(&mut self) {
        if !self.shows_machines && !self.is_clustered() {
            return;
        }
        let known = self.known_machines().into_iter().flatten();
        let links: Vec<_> = known
            .map(|name| {
                let link = self.machine_link(Some(&name));
                let error = self.machine_error(Some(&name));
                (name, link, error)
            })
            .collect();
        if links != self.machine_links {
            self.machine_links = links;
            self.spaces_revision += 1;
        }
    }
}

impl WindowLayout {
    /// Open a tab with one pane of this computer and show it: in the space on screen, else in
    /// the first space of this computer, else in a new one.
    pub(super) fn add_local_tab(&mut self, pane: crate::layout::PaneId) {
        if self.active_space().machine().is_some() {
            match self.spaces_of_machine(None).first() {
                Some(&space) => {
                    self.select_space(space);
                }
                None => {
                    self.add_space_on(None, crate::layout::Tab::new(pane));
                    return;
                }
            }
        }
        self.add_tab(pane);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::config::Config;

    #[test]
    fn the_other_pyttys_know_an_own_machine_by_the_name_of_this_one() {
        let (mut ws, _) = Workspace::new(Config::default(), Arc::new(|_| {}));
        let this = ws.shared_machine(None);
        assert_eq!(ws.shared_machine(Some("vm")), "vm");
        ws.set_own_machine(Some(OwnMachine {
            host: "vm".into(),
            name: "phone".into(),
        }));
        assert_eq!(ws.shared_machine(Some("vm")), this);
        assert_eq!(ws.shared_machine(Some("box")), "box");
        assert_eq!(ws.machine_of_shared(&this), Some(Some("vm".into())));
    }
}
