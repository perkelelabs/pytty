//! The files and the ports of a machine, for the threads of the network.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, Shutdown, TcpStream};
use std::sync::{Arc, Mutex, PoisonError};

use pytty_core::Workspace;
use pytty_pty::tyttyy::{RemoteStream, TyttyyConnection};

use crate::upload;

/// A connection that one thread reads and another one writes.
pub trait Stream: Send + Sync {
    fn read(&self, data: &mut [u8]) -> io::Result<usize>;
    fn write(&self, data: &[u8]) -> io::Result<usize>;
    /// Nothing more comes from this side.
    fn end(&self);
    fn close(&self);
}

/// One side of a [`Stream`].
pub struct Side<'a>(pub &'a dyn Stream);

impl Read for Side<'_> {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        self.0.read(data)
    }
}

impl Write for Side<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A machine that has terminals. The calls can wait for a network.
pub trait Machine: Send + Sync {
    /// A server that listens on 127.0.0.1 of the machine.
    fn connect(&self, port: u16) -> io::Result<Box<dyn Stream>>;
    /// Writes a new file that only the user can read. Gives its path.
    fn put(&self, name: &str, data: &mut dyn Read, size: u64) -> io::Result<String>;
}

/// The machines of the workspace, by name; `None` is this computer.
pub struct Machines(Mutex<HashMap<Option<String>, Arc<dyn Machine>>>);

impl Default for Machines {
    fn default() -> Self {
        let here: Arc<dyn Machine> = Arc::new(Here);
        Self(Mutex::new(HashMap::from([(None, here)])))
    }
}

impl Machines {
    pub fn get(&self, name: Option<&str>) -> Option<Arc<dyn Machine>> {
        let machines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        machines.get(&name.map(str::to_owned)).cloned()
    }

    /// Takes over the machines that the workspace is connected to.
    pub fn follow(&self, ws: &Workspace) {
        let mut machines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        machines.retain(|name, _| name.is_none());
        machines.extend(ws.machine_connections().map(|(name, conn)| {
            let machine: Arc<dyn Machine> = Arc::new(conn.clone());
            (Some(name.to_owned()), machine)
        }));
    }
}

impl Stream for RemoteStream {
    fn read(&self, data: &mut [u8]) -> io::Result<usize> {
        Read::read(&mut &*self, data)
    }
    fn write(&self, data: &[u8]) -> io::Result<usize> {
        Write::write(&mut &*self, data)
    }
    fn end(&self) {
        let _ = self.shutdown_write();
    }
    fn close(&self) {
        self.close();
    }
}

impl Machine for Arc<TyttyyConnection> {
    fn connect(&self, port: u16) -> io::Result<Box<dyn Stream>> {
        Ok(Box::new(self.open_port(port)?))
    }

    fn put(&self, name: &str, data: &mut dyn Read, size: u64) -> io::Result<String> {
        self.put_file_from(name, data, size)
    }
}

/// This computer, without a detour through `tyttyy`.
struct Here;

impl Stream for TcpStream {
    fn read(&self, data: &mut [u8]) -> io::Result<usize> {
        Read::read(&mut &*self, data)
    }
    fn write(&self, data: &[u8]) -> io::Result<usize> {
        Write::write(&mut &*self, data)
    }
    fn end(&self) {
        let _ = self.shutdown(Shutdown::Write);
    }
    fn close(&self) {
        let _ = self.shutdown(Shutdown::Both);
    }
}

impl Machine for Here {
    fn connect(&self, port: u16) -> io::Result<Box<dyn Stream>> {
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .or_else(|_| TcpStream::connect((Ipv6Addr::LOCALHOST, port)))?;
        Ok(Box::new(stream))
    }

    fn put(&self, name: &str, data: &mut dyn Read, size: u64) -> io::Result<String> {
        upload::keep(name, data, size)
    }
}
