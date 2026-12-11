//! `kukka report` end to end: the CLI binary sends the report to a served workspace, and
//! `kukka list --json` shows the state.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The CLI with `KUKKA_SOCKET`, and with no `KUKKA_PANE` and no `TMUX` of the terminal that
/// runs the tests.
fn cli(socket: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kukka-cli"));
    command
        .args(args)
        .env("KUKKA_SOCKET", socket)
        .env_remove("KUKKA_PANE")
        .env_remove("TMUX");
    command
}

fn kukka(socket: &Path, pane: Option<u64>, args: &[&str]) -> Output {
    let mut command = cli(socket, args);
    if let Some(pane) = pane {
        command.env("KUKKA_PANE", pane.to_string());
    }
    command.output().unwrap()
}

fn no_server() -> PathBuf {
    std::env::temp_dir().join(format!("kukka-no-server-{}", std::process::id()))
}

#[test]
fn a_report_with_no_pane_fails_with_no_request() {
    let out = kukka(&no_server(), None, &["report", "--state", "done"]);
    assert_eq!(out.status.code(), Some(1));
    let error = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        error.trim_end(),
        "kukka: no pane: KUKKA_PANE is not set (use --pane)"
    );
}

/// In tmux, `KUKKA_PANE` is the pane where the tmux server started, not the pane of the
/// program.
#[test]
fn a_report_in_tmux_needs_the_pane_option() {
    let out = cli(&no_server(), &["report", "--state", "done"])
        .env("KUKKA_PANE", "3")
        .env("TMUX", "/tmp/tmux-1000/default,1234,0")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let error = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        error.trim_end(),
        "kukka: no pane: in tmux, KUKKA_PANE can name another pane (use --pane)"
    );
}

