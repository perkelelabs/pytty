//! Programs for `[[links.open]]`: the known programs that the settings windows offer for a kind
//! of link, each with its command and the place where it runs. The frontend finds out which
//! programs are installed, and checks a command that the user types, as it does for an editor
//! ([`crate::editors`]).

use crate::action::Platform;
use crate::config::{LinkKind, LinkOpener, OpenPlace, PLACEHOLDERS};
use crate::editors::{ProgramState, candidates, known_program, program_command};

/// A program that the settings windows offer when one of its programs is installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KnownProgram {
    /// The name in the settings window.
    pub name: &'static str,
    /// The programs to look for, in order: a bare name is looked up in `PATH`, a path is
    /// used as it is (`~/` is the home directory).
    pub programs: &'static [&'static str],
    /// The arguments after the program, with the placeholders of the kind of link.
    pub args: &'static str,
    /// Where it runs: `Detached`, or `Window` for a program of the terminal.
    pub place: OpenPlace,
}

impl KnownProgram {
    /// The choice that runs this program with `program`. macOS starts an app with `open`: a
    /// second process of an app that runs does not always give the link to the first one.
    fn choice(&self, platform: Platform, program: &str) -> ProgramChoice {
        let start = match bundle(program) {
            Some(app) if platform == Platform::MacOs && self.place == OpenPlace::Detached => {
                open_app(app)
            }
            _ => program_command(program),
        };
        ProgramChoice {
            name: self.name,
            command: format!("{start} {}", self.args),
            place: self.place,
        }
    }
}

/// An installed program, as the settings window offers it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramChoice {
    pub name: &'static str,
    /// The `program` of the rule.
    pub command: String,
    pub place: OpenPlace,
}

impl ProgramChoice {
    /// The `open` of the rule.
    pub fn open(&self) -> &'static str {
        let opener = match self.place {
            OpenPlace::Detached => LinkOpener::Program,
            OpenPlace::Window => LinkOpener::Window,
            OpenPlace::Tab => LinkOpener::Tab,
            OpenPlace::SplitRight => LinkOpener::SplitRight,
            OpenPlace::SplitDown => LinkOpener::SplitDown,
        };
        opener.as_str()
    }
}

/// The macOS app that `program` is, or is in.
fn bundle(program: &str) -> Option<&str> {
    let program = program.trim_end_matches('/');
    if program.ends_with(".app") {
        return Some(program);
    }
    let end = program.find(".app/")? + ".app".len();
    Some(&program[..end])
}

fn open_app(app: &str) -> String {
    format!("open -a {}", program_command(app))
}

