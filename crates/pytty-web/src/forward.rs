//! Web servers of the machines for the browser. A program in a pane says `http://127.0.0.1:8094/`,
//! and that address is another computer for the browser. So the page opens `/open?url=...`, which
//! gives the server one of the ports of `[web] link_ports` and sends the browser there:
//! `tailscale serve` brings each of them to the tailnet, and the requests go on to the port of the
//! machine.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpStream};
use std::ops::RangeInclusive;
use std::sync::{Arc, Mutex, PoisonError};

use crate::access::{Machines, Side};
use crate::http::{Request, respond};
use crate::port::Port;
use crate::server::Door;

const MAX_HEAD: u64 = 64 << 10;

/// A server on a machine.
type Target = (Option<String>, u16);

/// The ports for links, each with the server that it shows. The one used last is at the end.
pub struct Links(Mutex<Vec<(u16, Option<Target>)>>);

/// The local port and the rest of an address of this computer.
fn local(url: &str) -> Option<(u16, &str)> {
    let rest = url.strip_prefix("http://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (server, path) = rest.split_at(end);
    let (host, port) = match server.rsplit_once(':') {
        Some((host, port)) if !port.ends_with(']') => (host, port.parse().ok()?),
        _ => (server, 80),
    };
    let here = matches!(host, "localhost" | "0.0.0.0" | "[::1]" | "[::]")
        || host.ends_with(".localhost")
        || host.parse::<Ipv4Addr>().is_ok_and(|ip| ip.is_loopback());
    (here && port != 0).then_some((port, path))
}

impl Links {
    /// Listens on `ports` for those that `door` lets in. An error has its port.
    pub fn listen(
        ports: Option<RangeInclusive<u16>>,
        door: &Door,
        machines: &Arc<Machines>,
    ) -> Result<(Arc<Self>, Vec<Port>), (u16, io::Error)> {
        let ports: Vec<u16> = ports.into_iter().flatten().collect();
        let table = ports.iter().map(|port| (*port, None));
        let links = Arc::new(Self(Mutex::new(table.collect())));
        let listen = |port: u16| {
            let (links, door, machines) = (links.clone(), door.clone(), machines.clone());
            let serve = move |stream: TcpStream| {
                let target = links.target(port);
                if let Err(err) = forward(&stream, target, &door, &machines) {
                    log::debug!("link port {port}: {err}");
                }
            };
            Port::listen(port, serve).map_err(|err| (port, err))
        };
        let listening = ports.into_iter().map(listen).collect::<Result<_, _>>()?;
        Ok((links, listening))
    }

    fn table(&self) -> std::sync::MutexGuard<'_, Vec<(u16, Option<Target>)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn target(&self, port: u16) -> Option<Target> {
        let table = self.table();
        let found = table.iter().find(|(p, _)| *p == port);
        found.and_then(|(_, target)| target.clone())
    }

    /// The port for links that shows `target`: the same one each time, else the one that nobody
    /// asked for the longest.
    fn port_for(&self, target: Target) -> Option<u16> {
        let mut table = self.table();
        let index = table.iter().position(|(_, t)| t.as_ref() == Some(&target));
        let index = index.or_else(|| table.iter().position(|(_, t)| t.is_none()));
        let index = index.or((!table.is_empty()).then_some(0))?;
        let (port, _) = table.remove(index);
        table.push((port, Some(target)));
        Some(port)
    }

    /// `/open`: sends the browser to the address of the request.
    pub fn open(&self, stream: &TcpStream, request: &Request) -> io::Result<()> {
        let found = local(request.query("url"));
        let machine = request.machine().map(str::to_owned);
        let place = found.and_then(|(port, path)| Some((self.port_for((machine, port))?, path)));
        let Some((port, path)) = place else {
            return respond(
                stream,
                "404 Not Found",
                &[],
                b"Not an address of a server here, or no ports for links: [web] link_ports.\n",
            );
        };
        let host = request.header("host").unwrap_or("localhost");
        let host = host.rsplit_once(':').map_or(host, |(name, _)| name);
        // Behind `tailscale serve` the browser speaks TLS with it.
        let scheme = match request.header("x-forwarded-proto") {
            Some("https") => "https",
            _ => "http",
        };
        // The query is decoded text: nothing in it may end the header.
        let path: String = path.chars().filter(|c| !c.is_control()).collect();
        let place = format!("{scheme}://{host}:{port}{path}");
        respond(stream, "302 Found", &[("Location", &place)], b"")
    }
}

