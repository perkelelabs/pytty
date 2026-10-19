//! Scripting kukka from outside: a local socket (a Unix domain socket, a named pipe on
//! Windows) speaking versioned JSON lines, served by the running app, and a client for
//! the `kukka` CLI. Access is limited to the user by the socket's permissions (a private
//! directory and mode 0600 on Unix, an owner-only security descriptor on Windows).
//!
//! In the app, about five lines:
//!
//! ```ignore
//! let ipc = kukka_ipc::Server::start(&mut ws)?;  // after Workspace::load
//! // On the UI thread, for every notification, before ws.poll_events():
//! for request in ipc.process(&mut ws) {
//!     match request { AppRequest::ToggleHotkeyWindow => .., AppRequest::Notify { title, body } => .. }
//! }
//! ```
//!
//! See `docs/scripting.md` for the protocol and the commands.

mod client;
pub mod protocol;
mod server;

use std::path::PathBuf;

pub use client::{Client, ClientError};
pub use protocol::{Command, PROTOCOL_VERSION, Request, Response};
pub use server::{AppRequest, Server};

/// Environment variable that overrides the socket location (also set for every session).
pub const SOCKET_ENV: &str = "KUKKA_SOCKET";
/// Environment variable naming the pane a session runs in (set by the workspace).
pub const PANE_ENV: &str = "KUKKA_PANE";

/// Where the app listens: `$KUKKA_SOCKET`, else `$XDG_RUNTIME_DIR/kukka/ipc.sock` (Linux),
/// else `ipc.sock` in kukka's state directory (`~/.local/state/kukka` on macOS); on
/// Windows the named pipe `\\.\pipe\kukka-<user>`.
pub fn socket_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(SOCKET_ENV).filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(path));
    }
    if cfg!(windows) {
        let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".into());
        let user: String = user
            .chars()
            .filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        return Some(PathBuf::from(format!(r"\\.\pipe\kukka-{user}")));
    }
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|d| !d.is_empty())
        .map(|d| PathBuf::from(d).join("kukka"));
    Some(
        runtime
            .or_else(kukka_core::Config::state_dir)?
            .join("ipc.sock"),
    )
}
