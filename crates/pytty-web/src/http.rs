//! The part of HTTP that the page needs. `tailscale serve` is in front of it.

use std::io::{self, BufRead, Read, Write};
use std::net::{IpAddr, TcpStream};

const MAX_HEAD: u64 = 32 << 10;

#[derive(Debug, Default)]
pub struct Request {
    pub method: String,
    pub path: String,
    query: Vec<(String, String)>,
    headers: Vec<(String, String)>,
}

impl Request {
    pub fn read(reader: &mut impl BufRead) -> io::Result<Self> {
        let mut reader = reader.take(MAX_HEAD);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let mut words = line.split_whitespace();
        let (Some(method), Some(target)) = (words.next(), words.next()) else {
            return Err(io::Error::other("not a request"));
        };
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let mut request = Self {
            method: method.to_owned(),
            path: decode(path),
            query: query
                .split('&')
                .filter_map(|pair| pair.split_once('='))
                .map(|(key, value)| (decode(key), decode(value)))
                .collect(),
            ..Self::default()
        };
        loop {
            line.clear();
            if reader.read_line(&mut line)? == 0 {
                return Err(io::Error::other("the head has no end"));
            }
            match line.trim_end().split_once(':') {
                Some((name, value)) => {
                    let name = name.to_ascii_lowercase();
                    request.headers.push((name, value.trim().to_owned()));
                }
                None => return Ok(request),
            }
        }
    }

    /// The value of a header, or `None` when it is absent or there are two of it.
    pub fn header(&self, name: &str) -> Option<&str> {
        let mut found = self.headers.iter().filter(|(n, _)| n == name);
        let first = found.next();
        first
            .filter(|_| found.next().is_none())
            .map(|(_, value)| value.as_str())
    }

    pub fn query(&self, key: &str) -> &str {
        let found = self.query.iter().find(|(k, _)| k == key);
        found.map_or("", |(_, value)| value)
    }

    /// The machine that the request is for; `None` for this computer.
    pub fn machine(&self) -> Option<&str> {
        Some(self.query("machine")).filter(|name| !name.is_empty())
    }

    /// Whether the request comes from `owner`. `tailscale serve` sets the login header itself
    /// and removes one that a client sends; without it (a tagged device, Funnel) nobody gets in.
    pub fn is_from(&self, owner: &str) -> bool {
        let is = |login: &str| login.eq_ignore_ascii_case(owner);
        !owner.is_empty() && self.login().is_some_and(is)
    }

    /// The device that asks: `tailscale serve` sets this header itself too.
    pub fn forwarded_for(&self) -> Option<IpAddr> {
        self.header("x-forwarded-for")?.trim().parse().ok()
    }

    pub fn login(&self) -> Option<&str> {
        self.header("tailscale-user-login")
    }

    /// Whether the page of this server sent the request, not another site in the same browser.
    pub fn is_same_origin(&self) -> bool {
        let origin = self.header("origin").and_then(|o| o.split_once("://"));
        origin.is_some_and(|(_, host)| self.header("host") == Some(host))
    }
}

fn decode(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        match byte {
            b'+' => out.push(b' '),
            b'%' => {
                let hex: Vec<u8> = bytes.by_ref().take(2).collect();
                let hex = std::str::from_utf8(&hex).ok();
                out.extend(hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()));
            }
            _ => out.push(byte),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `wasm-unsafe-eval` lets the page compile WebAssembly, not JavaScript from text. The hash is that
/// of the script in index.html. `blob:` is for the previews of images that the user attaches.
const POLICY: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval' \
                      'sha256-a7+0WWGZtdqhVlHdT6f5drLmX7NRn0wg0sVhfTDyY6A='; \
                      style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; \
                      frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

pub fn respond(
    mut stream: &TcpStream,
    status: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\n\
         Referrer-Policy: no-referrer\r\nContent-Security-Policy: {POLICY}\r\n\
         Content-Length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        head += &format!("{name}: {value}\r\n");
    }
    stream.write_all((head + "\r\n").as_bytes())?;
    stream.write_all(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(text: &str) -> Request {
        Request::read(&mut text.as_bytes()).unwrap()
    }

    #[test]
    fn the_target_decodes() {
        let r = request("GET /a%20b?s=a%20b&d=%7E%2Fdev+1&bad=%zz HTTP/1.1\r\nHost: x\r\n\r\n");
        assert_eq!(
            (r.path.as_str(), r.query("s"), r.query("d")),
            ("/a b", "a b", "~/dev 1")
        );
        assert_eq!(r.query("none"), "");
    }

    #[test]
    fn only_the_owner_gets_in() {
        let from = |headers: &str, owner: &str| {
            request(&format!("GET / HTTP/1.1\r\n{headers}\r\n")).is_from(owner)
        };
        let me = "Tailscale-User-Login: Me@x.fi\r\n";
        assert!(from(me, "me@x.fi"));
        assert!(!from("", "me@x.fi"));
        assert!(!from("Tailscale-User-Login: other@x.fi\r\n", "me@x.fi"));
        assert!(
            !from(&format!("{me}{me}"), "me@x.fi"),
            "two logins are no login"
        );
        assert!(!from("Tailscale-User-Login: \r\n", ""));
    }

    #[test]
    fn a_device_has_one_address() {
        let of =
            |headers: &str| request(&format!("GET / HTTP/1.1\r\n{headers}\r\n")).forwarded_for();
        let one = "X-Forwarded-For: 100.64.0.1\r\n";
        assert_eq!(of(one), "100.64.0.1".parse().ok());
        assert_eq!(
            of("X-Forwarded-For: fd7a:115c:a1e0::1\r\n"),
            "fd7a:115c:a1e0::1".parse().ok()
        );
        let two = "X-Forwarded-For: 100.64.0.1, 100.64.0.2\r\n";
        for bad in [
            "",
            &format!("{one}{one}"),
            two,
            "X-Forwarded-For: phone\r\n",
        ] {
            assert_eq!(of(bad), None, "{bad}");
        }
    }

    #[test]
    fn another_site_cannot_connect() {
        let same = |headers: &str| {
            request(&format!(
                "GET /ws HTTP/1.1\r\nHost: a.ts.net\r\n{headers}\r\n"
            ))
            .is_same_origin()
        };
        assert!(same("Origin: https://a.ts.net\r\n"));
        assert!(!same("Origin: https://b.example\r\n"));
        assert!(!same(""));
    }
}
