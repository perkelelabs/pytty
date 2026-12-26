//! Who the device at the other end of a connection is: the PROXY protocol header that
//! `tailscale serve --proxy-protocol=2` writes, and the LocalAPI of Tailscale.

use std::collections::HashMap;
use std::io::{self, Read};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use pytty_pty::devices::Devices;
use serde_json::Value;

const WAIT: Duration = Duration::from_secs(5);

/// Decides who can be a member. The default is [`Tailscale`]; tests and the iPhone app, which
/// is a device of the tailnet itself, have their own.
pub trait Gate: Send + Sync {
    /// The address of the other device of a new connection, after a check that its user is
    /// `owner`. It reads what comes before the messages of the member.
    fn admit(&self, stream: &TcpStream, owner: &str) -> io::Result<SocketAddr>;
    /// Whether a device that [`Gate::admit`] let in can stay connected. Asked again and again,
    /// on a thread of the connection; an error ends it.
    fn stays(&self, _address: IpAddr) -> io::Result<()> {
        Ok(())
    }
    /// Whether a member of `owner` can be at an address that pytty is about to connect to.
    fn trusts(&self, address: SocketAddr, owner: &str) -> io::Result<()>;
    /// Whether a server that has only `tyttyy` can be at `address`: one of the config that the
    /// other members hear about, or one that another member told.
    fn has_servers_at(&self, address: IpAddr) -> bool {
        is_tailnet(address)
    }
    /// The login of the user of this device.
    fn login(&self) -> io::Result<String>;
    /// The address of this device for the others.
    fn address(&self) -> Option<String>;
}

/// The Tailscale of this computer.
#[derive(Default)]
pub struct Tailscale {
    /// The socket of `tailscaled`, when it is not at a usual place.
    pub socket: Option<PathBuf>,
    /// The name and the stable id of the devices that got in.
    guests: Mutex<HashMap<IpAddr, (String, String)>>,
    /// The devices that can get in.
    devices: Devices,
}

const SOCKETS: [&str; 3] = [
    "/run/tailscale/tailscaled.sock",
    "/var/run/tailscale/tailscaled.sock",
    // tailscaled of Homebrew on macOS.
    "/var/run/tailscaled.socket",
];

/// The Tailscale apps of macOS (App Store and standalone) and Windows have no socket that
/// others can use, but their programs can ask them.
#[cfg(not(windows))]
const PROGRAM: &str = "/Applications/Tailscale.app/Contents/MacOS/Tailscale";
#[cfg(windows)]
const PROGRAM: &str = r"C:\Program Files\Tailscale\tailscale.exe";

impl Tailscale {
    pub(super) fn socket(&self) -> Option<PathBuf> {
        let usual = || SOCKETS.iter().map(PathBuf::from).find(|path| path.exists());
        self.socket.clone().or_else(usual)
    }

    fn is_there(&self) -> bool {
        self.socket().is_some() || PathBuf::from(PROGRAM).exists()
    }

    fn ask(&self, path: &str, arguments: &[&str]) -> io::Result<Value> {
        let answer = match self.socket() {
            Some(socket) => ask_socket(&socket, path)?,
            None => {
                let mut program = Command::new(PROGRAM);
                #[cfg(windows)]
                std::os::windows::process::CommandExt::creation_flags(&mut program, 0x0800_0000);
                let output = program.args(arguments).stdin(Stdio::null()).output();
                let output = output.map_err(|err| match err.kind() {
                    io::ErrorKind::NotFound => io::Error::other("Tailscale is not there"),
                    _ => err,
                })?;
                if !output.status.success() {
                    let error = String::from_utf8_lossy(&output.stderr).trim().to_owned();
                    return Err(io::Error::other(format!("Tailscale: {error}")));
                }
                output.stdout
            }
        };
        serde_json::from_slice(&answer).map_err(io::Error::other)
    }

    fn status(&self) -> io::Result<Value> {
        self.ask("status?peers=false", &["status", "--json", "--peers=false"])
    }

    /// The answer about the device at `address` (`ip:port` or an IP), when its user is `owner`.
    fn check(&self, address: &str, owner: &str) -> io::Result<Value> {
        let query = address.replace('[', "%5B").replace(']', "%5D");
        let whois = self.ask(
            &format!("whois?addr={query}"),
            &["whois", "--json", address],
        )?;
        match login_of(&whois) {
            Some(login) if login.eq_ignore_ascii_case(owner) => Ok(whois),
            _ => {
                let name = whois["Node"]["Name"].as_str().unwrap_or("no name");
                // The port is another one each time.
                let ip = address
                    .parse()
                    .map(|address: SocketAddr| address.ip().to_string());
                let ip = ip.as_deref().unwrap_or(address);
                let why = format!("{ip} ({name}) is not a device of {owner}");
                Err(io::Error::new(io::ErrorKind::PermissionDenied, why))
            }
        }
    }

