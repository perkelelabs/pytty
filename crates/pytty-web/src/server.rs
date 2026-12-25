//! The connections of the browsers: the files of the page, and the WebSocket of each one.

use std::io::{self, BufReader, Write as _};
use std::net::{Shutdown, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use pytty_core::Config;

use crate::access::Machines;
use crate::app::{Input, Output, Place};
use crate::forward::Links;
use crate::http::{Request, respond};
use crate::socket::{self, Kind, Message};
use crate::wake::Wake;
use crate::{page, upload};

/// A phone that sleeps says no goodbye. The server asks each browser for a sign of life, and one
/// that gives none is gone.
const PING: Duration = Duration::from_secs(20);
const SILENCE: Duration = Duration::from_secs(50);

/// Who gets in.
#[derive(Clone)]
pub enum Door {
    Anyone,
    /// One Tailscale login, which `tailscale serve` names.
    Owner(Arc<Owner>),
}

pub struct Owner {
    config: Config,
    /// The login that got in last.
    known: Mutex<Option<String>>,
}

impl Door {
    pub fn owner(config: Config) -> Self {
        let known = Mutex::new(None);
        Self::Owner(Arc::new(Owner { config, known }))
    }

    pub fn lets_in(&self, request: &Request) -> bool {
        match self {
            Self::Anyone => true,
            Self::Owner(owner) => owner.is(request),
        }
    }
}

impl Owner {
    fn is(&self, request: &Request) -> bool {
        let known = || self.known.lock().unwrap_or_else(PoisonError::into_inner);
        if request.login().is_none() {
            return false;
        }
        if known()
            .as_deref()
            .is_some_and(|login| request.is_from(login))
        {
            return true;
        }
        // This device can have a new user since the last time.
        match pytty_core::cluster::owner(&self.config) {
            Ok(owner) => {
                let is = request.is_from(&owner);
                *known() = Some(owner);
                is
            }
            Err(err) => {
                log::warn!("web page: nobody gets in: the owner is not known: {err}");
                false
            }
        }
    }
}

pub struct Server {
    page: PathBuf,
    door: Door,
    links: Arc<Links>,
    machines: Arc<Machines>,
    inputs: Sender<Input>,
    wake: Arc<Wake>,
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
        let mut reader = BufReader::new(stream);
        let request = Request::read(&mut reader)?;
        if !self.door.lets_in(&request) {
            return respond(stream, "403 Forbidden", &[], b"This is not your pytty.\n");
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
        self.talk(stream, &mut reader, place)
    }

    fn talk(
        &self,
        stream: &TcpStream,
        reader: &mut BufReader<&TcpStream>,
        place: Option<Place>,
    ) -> io::Result<()> {
        static CLIENTS: AtomicU64 = AtomicU64::new(1);
        let client = CLIENTS.fetch_add(1, Ordering::Relaxed);
        let (outputs, to_send) = channel();
        let to_client = stream.try_clone()?;
        let pongs = outputs.clone();
        let sender = std::thread::Builder::new().name("pytty-web-send".into());
        sender.spawn(move || send(&to_client, &to_send))?;
        self.tell(Input::Open(client, outputs, place));
        let result = loop {
            match socket::read(reader) {
                Ok(Message::Text(text)) => match serde_json::from_str(&text) {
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
