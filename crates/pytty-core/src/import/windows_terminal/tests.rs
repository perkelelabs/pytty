use std::path::{Path, PathBuf};

use super::*;
use crate::config::Config;

/// Synthetic settings (no real user data): three profiles and a hidden one, a custom
/// scheme, 1.21-style actions with ids and old-style bindings.
fn fixture() -> Sources {
    Sources {
        settings: Some(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/windows-terminal/settings.json"),
        ),
    }
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pytty-wt-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A fixed environment, so the result does not depend on the machine.
fn env(name: &str) -> Option<String> {
    match name {
        "SystemRoot" => Some(r"C:\Windows".into()),
        "USERPROFILE" => Some(r"C:\Users\someone".into()),
        _ => None,
    }
}

fn skipped(plan: &ImportPlan, setting: &str) -> Option<String> {
    plan.skipped
        .iter()
        .find(|s| s.setting == setting)
        .map(|s| s.reason.clone())
}

#[test]
fn imports_profiles_schemes_and_settings() {
    let dir = temp_dir("full");
    let config_path = dir.join("config.toml");
    let plan = plan_with_env(&fixture(), &config_path, &env).unwrap();
    assert_eq!(plan.profiles, ["Windows PowerShell", "Ubuntu", "Prod SSH"]);
    let config = plan.apply().unwrap();

    assert_eq!(config.default_profile.as_deref(), Some("Ubuntu"));
    let ps = &config.profiles["Windows PowerShell"];
    assert_eq!(
        ps.command.as_deref(),
        Some(
            &[
                r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe".to_owned(),
                "-NoLogo".to_owned()
            ][..]
        )
    );
    assert_eq!(ps.cwd.as_deref(), Some(r"~\src"));
    assert_eq!(ps.font_family, None, "profiles.defaults is the top level");
    assert_eq!(ps.dark_theme, None);

    let ubuntu = &config.profiles["Ubuntu"];
    assert_eq!(
        ubuntu.command.as_deref(),
        Some(&["wsl.exe".to_owned(), "-d".to_owned(), "Ubuntu".to_owned()][..])
    );
    assert_eq!(ubuntu.font_size, Some(12.5));
    assert_eq!(ubuntu.dark_theme.as_deref(), Some("wt-one-half-dark"));
    assert_eq!(ubuntu.light_theme.as_deref(), Some("wt-one-half-light"));

    let prod = &config.profiles["Prod SSH"];
    assert_eq!(
        prod.command.as_deref(),
        Some(
            &[
                "ssh.exe".to_owned(),
                "-t".to_owned(),
                "deploy@prod.example.com".to_owned(),
                "tmux attach".to_owned()
            ][..]
        )
    );
    assert_eq!(prod.dark_theme.as_deref(), Some("wt-pytty-red"));
    assert_eq!(
        prod.colors.as_ref().unwrap().background.as_deref(),
        Some("#200000")
    );
    assert_eq!(prod.env["TERM_PROGRAM"], "pytty");
    assert_eq!(
        prod.env["WORK"], r"%NOT_SET_ANYWHERE%\x",
        "unknown variables stay"
    );
    assert!(!config.profiles.contains_key("Azure Cloud Shell"));

    // Schemes: the custom one and the built-in ones in use, nothing else.
    let themes = Config::themes_dir(&config_path);
    let mut files: Vec<String> = std::fs::read_dir(&themes)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    assert_eq!(
        files,
        [
            "wt-one-half-dark.toml",
            "wt-one-half-light.toml",
            "wt-pytty-red.toml",
            "wt-tango-dark.toml"
        ]
    );
    let red = crate::config::schemes::load_scheme_file(&themes.join("wt-pytty-red.toml")).unwrap();
    assert_eq!(red.colors.background.as_deref(), Some("#1a0000"));
    assert_eq!(red.colors.cursor.as_deref(), Some("#ff5555"));
    assert_eq!(red.colors.palette.len(), 16);
    assert_eq!(red.colors.palette[13], "#ff55ff");

    // profiles.defaults as the top level.
    assert_eq!(config.font.family.as_deref(), Some("Cascadia Code"));
    assert_eq!(config.font.size, 11.0);
    assert_eq!(config.theme.dark, "wt-tango-dark");
    assert_eq!(config.theme.light, "wt-tango-dark");

    // Global settings from the default profile (Ubuntu, with the defaults) and the root.
    let text = std::fs::read_to_string(&config_path).unwrap();
    let doc: toml_edit::DocumentMut = text.parse().unwrap();
    assert_eq!(doc["terminal"]["cursor_style"].as_str(), Some("block"));
    assert_eq!(doc["window"]["opacity"].as_float(), Some(0.9));
    assert_eq!(doc["window"]["blur"].as_bool(), Some(true));
    assert_eq!(doc["window"]["padding"].as_integer(), Some(8));
    assert_eq!(doc["window"]["columns"].as_integer(), Some(140));
    assert_eq!(doc["window"]["rows"].as_integer(), Some(40));
    assert_eq!(doc["notifications"]["bell"].as_str(), Some("visual"));
    assert_eq!(doc["clipboard"]["copy_on_select"].as_bool(), Some(true));
    let image = doc["background"]["image"].as_str().unwrap();
    assert!(
        Path::new(image).ends_with("windows-terminal/ubuntu.png"),
        "ms-appdata:///Local is next to settings.json: {image}"
    );
    assert_eq!(doc["background"]["fit"].as_str(), Some("contain"));
    assert_eq!(doc["theme"]["appearance"].as_str(), Some("dark"));
    let features: Vec<&str> = doc["font"]["features"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert_eq!(features, ["-liga", "ss01"], "in tag order");

    // The quake window.
    assert_eq!(doc["hotkey"]["shortcut"].as_str(), Some("super+grave"));
    assert_eq!(doc["hotkey"]["position"].as_str(), Some("top"));
    assert_eq!(doc["hotkey"]["height"].as_str(), Some("50%"));
    assert_eq!(doc["hotkey"]["animation_ms"].as_integer(), Some(120));
    assert_eq!(doc["hotkey"]["screen"].as_str(), Some("focused"));

    // Key bindings with ids, old-style ones, built-in ids and unbinding.
    let keys = &config.keybindings;
    for (chord, action) in [
        ("ctrl+c", "copy"),
        ("ctrl+v", "paste"),
        ("shift+insert", "paste"),
        ("alt+shift+plus", "split:right"),
        ("ctrl+alt+h", "focus_pane:left"),
        ("ctrl+shift+w", "unbind"),
        ("shift+page_up", "scroll_page_up"),
        ("alt+3", "select_tab:3"),
        ("ctrl+alt+l", r"send_text:ls\r"),
    ] {
        assert_eq!(keys.get(chord).map(String::as_str), Some(action), "{chord}");
    }
    assert_eq!(plan.keybindings, 9);
    assert!(
        config.keybindings(crate::Platform::Windows).1.is_empty(),
        "every imported binding is valid"
    );

    // What was left out, and why.
    assert!(
        skipped(&plan, "keys \"ctrl+shift+u\"")
            .unwrap()
            .contains("Ubuntu")
    );
    assert!(skipped(&plan, "keys \"ctrl+numpad_divide\"").is_some());
    assert!(skipped(&plan, "hidden").is_some());
    assert!(skipped(&plan, "tabColor").is_some());
    let history: Vec<_> = plan
        .skipped
        .iter()
        .filter(|s| s.setting == "historySize")
        .collect();
    assert_eq!(
        history.len(),
        1,
        "settings of profiles.defaults are reported once"
    );
    assert_eq!(history[0].profile.as_deref(), Some("(all profiles)"));
    assert!(skipped(&plan, "launchMode").is_some());
    assert!(
        skipped(&plan, "environment")
            .unwrap()
            .contains("%NOT_SET_ANYWHERE%")
    );
    assert!(
        skipped(&plan, "cursorShape")
            .unwrap()
            .contains("default profile"),
        "Prod SSH's bar cursor differs from the default profile's"
    );
}

#[test]
fn dry_run_writes_nothing_and_keeps_the_users_file() {
    let dir = temp_dir("dry");
    let config_path = dir.join("config.toml");
    let mine =
        "# my settings\n[terminal]\nscrollback_mb = 100\n\n[profiles.Ubuntu]\nfont_size = 20.0\n";
    std::fs::write(&config_path, mine).unwrap();
    let plan = plan_with_env(&fixture(), &config_path, &env).unwrap();
    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), mine);
    assert!(!Config::themes_dir(&config_path).exists());
    assert!(
        plan.diff().contains("+[profiles.\"Prod SSH\"]"),
        "{}",
        plan.diff()
    );
    assert!(plan.diff().contains("wt-pytty-red.toml (new colour scheme"));
    assert!(plan.new_text.starts_with("# my settings\n"));
    assert_eq!(
        skipped(&plan, "profile").as_deref(),
        Some("a pytty profile with this name exists; left as it is")
    );
    assert!(plan.new_text.contains("scrollback_mb = 100\n"));
    assert!(
        plan.new_text
            .contains("[profiles.Ubuntu]\nfont_size = 20.0\n")
    );
    assert!(!plan.profiles.contains(&"Ubuntu".to_owned()));
    assert!(plan.skipped_table().starts_with("Profile"));
}

