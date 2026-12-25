//! The connection to `tyttyy listen` over TCP and the streams in it, with a real `tyttyy` 1.4
//! from `PYTTY_TYTTYY`. `PYTTY_TYTTYY_OLD` is one of version 1.2.

#![cfg(unix)]

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use pytty_pty::PtySize;
use pytty_pty::tyttyy::TyttyyConnection;

const WAIT: Duration = Duration::from_secs(10);
static COUNTER: AtomicU32 = AtomicU32::new(0);

fn binary(variable: &str) -> Option<String> {
    let path = std::env::var(variable).ok();
    if path.is_none() {
        eprintln!("{variable} is not set: nothing tested");
    }
    path
}

/// A machine of its own: a state directory and a listener.
struct Machine {
    dir: PathBuf,
    program: String,
    listener: Child,
    port: u16,
}

impl Machine {
    fn start() -> Option<Self> {
        let program = binary("PYTTY_TYTTYY")?;
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from(format!("/tmp/ptw-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (listener, port) = Self::listen(&program, &dir, 0);
        Some(Self {
            dir,
            program,
            listener,
            port,
        })
    }

    fn listen(program: &str, dir: &PathBuf, port: u16) -> (Child, u16) {
        let mut child = Command::new(program)
            .args(["listen", "--no-identity-check", "--port", &port.to_string()])
            .env("TYTTYY_STATE_DIR", dir)
            .env("XDG_STATE_HOME", dir)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut errors = BufReader::new(child.stderr.take().unwrap());
        let mut line = String::new();
        while !line.contains("listening on ") {
            line.clear();
            assert!(errors.read_line(&mut line).unwrap() > 0, "no listener");
        }
        thread::spawn(move || io::copy(&mut errors, &mut io::sink()));
        let port = line.trim().rsplit_once(':').unwrap().1.parse().unwrap();
        (child, port)
    }

    fn connect(&self) -> Arc<TyttyyConnection> {
        self.connect_to(self.port)
    }

    fn connect_to(&self, port: u16) -> Arc<TyttyyConnection> {
        let transport = vec!["tcp".to_owned(), format!("127.0.0.1:{port}")];
        TyttyyConnection::connect("box", transport).unwrap()
    }

    fn file(&self, name: &str, data: &[u8]) -> String {
        let path = self.dir.join(name);
        std::fs::write(&path, data).unwrap();
        path.to_str().unwrap().to_owned()
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let conn = self.connect();
        for session in conn.sessions().unwrap_or_default() {
            let _ = conn.kill(&session.id, 9);
            for _ in 0..50 {
                if conn.forget(&session.id).is_ok() {
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
        let _ = self.listener.kill();
        let _ = self.listener.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn bytes(len: u32) -> Vec<u8> {
    (0..len).map(|n| (n % 251) as u8).collect()
}

/// Reads until `needle` comes.
fn read_until(reader: &mut impl Read, needle: &str) {
    let mut seen = Vec::new();
    let mut buf = [0; 4096];
    while !String::from_utf8_lossy(&seen).contains(needle) {
        let n = reader.read(&mut buf).unwrap();
        assert!(n > 0, "{needle}: {}", String::from_utf8_lossy(&seen));
        seen.extend(&buf[..n]);
    }
}

/// A network between that can lose its connections, and that brings `rate` bytes a second.
struct Network {
    port: u16,
    open: Arc<Mutex<Vec<TcpStream>>>,
}

impl Network {
    fn to(target: u16, rate: u64) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let open: Arc<Mutex<Vec<TcpStream>>> = Arc::default();
        let all = open.clone();
        thread::spawn(move || {
            for client in listener.incoming() {
                let client = client.unwrap();
                let server = TcpStream::connect((Ipv4Addr::LOCALHOST, target)).unwrap();
                let copy = |s: &TcpStream| s.try_clone().unwrap();
                (all.lock().unwrap()).extend([copy(&client), copy(&server)]);
                let ways = [(copy(&client), copy(&server)), (server, client)];
                for (mut from, mut to) in ways {
                    thread::spawn(move || {
                        let mut buf = [0; 4096];
                        while let Ok(n @ 1..) = from.read(&mut buf) {
                            thread::sleep(Duration::from_nanos(n as u64 * 1_000_000_000 / rate));
                            if to.write_all(&buf[..n]).is_err() {
                                break;
                            }
                        }
                        let _ = to.shutdown(Shutdown::Both);
                    });
                }
            }
        });
        Self { port, open }
    }

    fn cut(&self) {
        for stream in self.open.lock().unwrap().drain(..) {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

#[test]
fn a_terminal_over_tcp_survives_the_network() {
    let Some(machine) = Machine::start() else {
        return;
    };
    let network = Network::to(machine.port, 100_000_000);
    let conn = machine.connect_to(network.port);
    assert_eq!(conn.protocol(), (1, 4));
    let command = ["/bin/sh", "-c", "stty -echo; echo ready; cat"].map(str::to_owned);
    let (_, mut pty) = conn
        .spawn_and_attach(None, &command, None, &[], PtySize::default(), &[])
        .unwrap();
    read_until(&mut pty.reader, "ready");
    pty.writer.write_all(b"one\n").unwrap();
    read_until(&mut pty.reader, "one");
    let path = machine.file("log", b"");
    let mut follows = conn.follow_file(&path, 0).unwrap();
    network.cut();
    let error = follows.read(&mut [0]).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::ConnectionAborted);
    pty.writer.write_all(b"two\n").unwrap();
    read_until(&mut pty.reader, "two");
    assert!(conn.wait_connected(WAIT));
    assert!(conn.follow_file(&path, 0).is_ok());
}

#[test]
fn a_port_of_the_machine() {
    let Some(machine) = Machine::start() else {
        return;
    };
    let conn = machine.connect();
    // Sends back what it gets, and closes after the end of it.
    let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = server.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in server.incoming() {
            let stream = stream.unwrap();
            thread::spawn(move || io::copy(&mut &stream, &mut &stream));
        }
    });
    let sent = bytes(3_000_000);
    // As a browser does it: several at once.
    thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| {
                let stream = conn.open_port(port).unwrap();
                let mut got = Vec::new();
                thread::scope(|scope| {
                    scope.spawn(|| {
                        (&stream).write_all(&sent).unwrap();
                        stream.shutdown_write().unwrap();
                        assert!((&stream).write(b"x").is_err());
                    });
                    (&stream).read_to_end(&mut got).unwrap();
                });
                assert!(got == sent);
            });
        }
    });

    let stream = conn.open_port(port).unwrap();
    stream.set_read_timeout(Some(Duration::from_millis(100)));
    let error = (&stream).read(&mut [0]).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    stream.set_read_timeout(None);
    let waits = stream.try_clone();
    let reader = thread::spawn(move || (&waits).read(&mut [0]).is_err());
    thread::sleep(Duration::from_millis(50));
    stream.close();
    assert!(reader.join().unwrap(), "a close ends a read that waits");

    let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    assert!(conn.open_port(port).is_err());
}

#[test]
fn files_of_the_machine() {
    let Some(machine) = Machine::start() else {
        return;
    };
    let conn = machine.connect();
    let data = bytes(2_000_000);
    let path = machine.file("a.bin", &data);
    let mut stream = conn.read_file(&path, 0, u64::MAX).unwrap();
    assert_eq!(stream.size(), 2_000_000);
    let mut got = Vec::new();
    stream.read_to_end(&mut got).unwrap();
    assert!(got == data);
    got.clear();
    let mut part = conn.read_file(&path, 1_999_000, 5).unwrap();
    part.read_to_end(&mut got).unwrap();
    assert_eq!(got, data[1_999_000..1_999_005]);
    assert!(conn.read_file("/no/such/file", 0, 1).is_err());

    let pattern = format!("{}/*.bin", machine.dir.display());
    let found = conn.find_files(&["$NO_SUCH/*", &pattern]).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].path.as_str(), found[0].size), (&*path, 2_000_000));
    let home = conn.find_files(&["~"]).unwrap();
    assert!(home[0].is_dir && home[0].path.starts_with('/'));
    let _open = std::fs::File::open(&path).unwrap();
    let open = conn.open_files(std::process::id()).unwrap();
    assert!(open.iter().any(|file| file.path == path));

    let saved = conn
        .put_file_from("b c.bin", &mut &data[..], data.len() as u64)
        .unwrap();
    assert!(saved.ends_with("/b c.bin") && std::fs::read(&saved).unwrap() == data);
    assert!(
        conn.put_file_from("short", &mut &data[..5], 6).is_err(),
        "a file that ends too early"
    );
}

