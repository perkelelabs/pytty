//! Editors for `links.editor`: the known editors that the settings windows offer, each
//! with a command that opens a file at its line and column, and the check of a command
//! that the user types or chooses. The frontend finds out which programs are installed
//! (inside Flatpak it asks the host); [`program_state`] does it for this process.

use std::ffi::OsStr;
use std::path::Path;

use crate::action::Platform;
use crate::config::expand_home;

/// An editor that the settings windows offer when one of its programs is installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KnownEditor {
    /// The name in the settings window.
    pub name: &'static str,
    /// The programs to look for, in order: a bare name is looked up in `PATH`, a path is
    /// used as it is (`~/` is the home directory).
    pub programs: &'static [&'static str],
    /// The arguments after the program, with `{path}`, `{line}` and `{column}`.
    pub args: &'static str,
    /// A terminal editor: it runs in a new tab (`links.editor_in_terminal`).
    pub in_terminal: bool,
}

impl KnownEditor {
    /// The `links.editor` value that runs this editor with `program`.
    pub fn command(&self, program: &str) -> String {
        format!("{} {}", program_command(program), self.args)
    }
}

/// An installed editor, as the settings window offers it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorChoice {
    pub name: &'static str,
    /// The `links.editor` value.
    pub command: String,
    /// The `links.editor_in_terminal` value.
    pub in_terminal: bool,
}

/// What the lookup of a program found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgramState {
    /// An executable file.
    Found,
    Missing,
    /// The path is a directory or a file without permission to execute it.
    NotExecutable,
}

const fn gui(
    name: &'static str,
    programs: &'static [&'static str],
    args: &'static str,
) -> KnownEditor {
    KnownEditor {
        name,
        programs,
        args,
        in_terminal: false,
    }
}

const fn tui(
    name: &'static str,
    programs: &'static [&'static str],
    args: &'static str,
) -> KnownEditor {
    KnownEditor {
        in_terminal: true,
        ..gui(name, programs, args)
    }
}

const VS_CODE: &str = "--goto {path}:{line}:{column}";
const VIM: &str = "'+call cursor({line},{column})' {path}";
const PATH_LINE_COLUMN: &str = "{path}:{line}:{column}";

const LINUX: &[KnownEditor] = &[
    gui("Visual Studio Code", &["code"], VS_CODE),
    gui("VSCodium", &["codium"], VS_CODE),
    // Not a bare `zed`: ZFS has a daemon of that name. The installer of Zed puts `zed` in
    // `~/.local/bin`, distributions name it `zeditor`.
    gui("Zed", &["zeditor", "~/.local/bin/zed"], PATH_LINE_COLUMN),
    gui("Sublime Text", &["subl"], PATH_LINE_COLUMN),
    gui("Kate", &["kate"], "--line {line} --column {column} {path}"),
    gui("gedit", &["gedit"], "+{line}:{column} {path}"),
    // It has no option for a line.
    gui("GNOME Text Editor", &["gnome-text-editor"], "{path}"),
    gui("Emacs", &["emacs"], "+{line}:{column} {path}"),
    tui("Neovim", &["nvim"], VIM),
    tui("Vim", &["vim"], VIM),
    tui("Helix", &["hx", "helix"], PATH_LINE_COLUMN),
    tui("Kakoune", &["kak"], "+{line}:{column} {path}"),
    tui("Micro", &["micro"], "+{line}:{column} {path}"),
    tui("Nano", &["nano"], "+{line},{column} {path}"),
];

