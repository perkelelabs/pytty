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

/// The example of the template for `[[links.open]]`, with its comment marks removed, is a rule
/// that works.
#[test]
fn the_rule_of_the_template_opens_links() {
    let example: String = TEMPLATE
        .lines()
        .skip_while(|line| !line.starts_with("# [[links.open]]"))
        .take_while(|line| line.starts_with("# "))
        .map(|line| format!("{}\n", &line[2..]))
        .collect();
    let config = Config::from_toml(&example).unwrap();
    assert_eq!(config.diagnostics(Platform::current()), [], "{example}");
    let address = "https://github.com/rust-lang/rust";
    assert_eq!(
        config.open_with(&OpenItem::Address(address)),
        OpenWith::Command {
            argv: vec!["firefox".into(), address.into()],
            place: OpenPlace::Detached,
            on_exit: LinkExit::Close,
        }
    );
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

        [theme]
        appearance = "system"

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
    // Dark is the default appearance regardless of the system setting.
    let config = Config::default();
    assert_eq!(config.theme.appearance, AppearanceMode::Dark);
    assert_eq!(config.appearance(Appearance::Dark), Appearance::Dark);
    assert_eq!(config.appearance(Appearance::Light), Appearance::Dark);
    assert_eq!(config.theme(Appearance::Dark, None).0, Theme::default());
    assert_eq!(config.theme(Appearance::Light, None).0, Theme::default());
    // A preview of the light appearance ignores the forced dark default.
    let light = config.appearance_theme(Appearance::Light, None).0;
    assert_eq!(light.background, pytty_vt::parse_color("#fafafa").unwrap());

    let follow = Config::from_toml("[theme]\nappearance = \"system\"\n").unwrap();
    assert_eq!(follow.appearance(Appearance::Dark), Appearance::Dark);
    assert_eq!(follow.appearance(Appearance::Light), Appearance::Light);
    assert_eq!(follow.theme(Appearance::Dark, None).0, Theme::default());
    assert_eq!(
        follow.theme(Appearance::Light, None).0.background,
        pytty_vt::parse_color("#fafafa").unwrap()
    );

    let forced_light = Config::from_toml("[theme]\nappearance = \"light\"\n").unwrap();
    assert_eq!(forced_light.appearance(Appearance::Dark), Appearance::Light);
    assert_eq!(
        forced_light.theme(Appearance::Dark, None).0.background,
        pytty_vt::parse_color("#fafafa").unwrap()
    );

    let forced = Config::from_toml("[theme]\nappearance = \"dark\"\ndark = \"nord\"\n").unwrap();
    assert_eq!(forced.appearance(Appearance::Light), Appearance::Dark);
    let nord = forced.theme(Appearance::Light, None).0;
    assert_eq!(nord.background, pytty_vt::parse_color("#2e3440").unwrap());
    // A preview of the other appearance ignores the forced one.
    let light = forced.appearance_theme(Appearance::Light, None).0;
    assert_eq!(light.background, pytty_vt::parse_color("#fafafa").unwrap());

    let profile = Config::from_toml(
        "[theme]\nappearance = \"system\"\n[profiles.p]\nlight_theme = \"solarized-light\"\n[light_colors]\ncursor = \"red\"\n",
    )
    .unwrap();
    let theme = profile.theme(Appearance::Light, Some("p")).0;
    assert_eq!(theme.background, pytty_vt::parse_color("#fdf6e3").unwrap());
    assert_eq!(theme.cursor, Some(Rgb::new(0xff, 0, 0)));
}

#[test]
fn diagnostics_check_both_dark_and_light_schemes_under_default_dark() {
    let config = Config::from_toml(
        "[theme]\nlight = \"nope\"\n[light_colors]\nforeground = \"not-a-colour\"\n",
    )
    .unwrap();
    let problems = config.diagnostics(Platform::MacOs);
    let keys: Vec<_> = problems.iter().filter_map(|d| d.key.as_deref()).collect();
    assert!(keys.contains(&"theme.light"), "{problems:?}");
    assert!(keys.contains(&"light_colors.foreground"), "{problems:?}");
}

