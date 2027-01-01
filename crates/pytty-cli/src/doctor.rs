//! `pytty doctor`: check the setup and print one line per finding, with what to do about
//! each problem.

use std::path::{Path, PathBuf};

use pytty_core::config::ConfigFile;
use pytty_core::{Config, Platform};
use pytty_ipc::protocol::{Command, WindowInfo};
use pytty_ipc::{Client, PANE_ENV};
use pytty_text::{FontStyle, Fonts, RunCell};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Level {
    Ok,
    Note,
    Warn,
    Fail,
}

pub(crate) struct Finding {
    pub level: Level,
    pub topic: &'static str,
    pub text: String,
}

fn finding(level: Level, topic: &'static str, text: impl Into<String>) -> Finding {
    Finding {
        level,
        topic,
        text: text.into(),
    }
}

/// Run every check. `config_path` overrides the config location.
pub(crate) fn run(config_path: Option<PathBuf>) -> Vec<Finding> {
    let mut out = Vec::new();
    let config = check_config(config_path, &mut out);
    check_font(&config, &mut out);
    check_ipc_and_shell(&mut out);
    check_daemon(&mut out);
    check_terminfo(&mut out);
    check_gpu(&mut out);
    out
}

fn check_gpu(out: &mut Vec<Finding>) {
    match pytty_render::adapter_info() {
        Ok(adapter) if adapter.software => out.push(finding(
            Level::Warn,
            "gpu",
            format!("{adapter}: rendering runs on the CPU and will be slow; install or update the GPU driver (Vulkan on Linux)"),
        )),
        Ok(adapter) => out.push(finding(Level::Ok, "gpu", adapter.to_string())),
        Err(err) => out.push(finding(
            Level::Fail,
            "gpu",
            format!("no usable GPU adapter ({err}): install a GPU driver (Mesa or the vendor's; Vulkan on Linux, Direct3D 12 on Windows)"),
        )),
    }
}

/// The findings as lines: `ok   config  ...`.
pub(crate) fn report(findings: &[Finding]) -> String {
    findings
        .iter()
        .map(|f| {
            let level = match f.level {
                Level::Ok => "ok",
                Level::Note => "note",
                Level::Warn => "warn",
                Level::Fail => "FAIL",
            };
            format!("{level:<5}{:<7}{}\n", f.topic, f.text)
        })
        .collect()
}

fn check_config(path: Option<PathBuf>, out: &mut Vec<Finding>) -> Config {
    let Some(path) = path.or_else(Config::default_path) else {
        out.push(finding(
            Level::Fail,
            "config",
            "no home directory: set PYTTY_CONFIG to a config file",
        ));
        return Config::default();
    };
    if !path.exists() {
        out.push(finding(
            Level::Ok,
            "config",
            format!("{} does not exist yet: the defaults apply (Open Configuration writes a commented one)", path.display()),
        ));
        return Config::default();
    }
    match ConfigFile::new(path.clone()).load() {
        Ok(config) => {
            let problems = config.diagnostics(Platform::current());
            if problems.is_empty() {
                out.push(finding(
                    Level::Ok,
                    "config",
                    format!("{} loads without problems", path.display()),
                ));
            }
            for problem in problems {
                // A skipped entry says what pytty does in its own words.
                let text = if config.load_problems().contains(&problem) {
                    problem.to_string()
                } else {
                    format!("{problem} (this entry is ignored; fix it in the file)")
                };
                out.push(finding(Level::Warn, "config", text));
            }
            config
        }
        Err(err) => {
            out.push(finding(
                Level::Fail,
                "config",
                format!(
                    "{} (pytty cannot read the file: it starts with the defaults, and a running pytty keeps its settings, until this is fixed)",
                    err.diagnostic()
                ),
            ));
            Config::default()
        }
    }
}

/// Characters a terminal commonly needs, and where they come from when missing.
const SAMPLES: &[(&str, &str, &str)] = &[
    (
        "M",
        "Latin text",
        "install the font or change `font.family`",
    ),
    (
        "\u{2500}",
        "box drawing",
        "turn on `font.builtin_box_drawing` or use a font with box drawing",
    ),
    (
        "\u{e0b0}",
        "powerline symbols",
        "turn on `font.builtin_box_drawing`",
    ),
    (
        "\u{f121}",
        "Nerd Font icons",
        "pytty ships Symbols Nerd Font; check `font.fallback`",
    ),
    (
        "\u{1f600}",
        "emoji",
        "install an emoji font (Noto Color Emoji on Linux)",
    ),
    (
        "\u{6f22}",
        "CJK text",
        "install a CJK font (Noto Sans CJK) or add one to `font.fallback`",
    ),
];