#[test]
fn a_file_is_followed_until_the_stream_goes() {
    let Some(machine) = Machine::start() else {
        return;
    };
    let conn = machine.connect();
    let path = machine.file("log", b"one\n");
    let mut stream = conn.follow_file(&path, 1).unwrap();
    read_until(&mut stream, "ne\n");
    let mut log = std::fs::File::options().append(true).open(&path).unwrap();
    log.write_all(b"two\n").unwrap();
    read_until(&mut stream, "two\n");
    machine.file("new", b"other");
    std::fs::rename(machine.dir.join("new"), &path).unwrap();
    let error = stream.read(&mut [0]).unwrap_err();
    assert!(error.to_string().contains("replaced"), "{error}");
}

/// The longest wait for the echo of a line while a file of 1 GiB comes over 2 MB/s.
#[test]
fn typing_goes_on_during_downloads() {
    let Some(machine) = Machine::start() else {
        return;
    };
    let network = Network::to(machine.port, 2_000_000);
    let conn = machine.connect_to(network.port);
    let command = ["/bin/sh", "-c", "stty -echo; echo ready; cat"].map(str::to_owned);
    let (_, mut pty) = conn
        .spawn_and_attach(None, &command, None, &[], PtySize::default(), &[])
        .unwrap();
    read_until(&mut pty.reader, "ready");
    let path = machine.dir.join("big");
    std::fs::File::create(&path)
        .unwrap()
        .set_len(1 << 30)
        .unwrap();
    let streams: Vec<_> = (0..3)
        .map(|_| conn.read_file(path.to_str().unwrap(), 0, u64::MAX).unwrap())
        .collect();
    for stream in &streams {
        let mut stream = stream.try_clone();
        thread::spawn(move || io::copy(&mut stream, &mut io::sink()));
    }
    thread::sleep(Duration::from_millis(500));
    let mut longest = Duration::ZERO;
    for n in 0..10 {
        let started = Instant::now();
        let line = format!("line-{n}-");
        pty.writer
            .write_all(format!("{line}\n").as_bytes())
            .unwrap();
        read_until(&mut pty.reader, &line);
        longest = longest.max(started.elapsed());
    }
    eprintln!("the longest wait: {longest:?}");
    assert!(longest < Duration::from_millis(800), "{longest:?}");
    // A reader that stops holds nothing up.
    for stream in &streams {
        stream.close();
    }
    let _stopped = conn.read_file(path.to_str().unwrap(), 0, u64::MAX).unwrap();
    thread::sleep(Duration::from_millis(500));
    let started = Instant::now();
    assert!(conn.sessions().is_ok());
    assert!(started.elapsed() < Duration::from_millis(300));
}

