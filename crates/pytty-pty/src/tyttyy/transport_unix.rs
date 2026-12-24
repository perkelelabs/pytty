//! The transport command as a child process with `posix_spawn` (ADR 0015).

use std::ffi::{CString, OsStr};
use std::fs::File;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::ptr;

use rustix::io::FdFlags;
use rustix::process::{Pid, Signal, WaitOptions};

/// The running transport command.
pub(super) struct Process(Pid);

impl Process {
    /// Whether it ended (it is reaped then).
    pub(super) fn ended(&mut self) -> bool {
        matches!(
            rustix::process::waitpid(Some(self.0), WaitOptions::NOHANG),
            Ok(Some(_))
        )
    }

    pub(super) fn terminate(&mut self) {
        let _ = rustix::process::kill_process(self.0, Signal::TERM);
        let _ = rustix::process::waitpid(Some(self.0), WaitOptions::NOHANG);
    }

    /// What it wrote to its standard error: nothing, that is the app's own.
    #[expect(clippy::unused_self, reason = "the API of every system")]
    pub(super) fn error_output(&self) -> Option<String> {
        None
    }
}

/// Start `args`; its standard input and output are the returned files.
pub(super) fn spawn(args: &[String]) -> io::Result<(Process, File, File)> {
    let (in_r, in_w) = rustix::pipe::pipe()?;
    let (out_r, out_w) = rustix::pipe::pipe()?;
    // Also the ends of the child, which gets them as its stdin and stdout: with a second copy,
    // a process that it leaves behind (a session, an ssh master) keeps a dead transport open.
    for end in [&in_r, &in_w, &out_r, &out_w] {
        rustix::io::fcntl_setfd(end, FdFlags::CLOEXEC)?;
    }

    let prog_c = CString::new(OsStr::new(&args[0]).as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in program"))?;
    let mut argv_c = Vec::with_capacity(args.len());
    for a in args {
        argv_c.push(
            CString::new(OsStr::new(a).as_bytes())
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in arg"))?,
        );
    }
    let mut argv_ptrs: Vec<*mut libc::c_char> =
        argv_c.iter().map(|s| s.as_ptr().cast_mut()).collect();
    argv_ptrs.push(ptr::null_mut());

    let env_c: Vec<CString> = std::env::vars_os()
        .filter_map(|(k, v)| {
            let mut buf = Vec::with_capacity(k.len() + 1 + v.len());
            buf.extend_from_slice(k.as_bytes());
            buf.push(b'=');
            buf.extend_from_slice(v.as_bytes());
            CString::new(buf).ok()
        })
        .collect();
    let mut env_ptrs: Vec<*mut libc::c_char> =
        env_c.iter().map(|s| s.as_ptr().cast_mut()).collect();
    env_ptrs.push(ptr::null_mut());

    let mut attrs: MaybeUninit<libc::posix_spawnattr_t> = MaybeUninit::uninit();
    let mut actions: MaybeUninit<libc::posix_spawn_file_actions_t> = MaybeUninit::uninit();
    unsafe {
        let rc = libc::posix_spawnattr_init(attrs.as_mut_ptr());
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc));
        }
        let mut attrs = attrs.assume_init();
        let rc = libc::posix_spawn_file_actions_init(actions.as_mut_ptr());
        if rc != 0 {
            libc::posix_spawnattr_destroy(&mut attrs);
            return Err(io::Error::from_raw_os_error(rc));
        }
        let mut actions = actions.assume_init();

        libc::posix_spawn_file_actions_adddup2(&mut actions, in_r.as_raw_fd(), 0);
        libc::posix_spawn_file_actions_adddup2(&mut actions, out_w.as_raw_fd(), 1);
        libc::posix_spawn_file_actions_addclose(&mut actions, in_w.as_raw_fd());
        libc::posix_spawn_file_actions_addclose(&mut actions, out_r.as_raw_fd());

        let mut pid: libc::pid_t = 0;
        let rc = libc::posix_spawnp(
            &mut pid,
            prog_c.as_ptr(),
            &actions,
            &attrs,
            argv_ptrs.as_ptr(),
            env_ptrs.as_ptr(),
        );
        libc::posix_spawn_file_actions_destroy(&mut actions);
        libc::posix_spawnattr_destroy(&mut attrs);
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc));
        }
        let pid = Pid::from_raw(pid).ok_or_else(|| io::Error::other("invalid transport pid"))?;
        Ok((Process(pid), File::from(in_w), File::from(out_r)))
    }
}
