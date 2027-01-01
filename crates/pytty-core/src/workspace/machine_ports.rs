//! Links to servers on other machines. A program in a pane of another machine says
//! `http://127.0.0.1:1234/` and means the loopback of that machine, so the port opens on the
//! loopback here ([`PortForward`]) and the link goes there.

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use pytty_pty::tyttyy::{PortForward, TyttyyConnection};

use super::Workspace;
use crate::layout::PaneId;

/// An open port of a machine.
struct MachinePort {
    connection: Arc<TyttyyConnection>,
    port: u16,
    /// The panes that had the links: the port closes with the last one.
    panes: BTreeSet<PaneId>,
    forward: PortForward,
}

#[derive(Default)]
pub(super) struct MachinePorts {
    /// [`Workspace::set_opens_machine_ports`].
    for_links: bool,
    open: Vec<MachinePort>,
}

/// A web address of the loopback, in its parts.
#[derive(Debug, PartialEq, Eq)]
struct LoopbackUrl<'a> {
    /// With `://`, and the user when there is one.
    start: &'a str,
    host: &'a str,
    port: u16,
    /// The path, the query and the fragment.
    rest: &'a str,
}

impl<'a> LoopbackUrl<'a> {
    fn parse(url: &'a str) -> Option<Self> {
        let (scheme, after) = url.split_once("://")?;
        let default = if scheme.eq_ignore_ascii_case("http") {
            80
        } else if scheme.eq_ignore_ascii_case("https") {
            443
        } else {
            return None;
        };
        // Browsers read `\` as `/`.
        let end = after.find(['/', '\\', '?', '#']).unwrap_or(after.len());
        let (server, rest) = after.split_at(end);
        let user = server.rfind('@').map_or(0, |at| at + 1);
        let start = &url[..scheme.len() + "://".len() + user];
        let server = &server[user..];
        let (host, port) = match server.rsplit_once(':') {
            Some((host, "")) => (host, default),
            Some((host, port)) if !port.ends_with(']') => (host, port.parse().ok()?),
            _ => (server, default),
        };
        (port != 0 && is_loopback(host)).then_some(Self {
            start,
            host,
            port,
            rest,
        })
    }

    /// The same address on port `port` of this computer.
    fn at(&self, port: u16) -> String {
        // The port listens on 127.0.0.1 and ::1. `0.0.0.0` and `127.0.1.1` are not these.
        let named = self.host.parse::<Ipv4Addr>().is_err() && !self.host.starts_with('[');
        let host = if named { self.host } else { "127.0.0.1" };
        format!("{}{host}:{port}{}", self.start, self.rest)
    }
}

/// Whether `host` of an address is the computer of the program: its loopback, or all its
/// addresses, which a server says that listens on all.
fn is_loopback(host: &str) -> bool {
    let name = host.to_ascii_lowercase();
    let address = name.strip_prefix('[').and_then(|h| h.strip_suffix(']'));
    name == "localhost"
        || name.ends_with(".localhost")
        || address
            .unwrap_or(&name)
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback() || ip.is_unspecified())
}

impl Workspace {
    /// A link to the loopback in a pane of another machine opens the port of that machine here,
    /// and the frontend gets the address here ([`crate::Event::OpenUrl`]). For a frontend on the
    /// computer of the browser. Without it the frontend gets the address of the program.
    pub fn set_opens_machine_ports(&mut self, opens: bool) {
        self.machine_ports.for_links = opens;
    }

    /// Opens `port` of the machine of `pane` on the loopback here, until the pane closes or
    /// [`Workspace::close_machine_ports`]. Gives the port here, which is the same when it is
    /// free. `None`: the pane is on this computer.
    pub fn open_machine_port(&mut self, pane: PaneId, port: u16) -> Option<Result<u16, String>> {
        Some(
            self.machine_connection(pane)?
                .and_then(|connection| self.machine_port(pane, connection, port)),
        )
    }

    fn machine_port(
        &mut self,
        pane: PaneId,
        connection: Arc<TyttyyConnection>,
        port: u16,
    ) -> Result<u16, String> {
        let host = connection.host();
        if connection.is_connected() && !connection.supports_streams() {
            return Err(format!("the tyttyy of {host} is too old"));
        }
        let open = &mut self.machine_ports.open;
        // A change of the config gives the machine a new connection.
        open.retain(|p| p.connection.host() != host || Arc::ptr_eq(&p.connection, &connection));
        let found = open
            .iter_mut()
            .find(|p| p.port == port && p.connection.host() == host);
        if let Some(found) = found {
            found.panes.insert(pane);
            return Ok(found.forward.port());
        }
        let forward = PortForward::start(connection.clone(), port)
            .map_err(|err| format!("port {port} of {host}: {err}"))?;
        let here = forward.port();
        open.push(MachinePort {
            connection,
            port,
            panes: BTreeSet::from([pane]),
            forward,
        });
        Ok(here)
    }

    /// Ends what [`Workspace::open_machine_port`] opened.
    pub fn close_machine_ports(&mut self) {
        self.machine_ports.open.clear();
    }

    /// Closes the ports whose panes are gone (from `poll_events`).
    pub(super) fn close_unused_machine_ports(&mut self) {
        let panes = &self.panes;
        self.machine_ports.open.retain_mut(|port| {
            port.panes.retain(|pane| panes.contains_key(pane));
            !port.panes.is_empty()
        });
    }

    /// The address here for the link `url` of `pane`. `None`: `url` is right as it is. An error
    /// has the port, for the message.
    pub(super) fn machine_url(
        &mut self,
        pane: PaneId,
        url: &str,
    ) -> Option<Result<String, (u16, String)>> {
        if !self.machine_ports.for_links {
            return None;
        }
        let link = LoopbackUrl::parse(url)?;
        let here = self.open_machine_port(pane, link.port)?;
        Some(
            here.map(|here| link.at(here))
                .map_err(|err| (link.port, err)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_of_the_loopback_moves_to_the_port_here() {
        for (url, port, moved) in [
            ("http://127.0.0.1:1234", 1234, "http://127.0.0.1:9"),
            (
                "http://localhost:3000/a?b=c:1#d",
                3000,
                "http://localhost:9/a?b=c:1#d",
            ),
            ("HTTPS://LocalHost/x", 443, "HTTPS://LocalHost:9/x"),
            ("http://localhost:/x", 80, "http://localhost:9/x"),
            ("http://0.0.0.0:8000/", 8000, "http://127.0.0.1:9/"),
            ("http://127.0.1.1:80", 80, "http://127.0.0.1:9"),
            ("http://[::1]:5173/", 5173, "http://127.0.0.1:9/"),
            ("http://[::]", 80, "http://127.0.0.1:9"),
            ("http://app.localhost:80?q", 80, "http://app.localhost:9?q"),
            (
                "http://me:pw@localhost:81/",
                81,
                "http://me:pw@localhost:9/",
            ),
        ] {
            let link = LoopbackUrl::parse(url).unwrap_or_else(|| panic!("{url}"));
            assert_eq!((link.port, link.at(9).as_str()), (port, moved), "{url}");
        }
    }

    #[test]
    fn other_addresses_stay() {
        for url in [
            "https://example.com:1234/",
            "http://localhost.example.com/",
            "http://localhost:80@example.com/",
            "http://example.com/?to=http://localhost:1",
            "http://192.168.1.2:3000",
            "http://localhost:0/",
            "http://localhost:99999/",
            "ftp://localhost/",
            "mailto:me@localhost",
            "localhost:3000",
        ] {
            assert_eq!(LoopbackUrl::parse(url), None, "{url}");
        }
    }
}
