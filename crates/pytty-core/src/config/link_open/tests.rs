use std::path::{Path, PathBuf};

use super::*;
use crate::action::Platform;

/// The configuration of the plan: pages of AMD in Edge, images in eog, Markdown in glow in a
/// window, other files in the editor.
const EXAMPLE: &str = r#"
[links]
editor = "code --goto {path}:{line}:{column}"

[[links.open]]
name = "AMD GitHub"
kind = "web"
pattern = "https://github.com/AMD-*"
open = "program"
program = "microsoft-edge {url}"

[[links.open]]
name = "Images"
kind = "image"
open = "program"
program = "eog {path}"

[[links.open]]
name = "Markdown"
kind = "file"
pattern = "*.md"
open = "window"
program = "glow -p {path}"
"#;

fn config(toml: &str) -> Config {
    let config = Config::from_toml(toml).unwrap();
    assert_eq!(config.diagnostics(Platform::Linux), [], "{toml}");
    config
}

/// A config with one rule that opens the links of `kind` that match `pattern` in `viewer`.
fn rule(kind: &str, pattern: &str) -> Config {
    config(&format!(
        "[[links.open]]\nkind = \"{kind}\"\npattern = '{pattern}'\nprogram = \"viewer\"\n"
    ))
}

fn file(path: &Path) -> OpenItem<'_> {
    OpenItem::File {
        path,
        line: None,
        column: None,
        directory: false,
        executable: false,
    }
}

fn folder(path: &Path) -> OpenItem<'_> {
    OpenItem::File {
        path,
        line: None,
        column: None,
        directory: true,
        executable: false,
    }
}

fn at(path: &Path, line: u32, column: Option<u32>) -> OpenItem<'_> {
    OpenItem::File {
        path,
        line: Some(line),
        column,
        directory: false,
        executable: false,
    }
}

fn words(argv: &[&str]) -> Vec<String> {
    argv.iter().map(|word| (*word).to_owned()).collect()
}

fn command(argv: &[&str], place: OpenPlace) -> OpenWith {
    command_with_exit(argv, place, LinkExit::Close)
}

fn command_with_exit(argv: &[&str], place: OpenPlace, on_exit: LinkExit) -> OpenWith {
    OpenWith::Command {
        argv: words(argv),
        place,
        on_exit,
    }
}

fn editor(argv: &[&str]) -> OpenWith {
    OpenWith::Editor { argv: words(argv) }
}

fn detached(argv: &[&str]) -> OpenWith {
    command(argv, OpenPlace::Detached)
}

fn opens_address(config: &Config, address: &str) -> bool {
    config.open_with(&OpenItem::Address(address)) == detached(&["viewer", address])
}

fn opens_file(config: &Config, path: &str) -> bool {
    config.open_with(&file(Path::new(path))) == detached(&["viewer", path])
}

fn opens_folder(config: &Config, path: &str) -> bool {
    config.open_with(&folder(Path::new(path))) == detached(&["viewer", path])
}

fn home() -> PathBuf {
    etcetera::home_dir().unwrap()
}

#[test]
fn the_example_of_the_plan() {
    let config = config(EXAMPLE);
    let url = "https://github.com/AMD-AGI/spur/pull/1";
    assert_eq!(
        config.open_with(&OpenItem::Address(url)),
        detached(&["microsoft-edge", url])
    );
    assert_eq!(
        config.open_with(&OpenItem::Address("https://example.com/")),
        OpenWith::System,
        "other pages open in the system's browser"
    );
    assert_eq!(
        config.open_with(&file(Path::new("/tmp/My Pictures/a.PNG"))),
        detached(&["eog", "/tmp/My Pictures/a.PNG"])
    );
    let note = Path::new("/home/user/notes/result.md");
    assert_eq!(
        config.open_with(&file(note)),
        command(
            &["glow", "-p", "/home/user/notes/result.md"],
            OpenPlace::Window
        )
    );
    assert_eq!(
        config.open_with(&at(note, 7, None)),
        editor(&["code", "--goto", "/home/user/notes/result.md:7:1"]),
        "a line is for the editor"
    );
    assert_eq!(
        config.open_with(&file(Path::new("/src/main.rs"))),
        editor(&["code", "--goto", "/src/main.rs:1:1"])
    );
    assert_eq!(
        config.open_with(&folder(Path::new("/home/user/notes"))),
        OpenWith::FileManager
    );
}

