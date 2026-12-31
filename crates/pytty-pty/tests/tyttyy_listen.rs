//! The connection to `tyttyy listen` over TCP and the streams in it, with a real `tyttyy` 1.5
//! from `PYTTY_TYTTYY`. `PYTTY_TYTTYY_OLD` is one of version 1.2.

#![cfg(unix)]

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use pytty_pty::tyttyy::{AgentLog, LogCertainty, PortForward, TyttyyConnection};
use pytty_pty::{InputSource, PtySize};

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
    /// The connections of now bring nothing any more, and nobody hears of it.
    dead: Arc<Mutex<Arc<AtomicBool>>>,
}

impl Network {
    fn to(target: u16, rate: u64) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let open: Arc<Mutex<Vec<TcpStream>>> = Arc::default();
        let all = open.clone();
        let dead: Arc<Mutex<Arc<AtomicBool>>> = Arc::default();
        let now_dead = dead.clone();
        thread::spawn(move || {
            for client in listener.incoming() {
                let client = client.unwrap();
                let server = TcpStream::connect((Ipv4Addr::LOCALHOST, target)).unwrap();
                let copy = |s: &TcpStream| s.try_clone().unwrap();
                (all.lock().unwrap()).extend([copy(&client), copy(&server)]);
                let ways = [(copy(&client), copy(&server)), (server, client)];
                let dead = now_dead.lock().unwrap().clone();
                for (mut from, mut to) in ways {
                    let dead = dead.clone();
                    thread::spawn(move || {
                        let mut buf = [0; 4096];
                        while let Ok(n @ 1..) = from.read(&mut buf) {
                            if dead.load(Ordering::Relaxed) {
                                continue;
                            }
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
        Self { port, open, dead }
    }

    fn die_silently(&self) {
        std::mem::take(&mut *self.dead.lock().unwrap()).store(true, Ordering::Relaxed);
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
    assert_eq!(conn.protocol(), (1, 7));
    let command = ["/bin/sh", "-c", "stty -echo; echo ready; cat"].map(str::to_owned);
    let (_, mut pty) = conn
        .spawn_and_attach(None, &command, None, &[], PtySize::default(), &[])
        .unwrap();
    read_until(&mut pty.reader, "ready");
    pty.writer.write_all(b"one\n").unwrap();
    read_until(&mut pty.reader, "one");
    let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = server.local_addr().unwrap().port();
    let mut stream = conn.open_port(port).unwrap();
    network.cut();
    let error = stream.read(&mut [0]).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::ConnectionAborted);
    pty.writer.write_all(b"two\n").unwrap();
    read_until(&mut pty.reader, "two");
    assert!(conn.wait_connected(WAIT));
    assert!(conn.open_port(port).is_ok());
}

#[test]
fn a_connection_that_died_silently_comes_back_soon() {
    let Some(machine) = Machine::start() else {
        return;
    };
    let network = Network::to(machine.port, 100_000_000);
    let conn = machine.connect_to(network.port);
    let command = ["/bin/sh", "-c", "stty -echo; echo ready; cat"].map(str::to_owned);
    let (_, mut pty) = conn
        .spawn_and_attach(None, &command, None, &[], PtySize::default(), &[])
        .unwrap();
    read_until(&mut pty.reader, "ready");
    let first = conn.generation();
    conn.check_soon();
    thread::sleep(Duration::from_secs(6));
    assert_eq!(conn.generation(), first, "a good connection stays");

    network.die_silently();
    pty.writer.write_all(b"sent meanwhile\n").unwrap();
    let started = Instant::now();
    conn.check_soon();
    read_until(&mut pty.reader, "sent meanwhile");
    assert!(started.elapsed() < WAIT, "{:?}", started.elapsed());
    assert_ne!(conn.generation(), first);
}

#[test]
fn a_slow_connection_is_not_a_dead_one() {
    let Some(machine) = Machine::start() else {
        return;
    };
    // The answer waits behind much more than the check has time for.
    let network = Network::to(machine.port, 20_000);
    let conn = machine.connect_to(network.port);
    let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = server.local_addr().unwrap().port();
    thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        while stream.write_all(&[7; 1 << 16]).is_ok() {}
    });
    let mut stream = conn.open_port(port).unwrap();
    thread::spawn(move || io::copy(&mut stream, &mut io::sink()));
    thread::sleep(Duration::from_secs(1));
    let first = conn.generation();
    conn.check_soon();
    thread::sleep(Duration::from_secs(7));
    assert!(conn.is_connected());
    assert_eq!(conn.generation(), first);
}

#[test]
fn another_transport_replaces_an_attempt_that_waits() {
    let Some(machine) = Machine::start() else {
        return;
    };
    // As `ssh` that waits for the user.
    let stuck = ["/bin/sh", "-c", "exec sleep 1000"].map(str::to_owned);
    let conn = TyttyyConnection::connect_later("box", stuck.into()).unwrap();
    conn.keep_always();
    assert!(!conn.wait_connected(Duration::from_millis(300)));
    let transport = vec!["tcp".to_owned(), format!("127.0.0.1:{}", machine.port)];
    conn.set_transport(transport.clone());
    assert!(conn.wait_connected(Duration::from_secs(5)));
    assert_eq!(conn.transport(), transport);
}

#[test]
fn a_host_that_refused_is_not_offline_and_comes_back() {
    let Some(mut machine) = Machine::start() else {
        return;
    };
    let _ = machine.listener.kill();
    let _ = machine.listener.wait();
    let transport = vec!["tcp".to_owned(), format!("127.0.0.1:{}", machine.port)];
    let conn = TyttyyConnection::connect_later("box", transport).unwrap();
    conn.keep_always();
    let wait_refused = || {
        let start = Instant::now();
        while !conn.refused() {
            assert!(start.elapsed() < WAIT, "not refused");
            thread::sleep(Duration::from_millis(10));
        }
    };
    wait_refused();

    // It takes the connection, and closes it at once.
    let door = TcpListener::bind((Ipv4Addr::LOCALHOST, machine.port)).unwrap();
    conn.reconnect_soon();
    drop(door.accept().unwrap());
    drop(door.accept().unwrap());
    wait_refused();
    drop(door);

    machine.listener = Machine::listen(&machine.program, &machine.dir, machine.port).0;
    assert!(conn.wait_connected(WAIT));
    assert!(!conn.refused() && !conn.failed());
}

#[test]
fn typing_and_answers_stay_in_order_when_the_network_breaks() {
    let Some(machine) = Machine::start() else {
        return;
    };
    let network = Network::to(machine.port, 1 << 20);
    let conn = machine.connect_to(network.port);
    let command = ["/bin/sh", "-c", "stty raw -echo; echo ready; cat"].map(str::to_owned);
    let (_, mut pty) = conn
        .spawn_and_attach(None, &command, None, &[], PtySize::default(), &[])
        .unwrap();
    read_until(&mut pty.reader, "ready");
    let mut expected = String::new();
    for n in 0..300 {
        let source = if n % 3 == 0 {
            InputSource::Terminal
        } else {
            InputSource::User
        };
        let text = format!("{n}.");
        (pty.writer)
            .write_all_from(text.as_bytes(), source)
            .unwrap();
        expected += &text;
        if n == 150 {
            network.cut();
        }
    }
    // In this order and once.
    read_until(&mut pty.reader, &expected);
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

    // The same through a port of this side. The machine is this computer, so it is another one.
    let forward = PortForward::start(conn.clone(), port).unwrap();
    assert_ne!(forward.port(), port);
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, forward.port())).unwrap();
    stream.write_all(b"small").unwrap();
    let mut got = [0; 5];
    stream.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"small");
    let here = forward.port();
    drop(forward);
    stream.write_all(b"again").unwrap();
    stream.read_exact(&mut got).unwrap();
    assert_eq!(&got, b"again", "an open connection goes on");
    thread::sleep(Duration::from_millis(100));
    assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, here)).is_err());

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
fn a_file_to_the_machine() {
    let Some(machine) = Machine::start() else {
        return;
    };
    let conn = machine.connect();
    let data = bytes(2_000_000);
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
fn a_command_on_the_machine() {
    let Some(machine) = Machine::start() else {
        return;
    };
    let conn = machine.connect();
    let script = "printf 'a\\tb  c\\n'; echo why >&2; exit 3";
    let (status, output) = conn.run(&["sh", "-c", script]).unwrap();
    assert_eq!((status, &*output), (3, "a\tb  c\nwhy"));
    let long = conn.run(&["seq", "20000"]).unwrap().1;
    assert_eq!(long.lines().last(), Some("20000"));
    assert_eq!(conn.run(&["no-such-program"]).unwrap().0, 127);
    assert!(conn.sessions().unwrap().is_empty(), "nothing stays there");
}

/// The longest wait for the echo of a line while downloads fill a network of 2 MB/s.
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
    let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = server.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in server.incoming() {
            let mut stream = stream.unwrap();
            thread::spawn(move || while stream.write_all(&[7; 1 << 16]).is_ok() {});
        }
    });
    let streams: Vec<_> = (0..3).map(|_| conn.open_port(port).unwrap()).collect();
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
    let _stopped = conn.open_port(port).unwrap();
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
    let error = conn.open_port(1).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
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

