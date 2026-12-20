//! Where there is no persistent daemon (Windows): the same interface as `daemon.rs`, and
//! every connection attempt fails, so callers run their terminals themselves.

use std::io;
use std::path::Path;

use crate::{Command, Pty, PtySize, SessionId};

/// A connection to the daemon; there is none on this platform.
#[derive(Clone, Debug)]
pub struct Daemon(());

/// What [`Daemon::upgrade`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Upgrade {
    Current,
    Replaced,
}

/// A session handed off from `pytty-ptyd` (unused on this platform).
pub struct HandedOff {
    pub pid: u32,
    pub tag: u64,
    pub size: PtySize,
    pub snapshot: Option<Vec<u8>>,
    pub output: Vec<u8>,
    pub truncated: bool,
    pub modes: Option<Vec<u8>>,
}

/// A live session transferred into `pytty-ptyd` (unused on this platform).
pub struct AdoptSession {
    pub pid: u32,
    pub tag: u64,
    pub snapshot: Option<Vec<u8>>,
    pub output: Vec<u8>,
    pub truncated: bool,
    pub modes: Option<Vec<u8>>,
}

/// A session attached to again.
pub struct Attached {
    pub pty: Pty,
    pub snapshot: Option<Vec<u8>>,
    pub size: PtySize,
    pub truncated: bool,
    pub modes: Option<Vec<u8>>,
}

fn unsupported<T>() -> io::Result<T> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "sessions that outlive the app are not available on this platform",
    ))
}

impl Daemon {
    pub fn connect(_dir: &Path, _program: &Path) -> io::Result<Self> {
        unsupported()
    }

    pub fn connect_running(_dir: &Path) -> io::Result<Option<Self>> {
        Ok(None)
    }

    pub fn spawn(&self, _command: &Command, _size: PtySize, _tag: u64) -> io::Result<Pty> {
        unsupported()
    }

    pub fn attach(&self, _id: SessionId) -> io::Result<Attached> {
        unsupported()
    }

    pub fn sessions(&self) -> io::Result<Vec<(SessionId, u64)>> {
        Ok(Vec::new())
    }

    pub fn hangup(&self, _id: SessionId) -> io::Result<()> {
        Ok(())
    }

    pub fn end_sessions(&self) -> io::Result<()> {
        Ok(())
    }

    pub fn is_connected(&self) -> bool {
        false
    }

    pub fn pid(&self) -> u32 {
        0
    }

    pub fn protocol(&self) -> (u16, u16) {
        (0, 0)
    }

    pub fn can_upgrade(&self) -> bool {
        false
    }

    pub fn can_migrate(&self) -> bool {
        false
    }

    pub fn handoff(&self, _id: SessionId) -> io::Result<HandedOff> {
        unsupported()
    }

    pub fn adopt(&self, _session: AdoptSession) -> io::Result<SessionId> {
        unsupported()
    }

    pub fn upgrade(&self, _dir: &Path, _program: &Path) -> io::Result<Upgrade> {
        unsupported()
    }
}
