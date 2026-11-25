use super::*;
use crate::action::Action;

#[test]
fn empty_file_is_the_default() {
    assert_eq!(Config::from_toml("").unwrap(), Config::default());
}

#[test]
fn template_parses_to_the_defaults() {
    let config = Config::from_toml(TEMPLATE).unwrap();
    assert_eq!(config, Config::default());
    assert!(config.diagnostics(Platform::current()).is_empty());
}

/// Every option appears in the template, commented out or set, under its section.
#[test]
fn template_lists_every_option() {
    let mut section = String::new();
    let mut listed = Vec::new();
    for line in TEMPLATE.lines() {
        let line = line.trim_start_matches('#').trim();
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.split(']').next()) {
            section = name.to_owned();
        } else if let Some((key, _)) = line.split_once(" = ") {
            listed.push(if section.is_empty() {
                key.to_owned()
            } else {
                format!("{section}.{key}")
            });
        }
    }
    for option in Config::schema() {
        // [dark_colors] and [light_colors] take the same keys as [colors].
        if matches!(option.section, "dark_colors" | "light_colors") {
            assert!(
                TEMPLATE.contains(&format!("[{}]", option.section)),
                "{}",
                option.section
            );
            continue;
        }
        assert!(
            listed.contains(&option.key),
            "{} is missing from config_template.toml",
            option.key
        );
    }
}

#[test]
fn parses_a_full_config() {
    let config = Config::from_toml(
        r##"
        default_profile = "work"

        [font]
        family = "JetBrains Mono"
        size = 14.5

        [terminal]
        scrollback_mb = 128
        cursor_style = "bar"
        option_as_alt = "left"
        env = { EDITOR = "nvim" }

        [colors]
        foreground = "#eeeeee"
        background = "black"
        palette = ["#000000", "#ff0000"]
        palette_overrides = { 196 = "#ff1111" }

        [light_colors]
        background = "#ffffff"
        foreground = "#111111"

        [profiles.work]
        command = ["/bin/bash", "-l"]
        cwd = "~/work"
        env = { WORK = "1" }
        colors = { cursor = "orange" }

        [keybindings]
        "cmd+t" = "unbind"
        "cmd+shift+t" = "new_tab"
        "##,
    )
    .unwrap();
    assert_eq!(config.font.family.as_deref(), Some("JetBrains Mono"));
    assert!(config.diagnostics(Platform::MacOs).is_empty());

    let (dark, warnings) = config.theme(Appearance::Dark, None);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(dark.background, Rgb::new(0, 0, 0));
    assert_eq!(dark.palette[1], Rgb::new(0xff, 0, 0));
    assert_eq!(dark.palette[196], Rgb::new(0xff, 0x11, 0x11));
    assert_eq!(
        dark.cursor,
        Some(Rgb::new(0xff, 0xa5, 0x00)),
        "from the default profile"
    );
    let (light, _) = config.theme(Appearance::Light, None);
    assert_eq!(light.background, Rgb::new(0xff, 0xff, 0xff));
    assert_eq!(
        light.palette[1],
        Rgb::new(0xff, 0, 0),
        "[colors] applies in both"
    );

    let session = config.session_config(None, Appearance::Dark, GridSize::new(80, 24));
    assert_eq!(session.command, vec!["/bin/bash", "-l"]);
    assert!(session.env.contains(&("EDITOR".into(), "nvim".into())));
    assert!(session.env.contains(&("WORK".into(), "1".into())));
    assert_eq!(session.scrollback_bytes, Some(128 << 20));
    assert_eq!(session.cursor_style, CursorStyle::Bar);
    assert!(session.cwd.unwrap().ends_with("work"));

    let (bindings, warnings) = config.keybindings(Platform::MacOs);
    assert!(warnings.is_empty());
    assert_eq!(
        bindings.chord_for(Action::NewTab).unwrap().to_string(),
        "shift+super+t"
    );
}