#[test]
fn defaults_without_a_rule() {
    let path = Path::new("/a b/c.rs");
    let image = Path::new("/a b/c.png");
    let folder_path = Path::new("/a b");

    let none = Config::default();
    for item in [
        OpenItem::Address("https://example.com"),
        OpenItem::Address("mailto:a@example.com"),
        file(path),
        file(image),
        at(path, 3, None),
    ] {
        assert_eq!(none.open_with(&item), OpenWith::System, "{item:?}");
    }
    assert_eq!(none.open_with(&folder(folder_path)), OpenWith::FileManager);

    let code = config("[links]\neditor = \"code --goto {path}:{line}:{column}\"\n");
    assert_eq!(
        code.open_with(&at(path, 3, Some(7))),
        editor(&["code", "--goto", "/a b/c.rs:3:7"])
    );
    assert_eq!(
        code.open_with(&file(path)),
        editor(&["code", "--goto", "/a b/c.rs:1:1"])
    );
    assert_eq!(code.open_with(&file(image)), OpenWith::System);
    assert_eq!(code.open_with(&folder(folder_path)), OpenWith::FileManager);
    assert_eq!(
        code.open_with(&OpenItem::Address("https://example.com")),
        OpenWith::System
    );

    let vim = config("[links]\neditor = \"nvim +{line}\"\neditor_in_terminal = true\n");
    assert_eq!(
        vim.open_with(&at(path, 3, None)),
        editor(&["nvim", "+3", "/a b/c.rs"])
    );
}

#[test]
fn the_first_rule_that_matches_wins() {
    let config = config(
        r#"
        [[links.open]]
        kind = "web"
        pattern = "https://github.com/AMD-*"
        program = "first"
        [[links.open]]
        kind = "web"
        pattern = "https://github.com/*"
        program = "second"
        [[links.open]]
        kind = "web"
        open = "system"
        [[links.open]]
        kind = "web"
        program = "never"
        "#,
    );
    let argv = |url: &str| match config.open_with(&OpenItem::Address(url)) {
        OpenWith::Command { argv, .. } => argv[0].clone(),
        other => format!("{other:?}"),
    };
    assert_eq!(argv("https://github.com/AMD-AGI"), "first");
    assert_eq!(argv("https://github.com/perkelelabs/pytty"), "second");
    assert_eq!(argv("https://example.com"), "System");
}

#[test]
fn a_rule_for_executable_files() {
    let config = config(
        r#"
        [links]
        editor = "code {path}"
        [[links.open]]
        kind = "file"
        pattern = "*.sh"
        open = "split_down"
        program = "bash {path}"
        [[links.open]]
        kind = "executable"
        open = "split_down"
        program = "env {path}"
        "#,
    );
    let open = |path: &str, executable| {
        config.open_with(&OpenItem::File {
            path: Path::new(path),
            line: None,
            column: None,
            directory: false,
            executable,
        })
    };
    assert_eq!(
        open("/bin/tool", true),
        command(&["env", "/bin/tool"], OpenPlace::SplitDown)
    );
    assert_eq!(open("/bin/tool", false), editor(&["code", "/bin/tool"]));
    // An executable file is a file too: the first rule wins.
    assert_eq!(
        open("/x.sh", true),
        command(&["bash", "/x.sh"], OpenPlace::SplitDown)
    );
    assert!(config.opens_executables());
}

#[test]
fn each_way_to_open() {
    let config = config(
        r#"
        [links]
        editor = "code {path}"
        [[links.open]]
        kind = "file"
        pattern = "*.a"
        open = "system"
        [[links.open]]
        kind = "file"
        pattern = "*.b"
        open = "file_manager"
        [[links.open]]
        kind = "file"
        pattern = "*.c"
        open = "program"
        program = "viewer"
        [[links.open]]
        kind = "file"
        pattern = "*.d"
        open = "window"
        program = "viewer"
        [[links.open]]
        kind = "file"
        pattern = "*.e"
        open = "tab"
        program = "viewer"
        [[links.open]]
        kind = "image"
        open = "editor"
        [[links.open]]
        kind = "folder"
        open = "editor"
        "#,
    );
    let open = |path: &str| config.open_with(&file(Path::new(path)));
    assert_eq!(open("/x.a"), OpenWith::System);
    assert_eq!(open("/x.b"), OpenWith::FileManager);
    assert_eq!(open("/x.c"), detached(&["viewer", "/x.c"]));
    assert_eq!(
        open("/x.d"),
        command(&["viewer", "/x.d"], OpenPlace::Window)
    );
    assert_eq!(open("/x.e"), command(&["viewer", "/x.e"], OpenPlace::Tab));
    assert_eq!(open("/x.png"), editor(&["code", "/x.png"]));
    assert_eq!(
        config.open_with(&folder(Path::new("/x"))),
        editor(&["code", "/x"])
    );
}

