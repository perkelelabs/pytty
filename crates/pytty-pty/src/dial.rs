//! Connections to other machines. An app that is a device of the tailnet itself (iOS) has no
//! route to it in the kernel, so it makes them with a dialer of its own.

use std::io;
use std::net::{TcpStream, ToSocketAddrs as _};
use std::os::fd::OwnedFd;
use std::sync::OnceLock;
use std::time::Duration;

/// Connects to `host:port`. The socket can be a Unix stream socket: its two sides must end
/// together, and the options of TCP can fail on it.
pub type Dialer = fn(&str, Duration) -> io::Result<OwnedFd>;

static DIALER: OnceLock<Dialer> = OnceLock::new();

/// Makes each later [`dial`] use `dialer`. Only the first call has an effect.
pub fn set_dialer(dialer: Dialer) {
    let _ = DIALER.set(dialer);
}

/// Connects to `host:port`, by default with TCP of the system. `timeout` is for each address
/// of the host. Blocks.
pub fn dial(address: &str, timeout: Duration) -> io::Result<OwnedFd> {
    DIALER.get().map_or_else(
        || system(address, timeout),
        |dialer| dialer(address, timeout),
    )
}

fn system(address: &str, timeout: Duration) -> io::Result<OwnedFd> {
    let mut last = io::Error::from(io::ErrorKind::NotFound);
    for address in address.to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, timeout) {
            Ok(stream) => {
                stream.set_nodelay(true)?;
                return Ok(stream.into());
            }
            Err(err) => last = err,
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use std::io::Read as _;
    use std::net::TcpListener;

    use super::*;

    #[test]
    fn the_system_connects_and_says_why_not() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let socket = system(&address, Duration::from_secs(5)).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        drop(socket);
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
        // Not the port of `listener` after a drop: a process that a parallel test starts has a
        // copy of the listener until its `exec`, and the port accepts connections until then.
        assert!(system("127.0.0.1:0", Duration::from_secs(5)).is_err());
    }
}