// An app started from the Finder has only the system directories in its `PATH`, thus the
// paths of Homebrew and of the app bundles follow the bare names.
const MACOS: &[KnownEditor] = &[
    gui(
        "Visual Studio Code",
        &[
            "code",
            "/usr/local/bin/code",
            "/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code",
        ],
        VS_CODE,
    ),
    gui(
        "VSCodium",
        &[
            "codium",
            "/opt/homebrew/bin/codium",
            "/usr/local/bin/codium",
            "/Applications/VSCodium.app/Contents/Resources/app/bin/codium",
        ],
        VS_CODE,
    ),
    gui(
        "Zed",
        &[
            "zed",
            "/usr/local/bin/zed",
            "/Applications/Zed.app/Contents/MacOS/cli",
        ],
        PATH_LINE_COLUMN,
    ),
    gui(
        "Sublime Text",
        &[
            "subl",
            "/usr/local/bin/subl",
            "/Applications/Sublime Text.app/Contents/SharedSupport/bin/subl",
        ],
        PATH_LINE_COLUMN,
    ),
    gui(
        "BBEdit",
        &["bbedit", "/usr/local/bin/bbedit"],
        "+{line} {path}",
    ),
    gui(
        "Xcode",
        &["/Applications/Xcode.app/Contents/Developer/usr/bin/xed"],
        "--line {line} {path}",
    ),
    tui(
        "Neovim",
        &["nvim", "/opt/homebrew/bin/nvim", "/usr/local/bin/nvim"],
        VIM,
    ),
    tui("Vim", &["vim"], VIM),
    tui(
        "Helix",
        &["hx", "/opt/homebrew/bin/hx", "/usr/local/bin/hx"],
        PATH_LINE_COLUMN,
    ),
    tui(
        "Micro",
        &["micro", "/opt/homebrew/bin/micro", "/usr/local/bin/micro"],
        "+{line}:{column} {path}",
    ),
    tui("Nano", &["nano"], "+{line},{column} {path}"),
];

// A bare name without an extension gets `.exe`, as `std::process::Command` does. VS Code
// puts only `code.cmd` in `PATH`.
const WINDOWS: &[KnownEditor] = &[
    gui("Visual Studio Code", &["code.cmd"], VS_CODE),
    gui("VSCodium", &["codium.cmd"], VS_CODE),
    gui("Zed", &["zed"], PATH_LINE_COLUMN),
    gui(
        "Sublime Text",
        &["subl", r"C:\Program Files\Sublime Text\subl.exe"],
        PATH_LINE_COLUMN,
    ),
    gui(
        "Notepad++",
        &["notepad++", r"C:\Program Files\Notepad++\notepad++.exe"],
        "-n{line} -c{column} {path}",
    ),
    // It has no option for a line.
    gui("Notepad", &["notepad"], "{path}"),
    tui("Neovim", &["nvim"], VIM),
    tui("Vim", &["vim"], VIM),
    tui("Helix", &["hx"], PATH_LINE_COLUMN),
    tui("Micro", &["micro"], "+{line}:{column} {path}"),
];

/// The known editors of `platform`, in the order of the settings window.
pub fn known_editors(platform: Platform) -> &'static [KnownEditor] {
    match platform {
        Platform::Linux => LINUX,
        Platform::MacOs => MACOS,
        Platform::Windows => WINDOWS,
    }
}

/// `programs` as a lookup finds them, with the home directory for `~/`.
pub(crate) fn candidates(programs: &'static [&'static str]) -> impl Iterator<Item = String> {
    programs.iter().map(|program| {
        if program.starts_with("~/") || program.starts_with(r"~\") {
            expand_home(program).to_string_lossy().into_owned()
        } else {
            (*program).to_owned()
        }
    })
}

/// The programs that [`installed_editors`] looks for on `platform`.
pub fn editor_programs(platform: Platform) -> Vec<String> {
    known_editors(platform)
        .iter()
        .flat_map(|editor| candidates(editor.programs))
        .collect()
}

/// The known editors of `platform` that `state` finds, each with its first program that
/// is found.
pub fn installed_editors(
    platform: Platform,
    mut state: impl FnMut(&str) -> ProgramState,
) -> Vec<EditorChoice> {
    known_editors(platform)
        .iter()
        .filter_map(|editor| {
            let program = candidates(editor.programs).find(|p| state(p) == ProgramState::Found)?;
            Some(EditorChoice {
                name: editor.name,
                command: editor.command(&program),
                in_terminal: editor.in_terminal,
            })
        })
        .collect()
}