#[test]
fn the_log_of_an_agent_is_found_and_read_there() {
    let Some(machine) = Machine::start() else {
        return;
    };
    let id = "01a2a978-53b0-7083-9806-d0a2f0d4e834";
    let program = machine.dir.join("claude");
    let script = format!(
        "#!/bin/sh\nmkdir -p $HOME/.claude/sessions $HOME/.claude/projects/-work\n\
         log=$HOME/.claude/projects/-work/{id}.jsonl; echo one > $log\n\
         echo '{{\"sessionId\":\"{id}\"}}' > $HOME/.claude/sessions/$$.json\n\
         echo ready; read line; echo two >> $log; read line\n"
    );
    std::fs::write(&program, script).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&program, mode).unwrap();
    let conn = machine.connect();
    let home = ("HOME".to_owned(), machine.dir.display().to_string());
    let command = [program.display().to_string()];
    let (session, mut pty) = conn
        .spawn_and_attach(None, &command, None, &[home], PtySize::default(), &[])
        .unwrap();
    read_until(&mut pty.reader, "ready");
    let find = |known: &AgentLog| conn.agent_log(&session, "", known, WAIT).unwrap();
    let mut log = AgentLog::default();
    while log.size == 0 {
        log = find(&log);
    }
    assert_eq!(
        (log.certainty, log.conversation.as_str()),
        (LogCertainty::Sure, id)
    );
    let read = |from| {
        let stream = conn.read_log(&session, &log.file, from, 100);
        let mut text = String::new();
        stream.unwrap().read_to_string(&mut text).unwrap();
        text
    };
    assert_eq!(read(0), "one\n");
    pty.writer.write_all(b"\n").unwrap();
    assert_eq!(find(&log).size, 8, "it waits for what is new");
    assert_eq!(read(4), "two\n");
    let other = conn.read_log(&session, "1-1", 0, 100);
    assert!(
        other
            .and_then(|mut s| s.read_to_end(&mut Vec::new()))
            .is_err()
    );
}
