//! The state that a daemon hands to the new image of itself when it replaces itself with
//! `exec` (ADR 0023): its sessions, the descriptors that live through the `exec`, and the
//! programs that it still has to reap.
//!
//! The format is a contract of its own, beside the wire protocol and `session.toml`: a
//! daemon reads each format from 1 to [`FORMAT`], and refuses a newer one. It uses the
//! encoder of the wire protocol. A reader ignores the bytes after the fields that it
//! knows, at the end of the state and at the end of each session, so a field can be added
//! there without a new format number.

use std::io;
use std::os::fd::RawFd;

use super::{Decoder, Encoder};

/// The first bytes of a state.
const MAGIC: &[u8; 16] = b"pytty-ptyd-state";
/// Increased only for a change that an older reader cannot read.
pub(crate) const FORMAT: u16 = 1;

/// A daemon between two images of itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DaemonState {
    /// The listening socket.
    pub(crate) socket_fd: RawFd,
    /// The file that holds the lock of the socket.
    pub(crate) lock_fd: RawFd,
    pub(crate) sessions: Vec<SessionState>,
    /// Programs that were hung up and are not reaped yet. Nothing else waits for them
    /// after the `exec`.
    pub(crate) reap: Vec<u32>,
}

/// A session nobody is attached to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SessionState {
    pub(crate) id: u64,
    pub(crate) tag: u64,
    pub(crate) pid: u32,
    /// The PTY master.
    pub(crate) master_fd: RawFd,
    /// The output kept while nobody was attached, oldest first.
    pub(crate) output: Vec<u8>,
    /// Output older than `output` was dropped.
    pub(crate) truncated: bool,
    pub(crate) snapshot: Option<Vec<u8>>,
    pub(crate) modes: Option<Vec<u8>>,
    /// True when `pid` was adopted via `SCM_RIGHTS` from another daemon (not a direct child).
    pub(crate) external: bool,
}