#[test]
fn themes_follow_the_appearance() {
    let config = Config::default();
    let dark = config.theme(Appearance::Dark, None).0;
    let light = config.theme(Appearance::Light, None).0;
    assert_eq!(dark, Theme::default());
    assert_eq!(light.background, kukka_vt::parse_color("#fafafa").unwrap());

    let forced = Config::from_toml("[theme]\nappearance = \"dark\"\ndark = \"nord\"\n").unwrap();
    assert_eq!(forced.appearance(Appearance::Light), Appearance::Dark);
    let nord = forced.theme(Appearance::Light, None).0;
    assert_eq!(nord.background, kukka_vt::parse_color("#2e3440").unwrap());
    // A preview of the other appearance ignores the forced one.
    let light = forced.appearance_theme(Appearance::Light, None).0;
    assert_eq!(light.background, kukka_vt::parse_color("#fafafa").unwrap());

    let profile = Config::from_toml(
        "[profiles.p]\nlight_theme = \"solarized-light\"\n[light_colors]\ncursor = \"red\"\n",
    )
    .unwrap();
    let theme = profile.theme(Appearance::Light, Some("p")).0;
    assert_eq!(theme.background, kukka_vt::parse_color("#fdf6e3").unwrap());
    assert_eq!(theme.cursor, Some(Rgb::new(0xff, 0, 0)));
}

#[test]
fn uses_scheme_includes_the_schemes_of_profiles() {
    let config = Config::from_toml(
        "[theme]\ndark = \"nord\"\n[profiles.work]\ndark_theme = \"dracula\"\n\
         [profiles.day]\nlight_theme = \"tomorrow\"\n",
    )
    .unwrap();

    for used in ["nord", "kukka-light", "dracula", "tomorrow"] {
        assert!(config.uses_scheme(used), "{used}");
    }
    for unused in ["kukka-dark", "one-dark", "work"] {
        assert!(!config.uses_scheme(unused), "{unused}");
    }
}

#[test]
fn profiles_using_scheme_names_the_profiles_of_both_appearances() {
    let config = Config::from_toml(
        "[theme]\ndark = \"nord\"\n[profiles.work]\ndark_theme = \"nord\"\n\
         [profiles.day]\nlight_theme = \"nord\"\n[profiles.other]\ndark_theme = \"dracula\"\n",
    )
    .unwrap();

    assert_eq!(config.profiles_using_scheme("nord"), ["day", "work"]);
    assert_eq!(config.profiles_using_scheme("dracula"), ["other"]);
    assert!(config.profiles_using_scheme("kukka-light").is_empty());
}

#[test]
fn reports_errors_with_locations() {
    let Err(ConfigError::Parse(d)) =
        Config::parse("[font]\nsise = 12\n", Some(Path::new("c.toml")))
    else {
        panic!("expected a parse error");
    };
    assert!(d.message.contains("sise"), "{d}");
    assert_eq!((d.line, d.column), (Some(2), Some(1)));
    assert!(d.to_string().starts_with("c.toml:2:1: "), "{d}");

    let config = Config::from_toml(
        "[colors]\nforeground = \"not-a-colour\"\n[theme]\ndark = \"nope\"\n[keybindings]\n\"cmd+t\" = \"fly\"\n[terminal]\nenv = { GITHUB_TOKEN = \"x\" }\n",
    )
    .unwrap();
    let problems = config.diagnostics(Platform::MacOs);
    let at = |key: &str| {
        problems
            .iter()
            .find(|d| d.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("{key}: {problems:?}"))
    };
    assert_eq!(at("colors.foreground").line, Some(2));
    assert_eq!(at("theme.dark").line, Some(4));
    // A key that is not a bare TOML key is quoted, as in the file.
    assert_eq!(at("keybindings.\"cmd+t\"").line, Some(6));
    assert_eq!(at("terminal.env.GITHUB_TOKEN").line, Some(8));
    assert_eq!(
        problems.len(),
        4,
        "reported once, not per appearance: {problems:?}"
    );
    // The unknown scheme falls back to the default colours.
    assert_eq!(
        config.theme(Appearance::Dark, None).0.background,
        Theme::default().background
    );
}

