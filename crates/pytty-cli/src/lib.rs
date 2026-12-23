//! The `pytty` command line: scripting the running app over [`pytty_ipc`].
//!
//! The GUI binaries on Windows and Linux are also called `pytty`; their `main` calls
//! [`run`] first, which handles the arguments when they name a subcommand and returns
//! `None` otherwise, so one binary is both the app and the CLI. On macOS the standalone
//! binary from this crate (`pytty-cli`) ships in the app bundle as `Resources/bin/pytty`.

mod doctor;

use std::ffi::OsString;
use std::io::{IsTerminal, Read};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use pytty_ipc::protocol::{
    Command, MigrateTarget, PaneInfo, ReportKind, ReportState, SPACES_CAPABILITY, Spawn,
    SplitDirection, TabInfo, WindowInfo,
};
use pytty_ipc::{Client, ClientError, PANE_ENV};
use serde_json::Value;

/// Control the running pytty.
#[derive(Debug, Parser)]
#[command(name = "pytty", version = pytty_version::VERSION, about, long_about = None, after_help = APP_HELP)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

/// How to start the app, whose own `--help` this one replaces.
const APP_HELP: &str = if cfg!(windows) {
    "Without a command, pytty starts the app: pytty [--cwd DIR] [--toggle-quick-terminal]"
} else if cfg!(target_os = "macos") {
    ""
} else {
    "Without a command, pytty starts the app: pytty [--toggle-quick-terminal]"
};

#[derive(Debug, clap::Args)]
struct PaneArg {
    /// Pane id from `pytty list` [default: the pane this runs in, else the focused pane]
    #[arg(long, env = PANE_ENV)]
    pane: Option<u64>,
}

#[derive(Debug, clap::Args)]
struct SpawnArgs {
    /// Starting directory
    #[arg(long)]
    cwd: Option<PathBuf>,
    /// Profile for the new session
    #[arg(long)]
    profile: Option<String>,
    /// Extra environment variable (KEY=VALUE); repeatable
    #[arg(long, value_name = "KEY=VALUE")]
    env: Vec<String>,
    /// Environment variable to unset for the new session; repeatable
    #[arg(long, value_name = "KEY")]
    unset: Vec<String>,
    /// Target `tyttyy` host (`local`, a `[[hosts]]` name, or an SSH host)
    #[arg(long)]
    host: Option<String>,
    /// Attach to an existing `tyttyy` session id or name on `--host`
    #[arg(long)]
    session: Option<String>,
    /// Attach as a read-only viewer
    #[arg(long)]
    viewer: bool,
    /// Program and arguments instead of your shell (after `--`)
    #[arg(last = true)]
    command: Vec<String>,
}