/// The head of a message, with its empty line.
fn head(reader: &mut impl BufRead) -> io::Result<Vec<String>> {
    let mut reader = reader.take(MAX_HEAD);
    let mut lines = Vec::new();
    loop {
        let mut line = Vec::new();
        if reader.read_until(b'\n', &mut line)? == 0 {
            return Err(io::Error::other("the head has no end"));
        }
        let line = String::from_utf8_lossy(&line).trim_end().to_owned();
        if line.is_empty() {
            return Ok(lines);
        }
        lines.push(line);
    }
}

fn header<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let (found, value) = line.split_once(':')?;
    found.eq_ignore_ascii_case(name).then(|| value.trim())
}

/// The head of a request as a browser on this computer sends it: development servers refuse the
/// name of another computer.
fn for_target(lines: &[String], target: u16) -> String {
    let get = |name: &str| lines.iter().find_map(|line| header(line, name));
    let upgrades = get("upgrade").is_some();
    let origin = get("host").map(|host| format!("://{host}"));
    let mut out = String::new();
    for line in lines {
        let line = match line
            .split_once(':')
            .map(|(name, _)| name.to_ascii_lowercase())
        {
            Some(name) if name == "host" => format!("Host: localhost:{target}"),
            Some(name) if name == "origin" || name == "referer" => {
                // `https://name:9001` becomes `http://localhost:8094`.
                let value = header(line, &name).unwrap_or("");
                match origin.as_deref().and_then(|o| value.split_once(o)) {
                    Some((_, rest)) => format!("{name}: http://localhost:{target}{rest}"),
                    None => line.clone(),
                }
            }
            // One request for each connection: each one is checked.
            Some(name) if name == "connection" && !upgrades => continue,
            Some(name) if name.starts_with("tailscale-") => continue,
            _ => line.clone(),
        };
        out += &line;
        out += "\r\n";
    }
    if !upgrades {
        out += "Connection: close\r\n";
    }
    out + "\r\n"
}

/// The head of an answer: a redirect to the local address stays on the port of the link.
fn for_browser(lines: &[String], target: u16) -> String {
    let mut out = String::new();
    for line in lines {
        let place = header(line, "location").and_then(local);
        match place.filter(|(port, _)| *port == target) {
            Some((_, path)) => {
                let slash = if path.starts_with('/') { "" } else { "/" };
                out += &format!("Location: {slash}{path}\r\n");
            }
            None => {
                out += line;
                out += "\r\n";
            }
        }
    }
    out + "\r\n"
}