#[test]
fn options_describe_the_schema() {
    let config = Config::from_toml("[font]\nsize = 15\n").unwrap();
    let size = config.option("font.size").unwrap();
    assert_eq!(size.value, ConfigValue::Float(15.0));
    assert_eq!(size.section_title, "Font");
    assert_eq!(size.help, "Size in points.");
    assert!(matches!(size.kind, OptionKind::Float { min, max } if min == 4.0 && max == 72.0));
    let style = config.option("terminal.cursor_style").unwrap();
    assert_eq!(style.default, ConfigValue::from("block"));
    let OptionKind::Choice(choices) = style.kind else {
        panic!()
    };
    assert_eq!(
        choices.iter().map(|c| c.value).collect::<Vec<_>>(),
        ["block", "bar", "underline"]
    );
    assert_eq!(
        config.option("colors.cursor").unwrap().value,
        ConfigValue::Unset
    );
    assert_eq!(config.option("default_profile").unwrap().section, "");
    let keys: Vec<String> = Config::schema().into_iter().map(|o| o.key).collect();
    let mut unique = keys.clone();
    unique.dedup();
    assert_eq!(keys, unique);
}

#[test]
fn profile_options_name_a_profile() {
    let config = Config::from_toml("default_profile = \"Petrus\"\n").unwrap();
    for key in ["default_profile", "hotkey.profile"] {
        assert_eq!(
            config.option(key).unwrap().kind,
            OptionKind::Profile,
            "{key}"
        );
    }
    let problems = config.diagnostics(Platform::Linux);
    assert_eq!(
        problems[0].message,
        "no profile named `Petrus`: create it on the Profiles page of the settings, or select another profile"
    );
}

#[test]
fn font_config_maps_the_font_section() {
    let config = Config::from_toml(
        "[font]\nfamily = \"Iosevka\"\nfallback = [\"Noto Emoji\"]\nligatures = false\nfeatures = [\"ss01\"]\nweight = 300\nfiles = [\"~/f.ttf\"]\n",
    )
    .unwrap();
    let font = config.font_config(16.0);
    assert_eq!(font.families, ["Iosevka", "Noto Emoji"]);
    assert_eq!(font.features, ["-calt", "-liga", "ss01"]);
    assert!((font.size - 16.0).abs() < f32::EPSILON);
    assert!((font.weight - 300.0).abs() < f32::EPSILON);
    assert!(font.font_files[0].is_absolute() || etcetera::home_dir().is_err());
    let default = Config::default().font_config(13.0);
    assert!(
        default.families.is_empty(),
        "the renderer picks the platform font"
    );
    let only_fallback = Config::from_toml("[font]\nfallback = [\"X\"]\n")
        .unwrap()
        .font_config(13.0);
    assert_eq!(only_fallback.families.last().map(String::as_str), Some("X"));
    assert!(
        only_fallback.families.len() > 1,
        "platform font stays first"
    );
}

/// `docs/config.md` is generated from the schema; run with `KUKKA_BLESS=1` to update it.
#[test]
fn config_reference_is_current() {
    let generated = reference::markdown();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/config.md");
    if std::env::var_os("KUKKA_BLESS").is_some() {
        std::fs::write(&path, &generated).unwrap();
        return;
    }
    let current = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert!(
        current == generated,
        "docs/config.md is stale: run `KUKKA_BLESS=1 cargo test -p kukka-core config_reference`"
    );
}

#[test]
fn badge_cursor_guide_and_background_image() {
    let (theme, _) = Config::default().theme(Appearance::Dark, None);
    assert_eq!(
        theme.cursor_guide, None,
        "off by default, even with a colour"
    );
    assert_eq!(theme.badge_color, None);
    let config = Config::from_toml(
        "[terminal]\ncursor_guide = true\n[badge]\nopacity = 0.5\nposition = \"bottom-left\"\n[colors]\nbadge = \"red\"\n[background]\nimage = \"~/bg.png\"\nfit = \"tile\"\n[profiles.p]\nbackground_image = \"/p.png\"\n",
    )
    .unwrap();
    let (theme, _) = config.theme(Appearance::Dark, None);
    assert_eq!(theme.cursor_guide, Some(crate::theme::CURSOR_GUIDE));
    assert_eq!(theme.badge_color, Some(Rgb::new(0xff, 0, 0)));
    assert!((theme.badge_alpha - 0.5).abs() < f32::EPSILON);
    assert_eq!(theme.badge_position, kukka_frame::BadgePosition::BottomLeft);
    let image = config.background_image(None).unwrap();
    assert!(image.path.ends_with("bg.png"));
    assert_eq!(image.fit, kukka_frame::ImageFit::Tile);
    assert_eq!(
        config.background_image(Some("p")).unwrap().path,
        Path::new("/p.png")
    );
    assert_eq!(Config::default().background_image(None), None);
}

