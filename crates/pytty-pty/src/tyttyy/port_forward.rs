//! A port of another machine on the loopback of this device, as `ssh -L` does it.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use super::{RemoteStream, TyttyyConnection};

/// Listens until it is dropped. Its open connections go on.
pub struct PortForward {
    port: u16,
    stopped: Arc<AtomicBool>,
}

impl PortForward {
    /// Each connection to the loopback goes to `port` on the loopback of the machine of `conn`.
    /// The port here is the same when it is free, because pages have it in their addresses.
    pub fn start(conn: Arc<TyttyyConnection>, port: u16) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .or_else(|_| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)))?;
        let here = listener.local_addr()?.port();
        let stopped = Arc::new(AtomicBool::new(false));
        // "localhost" is this one first in many programs.
        let v6 = TcpListener::bind((Ipv6Addr::LOCALHOST, here)).ok();
        for listener in [Some(listener), v6].into_iter().flatten() {
            let (conn, stopped) = (conn.clone(), stopped.clone());
            thread::Builder::new()
                .name("port-forward".into())
                .spawn(move || listen(listener, &conn, port, &stopped))?;
        }
        Ok(Self {
            port: here,
            stopped,
        })
    }

    /// The port here.
    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for PortForward {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        // The threads look at `stopped` after a connection.
        for address in [
            SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)),
            SocketAddr::from((Ipv6Addr::LOCALHOST, self.port)),
        ] {
            let _ = TcpStream::connect_timeout(&address, Duration::from_millis(200));
        }
    }
}

fn listen(
    mut listener: TcpListener,
    conn: &Arc<TyttyyConnection>,
    port: u16,
    stopped: &AtomicBool,
) {
    let Ok(address) = listener.local_addr() else {
        return;
    };
    loop {
        let accepted = listener.accept();
        if stopped.load(Ordering::Acquire) {
            return;
        }
        match accepted {
            Ok((stream, _)) => {
                let conn = conn.clone();
                thread::spawn(move || {
                    if let Err(err) = serve(&stream, &conn, port) {
                        log::debug!("port {port} of {}: {err}", conn.host());
                    }
                    let _ = stream.shutdown(Shutdown::Both);
                });
            }
            // iOS takes the listeners of an app that it stopped in the background.
            Err(_) => {
                thread::sleep(Duration::from_millis(200));
                if let Ok(new) = TcpListener::bind(address) {
                    listener = new;
                }
            }
        }
    }
}

fn serve(stream: &TcpStream, conn: &Arc<TyttyyConnection>, port: u16) -> io::Result<()> {
    let _ = stream.set_nodelay(true);
    conn.wait_connected(Duration::from_secs(10));
    let remote = conn.open_port(port)?;
    thread::scope(|scope| {
        scope.spawn(|| {
            let _ = copy(&mut &*stream, &mut &remote);
            let _ = remote.shutdown_write();
        });
        let result = copy(&mut &remote, &mut &*stream);
        // Also ends the other direction, where a browser keeps its side open.
        let _ = stream.shutdown(Shutdown::Both);
        RemoteStream::close(&remote);
        result
    })
}

/// Unlike `io::copy`, no buffer in between holds back a small message.
fn copy(from: &mut impl Read, to: &mut impl Write) -> io::Result<()> {
    let mut buffer = vec![0; 64 << 10];
    loop {
        match from.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(n) => to.write_all(&buffer[..n])?,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
}
