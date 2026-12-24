//! Live session migration (`tyttyy adopt` / `tyttyy handoff`): a PTY's master descriptor
//! moves between this process and a local `tyttyy` holder with `SCM_RIGHTS`.

use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, OwnedFd};

#[cfg(target_vendor = "apple")]
use rustix::io::FdFlags;

use super::{Dec, Enc, MAX_FRAME};
use crate::PtySize;

#[derive(Clone, Debug)]
pub struct TyttyyAdoptRequest {
    pub child_pid: u32,
    pub size: PtySize,
    pub name: Option<String>,
    pub cwd: Option<String>,
    pub command: Vec<String>,
    pub tags: Vec<(String, String)>,
    pub seed: Vec<u8>,
}

#[derive(Debug)]
pub struct TyttyyHandedOff {
    pub master: OwnedFd,
    pub child_pid: u32,
    pub size: PtySize,
    pub snapshot: Vec<u8>,
    pub cwd: Option<String>,
    pub command: Vec<String>,
    pub name: Option<String>,
    pub tags: Vec<(String, String)>,
}

fn spawn_with_socket_fd3(
    args: &[String],
) -> io::Result<(std::process::Child, std::os::unix::net::UnixStream)> {
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::CommandExt;

    if args.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "empty tyttyy command",
        ));
    }
    let (ours, theirs) = UnixStream::pair()?;
    let fd = theirs.as_raw_fd();
    let mut cmd = std::process::Command::new(&args[0]);
    cmd.args(&args[1..]).stdin(std::process::Stdio::null());
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        cmd.pre_exec(move || {
            if fd == 3 {
                let flags = libc::fcntl(3, libc::F_GETFD);
                libc::fcntl(3, libc::F_SETFD, flags & !libc::FD_CLOEXEC);
            } else if libc::dup2(fd, 3) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = cmd.spawn()?;
    drop(theirs);
    Ok((child, ours))
}

fn scm_send_frame(
    stream: &std::os::unix::net::UnixStream,
    tag: u8,
    req_id: u64,
    body: &[u8],
    fd: Option<std::os::fd::BorrowedFd<'_>>,
) -> io::Result<()> {
    use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags};
    #[cfg(not(target_vendor = "apple"))]
    const SEND_FLAGS: SendFlags = SendFlags::NOSIGNAL;
    #[cfg(target_vendor = "apple")]
    const SEND_FLAGS: SendFlags = SendFlags::empty();
    #[cfg(target_vendor = "apple")]
    rustix::net::sockopt::set_socket_nosigpipe(stream, true)?;

    let payload_len = 9usize
        .checked_add(body.len())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "frame too large"))?;
    let mut frame = Vec::with_capacity(4 + payload_len);
    frame.extend_from_slice(&(payload_len as u32).to_le_bytes());
    frame.push(tag);
    frame.extend_from_slice(&req_id.to_le_bytes());
    frame.extend_from_slice(body);

    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut ancillary = SendAncillaryBuffer::new(&mut space);
    let fds;
    if let Some(fd) = fd {
        fds = [fd];
        ancillary.push(SendAncillaryMessage::ScmRights(&fds));
    }
    let mut sent = loop {
        match rustix::net::sendmsg(
            stream,
            &[std::io::IoSlice::new(&frame)],
            &mut ancillary,
            SEND_FLAGS,
        ) {
            Err(rustix::io::Errno::INTR) => continue,
            other => break other?,
        }
    };
    while sent < frame.len() {
        match rustix::net::send(stream, &frame[sent..], SEND_FLAGS) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "short write on unix socket",
                ));
            }
            Ok(n) => sent += n,
            Err(rustix::io::Errno::INTR) => continue,
            Err(err) => return Err(err.into()),
        }
    }
    Ok(())
}

type ScmFrame = (u8, u64, Vec<u8>, Option<OwnedFd>);