#[derive(Debug, Subcommand)]
enum Cmd {
    /// List windows, tabs and panes
    List {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Print the panes that need you, failed, finished or work, as JSON lines
    Activity,
    /// Open a window
    NewWindow(SpawnArgs),
    /// Open a tab next to a pane, or in a space
    NewTab {
        #[command(flatten)]
        pane: PaneArg,
        /// Space id from `pytty list` [default: the space of the pane]
        #[arg(long)]
        space: Option<u64>,
        #[command(flatten)]
        spawn: SpawnArgs,
    },
    /// Open a space with one tab in the window of a pane
    NewSpace {
        #[command(flatten)]
        pane: PaneArg,
        /// Name of the space [default: the name follows the directory]
        #[arg(long)]
        name: Option<String>,
        #[command(flatten)]
        spawn: SpawnArgs,
    },
    /// Set the name of a space (none: follow the directory again)
    RenameSpace {
        #[command(flatten)]
        pane: PaneArg,
        /// Space id from `pytty list` [default: the space of the pane]
        #[arg(long)]
        space: Option<u64>,
        name: Option<String>,
    },
    /// Split a pane
    Split {
        #[command(flatten)]
        pane: PaneArg,
        /// Where the new pane goes
        #[arg(long, short, value_enum, default_value_t = Side::Right)]
        direction: Side,
        #[command(flatten)]
        spawn: SpawnArgs,
    },
    /// Type text into a pane (stdin when TEXT is omitted)
    SendText {
        #[command(flatten)]
        pane: PaneArg,
        /// Paste it (bracketed) instead of typing it
        #[arg(long)]
        paste: bool,
        text: Option<String>,
    },
    /// Focus a pane and raise its window
    Focus {
        #[command(flatten)]
        pane: PaneArg,
        /// Show this space (id from `pytty list`) with the pane that had the focus there
        #[arg(long)]
        space: Option<u64>,
    },
    /// Set the title of a pane's tab (none: follow the terminal title again)
    SetTitle {
        #[command(flatten)]
        pane: PaneArg,
        title: Option<String>,
    },
    /// Set a pane's dynamic reported title (none: follow the terminal title again)
    SetPaneTitle {
        #[command(flatten)]
        pane: PaneArg,
        title: Option<String>,
    },
    /// Set a pane's badge (none: remove it)
    SetBadge {
        #[command(flatten)]
        pane: PaneArg,
        badge: Option<String>,
    },
    /// Override the command saved for restoring a pane after its process ends (none: clear)
    SetRestoreCommand {
        #[command(flatten)]
        pane: PaneArg,
        /// Only apply the override while this process id is active in the pane
        #[arg(long)]
        pid: Option<u32>,
        /// Clear any restore command override on the pane
        #[arg(long, conflicts_with_all = ["command", "pid"])]
        clear: bool,
        /// Program and arguments to run on restore instead of the detected command (after `--`)
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// Print a pane's text
    GetText {
        #[command(flatten)]
        pane: PaneArg,
        /// Include the scrollback
        #[arg(long)]
        scrollback: bool,
    },
    /// Print config options as JSON (all, or one)
    GetConfig { key: Option<String> },
    /// Set a config option in the file, keeping its comments
    SetConfig {
        key: String,
        /// A TOML value (`14`, `true`, `"text"`, `["a", "b"]`); bare words are text
        #[arg(required_unless_present = "reset")]
        value: Option<String>,
        /// Remove the option, restoring the default
        #[arg(long, conflicts_with = "value")]
        reset: bool,
    },
    /// Run an action by id (e.g. `split:down`, `clear_scrollback`)
    Perform {
        #[command(flatten)]
        pane: PaneArg,
        action: String,
    },
    /// Show or hide the hotkey window (also `pytty --toggle-quick-terminal`, which starts
    /// pytty with it when pytty is not running)
    ToggleHotkeyWindow,
    /// Show a desktop notification
    Notify {
        #[arg(long, default_value = "")]
        title: String,
        body: String,
    },
    /// Report the state of the program in a pane, as OSC 7501 does (for a hook with no
    /// terminal)
    Report {
        /// The state; `clear` removes the report
        #[arg(long, value_enum)]
        state: State,
        /// What a blocked program waits for (only with `--state blocked`)
        #[arg(long, value_enum)]
        kind: Option<Kind>,
        /// The program name in the agents list (1 to 32 letters, digits or `_.+-`)
        #[arg(long)]
        app: Option<String>,
        /// One line: what the program does, waits for or finished
        #[arg(long)]
        msg: Option<String>,
        /// Pane id from `pytty list` [default: PYTTY_PANE, the pane this runs in, but not in
        /// tmux; never the focused pane]
        #[arg(long)]
        pane: Option<u64>,
    },
    /// Print the running pytty's version and protocol
    Status,
    /// Print live runtime diagnostics: memory, CPU, slow operations, stalls and per-pane stats
    #[command(visible_alias = "diag")]
    Diagnostics {
        /// Print JSON
        #[arg(long)]
        json: bool,
        /// Reset counters and in-memory stalls after reporting
        #[arg(long)]
        reset: bool,
        /// Print the persistent stall log directly without querying the running app
        #[arg(long)]
        log: bool,
    },
    /// Check the setup: config, fonts, shell integration, the app, terminfo
    Doctor {
        /// The pytty config file [default: the platform location]
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// Import settings from another terminal into the config file (works without pytty running)
    Import {
        #[command(subcommand)]
        from: ImportFrom,
    },
    /// Live-migrate local persistent sessions between `pytty-ptyd` and `tyttyy`
    Migrate {
        /// Target session backend (`tyttyy` or `ptyd`)
        #[arg(long, value_enum)]
        to: MigrateTo,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum MigrateTo {
    Tyttyy,
    Ptyd,
}

#[derive(Debug, Subcommand)]
enum ImportFrom {
    /// iTerm2 profiles, colours, triggers, hotkey window and more (iTerm2's files are only read)
    Iterm2 {
        /// iTerm2's preferences [default: ~/Library/Preferences/com.googlecode.iterm2.plist]
        #[arg(long)]
        plist: Option<PathBuf>,
        /// Dynamic profiles directory [default: ~/Library/Application Support/iTerm2/DynamicProfiles]
        #[arg(long)]
        dynamic_profiles: Option<PathBuf>,
        /// Print the changes as a diff and write nothing
        #[arg(long)]
        dry_run: bool,
        /// The pytty config file [default: the platform location]
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// Windows Terminal profiles, colour schemes, key bindings and quake window (settings.json is only read)
    WindowsTerminal {
        /// Windows Terminal's settings.json [default: the one used last, packaged or unpackaged]
        #[arg(long)]
        settings: Option<PathBuf>,
        /// Print the changes as a diff and write nothing
        #[arg(long)]
        dry_run: bool,
        /// The pytty config file [default: the platform location]
        #[arg(long)]
        config: Option<PathBuf>,
    },
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Side {
    Right,
    Down,
    Left,
    Up,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum State {
    Blocked,
    Error,
    Done,
    Working,
    Idle,
    Clear,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Kind {
    Permission,
    Question,
    Auth,
}

impl Cli {
    /// The usage rules that clap cannot state.
    fn checked(self) -> Result<Self, clap::Error> {
        if let Cmd::Report {
            state,
            kind: Some(_),
            ..
        } = &self.command
            && *state != State::Blocked
        {
            let mut command = Self::command();
            command.build();
            let report = command
                .find_subcommand_mut("report")
                .expect("report is a subcommand");
            return Err(report.error(
                clap::error::ErrorKind::ArgumentConflict,
                "--kind needs --state blocked",
            ));
        }
        Ok(self)
    }
}

/// Run the CLI when `args` (with the program name first) name a subcommand, `--help` or
/// `--version` of the CLI; `None` means they are not for the CLI (start the app).
pub fn run<I, T>(args: I) -> Option<ExitCode>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let args: Vec<OsString> = args.into_iter().map(Into::into).collect();
    let first = args.get(1)?.to_str()?;
    if first == TOGGLE_ALIAS {
        return toggle_alias();
    }
    let known = Cli::command()
        .get_subcommands()
        .any(|c| c.get_name() == first || c.get_all_aliases().any(|alias| alias == first))
        || ["help", "--help", "-h", "--version", "-V"].contains(&first);
    if !known {
        return None;
    }
    attach_console();
    let cli = match Cli::try_parse_from(&args).and_then(Cli::checked) {
        Ok(cli) => cli,
        Err(err) => {
            let _ = err.print();
            return Some(if err.use_stderr() {
                ExitCode::from(2)
            } else {
                ExitCode::SUCCESS
            });
        }
    };
    Some(match execute(cli.command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("pytty: {err}");
            ExitCode::FAILURE
        }
    })
}

/// `pytty --toggle-quick-terminal`: the long-standing spelling of `toggle-hotkey-window`.
const TOGGLE_ALIAS: &str = "--toggle-quick-terminal";

/// Toggle the hotkey window of the running app; `None` when none runs, so the GUI starts
/// (and shows its hotkey window, as the flag asks).
fn toggle_alias() -> Option<ExitCode> {
    let result = Client::connect().and_then(|mut c| c.call(Command::ToggleHotkeyWindow));
    match result {
        Ok(_) => Some(ExitCode::SUCCESS),
        Err(ClientError::NotRunning { .. }) => None,
        Err(err) => {
            attach_console();
            eprintln!("pytty: {err}");
            Some(ExitCode::FAILURE)
        }
    }
}

/// Release builds of the Windows app have no console; borrow the calling shell's so CLI
/// output shows up there.
fn attach_console() {
    #[cfg(windows)]
    // SAFETY: plain Win32 call; failing (no parent console, or one already) is harmless.
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(
            windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
        );
    }
}

/// Print the CLI's help (for the standalone binary run without a subcommand).
pub fn usage() -> ExitCode {
    let _ = Cli::command().print_help();
    ExitCode::from(2)
}

fn execute(cmd: Cmd) -> Result<(), ClientError> {
    let request = match cmd {
        Cmd::Import { from } => return import(from).map_err(ClientError::Failed),
        Cmd::Doctor { config } => {
            let findings = doctor::run(config);
            print!("{}", doctor::report(&findings));
            let failed = findings
                .iter()
                .filter(|f| f.level == doctor::Level::Fail)
                .count();
            return match failed {
                0 => Ok(()),
                n => Err(ClientError::Failed(format!("{n} problem(s) need fixing"))),
            };
        }
        Cmd::Activity => {
            let value = Client::connect()?.call(Command::Activity)?;
            for line in json_lines(&value)? {
                println!("{line}");
            }
            return Ok(());
        }
        Cmd::List { json } => {
            let value = Client::connect()?.call(Command::List)?;
            if json {
                print_json(&value);
            } else {
                let windows: Vec<WindowInfo> = serde_json::from_value(value)
                    .map_err(|e| ClientError::Protocol(e.to_string()))?;
                print!("{}", tree(&windows));
            }
            return Ok(());
        }
        Cmd::NewWindow(spawn) => Command::NewWindow {
            spawn: spawn_of(spawn)?,
        },
        Cmd::NewTab { pane, space, spawn } => Command::NewTab {
            pane: pane.pane,
            space,
            spawn: spawn_of(spawn)?,
        },
        Cmd::NewSpace { pane, name, spawn } => Command::NewSpace {
            pane: pane.pane,
            name,
            spawn: spawn_of(spawn)?,
        },
        Cmd::RenameSpace { pane, space, name } => Command::RenameSpace {
            pane: pane.pane,
            space,
            name,
        },
        Cmd::Split {
            pane,
            direction,
            spawn,
        } => Command::Split {
            pane: pane.pane,
            direction: match direction {
                Side::Right => SplitDirection::Right,
                Side::Down => SplitDirection::Down,
                Side::Left => SplitDirection::Left,
                Side::Up => SplitDirection::Up,
            },
            spawn: spawn_of(spawn)?,
        },
        Cmd::SendText { pane, paste, text } => {
            let text = match text {
                Some(text) => text,
                None => {
                    let mut text = String::new();
                    std::io::stdin().read_to_string(&mut text)?;
                    text
                }
            };
            Command::SendText {
                pane: pane.pane,
                text,
                paste,
            }
        }
        Cmd::Focus { pane, space } => Command::Focus {
            pane: pane.pane,
            space,
        },
        Cmd::SetTitle { pane, title } => Command::SetTitle {
            pane: pane.pane,
            title,
        },
        Cmd::SetPaneTitle { pane, title } => Command::SetPaneTitle {
            pane: pane.pane,
            title,
        },
        Cmd::SetBadge { pane, badge } => Command::SetBadge {
            pane: pane.pane,
            badge,
        },
        Cmd::SetRestoreCommand {
            pane,
            pid,
            clear,
            command,
        } => {
            if clear || (command.is_empty() && pid.is_none()) {
                Command::SetRestoreCommand {
                    pane: pane.pane,
                    command: None,
                    pid: None,
                }
            } else if command.is_empty() {
                return Err(ClientError::Failed(
                    "set-restore-command with --pid requires `-- <command...>`".into(),
                ));
            } else {
                Command::SetRestoreCommand {
                    pane: pane.pane,
                    command: Some(command),
                    pid,
                }
            }
        }
        Cmd::GetText { pane, scrollback } => {
            let value = Client::connect()?.call(Command::GetText {
                pane: pane.pane,
                scrollback,
            })?;
            let text = value
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default();
            print!("{text}");
            if !text.ends_with('\n') && std::io::stdout().is_terminal() {
                println!();
            }
            return Ok(());
        }
        Cmd::GetConfig { key } => Command::GetConfig { key },
        Cmd::SetConfig { key, value, reset } => Command::SetConfig {
            key,
            value: match (reset, value) {
                (true, _) | (_, None) => Value::Null,
                (false, Some(text)) => toml_literal(&text),
            },
        },
        Cmd::Perform { pane, action } => Command::Perform {
            pane: pane.pane,
            action,
        },
        Cmd::ToggleHotkeyWindow => Command::ToggleHotkeyWindow,
        Cmd::Notify { title, body } => Command::Notify { title, body },
        Cmd::Report {
            state,
            kind,
            app,
            msg,
            pane,
        } => Command::Report {
            pane: report_pane(pane)?,
            state: match state {
                State::Blocked => ReportState::Blocked,
                State::Error => ReportState::Error,
                State::Done => ReportState::Done,
                State::Working => ReportState::Working,
                State::Idle => ReportState::Idle,
                State::Clear => ReportState::Clear,
            },
            kind: kind.map(|kind| match kind {
                Kind::Permission => ReportKind::Permission,
                Kind::Question => ReportKind::Question,
                Kind::Auth => ReportKind::Auth,
            }),
            app,
            msg,
        },
        Cmd::Status => Command::Hello,
        Cmd::Migrate { to } => Command::Migrate {
            target: match to {
                MigrateTo::Tyttyy => MigrateTarget::Tyttyy,
                MigrateTo::Ptyd => MigrateTarget::Ptyd,
            },
        },
        Cmd::Diagnostics { json, reset, log } => {
            return run_diagnostics(json, reset, log);
        }
    };
    let mut client = Client::connect()?;
    if needs_spaces(&request) && !knows_spaces(&client.call(Command::Hello)?) {
        return Err(ClientError::Failed(
            "the pytty that runs is an older build and has no spaces: relaunch pytty".into(),
        ));
    }
    let value = client.call(request)?;
    if !value.is_null() {
        print_json(&value);
    }
    Ok(())
}

/// The pane of `pytty report`: `--pane`, else `PYTTY_PANE`, never the focused pane. In tmux,
/// `PYTTY_PANE` is the pane where the tmux server started, which can be another pane.
fn report_pane(option: Option<u64>) -> Result<u64, ClientError> {
    let no_pane = |why: &str| ClientError::Failed(format!("no pane: {why} (use --pane)"));
    if let Some(pane) = option {
        return Ok(pane);
    }
    let Some(env) = std::env::var_os(PANE_ENV).filter(|env| !env.is_empty()) else {
        return Err(no_pane("PYTTY_PANE is not set"));
    };
    if std::env::var_os("TMUX").is_some() {
        return Err(no_pane("in tmux, PYTTY_PANE can name another pane"));
    }
    env.to_str()
        .and_then(|env| env.parse().ok())
        .ok_or_else(|| no_pane("PYTTY_PANE is not a pane id"))
}

/// Whether `request` is for an app that knows spaces. An older app ignores a `space`
/// field: `focus` would then focus another pane.
fn needs_spaces(request: &Command) -> bool {
    matches!(
        request,
        Command::NewSpace { .. }
            | Command::RenameSpace { .. }
            | Command::NewTab { space: Some(_), .. }
            | Command::Focus { space: Some(_), .. }
    )
}

/// Whether the answer of `hello` says that the app knows spaces.
fn knows_spaces(hello: &Value) -> bool {
    let capabilities = hello.get("capabilities").and_then(Value::as_array);
    capabilities.is_some_and(|all| all.iter().any(|name| name == SPACES_CAPABILITY))
}

fn import(from: ImportFrom) -> Result<(), String> {
    use pytty_core::import::{iterm2, windows_terminal};
    let config_path = |config: Option<PathBuf>| {
        config
            .or_else(pytty_core::Config::default_path)
            .ok_or("no config file location; pass --config")
    };
    let (plan, dry_run) = match from {
        ImportFrom::Iterm2 {
            plist,
            dynamic_profiles,
            dry_run,
            config,
        } => {
            let detected = iterm2::Sources::detect();
            let sources = iterm2::Sources {
                plist: plist.or(detected.plist),
                dynamic_profiles: dynamic_profiles.or(detected.dynamic_profiles),
            };
            (iterm2::plan(&sources, &config_path(config)?), dry_run)
        }
        ImportFrom::WindowsTerminal {
            settings,
            dry_run,
            config,
        } => {
            let sources = windows_terminal::Sources {
                settings: settings.or_else(|| windows_terminal::Sources::detect().settings),
            };
            (
                windows_terminal::plan(&sources, &config_path(config)?),
                dry_run,
            )
        }
    };
    let plan = plan.map_err(|e| e.to_string())?;
    if dry_run {
        print!("{}", plan.diff());
    } else {
        plan.apply().map_err(|e| e.to_string())?;
        println!(
            "Imported {} profiles ({}), {} triggers, {} link rules and {} key bindings into {}.",
            plan.profiles.len(),
            plan.profiles.join(", "),
            plan.triggers,
            plan.link_rules,
            plan.keybindings,
            plan.config_path.display()
        );
    }
    println!();
    print!("{}", plan.skipped_table());
    Ok(())
}

fn spawn_of(args: SpawnArgs) -> Result<Spawn, ClientError> {
    let cwd = match args.cwd {
        // The app runs elsewhere: make relative directories absolute here.
        Some(dir) => Some(std::path::absolute(&dir)?.to_string_lossy().into_owned()),
        None => None,
    };
    let mut env = std::collections::BTreeMap::new();
    for entry in args.env {
        let Some((key, value)) = entry.split_once('=') else {
            return Err(ClientError::Failed(format!(
                "invalid --env {entry:?}: expected KEY=VALUE"
            )));
        };
        if key.is_empty() {
            return Err(ClientError::Failed(format!(
                "invalid --env {entry:?}: empty variable name"
            )));
        }
        env.insert(key.to_owned(), value.to_owned());
    }
    Ok(Spawn {
        cwd,
        command: (!args.command.is_empty()).then_some(args.command),
        profile: args.profile,
        env,
        env_remove: args.unset,
        host: args.host,
        session: args.session,
        viewer: args.viewer,
    })
}

/// A TOML literal as JSON; anything that does not parse is text (`dracula`).
fn toml_literal(text: &str) -> Value {
    let trimmed = text.trim();
    if let Ok(b) = trimmed.parse::<bool>() {
        return Value::Bool(b);
    }
    if let Ok(i) = trimmed.parse::<i64>() {
        return Value::from(i);
    }
    if let Ok(f) = trimmed.parse::<f64>()
        && f.is_finite()
    {
        return Value::from(f);
    }
    if trimmed.starts_with('[') || trimmed.starts_with('"') {
        // TOML strings and string arrays are valid JSON for the common cases.
        if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
            return value;
        }
    }
    Value::String(text.to_owned())
}

/// A list result as JSON lines: one compact line for each element.
fn json_lines(value: &Value) -> Result<Vec<String>, ClientError> {
    let items = value
        .as_array()
        .ok_or_else(|| ClientError::Protocol(format!("expected a list, got {value}")))?;
    Ok(items.iter().map(Value::to_string).collect())
}

fn print_json(value: &Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_default()
    );
}

/// The text of `pytty list`: windows, tabs and panes. A window with two or more spaces
/// shows its spaces, each with its tabs.
fn tree(windows: &[WindowInfo]) -> String {
    let mut out = String::new();
    let mark = |on: bool, text: &'static str| if on { text } else { "" };
    let tab_lines = |out: &mut String, tab: &TabInfo, active: bool, indent: &str| {
        let active = mark(active, " (active)");
        out.push_str(&format!("{indent}tab {}{active}: {}\n", tab.id, tab.title));
        for pane in &tab.panes {
            out.push_str(&format!("{indent}  pane {}\n", describe(pane)));
        }
    };
    for window in windows {
        let focused = mark(window.focused, " (focused)");
        out.push_str(&format!("window {}{focused}\n", window.id));
        if window.spaces.len() < 2 {
            for tab in &window.tabs {
                tab_lines(&mut out, tab, tab.active, "  ");
            }
            continue;
        }
        for space in &window.spaces {
            let active = mark(space.active, " (active)");
            let machine = space.machine.as_ref();
            let machine = machine.map_or(String::new(), |machine| format!("{machine}: "));
            out.push_str(&format!(
                "  space {}{active}: {machine}{}\n",
                space.id, space.name
            ));
            let tabs = window.tabs.iter();
            for tab in tabs.filter(|tab| tab.space == Some(space.id)) {
                tab_lines(&mut out, tab, tab.active_in_space, "    ");
            }
        }
    }
    out
}

fn describe(pane: &PaneInfo) -> String {
    let mut out = format!(
        "{}{}: {} [{}x{}, pid {}]",
        pane.id,
        if pane.focused { "*" } else { "" },
        pane.title,
        pane.columns,
        pane.rows,
        pane.pid
    );
    if let Some(cwd) = &pane.cwd {
        out.push_str(&format!(" {cwd}"));
    }
    if let Some(profile) = &pane.profile {
        out.push_str(&format!(" profile={profile}"));
    }
    if pane.pinned {
        out.push_str(" pinned");
    }
    out
}

fn run_diagnostics(json: bool, reset: bool, log_only: bool) -> Result<(), ClientError> {
    if log_only {
        print_stall_log();
        return Ok(());
    }
    let value = match Client::connect().and_then(|mut c| c.call(Command::Diagnostics { reset })) {
        Ok(value) => value,
        Err(err) => {
            if let Some(recent) = pytty_core::diagnostics::read_recent_log(40)
                && !recent.is_empty()
            {
                eprintln!("pytty: {err}");
                if let Some(path) = pytty_core::diagnostics::log_path() {
                    eprintln!("Recent stalls from {}:", path.display());
                }
                eprintln!("{recent}");
            }
            return Err(err);
        }
    };
    if json {
        print_json(&value);
        return Ok(());
    }
    let snapshot: pytty_core::DiagnosticsSnapshot =
        serde_json::from_value(value).map_err(|e| ClientError::Protocol(e.to_string()))?;
    print_diagnostics(&snapshot);
    Ok(())
}

fn print_stall_log() {
    let Some(path) = pytty_core::diagnostics::log_path() else {
        println!("no state directory available");
        return;
    };
    match pytty_core::diagnostics::read_recent_log(100) {
        Some(text) if !text.is_empty() => {
            println!("# {}", path.display());
            println!("{text}");
        }
        _ => println!("no stalls logged in {}", path.display()),
    }
}

fn print_diagnostics(d: &pytty_core::DiagnosticsSnapshot) {
    let p = &d.process;
    let uptime_s = d.uptime_ms as f64 / 1000.0;
    println!(
        "process: pid={} uptime={:.1}s windows={} tabs={} panes={}",
        p.pid, uptime_s, d.window_count, d.tab_count, d.pane_count
    );
    let mut proc_line = Vec::new();
    if let Some(rss) = p.rss_bytes {
        proc_line.push(format!("rss={}", format_bytes(rss)));
    }
    if let Some(vm) = p.vm_bytes {
        proc_line.push(format!("vm={}", format_bytes(vm)));
    }
    if let Some(threads) = p.threads {
        proc_line.push(format!("threads={threads}"));
    }
    if let (Some(u), Some(s)) = (p.cpu_user_secs, p.cpu_sys_secs) {
        let pct = if uptime_s > 0.0 {
            (u + s) / uptime_s * 100.0
        } else {
            0.0
        };
        proc_line.push(format!(
            "cpu={:.1}s (user={u:.1}s sys={s:.1}s avg={pct:.1}%)",
            u + s
        ));
    }
    if let (Some(v), Some(nv)) = (p.voluntary_ctx_switches, p.involuntary_ctx_switches) {
        proc_line.push(format!("ctx={v}/{nv}"));
    }
    if !proc_line.is_empty() {
        println!("  {}", proc_line.join("  "));
    }
    if let Some(phase) = &d.active_ui_phase {
        println!(
            "  active_ui_phase: {} pane={:?} elapsed={}ms",
            phase.op, phase.pane, phase.elapsed_ms
        );
    }

    let used_ops: Vec<_> = d.ops.iter().filter(|o| o.count > 0).collect();
    if !used_ops.is_empty() {
        println!("\noperations:");
        println!(
            "  {:<24} {:>8} {:>8} {:>8} {:>7} {:>7} {:>7} {:>10}",
            "op", "count", "avg_ms", "max_ms", ">=16ms", ">=50ms", ">=200ms", "total_ms"
        );
        for op in used_ops {
            println!(
                "  {:<24} {:>8} {:>8.2} {:>8.2} {:>7} {:>7} {:>7} {:>10.1}",
                op.name,
                op.count,
                op.avg_ms,
                op.max_ms,
                op.over_16ms,
                op.over_50ms,
                op.over_200ms,
                op.total_ms,
            );
        }
    }

    if !d.panes.is_empty() {
        println!("\npanes:");
        println!(
            "  {:>4} {:<9} {:>7} {:>6} {:>5} {:>8} {:>7} {:>7} {:>11} {:>11} {:>8} {:<4} title",
            "id",
            "grid",
            "rows",
            "runs",
            "marks",
            "output",
            "wakes",
            "frames",
            "frame(a/m)",
            "gpu(a/m)",
            "gpu_mem",
            "mode",
        );
        for pane in &d.panes {
            let mode = if pane.dmabuf { "dma" } else { "cpu" };
            let grid = format!("{}x{}", pane.cols, pane.rows);
            let frame_s = format!("{:.1}/{:.1}", pane.avg_frame_ms, pane.max_frame_ms);
            let gpu_s = format!("{:.1}/{:.1}", pane.avg_gpu_ms, pane.max_gpu_ms);
            println!(
                "  {:>4} {:<9} {:>7} {:>6} {:>5} {:>8} {:>7} {:>7} {:>11} {:>11} {:>8} {:<4} {}",
                pane.id,
                grid,
                pane.total_rows,
                pane.line_times_runs,
                pane.prompt_marks,
                format_bytes(pane.output_bytes),
                pane.wakeups,
                pane.frames,
                frame_s,
                gpu_s,
                format_bytes(pane.gpu_bytes),
                mode,
                pane.title,
            );
        }
    }

    if !d.recent_stalls.is_empty() {
        println!(
            "\nrecent stalls (>= {}ms):",
            pytty_core::diagnostics::STALL_THRESHOLD_MS
        );
        for s in &d.recent_stalls {
            let pane = s.pane.map_or_else(String::new, |id| format!(" pane={id}"));
            let detail = if s.detail.is_empty() {
                String::new()
            } else {
                format!(" {}", s.detail)
            };
            println!(
                "  +{:.1}s  {}  {}ms{}{}",
                s.uptime_ms as f64 / 1000.0,
                s.op,
                s.duration_ms,
                pane,
                detail
            );
        }
    } else {
        println!("\nrecent stalls: none");
    }

    if let Some(path) = &d.log_path {
        println!("\nstall log: {path}");
    }
}

fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.1}GiB", b / GIB)
    } else if b >= MIB {
        format!("{:.1}MiB", b / MIB)
    } else if b >= KIB {
        format!("{:.1}KiB", b / KIB)
    } else {
        format!("{bytes}B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_subcommands_help_and_version_are_for_the_cli() {
        assert!(run(["pytty"]).is_none());
        for arg in ["-e", "-q", "--cwd", "--gapplication-service", "/tmp", "x:y"] {
            assert!(run(["pytty", arg]).is_none(), "{arg} is for the app");
        }
        assert_eq!(run(["pytty", "list", "--bogus"]), Some(ExitCode::from(2)));
        for arg in ["help", "--help", "-h", "--version", "-V"] {
            assert_eq!(run(["pytty", arg]), Some(ExitCode::SUCCESS), "{arg}");
        }
    }

    #[test]
    fn parses_commands() {
        let cli = Cli::try_parse_from([
            "pytty", "split", "-d", "down", "--cwd", "/tmp", "--", "htop", "-d", "5",
        ])
        .unwrap();
        let Cmd::Split {
            direction, spawn, ..
        } = cli.command
        else {
            panic!()
        };
        assert!(matches!(direction, Side::Down));
        assert_eq!(spawn.command, ["htop", "-d", "5"]);
        let cli = Cli::try_parse_from(["pytty", "activity"]).unwrap();
        assert!(matches!(cli.command, Cmd::Activity));
        let cli = Cli::try_parse_from(["pytty", "set-pane-title", "--pane", "5", "Session name"])
            .unwrap();
        assert!(matches!(
            cli.command,
            Cmd::SetPaneTitle {
                pane: PaneArg { pane: Some(5) },
                title: Some(ref t),
            } if t == "Session name"
        ));
        let cli = Cli::try_parse_from(["pytty", "set-pane-title"]).unwrap();
        assert!(matches!(cli.command, Cmd::SetPaneTitle { title: None, .. }));
        Cli::command().debug_assert();
    }

    #[test]
    fn parses_the_space_commands() {
        let cli = Cli::try_parse_from([
            "pytty",
            "new-space",
            "--name",
            "logs",
            "--cwd",
            "/tmp",
            "--",
            "tail",
            "-f",
            "x",
        ]);
        let Cmd::NewSpace { name, spawn, .. } = cli.unwrap().command else {
            panic!()
        };
        assert_eq!(name.as_deref(), Some("logs"));
        assert_eq!(spawn.cwd, Some(PathBuf::from("/tmp")));
        assert_eq!(spawn.command, ["tail", "-f", "x"]);

        let cli = Cli::try_parse_from(["pytty", "rename-space", "--space", "7", "build"]);
        let Cmd::RenameSpace { space, name, .. } = cli.unwrap().command else {
            panic!()
        };
        assert_eq!((space, name.as_deref()), (Some(7), Some("build")));
        let cli = Cli::try_parse_from(["pytty", "rename-space"]);
        assert!(matches!(
            cli.unwrap().command,
            Cmd::RenameSpace { name: None, .. }
        ));

        let cli = Cli::try_parse_from(["pytty", "focus", "--space", "7"]);
        assert!(matches!(
            cli.unwrap().command,
            Cmd::Focus { space: Some(7), .. }
        ));
        let cli = Cli::try_parse_from(["pytty", "new-tab", "--space", "7"]);
        assert!(matches!(
            cli.unwrap().command,
            Cmd::NewTab { space: Some(7), .. }
        ));
    }

    /// An app from before the spaces ignores a `space` field, so the CLI asks first.
    #[test]
    fn the_space_requests_need_an_app_that_knows_spaces() {
        let spawn = Spawn::default;
        let with_space = [
            Command::NewSpace {
                pane: None,
                name: None,
                spawn: spawn(),
            },
            Command::RenameSpace {
                pane: None,
                space: None,
                name: None,
            },
            Command::NewTab {
                pane: None,
                space: Some(7),
                spawn: spawn(),
            },
            Command::Focus {
                pane: None,
                space: Some(7),
            },
        ];
        for request in &with_space {
            assert!(needs_spaces(request), "{request:?}");
        }
        let without = [
            Command::NewTab {
                pane: Some(3),
                space: None,
                spawn: spawn(),
            },
            Command::Focus {
                pane: Some(3),
                space: None,
            },
            Command::List,
        ];
        for request in &without {
            assert!(!needs_spaces(request), "{request:?}");
        }

        let old = serde_json::json!({"version": "0.1.0", "protocol": 1, "pid": 7});
        assert!(!knows_spaces(&old));
        let new = serde_json::json!({"protocol": 1, "capabilities": ["spaces"]});
        assert!(knows_spaces(&new));
        let other = serde_json::json!({"protocol": 1, "capabilities": ["agents"]});
        assert!(!knows_spaces(&other));
    }

    #[test]
    fn parses_a_report() {
        let cli = Cli::try_parse_from([
            "pytty",
            "report",
            "--state",
            "blocked",
            "--kind",
            "permission",
            "--app",
            "codex",
            "--msg",
            "approve Bash: ls",
            "--pane",
            "3",
        ])
        .unwrap();
        let Cmd::Report {
            state,
            kind,
            app,
            msg,
            pane,
        } = cli.command
        else {
            panic!()
        };
        assert!(matches!(state, State::Blocked));
        assert!(matches!(kind, Some(Kind::Permission)));
        assert_eq!(app.as_deref(), Some("codex"));
        assert_eq!(msg.as_deref(), Some("approve Bash: ls"));
        assert_eq!(pane, Some(3));
        let usage = |args: &[&str]| {
            let args = ["pytty", "report", "--pane", "3"].iter().chain(args);
            Cli::try_parse_from(args).and_then(Cli::checked).is_err()
        };
        assert!(!usage(&["--state", "clear"]));
        assert!(usage(&[]), "no state");
        assert!(usage(&["--state", "busy"]));
        assert!(
            usage(&["--state", "done", "--kind", "auth"]),
            "kind needs blocked"
        );
        let args = ["pytty", "report", "--state", "done", "--kind", "auth"];
        let error = Cli::try_parse_from(args)
            .and_then(Cli::checked)
            .unwrap_err();
        assert!(
            error.to_string().contains("Usage: pytty report "),
            "{error}"
        );
    }

    #[test]
    fn the_list_shows_the_spaces_of_a_window_that_has_two() {
        let pane = |id: u64, focused: bool| {
            serde_json::json!({
                "id": id, "title": "sh", "focused": focused, "pid": 10 + id,
                "columns": 80, "rows": 24,
            })
        };
        let tab = |id: u64, space: u64, active: bool, active_in_space: bool| {
            serde_json::json!({
                "id": id, "title": format!("tab{id}"), "active": active, "space": space,
                "active_in_space": active_in_space, "panes": [pane(id + 10, true)],
            })
        };
        let list = serde_json::json!([
            {
                "id": 1, "focused": true,
                "spaces": [
                    {"id": 5, "name": "pytty", "number": 1, "active": false},
                    {"id": 6, "name": "logs", "number": 2, "active": true},
                ],
                "tabs": [tab(2, 5, false, true), tab(3, 6, false, false), tab(4, 6, true, true)],
            },
            {
                "id": 7, "focused": false,
                "spaces": [{"id": 8, "name": "~", "number": 1, "active": true}],
                "tabs": [tab(9, 8, true, true)],
            },
            // An app from before the spaces.
            {"id": 20, "focused": false, "tabs": [
                {"id": 21, "title": "old", "active": true, "panes": [pane(22, true)]},
            ]},
        ]);
        let windows: Vec<WindowInfo> = serde_json::from_value(list).unwrap();
        let expected = "\
window 1 (focused)
  space 5: pytty
    tab 2 (active): tab2
      pane 12*: sh [80x24, pid 22]
  space 6 (active): logs
    tab 3: tab3
      pane 13*: sh [80x24, pid 23]
    tab 4 (active): tab4
      pane 14*: sh [80x24, pid 24]
window 7
  tab 9 (active): tab9
    pane 19*: sh [80x24, pid 29]
window 20
  tab 21 (active): old
    pane 22*: sh [80x24, pid 32]
";
        assert_eq!(tree(&windows), expected);
    }

    #[test]
    fn prints_a_list_as_json_lines() {
        let list = serde_json::json!([
            {"pane": 3, "group": "blocked", "title": "Deploy"},
            {"pane": 5, "group": "working", "title": "Build \"x\""},
        ]);
        assert_eq!(
            json_lines(&list).unwrap(),
            [
                r#"{"group":"blocked","pane":3,"title":"Deploy"}"#,
                r#"{"group":"working","pane":5,"title":"Build \"x\""}"#,
            ]
        );
        assert!(json_lines(&serde_json::json!([])).unwrap().is_empty());
        assert!(json_lines(&Value::Null).is_err());
    }

    #[test]
    fn set_config_values() {
        assert_eq!(toml_literal("14"), Value::from(14));
        assert_eq!(toml_literal("1.5"), Value::from(1.5));
        assert_eq!(toml_literal("true"), Value::Bool(true));
        assert_eq!(toml_literal("dracula"), Value::from("dracula"));
        assert_eq!(toml_literal("\"a b\""), Value::from("a b"));
        assert_eq!(
            toml_literal("[\"a\", \"b\"]"),
            serde_json::json!(["a", "b"])
        );
    }
}