#[test]
fn a_client_with_an_old_server() {
    let Some(old) = binary("PYTTY_TYTTYY_OLD") else {
        return;
    };
    let Some(machine) = Machine::start() else {
        return;
    };
    // The old server shares the sessions with the new one.
    let state = format!("TYTTYY_STATE_DIR={}", machine.dir.display());
    let transport = ["env", &state, &old, "serve"].map(str::to_owned);
    let conn = TyttyyConnection::connect("old", transport.to_vec()).unwrap();
    assert_eq!(conn.protocol(), (1, 2));
    assert!(!conn.supports_streams());
    let kind = |result: io::Error| result.kind();
    assert_eq!(
        kind(conn.open_port(1).unwrap_err()),
        io::ErrorKind::Unsupported
    );
    assert_eq!(
        kind(conn.find_files(&["~"]).unwrap_err()),
        io::ErrorKind::Unsupported
    );
    let command = ["/bin/sh", "-c", "stty -echo; echo ready; cat"].map(str::to_owned);
    let (id, mut pty) = conn
        .spawn_and_attach(None, &command, None, &[], PtySize::default(), &[])
        .unwrap();
    read_until(&mut pty.reader, "ready");
    let saved = conn.put_file("a", b"hello").unwrap();
    assert_eq!(std::fs::read(&saved).unwrap(), b"hello");
    let _ = std::fs::remove_dir_all(PathBuf::from(saved).parent().unwrap());
    // A session of the old version in the new listener.
    let new = machine.connect();
    assert!(new.sessions().unwrap().iter().any(|s| s.id == id));
    let mut same = new
        .attach(&id, pytty_pty::tyttyy::Role::Writer, 0, true, false)
        .unwrap();
    same.writer.write_all(b"from-new\n").unwrap();
    read_until(&mut same.reader, "from-new");
    read_until(&mut pty.reader, "from-new");
}

#[test]
fn a_listener_that_restarts_keeps_the_connections() {
    let Some(mut machine) = Machine::start() else {
        return;
    };
    let conn = machine.connect();
    let _ = machine.listener.kill();
    let _ = machine.listener.wait();
    assert!(conn.sessions().is_ok());
    let (listener, port) = Machine::listen(&machine.program, &machine.dir, machine.port);
    machine.listener = listener;
    assert_eq!(port, machine.port);
    assert!(machine.connect().sessions().is_ok());
    assert!(conn.is_connected());
}
