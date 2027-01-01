//! Automatic shell integration end to end: each installed shell starts in a pane with an
//! empty home directory, and its prompts and commands come back as OSC 133 marks and
//! `CommandFinished` events without any user setup. Shells that are not installed are
//! skipped.
#![cfg(unix)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use pytty_core::{
    Config, Event, Notify, PaneId, SemanticMark, SessionConfig, Workspace, WorkspaceEvent,
    shell_integration,
};

fn find(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|p| p.is_file())
}

struct Pane {
    ws: Workspace,
    pane: PaneId,
    woken: mpsc::Receiver<()>,
    events: Vec<Event>,
    home: PathBuf,
}

impl Pane {
    fn start(name: &str, shell: &str) -> Option<Self> {
        Self::start_with(name, shell, &[])
    }

    /// Start `shell` with an empty home holding `files` (name, contents).
    fn start_with(name: &str, shell: &str, files: &[(&str, &str)]) -> Option<Self> {
        Self::start_with_zdotdir(name, shell, files, None)
    }

    /// As [`Pane::start_with`], with `ZDOTDIR` set to the directory `zdotdir` of the home.
    fn start_with_zdotdir(
        name: &str,
        shell: &str,
        files: &[(&str, &str)],
        zdotdir: Option<&str>,
    ) -> Option<Self> {
        Self::start_config(name, shell, files, |config, home| {
            if let Some(dir) = zdotdir {
                let dir = home.join(dir).to_string_lossy().into_owned();
                config.terminal.env.insert("ZDOTDIR".into(), dir);
            }
        })
    }

    /// [`Pane::start_with`] as a session on another machine starts: the login shell is `shell`,
    /// and `set` changes the session before pytty prepares it.
    fn start_remote(
        name: &str,
        shell: &str,
        files: &[(&str, &str)],
        set: impl FnOnce(&mut SessionConfig),
    ) -> Option<Self> {
        Self::start_config(name, shell, files, |config, home| {
            let program = config.terminal.command.remove(0);
            let mut session = SessionConfig {
                env: vec![
                    ("SHELL".into(), program),
                    (
                        "XDG_STATE_HOME".into(),
                        home.join("state").to_string_lossy().into_owned(),
                    ),
                ],
                ..SessionConfig::default()
            };
            set(&mut session);
            let features = &config.shell_integration.features;
            assert!(shell_integration::prepare_remote(features, &mut session));
            assert_eq!(session.cwd, None);
            config.terminal.command = session.command;
            config.terminal.env.extend(session.env);
        })
    }