fn check_font(config: &Config, out: &mut Vec<Finding>) {
    let font_config = config.font_config(config.font.size);
    let mut fonts = match Fonts::new(&font_config, 1.0) {
        Ok(fonts) => fonts,
        Err(err) => {
            out.push(finding(
                Level::Fail,
                "font",
                format!("cannot load fonts: {err}"),
            ));
            return;
        }
    };
    let regular = fonts.face_for("M", FontStyle::Regular);
    let family = fonts
        .face_family(regular)
        // System fonts can have hidden names (".SF NS Mono").
        .map(|f| f.trim_start_matches('.').to_owned())
        .unwrap_or_else(|| "(unnamed)".into());
    match config.font.family.as_deref() {
        Some(wanted) if !wanted.eq_ignore_ascii_case(&family) => out.push(finding(
            Level::Fail,
            "font",
            format!("font.family \"{wanted}\" is not installed; pytty uses {family}. Install it or change font.family"),
        )),
        _ => out.push(finding(Level::Ok, "font", format!("{family} {} pt", config.font.size))),
    }
    let mut missing = Vec::new();
    for (text, what, fix) in SAMPLES {
        let c = text.chars().next().unwrap_or(' ');
        if fonts.sprite_for_char(c).is_some() {
            continue;
        }
        let wide = matches!(*what, "emoji" | "CJK text");
        let face = fonts.face_for(text, FontStyle::Regular);
        let glyphs = fonts.shape(face, &[RunCell { text, wide }]);
        if glyphs.iter().all(|g| g.glyph == 0) {
            missing.push(finding(
                Level::Warn,
                "font",
                format!("no installed font has {what} ({text}): {fix}"),
            ));
        }
    }
    out.extend(missing);
}

fn check_ipc_and_shell(out: &mut Vec<Finding>) {
    let socket = pytty_ipc::socket_path();
    let windows = match Client::connect().and_then(|mut c| {
        let hello = c.call(Command::Hello)?;
        let list = c.call(Command::List)?;
        Ok((hello, list))
    }) {
        Ok((hello, list)) => {
            out.push(finding(
                Level::Ok,
                "app",
                format!(
                    "pytty {} answers at {} (protocol {})",
                    hello["version"].as_str().unwrap_or("?"),
                    socket
                        .as_deref()
                        .map(Path::display)
                        .map(|d| d.to_string())
                        .unwrap_or_default(),
                    hello["protocol"]
                ),
            ));
            serde_json::from_value::<Vec<WindowInfo>>(list).ok()
        }
        Err(err) => {
            out.push(finding(
                Level::Note,
                "app",
                format!("{err}: scripting needs the app running"),
            ));
            None
        }
    };

    let Some(pane) = std::env::var(PANE_ENV)
        .ok()
        .and_then(|p| p.parse::<u64>().ok())
    else {
        out.push(finding(
            Level::Note,
            "shell",
            "not running in a pytty pane: run `pytty doctor` there to check shell integration",
        ));
        return;
    };
    let shell = std::env::var("SHELL").unwrap_or_default();
    let loaded = std::env::var("PYTTY_SHELL_INTEGRATION").ok();
    let marks = windows.as_ref().and_then(|windows| {
        windows
            .iter()
            .flat_map(|w| &w.tabs)
            .flat_map(|t| &t.panes)
            .find(|p| p.id == pane)
            .map(|p| p.prompt_marks)
    });
    match (loaded, marks) {
        (Some(shell), Some(true)) | (Some(shell), None) => {
            out.push(finding(Level::Ok, "shell", format!("{shell} integration is active in this pane")));
        }
        (Some(shell), Some(false)) => out.push(finding(
            Level::Warn,
            "shell",
            format!("{shell} integration is loaded but no prompt was reported yet: press Enter once; if it stays, something in your shell config overrides the prompt hooks"),
        )),
        (None, Some(true)) => out.push(finding(Level::Ok, "shell", "the shell reports prompts (its own integration)")),
        (None, _) => {
            let hint = if cfg!(target_os = "macos") && shell == "/bin/bash" {
                "macOS's bash 3.2 is too old: use zsh or a newer bash (Homebrew)".to_owned()
            } else if Config::default_path().and_then(|p| Config::load(&p).ok()).is_some_and(|c| !c.shell_integration.enabled) {
                "it is turned off: set shell_integration.enabled = true".to_owned()
            } else {
                format!("{shell} is not one pytty integrates (zsh, bash 4.4+, fish, nushell, PowerShell), or this is a nested shell: see docs/user-guide.md")
            };
            out.push(finding(Level::Warn, "shell", format!("shell integration is not active: {hint}")));
        }
    }
}

