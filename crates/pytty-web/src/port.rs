//! A port of 127.0.0.1 with a thread for each connection.

use std::io;
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// Listens until it is dropped. The port is free then.
pub struct Port {
    port: u16,
    ended: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Port {
    pub fn listen(
        port: u16,
        serve: impl Fn(TcpStream) + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        let port = listener.local_addr()?.port();
        let ended = Arc::new(AtomicBool::new(false));
        let stop = ended.clone();
        let serve = Arc::new(serve);
        let thread = std::thread::Builder::new()
            .name("pytty-web".into())
            .spawn(move || {
                loop {
                    let stream = listener.accept();
                    if stop.load(Ordering::Acquire) {
                        return;
                    }
                    let Ok((stream, _)) = stream else {
                        // No free files, for example. It must not spin.
                        std::thread::sleep(Duration::from_millis(100));
                        continue;
                    };
                    let serve = serve.clone();
                    let name = std::thread::Builder::new().name("pytty-web-conn".into());
                    let _ = name.spawn(move || serve(stream));
                }
            })?;
        Ok(Self {
            port,
            ended,
            thread: Some(thread),
        })
    }
}

impl Drop for Port {
    fn drop(&mut self) {
        self.ended.store(true, Ordering::Release);
        // The thread waits for a connection.
        let address = (Ipv4Addr::LOCALHOST, self.port).into();
        if TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_ok()
            && let Some(thread) = self.thread.take()
        {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_port_is_free_after_the_end() {
        let port = Port::listen(0, drop).unwrap();
        let number = port.port;
        assert!(Port::listen(number, drop).is_err());
        drop(port);
        // Another test can start a program at this moment, which holds the port until its exec.
        let free = |_| {
            std::thread::sleep(Duration::from_millis(10));
            Port::listen(number, drop).is_ok()
        };
        assert!((0..100).any(free));
    }
}
