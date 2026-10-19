//! The configuration file: one TOML file with compiled-in defaults for everything, profiles,
//! and hot reload. See `docs/core-api.md` for the format.
//!
//! Location: `$XDG_CONFIG_HOME/kukka/config.toml` (default `~/.config/kukka/config.toml`)
//! on macOS and Linux, `%APPDATA%\kukka\config.toml` on Windows.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use etcetera::BaseStrategy;
use kukka_frame::Rgb;
use kukka_vt::{CursorStyle, GridSize, OptionAsAlt};
use notify_debouncer_mini::notify::{RecommendedWatcher, RecursiveMode};
use notify_debouncer_mini::{DebounceEventResult, Debouncer, new_debouncer};
use serde::{Deserialize, Serialize};

use crate::action::{KeyBindings, Platform};
use crate::session::SessionConfig;
use crate::theme::Theme;

/// A commented config file listing the options, written when the user first opens it.
pub const TEMPLATE: &str = include_str!("config_template.toml");

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub font: FontConfig,
    pub window: WindowConfig,
    pub terminal: TerminalConfig,
    /// Colours. Used for both appearances unless `light_theme` is set.
    pub theme: ThemeConfig,
    /// Colours while the system appearance is light, layered over `theme`.
    pub light_theme: Option<ThemeConfig>,
    /// Profile used for new sessions; `None` uses the top-level settings.
    pub default_profile: Option<String>,
    pub profiles: BTreeMap<String, Profile>,
    /// `"shortcut" = "action"`, layered over the platform defaults. `"unbind"` removes one.
    pub keybindings: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct FontConfig {
    /// `None` picks the platform's monospace font.
    pub family: Option<String>,
    /// Points.
    pub size: f32,
    pub ligatures: bool,
    /// Multiplier on the font's natural line height.
    pub line_height: f32,
}

