//! Several pyttys that show the same spaces and tabs (docs/cluster.md, ADR 0041).

use std::io;
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

mod gate;
pub(crate) mod net;
pub(crate) mod servers;
pub(crate) mod state;

pub use gate::{Gate, Tailscale};

use crate::config::Config;

/// Connects to `host:port` of another member. The app decides whom it trusts.
pub type Dial = Arc<dyn Fn(&str, Duration) -> io::Result<TcpStream> + Send + Sync>;

/// How this pytty reaches the other members ([`crate::Workspace::set_cluster_setup`]).
#[derive(Clone)]
pub struct ClusterSetup {
    /// Where the members connect to; none: only [`crate::Workspace::cluster_accept`] takes
    /// connections.
    pub listen: Option<SocketAddr>,
    pub gate: Arc<dyn Gate>,
    /// None: TCP to the addresses that the gate trusts.
    pub dial: Option<Dial>,
    /// Where the state is; none: the directory of the restore.
    pub dir: Option<PathBuf>,
}

impl Default for ClusterSetup {
    fn default() -> Self {
        Self {
            listen: Some(net::listen_address()),
            gate: Arc::new(Tailscale::default()),
            dial: None,
            dir: None,
        }
    }
}

/// Another member ([`crate::Workspace::cluster_members`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClusterMember {
    pub name: String,
    /// Its tailnet name or IP.
    pub address: Option<String>,
    pub connected: bool,
}

/// The login of the user whose devices can connect: `[cluster] owner`, else the user of this
/// device in Tailscale. It asks Tailscale and can wait for some seconds.
pub fn owner(config: &Config) -> io::Result<String> {
    match config.cluster.owner.trim() {
        "" => Tailscale::default().login(),
        owner => Ok(owner.to_owned()),
    }
}

/// Whether a connection to a server on 127.0.0.1 can be from `tailscale serve`: on Linux another
/// user of this computer could write a login of their own in the header.
pub fn check_sender(stream: &TcpStream) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    gate::check_sender(stream, Tailscale::default().socket())?;
    #[cfg(not(target_os = "linux"))]
    let _ = stream;
    Ok(())
}

/// The name of this member: `[cluster] name`, else `found` of the app, else the host name.
pub(crate) fn own_name(config: &Config, found: Option<&str>) -> String {
    let host = pytty_pty::hostname().unwrap_or_default();
    let host = host.split('.').next().filter(|name| !name.is_empty());
    let name = config.cluster.name.trim();
    let name = if name.is_empty() {
        found.or(host).unwrap_or("pytty")
    } else {
        name
    };
    // The name is a part of the names of the sessions.
    name.replace('/', "-")
}