impl DaemonState {
    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut e = Encoder::default();
        e.0.extend_from_slice(MAGIC);
        e.u16(FORMAT)
            .u32(self.socket_fd as u32)
            .u32(self.lock_fd as u32)
            .u32(self.sessions.len() as u32);
        for session in &self.sessions {
            let mut record = Encoder::default();
            record
                .u64(session.id)
                .u64(session.tag)
                .u32(session.pid)
                .u32(session.master_fd as u32)
                .bytes(&session.output)
                .u8(session.truncated.into())
                .opt_bytes(session.snapshot.as_deref())
                .opt_bytes(session.modes.as_deref())
                .u8(session.external.into());
            e.bytes(&record.0);
        }
        e.u32(self.reap.len() as u32);
        for pid in &self.reap {
            e.u32(*pid);
        }
        e.0
    }

    pub(crate) fn decode(bytes: &[u8]) -> io::Result<Self> {
        let refused = |message: String| io::Error::new(io::ErrorKind::InvalidData, message);
        let Some(body) = bytes.strip_prefix(MAGIC) else {
            return Err(refused("not the state of a pytty pty daemon".into()));
        };
        let mut d = Decoder(body);
        match d.u16()? {
            0 => return Err(refused("state format 0 does not exist".into())),
            format if format > FORMAT => {
                return Err(refused(format!(
                    "state format {format} is newer than this daemon reads ({FORMAT})"
                )));
            }
            _ => {}
        }
        let socket_fd = d.u32()? as RawFd;
        let lock_fd = d.u32()? as RawFd;
        let sessions = (0..d.u32()?)
            .map(|_| {
                let record = d.bytes()?;
                let mut r = Decoder(&record);
                Ok(SessionState {
                    id: r.u64()?,
                    tag: r.u64()?,
                    pid: r.u32()?,
                    master_fd: r.u32()? as RawFd,
                    output: r.bytes()?,
                    truncated: r.u8()? != 0,
                    snapshot: r.opt_bytes()?,
                    modes: r.opt_bytes()?,
                    external: !r.is_empty() && r.u8()? != 0,
                })
            })
            .collect::<io::Result<_>>()?;
        let reap = (0..d.u32()?).map(|_| d.u32()).collect::<io::Result<_>>()?;
        let state = Self {
            socket_fd,
            lock_fd,
            sessions,
            reap,
        };
        // Each descriptor gets one owner in the new image.
        let mut fds = std::collections::HashSet::new();
        let named = [socket_fd, lock_fd].into_iter();
        if !named
            .chain(state.sessions.iter().map(|session| session.master_fd))
            .all(|fd| fds.insert(fd))
        {
            return Err(refused("the state names a descriptor two times".into()));
        }
        Ok(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> DaemonState {
        DaemonState {
            socket_fd: 3,
            lock_fd: 4,
            sessions: vec![
                SessionState {
                    id: u64::MAX,
                    tag: 7,
                    pid: 4242,
                    master_fd: 9,
                    output: b"while away\r\n".to_vec(),
                    truncated: true,
                    snapshot: Some(b"the screen".to_vec()),
                    modes: Some(b"\x1b[?1049h".to_vec()),
                    external: false,
                },
                SessionState {
                    id: 1,
                    tag: 0,
                    pid: 4243,
                    master_fd: 10,
                    ..SessionState::default()
                },
            ],
            reap: vec![4300, 4301],
        }
    }

    #[test]
    fn a_state_round_trips() {
        let state = example();
        assert_eq!(DaemonState::decode(&state.encode()).unwrap(), state);
        let empty = DaemonState {
            socket_fd: 3,
            lock_fd: 4,
            ..DaemonState::default()
        };
        assert_eq!(DaemonState::decode(&empty.encode()).unwrap(), empty);
    }

    /// A later daemon of the same format can add fields at the end of a session and at the
    /// end of the state.
    #[test]
    fn bytes_after_the_known_fields_are_ignored() {
        let state = example();
        let mut e = Encoder::default();
        e.0.extend_from_slice(MAGIC);
        e.u16(FORMAT).u32(3).u32(4).u32(state.sessions.len() as u32);
        for session in &state.sessions {
            let mut record = Encoder::default();
            record
                .u64(session.id)
                .u64(session.tag)
                .u32(session.pid)
                .u32(session.master_fd as u32)
                .bytes(&session.output)
                .u8(session.truncated.into())
                .opt_bytes(session.snapshot.as_deref())
                .opt_bytes(session.modes.as_deref())
                .u8(session.external.into())
                .bytes(b"a field of the future");
            e.bytes(&record.0);
        }
        e.u32(2).u32(4300).u32(4301).bytes(b"more of the future");
        assert_eq!(DaemonState::decode(&e.0).unwrap(), state);
    }

    #[test]
    fn a_newer_format_is_refused() {
        let mut bytes = example().encode();
        let newer = (FORMAT + 1).to_le_bytes();
        bytes[MAGIC.len()..MAGIC.len() + 2].copy_from_slice(&newer);
        let error = DaemonState::decode(&bytes).unwrap_err();
        assert!(error.to_string().contains("newer"), "{error}");
    }

    #[test]
    fn a_descriptor_named_two_times_is_refused() {
        let mut state = example();
        state.sessions[1].master_fd = state.sessions[0].master_fd;
        assert!(DaemonState::decode(&state.encode()).is_err());
        let mut state = example();
        state.lock_fd = state.socket_fd;
        assert!(DaemonState::decode(&state.encode()).is_err());
    }

    #[test]
    fn other_bytes_are_refused() {
        assert!(DaemonState::decode(b"").is_err());
        assert!(DaemonState::decode(b"some other file of the same length").is_err());
        let bytes = example().encode();
        assert!(DaemonState::decode(&bytes[..bytes.len() - 1]).is_err());
    }
}