#[cfg(unix)]
const EXPECTED_TYTTYY_PROTOCOL: (u16, u16) = (
    pytty_pty::tyttyy::PROTOCOL_MAJOR,
    pytty_pty::tyttyy::PROTOCOL_MINOR,
);
#[cfg(not(unix))]
const EXPECTED_TYTTYY_PROTOCOL: (u16, u16) = (1, 0);

#[derive(Clone, Debug, PartialEq, Eq)]
struct TyttyyVersion {
    version: String,
    protocol: Option<(u16, u16)>,
}

fn parse_tyttyy_version(output: &str) -> Option<TyttyyVersion> {
    let line = output.lines().find(|l| !l.trim().is_empty())?.trim();
    let rest = line.strip_prefix("tyttyy ")?.trim();
    if let Some((ver, proto_part)) = rest.split_once(" (protocol ") {
        let proto_str = proto_part.strip_suffix(')')?;
        let (maj, min) = proto_str.split_once('.')?;
        let protocol = Some((maj.parse().ok()?, min.parse().ok()?));
        return Some(TyttyyVersion {
            version: ver.trim().to_owned(),
            protocol,
        });
    }
    let version = rest.split_whitespace().next()?;
    Some(TyttyyVersion {
        version: version.to_owned(),
        protocol: None,
    })
}

fn probe_tyttyy_version(bin: Option<&Path>, in_flatpak: bool) -> Option<TyttyyVersion> {
    let out = if in_flatpak {
        if let Some(path) = bin {
            std::process::Command::new("flatpak-spawn")
                .arg("--host")
                .arg(path)
                .arg("--version")
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .output()
                .ok()?
        } else {
            std::process::Command::new("flatpak-spawn")
                .args([
                    "--host",
                    "/bin/sh",
                    "-c",
                    "export PATH=\"$HOME/.local/bin:/usr/local/bin:$PATH\"; exec tyttyy --version",
                ])
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .output()
                .ok()?
        }
    } else {
        let path = bin?;
        std::process::Command::new(path)
            .arg("--version")
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?
    };
    if !out.status.success() {
        return None;
    }
    parse_tyttyy_version(&String::from_utf8_lossy(&out.stdout))
}

/// The `tyttyy` backend (primary) and fallback `pytty-ptyd` daemon (macOS and Linux).
fn check_daemon(out: &mut Vec<Finding>) {
    if cfg!(windows) {
        return;
    }
    let in_flatpak = pytty_pty::in_flatpak_sandbox();
    let bin = pytty_core::Workspace::find_tyttyy();
    let version = probe_tyttyy_version(bin.as_deref(), in_flatpak);
    out.push(tyttyy_finding(
        bin,
        in_flatpak,
        version.as_ref(),
        EXPECTED_TYTTYY_PROTOCOL,
    ));
    let Some(dir) = pytty_core::default_state_dir() else {
        return;
    };
    match pytty_pty::Daemon::connect_running(&dir) {
        Ok(Some(daemon)) => {
            let pid = daemon.pid();
            out.push(daemon_finding(
                pid,
                daemon.protocol(),
                daemon.can_upgrade(),
                daemon_exe(pid),
            ));
        }
        Ok(None) => {}
        Err(err) => out.push(finding(
            Level::Warn,
            "daemon",
            format!("the pty daemon of {} does not answer: {err}", dir.display()),
        )),
    }
}