fn scm_recv_frame(stream: &std::os::unix::net::UnixStream) -> io::Result<Option<ScmFrame>> {
    use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags};
    #[cfg(not(target_vendor = "apple"))]
    const RECV_FLAGS: RecvFlags = RecvFlags::CMSG_CLOEXEC;
    #[cfg(target_vendor = "apple")]
    const RECV_FLAGS: RecvFlags = RecvFlags::empty();

    let mut fds: Vec<OwnedFd> = Vec::new();
    let recv_exact =
        |dst: &mut [u8], fds: &mut Vec<OwnedFd>, allow_eof: bool| -> io::Result<bool> {
            let mut off = 0usize;
            while off < dst.len() {
                let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(4))];
                let mut ancillary = RecvAncillaryBuffer::new(&mut space);
                let res = match rustix::net::recvmsg(
                    stream,
                    &mut [std::io::IoSliceMut::new(&mut dst[off..])],
                    &mut ancillary,
                    RECV_FLAGS,
                ) {
                    Err(rustix::io::Errno::INTR) => continue,
                    other => other?,
                };
                for msg in ancillary.drain() {
                    if let RecvAncillaryMessage::ScmRights(iter) = msg {
                        for fd in iter {
                            #[cfg(target_vendor = "apple")]
                            rustix::io::fcntl_setfd(&fd, FdFlags::CLOEXEC)?;
                            fds.push(fd);
                        }
                    }
                }
                if res.bytes == 0 {
                    if allow_eof && off == 0 {
                        return Ok(false);
                    }
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "unexpected EOF reading tyttyy scm frame",
                    ));
                }
                off += res.bytes;
            }
            Ok(true)
        };

    let mut len_buf = [0u8; 4];
    if !recv_exact(&mut len_buf, &mut fds, true)? {
        return Ok(None);
    }
    let payload_len = u32::from_le_bytes(len_buf) as usize;
    if !(9..=MAX_FRAME).contains(&payload_len) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid tyttyy frame length {payload_len}"),
        ));
    }
    let mut payload = vec![0u8; payload_len];
    recv_exact(&mut payload, &mut fds, false)?;
    let tag = payload[0];
    let req_id = u64::from_le_bytes(payload[1..9].try_into().unwrap());
    let body = payload[9..].to_vec();
    Ok(Some((tag, req_id, body, fds.into_iter().next())))
}

/// Transfer an existing PTY master fd and child PID into a local `tyttyy` holder.
/// `adopt_cmd` should invoke `tyttyy adopt --socket-fd 3` (optionally via `flatpak-spawn`).
pub fn adopt_into_tyttyy(
    adopt_cmd: &[String],
    req: &TyttyyAdoptRequest,
    master: OwnedFd,
) -> io::Result<String> {
    use std::os::fd::AsFd;

    let (mut child, sock) = spawn_with_socket_fd3(adopt_cmd)?;
    let mut e = Enc::new();
    e.u32(req.child_pid);
    e.size(req.size);
    e.opt_str(req.name.as_deref());
    e.opt_str(req.cwd.as_deref());
    e.str_vec(&req.command);
    e.kv_vec(&req.tags);
    e.bytes(&req.seed);

    scm_send_frame(&sock, 1, 1, &e.0, Some(master.as_fd()))?;
    drop(master);

    let reply = scm_recv_frame(&sock)?;
    drop(sock);
    let _ = child.wait();

    let Some((tag, _, body, _)) = reply else {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "tyttyy adopt closed without reply",
        ));
    };
    let mut d = Dec::new(&body);
    match tag {
        1 => d.str(),
        2 => Err(io::Error::other(d.str()?)),
        other => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unexpected tyttyy adopt reply tag {other}"),
        )),
    }
}

/// Request a live handoff from a local `tyttyy` holder, returning its PTY master fd and state.
/// `handoff_cmd` should invoke `tyttyy handoff --socket-fd 3 <id>` (optionally via `flatpak-spawn`).
pub fn handoff_from_tyttyy(handoff_cmd: &[String]) -> io::Result<TyttyyHandedOff> {
    let (mut child, sock) = spawn_with_socket_fd3(handoff_cmd)?;
    let reply = scm_recv_frame(&sock)?;
    drop(sock);
    let _ = child.wait();

    let Some((tag, _, body, maybe_fd)) = reply else {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "tyttyy handoff closed without reply",
        ));
    };
    let mut d = Dec::new(&body);
    match tag {
        7 => {
            let master = maybe_fd.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "tyttyy handoff reply missing PTY master fd",
                )
            })?;
            let child_pid = d.u32()?;
            let size = d.size()?;
            let snapshot = d.bytes()?;
            let cwd = d.opt_str()?;
            let command = (0..d.u32()?)
                .map(|_| d.str())
                .collect::<io::Result<Vec<_>>>()?;
            let name = d.opt_str()?;
            let tags = (0..d.u32()?)
                .map(|_| Ok((d.str()?, d.str()?)))
                .collect::<io::Result<Vec<_>>>()?;
            Ok(TyttyyHandedOff {
                master,
                child_pid,
                size,
                snapshot,
                cwd,
                command,
                name,
                tags,
            })
        }
        3 => Err(io::Error::other(d.str()?)),
        other => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unexpected tyttyy handoff reply tag {other}"),
        )),
    }
}