    fn start_config(
        name: &str,
        shell: &str,
        files: &[(&str, &str)],
        change: impl FnOnce(&mut Config, &std::path::Path),
    ) -> Option<Self> {
        let program = find(shell)?;
        let home = std::env::temp_dir().join(format!("pytty-si-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        // Empty startup files keep first-run wizards away (zsh's new-user menu, nushell's
        // "create a default config?" question).
        std::fs::write(home.join(".zshrc"), "").unwrap();
        let nu = home.join(".config").join("nushell");
        std::fs::create_dir_all(&nu).unwrap();
        std::fs::write(nu.join("config.nu"), "").unwrap();
        std::fs::write(nu.join("env.nu"), "").unwrap();
        for (file, text) in files {
            let path = home.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let mut config = Config::default();
        config.terminal.command = vec![program.to_string_lossy().into_owned()];
        config
            .terminal
            .env
            .insert("HOME".into(), home.to_string_lossy().into_owned());
        config.terminal.env.insert(
            "XDG_CONFIG_HOME".into(),
            home.join(".config").to_string_lossy().into_owned(),
        );
        // As for an app that the desktop starts: the shell of the pane is the first one.
        config.terminal.env.insert("SHLVL".into(), "0".into());
        change(&mut config, &home);
        let (wake, woken) = mpsc::channel();
        let (mut ws, _) = Workspace::new(
            config,
            Arc::new(move |_: Notify| {
                let _ = wake.send(());
            }),
        );
        let window = ws.open_window(None).unwrap();
        let pane = ws.focused_pane(window).unwrap();
        Some(Self {
            ws,
            pane,
            woken,
            events: Vec::new(),
            home,
        })
    }

    /// Wait until every predicate has matched an event (in any order: what a shell reports
    /// around one prompt varies), then consume everything up to the last of them. Panics
    /// with what arrived after 20 seconds.
    fn wait(&mut self, what: &str, all: &[&dyn Fn(&Event) -> bool]) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let found: Option<Vec<usize>> = all
                .iter()
                .map(|matches| self.events.iter().position(matches))
                .collect();
            if let Some(last) = found.and_then(|found| found.into_iter().max()) {
                self.events.drain(..=last);
                return;
            }
            assert!(
                Instant::now() < deadline,
                "no {what}; got {:?}",
                self.events
            );
            let _ = self.woken.recv_timeout(Duration::from_millis(50));
            for event in self.ws.poll_events() {
                if let WorkspaceEvent::Pane { pane, event } = event
                    && pane == self.pane
                {
                    self.events.push(event);
                }
            }
        }
    }

    /// Wait for an event matching `matches` and return it (consuming those before it).
    fn take(&mut self, what: &str, matches: impl Fn(&Event) -> bool) -> Event {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(i) = self.events.iter().position(&matches) {
                let event = self.events.remove(i);
                self.events.drain(..i);
                return event;
            }
            assert!(
                Instant::now() < deadline,
                "no {what}; got {:?}",
                self.events
            );
            let _ = self.woken.recv_timeout(Duration::from_millis(50));
            for event in self.ws.poll_events() {
                if let WorkspaceEvent::Pane { pane, event } = event
                    && pane == self.pane
                {
                    self.events.push(event);
                }
            }
        }
    }

    fn run(&mut self, line: &str) {
        self.ws
            .session(self.pane)
            .unwrap()
            .write(format!("{line}\r").as_bytes());
    }