#[test]
fn timestamps_with_profile_override() {
    let config =
        Config::from_toml("[terminal]\ntimestamps = true\n[profiles.quiet]\ntimestamps = false\n")
            .unwrap();
    let size = GridSize::new(80, 24);
    assert!(
        config
            .session_config(None, Appearance::Dark, size)
            .timestamps
    );
    assert!(
        !config
            .session_config(Some("quiet"), Appearance::Dark, size)
            .timestamps
    );
    assert!(
        !Config::default()
            .session_config(None, Appearance::Dark, size)
            .timestamps
    );
}

#[test]
fn default_path_honours_overrides_and_flatpak() {
    let native = || Some(PathBuf::from("/home/me/.config"));
    let env = |vars: &'static [(&'static str, &'static str)]| {
        move |key: &str| {
            vars.iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| std::ffi::OsString::from(v))
        }
    };
    // The directories that `--filesystem=xdg-config/kukka` mounts at their host path.
    let mounted = |dir: &Path| {
        dir == Path::new("/home/me/.config/kukka") || dir == Path::new("/home/me/dots/kukka")
    };
    let not_mounted = |_: &Path| false;
    let home = &[("HOME", "/home/me")];
    assert_eq!(
        resolve_default_path(env(home), false, native, not_mounted),
        Some(PathBuf::from("/home/me/.config/kukka/config.toml"))
    );
    let flatpak_private = || Some(PathBuf::from("/home/me/.var/app/dev.kukka.Kukka/config"));
    assert_eq!(
        resolve_default_path(env(home), true, flatpak_private, mounted),
        Some(PathBuf::from("/home/me/.config/kukka/config.toml")),
        "inside Flatpak the host path, not the private alias of the same directory"
    );
    let custom = &[
        ("HOME", "/home/me"),
        ("HOST_XDG_CONFIG_HOME", "/home/me/dots"),
    ];
    assert_eq!(
        resolve_default_path(env(custom), true, flatpak_private, mounted),
        Some(PathBuf::from("/home/me/dots/kukka/config.toml")),
        "the host's own XDG_CONFIG_HOME"
    );
    assert_eq!(
        resolve_default_path(env(custom), false, || Some(PathBuf::from("/x")), mounted),
        Some(PathBuf::from("/x/kukka/config.toml")),
        "HOST_XDG_CONFIG_HOME only counts inside Flatpak"
    );
    assert_eq!(
        resolve_default_path(env(home), true, flatpak_private, not_mounted),
        Some(PathBuf::from(
            "/home/me/.var/app/dev.kukka.Kukka/config/kukka/config.toml"
        )),
        "without the permission, the private directory is the config directory"
    );
    let both = &[
        ("KUKKA_CONFIG", "/tmp/k.toml"),
        ("HOST_XDG_CONFIG_HOME", "/h"),
    ];
    assert_eq!(
        resolve_default_path(env(both), true, native, mounted),
        Some(PathBuf::from("/tmp/k.toml"))
    );
}

/// The shortcut table in `docs/user-guide.md` is generated from the action table; run with
/// `KUKKA_BLESS=1` to update it.
#[test]
fn user_guide_shortcuts_are_current() {
    const BEGIN: &str = "<!-- shortcuts:begin (generated, see config/reference.rs) -->\n";
    const END: &str = "<!-- shortcuts:end -->";
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/user-guide.md");
    let guide = std::fs::read_to_string(&path)
        .unwrap()
        .replace("\r\n", "\n");
    let start = guide.find(BEGIN).expect("begin marker") + BEGIN.len();
    let end = guide.find(END).expect("end marker");
    let generated = reference::shortcuts_markdown();
    if std::env::var_os("KUKKA_BLESS").is_some() {
        let updated = format!("{}{generated}{}", &guide[..start], &guide[end..]);
        std::fs::write(&path, updated).unwrap();
        return;
    }
    assert!(
        guide[start..end] == generated,
        "docs/user-guide.md shortcuts are stale: run `KUKKA_BLESS=1 cargo test -p kukka-core user_guide`"
    );
}