fn tyttyy_finding(
    bin: Option<PathBuf>,
    in_flatpak: bool,
    version: Option<&TyttyyVersion>,
    (exp_major, exp_minor): (u16, u16),
) -> Finding {
    let where_found = match &bin {
        Some(path) => path.display().to_string(),
        None if in_flatpak => "host tyttyy (via flatpak-spawn --host)".to_owned(),
        None => {
            return finding(
                Level::Note,
                "tyttyy",
                "not found: falling back to bundled pytty-ptyd when available",
            );
        }
    };
    let Some(info) = version else {
        return if bin.is_some() {
            finding(
                Level::Ok,
                "tyttyy",
                format!("{where_found} (version unknown)"),
            )
        } else {
            finding(
                Level::Note,
                "tyttyy",
                "uses host tyttyy via flatpak-spawn --host when installed, else bundled pytty-ptyd",
            )
        };
    };
    match info.protocol {
        Some((major, minor)) if major != exp_major => finding(
            Level::Warn,
            "tyttyy",
            format!(
                "{where_found}, version {} (protocol {major}.{minor}): incompatible with this pytty (expects {exp_major}.x); falling back to pytty-ptyd",
                info.version
            ),
        ),
        Some((major, minor)) if minor < exp_minor => finding(
            Level::Note,
            "tyttyy",
            format!(
                "{where_found}, version {} (protocol {major}.{minor}): compatible, but older than this pytty's {exp_major}.{exp_minor}; upgrade tyttyy for newer features",
                info.version
            ),
        ),
        Some((major, minor)) => finding(
            Level::Ok,
            "tyttyy",
            format!(
                "{where_found}, version {} (protocol {major}.{minor})",
                info.version
            ),
        ),
        None => finding(
            Level::Note,
            "tyttyy",
            format!(
                "{where_found}, version {} (protocol not reported; older than {exp_major}.{exp_minor})",
                info.version
            ),
        ),
    }
}

fn daemon_finding(
    pid: u32,
    (major, minor): (u16, u16),
    can_upgrade: bool,
    exe: Option<PathBuf>,
) -> Finding {
    let runs = exe
        .map(|exe| format!(", runs {}", exe.display()))
        .unwrap_or_default();
    let daemon = format!("pty daemon pid {pid}, protocol {major}.{minor}{runs}");
    match can_upgrade {
        true => finding(Level::Ok, "daemon", daemon),
        false => finding(
            Level::Note,
            "daemon",
            format!(
                "{daemon}: older than this pytty, so a new launch cannot change it to the installed build; it runs on until its last program ends, or until Quit and End Programs"
            ),
        ),
    }
}

fn daemon_exe(pid: u32) -> Option<PathBuf> {
    if !cfg!(target_os = "linux") || Path::new("/.flatpak-info").exists() {
        return None;
    }
    std::fs::read_link(format!("/proc/{pid}/exe")).ok()
}

fn check_terminfo(out: &mut Vec<Finding>) {
    if cfg!(windows) {
        return;
    }
    let term = std::env::var("TERM").unwrap_or_default();
    let inside = std::env::var_os(PANE_ENV).is_some();
    if inside && term != "xterm-256color" {
        out.push(finding(
            Level::Warn,
            "term",
            format!("TERM is \"{term}\", not pytty's xterm-256color: something in your shell config sets it; remove that"),
        ));
    }
    let name = if term.is_empty() {
        "xterm-256color"
    } else {
        term.as_str()
    };
    if terminfo_entry(name).is_some() {
        out.push(finding(
            Level::Ok,
            "term",
            format!("TERM={name}, its terminfo entry is installed"),
        ));
    } else {
        out.push(finding(
            Level::Fail,
            "term",
            format!("no terminfo entry for {name}: install your system's terminfo package (ncurses-term, ncurses-base)"),
        ));
    }
}

