//! What a [`crate::Pty`] is made of on Windows: a pseudo console of this process, or a
//! `tyttyy` session on another machine. The processes of a `tyttyy` session are never
//! looked up here: their ids belong to the other machine.

use std::io;
use std::path::PathBuf;
use std::time::Instant;

use crate::conpty;
use crate::tyttyy::{EchoState, StatusReport, TyttyyChild, TyttyyMaster};
use crate::{ExitStatus, ProcessCommand, ProcessInfo, PtySize};

pub(crate) enum AnyMaster {
    ConPty(conpty::Master),
    Tyttyy(TyttyyMaster),
}

impl AnyMaster {
    pub(crate) fn resize(&self, size: PtySize) -> io::Result<()> {
        match self {
            Self::ConPty(master) => master.resize(size),
            Self::Tyttyy(master) => master.resize(size),
        }
    }

    pub(crate) fn descendants(&self, shell: u32) -> Vec<ProcessInfo> {
        match self {
            Self::ConPty(master) => master.descendants(shell),
            Self::Tyttyy(master) => master.foreground_process().into_iter().collect(),
        }
    }

    pub(crate) fn foreground_process(&self, shell: u32) -> Option<ProcessInfo> {
        match self {
            Self::ConPty(master) => master.foreground_process(shell),
            Self::Tyttyy(master) => master.foreground_process(),
        }
    }

    pub(crate) fn foreground_command_process(&self, shell: u32) -> Option<ProcessInfo> {
        match self {
            Self::ConPty(master) => master.foreground_command_process(shell),
            Self::Tyttyy(master) => master.foreground_process(),
        }
    }

    pub(crate) fn foreground_command_names(&self, shell: u32) -> Option<Vec<String>> {
        match self {
            Self::ConPty(master) => master.foreground_command_process(shell).map(|p| p.names()),
            Self::Tyttyy(master) => master.foreground_command_names(),
        }
    }

    pub(crate) fn process_cwd(&self, pid: u32, deadline: Instant) -> Option<PathBuf> {
        match self {
            Self::ConPty(master) => master.process_cwd(pid, deadline),
            Self::Tyttyy(master) => master.process_cwd(),
        }
    }

    pub(crate) fn process_command(&self, pid: u32, deadline: Instant) -> Option<ProcessCommand> {
        match self {
            Self::ConPty(master) => master.process_command(pid, deadline),
            Self::Tyttyy(_) => None,
        }
    }

    pub(crate) fn process_is_descendant(
        &self,
        pid: u32,
        ancestor: u32,
        deadline: Instant,
    ) -> Option<bool> {
        match self {
            Self::ConPty(master) => master.process_is_descendant(pid, ancestor, deadline),
            Self::Tyttyy(_) => None,
        }
    }

    pub(crate) fn initial_replay_bytes(&self) -> u64 {
        match self {
            Self::ConPty(master) => master.initial_replay_bytes(),
            Self::Tyttyy(master) => master.initial_replay_bytes(),
        }
    }

    pub(crate) fn tyttyy_echo_state(&self) -> Option<EchoState> {
        match self {
            Self::ConPty(_) => None,
            Self::Tyttyy(master) => Some(master.echo_state()),
        }
    }

    pub(crate) fn tyttyy_connection(
        &self,
    ) -> Option<(std::sync::Arc<crate::tyttyy::TyttyyConnection>, String)> {
        match self {
            Self::ConPty(_) => None,
            Self::Tyttyy(master) => Some(master.connection()),
        }
    }

    pub(crate) fn tyttyy_identity(&self) -> Option<(String, String)> {
        match self {
            Self::ConPty(_) => None,
            Self::Tyttyy(master) => Some((master.host(), master.session_id())),
        }
    }

    pub(crate) fn tyttyy_size(&self) -> Option<PtySize> {
        match self {
            Self::ConPty(_) => None,
            Self::Tyttyy(master) => Some(master.size()),
        }
    }

    pub(crate) fn clear_tyttyy_size(&self) {
        if let Self::Tyttyy(master) = self {
            master.clear_size();
        }
    }

    pub(crate) fn take_initial_replay(&self) -> Vec<Vec<u8>> {
        match self {
            Self::ConPty(_) => Vec::new(),
            Self::Tyttyy(master) => master.take_initial_replay(),
        }
    }

    pub(crate) fn tyttyy_kept_status(&self) -> Option<crate::tyttyy::KeptStatus> {
        match self {
            Self::ConPty(_) => None,
            Self::Tyttyy(master) => master.kept_status(),
        }
    }

    pub(crate) fn tyttyy_report_status(&self, report: &StatusReport) {
        if let Self::Tyttyy(master) = self {
            master.report_status(report);
        }
    }

    pub(crate) fn tyttyy_takeover_writer(&self) -> io::Result<()> {
        match self {
            Self::ConPty(_) => Err(not_tyttyy()),
            Self::Tyttyy(master) => master.takeover_writer(),
        }
    }

    pub(crate) fn tyttyy_reconnect(&self) -> io::Result<()> {
        match self {
            Self::ConPty(_) => Err(not_tyttyy()),
            Self::Tyttyy(master) => master.reconnect(),
        }
    }
}

fn not_tyttyy() -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, "not a tyttyy session")
}

pub(crate) enum AnyChild {
    ConPty(conpty::Child),
    Tyttyy(TyttyyChild),
}

impl AnyChild {
    pub(crate) fn pid(&self) -> u32 {
        match self {
            Self::ConPty(child) => child.pid(),
            Self::Tyttyy(child) => child.pid(),
        }
    }

    pub(crate) fn wait(&self) -> io::Result<ExitStatus> {
        match self {
            Self::ConPty(child) => child.wait(),
            Self::Tyttyy(child) => child.wait(),
        }
    }

    pub(crate) fn exit_status(&self) -> Option<ExitStatus> {
        match self {
            Self::ConPty(child) => child.exit_status(),
            Self::Tyttyy(child) => child.exit_status(),
        }
    }

    pub(crate) fn hangup(&self) -> io::Result<()> {
        match self {
            Self::ConPty(child) => child.hangup(),
            Self::Tyttyy(child) => child.hangup(),
        }
    }

    pub(crate) fn stop_reading(&self) {
        match self {
            Self::ConPty(_) => {}
            Self::Tyttyy(child) => child.stop_reading(),
        }
    }

    /// Leave a `tyttyy` session running; it keeps its own screen, so `_snapshot` is unused.
    pub(crate) fn detach(&self, _snapshot: Option<Vec<u8>>) -> io::Result<()> {
        match self {
            Self::ConPty(_) => Err(io::ErrorKind::Unsupported.into()),
            Self::Tyttyy(child) => child.detach(),
        }
    }
}
