//! Web servers of this computer for the browser. A program in a pane says `http://127.0.0.1:8094/`,
//! and that address is another computer for the browser. So the page opens `/open?url=...`, which
//! gives the port one of the ports of `--links` and sends the browser there: `tailscale serve`
//! brings each of them to the tailnet, and the requests go on to the local port.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, Shutdown, TcpListener, TcpStream};
use std::ops::RangeInclusive;
use std::sync::{Arc, Mutex, PoisonError};

use crate::http::{Request, respond};

const MAX_HEAD: u64 = 64 << 10;

/// The ports for links, each with the local port that it shows. The one used last is at the end.
pub struct Links(Mutex<Vec<(u16, Option<u16>)>>);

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
    /// Listens on `ports` for `owner`; `None` lets anyone in.
    pub fn listen(
        ports: Option<RangeInclusive<u16>>,
        owner: Option<String>,
    ) -> io::Result<Arc<Self>> {
        let table = ports.into_iter().flatten().map(|port| (port, None));
        let links = Arc::new(Self(Mutex::new(table.collect())));
        let ports: Vec<u16> = links.table().iter().map(|(port, _)| *port).collect();
        for port in ports {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
            let (links, owner) = (links.clone(), owner.clone());
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let (links, owner) = (links.clone(), owner.clone());
                    std::thread::spawn(move || {
                        let target = links.target(port);
                        if let Err(err) = forward(&stream, target, owner.as_deref()) {
                            log::debug!("link port {port}: {err}");
                        }
                    });
                }
            });
        }
        Ok(links)
    }

    fn table(&self) -> std::sync::MutexGuard<'_, Vec<(u16, Option<u16>)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn target(&self, port: u16) -> Option<u16> {
        let table = self.table();
        table.iter().find(|(p, _)| *p == port).and_then(|(_, t)| *t)
    }

    /// The port of `--links` that shows the local port `target`: the same one each time, else the
    /// one that nobody asked for the longest.
    fn port_for(&self, target: u16) -> Option<u16> {
        let mut table = self.table();
        let index = table.iter().position(|(_, t)| *t == Some(target));
        let index = index.or_else(|| table.iter().position(|(_, t)| t.is_none()));
        let index = index.or((!table.is_empty()).then_some(0))?;
        let (port, _) = table.remove(index);
        table.push((port, Some(target)));
        Some(port)
    }

    /// `/open`: sends the browser to the address of the request.
    pub fn open(&self, stream: &TcpStream, request: &Request) -> io::Result<()> {
        let found = local(request.query("url"));
        let place = found.and_then(|(target, path)| Some((self.port_for(target)?, path)));
        let Some((port, path)) = place else {
            return respond(
                stream,
                "404 Not Found",
                &[],
                b"Not an address of this computer.\n",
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

fn forward(stream: &TcpStream, target: Option<u16>, owner: Option<&str>) -> io::Result<()> {
    let mut reader = BufReader::new(stream);
    let lines = head(&mut reader)?;
    let request = Request::read(&mut (lines.join("\r\n") + "\r\n\r\n").as_bytes())?;
    // Another site can show a link, but its scripts cannot use the server behind it.
    let strange = request.header("sec-fetch-site") == Some("cross-site")
        && request.header("sec-fetch-mode") != Some("navigate");
    if owner.is_some_and(|owner| !request.is_from(owner)) || strange {
        return respond(stream, "403 Forbidden", &[], b"This is not your pytty.\n");
    }
    let Some(target) = target else {
        return respond(
            stream,
            "404 Not Found",
            &[],
            b"Open the link in pytty again.\n",
        );
    };
    let server = TcpStream::connect((Ipv4Addr::LOCALHOST, target))
        .or_else(|_| TcpStream::connect((Ipv6Addr::LOCALHOST, target)));
    let Ok(server) = server else {
        let text = format!("Nothing answers on port {target}. Does the program still run?\n");
        return respond(stream, "502 Bad Gateway", &[], text.as_bytes());
    };
    (&server).write_all(for_target(&lines, target).as_bytes())?;
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let _ = io::copy(&mut reader, &mut &server);
            let _ = server.shutdown(Shutdown::Write);
        });
        let mut answer = BufReader::new(&server);
        let result = head(&mut answer).and_then(|lines| {
            let mut to_browser = stream;
            to_browser.write_all(for_browser(&lines, target).as_bytes())?;
            io::copy(&mut answer, &mut to_browser)
        });
        let _ = stream.shutdown(Shutdown::Both);
        let _ = server.shutdown(Shutdown::Both);
        result.map(drop)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(links.port_for(80), Some(1));
        assert_eq!(links.port_for(81), Some(2));
        assert_eq!(links.port_for(80), Some(1));
        assert_eq!(links.port_for(82), Some(2), "81 was used before 80");
        assert_eq!((links.target(1), links.target(2)), (Some(80), Some(82)));
        assert_eq!(Links(Mutex::new(Vec::new())).port_for(80), None);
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
        let _ = forward(&stream, target, owner);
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
                  Connection: keep-alive\r\nTailscale-User-Login: me\r\n";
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
        let script = "Tailscale-User-Login: me\r\nSec-Fetch-Site: cross-site\r\n\
                      Sec-Fetch-Mode: cors\r\n";
        assert!(ask(None, Some("me"), script).starts_with("HTTP/1.1 403"));
        assert!(ask(None, None, "Host: x\r\n").starts_with("HTTP/1.1 404"));
    }
}