/// The known editor of `platform` with a program of the same name as `program` (a path
/// that the user chose), with `program` in its command. The extension does not count, thus
/// `vim.basic` is Vim and `notepad++.exe` is Notepad++. A known program inside `program`
/// (a macOS app bundle such as `/Applications/Zed.app`) is used in its place.
pub fn editor_for_program(platform: Platform, program: &str) -> Option<EditorChoice> {
    known_editors(platform).iter().find_map(|editor| {
        let program = known_program(editor.programs, program)?;
        Some(EditorChoice {
            name: editor.name,
            command: editor.command(program),
            in_terminal: editor.in_terminal,
        })
    })
}

/// The program to run when the user chose `chosen` (a path) and it is one of `programs`: `chosen`
/// when a program has its name, or the program inside `chosen` (a macOS app bundle).
pub(crate) fn known_program<'a>(
    programs: &'static [&'static str],
    chosen: &'a str,
) -> Option<&'a str> {
    let stem = |program: &str| {
        let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
        name.split_once('.')
            .map_or(name, |(stem, _)| stem)
            .to_owned()
    };
    let bundle = format!("{}/", chosen.trim_end_matches('/'));
    if let Some(inside) = programs.iter().find(|p| p.starts_with(&bundle)) {
        return Some(inside);
    }
    let name = stem(chosen);
    programs
        .iter()
        .any(|p| stem(p).eq_ignore_ascii_case(&name))
        .then_some(chosen)
}

/// `program` as the start of a `links.editor` value: quoted when it has spaces or other
/// special characters (a path from a file chooser). Single quotes keep the backslashes of
/// a Windows path as they are.
pub fn program_command(program: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_-+=:,./@%".contains(c);
    if !program.is_empty() && program.chars().all(plain) {
        program.to_owned()
    } else if !program.contains('\'') {
        format!("'{program}'")
    } else {
        shlex::try_quote(program).map_or_else(|_| program.to_owned(), |quoted| quoted.into_owned())
    }
}

/// The program of a `links.editor` value (its first word), or `None` when the value is
/// empty (the system's handler). An error says why the value cannot run.
pub fn command_program(command: &str) -> Result<Option<String>, String> {
    let command = command.trim();
    if command.is_empty() {
        return Ok(None);
    }
    let words = shlex::split(command).ok_or("A quote in the command is not closed")?;
    match words.into_iter().next() {
        Some(program) if !program.is_empty() => Ok(Some(program)),
        _ => Err("The command has no program".to_owned()),
    }
}

/// Why `command` cannot be the `links.editor` value: it does not parse, or `state` does
/// not find its program. An empty command is valid (the system's handler).
pub fn check_command(
    command: &str,
    state: impl FnOnce(&str) -> ProgramState,
) -> Result<(), String> {
    let Some(program) = command_program(command)? else {
        return Ok(());
    };
    match state(&program) {
        ProgramState::Found => Ok(()),
        ProgramState::Missing if is_path(&program) => {
            Err(format!("\u{201c}{program}\u{201d} does not exist"))
        }
        ProgramState::Missing => Err(format!("Cannot find the program \u{201c}{program}\u{201d}")),
        ProgramState::NotExecutable => Err(format!(
            "\u{201c}{program}\u{201d} is not an executable file"
        )),
    }
}

fn is_path(program: &str) -> bool {
    program.contains('/') || (cfg!(windows) && program.contains('\\'))
}

/// Finds `program` as this process starts it: a path as it is, a bare name in the
/// directories of `path` (the value of `PATH`).
pub fn program_state(program: &str, path: Option<&OsStr>) -> ProgramState {
    if is_path(program) {
        return file_state(Path::new(program));
    }
    let name = if cfg!(windows) && Path::new(program).extension().is_none() {
        format!("{program}.exe")
    } else {
        program.to_owned()
    };
    let found = path
        .into_iter()
        .flat_map(std::env::split_paths)
        .any(|dir| file_state(&dir.join(&name)) == ProgramState::Found);
    if found {
        ProgramState::Found
    } else {
        ProgramState::Missing
    }
}

