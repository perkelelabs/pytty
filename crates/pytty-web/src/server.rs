//! The connections of the browsers: the files of the page, and the WebSocket of each one.

use std::collections::{HashMap, HashSet};
use std::io::{self, BufReader, Write as _};
use std::net::{IpAddr, Shutdown, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use pytty_core::Config;
use pytty_core::cluster::Tailscale;
use serde_json::{Value, json};

use crate::access::Machines;
use crate::app::{ClientId, Input, Output, Place};
use crate::forward::Links;
use crate::http::{Request, respond};
use crate::socket::{self, Kind, Message};
use crate::wake::Wake;
use crate::wrist::Wrist;
use crate::{page, upload};

/// A phone that sleeps says no goodbye. The server asks each browser for a sign of life, and one
/// that gives none is gone.
const PING: Duration = Duration::from_secs(20);
const SILENCE: Duration = Duration::from_secs(50);
/// How often the devices of the open connections are checked again.
const CHECK: Duration = Duration::from_secs(10);
/// How long a device that got in is not checked again: a changed list counts after this.
const DEVICE_KNOWN: Duration = Duration::from_secs(3);

/// Who gets in.
#[derive(Clone)]
pub enum Door {
    Anyone,
    /// One Tailscale login, which `tailscale serve` names.
    Owner(Arc<Owner>),
}

/// Whether the device at an address of the tailnet can use the page of this owner.
type Devices = dyn Fn(IpAddr, &str) -> io::Result<()> + Send + Sync;

pub struct Owner {
    config: Config,
    devices: Box<Devices>,
    /// The login of the owner, as far as it is known.
    login: Mutex<Option<String>>,
    /// The device that got in last, and when. A page makes many requests at once.
    device: Mutex<Option<(IpAddr, Instant)>>,
    /// The connections that are open, by a number.
    open: Mutex<HashMap<u64, (IpAddr, TcpStream)>>,
    watches: AtomicBool,
}

/// A connection that ends when its device may not use the page any more.
pub struct Watched(Option<(Arc<Owner>, u64)>);

impl Drop for Watched {
    fn drop(&mut self) {
        if let Some((owner, number)) = &self.0 {
            lock(&owner.open).remove(number);
        }
    }
}

impl Door {
    pub fn owner(config: Config) -> Self {
        Self::with_devices(config, |address, owner| {
            Tailscale::default().admit_address(address, owner)
        })
    }

    pub fn with_devices(
        config: Config,
        devices: impl Fn(IpAddr, &str) -> io::Result<()> + Send + Sync + 'static,
    ) -> Self {
        Self::Owner(Arc::new(Owner {
            config,
            devices: Box::new(devices),
            login: Mutex::default(),
            device: Mutex::default(),
            open: Mutex::default(),
            watches: AtomicBool::new(false),
        }))
    }

    /// Before the request is read: only `tailscale serve` tells the truth in the headers.
    pub fn check_sender(&self, stream: &TcpStream) -> io::Result<()> {
        match self {
            Self::Anyone => Ok(()),
            Self::Owner(_) => pytty_core::cluster::check_sender(stream)
                .inspect_err(|err| log::warn!("web page: a connection is refused: {err}")),
        }
    }

    pub fn lets_in(&self, request: &Request) -> bool {
        match self {
            Self::Anyone => true,
            Self::Owner(owner) => match owner.check(request) {
                Ok(()) => true,
                Err(err) => {
                    log::warn!("web page: refused: {err}");
                    false
                }
            },
        }
    }
}

impl Door {
    /// Checks the device of the request again and again, and closes the connection when it is
    /// refused. After [`Self::lets_in`], for as long as the answer lives.
    pub fn watch(&self, stream: &TcpStream, request: &Request) -> io::Result<Watched> {
        static NUMBERS: AtomicU64 = AtomicU64::new(1);
        let (Self::Owner(owner), Some(address)) = (self, request.forwarded_for()) else {
            return Ok(Watched(None));
        };
        let number = NUMBERS.fetch_add(1, Ordering::Relaxed);
        lock(&owner.open).insert(number, (address, stream.try_clone()?));
        let watched = Watched(Some((owner.clone(), number)));
        if !owner.watches.swap(true, Ordering::Relaxed) {
            let owner = Arc::downgrade(owner);
            let thread = std::thread::Builder::new().name("pytty-web-door".into());
            thread.spawn(move || {
                loop {
                    std::thread::sleep(CHECK);
                    let Some(owner) = owner.upgrade() else { break };
                    owner.check_open(Duration::from_secs(1));
                }
            })?;
        }
        Ok(watched)
    }
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Owner {
    /// `pause`: a list that an editor writes now can be away for a moment.
    fn check_open(&self, pause: Duration) {
        let Some(owner) = lock(&self.login).clone() else {
            return;
        };
        let addresses: HashSet<IpAddr> = lock(&self.open).values().map(|(ip, _)| *ip).collect();
        for address in addresses {
            let check = || (self.devices)(address, &owner);
            let again = |_| {
                std::thread::sleep(pause);
                check()
            };
            if let Err(err) = check().or_else(again) {
                log::warn!("web page: the connections of a device end: {err}");
                let mut open = lock(&self.open);
                open.retain(|_, (ip, stream)| {
                    if *ip == address {
                        let _ = stream.shutdown(Shutdown::Both);
                    }
                    *ip != address
                });
            }
        }
    }

    fn check(&self, request: &Request) -> io::Result<()> {
        let login = request.login();
        let login = login.ok_or_else(|| io::Error::other("no Tailscale login"))?;
        let address = request.forwarded_for();
        let address = address.ok_or_else(|| io::Error::other("no address of the device"))?;
        let known = lock(&self.login).clone();
        let known = known.filter(|owner| request.is_from(owner));
        let owner = match known {
            Some(owner) => owner,
            // Not known yet, or this device has a new user.
            None => {
                let owner = pytty_core::cluster::owner(&self.config)?;
                *lock(&self.login) = Some(owner.clone());
                owner
            }
        };
        if !request.is_from(&owner) {
            return Err(io::Error::other(format!("{login} is not the owner")));
        }
        let last = *lock(&self.device);
        if last.is_some_and(|(ip, at)| ip == address && at.elapsed() < DEVICE_KNOWN) {
            return Ok(());
        }
        (self.devices)(address, &owner)?;
        *lock(&self.device) = Some((address, Instant::now()));
        Ok(())
    }
}

pub struct Server {
    page: PathBuf,
    door: Door,
    links: Arc<Links>,
    machines: Arc<Machines>,
    inputs: Sender<Input>,
    wake: Arc<Wake>,
    wrist: Wrist,
}

/// The number of a new client.
pub fn next_client() -> ClientId {
    static CLIENTS: AtomicU64 = AtomicU64::new(1);
    CLIENTS.fetch_add(1, Ordering::Relaxed)
}

impl Server {
    pub fn new(
        page: PathBuf,
        door: Door,
        links: Arc<Links>,
        machines: Arc<Machines>,
        inputs: Sender<Input>,
        wake: Arc<Wake>,
    ) -> Self {
        Self {
            page,
            door,
            links,
            machines,
            wrist: Wrist::new(inputs.clone(), wake.clone()),
            inputs,
            wake,
        }
    }

    pub fn serve(&self, stream: &TcpStream) {
        if let Err(err) = self.answer(stream) {
            log::debug!("connection: {err}");
        }
    }

    fn tell(&self, input: Input) {
        let _ = self.inputs.send(input);
        self.wake.now();
    }

    fn answer(&self, stream: &TcpStream) -> io::Result<()> {
        let _ = stream.set_nodelay(true);
        stream.set_read_timeout(Some(SILENCE))?;
        stream.set_write_timeout(Some(SILENCE))?;
        self.door.check_sender(stream)?;
        let mut reader = BufReader::new(stream);
        let request = Request::read(&mut reader)?;
        if !self.door.lets_in(&request) {
            return respond(stream, "403 Forbidden", &[], b"This is not your pytty.\n");
        }
        let _watched = self.door.watch(stream, &request)?;
        if request.path.starts_with("/wrist/") {
            return self.wrist.answer(stream, &request, &mut reader);
        }
        if request.method == "POST" && request.path == "/upload" {
            return upload::receive(stream, &request, &mut reader, &self.machines);
        }
        if request.method != "GET" {
            return respond(stream, "405 Method Not Allowed", &[], b"");
        }
        if request.path == "/open" {
            return self.links.open(stream, &request);
        }
        if request.path != "/ws" {
            return page::serve(stream, &request, &self.page);
        }
        let key = request.header("sec-websocket-key");
        let Some(key) = key.filter(|_| request.is_same_origin()) else {
            return respond(stream, "403 Forbidden", &[], b"");
        };
        let mut writer = stream;
        write!(
            writer,
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Accept: {}\r\n\r\n",
            socket::accept_key(key)
        )?;
        let pane = request.query("pane").parse().ok();
        let place = pane.map(|pane| (request.query("server").to_owned(), pane));
        let dark = request.query("light").is_empty();
        self.talk(stream, &mut reader, place, dark)
    }

    fn talk(
        &self,
        stream: &TcpStream,
        reader: &mut BufReader<&TcpStream>,
        place: Option<Place>,
        dark: bool,
    ) -> io::Result<()> {
        let client = next_client();
        let (outputs, to_send) = channel();
        let to_client = stream.try_clone()?;
        let pongs = outputs.clone();
        let sender = std::thread::Builder::new().name("pytty-web-send".into());
        sender.spawn(move || send(&to_client, &to_send))?;
        self.tell(Input::Open(client, outputs, place, dark));
        let result = loop {
            match socket::read(reader) {
                Ok(Message::Text(text)) => match serde_json::from_str::<Value>(&text) {
                    // A page does not see the pings of the protocol, so it has its own.
                    Ok(message) if message["t"] == "ping" => {
                        drop(pongs.send(Output::Json(json!({ "t": "pong" }))));
                    }
                    Ok(message) => self.tell(Input::Message(client, message)),
                    Err(err) => break Err(io::Error::other(err)),
                },
                Ok(Message::Ping(data)) => drop(pongs.send(Output::Pong(data))),
                Ok(Message::Pong) => {}
                Ok(Message::Close) => break Ok(()),
                Err(err) => break Err(err),
            }
        };
        self.tell(Input::Closed(client));
        let _ = stream.shutdown(Shutdown::Both);
        result
    }
}

/// Sends until the app drops the client or the connection ends.
fn send(mut stream: &TcpStream, outputs: &Receiver<Output>) {
    loop {
        let result = match outputs.recv_timeout(PING) {
            Ok(Output::Json(value)) => {
                socket::write(&mut stream, Kind::Text, value.to_string().as_bytes())
            }
            Ok(Output::Frame(bytes)) => socket::write(&mut stream, Kind::Binary, &bytes),
            Ok(Output::Pong(bytes)) => socket::write(&mut stream, Kind::Pong, &bytes),
            Err(RecvTimeoutError::Timeout) => socket::write(&mut stream, Kind::Ping, b""),
            Ok(Output::End) | Err(RecvTimeoutError::Disconnected) => break,
        };
        if result.is_err() {
            break;
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
}

#[cfg(test)]
mod tests {
    use std::io::Read as _;
    use std::net::TcpListener;

    use super::*;

    #[test]
    fn the_connections_of_a_device_end_when_it_leaves_the_list() {
        let mut config = Config::default();
        config.cluster.owner = "me".into();
        let listed = Arc::new(AtomicBool::new(true));
        let list = listed.clone();
        let door = Door::with_devices(config, move |address, _| {
            let other = address.to_string() == "100.64.0.2";
            match other || list.load(Ordering::Relaxed) {
                true => Ok(()),
                false => Err(io::Error::other("not in the list")),
            }
        });
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let connect = |address: &str| {
            let browser = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let head = format!(
                "GET / HTTP/1.1\r\nTailscale-User-Login: me\r\nX-Forwarded-For: {address}\r\n\r\n"
            );
            let request = Request::read(&mut head.as_bytes()).unwrap();
            let (stream, _) = listener.accept().unwrap();
            assert!(door.lets_in(&request));
            let watched = door.watch(&stream, &request).unwrap();
            let wait = Some(Duration::from_millis(100));
            browser.set_read_timeout(wait).unwrap();
            (browser, stream, watched)
        };
        let phone = connect("100.64.0.1");
        let laptop = connect("100.64.0.2");
        let is_open = |browser: &TcpStream| (&*browser).read(&mut [0]).is_err();
        let Door::Owner(owner) = &door else {
            unreachable!()
        };
        owner.check_open(Duration::ZERO);
        assert!(is_open(&phone.0) && is_open(&laptop.0));
        listed.store(false, Ordering::Relaxed);
        owner.check_open(Duration::ZERO);
        assert!(!is_open(&phone.0) && is_open(&laptop.0));
        drop((phone, laptop));
        assert!(lock(&owner.open).is_empty());
    }
}