const fn browser(name: &'static str, programs: &'static [&'static str]) -> KnownProgram {
    KnownProgram {
        name,
        programs,
        args: "{url}",
        place: OpenPlace::Detached,
    }
}

const fn images(name: &'static str, programs: &'static [&'static str]) -> KnownProgram {
    KnownProgram {
        args: "{path}",
        ..browser(name, programs)
    }
}

const fn terminal(
    name: &'static str,
    programs: &'static [&'static str],
    args: &'static str,
) -> KnownProgram {
    KnownProgram {
        name,
        programs,
        args,
        place: OpenPlace::Window,
    }
}

// Not `glow -t`: it ends with an error when the settings of Glow have `pager: true`.
const GLOW: &str = "-p {path}";
const BAT: &str = "--paging=always {path}";
// `-+F`: less does not end at a short file when the variable `LESS` has `-F`.
const LESS: &str = "-+F {path}";
const LESS_AT_LINE: &str = "-+F +{line} {path}";

const LINUX_BROWSERS: &[KnownProgram] = &[
    browser("Firefox", &["firefox"]),
    browser("Google Chrome", &["google-chrome", "google-chrome-stable"]),
    browser(
        "Microsoft Edge",
        &["microsoft-edge", "microsoft-edge-stable"],
    ),
    browser("Chromium", &["chromium", "chromium-browser"]),
    browser("Brave", &["brave-browser", "brave"]),
    browser("Vivaldi", &["vivaldi", "vivaldi-stable"]),
    browser("Opera", &["opera"]),
    browser("LibreWolf", &["librewolf"]),
    browser("GNOME Web", &["epiphany"]),
];

const LINUX_IMAGES: &[KnownProgram] = &[
    images("Loupe", &["loupe"]),
    images("Eye of GNOME", &["eog"]),
    images("gThumb", &["gthumb"]),
    images("Gwenview", &["gwenview"]),
    images("Ristretto", &["ristretto"]),
    images("nomacs", &["nomacs"]),
    images("feh", &["feh"]),
];

const LINUX_FILES: &[KnownProgram] = &[
    terminal("Glow (Markdown)", &["glow"], GLOW),
    terminal("bat", &["bat", "batcat"], BAT),
    terminal("less", &["less"], LESS),
];

const LINUX_LINES: &[KnownProgram] = &[terminal("less", &["less"], LESS_AT_LINE)];

// An app is looked for by the program in its bundle, in /Applications and then in the
// ~/Applications of the user (Safari and Preview are always in the system), and starts with
// `open -a`.
const MACOS_BROWSERS: &[KnownProgram] = &[
    browser(
        "Safari",
        &["/Applications/Safari.app/Contents/MacOS/Safari"],
    ),
    browser(
        "Firefox",
        &[
            "/Applications/Firefox.app/Contents/MacOS/firefox",
            "~/Applications/Firefox.app/Contents/MacOS/firefox",
        ],
    ),
    browser(
        "Google Chrome",
        &[
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "~/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        ],
    ),
    browser(
        "Microsoft Edge",
        &[
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "~/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        ],
    ),
    browser(
        "Chromium",
        &[
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
            "~/Applications/Chromium.app/Contents/MacOS/Chromium",
        ],
    ),
    browser(
        "Brave",
        &[
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
            "~/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
        ],
    ),
    browser(
        "Vivaldi",
        &[
            "/Applications/Vivaldi.app/Contents/MacOS/Vivaldi",
            "~/Applications/Vivaldi.app/Contents/MacOS/Vivaldi",
        ],
    ),
    browser(
        "Opera",
        &[
            "/Applications/Opera.app/Contents/MacOS/Opera",
            "~/Applications/Opera.app/Contents/MacOS/Opera",
        ],
    ),
    browser(
        "Arc",
        &[
            "/Applications/Arc.app/Contents/MacOS/Arc",
            "~/Applications/Arc.app/Contents/MacOS/Arc",
        ],
    ),
];

const MACOS_IMAGES: &[KnownProgram] = &[
    images(
        "Preview",
        &["/System/Applications/Preview.app/Contents/MacOS/Preview"],
    ),
    images(
        "qView",
        &[
            "/Applications/qView.app/Contents/MacOS/qView",
            "~/Applications/qView.app/Contents/MacOS/qView",
        ],
    ),
    images(
        "XnView MP",
        &[
            "/Applications/XnViewMP.app/Contents/MacOS/xnviewmp",
            "~/Applications/XnViewMP.app/Contents/MacOS/xnviewmp",
        ],
    ),
];

const MACOS_FILES: &[KnownProgram] = &[
    terminal(
        "Glow (Markdown)",
        &["glow", "/opt/homebrew/bin/glow", "/usr/local/bin/glow"],
        GLOW,
    ),
    terminal(
        "bat",
        &["bat", "/opt/homebrew/bin/bat", "/usr/local/bin/bat"],
        BAT,
    ),
    terminal("less", &["less"], LESS),
];

const MACOS_LINES: &[KnownProgram] = &[terminal("less", &["less"], LESS_AT_LINE)];

const WINDOWS_BROWSERS: &[KnownProgram] = &[
    browser(
        "Firefox",
        &[
            "firefox",
            r"C:\Program Files\Mozilla Firefox\firefox.exe",
            r"C:\Program Files (x86)\Mozilla Firefox\firefox.exe",
        ],
    ),
    browser(
        "Google Chrome",
        &[
            "chrome",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
            r"~\AppData\Local\Google\Chrome\Application\chrome.exe",
        ],
    ),
    browser(
        "Microsoft Edge",
        &[
            "msedge",
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        ],
    ),
    browser(
        "Chromium",
        &[r"~\AppData\Local\Chromium\Application\chrome.exe"],
    ),
    browser(
        "Brave",
        &[
            "brave",
            r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe",
            r"~\AppData\Local\BraveSoftware\Brave-Browser\Application\brave.exe",
        ],
    ),
    browser(
        "Vivaldi",
        &[
            "vivaldi",
            r"~\AppData\Local\Vivaldi\Application\vivaldi.exe",
            r"C:\Program Files\Vivaldi\Application\vivaldi.exe",
        ],
    ),
    browser(
        "Opera",
        &["opera", r"~\AppData\Local\Programs\Opera\opera.exe"],
    ),
];

const WINDOWS_IMAGES: &[KnownProgram] = &[
    images(
        "IrfanView",
        &[
            "i_view64",
            r"C:\Program Files\IrfanView\i_view64.exe",
            r"C:\Program Files (x86)\IrfanView\i_view32.exe",
        ],
    ),
    images(
        "XnView MP",
        &["xnviewmp", r"C:\Program Files\XnViewMP\xnviewmp.exe"],
    ),
    images(
        "ImageGlass",
        &["ImageGlass", r"C:\Program Files\ImageGlass\ImageGlass.exe"],
    ),
    images("Paint", &["mspaint"]),
];

const WINDOWS_FILES: &[KnownProgram] = &[
    terminal("Glow (Markdown)", &["glow"], GLOW),
    terminal("bat", &["bat"], BAT),
    terminal(
        "less",
        &["less", r"C:\Program Files\Git\usr\bin\less.exe"],
        LESS,
    ),
];

const WINDOWS_LINES: &[KnownProgram] = &[terminal(
    "less",
    &["less", r"C:\Program Files\Git\usr\bin\less.exe"],
    LESS_AT_LINE,
)];

/// `env` runs the file itself: the command of a rule starts with a program of the config.
const UNIX_EXECUTABLES: &[KnownProgram] = &[KnownProgram {
    name: "Run the file",
    programs: &["env"],
    args: "{path}",
    place: OpenPlace::SplitDown,
}];

/// The known programs of `platform` for links of `kind`, in the order of the settings window.
/// There are none for folders (the file manager opens them) and for executable files on Windows.
pub fn known_programs(platform: Platform, kind: LinkKind) -> &'static [KnownProgram] {
    let (browsers, images, files, lines) = match platform {
        Platform::Linux => (LINUX_BROWSERS, LINUX_IMAGES, LINUX_FILES, LINUX_LINES),
        Platform::MacOs => (MACOS_BROWSERS, MACOS_IMAGES, MACOS_FILES, MACOS_LINES),
        Platform::Windows => (
            WINDOWS_BROWSERS,
            WINDOWS_IMAGES,
            WINDOWS_FILES,
            WINDOWS_LINES,
        ),
    };
    match kind {
        LinkKind::Web => browsers,
        LinkKind::Image => images,
        LinkKind::File => files,
        LinkKind::FileLine => lines,
        LinkKind::Executable if platform == Platform::Windows => &[],
        LinkKind::Executable => UNIX_EXECUTABLES,
        LinkKind::Folder => &[],
    }
}

/// The programs that [`installed_programs`] looks for.
pub fn programs_to_find(platform: Platform, kind: LinkKind) -> Vec<String> {
    known_programs(platform, kind)
        .iter()
        .flat_map(|known| candidates(known.programs))
        .collect()
}

/// The known programs that `state` finds, each with its first program that is found.
pub fn installed_programs(
    platform: Platform,
    kind: LinkKind,
    mut state: impl FnMut(&str) -> ProgramState,
) -> Vec<ProgramChoice> {
    known_programs(platform, kind)
        .iter()
        .filter_map(|known| {
            let program = candidates(known.programs).find(|p| state(p) == ProgramState::Found)?;
            Some(known.choice(platform, &program))
        })
        .collect()
}

/// The known program that `program` is (a path or a macOS app that the user chose), with
/// `program` in its command.
pub fn program_for_path(
    platform: Platform,
    kind: LinkKind,
    program: &str,
) -> Option<ProgramChoice> {
    known_programs(platform, kind).iter().find_map(|known| {
        let program = known_program(known.programs, program)?;
        Some(known.choice(platform, program))
    })
}

/// The command that starts `program`, a path or a macOS app that the user chose and that is no
/// known program. The link goes at its end.
pub fn chosen_command(platform: Platform, program: &str) -> String {
    match program.trim_end_matches('/') {
        app if platform == Platform::MacOs && app.ends_with(".app") => open_app(app),
        _ => program_command(program),
    }
}

/// `command`, the `program` of a rule for `kind`, as a list shows it to a person: the name of the
/// known program that it runs, else its program and arguments without the placeholders.
pub fn describe_command(platform: Platform, kind: LinkKind, command: &str) -> String {
    let runs = |known: &KnownProgram| {
        candidates(known.programs)
            .any(|program| known.choice(platform, &program).command == command)
    };
    if let Some(known) = known_programs(platform, kind)
        .iter()
        .find(|known| runs(known))
    {
        return known.name.to_owned();
    }
    let words = shlex::split(command).unwrap_or_default();
    let shown: Vec<&str> = words
        .iter()
        .map(String::as_str)
        .filter(|word| !is_placeholder(word))
        .collect();
    if shown.is_empty() {
        command.to_owned()
    } else {
        shown.join(" ")
    }
}

/// Whether `word` has placeholders and no other text (`{path}`, `+{line}:{column}`).
fn is_placeholder(word: &str) -> bool {
    let rest = PLACEHOLDERS
        .iter()
        .fold(word.to_owned(), |rest, placeholder| {
            rest.replace(placeholder, "")
        });
    rest != word && !rest.contains(char::is_alphanumeric)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::Config;
    use crate::config::{OpenItem, OpenWith};

    const PLATFORMS: [Platform; 3] = [Platform::Linux, Platform::MacOs, Platform::Windows];
    const ADDRESS: &str = "https://example.com/a b";

    /// A link of `kind`.
    fn link(kind: LinkKind) -> OpenItem<'static> {
        let file = |path: &'static str, line| OpenItem::File {
            path: Path::new(path),
            line,
            column: None,
            directory: kind == LinkKind::Folder,
            executable: kind == LinkKind::Executable,
        };
        match kind {
            LinkKind::Web => OpenItem::Address(ADDRESS),
            LinkKind::Image => file("/a b/c.png", None),
            LinkKind::FileLine => file("/a b/c.md", Some(3)),
            LinkKind::Folder | LinkKind::Executable | LinkKind::File => file("/a b/c.md", None),
        }
    }

    /// What `choice` does with a link of `kind`, as a rule of the config.
    fn run(kind: LinkKind, choice: &ProgramChoice) -> Vec<String> {
        let mut table = toml::Table::new();
        for (key, value) in [
            ("kind", kind.as_str()),
            ("open", choice.open()),
            ("program", &choice.command),
        ] {
            table.insert(key.into(), value.into());
        }
        let text = format!("links.open = [{}]", toml::Value::Table(table));
        let config = Config::from_toml(&text).unwrap();
        assert_eq!(config.diagnostics(Platform::Linux), [], "{text}");
        match config.open_with(&link(kind)) {
            OpenWith::Command { argv, place, .. } => {
                assert_eq!(place, choice.place, "{choice:?}");
                argv
            }
            other => panic!("{choice:?}: {other:?}"),
        }
    }

    fn choice(platform: Platform, kind: LinkKind, name: &str, program: &str) -> ProgramChoice {
        installed_programs(platform, kind, |p| {
            if p == program {
                ProgramState::Found
            } else {
                ProgramState::Missing
            }
        })
        .into_iter()
        .find(|choice| choice.name == name)
        .unwrap_or_else(|| panic!("{name} is known on {platform:?}"))
    }

    #[test]
    fn every_known_program_opens_the_link() {
        for platform in PLATFORMS {
            for kind in LinkKind::ALL {
                let known = known_programs(platform, kind);
                let at_least = match kind {
                    LinkKind::Web => 5,
                    LinkKind::Image => 3,
                    LinkKind::File => 3,
                    LinkKind::FileLine => 1,
                    LinkKind::Executable => usize::from(platform != Platform::Windows),
                    LinkKind::Folder => 0,
                };
                assert!(known.len() >= at_least, "{platform:?} {kind:?}");
                let mut names: Vec<&str> = known.iter().map(|program| program.name).collect();
                names.sort_unstable();
                names.dedup();
                assert_eq!(names.len(), known.len(), "{platform:?} {kind:?}");
                let target = match link(kind) {
                    OpenItem::Address(address) => address,
                    OpenItem::File { path, .. } => path.to_str().unwrap(),
                };
                for program in known {
                    let place = match kind {
                        LinkKind::File | LinkKind::FileLine => OpenPlace::Window,
                        LinkKind::Executable => OpenPlace::SplitDown,
                        _ => OpenPlace::Detached,
                    };
                    assert_eq!(program.place, place, "{program:?}");
                    for wanted in program.programs {
                        let choice = program.choice(platform, wanted);
                        let argv = run(kind, &choice);
                        let count = argv.iter().filter(|word| word.contains(target)).count();
                        assert_eq!(count, 1, "{choice:?}: {argv:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_commands_of_known_programs() {
        let linux = |kind, name, program| run(kind, &choice(Platform::Linux, kind, name, program));
        assert_eq!(
            linux(LinkKind::Web, "Microsoft Edge", "microsoft-edge"),
            ["microsoft-edge", ADDRESS]
        );
        assert_eq!(
            linux(LinkKind::Image, "Eye of GNOME", "eog"),
            ["eog", "/a b/c.png"]
        );
        // Not `glow -t`: it conflicts with `pager: true` of the settings of Glow.
        assert_eq!(
            linux(LinkKind::File, "Glow (Markdown)", "glow"),
            ["glow", "-p", "/a b/c.md"]
        );
        assert_eq!(
            linux(LinkKind::File, "bat", "batcat"),
            ["batcat", "--paging=always", "/a b/c.md"]
        );
        // `-+F`: a short file stays open when `LESS` has `-F`.
        assert_eq!(
            linux(LinkKind::FileLine, "less", "less"),
            ["less", "-+F", "+3", "/a b/c.md"]
        );
        let edge = r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe";
        assert_eq!(
            run(
                LinkKind::Web,
                &choice(Platform::Windows, LinkKind::Web, "Microsoft Edge", edge)
            ),
            [edge, ADDRESS]
        );
    }

    #[test]
    fn an_app_of_macos_opens_through_its_bundle() {
        let chrome = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
        let found = choice(Platform::MacOs, LinkKind::Web, "Google Chrome", chrome);
        assert_eq!(
            found.command,
            "open -a '/Applications/Google Chrome.app' {url}"
        );
        assert_eq!(
            run(LinkKind::Web, &found),
            ["open", "-a", "/Applications/Google Chrome.app", ADDRESS]
        );
        // The user chooses the app.
        for program in [
            "/Applications/Google Chrome.app",
            "/Applications/Google Chrome.app/",
            chrome,
        ] {
            assert_eq!(
                program_for_path(Platform::MacOs, LinkKind::Web, program),
                Some(found.clone()),
                "{program}"
            );
        }
        // An app in another place is the same app.
        assert_eq!(
            program_for_path(
                Platform::MacOs,
                LinkKind::Web,
                "/Users/a/Applications/Firefox.app"
            )
            .map(|choice| choice.command),
            Some("open -a /Users/a/Applications/Firefox.app {url}".into())
        );
        // An app that is not known.
        assert_eq!(
            chosen_command(Platform::MacOs, "/Applications/My App.app"),
            "open -a '/Applications/My App.app'"
        );
        assert_eq!(
            chosen_command(Platform::MacOs, "/usr/local/bin/view"),
            "/usr/local/bin/view"
        );
        assert_eq!(
            chosen_command(Platform::Linux, "/opt/my app.app"),
            "'/opt/my app.app'"
        );
    }

    #[test]
    fn installed_programs_use_the_first_program_found() {
        let found = installed_programs(Platform::Linux, LinkKind::Web, |program| match program {
            "firefox" | "chromium-browser" => ProgramState::Found,
            "opera" => ProgramState::NotExecutable,
            _ => ProgramState::Missing,
        });
        let commands: Vec<(&str, &str)> = found
            .iter()
            .map(|choice| (choice.name, choice.command.as_str()))
            .collect();
        assert_eq!(
            commands,
            [
                ("Firefox", "firefox {url}"),
                ("Chromium", "chromium-browser {url}")
            ]
        );
        assert_eq!(found[0].open(), "program");
        let looked_for = programs_to_find(Platform::Linux, LinkKind::Web);
        assert!(looked_for.contains(&"chromium-browser".to_owned()));
    }

    #[test]
    fn a_program_in_the_home_directory_gets_its_full_path() {
        let home = etcetera::home_dir().unwrap().to_string_lossy().into_owned();
        let programs = programs_to_find(Platform::Windows, LinkKind::Web);
        assert!(!programs.iter().any(|p| p.starts_with('~')), "{programs:?}");
        assert!(
            programs
                .iter()
                .any(|p| p.starts_with(&home) && p.ends_with("chrome.exe")),
            "{programs:?}"
        );
    }

    #[test]
    #[cfg_attr(windows, ignore = "a home folder of macOS has no backslashes")]
    fn a_mac_app_in_the_applications_folder_of_the_user_opens_through_its_bundle() {
        let home = etcetera::home_dir().unwrap().to_string_lossy().into_owned();
        let firefox = format!("{home}/Applications/Firefox.app/Contents/MacOS/firefox");
        let found = installed_programs(Platform::MacOs, LinkKind::Web, |program| {
            if program == firefox {
                ProgramState::Found
            } else {
                ProgramState::Missing
            }
        });
        let commands: Vec<&str> = found.iter().map(|c| c.command.as_str()).collect();
        assert_eq!(
            commands,
            [format!(
                "open -a {} {{url}}",
                program_command(&format!("{home}/Applications/Firefox.app"))
            )]
        );
    }

    #[test]
    fn the_command_of_a_known_program_has_its_name() {
        for platform in PLATFORMS {
            for kind in LinkKind::ALL {
                for known in known_programs(platform, kind) {
                    for program in candidates(known.programs) {
                        let command = known.choice(platform, &program).command;
                        assert_eq!(
                            describe_command(platform, kind, &command),
                            known.name,
                            "{platform:?} {command}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_custom_command_shows_its_program_and_arguments() {
        for (kind, command, expected) in [
            (
                LinkKind::Web,
                "firefox --new-window {url}",
                "firefox --new-window",
            ),
            // Known, but for another kind.
            (LinkKind::Image, "firefox {path}", "firefox"),
            (
                LinkKind::File,
                "/usr/local/bin/glow -p {path}",
                "/usr/local/bin/glow -p",
            ),
            (LinkKind::FileLine, "ed +{line}:{column} {path}", "ed"),
            (LinkKind::FileLine, "ed {path}:{line}:{column}", "ed"),
            (
                LinkKind::Image,
                "'/opt/view/my viewer'",
                "/opt/view/my viewer",
            ),
            // A placeholder in a word that says more.
            (LinkKind::Image, "view --file={path}", "view --file={path}"),
            (
                LinkKind::File,
                "sh -c 'less {path}' sh",
                "sh -c less {path} sh",
            ),
            // A draft that does not parse, or that has no program.
            (LinkKind::File, "less '{path}", "less '{path}"),
            (LinkKind::File, "{path}", "{path}"),
        ] {
            assert_eq!(
                describe_command(Platform::Linux, kind, command),
                expected,
                "{command}"
            );
        }
    }

    #[test]
    fn a_chosen_program_that_is_known_gets_its_arguments() {
        assert_eq!(
            program_for_path(Platform::Linux, LinkKind::File, "/home/a/bin/glow"),
            Some(ProgramChoice {
                name: "Glow (Markdown)",
                command: "/home/a/bin/glow -p {path}".into(),
                place: OpenPlace::Window,
            })
        );
        let glow = program_for_path(Platform::Linux, LinkKind::File, "/x/glow").unwrap();
        assert_eq!(glow.open(), "window");
        let edge = r"D:\Edge\msedge.exe";
        assert_eq!(
            program_for_path(Platform::Windows, LinkKind::Web, edge).map(|choice| choice.command),
            Some(format!("'{edge}' {{url}}"))
        );
        assert_eq!(
            program_for_path(Platform::Linux, LinkKind::Web, "/usr/bin/glow"),
            None,
            "not for this kind"
        );
        assert_eq!(
            program_for_path(Platform::Linux, LinkKind::Folder, "/usr/bin/nautilus"),
            None
        );
    }
}