    /// Wait until the screen shows `expected`, for a shell without the integration.
    fn wait_for_text(&self, expected: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let text = self.ws.session(self.pane).unwrap().text(false).unwrap();
            if text.contains(expected) {
                return;
            }
            assert!(Instant::now() < deadline, "no {expected:?}: {text:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Wait for a title that is not the directory of the prompt.
    fn take_command_title(&mut self, what: &str) -> String {
        let command = |e: &Event| matches!(e, Event::TitleChanged(t) if !t.starts_with(['~', '/']));
        let Event::TitleChanged(title) = self.take(&format!("title of {what}"), command) else {
            unreachable!()
        };
        title
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

/// `fail` exits with status 1 in that shell; `cd_root` moves to `/` and succeeds.
fn check(name: &str, shell: &str, fail: &str, cd_root: &str) {
    let Some(mut pane) = Pane::start(name, shell) else {
        eprintln!("skipped: {shell} is not installed");
        return;
    };
    let prompt = |e: &Event| matches!(e, Event::Semantic(SemanticMark::PromptStart { .. }));
    let input = |e: &Event| matches!(e, Event::Semantic(SemanticMark::CommandStart));
    let output = |e: &Event| matches!(e, Event::Semantic(SemanticMark::CommandExecuted));
    let directory = |e: &Event| matches!(e, Event::CwdChanged(_));
    let finished = |code: i32| move |e: &Event| matches!(e, Event::CommandFinished { exit_code: Some(c), .. } if *c == code);
    let root =
        |e: &Event| matches!(e, Event::CwdChanged(cwd) if cwd.path == std::path::Path::new("/"));

    pane.wait("first prompt", &[&prompt, &input, &directory]);
    pane.run(fail);
    pane.wait("failed command", &[&output, &finished(1)]);
    pane.wait("second prompt", &[&prompt, &input]);
    pane.run(cd_root);
    pane.wait("successful command in /", &[&finished(0), &root]);
}

/// A theme that rebuilds its prompt before every prompt (like powerlevel10k or starship)
/// keeps it, and the marks still arrive.
fn check_theme(name: &str, shell: &str, rc: &str, rc_text: &str) {
    let Some(mut pane) = Pane::start_with(name, shell, &[(rc, rc_text)]) else {
        eprintln!("skipped: {shell} is not installed");
        return;
    };
    let prompt = |e: &Event| matches!(e, Event::Semantic(SemanticMark::PromptStart { .. }));
    let input = |e: &Event| matches!(e, Event::Semantic(SemanticMark::CommandStart));
    pane.wait("themed prompt", &[&prompt, &input]);
    let text = pane.ws.session(pane.pane).unwrap().text(false).unwrap();
    assert!(text.contains("pytty-theme>"), "prompt changed: {text:?}");
}

/// A right prompt is marked (OSC 133 `P;k=r`), so the command line a finished command
/// reports does not include it.
fn check_right_prompt(name: &str, shell: &str, files: &[(&str, &str)], fail: &str) {
    let Some(mut pane) = Pane::start_with(name, shell, files) else {
        eprintln!("skipped: {shell} is not installed");
        return;
    };
    let prompt = |e: &Event| matches!(e, Event::Semantic(SemanticMark::PromptStart { .. }));
    let input = |e: &Event| matches!(e, Event::Semantic(SemanticMark::CommandStart));
    pane.wait("prompt", &[&prompt, &input]);
    pane.run(fail);
    let finished = |e: &Event| matches!(e, Event::CommandFinished { .. });
    let Event::CommandFinished { command_line, .. } = pane.take("finished command", finished)
    else {
        unreachable!()
    };
    let line = command_line.unwrap_or_default();
    assert!(line.contains(fail.trim_start_matches('^')), "{line:?}");
    assert!(
        !line.contains("rp-pytty"),
        "{shell}: right prompt in the command line: {line:?}"
    );
}

#[test]
fn right_prompts() {
    check_right_prompt(
        "zsh-rprompt",
        "zsh",
        &[(".zshrc", "RPROMPT='rp-pytty'\n")],
        "false",
    );
    // Not fish: fish 4 draws the right prompt itself and drops escape sequences from it,
    // so it cannot be marked; its command lines include it.
    check_right_prompt(
        "nu-rprompt",
        "nu",
        &[(
            ".config/nushell/config.nu",
            "$env.PROMPT_COMMAND_RIGHT = {|| 'rp-pytty' }\n",
        )],
        "^false",
    );
}

#[test]
fn zsh_theme() {
    check_theme(
        "zsh-theme",
        "zsh",
        ".zshrc",
        "precmd() { PS1='pytty-theme> ' }\n",
    );
}

#[test]
fn bash_theme() {
    if cfg!(target_os = "macos")
        && find("bash").as_deref() == Some(std::path::Path::new("/bin/bash"))
    {
        return;
    }
    check_theme(
        "bash-theme",
        "bash",
        ".bashrc",
        "PROMPT_COMMAND='PS1=\"pytty-theme> \"'\n",
    );
}

#[test]
fn zsh() {
    check("zsh", "zsh", "false", "cd /");
}

/// zsh reports the command line itself, so a theme that redraws the prompt on Enter
/// (powerlevel10k's transient prompt) does not hide the command from the screen reader.
#[test]
fn zsh_transient_prompt() {
    let zshrc = "precmd() { PS1=$'pytty-top\\n> ' }\n\
                 zle-line-finish() { PS1='> '; zle .reset-prompt }\n\
                 zle -N zle-line-finish\n";
    let Some(mut pane) = Pane::start_with("zsh-transient", "zsh", &[(".zshrc", zshrc)]) else {
        eprintln!("skipped: zsh is not installed");
        return;
    };
    let prompt = |e: &Event| matches!(e, Event::Semantic(SemanticMark::PromptStart { .. }));
    let input = |e: &Event| matches!(e, Event::Semantic(SemanticMark::CommandStart));
    pane.wait("prompt", &[&prompt, &input]);
    let line = "echo 'ä;%' ; false";
    pane.run(line);
    let finished = |e: &Event| matches!(e, Event::CommandFinished { .. });
    let Event::CommandFinished { command_line, .. } = pane.take("finished command", finished)
    else {
        unreachable!()
    };
    assert_eq!(command_line.as_deref(), Some(line));
}

/// A command line that resumes a job gives the pane the command of that job as the title.
/// `cmdline_url` stays the typed line. The jobs stop themselves: a Ctrl+Z also discards what
/// the terminal has queued, so its result depends on the timing.
#[test]
fn zsh_title_of_a_resumed_job() {
    let files = [
        (".zshrc", "alias f=fg\n"),
        ("job", "while :; do kill -STOP $$; done\n"),
    ];
    let Some(mut pane) = Pane::start_with("zsh-fg", "zsh", &files) else {
        eprintln!("skipped: zsh is not installed");
        return;
    };
    let input = |e: &Event| matches!(e, Event::Semantic(SemanticMark::CommandStart));
    let finished = |e: &Event| matches!(e, Event::CommandFinished { .. });
    pane.wait("prompt", &[&input]);
    for (line, title) in [
        ("sh ~/job one", "sh ~/job one"),
        ("sh ~/job two", "sh ~/job two"),
        ("fg", "sh ~/job two"),
        ("fg %1", "sh ~/job one"),
        ("%2", "sh ~/job two"),
        ("f %?one", "sh ~/job one"),
        ("fg %99", "fg %99"),
    ] {
        pane.run(line);
        assert_eq!(pane.take_command_title(line), title, "{line}");
        let Event::CommandFinished { command_line, .. } = pane.take(line, finished) else {
            unreachable!()
        };
        assert_eq!(command_line.as_deref(), Some(line));
        pane.wait("next prompt", &[&input]);
    }
    let text = pane.ws.session(pane.pane).unwrap().text(false).unwrap();
    assert_eq!(text.matches("no such job").count(), 1, "{text:?}");
    assert!(!text.contains("_pytty"), "{text:?}");
}

#[test]
fn bash() {
    // macOS's bash 3.2 is left alone; a newer bash elsewhere on the PATH is not.
    if cfg!(target_os = "macos")
        && find("bash").as_deref() == Some(std::path::Path::new("/bin/bash"))
    {
        eprintln!("skipped: macOS system bash 3.2 has no integration");
        return;
    }
    check("bash", "bash", "false", "cd /");
}

/// On another machine: the login shell reads the user's own files, reports, and leaves nothing
/// of the start in its environment. With a state directory that cannot be written the user
/// still gets their shell.
fn check_remote(name: &str, shell: &str, rc: &str, rc_text: &str) {
    let files = [(rc, rc_text)];
    let gone = |session: &mut SessionConfig| session.cwd = Some("/pytty-is-gone".into());
    let Some(mut pane) = Pane::start_remote(name, shell, &files, gone) else {
        eprintln!("skipped: {shell} is not installed");
        return;
    };
    let prompt = |e: &Event| matches!(e, Event::Semantic(SemanticMark::PromptStart { .. }));
    let input = |e: &Event| matches!(e, Event::Semantic(SemanticMark::CommandStart));
    let home = std::fs::canonicalize(&pane.home).unwrap();
    let at_home = |e: &Event| {
        matches!(e, Event::CwdChanged(cwd)
            if std::fs::canonicalize(&cwd.path).is_ok_and(|path| path == home))
    };
    pane.wait("prompt at home", &[&prompt, &input, &at_home]);
    let text = pane.ws.session(pane.pane).unwrap().text(false).unwrap();
    assert!(text.contains("my-prompt>"), "not the user's: {text:?}");
    let finished = |code: i32| move |e: &Event| matches!(e, Event::CommandFinished { exit_code: Some(c), .. } if *c == code);
    pane.run("env | grep -E '^(PYTTY_SI|PYTTY_BASH|ZDOTDIR|ENV)'");
    pane.wait("a clean environment", &[&finished(1)]);

    let blocked = |session: &mut SessionConfig| {
        let state = session.env.iter_mut().find(|(k, _)| k == "XDG_STATE_HOME");
        state.unwrap().1 = "/dev/null/pytty".into();
    };
    let name = format!("{name}-blocked");
    let pane = Pane::start_remote(&name, shell, &files, blocked).unwrap();
    pane.wait_for_text("my-prompt>");
}

#[test]
fn zsh_on_another_machine() {
    check_remote("zsh-remote", "zsh", ".zshrc", "PS1='my-prompt> '\n");
}

#[test]
fn bash_on_another_machine() {
    if cfg!(target_os = "macos")
        && find("bash").as_deref() == Some(std::path::Path::new("/bin/bash"))
    {
        return;
    }
    check_remote(
        "bash-remote",
        "bash",
        ".bash_profile",
        "PS1='my-prompt> '\n",
    );
}

/// Whether this machine has the bash (4.4 or newer) and the zsh of the handoff tests.
fn has_bash_and_zsh() -> bool {
    let bash = find("bash");
    let old =
        cfg!(target_os = "macos") && bash.as_deref() == Some(std::path::Path::new("/bin/bash"));
    let found = bash.is_some() && !old && find("zsh").is_some();
    if !found {
        eprintln!("skipped: bash 4.4 or zsh is not installed");
    }
    found
}

/// Wait for the first prompt with a directory, then run `test`, which must succeed.
fn check_succeeds(pane: &mut Pane, case: &str, test: &str) {
    let input = |e: &Event| matches!(e, Event::Semantic(SemanticMark::CommandStart));
    let directory = |e: &Event| matches!(e, Event::CwdChanged(_));
    pane.wait(&format!("prompt: {case}"), &[&input, &directory]);
    pane.run(test);
    let finished = |e: &Event| matches!(e, Event::CommandFinished { .. });
    let Event::CommandFinished { exit_code, .. } = pane.take(case, finished) else {
        unreachable!()
    };
    assert_eq!(exit_code, Some(0), "{case}: {test}");
}

/// A startup file of bash that starts zsh, in any way, gives a zsh with the integration, the
/// files of the user and the `ZDOTDIR` of the user.
#[test]
fn zsh_started_by_bashrc() {
    if !has_bash_and_zsh() {
        return;
    }
    for (name, bashrc) in [
        ("exec", "exec zsh\n"),
        ("path", "exec \"$(command -v zsh)\" -l\n"),
        (
            "shlvl",
            "[[ $- == *i* ]] && [ \"$SHLVL\" = 1 ] && exec zsh -l\n",
        ),
        ("child", "zsh; exit\n"),
    ] {
        let files = [(".bashrc", bashrc), (".zshrc", "mine=1\n")];
        let mut pane = Pane::start_with(&format!("bashrc-{name}"), "bash", &files).unwrap();
        let test = "[[ -n $ZSH_VERSION && $mine = 1 && -z ${ZDOTDIR+x}${PYTTY_ZSH_ZDOTDIR+x} ]]";
        check_succeeds(&mut pane, name, test);
    }
    let files = [(".bashrc", "exec zsh\n"), ("z/.zshrc", "mine=2\n")];
    let mut pane = Pane::start_with_zdotdir("bashrc-zdotdir", "bash", &files, Some("z")).unwrap();
    let test = "[[ -n $ZSH_VERSION && $mine = 2 && $ZDOTDIR = $HOME/z ]]";
    check_succeeds(&mut pane, "zdotdir", test);
}

/// As [`zsh_started_by_bashrc`], on another machine: `remote.sh` writes the files of zsh too.
#[test]
fn zsh_started_by_bashrc_on_another_machine() {
    if !has_bash_and_zsh() {
        return;
    }
    let clean = "-z ${PYTTY_ZSH_ZDOTDIR+x} && -z ${(M)${(k)parameters}:#PYTTY_SI*}";
    let files = [(".bash_profile", "exec zsh\n"), (".zshrc", "mine=1\n")];
    let mut pane = Pane::start_remote("remote-exec", "bash", &files, |_| {}).unwrap();
    let test = format!("[[ -n $ZSH_VERSION && $mine = 1 && -z ${{ZDOTDIR+x}} && {clean} ]]");
    check_succeeds(&mut pane, "exec", &test);

    let files = [(".bash_profile", "exec zsh\n"), ("z/.zshrc", "mine=2\n")];
    let own_zdotdir = |session: &mut SessionConfig| {
        let state = session.env.iter().find(|(k, _)| k == "XDG_STATE_HOME");
        let dir = PathBuf::from(&state.unwrap().1).with_file_name("z");
        let dir = dir.to_string_lossy().into_owned();
        session.env.push(("ZDOTDIR".into(), dir));
    };
    let mut pane = Pane::start_remote("remote-zdotdir", "bash", &files, own_zdotdir).unwrap();
    let test = format!("[[ -n $ZSH_VERSION && $mine = 2 && $ZDOTDIR = $HOME/z && {clean} ]]");
    check_succeeds(&mut pane, "zdotdir", &test);
}

/// Without the files of zsh, `pytty.bash` does not touch `ZDOTDIR`: a zsh that a startup file
/// starts still reads the files of the user.
#[test]
fn bash_without_the_zsh_files_keeps_zdotdir() {
    if !has_bash_and_zsh() {
        return;
    }
    let files = [
        (
            "si/bash/pytty.bash",
            include_str!("../src/shell_integration/bash/pytty.bash"),
        ),
        (".bashrc", "exec zsh\n"),
        (
            ".zshrc",
            "print \"mine:${ZDOTDIR-unset}:${PYTTY_ZSH_ZDOTDIR-unset}\"\n",
        ),
    ];
    let pane = Pane::start_config("bash-no-zsh-files", "bash", &files, |config, home| {
        config.terminal.command.push("--posix".into());
        let path = |name: &str| home.join(name).to_string_lossy().into_owned();
        config.terminal.env.extend([
            ("ENV".to_owned(), path("si/bash/pytty.bash")),
            ("PYTTY_BASH_INJECT".to_owned(), "1".to_owned()),
            ("PYTTY_SHELL_INTEGRATION_DIR".to_owned(), path("si")),
        ]);
    })
    .unwrap();
    pane.wait_for_text("mine:unset:unset");
}

/// A bash that stays has the `ZDOTDIR` of the user, not that of pytty.
#[test]
fn bash_restores_zdotdir() {
    if !has_bash_and_zsh() {
        return;
    }
    let none = "[[ -n $BASH_VERSION && -z ${ZDOTDIR+x}${PYTTY_ZSH_ZDOTDIR+x} ]]";
    let own = "[[ $ZDOTDIR = \"$HOME/z\" && -z ${PYTTY_ZSH_ZDOTDIR+x} ]]";
    for (name, bashrc, zdotdir, test) in [
        ("unset", "", None, none),
        ("kept", "", Some("z"), own),
        ("set-by-bashrc", "export ZDOTDIR=$HOME/z\n", None, own),
    ] {
        let files = [(".bashrc", bashrc)];
        let home = format!("zdotdir-{name}");
        let mut pane = Pane::start_with_zdotdir(&home, "bash", &files, zdotdir).unwrap();
        check_succeeds(&mut pane, name, test);
    }
}

#[test]
fn fish() {
    check("fish", "fish", "false", "cd /");
}

#[test]
fn nushell() {
    // `false` is a boolean in nushell; `^` runs the external command.
    check("nu", "nu", "^false", "cd /");
}

#[test]
fn pwsh() {
    check(
        "pwsh",
        "pwsh",
        "if ($IsWindows) { cmd /c exit 1 } else { & false }",
        "Set-Location /",
    );
}

#[test]
fn scripts_are_installed_privately() {
    use std::os::unix::fs::PermissionsExt;
    let dir = shell_integration::scripts_dir().expect("scripts written");
    let mode = std::fs::metadata(dir.join("zsh/.zshenv"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o077, 0, "{mode:o}");
}