#[test]
fn reads_old_and_odd_settings_files() {
    let dir = temp_dir("old");
    let settings = dir.join("settings.json");
    // Before 1.10: profiles as a list, `fontFace`; byte order mark; no default profile.
    std::fs::write(
        &settings,
        "\u{feff}{\"profiles\": [{\"name\": \"cmd\", \"commandline\": \"cmd.exe\", \"fontFace\": \"Consolas\",\
         \"useAcrylic\": true, \"acrylicOpacity\": 0.75, /* comment */ }],\
         \"keybindings\": [{\"command\": \"quakeMode\", \"keys\": \"ctrl+`\"}]}",
    )
    .unwrap();
    let config_path = dir.join("config.toml");
    let sources = Sources {
        settings: Some(settings),
    };
    let plan = plan_with_env(&sources, &config_path, &env).unwrap();
    assert_eq!(plan.profiles, ["cmd"]);
    let doc: toml_edit::DocumentMut = plan.new_text.parse().unwrap();
    assert_eq!(doc["default_profile"].as_str(), Some("cmd"));
    assert_eq!(
        doc["profiles"]["cmd"]["font_family"].as_str(),
        Some("Consolas")
    );
    assert_eq!(doc["window"]["opacity"].as_float(), Some(0.75));
    assert_eq!(doc["hotkey"]["shortcut"].as_str(), Some("ctrl+grave"));
    assert_eq!(doc["hotkey"]["animation_ms"].as_integer(), Some(200));

    std::fs::write(
        sources.settings.as_ref().unwrap(),
        "{\"profiles\": {\"list\": []}}",
    )
    .unwrap();
    assert!(matches!(
        plan_with_env(&sources, &config_path, &env),
        Err(ImportError::Nothing("Windows Terminal"))
    ));
    std::fs::write(sources.settings.as_ref().unwrap(), "{ not json").unwrap();
    assert!(matches!(
        plan_with_env(&sources, &config_path, &env),
        Err(ImportError::Read { .. })
    ));
    assert!(matches!(
        super::plan(&Sources::default(), &config_path),
        Err(ImportError::Nothing(_))
    ));
}