#[test]
fn the_editor_without_a_command_is_the_system_default() {
    for editor in ["", "'code {path}"] {
        let config = config(&format!(
            "[links]\neditor = \"{editor}\"\n[[links.open]]\nkind = \"folder\"\nopen = \"editor\"\n"
        ));
        assert_eq!(
            config.open_with(&folder(Path::new("/x"))),
            OpenWith::System,
            "{editor:?}"
        );
    }
}

#[test]
fn a_rule_without_open_starts_its_program() {
    let config = config("[[links.open]]\nkind = \"image\"\nprogram = \"eog\"\n");
    assert_eq!(
        config.open_with(&file(Path::new("/x.png"))),
        detached(&["eog", "/x.png"])
    );
}

#[test]
fn an_address_pattern_ignores_case_and_matches_the_rest_of_the_path() {
    let amd = rule("web", "https://github.com/AMD-*");
    for address in [
        "https://github.com/AMD-AGI",
        "https://github.com/AMD-AGI/spur/pull/1",
        "https://github.com/amd-agi/x",
        "HTTPS://GitHub.com/AMD-AGI?tab=repositories#top",
        "https://user:secret@github.com/AMD-AGI",
    ] {
        assert!(opens_address(&amd, address), "{address}");
    }
    for address in [
        "https://github.com/other/AMD-x",
        "http://github.com/AMD-AGI",
        "https://github.com.example.com/AMD-AGI",
        "https://github.com@example.com/AMD-AGI",
        "https://example.com/https://github.com/AMD-AGI",
        "https://github.com/",
    ] {
        assert!(!opens_address(&amd, address), "{address}");
    }

    let repositories = rule("web", "https://github.com/AMD-*/*");
    assert!(opens_address(
        &repositories,
        "https://github.com/AMD-AGI/spur/pull/1"
    ));
    assert!(!opens_address(&repositories, "https://github.com/AMD-AGI"));
}

#[test]
fn the_host_of_an_address_pattern_does_not_match_the_path() {
    let config = rule("web", "https://*.amd.com/*");
    for address in ["https://x.amd.com/", "https://a.b.AMD.com/c/d?e"] {
        assert!(opens_address(&config, address), "{address}");
    }
    for address in [
        "https://example.com/?q=https://x.amd.com/",
        "https://example.com/x.amd.com/",
        "https://example.com?x.amd.com/",
        "https://example.com#x.amd.com/",
        r"https://example.com\x.amd.com/",
        "https://x.amd.com@example.com/",
        "https://x.amd.com:pass@example.com/",
        "https://amd.com/",
    ] {
        assert!(!opens_address(&config, address), "{address}");
    }
}

#[test]
fn an_address_pattern_without_a_scheme_or_a_path() {
    // No scheme: http and https.
    let any = rule("web", "github.com/AMD-*");
    assert!(opens_address(&any, "https://github.com/AMD-AGI"));
    assert!(opens_address(&any, "http://github.com/AMD-AGI"));
    let star = rule("web", "*://github.com/AMD-*");
    assert!(opens_address(&star, "http://github.com/AMD-AGI"));
    // No path: all pages of the host.
    let host = rule("web", "https://*.amd.com");
    assert!(opens_address(&host, "https://x.amd.com"));
    assert!(opens_address(&host, "https://x.amd.com/a/b"));
    assert!(opens_address(&rule("web", "*"), "https://x.amd.com/a/b"));
    // The path `/` is the front page.
    let front = rule("web", "https://x.com/");
    assert!(opens_address(&front, "https://x.com"));
    assert!(opens_address(&front, "https://x.com/"));
    assert!(!opens_address(&front, "https://x.com/a"));
    // A port is a part of the host.
    let port = rule("web", "http://localhost:80*/");
    assert!(opens_address(&port, "http://localhost:8080"));
    assert!(!opens_address(&port, "http://localhost"));
}

#[test]
fn a_web_rule_is_only_for_http_and_https() {
    let config = config("[[links.open]]\nkind = \"web\"\nprogram = \"viewer\"\n");
    for address in ["http://x.com", "HTTPS://x.com/y"] {
        assert!(opens_address(&config, address), "{address}");
    }
    for address in [
        "mailto:a@x.com",
        "ftp://x.com/y",
        "file:///etc/hosts",
        "issue:42",
        "https:x.com",
        "",
        "-x://y",
    ] {
        assert_eq!(
            config.open_with(&OpenItem::Address(address)),
            OpenWith::System,
            "{address}"
        );
    }
    assert_eq!(
        config.open_with(&file(Path::new("/x"))),
        OpenWith::System,
        "a web rule opens no file"
    );
}