fn forward(
    stream: &TcpStream,
    target: Option<Target>,
    door: &Door,
    machines: &Machines,
) -> io::Result<()> {
    door.check_sender(stream)?;
    let mut reader = BufReader::new(stream);
    let lines = head(&mut reader)?;
    let request = Request::read(&mut (lines.join("\r\n") + "\r\n\r\n").as_bytes())?;
    // Another site can show a link, but its scripts cannot use the server behind it.
    let strange = request.header("sec-fetch-site") == Some("cross-site")
        && request.header("sec-fetch-mode") != Some("navigate");
    if !door.lets_in(&request) || strange {
        return respond(stream, "403 Forbidden", &[], b"This is not your pytty.\n");
    }
    let _watched = door.watch(stream, &request)?;
    let Some((machine, target)) = target else {
        return respond(
            stream,
            "404 Not Found",
            &[],
            b"Open the link in pytty again.\n",
        );
    };
    let Some(server) = machines.get(machine.as_deref()) else {
        return respond(
            stream,
            "502 Bad Gateway",
            &[],
            b"The machine is not there.\n",
        );
    };
    let server = match server.connect(target) {
        Ok(server) => server,
        Err(err) => {
            let text = format!("Nothing answers on port {target}: {err}\n");
            return respond(stream, "502 Bad Gateway", &[], text.as_bytes());
        }
    };
    let server = &*server;
    Side(server).write_all(for_target(&lines, target).as_bytes())?;
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let _ = io::copy(&mut reader, &mut Side(server));
            server.end();
        });
        let mut answer = BufReader::new(Side(server));
        let result = head(&mut answer).and_then(|lines| {
            let mut to_browser = stream;
            to_browser.write_all(for_browser(&lines, target).as_bytes())?;
            io::copy(&mut answer, &mut to_browser)
        });
        let _ = stream.shutdown(Shutdown::Both);
        server.close();
        result.map(drop)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn addresses_of_this_computer() {
        for (url, found) in [
            ("http://127.0.0.1:8094/", Some((8094, "/"))),
            ("http://localhost:3000", Some((3000, ""))),
            ("http://localhost/a?b", Some((80, "/a?b"))),
            ("http://[::1]:5173/x", Some((5173, "/x"))),
            ("http://0.0.0.0:80?q", Some((80, "?q"))),
            ("http://example.com:8094/", None),
            ("http://127.0.0.1.example.com/", None),
            ("https://localhost:3000/", None),
            ("http://localhost:0/", None),
        ] {
            assert_eq!(local(url), found, "{url}");
        }
    }

    #[test]
    fn a_target_keeps_its_port_and_the_oldest_goes() {
        let links = Links(Mutex::new(vec![(1, None), (2, None)]));
        let there = |port| (Some("main".to_owned()), port);
        assert_eq!(links.port_for((None, 80)), Some(1));
        assert_eq!(links.port_for(there(80)), Some(2), "another machine");
        assert_eq!(links.port_for((None, 80)), Some(1));
        assert_eq!(links.port_for((None, 82)), Some(2), "the oldest goes");
        assert_eq!(links.target(1), Some((None, 80)));
        assert_eq!(links.target(2), Some((None, 82)));
        assert_eq!(Links(Mutex::new(Vec::new())).port_for((None, 80)), None);
    }

    /// A server that keeps what it gets and gives `answer`.
    fn server(answer: &'static str) -> (u16, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let thread = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let got = head(&mut BufReader::new(&stream)).unwrap().join("\n");
            stream.write_all(answer.as_bytes()).unwrap();
            got
        });
        (port, thread)
    }

    fn ask(target: Option<u16>, owner: Option<&str>, headers: &str) -> String {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut browser = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (stream, _) = listener.accept().unwrap();
        write!(browser, "GET /a HTTP/1.1\r\n{headers}\r\n").unwrap();
        let door = owner.map_or(Door::Anyone, |me| {
            let mut config = pytty_core::Config::default();
            config.cluster.owner = me.into();
            Door::with_devices(config, |address, _| match address.to_string().as_str() {
                "100.64.0.1" => Ok(()),
                _ => Err(io::Error::other("not in the list")),
            })
        });
        let target = target.map(|port| (None, port));
        let _ = forward(&stream, target, &door, &Machines::default());
        drop(stream);
        let mut answer = String::new();
        browser.read_to_string(&mut answer).unwrap();
        answer
    }

    #[test]
    fn a_request_goes_to_the_local_server() {
        let (port, server) =
            server("HTTP/1.1 302 Found\r\nLocation: http://localhost:1/x\r\n\r\nbody");
        let me = "Host: a.ts.net:9001\r\nOrigin: https://a.ts.net:9001\r\n\
                  Connection: keep-alive\r\nTailscale-User-Login: me\r\nX-Forwarded-For: 100.64.0.1\r\n";
        let answer = ask(Some(port), Some("me"), me);
        assert!(answer.ends_with("Location: http://localhost:1/x\r\n\r\nbody"));
        let got = server.join().unwrap();
        assert!(got.contains(&format!("Host: localhost:{port}")), "{got}");
        assert!(got.contains(&format!("origin: http://localhost:{port}")));
        assert!(got.contains("Connection: close") && !got.contains("keep-alive"));
        assert!(
            !got.contains("Tailscale"),
            "the server does not get the login"
        );
    }

    #[test]
    fn a_redirect_to_the_same_server_stays_on_the_link() {
        let lines = ["HTTP/1.1 302 Found", "location: http://localhost:8094"].map(str::to_owned);
        assert!(for_browser(&lines, 8094).contains("Location: /\r\n"));
    }

    #[test]
    fn others_do_not_get_in() {
        assert!(ask(None, Some("me"), "Host: x\r\n").starts_with("HTTP/1.1 403"));
        let me = "Tailscale-User-Login: me\r\n";
        let device = "X-Forwarded-For: 100.64.0.1\r\n";
        let status = |headers: &str| ask(None, Some("me"), headers)[9..12].to_owned();
        assert_eq!(
            status(&format!("{me}{device}")),
            "404",
            "in, but there is no link"
        );
        assert_eq!(status(me), "403", "no address");
        assert_eq!(
            status(&format!("{me}X-Forwarded-For: 100.64.0.2\r\n")),
            "403",
            "not listed"
        );
        assert_eq!(
            status(&format!("Tailscale-User-Login: you\r\n{device}")),
            "403"
        );
        let script = "Tailscale-User-Login: me\r\nX-Forwarded-For: 100.64.0.1\r\n\
                      Sec-Fetch-Site: cross-site\r\n\
                      Sec-Fetch-Mode: cors\r\n";
        assert!(ask(None, Some("me"), script).starts_with("HTTP/1.1 403"));
        assert!(ask(None, None, "Host: x\r\n").starts_with("HTTP/1.1 404"));
    }
}