#[test]
fn uses_scheme_includes_the_schemes_of_profiles() {
    let config = Config::from_toml(
        "[theme]\ndark = \"nord\"\n[profiles.work]\ndark_theme = \"dracula\"\n\
         [profiles.day]\nlight_theme = \"tomorrow\"\n",
    )
    .unwrap();

    for used in ["nord", "pytty-light", "dracula", "tomorrow"] {
        assert!(config.uses_scheme(used), "{used}");
    }
    for unused in ["pytty-dark", "one-dark", "work"] {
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
    assert!(config.profiles_using_scheme("pytty-light").is_empty());
}

#[test]
fn reports_errors_with_locations() {
    let config = Config::parse("[font]\nsise = 12\n", Some(Path::new("c.toml"))).unwrap();
    let d = &config.load_problems()[0];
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

/// `restore.window_frame`: a choice of `[restore]`, `last` unless the file says otherwise.
#[test]
fn restored_windows_is_a_choice_of_restore() {
    assert_eq!(Config::default().restore.window_frame, RestoredFrame::Last);
    let config = Config::from_toml("[restore]\nwindow_frame = \"default\"\n").unwrap();
    assert_eq!(config.restore.window_frame, RestoredFrame::DefaultSize);
    let option = config.option("restore.window_frame").unwrap();
    assert_eq!(
        (option.section, option.section_title, option.title),
        ("restore", "Session Restore", "Restored windows")
    );
    assert_eq!(option.default, ConfigValue::from("last"));
    assert_eq!(option.value, ConfigValue::from("default"));
    let OptionKind::Choice(choices) = option.kind else {
        panic!("{:?}", option.kind)
    };
    assert_eq!(
        choices
            .iter()
            .map(|c| (c.value, c.label))
            .collect::<Vec<_>>(),
        [
            ("last", "Last size and position"),
            ("default", "Default size")
        ]
    );
}

/// A value that is not a choice is skipped (ADR 0004): the default, and the rest applies.
#[test]
fn a_wrong_restored_windows_value_is_skipped() {
    let config = Config::parse(
        "[restore]\nwindow_frame = \"centre\"\nenabled = false\n",
        Some(Path::new("c.toml")),
    )
    .unwrap();
    assert_eq!(
        skipped(&config),
        [
            "c.toml:2:1: `window_frame` in [restore] must be one of \"last\", \"default\", not \"centre\": pytty uses the default"
        ]
    );
    assert_eq!(config.restore.window_frame, RestoredFrame::Last);
    assert!(!config.restore.enabled);
}

#[test]
fn the_menu_bar_shows_with_alt_always_or_never() {
    assert_eq!(Config::default().window.menu_bar, MenuBarMode::Alt);
    let always = Config::from_toml("[window]\nmenu_bar = \"always\"\n").unwrap();
    assert_eq!(always.window.menu_bar, MenuBarMode::Always);
    let never = Config::from_toml("[window]\nmenu_bar = \"never\"\n").unwrap();
    assert_eq!(never.window.menu_bar, MenuBarMode::Never);
    let config = Config::parse(
        "[window]\nmenu_bar = \"bogus\"\n",
        Some(Path::new("c.toml")),
    )
    .unwrap();
    assert_eq!(
        skipped(&config),
        [
            "c.toml:2:1: `menu_bar` in [window] must be one of \"alt\", \"always\", \"never\", not \"bogus\": pytty uses the default"
        ]
    );
    assert_eq!(config.window.menu_bar, MenuBarMode::Alt);
}

#[test]
fn tab_bar_buttons_default_on_and_can_hide() {
    assert!(Config::default().window.tab_bar_buttons);
    let hidden = Config::from_toml("[window]\ntab_bar_buttons = false\n").unwrap();
    assert!(!hidden.window.tab_bar_buttons);
    let shown = Config::from_toml("[window]\ntab_bar_buttons = true\n").unwrap();
    assert!(shown.window.tab_bar_buttons);
    let config = Config::parse(
        "[window]\ntab_bar_buttons = \"yes\"\n",
        Some(Path::new("c.toml")),
    )
    .unwrap();
    assert_eq!(
        skipped(&config),
        [
            "c.toml:2:1: `tab_bar_buttons` in [window] must be true or false, not \"yes\": pytty uses the default"
        ]
    );
    assert!(config.window.tab_bar_buttons);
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

/// `docs/config.md` is generated from the schema; run with `PYTTY_BLESS=1` to update it.
#[test]
fn config_reference_is_current() {
    let generated = reference::markdown();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/config.md");
    if std::env::var_os("PYTTY_BLESS").is_some() {
        std::fs::write(&path, &generated).unwrap();
        return;
    }
    let current = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert!(
        current == generated,
        "docs/config.md is stale: run `PYTTY_BLESS=1 cargo test -p pytty-core config_reference`"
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
    assert_eq!(theme.badge_position, pytty_frame::BadgePosition::BottomLeft);
    let image = config.background_image(None).unwrap();
    assert!(image.path.ends_with("bg.png"));
    assert_eq!(image.fit, pytty_frame::ImageFit::Tile);
    assert_eq!(
        config.background_image(Some("p")).unwrap().path,
        Path::new("/p.png")
    );
    assert_eq!(Config::default().background_image(None), None);
}

/// Each of these settings applies to one pane, so a profile can have it: what it sets wins,
/// and the rest is the general setting.
#[test]
fn a_profile_replaces_the_settings_of_a_pane() {
    let config = Config::from_toml(
        "[font]\nweight = 300\nbold_weight = 600\nligatures = false\nfeatures = [\"ss01\"]\n\
         line_height = 1.1\nvariations = [\"wdth=90\"]\n\
         [background]\nimage = \"/bg.png\"\nopacity = 0.2\nfit = \"tile\"\n\
         [terminal]\ncursor_style = \"bar\"\ncursor_blink = true\noption_as_alt = \"left\"\n\
         bold_is_bright = true\nclose_on_exit = false\n\
         [profiles.none]\n\
         [profiles.own]\nfont_weight = 500\nfont_bold_weight = 800\nligatures = true\n\
         font_features = [\"-zero\"]\nfont_variations = []\nline_height = 1.5\ncell_width = 1.2\n\
         background_opacity = 0.9\nbackground_fit = \"contain\"\ncursor_style = \"underline\"\n\
         cursor_blink = false\noption_as_alt = \"both\"\nbold_is_bright = false\n\
         close_on_exit = true\n",
    )
    .unwrap();
    assert!(config.load_problems().is_empty());
    let size = GridSize::new(80, 24);
    let session = |profile| config.session_config(profile, Appearance::Dark, size);

    for general in [None, Some("none"), Some("Default")] {
        assert_eq!(
            config.profile_font_config(general, 13.0),
            config.font_config(13.0)
        );
        let image = config.background_image(general).unwrap();
        assert_eq!(
            (image.opacity, image.fit),
            (0.2, pytty_frame::ImageFit::Tile)
        );
        let session = session(general);
        assert_eq!(session.cursor_style, CursorStyle::Bar);
        assert!(session.cursor_blink && session.theme.bold_is_bright);
        assert_eq!(session.option_as_alt, pytty_vt::OptionAsAlt::Left);
        assert!(!config.close_on_exit(general));
    }

    let font = config.profile_font_config(Some("own"), 13.0);
    assert_eq!((font.weight, font.bold_weight), (500.0, 800.0));
    assert_eq!(font.features, ["-zero"]);
    assert!(font.variations.is_empty());
    assert_eq!((font.line_height, font.cell_width), (1.5, 1.2));
    let image = config.background_image(Some("own")).unwrap();
    assert_eq!(image.path, Path::new("/bg.png"));
    assert_eq!(
        (image.opacity, image.fit),
        (0.9, pytty_frame::ImageFit::Contain)
    );
    let own = session(Some("own"));
    assert_eq!(own.cursor_style, CursorStyle::Underline);
    assert!(!own.cursor_blink && !own.theme.bold_is_bright);
    assert_eq!(own.option_as_alt, pytty_vt::OptionAsAlt::Both);
    assert!(config.close_on_exit(Some("own")));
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
    // The directories that `--filesystem=xdg-config/pytty` mounts at their host path.
    let mounted = |dir: &Path| {
        dir == Path::new("/home/me/.config/pytty") || dir == Path::new("/home/me/dots/pytty")
    };
    let not_mounted = |_: &Path| false;
    let home = &[("HOME", "/home/me")];
    assert_eq!(
        resolve_default_path(env(home), false, native, not_mounted),
        Some(PathBuf::from("/home/me/.config/pytty/config.toml"))
    );
    let flatpak_private = || {
        Some(PathBuf::from(
            "/home/me/.var/app/com.perkelelabs.PyTTY/config",
        ))
    };
    assert_eq!(
        resolve_default_path(env(home), true, flatpak_private, mounted),
        Some(PathBuf::from("/home/me/.config/pytty/config.toml")),
        "inside Flatpak the host path, not the private alias of the same directory"
    );
    let custom = &[
        ("HOME", "/home/me"),
        ("HOST_XDG_CONFIG_HOME", "/home/me/dots"),
    ];
    assert_eq!(
        resolve_default_path(env(custom), true, flatpak_private, mounted),
        Some(PathBuf::from("/home/me/dots/pytty/config.toml")),
        "the host's own XDG_CONFIG_HOME"
    );
    assert_eq!(
        resolve_default_path(env(custom), false, || Some(PathBuf::from("/x")), mounted),
        Some(PathBuf::from("/x/pytty/config.toml")),
        "HOST_XDG_CONFIG_HOME only counts inside Flatpak"
    );
    assert_eq!(
        resolve_default_path(env(home), true, flatpak_private, not_mounted),
        Some(PathBuf::from(
            "/home/me/.var/app/com.perkelelabs.PyTTY/config/pytty/config.toml"
        )),
        "without the permission, the private directory is the config directory"
    );
    let both = &[
        ("PYTTY_CONFIG", "/tmp/k.toml"),
        ("HOST_XDG_CONFIG_HOME", "/h"),
    ];
    assert_eq!(
        resolve_default_path(env(both), true, native, mounted),
        Some(PathBuf::from("/tmp/k.toml"))
    );
}

/// The shortcut table in `docs/user-guide.md` is generated from the action table; run with
/// `PYTTY_BLESS=1` to update it.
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
    if std::env::var_os("PYTTY_BLESS").is_some() {
        let updated = format!("{}{generated}{}", &guide[..start], &guide[end..]);
        std::fs::write(&path, updated).unwrap();
        return;
    }
    assert!(
        guide[start..end] == generated,
        "docs/user-guide.md shortcuts are stale: run `PYTTY_BLESS=1 cargo test -p pytty-core user_guide`"
    );
}

#[test]
fn ninth_tab_shortcut_follows_order_and_explicit_bindings_win() {
    let mut config = Config::default();
    let last = Action::SelectTab(0);
    let ninth = Action::SelectTab(9);
    for platform in [Platform::MacOs, Platform::Windows, Platform::Linux] {
        config.window.tab_order = TabOrder::Manual;
        let chord = config.keybindings(platform).0.chord_for(last).unwrap();
        config.window.tab_order = TabOrder::Attention;
        assert_eq!(config.keybindings(platform).0.chord_for(ninth), Some(chord));
    }
    config
        .keybindings
        .insert("cmd+9".into(), "select_tab:0".into());
    assert!(
        config
            .keybindings(Platform::MacOs)
            .0
            .chord_for(last)
            .is_some()
    );
    assert!(
        config
            .keybindings(Platform::MacOs)
            .0
            .chord_for(ninth)
            .is_none()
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

/// The hotkey window is off until the user sets a shortcut.
#[test]
fn the_hotkey_window_is_off_by_default() {
    assert_eq!(Config::default().hotkey.shortcut, "");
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
    // A value that pytty skips is set: a reset button removes it.
    let skipped = Config::parse("[hotkey]\nheight = \"40\"\n", None).unwrap();
    assert!(skipped.is_set("hotkey.height"));
    assert_eq!(
        skipped.option("hotkey.height").unwrap().value,
        ConfigValue::Unset
    );
    // The key of a profile whose name needs quotes.
    let profile = Config::parse("[profiles.\"My Work\"]\nfont_size = 100\n", None).unwrap();
    assert!(profile.is_set("profiles.\"My Work\".font_size"));
    assert!(!profile.is_set("profiles.\"My Work\".badge"));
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
        let config = Config::from_toml(&format!("[hotkey]\n{text}\nposition = \"left\"\n"))
            .unwrap_or_else(|err| panic!("{text}: {err}"));
        let [problem] = config.load_problems() else {
            panic!("{text}: {:?}", config.load_problems());
        };
        assert!(problem.message.contains(says), "{text}: {problem}");
        assert_eq!(problem.line, Some(2), "{text}: {problem}");
        assert_eq!(config.hotkey.position, HotkeyPosition::Left, "{text}");
        assert_eq!((config.hotkey.height, config.hotkey.width), (None, None));
    }
}

/// The key of the single size of earlier versions is an unknown key, as any other: pytty
/// skips it and applies the rest of the file.
#[test]
fn the_old_hotkey_size_is_skipped_and_the_rest_applies() {
    let config = Config::parse(
        "[font]\nsize = 15\n\n[hotkey]\nsize = 40\nposition = \"bottom\"\nwidth = 120\n",
        Some(Path::new("c.toml")),
    )
    .unwrap();
    assert_eq!(
        skipped(&config),
        [
            "c.toml:5:1: unknown setting `size` in [hotkey]: pytty ignores it; use height and width in its place"
        ]
    );
    assert_eq!(
        config.load_problems()[0].key.as_deref(),
        Some("hotkey.size")
    );
    assert_eq!(config.font.size, 15.0);
    assert_eq!(config.hotkey.position, HotkeyPosition::Bottom);
    assert_eq!(config.hotkey.width, Some(PercentOrCount::Count(120)));
    assert_eq!(config.hotkey.height, None);
    // No option has the key: a frontend that asks for it (`pytty_app_config_get`) gets NULL.
    assert!(Config::default().option("hotkey.size").is_none());
}

/// The problems of the file that pytty skipped (not the warnings of the softer checks).
fn skipped(config: &Config) -> Vec<String> {
    config
        .load_problems()
        .iter()
        .map(ToString::to_string)
        .collect()
}

/// The good setting at the end of each file of `skips_each_fault_alone`.
const GOOD: &str = "\n[clipboard]\ncopy_on_select = false\n";

/// Each kind of fault alone: pytty skips the entry, says where it is and why, and applies
/// the rest of the file.
#[test]
fn skips_each_fault_alone() {
    let ignores_this = |noun: &str| format!("pytty ignores this {noun}");
    for (text, key, line, message) in [
        (
            "colour = \"red\"\n",
            "colour",
            1,
            "unknown setting `colour`: pytty ignores it".to_owned(),
        ),
        (
            "[fonts]\nsize = 3\n",
            "fonts",
            1,
            "unknown section [fonts]: pytty ignores it and the settings in it".to_owned(),
        ),
        (
            "[font]\nsise = 12\n",
            "font.sise",
            2,
            "unknown setting `sise` in [font]: pytty ignores it".to_owned(),
        ),
        (
            "[profiles.work]\ncolour = \"red\"\n",
            "profiles.work.colour",
            2,
            "unknown setting `colour` in [profiles.work]: pytty ignores it".to_owned(),
        ),
        (
            "[profiles.\"My Work\".colors]\nforegound = \"red\"\n",
            "profiles.\"My Work\".colors.foregound",
            2,
            "unknown setting `foregound` in [profiles.\"My Work\".colors]: pytty ignores it"
                .to_owned(),
        ),
        (
            "[[triggers]]\nregex = 'x'\naction = \"mark\"\ncolr = 1\n",
            "triggers.0.colr",
            4,
            format!(
                "unknown setting `colr` in trigger 1: {}",
                ignores_this("trigger")
            ),
        ),
        (
            "[[links.rules]]\nname = \"x\"\nregex = 'x'\nurl2 = \"u\"\n",
            "links.rules.0.url2",
            4,
            format!(
                "unknown setting `url2` in link rule 1: {}",
                ignores_this("link rule")
            ),
        ),
        (
            "[[links.open]]\nkind = \"web\"\nprogram = \"x\"\nurl = \"u\"\n",
            "links.open.0.url",
            4,
            format!(
                "unknown setting `url` in rule 1 of Open Links: {}",
                ignores_this("rule")
            ),
        ),
        (
            "[[links.open]]\nkind = \"page\"\nprogram = \"x\"\n",
            "links.open.0.kind",
            2,
            format!(
                "`kind` in rule 1 of Open Links must be one of \"web\", \"folder\", \"image\", \"file_line\", \"executable\", \"file\", not \"page\": {}",
                ignores_this("rule")
            ),
        ),
        (
            "[profiles.work]\nwhen = [{ host = \"prod*\", usr = \"root\" }]\n",
            "profiles.work.when.0.usr",
            2,
            format!(
                "unknown setting `usr` in rule 1 of [profiles.work]: {}",
                ignores_this("rule")
            ),
        ),
        (
            "[keybindings]\n\"ctrl+t\" = 5\n",
            "keybindings.\"ctrl+t\"",
            2,
            "`ctrl+t` in [keybindings] must be text in quotes, not 5: pytty ignores it".to_owned(),
        ),
        (
            "[font]\nsize = \"big\"\n",
            "font.size",
            2,
            "`size` in [font] must be a number from 4 to 72, not \"big\": pytty uses the default"
                .to_owned(),
        ),
        (
            "[font]\nsize = 100\n",
            "font.size",
            2,
            "`size` in [font] must be a number from 4 to 72, not 100: pytty uses the default"
                .to_owned(),
        ),
        (
            "[window]\ncolumns = 70000\n",
            "window.columns",
            2,
            "`columns` in [window] must be a whole number from 10 to 1000, not 70000: pytty uses the default".to_owned(),
        ),
        (
            "[terminal]\ncursor_style = \"triangle\"\n",
            "terminal.cursor_style",
            2,
            "`cursor_style` in [terminal] must be one of \"block\", \"bar\", \"underline\", not \"triangle\": pytty uses the default".to_owned(),
        ),
        (
            "[hotkey]\nheight = \"40\"\n",
            "hotkey.height",
            2,
            "`height` in [hotkey] is wrong (\"40\" has no %: write \"40%\" for a share of the screen, or 40 without quotes for a number of rows or columns): pytty uses the default".to_owned(),
        ),
        (
            "hotkey = 5\n",
            "hotkey",
            1,
            "`hotkey` must be a table, not 5: pytty ignores it".to_owned(),
        ),
        (
            "[terminal]\nenv = { A = 5, B = \"x\" }\n",
            "terminal.env.A",
            2,
            "`A` in [terminal.env] must be text in quotes, not 5: pytty ignores it".to_owned(),
        ),
        (
            "[profiles.work]\nfont_size = 100\n",
            "profiles.work.font_size",
            2,
            "`font_size` in [profiles.work] must be a number from 4 to 72, not 100: the profile uses the general setting".to_owned(),
        ),
        (
            "[[triggers]]\nregex = 'x'\naction = \"notfiy\"\n",
            "triggers.0.action",
            3,
            format!(
                "`action` in trigger 1 must be one of \"highlight\", \"notify\", \"send_text\", \"set_user_var\", \"mark\", not \"notfiy\": {}",
                ignores_this("trigger")
            ),
        ),
        (
            "[colors]\npalette_overrides = { 300 = \"#ffffff\", 1 = \"#000000\" }\n",
            "colors.palette_overrides.300",
            2,
            "`300` in [colors.palette_overrides] is not a colour of the palette, 0 to 255: pytty ignores it".to_owned(),
        ),
        (
            "[font]\nfallback = [\"A\", 5]\n",
            "font.fallback",
            2,
            "`fallback` in [font] must be a list in square brackets, such as [\"a\", \"b\"], not [\"A\", 5]: pytty uses the default".to_owned(),
        ),
    ] {
        let config = Config::parse(&format!("{text}{GOOD}"), Some(Path::new("c.toml")))
            .unwrap_or_else(|err| panic!("{text}: {err}"));
        let problems = config.load_problems();
        assert_eq!(problems.len(), 1, "{text}: {problems:?}");
        assert_eq!(problems[0].key.as_deref(), Some(key), "{text}");
        assert_eq!(problems[0].line, Some(line), "{text}");
        assert_eq!(problems[0].message, message, "{text}");
        assert!(
            problems[0].to_string().starts_with(&format!("c.toml:{line}:")),
            "{}",
            problems[0]
        );
        assert!(!config.clipboard.copy_on_select, "{text}: the rest applies");
        assert_eq!(
            config.diagnostics(Platform::Linux),
            problems,
            "{text}: one list"
        );
    }
}

/// A skipped entry gives its default, or the general setting for a profile; the entries
/// around it stay.
#[test]
fn a_skipped_entry_has_its_default_and_its_neighbours_stay() {
    let config = Config::from_toml(
        "[font]\nsize = \"big\"\nweight = 500\n[terminal]\nenv = { A = 5, B = \"x\" }\n\
         [profiles.work]\nfont_size = 100\nbadge = \"W\"\nwhen = [{ usr = \"root\" }, { host = \"db\" }]\n\
         [[triggers]]\nregex = 'x'\naction = \"notfiy\"\n\n[[triggers]]\nregex = 'y'\naction = \"mark\"\n",
    )
    .unwrap();
    assert_eq!(config.font.size, Config::default().font.size);
    assert_eq!(config.font.weight, 500);
    assert_eq!(
        config.terminal.env,
        BTreeMap::from([("B".to_owned(), "x".to_owned())])
    );
    let work = &config.profiles["work"];
    assert_eq!(work.font_size, None, "the general font size applies");
    assert_eq!(work.badge.as_deref(), Some("W"));
    assert_eq!(work.when.len(), 1, "the rule with the fault goes");
    assert_eq!(work.when[0].host.as_deref(), Some("db"));
    assert_eq!(config.triggers.len(), 1);
    assert_eq!(config.triggers[0].regex, "y");
    let keys: Vec<_> = config
        .load_problems()
        .iter()
        .filter_map(|p| p.key.as_deref())
        .collect();
    assert_eq!(
        keys,
        [
            "font.size",
            "terminal.env.A",
            "profiles.work.font_size",
            "profiles.work.when.0.usr",
            "triggers.0.action"
        ]
    );
}

/// A file with several faults gives a problem for each, in file order, in one load.
#[test]
fn reports_each_fault_of_a_file_with_its_line() {
    let config = Config::parse(
        "[hotkey]\nsize = 40\nposition = \"bottom\"\n\n[font]\nsize = 15\nsise = 3\n\n[window]\ncolumns = \"wide\"\nrows = 40\n",
        Some(Path::new("c.toml")),
    )
    .unwrap();
    assert_eq!(
        skipped(&config),
        [
            "c.toml:2:1: unknown setting `size` in [hotkey]: pytty ignores it; use height and width in its place",
            "c.toml:7:1: unknown setting `sise` in [font]: pytty ignores it",
            "c.toml:10:1: `columns` in [window] must be a whole number from 10 to 1000, not \"wide\": pytty uses the default",
        ]
    );
    assert_eq!(config.hotkey.position, HotkeyPosition::Bottom);
    assert_eq!(config.font.size, 15.0);
    assert_eq!(config.window.rows, 40);
    assert_eq!(config.window.columns, Config::default().window.columns);
}

/// A file with very many faults loads, with a problem for each.
#[test]
fn a_file_with_many_faults_reports_each() {
    let mut text = String::from("[font]\nsize = 15\n");
    for n in 0..1000 {
        text.push_str(&format!("unknown_{n} = {n}\n"));
    }
    let config = Config::from_toml(&text).unwrap();
    assert_eq!(config.load_problems().len(), 1000);
    assert_eq!(config.load_problems()[999].line, Some(1002));
    assert_eq!(config.font.size, 15.0);
}

/// The skipped entries come first in the one list of problems, then the softer checks.
#[test]
fn skipped_entries_and_warnings_are_one_list() {
    let config =
        Config::from_toml("[colors]\nforeground = \"nope\"\n\n[hotkey]\nsize = 40\n").unwrap();
    let problems = config.diagnostics(Platform::Linux);
    let keys: Vec<_> = problems.iter().filter_map(|p| p.key.as_deref()).collect();
    assert_eq!(keys, ["hotkey.size", "colors.foreground"], "{problems:?}");
}

/// A syntax error still stops the whole file.
#[test]
fn a_syntax_error_fails_the_whole_file() {
    let Err(ConfigError::Parse(problem)) =
        Config::parse("[font]\nsize = 15\n[hotkey\n", Some(Path::new("c.toml")))
    else {
        panic!("a syntax error loads");
    };
    assert_eq!(problem.line, Some(3), "{problem}");
    assert!(problem.to_string().starts_with("c.toml:3:"), "{problem}");
}

/// A problem of an item of a list points at the item in the file, also after an item before
/// it was skipped.
#[test]
fn problems_of_items_after_a_skipped_item_point_at_their_own_lines() {
    let config = Config::from_toml(
        "[[triggers]]\nregex = 'x'\naction = \"mark\"\ncolr = 1\n\n[[triggers]]\nregex = '('\naction = \"mark\"\n",
    )
    .unwrap();
    let problems = config.diagnostics(Platform::Linux);
    let at = |key: &str| {
        problems
            .iter()
            .find(|p| p.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("{key}: {problems:?}"))
            .line
    };
    assert_eq!(at("triggers.0.colr"), Some(4));
    assert_eq!(at("triggers.1.regex"), Some(7));
}

/// Not set, the height and the width are 80 % at each position but `fullscreen`, which
/// fills the screen, for each frontend.
#[test]
fn hotkey_size_defaults_are_eighty_percent() {
    for (position, height, width) in [
        ("top", "80%", "80%"),
        ("bottom", "80%", "80%"),
        ("left", "80%", "80%"),
        ("right", "80%", "80%"),
        ("center", "80%", "80%"),
        ("fullscreen", "100%", "100%"),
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
    assert_eq!(set.hotkey.height_in_effect(), PercentOrCount::Percent(80));
}

fn parsed(text: &str) -> Config {
    Config::parse(text, None).unwrap()
}

fn chord(text: &str) -> KeyChord {
    text.parse().unwrap()
}

fn sequence(text: &str) -> KeySequence {
    text.parse().unwrap()
}

#[test]
fn the_prefix_is_ctrl_f_by_default_on_each_platform() {
    for platform in [Platform::MacOs, Platform::Windows, Platform::Linux] {
        let (bindings, problems) = Config::default().keybindings(platform);
        assert!(problems.is_empty(), "{platform:?}: {problems:?}");
        assert_eq!(bindings.prefix(), Some(chord("ctrl+f")), "{platform:?}");
        assert!(bindings.starts_sequence(&chord("ctrl+f")), "{platform:?}");
        assert_eq!(bindings.action_for(&chord("ctrl+f")), None, "{platform:?}");
    }
}

#[test]
fn an_empty_prefix_turns_the_prefix_off_and_its_sequences_wait_for_one() {
    let config = parsed("[keys]\nprefix = \"\"\n[keybindings]\n\"prefix+t\" = \"copy\"\n");
    let (bindings, problems) = config.keybindings(Platform::Linux);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(bindings.prefix(), None);
    assert!(!bindings.starts_sequence(&chord("ctrl+f")));
    assert_eq!(bindings.sequences_for(Action::Copy), [sequence("prefix+t")]);

    let config = parsed("[keys]\nprefix = \"ctrl+b\"\n[keybindings]\n\"prefix+c\" = \"new_tab\"\n");
    let (bindings, problems) = config.keybindings(Platform::Linux);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(bindings.prefix(), Some(chord("ctrl+b")));
    assert!(bindings.starts_sequence(&chord("ctrl+b")));
}

#[test]
fn a_shortcut_on_the_prefix_wins_and_its_problem_turns_the_prefix_off() {
    let text = "[keys]\nprefix = \"ctrl+f\"\n[keybindings]\n\"prefix+c\" = \"new_tab\"\n\"ctrl+f\" = \"find\"\n";
    let config = parsed(text);
    let (bindings, problems) = config.keybindings(Platform::Linux);
    assert_eq!(bindings.prefix(), None, "the prefix is off");
    assert_eq!(bindings.action_for(&chord("ctrl+f")), Some(Action::Find));
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].key.as_deref(), Some("keybindings.\"ctrl+f\""));
    assert!(problems[0].message.contains("prefix"), "{problems:?}");
    let problem = config.problem(&problems[0]);
    let fix = problem.fix.expect("a fix");
    assert_eq!(fix.label, "Turn the Prefix Off");
    assert!(!fix.resets());
    // An `unbind` of the chord after the entry ends the conflict.
    let config = parsed(&format!("{text}\"Ctrl+F\" = \"unbind\"\n"));
    let (bindings, problems) = config.keybindings(Platform::Linux);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(bindings.prefix(), Some(chord("ctrl+f")));
}

/// A config from before the default prefix can give `ctrl+f` to an action: the action
/// keeps it, and the fix of the problem turns the prefix off.
#[test]
fn a_shortcut_on_the_default_prefix_wins_and_its_problem_turns_the_prefix_off() {
    let config = parsed("[keybindings]\n\"ctrl+f\" = \"find\"\n");
    for platform in [Platform::MacOs, Platform::Windows, Platform::Linux] {
        let (bindings, problems) = config.keybindings(platform);
        assert_eq!(bindings.prefix(), None, "{platform:?}");
        assert_eq!(bindings.action_for(&chord("ctrl+f")), Some(Action::Find));
        assert_eq!(problems.len(), 1, "{platform:?}: {problems:?}");
        let fix = config.problem(&problems[0]).fix.expect("a fix");
        assert_eq!(fix.label, "Turn the Prefix Off");
    }
}

/// `unbind` on the prefix chord does not turn the prefix off: the problem tells it, and
/// its fix turns the prefix off. An `unbind` that takes back an entry of the file on the
/// chord is no problem.
#[test]
fn unbind_of_the_prefix_chord_is_a_problem_whose_fix_turns_the_prefix_off() {
    let config = parsed("[keybindings]\n\"ctrl+f\" = \"unbind\"\n");
    let (bindings, problems) = config.keybindings(Platform::Linux);
    assert_eq!(bindings.prefix(), Some(chord("ctrl+f")), "the prefix stays");
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].key.as_deref(), Some("keybindings.\"ctrl+f\""));
    assert!(
        problems[0].message.contains("prefix = \"\""),
        "{problems:?}"
    );
    let fix = config.problem(&problems[0]).fix.expect("a fix");
    assert_eq!(fix.label, "Turn the Prefix Off");

    let config = parsed("[keys]\nprefix = \"\"\n[keybindings]\n\"ctrl+f\" = \"unbind\"\n");
    let (_, problems) = config.keybindings(Platform::Linux);
    assert!(problems.is_empty(), "{problems:?}");
    let config = parsed("[keybindings]\n\"ctrl+f\" = \"find\"\n\"Ctrl+F\" = \"unbind\"\n");
    let (bindings, problems) = config.keybindings(Platform::Linux);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(bindings.prefix(), Some(chord("ctrl+f")));
}

/// `unbind` gives a key of the default prefix table, or a direct default, back to the
/// programs; the other defaults stay.
#[test]
fn unbind_gives_one_key_of_the_default_tables_back() {
    let config = parsed("[keybindings]\n\"prefix+x\" = \"unbind\"\n\"ctrl+1\" = \"unbind\"\n");
    let (bindings, problems) = config.keybindings(Platform::Linux);
    assert!(problems.is_empty(), "{problems:?}");
    assert!(bindings.sequences_for(Action::ClosePane).is_empty());
    assert_eq!(
        bindings.sequences_for(Action::NewTab),
        [sequence("prefix+c")]
    );
    assert_eq!(bindings.action_for(&chord("ctrl+1")), None);
    assert_eq!(bindings.prefix(), Some(chord("ctrl+f")));
}

#[test]
fn the_prefix_takes_its_chord_from_a_default_shortcut() {
    let config = parsed("[keys]\nprefix = \"ctrl+shift+t\"\n");
    let (bindings, problems) = config.keybindings(Platform::Linux);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(bindings.action_for(&chord("ctrl+shift+t")), None);
    assert!(bindings.starts_sequence(&chord("ctrl+shift+t")));
}

#[test]
fn a_sequence_on_the_chord_of_a_shortcut_of_the_file_is_off() {
    let text = "[keybindings]\n\"ctrl+g\" = \"copy\"\n\"ctrl+g a\" = \"paste\"\n";
    let (bindings, problems) = parsed(text).keybindings(Platform::Linux);
    assert_eq!(bindings.action_for(&chord("ctrl+g")), Some(Action::Copy));
    assert!(bindings.sequences_for(Action::Paste).is_empty());
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].key.as_deref(), Some("keybindings.\"ctrl+g a\""));
    // A default chord gives way to a sequence of the file.
    let text = "[keybindings]\n\"ctrl+shift+t x\" = \"paste\"\n";
    let (bindings, problems) = parsed(text).keybindings(Platform::Linux);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(bindings.action_for(&chord("ctrl+shift+t")), None);
    assert!(bindings.starts_sequence(&chord("ctrl+shift+t")));
}