    /// Whether the device with the address `ip` can use this computer: its user is `owner`, and
    /// it is in the list of the devices. The error is for the log.
    pub fn admit_address(&self, ip: IpAddr, owner: &str) -> io::Result<()> {
        self.listed(&self.check(&ip.to_string(), owner)?)
    }

    /// Whether the device of `whois` is in the list of this computer.
    fn listed(&self, whois: &Value) -> io::Result<()> {
        let (name, id) = name_and_id(whois);
        self.devices.check(&name, &id)
    }
}

fn name_and_id(whois: &Value) -> (String, String) {
    let field = |key: &str| whois["Node"][key].as_str().unwrap_or("").to_owned();
    (field("Name"), field("StableID"))
}

#[cfg(unix)]
fn ask_socket(socket: &std::path::Path, path: &str) -> io::Result<Vec<u8>> {
    use std::io::Write;

    let mut stream = std::os::unix::net::UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(WAIT))?;
    stream.set_write_timeout(Some(WAIT))?;
    // Version 1.0: the answer comes in one piece and ends with the connection.
    write!(
        stream,
        "GET /localapi/v0/{path} HTTP/1.0\r\nHost: local-tailscaled.sock\r\n\r\n"
    )?;
    let mut answer = Vec::new();
    stream.take(4 << 20).read_to_end(&mut answer)?;
    let end = answer.windows(4).position(|at| at == b"\r\n\r\n");
    let body = answer.split_off(end.ok_or(io::ErrorKind::InvalidData)? + 4);
    let head = String::from_utf8_lossy(&answer);
    if head.split(' ').nth(1) != Some("200") {
        let line = head.lines().next().unwrap_or_default();
        return Err(io::Error::other(format!("tailscaled: {line}")));
    }
    Ok(body)
}

#[cfg(not(unix))]
fn ask_socket(_: &std::path::Path, _: &str) -> io::Result<Vec<u8>> {
    Err(io::ErrorKind::Unsupported.into())
}

fn has_tags(node: &Value) -> bool {
    node["Tags"].as_array().is_some_and(|tags| !tags.is_empty())
}

/// A device with tags has no user.
fn login_of(whois: &Value) -> Option<&str> {
    let login = whois["UserProfile"]["LoginName"].as_str();
    login
        .filter(|login| !login.is_empty() && whois["Node"].is_object())
        .filter(|_| !has_tags(&whois["Node"]))
}

fn own_login(status: &Value) -> Option<&str> {
    let own = &status["Self"];
    let user = &status["User"][own["UserID"].to_string()];
    let login = user["LoginName"].as_str();
    login.filter(|login| !login.is_empty() && !has_tags(own))
}

/// The addresses that Tailscale gives to devices.
fn is_tailnet(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64,
        IpAddr::V6(ip) => ip.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    }
}

impl Gate for Tailscale {
    fn admit(&self, stream: &TcpStream, owner: &str) -> io::Result<SocketAddr> {
        #[cfg(target_os = "linux")]
        check_sender(stream, self.socket())?;
        let address = read_header(&mut Deadline(stream, Instant::now() + WAIT))?;
        let whois = self.check(&address.to_string(), owner)?;
        self.listed(&whois)?;
        self.guests.lock().insert(address.ip(), name_and_id(&whois));
        Ok(address)
    }

    fn stays(&self, address: IpAddr) -> io::Result<()> {
        let guest = self.guests.lock().get(&address).cloned();
        let (name, id) = guest.unwrap_or_default();
        self.devices.check_again(&name, &id)
    }

    fn trusts(&self, address: SocketAddr, owner: &str) -> io::Result<()> {
        if !is_tailnet(address.ip()) {
            return Err(io::Error::other("not an address of a tailnet"));
        }
        // Without access to Tailscale (a sandbox), its network alone tells who it is: the user
        // named the device or learnt it from one of theirs.
        match self.is_there() {
            true => self.check(&address.to_string(), owner).map(drop),
            false => Ok(()),
        }
    }

    fn login(&self) -> io::Result<String> {
        let status = self.status()?;
        let login = own_login(&status).map(str::to_owned);
        login.ok_or_else(|| {
            io::Error::other("this device has no user in Tailscale: set `owner` in [cluster]")
        })
    }

    fn address(&self) -> Option<String> {
        let status = self.status().ok()?;
        let first = status["Self"]["TailscaleIPs"][0].as_str()?;
        Some(first.to_owned())
    }
}

