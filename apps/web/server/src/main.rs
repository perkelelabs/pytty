//! pytty as a web page. The core runs here without a window: tabs, splits, spaces, agents and
//! shortcuts are the same as in the native apps. A browser draws the panes with the renderer of
//! pytty (`apps/web/client`) and everything around them with `apps/web/page`.

mod app;
mod chat;
mod forward;
mod http;
mod page;
mod socket;
mod state;
mod upload;

use std::io::{self, BufReader, Write as _};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use app::{Input, Output};
use forward::Links;
use http::{Request, respond};
use socket::{Kind, Message};

const HELP: &str = "pytty-web: pytty as a web page

  pytty-web --owner <login> [--agent <command>] [--port <port>]
            [--links <first>-<last>] [--page <folder>]

  --owner <login>   Only this Tailscale login gets in. The page listens on 127.0.0.1;
                    `tailscale serve` brings it to other devices and names the login.
  --anyone          Every program and user of this computer gets in, for tests.
  --agent <command> The page has a button that runs this command of your shell in a new tab.
  --port <port>     8790 without it.
  --links <first>-<last>
                    Ports for web servers of this computer: a link to 127.0.0.1 in a pane
                    opens through one of them. `tailscale serve` must bring each of them out
                    with the same number.
  --page <folder>   The files of the page; `share/pytty-web` next to the folder of the
                    program without it.";

struct Options {
    /// `None`: anyone.
    owner: Option<String>,
    agent: Option<String>,
    port: u16,
    links: Option<RangeInclusive<u16>>,
    page: PathBuf,
}

fn options(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    let (mut owner, mut anyone, mut agent, mut port, mut page) = (None, false, None, 8790, None);
    // No ports.
    let mut links = None;
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--owner" => owner = Some(value()?),
            "--anyone" => anyone = true,
            "--agent" => agent = Some(value()?),
            "--port" => port = value()?.parse().map_err(|_| "not a port")?,
            "--links" => {
                let value = value()?;
                let ports = value.split_once('-').ok_or("--links needs two ports")?;
                let port = |text: &str| text.parse::<u16>().map_err(|_| "not a port");
                links = Some(port(ports.0)?..=port(ports.1)?);
            }
            "--page" => page = Some(PathBuf::from(value()?)),
            _ => return Err(HELP.into()),
        }
    }
    if owner.as_ref().is_none_or(String::is_empty) != anyone {
        return Err(HELP.into());
    }
    let installed = || {
        let program = std::env::current_exe().ok()?;
        Some(program.parent()?.parent()?.join("share/pytty-web"))
    };
    let page = page.or_else(installed).ok_or("no folder for the page")?;
    if !page.join("index.html").is_file() {
        return Err(format!("no page in {}", page.display()));
    }
    Ok(Options {
        owner,
        agent,
        port,
        links,
        page,
    })
}

fn main() {
    let options = options(std::env::args().skip(1)).unwrap_or_else(|err| {
        eprintln!("{err}");
        std::process::exit(2);
    });
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, options.port)).unwrap_or_else(|err| {
        eprintln!("port {}: {err}", options.port);
        std::process::exit(1);
    });
    let links = Links::listen(options.links.clone(), options.owner.clone());
    let links = links.unwrap_or_else(|err| {
        eprintln!("the ports for links: {err}");
        std::process::exit(1);
    });
    let (inputs, received) = channel();
    let agent = options.agent.clone();
    let options = Arc::new(options);
    let to_app = inputs.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (options, links, inputs) = (options.clone(), links.clone(), to_app.clone());
            std::thread::spawn(move || {
                if let Err(err) = serve(&stream, &options, &links, &inputs) {
                    log::debug!("connection: {err}");
                }
            });
        }
    });
    app::run(agent, inputs, &received);
}

fn serve(
    stream: &TcpStream,
    options: &Options,
    links: &Links,
    inputs: &Sender<Input>,
) -> io::Result<()> {
    let _ = stream.set_nodelay(true);
    let mut reader = BufReader::new(stream);
    let request = Request::read(&mut reader)?;
    if let Some(owner) = &options.owner
        && !request.is_from(owner)
    {
        return respond(stream, "403 Forbidden", &[], b"This is not your pytty.\n");
    }
    if request.method == "POST" && request.path == "/upload" {
        return upload::receive(stream, &request, &mut reader);
    }
    if request.method != "GET" {
        return respond(stream, "405 Method Not Allowed", &[], b"");
    }
    if request.path == "/open" {
        return links.open(stream, &request);
    }
    if request.path != "/ws" {
        return page::serve(stream, &request, &options.page);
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
    static CLIENTS: AtomicU64 = AtomicU64::new(1);
    let client = CLIENTS.fetch_add(1, Ordering::Relaxed);
    let (outputs, to_send) = channel();
    let to_client = stream.try_clone()?;
    let pongs = outputs.clone();
    std::thread::spawn(move || send(&to_client, &to_send));
    let _ = inputs.send(Input::Open(client, outputs));
    let result = loop {
        match socket::read(&mut reader) {
            Ok(Message::Text(text)) => match serde_json::from_str(&text) {
                Ok(message) => drop(inputs.send(Input::Message(client, message))),
                Err(err) => break Err(io::Error::other(err)),
            },
            Ok(Message::Ping(data)) => drop(pongs.send(Output::Pong(data))),
            Ok(Message::Close) => break Ok(()),
            Err(err) => break Err(err),
        }
    };
    let _ = inputs.send(Input::Closed(client));
    let _ = stream.shutdown(std::net::Shutdown::Both);
    result
}

/// Sends until the app drops the client or the connection ends.
fn send(mut stream: &TcpStream, outputs: &Receiver<Output>) {
    for output in outputs {
        let result = match &output {
            Output::Json(value) => {
                socket::write(&mut stream, Kind::Text, value.to_string().as_bytes())
            }
            Output::Frame(bytes) => socket::write(&mut stream, Kind::Binary, bytes),
            Output::Pong(bytes) => socket::write(&mut stream, Kind::Pong, bytes),
        };
        if result.is_err() {
            break;
        }
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn someone_must_be_named() {
        let page = std::env::temp_dir().join(format!("pytty-web-{}", std::process::id()));
        std::fs::create_dir_all(&page).unwrap();
        std::fs::write(page.join("index.html"), "").unwrap();
        let parse = |args: &str| {
            let args = format!("{args} --page {}", page.display());
            options(args.split_whitespace().map(str::to_owned)).map(|o| o.owner)
        };
        assert_eq!(parse("--owner me@x.fi"), Ok(Some("me@x.fi".into())));
        assert_eq!(parse("--anyone"), Ok(None));
        assert!(parse("").is_err() && parse("--anyone --owner me").is_err());
        std::fs::remove_dir_all(page).unwrap();
    }
}