#[test]
fn a_bad_report_is_a_usage_error() {
    for args in [
        &["report", "--state", "busy"][..],
        &["report"],
        &["report", "--state", "done", "--kind", "auth"],
    ] {
        let out = kukka(&no_server(), Some(3), args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
}

#[cfg(unix)]
mod served {
    use std::sync::{Arc, mpsc};
    use std::time::{Duration, Instant};

    use kukka_core::{Notify, Workspace};
    use kukka_ipc::Server;
    use serde_json::Value;

    use super::*;

    /// Run `script` with the socket of a served workspace with one window. Its panes run
    /// `sleep`, an agent program, and stay open when their program ends.
    fn serve(name: &str, script: impl FnOnce(PathBuf) + Send + 'static) {
        // Short: Unix socket paths are limited to about 100 bytes.
        let dir = PathBuf::from("/tmp").join(format!("kukka-cli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("config.toml");
        let text = "[terminal]\ncommand = [\"sleep\", \"60\"]\nclose_on_exit = false\n\
                    [sidebar]\nagent_programs = [\"sleep\"]\n";
        std::fs::write(&config, text).unwrap();
        let (wake, woken) = mpsc::channel();
        let notifier = Arc::new(move |_: Notify| {
            let _ = wake.send(());
        });
        let (mut ws, problems) = Workspace::load(Some(config), notifier);
        assert!(problems.is_empty(), "{problems:?}");
        let socket = dir.join("s");
        let ipc = Server::start_at(socket.clone(), &mut ws).unwrap();
        ws.open_window(None).unwrap();

        let client = std::thread::spawn(move || script(socket));
        let deadline = Instant::now() + Duration::from_secs(20);
        while !client.is_finished() {
            assert!(Instant::now() < deadline, "timed out");
            let _ = woken.recv_timeout(Duration::from_millis(20));
            ipc.process(&mut ws);
            ws.poll_events();
        }
        let result = client.join();
        let _ = std::fs::remove_dir_all(&dir);
        result.unwrap();
    }

    fn ok(out: &Output) -> String {
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{stderr}");
        String::from_utf8(out.stdout.clone()).unwrap()
    }

    /// The panes of `kukka list --json`, in the order of the tabs.
    fn panes(socket: &Path) -> Vec<Value> {
        let list: Value = serde_json::from_str(&ok(&kukka(socket, None, &["list", "--json"])))
            .expect("list --json prints JSON");
        let tabs = list[0]["tabs"].as_array().unwrap();
        tabs.iter()
            .flat_map(|tab| tab["panes"].as_array().unwrap().clone())
            .collect()
    }

    fn state_of(socket: &Path, pane: u64) -> Option<String> {
        let panes = panes(socket);
        let listed = panes.iter().find(|listed| listed["id"] == pane).unwrap();
        listed["agent_state"].as_str().map(str::to_owned)
    }

    #[test]
    fn a_report_from_the_command_gives_the_state_in_the_list() {
        serve("state", |socket| {
            let pane = panes(&socket)[0]["id"].as_u64().unwrap();
            let report = [
                "report",
                "--state",
                "blocked",
                "--kind",
                "permission",
                "--app",
                "codex",
                "--msg",
                "approve Bash: ls",
            ];
            let out = kukka(&socket, Some(pane), &report);
            assert_eq!(ok(&out), "", "no output");
            assert_eq!(state_of(&socket, pane).as_deref(), Some("blocked"));

            let out = kukka(
                &socket,
                Some(pane),
                &["report", "--state", "idle", "--app", "a b"],
            );
            assert_eq!(out.status.code(), Some(1));
            let out = kukka(
                &socket,
                None,
                &["report", "--state", "idle", "--pane", "999999"],
            );
            assert_eq!(out.status.code(), Some(1));
            assert_eq!(
                String::from_utf8_lossy(&out.stderr),
                "kukka: no pane 999999\n"
            );
        });
    }

    /// A result (`done`) in a pane out of view stays until the pane comes into view. Then
    /// the agent program in the pane is idle.
    #[test]
    fn a_reported_result_ends_when_its_pane_comes_into_view() {
        serve("seen", |socket| {
            let hidden = panes(&socket)[0]["id"].as_u64().unwrap();
            ok(&kukka(&socket, Some(hidden), &["new-tab"]));
            let deadline = Instant::now() + Duration::from_secs(10);
            while state_of(&socket, hidden).as_deref() != Some("unknown") {
                assert!(Instant::now() < deadline, "sleep is no agent pane");
                std::thread::sleep(Duration::from_millis(20));
            }

            ok(&kukka(
                &socket,
                Some(hidden),
                &["report", "--state", "done"],
            ));
            assert_eq!(state_of(&socket, hidden).as_deref(), Some("done"));
            ok(&kukka(
                &socket,
                None,
                &["focus", "--pane", &hidden.to_string()],
            ));
            assert_eq!(state_of(&socket, hidden).as_deref(), Some("idle"));
        });
    }

    /// In tmux, `--pane` gives the pane.
    #[test]
    fn a_report_in_tmux_goes_to_the_pane_of_the_option() {
        serve("tmux", |socket| {
            let pane = panes(&socket)[0]["id"].as_u64().unwrap();
            let pane_arg = pane.to_string();
            let out = cli(
                &socket,
                &["report", "--state", "error", "--pane", &pane_arg],
            )
            .env("KUKKA_PANE", "999999")
            .env("TMUX", "/tmp/tmux-1000/default,1234,0")
            .output()
            .unwrap();
            assert_eq!(ok(&out), "");
            assert_eq!(state_of(&socket, pane).as_deref(), Some("error"));
        });
    }

    /// No prompt and no program exit would end a report in a pane whose program ended.
    #[test]
    fn a_report_into_a_pane_whose_program_ended_fails() {
        serve("ended", |socket| {
            let first = panes(&socket)[0]["id"].as_u64().unwrap();
            let made = ok(&kukka(&socket, Some(first), &["new-tab", "--", "true"]));
            let made: Value = serde_json::from_str(&made).unwrap();
            let ended = made["pane"].as_u64().unwrap();
            let expected = format!("kukka: pane {ended} has no running program\n");
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let out = kukka(&socket, Some(ended), &["report", "--state", "clear"]);
                if out.status.code() == Some(1) {
                    assert_eq!(String::from_utf8_lossy(&out.stderr), expected);
                    break;
                }
                ok(&out);
                assert!(Instant::now() < deadline, "the program did not end");
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(panes(&socket).iter().any(|listed| listed["id"] == ended));
        });
    }
}