/// Another user of this computer can connect to the port with a header of their own: the
/// connection must be from the user that runs `tailscaled`, or from the user of this process.
#[cfg(target_os = "linux")]
pub(super) fn check_sender(stream: &TcpStream, daemon: Option<PathBuf>) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let table = std::fs::read_to_string("/proc/net/tcp")?;
    let user = user_of(&table, stream.peer_addr()?, stream.local_addr()?)
        .ok_or_else(|| io::Error::other("the sender is not known"))?;
    let user_of_file = |path: PathBuf| path.metadata().ok().map(|file| file.uid());
    let trusted = [
        Some(0),
        user_of_file("/proc/self".into()),
        // In a container the number of root can look different.
        daemon.and_then(user_of_file),
    ];
    match trusted.contains(&Some(user)) {
        true => Ok(()),
        false => Err(io::Error::other(format!("from the local user {user}"))),
    }
}

/// The user of the socket at the other end of a connection inside this computer.
#[cfg(target_os = "linux")]
fn user_of(table: &str, peer: SocketAddr, own: SocketAddr) -> Option<u32> {
    let written = |address: SocketAddr| match address.ip() {
        IpAddr::V4(ip) => {
            let ip = u32::from_ne_bytes(ip.octets());
            Some(format!("{ip:08X}:{:04X}", address.port()))
        }
        IpAddr::V6(_) => None,
    };
    let (peer, own) = (written(peer)?, written(own)?);
    table.lines().find_map(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let found = *fields.get(1)? == peer && *fields.get(2)? == own;
        found.then(|| fields.get(7)?.parse().ok()).flatten()
    })
}

/// Reads until a moment, however slowly the bytes come.
struct Deadline<'a>(&'a TcpStream, Instant);

impl Read for Deadline<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.1.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.0.set_read_timeout(Some(left))?;
        (&mut &*self.0).read(buf)
    }
}

const SIGNATURE: &[u8; 12] = b"\r\n\r\n\0\r\nQUIT\n";

