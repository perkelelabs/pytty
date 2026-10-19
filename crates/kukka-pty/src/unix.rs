//! Unix PTY: `posix_openpt`, and a child that starts a new session with the PTY slave as
//! its controlling terminal.

use std::ffi::{CStr, OsStr, OsString};
use std::fs::File;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Stdio;
use std::sync::OnceLock;

use parking_lot::Mutex;
use rustix::fs::{Mode, OFlags};
use rustix::io::{Errno, FdFlags};
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, WaitOptions};
use rustix::pty::OpenptFlags;
use rustix::termios::{self, InputModes, OptionalActions, Winsize};

use crate::{Command, ExitStatus, Pty, PtyMaster, PtyReader, PtySize, PtyWriter};

pub(crate) fn spawn(command: &Command, size: PtySize) -> io::Result<Pty> {
    // macOS rejects O_CLOEXEC in posix_openpt, so set it right after.
    let master = rustix::pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)?;
    rustix::io::fcntl_setfd(&master, FdFlags::CLOEXEC)?;
    rustix::pty::grantpt(&master)?;
    rustix::pty::unlockpt(&master)?;
    let slave_path = rustix::pty::ptsname(&master, Vec::new())?;
    let slave = rustix::fs::open(
        slave_path.as_c_str(),
        OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;

    // UTF-8 aware line editing (backspace over multi-byte characters in cooked mode).
    let mut attrs = termios::tcgetattr(&slave)?;
    attrs.input_modes |= InputModes::IUTF8;
    termios::tcsetattr(&slave, OptionalActions::Now, &attrs)?;
    termios::tcsetwinsize(&master, winsize(size))?;

    let mut cmd = build_command(command);
    cmd.stdin(Stdio::from(slave.try_clone()?))
        .stdout(Stdio::from(slave.try_clone()?))
        .stderr(Stdio::from(slave));
    // SAFETY: the closure only makes async-signal-safe calls (setsid, ioctl, signal).
    unsafe {
        cmd.pre_exec(|| {
            // A new session without a controlling terminal, then make the slave (already on
            // stdin) the controlling terminal so job control and SIGWINCH work.
            rustix::process::setsid()?;
            rustix::process::ioctl_tiocsctty(rustix::stdio::stdin())?;
            for signal in [
                libc::SIGCHLD,
                libc::SIGHUP,
                libc::SIGINT,
                libc::SIGQUIT,
                libc::SIGTERM,
                libc::SIGALRM,
            ] {
                libc::signal(signal, libc::SIG_DFL);
            }
            Ok(())
        });
    }
    let child = cmd.spawn()?;
    let pid = i32::try_from(child.id())
        .ok()
        .and_then(Pid::from_raw)
        .ok_or_else(|| io::Error::other("invalid child pid"))?;
    // Close the parent's copies of the slave so reads see end of file once the child side
    // is gone.
    drop(cmd);

    Ok(Pty {
        reader: PtyReader(File::from(master.try_clone()?)),
        writer: PtyWriter(File::from(master.try_clone()?)),
        master: PtyMaster(Master(master)),
        child: crate::Child(Child {
            pid,
            reaped: Mutex::new(false),
            status: OnceLock::new(),
        }),
    })
}

fn build_command(command: &Command) -> std::process::Command {
    let (program, argv0) = match command.program() {
        Some(program) => (program.to_owned(), program.to_owned()),
        None => {
            let shell = user_shell();
            let argv0 = login_argv0(&shell);
            (shell, argv0)
        }
    };
    let mut cmd = std::process::Command::new(program);
    cmd.arg0(argv0).args(&command.args);
    if let Some(dir) = command.working_dir() {
        cmd.current_dir(dir);
    }
    for (key, value) in command.env_changes() {
        match value {
            Some(value) => cmd.env(key, value),
            None => cmd.env_remove(key),
        };
    }
    cmd
}

/// A leading dash in `argv[0]` makes a shell a login shell.
fn login_argv0(shell: &OsStr) -> OsString {
    let mut argv0 = OsString::from("-");
    argv0.push(Path::new(shell).file_name().unwrap_or(shell));
    argv0
}