#[test]
fn finds_settings_in_the_known_places() {
    let base = Path::new(r"C:\Users\someone\AppData\Local");
    let candidates = Sources::candidates(base);
    assert_eq!(candidates.len(), 4);
    assert!(
        candidates[0].ends_with(
            Path::new("Packages")
                .join("Microsoft.WindowsTerminal_8wekyb3d8bbwe")
                .join("LocalState")
                .join("settings.json")
        )
    );
    assert!(
        candidates[3].ends_with(
            Path::new("Microsoft")
                .join("Windows Terminal")
                .join("settings.json")
        )
    );
}

#[test]
fn converts_key_chords() {
    for (theirs, ours) in [
        ("ctrl+shift+t", Some("ctrl+shift+t")),
        ("ctrl+shift+pgdn", Some("ctrl+shift+page_down")),
        ("alt+shift+-", Some("alt+shift+minus")),
        ("ctrl+=", Some("ctrl+equal")),
        ("win+sc(41)", Some("super+grave")),
        ("f11", Some("f11")),
        ("ctrl+numpad_plus", None),
        ("menu", None),
        ("ctrl+sc(12)", None),
    ] {
        assert_eq!(chord(theirs).as_deref(), ours, "{theirs}");
    }
}

#[test]
fn builtin_ids_map_to_pytty_actions() {
    for (id, action) in [
        ("Terminal.CopyToClipboard", "copy"),
        ("Terminal.SplitPaneDown", "split:down"),
        ("Terminal.MoveFocusUp", "focus_pane:up"),
        // `previous` is the pane used most recently, `previousInOrder` the order of creation.
        ("Terminal.MoveFocusPrevious", "focus_last_pane"),
        ("Terminal.MoveFocusPreviousInOrder", "focus_previous_pane"),
        ("Terminal.ResizePaneLeft", "resize_pane:left"),
        ("Terminal.SwitchToTab0", "select_tab:1"),
        ("Terminal.SwitchToLastTab", "select_tab:0"),
        ("Terminal.DecreaseFontSize", "decrease_font_size"),
        ("Terminal.OpenSettingsFile", "open_config"),
    ] {
        let command = builtin_command(id).unwrap_or_else(|| panic!("{id}"));
        assert_eq!(mapped(&command, &[]), Mapped::Action(action.into()), "{id}");
    }
    assert!(builtin_command("Terminal.OpenTabColorPicker").is_none());
}