/// Reads a PROXY protocol v2 header and nothing after it: the address of the other device.
fn read_header(from: &mut impl Read) -> io::Result<SocketAddr> {
    let bad = |why: &str| io::Error::new(io::ErrorKind::InvalidData, why.to_owned());
    let mut start = [0; 16];
    from.read_exact(&mut start)?;
    if &start[..12] != SIGNATURE {
        return Err(bad("no PROXY protocol header"));
    }
    let mut rest = vec![0; usize::from(u16::from_be_bytes([start[14], start[15]]))];
    if rest.len() > 4096 {
        return Err(bad("the PROXY protocol header is too long"));
    }
    from.read_exact(&mut rest)?;
    let port = |at: usize| u16::from_be_bytes([rest[at], rest[at + 1]]);
    // Version 2, "PROXY"; then TCP over IPv4 or IPv6.
    match (start[12], start[13]) {
        (0x21, 0x11) if rest.len() >= 12 => {
            let ip: [u8; 4] = rest[..4].try_into().expect("four bytes");
            Ok((ip, port(8)).into())
        }
        (0x21, 0x21) if rest.len() >= 36 => {
            let ip: [u8; 16] = rest[..16].try_into().expect("sixteen bytes");
            Ok((ip, port(32)).into())
        }
        _ => Err(bad("the PROXY protocol header has no address")),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn header(kind: u8, family: u8, addresses: &[u8]) -> Vec<u8> {
        let mut bytes = SIGNATURE.to_vec();
        bytes.extend([kind, family]);
        bytes.extend((addresses.len() as u16).to_be_bytes());
        bytes.extend(addresses);
        bytes
    }

    #[test]
    fn a_header_has_the_address_of_the_device() {
        let v4 = [100, 64, 0, 7, 127, 0, 0, 1, 0x30, 0x39, 0x23, 0x83];
        let mut bytes = header(0x21, 0x11, &v4);
        bytes.extend(b"next");
        let mut rest = &bytes[..];
        let address = read_header(&mut rest).unwrap();
        assert_eq!(address, "100.64.0.7:12345".parse().unwrap());
        assert_eq!(rest, b"next");

        let ip: std::net::Ipv6Addr = "fd7a:115c:a1e0::7".parse().unwrap();
        let mut v6 = ip.octets().to_vec();
        v6.extend([0; 16]);
        v6.extend([0x30, 0x39, 0x23, 0x83]);
        let address = read_header(&mut &header(0x21, 0x21, &v6)[..]).unwrap();
        assert_eq!(address, "[fd7a:115c:a1e0::7]:12345".parse().unwrap());

        for wrong in [
            header(0x20, 0x11, &v4),
            header(0x21, 0x11, &v4[..8]),
            header(0x21, 0x31, &[0; 216]),
            b"GET / HTTP/1.1\r\nHost: x\r\n\r\n".to_vec(),
            bytes[..20].to_vec(),
        ] {
            assert!(read_header(&mut &wrong[..]).is_err());
        }
    }

    #[test]
    fn a_device_with_tags_has_no_user() {
        let whois = json!({"Node": {}, "UserProfile": {"LoginName": "me@example.com"}});
        assert_eq!(login_of(&whois), Some("me@example.com"));
        let tagged = json!({"Node": {"Tags": ["tag:ci"]},
            "UserProfile": {"LoginName": "me@example.com"}});
        assert_eq!(login_of(&tagged), None);
        assert_eq!(login_of(&json!({"message": "no match"})), None);

        let status = json!({"Self": {"UserID": 12}, "User": {"12": {"LoginName": "me@x.org"}}});
        assert_eq!(own_login(&status), Some("me@x.org"));
        assert_eq!(own_login(&json!({"Self": null})), None);
    }

    #[test]
    fn only_a_tailnet_is_dialed() {
        for (ip, yes) in [
            ("100.64.0.1", true),
            ("100.127.255.254", true),
            ("100.128.0.1", false),
            ("192.168.1.2", false),
            ("fd7a:115c:a1e0::1", true),
            ("fd00::1", false),
        ] {
            assert_eq!(is_tailnet(ip.parse().unwrap()), yes, "{ip}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_sender_is_known() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let _client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (stream, _) = listener.accept().unwrap();
        check_sender(&stream, None).unwrap();
    }

    /// The real answers of a LocalAPI have this form (HTTP/1.0, no chunks).
    #[cfg(unix)]
    #[test]
    fn the_owner_gets_in_and_others_do_not() {
        use std::io::Write;

        let dir = std::env::temp_dir().join(format!("pytty-gate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("tailscaled.sock");
        let _ = std::fs::remove_file(&socket);
        let api = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        std::thread::spawn(move || {
            for stream in api.incoming() {
                let mut stream = stream.unwrap();
                let mut asked = Vec::new();
                while !asked.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    asked.extend(byte);
                }
                let asked = String::from_utf8(asked).unwrap();
                let answer = if ["100.64.0.7:12345", "100.64.0.7"].iter().any(|address| {
                    asked.starts_with(&format!("GET /localapi/v0/whois?addr={address} "))
                }) {
                    json!({"Node": {"Name": "phone.tail1.ts.net.", "StableID": "n7CNTRL"},
                        "UserProfile": {"LoginName": "Me@example.com"}})
                } else if asked.starts_with("GET /localapi/v0/status") {
                    json!({"Self": {"UserID": 5, "TailscaleIPs": ["100.64.0.1"]},
                        "User": {"5": {"LoginName": "me@example.com"}}})
                } else {
                    let _ = write!(stream, "HTTP/1.0 404 Not Found\r\n\r\nno match");
                    continue;
                };
                let _ = write!(stream, "HTTP/1.0 200 OK\r\nX: y\r\n\r\n{answer}");
            }
        });
        let gate = Tailscale {
            socket: Some(socket),
            devices: Devices::at(dir.join("devices")),
            ..Tailscale::default()
        };
        assert_eq!(gate.login().unwrap(), "me@example.com");
        assert_eq!(gate.address().unwrap(), "100.64.0.1");
        gate.trusts("100.64.0.7:12345".parse().unwrap(), "me@example.com")
            .unwrap();
        let admit = |ip: u8, owner: &str| {
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let v4 = [100, 64, 0, ip, 127, 0, 0, 1, 0x30, 0x39, 0x23, 0x83];
            client.write_all(&header(0x21, 0x11, &v4)).unwrap();
            gate.admit(&listener.accept().unwrap().0, owner)
        };
        let why = admit(7, "me@example.com").unwrap_err().to_string();
        assert!(
            why.ends_with("add the line: n7CNTRL    # phone.tail1.ts.net"),
            "{why}"
        );
        assert!(
            gate.admit_address([100, 64, 0, 7].into(), "me@example.com")
                .is_err()
        );
        std::fs::write(dir.join("devices"), "phone\n").unwrap();
        assert!(admit(7, "me@example.com").is_ok());
        assert!(gate.stays([100, 64, 0, 7].into()).is_ok());
        assert!(admit(7, "you@example.com").is_err());
        assert!(admit(8, "me@example.com").is_err());
        let admit = |ip: &str, owner| gate.admit_address(ip.parse().unwrap(), owner);
        assert!(admit("100.64.0.7", "me@example.com").is_ok());
        assert!(admit("100.64.0.7", "you@example.com").is_err());
        assert!(admit("100.64.0.8", "me@example.com").is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
