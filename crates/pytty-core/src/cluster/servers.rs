//! The servers that have only `tyttyy`: a member tells the others about those of its
//! `[[hosts]]`. What another member says is not trusted: it names a machine and an address,
//! never a program.

use serde::{Deserialize, Serialize};

use super::net::split_port;
use crate::config::HostConfig;

/// The most servers that a member can have.
const MAX: usize = 64;
const MAX_NAME: usize = 64;
const MAX_ADDRESS: usize = 260;

/// A machine with `tyttyy listen` and no pytty.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Server {
    pub name: String,
    /// `host:port`.
    pub address: String,
}

/// The servers of one member. Only that member changes them: a list without a server is how the
/// others hear that it is gone.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Servers {
    /// When the member changed the list, in milliseconds since 1970.
    pub at: u64,
    #[serde(default)]
    pub list: Vec<Server>,
}

impl Server {
    /// The server of an entry that connects with `tcp`. All others start a program here.
    fn of(host: &HostConfig) -> Option<Self> {
        let [scheme, address] = host.transport.as_deref()? else {
            return None;
        };
        let server = Self {
            name: host.name.trim().to_owned(),
            address: address.trim().to_owned(),
        };
        (scheme == "tcp" && server.is_valid()).then_some(server)
    }

    fn is_valid(&self) -> bool {
        // The name is a part of the names of the sessions, and `ssh` can get it: there a `-`
        // at the start is an option.
        let is_name = |c: char| !c.is_control() && !c.is_whitespace() && c != '/';
        let is_host = |c: char| c.is_ascii_alphanumeric() || ".-_:[]".contains(c);
        let (host, port) = split_port(&self.address);
        (1..=MAX_NAME).contains(&self.name.len())
            && !self.name.starts_with('-')
            && self.name != "local"
            && self.name.chars().all(is_name)
            && self.address.len() <= MAX_ADDRESS
            && !host.is_empty()
            && !host.starts_with('-')
            && host.chars().all(is_host)
            && port.is_some_and(|port| port > 0)
    }
}

impl Servers {
    /// Without what is not a name and an address.
    pub fn checked(mut self) -> Self {
        self.list.retain(Server::is_valid);
        self.list.truncate(MAX);
        self
    }
}

/// The servers of the config that the other members can use too.
pub(crate) fn of_config(hosts: &[HostConfig]) -> Vec<Server> {
    hosts.iter().filter_map(Server::of).take(MAX).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(name: &str, transport: &[&str]) -> HostConfig {
        HostConfig {
            name: name.to_owned(),
            transport: Some(transport.iter().map(|&arg| arg.to_owned()).collect()),
            ..HostConfig::default()
        }
    }

    #[test]
    fn only_addresses_leave_the_config() {
        let hosts = [
            host("web", &["tcp", "web.tail1.ts.net:9092"]),
            host("six", &["tcp", "[fd7a:115c:a1e0::1]:9092"]),
            host("command", &["sh", "-c", "exec tyttyy serve"]),
            host("two", &["tcp", "two:9092", "more"]),
            host("socket", &["unix", "/tmp/a"]),
            host("no-port", &["tcp", "web"]),
            HostConfig {
                name: "ssh".to_owned(),
                ..HostConfig::default()
            },
        ];
        let shared = of_config(&hosts);
        let names: Vec<&str> = shared.iter().map(|server| &*server.name).collect();
        assert_eq!(names, ["web", "six"]);
        assert_eq!(shared[0].address, "web.tail1.ts.net:9092");
    }

    #[test]
    fn what_others_say_is_checked() {
        let good = ("web", "100.64.0.1:9092");
        let bad = [
            ("", good.1),
            ("local", good.1),
            ("-oProxyCommand=id", good.1),
            ("a/b", good.1),
            ("a b", good.1),
            ("a\nb", good.1),
            ("web", ""),
            ("web", "100.64.0.1"),
            ("web", "100.64.0.1:0"),
            ("web", ":9092"),
            ("web", "-x:9092"),
            ("web", "a b:9092"),
            ("web", "a;b:9092"),
        ];
        let server = |(name, address): (&str, &str)| Server {
            name: name.to_owned(),
            address: address.to_owned(),
        };
        let list = bad.into_iter().chain([good]).map(server).collect();
        assert_eq!(Servers { at: 1, list }.checked().list, [server(good)]);
        let list = vec![server(good); MAX + 1];
        assert_eq!(Servers { at: 1, list }.checked().list.len(), MAX);
        assert!(!server((&"a".repeat(MAX_NAME + 1), good.1)).is_valid());
    }
}