#[test]
fn an_invalid_prefix_is_a_problem_and_no_prefix() {
    let config = parsed("[keys]\nprefix = \"hyper+x\"\n");
    let (bindings, problems) = config.keybindings(Platform::Linux);
    assert_eq!(bindings.prefix(), None);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(problems[0].key.as_deref(), Some("keys.prefix"));
    assert!(config.problem(&problems[0]).fix.is_none());
}

#[test]
fn escape_cannot_be_the_second_key_of_a_sequence() {
    let text = "[keys]\nprefix = \"ctrl+b\"\n[keybindings]\n\"prefix+escape\" = \"copy\"\n\"ctrl+g shift+esc\" = \"paste\"\n";
    let (bindings, problems) = parsed(text).keybindings(Platform::Linux);
    assert!(bindings.sequences_for(Action::Copy).is_empty());
    assert!(bindings.sequences_for(Action::Paste).is_empty());
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(
        problems[0].message.contains("Escape cancels"),
        "{problems:?}"
    );
    // Escape stays a key of the first chord.
    let (bindings, problems) =
        parsed("[keybindings]\n\"ctrl+escape t\" = \"copy\"\n").keybindings(Platform::Linux);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(bindings.sequences_for(Action::Copy).len(), 1);
}

/// The sort label of the agents list is the title of the value in the settings window, in
/// lower case, so the two places use the same word.
#[test]
fn the_sort_label_is_the_title_of_the_setting_in_lower_case() {
    let option = Config::default().option("sidebar.agents_sort").unwrap();
    let OptionKind::Choice(choices) = option.kind else {
        panic!("{:?}", option.kind)
    };
    let titles: Vec<String> = choices.iter().map(|c| c.label.to_lowercase()).collect();
    assert_eq!(
        titles,
        [AgentsSort::Spaces.label(), AgentsSort::Priority.label()]
    );
}