#[test]
fn a_file_pattern_without_a_slash_is_the_name() {
    let config = rule("file", "*.md");
    assert!(opens_file(&config, "/a/b/c.md"));
    assert!(!opens_file(&config, "/a/b.md/c"));
    assert!(!opens_file(&config, "/a/b.mdx"));
    assert!(!opens_file(&config, "/a/b.MD"), "the case counts");
    let name = rule("file", "Makefile");
    assert!(opens_file(&name, "/a/Makefile"));
    assert!(!opens_file(&name, "/a/Makefile.in"));
    let several = rule("file", "*.{md,txt}");
    assert!(opens_file(&several, "/a/b.txt"));
}

#[test]
fn a_file_pattern_with_a_slash_is_the_full_path() {
    let home = home();
    let in_home = |path: &str| home.join(path).to_string_lossy().into_owned();
    let notes = rule("file", "~/notes/*.md");
    assert!(opens_file(&notes, &in_home("notes/a.md")));
    assert!(!opens_file(&notes, &in_home("notes/b/a.md")));
    assert!(!opens_file(&notes, "/srv/notes/a.md"));
    let all = rule("file", "~/notes/**");
    assert!(opens_file(&all, &in_home("notes/a.md")));
    assert!(opens_file(&all, &in_home("notes/b/a.md")));
    let anywhere = rule("file", "**/notes/*.md");
    assert!(opens_file(&anywhere, "/srv/notes/a.md"));
    let absolute = rule("file", "/etc/*.conf");
    assert!(opens_file(&absolute, "/etc/a.conf"));
    assert!(!opens_file(&absolute, "/srv/etc/a.conf"));
}

#[test]
fn a_path_with_dots_matches_the_place_that_it_names() {
    let config = rule("file", "/etc/*.conf");
    assert!(opens_file(&config, "/etc/x/../a.conf"));
    assert!(opens_file(&config, "/etc/./a.conf"));
    assert!(!opens_file(&config, "/etc/../a.conf"));
}

#[test]
fn a_folder_pattern() {
    let home = home();
    let in_home = |path: &str| home.join(path).to_string_lossy().into_owned();
    for pattern in ["~/daybook", "~/daybook/"] {
        let config = rule("folder", pattern);
        assert!(opens_folder(&config, &in_home("daybook")), "{pattern}");
        assert!(opens_folder(&config, &in_home("daybook/")), "{pattern}");
        assert!(!opens_folder(&config, &in_home("daybook/pytty")));
    }
    let name = rule("folder", "daybook");
    assert!(opens_folder(&name, "/srv/daybook"));
    assert!(!opens_folder(&name, "/srv/daybook/pytty"));
    let tree = rule("folder", "~/daybook/**");
    assert!(opens_folder(&tree, &in_home("daybook")), "the folder too");
    assert!(opens_folder(&tree, &in_home("daybook/pytty")));
    assert!(!opens_file(&name, "/srv/daybook"), "not a file");
    for pattern in ["~", "~/"] {
        let config = rule("folder", pattern);
        assert!(opens_folder(&config, &in_home("")), "{pattern}");
        assert!(!opens_folder(&config, &in_home("daybook")), "{pattern}");
    }
}

#[test]
fn an_image_is_known_by_its_extension() {
    let config = config("[[links.open]]\nkind = \"image\"\nprogram = \"viewer\"\n");
    for extension in [
        "png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "tif", "tiff", "avif", "heic", "ico",
        "jxl", "JPG",
    ] {
        assert!(
            opens_file(&config, &format!("/a/b.{extension}")),
            "{extension}"
        );
    }
    for path in ["/a/png", "/a/.png", "/a/b.png.txt", "/a/b.pdf"] {
        assert!(!opens_file(&config, path), "{path}");
    }
    assert!(!opens_folder(&config, "/a/b.png"), "a folder is no image");
    let screenshots = rule("image", "Screenshot*");
    assert!(opens_file(&screenshots, "/a/Screenshot 1.png"));
    assert!(!opens_file(&screenshots, "/a/b.png"));
}