impl Default for FontConfig {
    fn default() -> Self {
        Self {
            family: None,
            size: 13.0,
            ligatures: true,
            line_height: 1.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct WindowConfig {
    /// Initial size in cells.
    pub columns: u16,
    pub rows: u16,
    /// Space around the grid, in points.
    pub padding: u16,
    /// Background opacity, 0.0 to 1.0.
    pub opacity: f32,
    /// Ask before closing a window with running programs.
    pub confirm_close: bool,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            columns: 100,
            rows: 30,
            padding: 6,
            opacity: 1.0,
            confirm_close: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorStyleName {
    #[default]
    Block,
    Bar,
    Underline,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionAsAltName {
    #[default]
    None,
    Left,
    Right,
    Both,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct TerminalConfig {
    /// Program and arguments; empty runs the login shell.
    pub command: Vec<String>,
    /// Starting directory; `~` expands to home. Defaults to home.
    pub cwd: Option<String>,
    /// Extra environment variables.
    pub env: BTreeMap<String, String>,
    /// Scrollback memory budget per session, in MiB; 0 keeps no scrollback.
    pub scrollback_mb: u32,
    pub cursor_style: CursorStyleName,
    pub cursor_blink: bool,
    /// macOS: which Option keys act as Alt/Meta instead of typing special characters.
    pub option_as_alt: OptionAsAltName,
    /// Copy selected text to the clipboard as soon as it is selected. (On Linux the
    /// selection always goes to the primary selection as well.)
    pub copy_on_select: bool,
    /// Close a pane when its program exits.
    pub close_on_exit: bool,
    /// Ask before pasting text that could run commands.
    pub confirm_paste: bool,
    /// Bold text in colours 0-7 uses the bright variants.
    pub bold_is_bright: bool,
    /// Raise text to this WCAG contrast ratio against its background; 1.0 is off.
    pub minimum_contrast: f32,
    /// Milliseconds within which clicks count as double and triple clicks.
    pub double_click_ms: u32,
}

impl Default for TerminalConfig {
    fn default() -> Self {
        Self {
            command: Vec::new(),
            cwd: None,
            env: BTreeMap::new(),
            scrollback_mb: 64,
            cursor_style: CursorStyleName::Block,
            cursor_blink: false,
            option_as_alt: OptionAsAltName::None,
            copy_on_select: false,
            close_on_exit: true,
            confirm_paste: true,
            bold_is_bright: false,
            minimum_contrast: 1.0,
            double_click_ms: 500,
        }
    }
}

/// Colours as written in the file: `#rrggbb`, `#rgb`, `rgb:rr/gg/bb` or X11 names. Unset
/// entries keep the defaults.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ThemeConfig {
    pub foreground: Option<String>,
    pub background: Option<String>,
    pub cursor: Option<String>,
    pub cursor_text: Option<String>,
    pub selection_foreground: Option<String>,
    pub selection_background: Option<String>,
    /// The 16 ANSI colours (0-7 normal, 8-15 bright). Fewer entries set a prefix.
    pub palette: Vec<String>,
    /// Further palette entries by index (16-255 too).
    pub palette_overrides: BTreeMap<u8, String>,
    pub search_match: Option<String>,
    pub search_match_active: Option<String>,
}

/// A named set of overrides for new sessions.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    pub command: Option<Vec<String>>,
    pub cwd: Option<String>,
    /// Added to (and overriding) the top-level `terminal.env`.
    pub env: BTreeMap<String, String>,
    /// Layered over the top-level theme.
    pub theme: Option<ThemeConfig>,
    pub font_family: Option<String>,
    pub font_size: Option<f32>,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path}: {message}")]
    Parse { path: PathBuf, message: String },
}

/// The light or dark system appearance, for picking `theme` or `light_theme`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Appearance {
    #[default]
    Dark,
    Light,
}

impl Config {
    /// The config file location for this platform.
    pub fn default_path() -> Option<PathBuf> {
        let strategy = etcetera::choose_base_strategy().ok()?;
        Some(strategy.config_dir().join("kukka").join("config.toml"))
    }

    pub fn from_toml(text: &str) -> Result<Self, String> {
        toml::from_str(text).map_err(|err| err.to_string())
    }

    /// Load a file; a missing file is the default config.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::from_toml(&text).map_err(|message| ConfigError::Parse {
                path: path.to_owned(),
                message,
            }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(ConfigError::Read {
                path: path.to_owned(),
                source,
            }),
        }
    }

    /// Write the commented template to `path` unless a file exists there.
    pub fn create_if_missing(path: &Path) -> std::io::Result<()> {
        if path.exists() {
            return Ok(());
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, TEMPLATE)
    }

    pub fn profile(&self, name: Option<&str>) -> Option<&Profile> {
        self.profiles.get(name.or(self.default_profile.as_deref())?)
    }

    /// The theme for an appearance and profile. Invalid colours are reported and skipped.
    pub fn theme(&self, appearance: Appearance, profile: Option<&str>) -> (Theme, Vec<String>) {
        let mut warnings = Vec::new();
        let mut theme = Theme {
            bold_is_bright: self.terminal.bold_is_bright,
            minimum_contrast: self.terminal.minimum_contrast.max(1.0),
            background_opacity: self.window.opacity.clamp(0.0, 1.0),
            ..Theme::default()
        };
        let layers = [
            Some(&self.theme),
            self.light_theme
                .as_ref()
                .filter(|_| appearance == Appearance::Light),
            self.profile(profile).and_then(|p| p.theme.as_ref()),
        ];
        for layer in layers.into_iter().flatten() {
            layer.apply(&mut theme, &mut warnings);
        }
        (theme, warnings)
    }

    /// Shortcuts: platform defaults plus the `[keybindings]` table. Invalid entries are
    /// reported and skipped.
    pub fn keybindings(&self, platform: Platform) -> (KeyBindings, Vec<String>) {
        let mut bindings = KeyBindings::defaults(platform);
        let warnings = bindings.apply(
            self.keybindings
                .iter()
                .map(|(chord, action)| (chord.as_str(), action.as_str())),
        );
        (bindings, warnings)
    }

    /// Everything a new session needs, for `profile` (or the default profile) at `size`.
    pub fn session_config(
        &self,
        profile: Option<&str>,
        appearance: Appearance,
        size: GridSize,
    ) -> SessionConfig {
        let terminal = &self.terminal;
        let chosen = self.profile(profile);
        let mut env: BTreeMap<String, String> = terminal.env.clone();
        if let Some(p) = chosen {
            env.extend(p.env.clone());
        }
        let cwd = chosen
            .and_then(|p| p.cwd.as_deref())
            .or(terminal.cwd.as_deref())
            .map(expand_home);
        SessionConfig {
            command: chosen
                .and_then(|p| p.command.clone())
                .unwrap_or_else(|| terminal.command.clone()),
            cwd,
            env: env.into_iter().collect(),
            size,
            theme: self.theme(appearance, profile).0,
            scrollback_bytes: Some(
                usize::try_from(terminal.scrollback_mb).unwrap_or(usize::MAX) << 20,
            ),
            cursor_style: match terminal.cursor_style {
                CursorStyleName::Block => CursorStyle::Block,
                CursorStyleName::Bar => CursorStyle::Bar,
                CursorStyleName::Underline => CursorStyle::Underline,
            },
            cursor_blink: terminal.cursor_blink,
            option_as_alt: match terminal.option_as_alt {
                OptionAsAltName::None => OptionAsAlt::None,
                OptionAsAltName::Left => OptionAsAlt::Left,
                OptionAsAltName::Right => OptionAsAlt::Right,
                OptionAsAltName::Both => OptionAsAlt::Both,
            },
            double_click: Duration::from_millis(u64::from(terminal.double_click_ms)),
        }
    }
}