/// Windows Terminal gives Ctrl+F to Find, as many users have it. The import writes the
/// binding; pytty keeps it, the default prefix is off, and the problem has the fix that
/// turns the prefix off (ADR 0033).
#[test]
fn an_imported_binding_on_ctrl_f_turns_the_default_prefix_off_with_a_problem() {
    let dir = temp_dir("ctrl-f");
    let settings = dir.join("settings.json");
    std::fs::write(
        &settings,
        "{\"profiles\": {\"list\": [{\"name\": \"cmd\", \"commandline\": \"cmd.exe\"}]},\
         \"actions\": [{\"command\": \"find\", \"keys\": \"ctrl+f\"}]}",
    )
    .unwrap();
    let sources = Sources {
        settings: Some(settings),
    };
    let plan = plan_with_env(&sources, &dir.join("config.toml"), &env).unwrap();
    assert!(
        plan.new_text.contains("\"ctrl+f\" = \"find\""),
        "{}",
        plan.new_text
    );
    let config = Config::parse(&plan.new_text, None).unwrap();
    let (bindings, problems) = config.keybindings(crate::action::Platform::Windows);
    assert_eq!(bindings.prefix(), None);
    assert_eq!(
        bindings.action_for(&"ctrl+f".parse().unwrap()),
        Some(crate::action::Action::Find)
    );
    assert_eq!(problems.len(), 1, "{problems:?}");
    let fix = config.problem(&problems[0]).fix.expect("a fix");
    assert_eq!(fix.label, "Turn the Prefix Off");
}

#[test]
fn send_input_maps_escape_and_text_bindings() {
    let esc_b = serde_json::json!({ "action": "sendInput", "input": "\u{001b}b" });
    assert_eq!(mapped(&esc_b, &[]), Mapped::Action("send_escape:b".into()));

    let csi = serde_json::json!({ "action": "sendInput", "input": "\u{001b}[1;5D" });
    assert_eq!(
        mapped(&csi, &[]),
        Mapped::Action("send_escape:[1;5D".into())
    );

    let text = serde_json::json!({ "action": "sendInput", "input": "echo a\\b\r\n\u{0003}" });
    assert_eq!(
        mapped(&text, &[]),
        Mapped::Action(r"send_text:echo a\\b\r\n\x03".into())
    );

    let empty = serde_json::json!({ "action": "sendInput", "input": "" });
    assert!(matches!(mapped(&empty, &[]), Mapped::Skip(_)));
}