#[test]
fn preview_theme_substitutes_scheme_while_keeping_color_overrides() {
    let config = parsed(
        "[theme]\ndark = \"pytty-dark\"\n[colors]\nforeground = \"#112233\"\n\
         [profiles.work]\ndark_theme = \"nord\"\n",
    );
    let dracula = config.preview_theme(Appearance::Dark, None, Some("dracula"), None);
    let dracula_base = super::builtin_scheme("dracula")
        .unwrap()
        .theme(Appearance::Dark);
    assert_eq!(dracula.background, dracula_base.background);
    // `[colors]` override still applies on top of the previewed scheme.
    assert_eq!(dracula.foreground, Rgb::new(0x11, 0x22, 0x33));

    // Without an override, a profile preview uses the profile's own scheme.
    let work = config.preview_theme(Appearance::Dark, Some("work"), None, None);
    let nord_base = super::builtin_scheme("nord")
        .unwrap()
        .theme(Appearance::Dark);
    assert_eq!(work.background, nord_base.background);
}

#[test]
fn profile_keybindings_parse_send_and_unbind_and_reject_sequences_or_actions() {
    let text = r#"
[profiles.ssh.keybindings]
"ctrl+left" = "unbind"
"alt+backspace" = "send_hex:1b 7f"
"ctrl+right" = "primary:send_escape:f"
"ctrl+g s" = "send_text:hi"
"ctrl+n" = "new_tab"
"ctrl+m" = "send_hex:zz"
"#;
    let config = parsed(text);
    let (tables, problems) = config.profile_send_bindings();
    let ssh = tables.get("ssh").expect("ssh profile bindings");
    assert_eq!(ssh.binding_for(&chord("ctrl+left")), Some(None));
    assert_eq!(
        ssh.binding_for(&chord("alt+backspace"))
            .flatten()
            .map(|b| b.bytes.as_slice()),
        Some(&[0x1b, 0x7f][..])
    );
    assert_eq!(
        ssh.binding_for(&chord("ctrl+right"))
            .flatten()
            .map(|b| b.scope),
        Some(crate::SendScope::PrimaryScreen)
    );
    assert_eq!(problems.len(), 3, "{problems:?}");
    assert!(
        problems
            .iter()
            .any(|p| p.message.contains("single shortcuts only"))
    );
    assert!(
        problems
            .iter()
            .any(|p| p.message.contains("support only `send_escape:`"))
    );
    assert!(
        problems
            .iter()
            .any(|p| p.message.contains("invalid hex byte"))
    );
    assert!(config.diagnostics(Platform::Linux).len() >= 3);
}