/// Where the terminfo database has `name` (`x/xterm-256color`, or `78/...` on macOS).
fn terminfo_entry(name: &str) -> Option<PathBuf> {
    let first = name.chars().next()?;
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(dir) = std::env::var_os("TERMINFO") {
        dirs.push(dir.into());
    }
    if let Ok(home) = std::env::var("HOME") {
        dirs.push(Path::new(&home).join(".terminfo"));
    }
    if let Ok(list) = std::env::var("TERMINFO_DIRS") {
        dirs.extend(list.split(':').filter(|d| !d.is_empty()).map(PathBuf::from));
    }
    dirs.extend(
        [
            "/etc/terminfo",
            "/lib/terminfo",
            "/usr/share/terminfo",
            "/usr/lib/terminfo",
        ]
        .map(PathBuf::from),
    );
    dirs.into_iter().find_map(|dir| {
        [first.to_string(), format!("{:x}", u32::from(first))]
            .into_iter()
            .map(|sub| dir.join(sub).join(name))
            .find(|p| p.is_file())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_one_line_per_finding() {
        let findings = vec![
            finding(Level::Ok, "font", "Menlo 13 pt"),
            finding(Level::Fail, "term", "no terminfo"),
        ];
        assert_eq!(
            report(&findings),
            "ok   font   Menlo 13 pt\nFAIL term   no terminfo\n"
        );
    }

    #[test]
    fn checks_a_broken_config() {
        let dir = std::env::temp_dir().join(format!("pytty-doctor-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "[font]\nsize = 3\n[window\n").unwrap();
        let mut out = Vec::new();
        check_config(Some(path.clone()), &mut out);
        assert_eq!(out[0].level, Level::Fail);
        assert!(out[0].text.contains(":3:"), "{}", out[0].text);
        // An unknown key is skipped: a warning in the words of the loader.
        std::fs::write(&path, "[font]\nsise = 3\n").unwrap();
        let mut out = Vec::new();
        check_config(Some(path.clone()), &mut out);
        assert_eq!(out[0].level, Level::Warn);
        assert!(
            out[0]
                .text
                .ends_with(":2:1: unknown setting `sise` in [font]: pytty ignores it"),
            "{}",
            out[0].text
        );
        std::fs::write(&path, "[colors]\nforeground = \"nope\"\n").unwrap();
        let mut out = Vec::new();
        check_config(Some(path), &mut out);
        assert_eq!(out[0].level, Level::Warn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn finds_terminfo() {
        // Every system pytty supports ships xterm-256color.
        assert!(terminfo_entry("xterm-256color").is_some());
        assert!(terminfo_entry("no-such-terminal-pytty").is_none());
    }

    #[test]
    fn reports_tyttyy_and_daemon_findings() {
        let parsed = parse_tyttyy_version("tyttyy 0.1.0 (protocol 1.2)\n").unwrap();
        assert_eq!(parsed.version, "0.1.0");
        assert_eq!(parsed.protocol, Some((1, 2)));
        let legacy = parse_tyttyy_version("tyttyy 0.1.0\n").unwrap();
        assert_eq!(legacy.version, "0.1.0");
        assert_eq!(legacy.protocol, None);

        let found = tyttyy_finding(
            Some(PathBuf::from("/usr/local/bin/tyttyy")),
            false,
            Some(&parsed),
            (1, 2),
        );
        assert_eq!(found.level, Level::Ok);
        assert_eq!(
            found.text,
            "/usr/local/bin/tyttyy, version 0.1.0 (protocol 1.2)"
        );

        let older_minor = tyttyy_finding(
            Some(PathBuf::from("/usr/local/bin/tyttyy")),
            false,
            Some(&TyttyyVersion {
                version: "0.1.0".into(),
                protocol: Some((1, 1)),
            }),
            (1, 2),
        );
        assert_eq!(older_minor.level, Level::Note);
        assert!(older_minor.text.contains("older than"));

        let bad_major = tyttyy_finding(
            Some(PathBuf::from("/usr/local/bin/tyttyy")),
            false,
            Some(&TyttyyVersion {
                version: "2.0.0".into(),
                protocol: Some((2, 0)),
            }),
            (1, 2),
        );
        assert_eq!(bad_major.level, Level::Warn);
        assert!(bad_major.text.contains("incompatible"));

        let no_proto = tyttyy_finding(
            Some(PathBuf::from("/usr/local/bin/tyttyy")),
            false,
            Some(&legacy),
            (1, 2),
        );
        assert_eq!(no_proto.level, Level::Note);
        assert!(no_proto.text.contains("protocol not reported"));

        let flatpak_bundled = tyttyy_finding(
            Some(PathBuf::from(
                "/var/lib/flatpak/app/com.perkelelabs.PyTTY/x86_64/stable/abc/files/libexec/tyttyy",
            )),
            true,
            Some(&parsed),
            (1, 2),
        );
        assert_eq!(flatpak_bundled.level, Level::Ok);
        assert_eq!(
            flatpak_bundled.text,
            "/var/lib/flatpak/app/com.perkelelabs.PyTTY/x86_64/stable/abc/files/libexec/tyttyy, version 0.1.0 (protocol 1.2)"
        );

        let flatpak = tyttyy_finding(None, true, None, (1, 2));
        assert_eq!(flatpak.level, Level::Note);
        assert!(flatpak.text.contains("flatpak-spawn --host"));
        let missing = tyttyy_finding(None, false, None, (1, 2));
        assert_eq!(missing.level, Level::Note);
        assert!(missing.text.contains("pytty-ptyd"));

        let exe = Some(PathBuf::from("/usr/libexec/pytty-ptyd"));
        let current = daemon_finding(41, (1, 7), true, exe);
        assert_eq!(current.level, Level::Ok);
        assert_eq!(
            current.text,
            "pty daemon pid 41, protocol 1.7, runs /usr/libexec/pytty-ptyd"
        );
    }

    #[test]
    fn checks_fonts() {
        let mut out = Vec::new();
        check_font(
            &Config::from_toml("[font]\nfamily = \"No Such Font PyTTY\"\n").unwrap(),
            &mut out,
        );
        assert_eq!(out[0].level, Level::Fail, "{}", report(&out));
    }
}