#[test]
fn each_link_has_one_kind() {
    let config = config(
        r#"
        [[links.open]]
        kind = "file"
        program = "file"
        [[links.open]]
        kind = "file_line"
        program = "file_line"
        [[links.open]]
        kind = "image"
        program = "image"
        [[links.open]]
        kind = "folder"
        program = "folder"
        [[links.open]]
        kind = "web"
        program = "web"
        "#,
    );
    let kind = |item: OpenItem| match config.open_with(&item) {
        OpenWith::Command { argv, .. } => argv[0].clone(),
        other => format!("{other:?}"),
    };
    let (text, image) = (Path::new("/a.rs"), Path::new("/a.svg"));
    assert_eq!(kind(file(text)), "file");
    assert_eq!(kind(at(text, 3, None)), "file_line");
    assert_eq!(kind(file(image)), "image");
    assert_eq!(kind(at(image, 3, None)), "file_line", "a line is for text");
    assert_eq!(kind(folder(text)), "folder");
    assert_eq!(
        kind(OpenItem::File {
            path: image,
            line: Some(3),
            column: None,
            directory: true,
            executable: false,
        }),
        "folder"
    );
    assert_eq!(kind(OpenItem::Address("https://x.com")), "web");
}

#[test]
fn placeholders_fill_the_arguments() {
    let open = |kind: &str, program: &str, item: OpenItem| {
        let config = config(&format!(
            "[[links.open]]\nkind = \"{kind}\"\nprogram = \"{program}\"\n"
        ));
        match config.open_with(&item) {
            OpenWith::Command { argv, .. } => argv,
            other => panic!("{other:?}"),
        }
    };
    let path = Path::new("/a b/{line} $(c); 'd.rs");
    let shown = "/a b/{line} $(c); 'd.rs";
    assert_eq!(
        open("file_line", "ed +{line}:{column} {path}", at(path, 3, None)),
        ["ed", "+3:1", shown],
        "one argument, and the path is not read for placeholders"
    );
    assert_eq!(
        open("file_line", "ed --at={path}:{line}", at(path, 3, None)),
        ["ed", &format!("--at={shown}:3")]
    );
    assert_eq!(
        open("file_line", "ed +{line}", at(path, 3, None)),
        ["ed", "+3", shown],
        "the path goes at the end"
    );
    assert_eq!(open("file", "ed -p", file(path)), ["ed", "-p", shown]);
    assert_eq!(
        open("file", "ed +{line} '{path}' 'x y'", file(path)),
        ["ed", "+1", shown, "x y"]
    );
    let url = "https://x.com/{path}/{line} a";
    let item = OpenItem::Address(url);
    assert_eq!(
        open("web", "edge --app={url}", item),
        ["edge", &format!("--app={url}")]
    );
    assert_eq!(open("web", "edge --new", item), ["edge", "--new", url]);
    assert_eq!(
        open("web", "'/opt/My Edge/edge' {url}", item),
        ["/opt/My Edge/edge", url]
    );
}

#[test]
fn reports_bad_rules_with_their_place() {
    let cases = [
        ("pattern = \"[\"", "pattern", "unclosed character class"),
        ("pattern = \"ftp://x/*\"", "pattern", "https://"),
        (
            "kind = \"file\"\npattern = \"[\"",
            "pattern",
            "unclosed character class",
        ),
        (
            "kind = \"file\"\npattern = \"notes/*.md\"",
            "pattern",
            "full path",
        ),
        (
            "kind = \"file\"\npattern = \"~/notes/\"",
            "pattern",
            "~/notes/**",
        ),
        ("kind = \"file\"\npattern = \"*.svg\"", "pattern", "Image"),
        ("program = \"\"", "program", "Select the program"),
        ("program = \"  \"", "program", "Select the program"),
        ("program = \"'eog {url}\"", "program", "quote"),
        ("program = \"'' {url}\"", "program", "no program"),
        ("program = \"{url}\"", "program", "name of a program"),
        ("program = \"edge {path}\"", "program", "{path}"),
        ("program = \"edge {line}\"", "program", "{line}"),
        (
            "kind = \"file\"\nprogram = \"eog {url}\"",
            "program",
            "{url}",
        ),
        ("open = \"system\"", "program", "not used"),
        ("on_exit = \"stay\"", "on_exit", "window, tab or split pane"),
        ("open = \"editor\"", "open", "web address"),
        ("open = \"file_manager\"", "open", "web address"),
    ];
    for (lines, field, words) in cases {
        let program = if lines.contains("program =") {
            ""
        } else {
            "program = \"viewer\"\n"
        };
        let toml = format!("# a comment\n[[links.open]]\n{program}{lines}\n");
        let parsed = Config::from_toml(&toml).unwrap();
        let problems = parsed.diagnostics(Platform::Linux);
        let found = problems
            .iter()
            .find(|p| p.key.as_deref() == Some(&format!("links.open.0.{field}")))
            .unwrap_or_else(|| panic!("{lines}: {problems:?}"));
        assert!(found.message.contains(words), "{lines}: {found}");
        let line = toml.lines().position(|l| l.starts_with(field)).unwrap_or(1);
        assert_eq!(found.line, Some(line as u32 + 1), "{lines}: {found}");
        assert!(found.column.is_some(), "{lines}");
        // The rule is not used.
        assert_eq!(
            parsed.open_with(&OpenItem::Address("https://x.com")),
            OpenWith::System,
            "{lines}"
        );
        assert_eq!(
            parsed.open_with(&file(Path::new("/notes/a.md"))),
            OpenWith::System,
            "{lines}"
        );
    }
}

