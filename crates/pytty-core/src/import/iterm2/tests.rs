use std::path::{Path, PathBuf};

use super::*;
use crate::config::Appearance;
use crate::config::{Config, PercentOrCount};

/// Synthetic preferences (no real user data): a default profile and a "Prod" profile with
/// a hotkey window, plus a dynamic profile inheriting from Prod.
fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/iterm2")
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pytty-iterm2-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The fixture as a binary plist, the format iTerm2 writes.
fn binary_sources(dir: &Path) -> Sources {
    let xml = fixture().join("com.googlecode.iterm2.plist");
    let binary = dir.join("com.googlecode.iterm2.plist");
    Value::from_file(&xml)
        .unwrap()
        .to_file_binary(&binary)
        .unwrap();
    Sources {
        plist: Some(binary),
        dynamic_profiles: Some(fixture().join("DynamicProfiles")),
    }
}

#[test]
fn imports_profiles_and_settings() {
    let dir = temp_dir("full");
    let config_path = dir.join("config.toml");
    let plan = plan(&binary_sources(&dir), &config_path).unwrap();
    assert_eq!(plan.profiles, ["Default", "Prod", "Dyn"]);
    assert_eq!(
        plan.triggers, 4,
        "highlight, notify, and send text for Prod and Dyn (inherited)"
    );
    assert_eq!(plan.link_rules, 1);
    let config = plan.apply().unwrap();

    assert_eq!(config.default_profile.as_deref(), Some("Default"));
    assert_eq!(config.theme.dark, "pytty-dark");
    assert_eq!(config.theme.light, "pytty-light");
    assert!(plan.scheme_files.is_empty());
    let default = &config.profiles["Default"];
    assert_eq!(default.font_family.as_deref(), Some("Source Code Pro"));
    assert_eq!(default.font_size, Some(13.0));
    assert_eq!(default.dark_theme, None);
    assert_eq!(default.light_theme, None);
    let prod = &config.profiles["Prod"];
    assert_eq!(
        prod.command.as_deref(),
        Some(&["ssh".to_owned(), "prod.example.com".to_owned()][..])
    );
    assert_eq!(prod.cwd.as_deref(), Some("/tmp"));
    assert_eq!(prod.badge.as_deref(), Some("PROD"));
    assert_eq!(prod.dark_theme, None);
    assert_eq!(prod.light_theme, None);
    assert_eq!(prod.when.len(), 3, "the {{expression}} rule is skipped");
    assert_eq!(prod.when[0].host.as_deref(), Some("*.prod.example.com"));
    assert_eq!(prod.when[1].user.as_deref(), Some("root"));
    let deploy = &prod.when[2];
    assert_eq!(
        (
            deploy.user.as_deref(),
            deploy.host.as_deref(),
            deploy.cwd.as_deref(),
            deploy.command.as_deref()
        ),
        (Some("deploy"), Some("build"), Some("/srv/*"), Some("make"))
    );
    let dynamic = &config.profiles["Dyn"];
    assert_eq!(dynamic.badge.as_deref(), Some("DYN"));
    assert_eq!(
        dynamic.cwd.as_deref(),
        Some("/tmp"),
        "inherited from its parent Prod"
    );
    assert_eq!(dynamic.command, None, "its own Custom Command = No wins");

    // Global settings from the default profile and iTerm2's preferences.
    assert_eq!(config.terminal.cursor_style.as_str(), "bar");
    assert!(config.terminal.cursor_blink);
    assert_eq!(config.terminal.option_as_alt.as_str(), "left");
    assert!((config.window.opacity - 0.9).abs() < 1e-6);
    assert!(config.window.blur);
    assert_eq!((config.window.columns, config.window.rows), (120, 40));
    assert!(!config.font.ligatures);
    assert!((config.font.line_height - 1.2).abs() < 1e-6);
    assert_eq!(config.notifications.bell.as_str(), "visual");
    assert!(!config.clipboard.copy_on_select);
    assert!(!config.window.confirm_close);
    assert_eq!(config.hotkey.shortcut, "ctrl+grave");
    assert_eq!(config.hotkey.position.as_str(), "top");
    assert_eq!(config.hotkey.height, Some(PercentOrCount::Percent(50)));
    assert_eq!(config.hotkey.profile.as_deref(), Some("Prod"));
    assert!(config.hotkey.all_workspaces);

    // Triggers and link rules.
    let triggers = config.triggers();
    assert!(matches!(
        triggers[0].action,
        crate::config::TriggerAction::Highlight {
            text_color: Some(_),
            ..
        }
    ));
    assert_eq!(
        triggers[1].action,
        crate::config::TriggerAction::Notify {
            body: "done $1".into()
        }
    );
    assert!(triggers[1].instant);
    assert_eq!(triggers[2].profile.as_deref(), Some("Prod"));
    assert_eq!(
        config.links.rules[0].url.as_deref(),
        Some("https://jira.example.com/browse/$0")
    );

    // Colours: built-in pytty-dark / pytty-light themes resolve without problems.
    let (theme, problems) = config.appearance_theme(Appearance::Dark, None);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(
        theme.background,
        crate::config::builtin_scheme("pytty-dark")
            .unwrap()
            .theme(Appearance::Dark)
            .background
    );
    let (prod_light, problems) = config.appearance_theme(Appearance::Light, Some("Prod"));
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(
        prod_light.background,
        crate::config::builtin_scheme("pytty-light")
            .unwrap()
            .theme(Appearance::Light)
            .background
    );
    assert!(
        config
            .diagnostics(crate::action::Platform::MacOs)
            .is_empty(),
        "{:?}",
        config.diagnostics(crate::action::Platform::MacOs)
    );

    // What could not be imported is reported.
    let table = plan.skipped_table();
    for expected in [
        "Scrollback Lines",
        "\"Source Code Pro\": check it",
        "reuses the current pane",
        "ScriptTrigger",
        "session.name",
        "Run",
        "Hotkey",
    ] {
        assert!(
            table.contains(expected),
            "{expected} missing from:\n{table}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn keeps_the_users_file_and_never_writes_iterm2s() {
    let dir = temp_dir("existing");
    let config_path = dir.join("config.toml");
    let mine = "# my settings\n[font]\nsize = 15.0   # big\n\n[profiles.Dyn]\nbadge = \"MINE\"\n";
    std::fs::write(&config_path, mine).unwrap();
    let sources = binary_sources(&dir);
    let plist = sources.plist.clone().unwrap();
    let before = std::fs::read(&plist).unwrap();

    let plan = plan(&sources, &config_path).unwrap();
    assert!(
        plan.new_text
            .starts_with("# my settings\ndefault_profile = \"Default\"\n"),
        "{}",
        plan.new_text
    );
    assert!(
        plan.new_text.contains("\n[font]\nsize = 15.0   # big\n"),
        "{}",
        plan.new_text
    );
    let font = plan.new_text.find("[font]").unwrap();
    assert!(
        plan.new_text.find("[profiles.Prod]").unwrap() > font,
        "new tables come after the user's"
    );
    assert!(
        plan.skipped
            .iter()
            .any(|s| s.profile.as_deref() == Some("Dyn") && s.setting == "profile")
    );
    let diff = plan.diff();
    assert!(diff.contains("+default_profile = \"Default\""), "{diff}");
    assert!(diff.contains("+dark = \"pytty-dark\""), "{diff}");
    assert!(diff.contains("+light = \"pytty-light\""), "{diff}");
    assert!(plan.scheme_files.is_empty());
    assert_eq!(
        std::fs::read_to_string(&config_path).unwrap(),
        mine,
        "a plan writes nothing"
    );
    plan.apply().unwrap();
    let config = Config::load(&config_path).unwrap();
    assert_eq!(config.profiles["Dyn"].badge.as_deref(), Some("MINE"));
    assert_eq!(
        std::fs::read(&plist).unwrap(),
        before,
        "iTerm2's file is untouched"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// An entry of the user's file that pytty skips does not stop an import, and stays.
#[test]
fn keeps_an_entry_that_pytty_skips() {
    let dir = temp_dir("skipped");
    let config_path = dir.join("config.toml");
    std::fs::write(&config_path, "[hotkey]\nsize = 40\n").unwrap();
    let plan = plan(&binary_sources(&dir), &config_path).unwrap();
    assert!(
        plan.new_text.contains("[hotkey]\nsize = 40\n"),
        "{}",
        plan.new_text
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn nothing_to_import() {
    let dir = temp_dir("empty");
    let err = plan(&Sources::default(), &dir.join("config.toml")).unwrap_err();
    assert!(matches!(err, ImportError::Nothing(_)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn guesses_families_from_postscript_names() {
    for (postscript, family) in [
        ("SourceCodePro-Regular", "Source Code Pro"),
        ("JetBrainsMono-Regular", "JetBrains Mono"),
        ("SFMono-Bold", "SF Mono"),
        ("MesloLGS-NF-Regular", "MesloLGS NF"),
        ("IBMPlexMono", "IBM Plex Mono"),
        ("Menlo-Regular", "Menlo"),
        ("FiraCode-Retina", "Fira Code"),
    ] {
        assert_eq!(family_from_postscript(postscript), family, "{postscript}");
    }
}

#[test]
fn parses_switching_rules_and_parameters() {
    let rule = parse_rule("me@host:/p&vim").unwrap();
    assert_eq!(
        (
            rule.user.as_deref(),
            rule.host.as_deref(),
            rule.path.as_deref(),
            rule.job.as_deref()
        ),
        (Some("me"), Some("host"), Some("/p"), Some("vim"))
    );
    let rule = parse_rule("/just/a/path").unwrap();
    assert_eq!(rule.path.as_deref(), Some("/just/a/path"));
    assert!(parse_rule("{x}").is_none());
    assert_eq!(backrefs(r"open \1 and \0"), "open $1 and $0");
    assert_eq!(
        highlight_colors("{#FFFFFF,#ff0000}"),
        (Some("#ffffff".into()), Some("#ff0000".into()))
    );
    assert_eq!(
        highlight_colors("{,#00ff00_p3}"),
        (None, Some("#00ff00".into()))
    );
    assert_eq!(hotkey_chord("`", 1 << 18).as_deref(), Some("ctrl+grave"));
    assert_eq!(
        hotkey_chord(" ", (1 << 19) | (1 << 20)).as_deref(),
        Some("alt+cmd+space")
    );
}

#[test]
fn imports_global_and_profile_key_maps_and_skips_shadowed_entries() {
    let dir = temp_dir("keymaps");
    let plist_path = dir.join("com.googlecode.iterm2.plist");

    let make_entry = |action: i64, text: &str| {
        let mut d = Dictionary::new();
        d.insert("Action".into(), Value::Integer(action.into()));
        d.insert("Text".into(), Value::String(text.into()));
        Value::Dictionary(d)
    };

    // GlobalKeyMap:
    // - Alt+Left (0xf702-0x80000): Send Escape Sequence "b"
    // - Ctrl+Left (0xf702-0x40000): Ignore (overrides pytty default -> unbind)
    // - Alt+Z (0x7a-0x80000): Ignore (not a pytty default -> skipped)
    let mut global_km = Dictionary::new();
    global_km.insert("0xf702-0x80000".into(), make_entry(10, "b"));
    global_km.insert("0xf702-0x40000".into(), make_entry(13, ""));
    global_km.insert("0x7a-0x80000".into(), make_entry(13, ""));

    // Profile Keyboard Map:
    // - Alt+Left (0xf702-0x80000): Send Escape Sequence "DIFFERENT" (shadowed by GlobalKeyMap -> skipped)
    // - Alt+Backspace (0x7f-0x80000-0x33): Send Hex Code "0x1b 0x7f"
    // - Ctrl+Shift+G (0x67-0x60000): Send Text "git status\r"
    // - Numpad key (0x31-0x200000-0x53): unmapped -> skipped
    // - Unsupported action 28 -> skipped
    let mut profile_km = Dictionary::new();
    profile_km.insert("0xf702-0x80000".into(), make_entry(10, "DIFFERENT"));
    profile_km.insert("0x7f-0x80000-0x33".into(), make_entry(11, "0x1b 0x7f"));
    profile_km.insert("0x67-0x60000".into(), make_entry(12, r"git status\r"));
    profile_km.insert("0x31-0x200000-0x53".into(), make_entry(10, "1"));
    profile_km.insert("0xf703-0x80000".into(), make_entry(28, ""));

    let mut bookmark = Dictionary::new();
    bookmark.insert("Name".into(), Value::String("Dev".into()));
    bookmark.insert("Guid".into(), Value::String("guid-dev".into()));
    bookmark.insert("Keyboard Map".into(), Value::Dictionary(profile_km));

    let mut root = Dictionary::new();
    root.insert(
        "Default Bookmark Guid".into(),
        Value::String("guid-dev".into()),
    );
    root.insert("GlobalKeyMap".into(), Value::Dictionary(global_km));
    root.insert(
        "New Bookmarks".into(),
        Value::Array(vec![Value::Dictionary(bookmark)]),
    );
    Value::Dictionary(root).to_file_binary(&plist_path).unwrap();

    let sources = Sources {
        plist: Some(plist_path),
        dynamic_profiles: None,
    };
    let plan = plan(&sources, &dir.join("config.toml")).unwrap();
    assert_eq!(plan.keybindings, 4, "2 global + 2 profile");
    let config = plan.apply().unwrap();
    assert!(
        config.diagnostics(crate::Platform::MacOs).is_empty(),
        "{:?}",
        config.diagnostics(crate::Platform::MacOs)
    );
    assert_eq!(
        config.keybindings.get("alt+left").map(String::as_str),
        Some("send_escape:b")
    );
    assert_eq!(
        config.keybindings.get("ctrl+left").map(String::as_str),
        Some("unbind")
    );
    let dev_kb = &config.profiles["Dev"].keybindings;
    assert_eq!(
        dev_kb.get("alt+backspace").map(String::as_str),
        Some("send_hex:0x1b 0x7f")
    );
    assert_eq!(
        dev_kb.get("ctrl+shift+g").map(String::as_str),
        Some(r"send_text:git status\r")
    );
    assert!(!dev_kb.contains_key("alt+left"), "shadowed by GlobalKeyMap");
    assert!(plan.skipped.iter().any(|s| s.reason.contains("shadowed")));
    assert!(
        plan.skipped
            .iter()
            .any(|s| s.reason.contains("does not override"))
    );
    assert!(plan.skipped.iter().any(|s| s.reason.contains("action 28")));
    assert!(
        plan.skipped
            .iter()
            .any(|s| s.reason.contains("no shortcut name"))
    );
    let _ = std::fs::remove_dir_all(&dir);
}