impl ThemeConfig {
    /// Apply the colours set in this layer to `theme`.
    fn apply(&self, theme: &mut Theme, warnings: &mut Vec<String>) {
        let mut parse = |name: &str, value: &Option<String>| -> Option<Rgb> {
            let value = value.as_deref()?;
            let color = kukka_vt::parse_color(value);
            if color.is_none() {
                warnings.push(format!("theme.{name}: invalid colour `{value}`"));
            }
            color
        };
        if let Some(c) = parse("foreground", &self.foreground) {
            theme.foreground = c;
        }
        if let Some(c) = parse("background", &self.background) {
            theme.background = c;
        }
        if let Some(c) = parse("cursor", &self.cursor) {
            theme.cursor = Some(c);
        }
        if let Some(c) = parse("cursor_text", &self.cursor_text) {
            theme.cursor_text = Some(c);
        }
        if let Some(c) = parse("selection_foreground", &self.selection_foreground) {
            theme.selection_foreground = Some(c);
        }
        if let Some(c) = parse("selection_background", &self.selection_background) {
            theme.selection_background = Some(c);
        }
        if let Some(c) = parse("search_match", &self.search_match) {
            theme.search_match = c;
        }
        if let Some(c) = parse("search_match_active", &self.search_match_active) {
            theme.search_match_active = c;
        }
        let entries = self.palette.iter().take(16).enumerate().chain(
            self.palette_overrides
                .iter()
                .map(|(i, v)| (usize::from(*i), v)),
        );
        for (index, value) in entries {
            if let Some(c) = parse(&format!("palette[{index}]"), &Some(value.clone())) {
                theme.palette[index] = c;
            }
        }
    }
}

fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix('~'), etcetera::home_dir()) {
        (Some(rest), Ok(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            home.join(rest.trim_start_matches(['/', '\\']))
        }
        _ => PathBuf::from(path),
    }
}

/// Watches the config file and calls back with the reloaded config after it changes.
/// Editors that save by writing a new file and renaming it over the old one are handled.
pub struct ConfigWatcher {
    _debouncer: Debouncer<RecommendedWatcher>,
}

impl ConfigWatcher {
    /// Watch `path`. `on_change` runs on the watcher's thread with the new config, or the
    /// error if the file no longer parses (keep the old config then).
    pub fn watch(
        path: PathBuf,
        on_change: impl Fn(Result<Config, ConfigError>) + Send + 'static,
    ) -> notify_debouncer_mini::notify::Result<Self> {
        let dir = path
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        std::fs::create_dir_all(&dir).map_err(notify_debouncer_mini::notify::Error::io)?;
        // Event paths are canonical on some platforms (e.g. /private/var on macOS).
        let canonical_dir = dir.canonicalize().unwrap_or_else(|_| dir.clone());
        let file_name = path.file_name().map(ToOwned::to_owned);
        let mut debouncer = new_debouncer(
            Duration::from_millis(50),
            move |result: DebounceEventResult| {
                let Ok(events) = result else { return };
                let ours = events.iter().any(|event| {
                    event.path.file_name() == file_name.as_deref()
                        && event.path.parent().is_some_and(|parent| {
                            parent == canonical_dir
                                || parent.canonicalize().is_ok_and(|p| p == canonical_dir)
                        })
                });
                if ours {
                    on_change(Config::load(&path));
                }
            },
        )?;
        debouncer
            .watcher()
            .watch(&dir, RecursiveMode::NonRecursive)?;
        Ok(Self {
            _debouncer: debouncer,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_file_is_the_default() {
        assert_eq!(Config::from_toml("").unwrap(), Config::default());
    }

    #[test]
    fn template_parses_to_the_defaults() {
        assert_eq!(Config::from_toml(TEMPLATE).unwrap(), Config::default());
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
            foreground = "#eeeeee"
            background = "black"
            palette = ["#000000", "#ff0000"]
            palette_overrides = { 196 = "#ff1111" }

            [light_theme]
            background = "#ffffff"
            foreground = "#111111"

            [profiles.work]
            command = ["/bin/bash", "-l"]
            cwd = "~/work"
            env = { WORK = "1" }
            theme = { cursor = "orange" }

            [keybindings]
            "cmd+t" = "unbind"
            "cmd+shift+t" = "new_tab"
            "##,
        )
        .unwrap();
        assert_eq!(config.font.family.as_deref(), Some("JetBrains Mono"));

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
            bindings
                .chord_for(crate::action::Action::NewTab)
                .unwrap()
                .to_string(),
            "shift+super+t"
        );
    }

    #[test]
    fn reports_errors() {
        let err = Config::from_toml("[font]\nsise = 12\n").unwrap_err();
        assert!(err.contains("sise"), "{err}");
        let config = Config::from_toml("[theme]\nforeground = \"not-a-colour\"\n").unwrap();
        let (_, warnings) = config.theme(Appearance::Dark, None);
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn watcher_reports_changes() {
        let dir = std::env::temp_dir().join(format!("kukka-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("config.toml");
        let (tx, rx) = std::sync::mpsc::channel();
        let _watcher = ConfigWatcher::watch(path.clone(), move |result| {
            let _ = tx.send(result.map(|c| c.font.size));
        })
        .unwrap();
        // Save the way editors do: write elsewhere, rename over the file.
        let tmp = dir.join("config.toml.tmp");
        std::fs::write(&tmp, "[font]\nsize = 20\n").unwrap();
        std::fs::rename(&tmp, &path).unwrap();
        let size = rx.recv_timeout(Duration::from_secs(10)).unwrap().unwrap();
        assert!((size - 20.0).abs() < f32::EPSILON);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