#[test]
fn a_program_is_necessary_for_each_place() {
    for open in ["program", "window", "tab", "split_right", "split_down"] {
        let toml = format!("[[links.open]]\nkind = \"file\"\nopen = \"{open}\"\n");
        let problems = Config::from_toml(&toml).unwrap().link_open_diagnostics();
        assert_eq!(problems.len(), 1, "{open}");
        assert_eq!(problems[0].key.as_deref(), Some("links.open.0.program"));
        assert_eq!((problems[0].line, problems[0].column), (Some(1), Some(1)));
    }
}

#[test]
fn on_exit_is_rejected_for_non_pane_openers() {
    for open in ["system", "editor", "file_manager"] {
        let toml =
            format!("[[links.open]]\nkind = \"file\"\nopen = \"{open}\"\non_exit = \"stay\"\n");
        let problems = Config::from_toml(&toml).unwrap().link_open_diagnostics();
        assert_eq!(problems.len(), 1, "{open}: {problems:?}");
        assert_eq!(problems[0].key.as_deref(), Some("links.open.0.on_exit"));
        assert!(problems[0].message.contains("not used"), "{problems:?}");
    }
}

#[test]
fn splits_and_on_exit_configure_the_opened_pane() {
    let parsed = config(
        r#"
        [[links.open]]
        kind = "file"
        pattern = "/tmp/*.sh"
        open = "split_down"
        program = "bash {path}"
        on_exit = "shell"

        [[links.open]]
        kind = "file"
        pattern = "*.log"
        open = "split_right"
        program = "less {path}"
        on_exit = "stay"
        "#,
    );
    assert_eq!(
        parsed.open_with(&file(Path::new("/tmp/fix.sh"))),
        command_with_exit(
            &["bash", "/tmp/fix.sh"],
            OpenPlace::SplitDown,
            LinkExit::Shell,
        )
    );
    assert_eq!(
        parsed.open_with(&file(Path::new("/var/log/app.log"))),
        command_with_exit(
            &["less", "/var/log/app.log"],
            OpenPlace::SplitRight,
            LinkExit::Stay,
        )
    );
}

#[test]
fn a_bad_rule_does_not_stop_the_next_one() {
    let parsed = Config::from_toml(
        r#"
        [[links.open]]
        kind = "web"
        pattern = "["
        program = "first"
        [[links.open]]
        kind = "web"
        program = "second"
        colour = "red"
        [[links.open]]
        kind = "web"
        program = "third"
        [[links.open]]
        kind = "nothing"
        program = "fourth"
        "#,
    )
    .unwrap();
    assert_eq!(
        parsed.open_with(&OpenItem::Address("https://x.com")),
        detached(&["third", "https://x.com"])
    );
    let problems: Vec<(String, Option<u32>)> = parsed
        .diagnostics(Platform::Linux)
        .into_iter()
        .map(|p| (p.key.unwrap_or_default(), p.line))
        .collect();
    assert_eq!(
        problems,
        [
            ("links.open.1.colour".to_owned(), Some(9)),
            ("links.open.3.kind".to_owned(), Some(14)),
            ("links.open.0.pattern".to_owned(), Some(4)),
        ]
    );
}

#[test]
fn the_rules_compile_once() {
    let config = config(EXAMPLE);
    let first: *const CompiledOpen = config.source.open(&config);
    config.open_with(&OpenItem::Address("https://x.com"));
    let second: *const CompiledOpen = config.source.open(&config);
    assert_eq!(first, second);
}