/// `[keybindings]` applies in file order, not in key order: the last entry of an action
/// is the shortcut that menus show.
#[test]
fn keybindings_apply_in_file_order() {
    let config = Config::parse(
        "[keybindings]\n\"ctrl+b\" = \"next_tab\"\n\"ctrl+a\" = \"next_tab\"\n",
        None,
    )
    .unwrap();
    let bindings = config.keybindings(Platform::Linux).0;
    assert_eq!(
        bindings.chord_for(Action::NextTab).unwrap().to_string(),
        "ctrl+a"
    );
}

/// A settings window tells a value that the file sets from the default, also when the file
/// sets the default value.
#[test]
fn tells_set_options_from_defaults() {
    let set = Config::parse("[hotkey]\nshortcut = \"ctrl+grave\"\n", None).unwrap();
    assert!(set.is_set("hotkey.shortcut"));
    assert!(!set.is_set("hotkey.height"));
    let inline = Config::parse("hotkey = { shortcut = \"\" }\n", None).unwrap();
    assert!(inline.is_set("hotkey.shortcut"));
    let unset = Config::parse("[hotkey]\nheight = 30\n", None).unwrap();
    assert!(!unset.is_set("hotkey.shortcut"));
    assert!(!Config::default().is_set("hotkey.shortcut"));
}

/// `hotkey.height` and `hotkey.width` take a percentage or a number of rows or columns.
#[test]
fn hotkey_height_and_width_take_a_percentage_or_a_number() {
    let config = Config::from_toml("[hotkey]\nheight = 30\nwidth = \"60%\"\n").unwrap();
    assert_eq!(config.hotkey.height, Some(PercentOrCount::Count(30)));
    assert_eq!(config.hotkey.width, Some(PercentOrCount::Percent(60)));
    assert_eq!(
        config.option("hotkey.height").unwrap().value,
        ConfigValue::Integer(30)
    );
    assert_eq!(
        config.option("hotkey.width").unwrap().value,
        ConfigValue::from("60%")
    );
    for (text, says) in [
        ("height = \"40\"", "\"40\" has no %"),
        ("width = \"abc%\"", "\"abc%\" is not a percentage"),
        ("height = 0", "a number of rows or columns is 1 to 1000"),
        ("width = -2", "a number of rows or columns is 1 to 1000"),
        ("height = \"120%\"", "a share of the screen is 10% to 100%"),
    ] {
        let Err(ConfigError::Parse(problem)) = Config::from_toml(&format!("[hotkey]\n{text}\n"))
        else {
            panic!("{text} loads");
        };
        assert!(problem.message.contains(says), "{text}: {problem}");
        assert_eq!(problem.line, Some(2), "{text}: {problem}");
    }
}

/// The key of the single size of earlier versions is an unknown key, as any other.
#[test]
fn the_old_hotkey_size_is_an_unknown_key() {
    let Err(ConfigError::Parse(problem)) = Config::from_toml("[hotkey]\nsize = 40\n") else {
        panic!("the old key loads");
    };
    assert!(
        problem.message.contains("unknown field `size`"),
        "{problem}"
    );
    assert_eq!(problem.line, Some(2));
    // No option has the key: a frontend that asks for it (`kukka_app_config_get`) gets NULL.
    assert!(Config::default().option("hotkey.size").is_none());
}

/// Not set, the height and the width are the default of the position, for each frontend.
#[test]
fn hotkey_size_defaults_follow_the_position() {
    for (position, height, width) in [
        ("top", "40%", "100%"),
        ("bottom", "40%", "100%"),
        ("left", "100%", "40%"),
        ("right", "100%", "40%"),
        ("center", "40%", "40%"),
    ] {
        let config = Config::from_toml(&format!("[hotkey]\nposition = \"{position}\"\n")).unwrap();
        let option = |key| config.option(key).unwrap();
        assert_eq!(option("hotkey.height").default, ConfigValue::from(height));
        assert_eq!(option("hotkey.width").default, ConfigValue::from(width));
        assert_eq!(option("hotkey.height").value, ConfigValue::Unset);
        assert_eq!(
            config.hotkey.height_in_effect().to_value(),
            ConfigValue::from(height)
        );
    }
    let set = Config::from_toml("[hotkey]\nposition = \"left\"\nwidth = 120\n").unwrap();
    assert_eq!(set.hotkey.width_in_effect(), PercentOrCount::Count(120));
    assert_eq!(set.hotkey.height_in_effect(), PercentOrCount::Percent(100));
}