/// `$SHELL`, else the login shell from the password database, else `/bin/sh`.
fn user_shell() -> OsString {
    std::env::var_os("SHELL")
        .filter(|shell| Path::new(shell).is_absolute())
        .or_else(passwd_shell)
        .unwrap_or_else(|| "/bin/sh".into())
}

fn passwd_shell() -> Option<OsString> {
    let mut passwd = MaybeUninit::<libc::passwd>::uninit();
    let mut buf = vec![0 as libc::c_char; 1024];
    let mut result = std::ptr::null_mut();
    loop {
        // SAFETY: all pointers are valid for the given buffer sizes.
        let rc = unsafe {
            libc::getpwuid_r(
                libc::getuid(),
                passwd.as_mut_ptr(),
                buf.as_mut_ptr(),
                buf.len(),
                &mut result,
            )
        };
        if rc == libc::ERANGE && buf.len() < 1 << 20 {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if rc != 0 || result.is_null() {
            return None;
        }
        break;
    }
    // SAFETY: getpwuid_r succeeded, so `passwd` is initialized and `pw_shell` points into
    // `buf`, which is still alive.
    let shell = unsafe { CStr::from_ptr(passwd.assume_init().pw_shell) };
    (!shell.is_empty()).then(|| OsStr::from_bytes(shell.to_bytes()).to_owned())
}

fn winsize(size: PtySize) -> Winsize {
    Winsize {
        ws_row: size.rows,
        ws_col: size.cols,
        ws_xpixel: size.cols.saturating_mul(size.cell_width),
        ws_ypixel: size.rows.saturating_mul(size.cell_height),
    }
}

pub(crate) struct Master(OwnedFd);

impl Master {
    pub(crate) fn resize(&self, size: PtySize) -> io::Result<()> {
        Ok(termios::tcsetwinsize(&self.0, winsize(size))?)
    }
}

pub(crate) struct Child {
    pid: Pid,
    /// Set (under the lock) when the child has been reaped, after which its pid may be
    /// recycled and must not be signalled.
    reaped: Mutex<bool>,
    status: OnceLock<ExitStatus>,
}

impl Child {
    pub(crate) fn pid(&self) -> u32 {
        self.pid.as_raw_pid().unsigned_abs()
    }

    pub(crate) fn wait(&self) -> io::Result<ExitStatus> {
        if let Some(status) = self.status.get() {
            return Ok(*status);
        }
        // Block without reaping: a zombie keeps its pid, so `hangup` stays safe until
        // `reaped` is set below.
        retry_eintr(|| {
            rustix::process::waitid(
                WaitId::Pid(self.pid),
                WaitIdOptions::EXITED | WaitIdOptions::NOWAIT,
            )
        })?;
        let mut reaped = self.reaped.lock();
        let status =
            retry_eintr(|| rustix::process::waitpid(Some(self.pid), WaitOptions::empty()))?
                .map(|(_, status)| ExitStatus {
                    code: status.exit_status(),
                    signal: status.terminating_signal(),
                })
                .ok_or_else(|| io::Error::other("waitpid returned no status"))?;
        *reaped = true;
        Ok(*self.status.get_or_init(|| status))
    }

    pub(crate) fn exit_status(&self) -> Option<ExitStatus> {
        self.status.get().copied()
    }

    pub(crate) fn hangup(&self) -> io::Result<()> {
        let reaped = self.reaped.lock();
        if *reaped {
            return Ok(());
        }
        // The child is a session leader, so its pid is also its process group id.
        match rustix::process::kill_process_group(self.pid, Signal::HUP) {
            Ok(()) | Err(Errno::SRCH) => Ok(()),
            Err(err) => Err(err.into()),
        }
    }
}

fn retry_eintr<T>(mut f: impl FnMut() -> rustix::io::Result<T>) -> io::Result<T> {
    loop {
        match f() {
            Err(Errno::INTR) => continue,
            result => return Ok(result?),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_shell_argv0() {
        assert_eq!(login_argv0(OsStr::new("/bin/zsh")), "-zsh");
        assert_eq!(login_argv0(OsStr::new("fish")), "-fish");
    }

    #[test]
    fn user_shell_is_absolute() {
        assert!(Path::new(&user_shell()).is_absolute());
    }
}