fn file_state(path: &Path) -> ProgramState {
    let Ok(metadata) = path.metadata() else {
        return ProgramState::Missing;
    };
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    };
    #[cfg(not(unix))]
    let executable = true;
    if metadata.is_file() && executable {
        ProgramState::Found
    } else {
        ProgramState::NotExecutable
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;

    /// The command that `editor` of `platform` writes, as `links.editor` runs it.
    fn run(platform: Platform, name: &str, program: &str) -> Vec<String> {
        let editor = known_editors(platform)
            .iter()
            .find(|e| e.name == name)
            .unwrap_or_else(|| panic!("{name} is known on {platform:?}"));
        let mut config = Config::default();
        config.links.editor = editor.command(program);
        config
            .editor_command(Path::new("/a b/c.rs"), Some(3), Some(7))
            .expect("the command parses")
    }

    #[test]
    fn known_editors_open_the_line_and_column() {
        assert_eq!(
            run(Platform::Linux, "Visual Studio Code", "code"),
            ["code", "--goto", "/a b/c.rs:3:7"]
        );
        assert_eq!(
            run(Platform::Linux, "Neovim", "nvim"),
            ["nvim", "+call cursor(3,7)", "/a b/c.rs"]
        );
        assert_eq!(
            run(Platform::Linux, "Nano", "nano"),
            ["nano", "+3,7", "/a b/c.rs"]
        );
        assert_eq!(
            run(Platform::Linux, "Kate", "kate"),
            ["kate", "--line", "3", "--column", "7", "/a b/c.rs"]
        );
        let bundle = "/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code";
        assert_eq!(
            run(Platform::MacOs, "Visual Studio Code", bundle),
            [bundle, "--goto", "/a b/c.rs:3:7"]
        );
        let notepad = r"C:\Program Files\Notepad++\notepad++.exe";
        assert_eq!(
            run(Platform::Windows, "Notepad++", notepad),
            [notepad, "-n3", "-c7", "/a b/c.rs"]
        );
    }

    #[test]
    fn every_known_command_runs_its_program_with_the_path() {
        for platform in [Platform::Linux, Platform::MacOs, Platform::Windows] {
            let editors = known_editors(platform);
            assert!(editors.len() > 5, "{platform:?}");
            let mut names: Vec<&str> = editors.iter().map(|e| e.name).collect();
            names.sort_unstable();
            names.dedup();
            assert_eq!(
                names.len(),
                editors.len(),
                "names are unique on {platform:?}"
            );
            for editor in editors {
                for program in editor.programs {
                    let command = run(platform, editor.name, program);
                    assert_eq!(command[0], *program, "{editor:?}");
                    let paths = command.iter().filter(|w| w.contains("/a b/c.rs")).count();
                    assert_eq!(paths, 1, "{editor:?}: {command:?}");
                }
            }
        }
    }

    #[test]
    fn installed_editors_use_the_first_program_found() {
        let choices = installed_editors(Platform::Linux, |program| match program {
            "zeditor" | "nvim" => ProgramState::Found,
            "kate" => ProgramState::NotExecutable,
            _ => ProgramState::Missing,
        });
        assert_eq!(
            choices,
            [
                EditorChoice {
                    name: "Zed",
                    command: "zeditor {path}:{line}:{column}".into(),
                    in_terminal: false,
                },
                EditorChoice {
                    name: "Neovim",
                    command: "nvim '+call cursor({line},{column})' {path}".into(),
                    in_terminal: true,
                },
            ]
        );
    }

    #[test]
    fn a_program_in_the_home_directory_gets_its_full_path() {
        let home = etcetera::home_dir().unwrap();
        let zed = home.join(".local/bin/zed").to_string_lossy().into_owned();
        let programs = editor_programs(Platform::Linux);
        assert!(programs.contains(&zed), "{programs:?}");
        // ZFS has a daemon `zed`: a bare name is not an editor.
        assert!(!programs.iter().any(|p| p == "zed"));
        let choices = installed_editors(Platform::Linux, |program| {
            if program == zed {
                ProgramState::Found
            } else {
                ProgramState::Missing
            }
        });
        assert_eq!(
            choices
                .iter()
                .map(|c| c.command.as_str())
                .collect::<Vec<_>>(),
            [format!(
                "{} {{path}}:{{line}}:{{column}}",
                program_command(&zed)
            )]
        );
    }

    #[test]
    fn checks_the_program_of_a_command() {
        let missing = |_: &str| ProgramState::Missing;
        assert_eq!(check_command("  ", missing), Ok(()));
        assert_eq!(command_program(""), Ok(None));
        let mut asked = String::new();
        let result = check_command("code --goto {path}:{line}", |program| {
            asked = program.to_owned();
            ProgramState::Found
        });
        assert_eq!((result, asked.as_str()), (Ok(()), "code"));
        assert_eq!(
            check_command("code {path}", missing),
            Err("Cannot find the program \u{201c}code\u{201d}".into())
        );
        assert_eq!(
            check_command("'/opt/My Editor/ed' +{line}", missing),
            Err("\u{201c}/opt/My Editor/ed\u{201d} does not exist".into())
        );
        assert_eq!(
            check_command("/etc/passwd", |_| ProgramState::NotExecutable),
            Err("\u{201c}/etc/passwd\u{201d} is not an executable file".into())
        );
        assert_eq!(
            check_command("'code {path}", missing),
            Err("A quote in the command is not closed".into())
        );
        assert_eq!(
            check_command("'' {path}", missing),
            Err("The command has no program".into())
        );
    }

    #[test]
    fn a_chosen_program_of_a_known_editor_gets_its_arguments() {
        assert_eq!(
            editor_for_program(Platform::Linux, "/usr/bin/vim.basic"),
            Some(EditorChoice {
                name: "Vim",
                command: "/usr/bin/vim.basic '+call cursor({line},{column})' {path}".into(),
                in_terminal: true,
            })
        );
        let notepad = r"D:\Apps\Notepad++\notepad++.exe";
        assert_eq!(
            editor_for_program(Platform::Windows, notepad).map(|e| e.command),
            Some(format!("'{notepad}' -n{{line}} -c{{column}} {{path}}"))
        );
        assert_eq!(editor_for_program(Platform::Linux, "/opt/ed/bin/ed"), None);
        assert_eq!(
            editor_for_program(Platform::MacOs, "/Applications/Zed.app").map(|e| e.command),
            Some("/Applications/Zed.app/Contents/MacOS/cli {path}:{line}:{column}".into())
        );
    }

    #[test]
    fn a_chosen_program_is_quoted() {
        let command = program_command("/opt/My Editor/bin/ed");
        assert_eq!(command, "'/opt/My Editor/bin/ed'");
        assert_eq!(program_command("/usr/bin/vim"), "/usr/bin/vim");
        assert_eq!(program_command(r"C:\ed\ed.exe"), r"'C:\ed\ed.exe'");
        let quote = program_command("/opt/it's/ed");
        assert_eq!(shlex::split(&quote).unwrap(), ["/opt/it's/ed"]);
        let mut config = Config::default();
        config.links.editor = command;
        assert_eq!(
            config.editor_command(Path::new("/x"), None, None).unwrap(),
            ["/opt/My Editor/bin/ed", "/x"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn finds_programs_as_the_system_starts_them() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pytty-editors-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        for (name, mode) in [("ed1", 0o755), ("ed2", 0o644)] {
            let file = dir.join(name);
            std::fs::write(&file, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        let path = std::env::join_paths([Path::new("/nonexistent"), &dir]).unwrap();
        let state = |program: &str| program_state(program, Some(&path));

        assert_eq!(state("ed1"), ProgramState::Found);
        assert_eq!(state("ed2"), ProgramState::Missing, "not executable");
        assert_eq!(state("ed3"), ProgramState::Missing);
        assert_eq!(program_state("ed1", None), ProgramState::Missing);
        let full = |name: &str| dir.join(name).to_string_lossy().into_owned();
        assert_eq!(state(&full("ed1")), ProgramState::Found);
        assert_eq!(state(&full("ed2")), ProgramState::NotExecutable);
        assert_eq!(state(&full("ed3")), ProgramState::Missing);
        assert_eq!(state(&full("sub")), ProgramState::NotExecutable);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
