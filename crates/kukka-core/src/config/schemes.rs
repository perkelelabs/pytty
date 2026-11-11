//! Colour schemes: the built-in ones, user files in the themes directory (kukka's TOML
//! format or iTerm2 `.itermcolors`), and importing `.itermcolors` files.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use kukka_frame::Rgb;

use super::{Appearance, ColorLayer, ConfigError};
use crate::theme::Theme;

/// Colours layered over kukka's defaults. iTerm2 presets with separate light and dark
/// colours carry both: `colors` is then the dark variant.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ColorScheme {
    pub colors: ColorLayer,
    pub light: Option<ColorLayer>,
}

impl ColorScheme {
    /// The colours for an appearance.
    pub fn variant(&self, appearance: Appearance) -> &ColorLayer {
        match (appearance, &self.light) {
            (Appearance::Light, Some(light)) => light,
            _ => &self.colors,
        }
    }

    /// Light or dark, from the background colour.
    fn appearance(&self) -> Appearance {
        let background = self
            .colors
            .background
            .as_deref()
            .and_then(kukka_vt::parse_color)
            .unwrap_or(Rgb::new(0, 0, 0));
        if background.luminance() > 0.5 {
            Appearance::Light
        } else {
            Appearance::Dark
        }
    }
}

/// A scheme as a picker lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchemeInfo {
    /// What `theme.dark` / `theme.light` name it by.
    pub name: String,
    /// Human-readable name.
    pub title: String,
    /// Whether its background is light or dark (for filtering the two pickers).
    pub appearance: Appearance,
    pub builtin: bool,
    /// The file in the themes directory; `None` for a built-in scheme.
    pub path: Option<PathBuf>,
}

macro_rules! builtin_schemes {
    ($($name:literal => $title:literal),* $(,)?) => {
        const BUILTIN: &[(&str, &str, &str)] = &[
            $( ($name, $title, include_str!(concat!("schemes/", $name, ".toml"))), )*
        ];
    };
}

builtin_schemes! {
    "kukka-dark" => "Kukka Dark",
    "kukka-light" => "Kukka Light",
    "catppuccin-mocha" => "Catppuccin Mocha",
    "catppuccin-latte" => "Catppuccin Latte",
    "dracula" => "Dracula",
    "github-dark" => "GitHub Dark",
    "github-light" => "GitHub Light",
    "gruvbox-dark" => "Gruvbox Dark",
    "gruvbox-light" => "Gruvbox Light",
    "nord" => "Nord",
    "nord-light" => "Nord Light",
    "one-dark" => "One Dark",
    "one-light" => "One Light",
    "rose-pine" => "Rose Pine",
    "rose-pine-dawn" => "Rose Pine Dawn",
    "solarized-dark" => "Solarized Dark",
    "solarized-light" => "Solarized Light",
    "tokyo-night" => "Tokyo Night",
    "tokyo-night-day" => "Tokyo Night Day",
    "tomorrow-night" => "Tomorrow Night",
    "tomorrow" => "Tomorrow",
}

fn builtins() -> &'static [(&'static str, &'static str, ColorScheme)] {
    static PARSED: OnceLock<Vec<(&str, &str, ColorScheme)>> = OnceLock::new();
    PARSED.get_or_init(|| {
        BUILTIN
            .iter()
            .map(|&(name, title, text)| {
                // The files are compiled in and covered by a test; an error is a kukka bug.
                let colors =
                    toml::from_str(text).unwrap_or_else(|err| panic!("scheme {name}: {err}"));
                (
                    name,
                    title,
                    ColorScheme {
                        colors,
                        light: None,
                    },
                )
            })
            .collect()
    })
}

/// A built-in scheme by name.
pub fn builtin_scheme(name: &str) -> Option<&'static ColorScheme> {
    builtins()
        .iter()
        .find(|(n, ..)| *n == name)
        .map(|(.., s)| s)
}

/// Every scheme a picker can offer: the built-in ones, then the files in `themes_dir`
/// (`<name>.toml` or `<name>.itermcolors`; a file named like a built-in scheme replaces
/// it). Unreadable files are left out.
pub fn color_schemes(themes_dir: Option<&Path>) -> Vec<SchemeInfo> {
    let mut list: Vec<SchemeInfo> = Vec::new();
    for (name, title, scheme) in builtins() {
        list.push(SchemeInfo {
            name: (*name).to_owned(),
            title: (*title).to_owned(),
            appearance: scheme.appearance(),
            builtin: true,
            path: None,
        });
    }
    let entries = themes_dir.and_then(|dir| std::fs::read_dir(dir).ok());
    let mut user: BTreeMap<String, SchemeInfo> = BTreeMap::new();
    for path in entries.into_iter().flatten().flatten().map(|e| e.path()) {
        let Some(name) = scheme_name(&path) else {
            continue;
        };
        // `find_scheme` prefers the TOML file when both exist.
        let toml_listed = user
            .get(&name)
            .and_then(|s| s.path.as_deref())
            .is_some_and(|p| p.extension().is_some_and(|e| e == "toml"));
        if toml_listed {
            continue;
        }
        let Ok(scheme) = load_scheme_file(&path) else {
            continue;
        };
        user.insert(
            name.clone(),
            SchemeInfo {
                title: name.clone(),
                name,
                appearance: scheme.appearance(),
                builtin: false,
                path: Some(path),
            },
        );
    }
    list.retain(|s| !user.contains_key(&s.name));
    list.extend(user.into_values());
    list
}

/// The scheme name a themes-directory file provides, if it is a scheme file with a name
/// that `find_scheme` accepts.
fn scheme_name(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?;
    if !matches!(ext, "toml" | "itermcolors") {
        return None;
    }
    let name = path.file_stem()?.to_str()?;
    check_scheme_name(name).ok()?;
    Some(name.to_owned())
}

/// Find a scheme by name: a file in `themes_dir` first, then the built-in ones.
pub(crate) fn find_scheme(name: &str, themes_dir: Option<&Path>) -> Result<ColorScheme, String> {
    if let Some(dir) = themes_dir.filter(|_| check_scheme_name(name).is_ok()) {
        for ext in ["toml", "itermcolors"] {
            let path = dir.join(format!("{name}.{ext}"));
            if path.is_file() {
                return load_scheme_file(&path).map_err(|err| format!("{}: {err}", path.display()));
            }
        }
    }
    builtin_scheme(name)
        .cloned()
        .ok_or_else(|| format!("unknown colour scheme `{name}`"))
}

/// Whether `name` can name a scheme file in the themes directory on every platform: not
/// empty, no leading dot, no control character and none of `/ \ : < > " | ? *`, which
/// Windows does not allow in a file name (`C:x` names a drive, `ab:cd` a data stream).
pub fn check_scheme_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        Err("The name is empty".into())
    } else if name.starts_with('.') {
        Err("The name starts with a dot".into())
    } else if name
        .chars()
        .any(|c| c.is_control() || "/\\:<>\"|?*".contains(c))
    {
        Err("The name contains a control character or one of / \\ : < > \" | ? *".into())
    } else {
        Ok(())
    }
}

/// Whether a new user scheme can be called `name`: a valid name, no built-in scheme of that
/// name and no scheme file of that name in `themes_dir`, readable or not.
pub fn check_new_scheme(themes_dir: &Path, name: &str) -> Result<(), String> {
    check_scheme_name(name)?;
    if builtin_scheme(name).is_some() {
        return Err("A built-in scheme has this name".into());
    }
    let taken = ["toml", "itermcolors"]
        .iter()
        .any(|ext| themes_dir.join(format!("{name}.{ext}")).exists());
    if taken {
        return Err("A scheme file with this name exists".into());
    }
    Ok(())
}

/// The colours of scheme `name` for an appearance, as its file or built-in TOML sets them.
pub fn scheme_colors(
    name: &str,
    themes_dir: Option<&Path>,
    appearance: Appearance,
) -> Result<ColorLayer, String> {
    Ok(find_scheme(name, themes_dir)?.variant(appearance).clone())
}

/// One colour a scheme sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SchemeColor {
    Foreground,
    Background,
    Cursor,
    CursorText,
    Selection,
    SelectionText,
    /// ANSI colour 0-15.
    Ansi(u8),
}

impl SchemeColor {
    /// The colours that are not ANSI colours.
    pub const MAIN: [Self; 6] = [
        Self::Foreground,
        Self::Background,
        Self::Cursor,
        Self::CursorText,
        Self::Selection,
        Self::SelectionText,
    ];

    /// What the scheme file writes for this colour, if anything.
    pub fn written(self, colors: &ColorLayer) -> Option<&str> {
        let value = match self {
            Self::Foreground => &colors.foreground,
            Self::Background => &colors.background,
            Self::Cursor => &colors.cursor,
            Self::CursorText => &colors.cursor_text,
            Self::Selection => &colors.selection_background,
            Self::SelectionText => &colors.selection_foreground,
            Self::Ansi(i) => {
                return colors
                    .palette_overrides
                    .get(&i)
                    .or_else(|| colors.palette.get(usize::from(i)))
                    .map(String::as_str);
            }
        };
        value.as_deref()
    }

    /// The colour as the renderer draws it on plain text in `theme` (an unset cursor takes
    /// the text colour, an unset selection inverts...).
    pub fn resolve(self, theme: &Theme) -> Rgb {
        let (fg, bg) = (theme.foreground, theme.background);
        match self {
            Self::Foreground => fg,
            Self::Background => bg,
            Self::Cursor => theme.cursor_colors(fg, bg).0,
            Self::CursorText => theme.cursor_colors(fg, bg).1,
            Self::Selection => theme.selected(fg, bg).1,
            Self::SelectionText => theme.selected(fg, bg).0,
            Self::Ansi(i) => theme.palette[usize::from(i)],
        }
    }

    /// Set the colour in `colors`. A palette shorter than an ANSI index is filled with the
    /// colours in effect, and overrides of the listed ANSI colours move into the list, so
    /// nothing hides the edit. Only the first 16 list entries are colours (as in
    /// `ColorLayer::apply`), so overrides of the other palette entries stay.
    fn set(self, colors: &mut ColorLayer, color: Rgb) {
        let value = Some(color.to_hex());
        match self {
            Self::Foreground => colors.foreground = value,
            Self::Background => colors.background = value,
            Self::Cursor => colors.cursor = value,
            Self::CursorText => colors.cursor_text = value,
            Self::Selection => colors.selection_background = value,
            Self::SelectionText => colors.selection_foreground = value,
            Self::Ansi(index) => {
                let index = usize::from(index);
                let mut theme = Theme::default();
                colors.apply(&mut theme, &mut Vec::new());
                for i in 0..colors.palette.len().min(16).max(index + 1) {
                    let effective = theme.palette[i].to_hex();
                    let overridden = colors.palette_overrides.remove(&(i as u8)).is_some();
                    match colors.palette.get_mut(i) {
                        Some(entry) if overridden => *entry = effective,
                        Some(_) => {}
                        None => colors.palette.push(effective),
                    }
                }
                colors.palette[index] = color.to_hex();
            }
        }
    }
}

fn scheme_path(themes_dir: &Path, name: &str) -> Result<PathBuf, ConfigError> {
    check_scheme_name(name).map_err(|message| ConfigError::Invalid {
        key: name.to_owned(),
        message,
    })?;
    Ok(themes_dir.join(format!("{name}.toml")))
}

fn create_themes_dir(themes_dir: &Path) -> Result<(), ConfigError> {
    std::fs::create_dir_all(themes_dir).map_err(|source| ConfigError::Write {
        path: themes_dir.to_owned(),
        source,
    })
}

/// Write `colors` as the new user scheme `<name>.toml` in `themes_dir`. Refused when
/// [`check_new_scheme`] refuses the name, so no file is replaced.
pub fn create_scheme(
    themes_dir: &Path,
    name: &str,
    colors: &ColorLayer,
) -> Result<(), ConfigError> {
    check_new_scheme(themes_dir, name).map_err(|message| ConfigError::Invalid {
        key: name.to_owned(),
        message,
    })?;
    create_themes_dir(themes_dir)?;
    let path = scheme_path(themes_dir, name)?;
    let write = |path: &Path| -> std::io::Result<()> {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)?;
        file.write_all(colors.to_toml().as_bytes())
    };
    write(&path).map_err(|source| ConfigError::Write { path, source })
}

/// Write `colors` as the user scheme `<name>.toml` in `themes_dir`, replacing the file if
/// it exists. A config that names the scheme sees the change after it reloads
/// (`Workspace::reload_config`).
pub fn save_scheme(themes_dir: &Path, name: &str, colors: &ColorLayer) -> Result<(), ConfigError> {
    let path = scheme_path(themes_dir, name)?;
    create_themes_dir(themes_dir)?;
    super::file::write_atomically(&path, &colors.to_toml())
}

/// Set one colour of the user scheme `<name>.toml`.
pub fn set_scheme_color(
    themes_dir: &Path,
    name: &str,
    which: SchemeColor,
    color: Rgb,
) -> Result<(), ConfigError> {
    let path = scheme_path(themes_dir, name)?;
    if matches!(which, SchemeColor::Ansi(i) if i >= 16) {
        return Err(ConfigError::Invalid {
            key: name.to_owned(),
            message: "A scheme has ANSI colours 0 to 15".into(),
        });
    }
    let mut colors = load_scheme_file(&path)
        .map_err(|err| ConfigError::Invalid {
            key: path.display().to_string(),
            message: err,
        })?
        .colors;
    which.set(&mut colors, color);
    save_scheme(themes_dir, name, &colors)
}

/// Remove the file of user scheme `name` from `themes_dir`: `<name>.toml`, else
/// `<name>.itermcolors` (the file `color_schemes` lists). A built-in scheme of the same
/// name is then in effect again. Returns the removed file.
pub fn delete_scheme(themes_dir: &Path, name: &str) -> Result<PathBuf, ConfigError> {
    let toml = scheme_path(themes_dir, name)?;
    let path = [toml.clone(), toml.with_extension("itermcolors")]
        .into_iter()
        .find(|path| path.is_file())
        .ok_or_else(|| ConfigError::Invalid {
            key: name.to_owned(),
            message: "There is no scheme file of this name".into(),
        })?;
    std::fs::remove_file(&path).map_err(|source| ConfigError::Write {
        path: path.clone(),
        source,
    })?;
    Ok(path)
}

/// The colours of scheme `name` alone, over kukka's defaults (no `[colors]` layers), for
/// swatches in a scheme picker. Invalid colours in the scheme are skipped.
pub fn scheme_theme(
    name: &str,
    themes_dir: Option<&Path>,
    appearance: Appearance,
) -> Result<Theme, String> {
    let mut theme = Theme::default();
    find_scheme(name, themes_dir)?
        .variant(appearance)
        .apply(&mut theme, &mut Vec::new());
    Ok(theme)
}

/// Load a scheme file: kukka's TOML format (the keys of `[colors]`) or `.itermcolors`.
pub fn load_scheme_file(path: &Path) -> Result<ColorScheme, String> {
    let data = std::fs::read(path).map_err(|err| err.to_string())?;
    if path.extension().is_some_and(|e| e == "itermcolors") {
        return import_itermcolors(&data);
    }
    let text = String::from_utf8(data).map_err(|_| "not UTF-8".to_owned())?;
    let colors = toml::from_str(&text).map_err(|err: toml::de::Error| err.message().to_owned())?;
    Ok(ColorScheme {
        colors,
        light: None,
    })
}

/// Convert an iTerm2 colour preset (`.itermcolors`, an XML property list). Presets with
/// separate "(Light)" and "(Dark)" colours give both variants.
pub fn import_itermcolors(data: &[u8]) -> Result<ColorScheme, String> {
    let value = plist::Value::from_reader(Cursor::new(data))
        .map_err(|err| format!("not a property list: {err}"))?;
    let dict = value.as_dictionary().ok_or("not an iTerm2 colour preset")?;
    iterm2_colors(dict, true).ok_or_else(|| "no colours found in the preset".to_owned())
}

/// The colours in an iTerm2 colour dictionary (a preset or a profile). With `variants`,
/// "(Light)" and "(Dark)" colours make a dual scheme; without, they are ignored (a profile
/// that does not use separate light and dark colours still stores them). `None` without
/// colours.
pub(crate) fn iterm2_colors(dict: &plist::Dictionary, variants: bool) -> Option<ColorScheme> {
    // Our key (`foreground`, `palette.3`...) to colour, per variant.
    let (mut base, mut dark, mut light) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
    for (key, entry) in dict {
        let (name, variant) = if let Some(name) = key.strip_suffix(" (Dark)") {
            if !variants {
                continue;
            }
            (name, &mut dark)
        } else if let Some(name) = key.strip_suffix(" (Light)") {
            if !variants {
                continue;
            }
            (name, &mut light)
        } else {
            (key.as_str(), &mut base)
        };
        let Some(color) = entry.as_dictionary().and_then(component_color) else {
            continue;
        };
        let ours = match name {
            "Foreground Color" => "foreground".to_owned(),
            "Background Color" => "background".to_owned(),
            "Cursor Color" => "cursor".to_owned(),
            "Cursor Text Color" => "cursor_text".to_owned(),
            "Selection Color" => "selection_background".to_owned(),
            "Selected Text Color" => "selection_foreground".to_owned(),
            _ => match name
                .strip_prefix("Ansi ")
                .and_then(|n| n.strip_suffix(" Color"))
                .and_then(|n| n.parse::<u8>().ok())
                .filter(|n| *n < 16)
            {
                Some(n) => format!("palette.{n}"),
                None => continue,
            },
        };
        variant.insert(ours, color.to_hex());
    }
    if base.is_empty() && dark.is_empty() && light.is_empty() {
        return None;
    }
    let layer = |over: &BTreeMap<String, String>| {
        let mut merged = base.clone();
        merged.extend(over.iter().map(|(k, v)| (k.clone(), v.clone())));
        layer_from(&merged)
    };
    let has_variants = !dark.is_empty() || !light.is_empty();
    Some(ColorScheme {
        colors: layer(&dark),
        light: has_variants.then(|| layer(&light)),
    })
}

/// A Windows Terminal colour scheme or profile (`foreground`, `cursorColor`, `black`...
/// `brightWhite`, as `#rgb` or `#rrggbb`): the colours it sets.
pub(crate) fn windows_terminal_colors(
    object: &serde_json::Map<String, serde_json::Value>,
) -> ColorLayer {
    const PALETTE: [&str; 16] = [
        "black",
        "red",
        "green",
        "yellow",
        "blue",
        "purple",
        "cyan",
        "white",
        "brightBlack",
        "brightRed",
        "brightGreen",
        "brightYellow",
        "brightBlue",
        "brightPurple",
        "brightCyan",
        "brightWhite",
    ];
    let names = [
        ("foreground", "foreground".to_owned()),
        ("background", "background".to_owned()),
        ("cursorColor", "cursor".to_owned()),
        ("selectionBackground", "selection_background".to_owned()),
    ]
    .into_iter()
    .chain(
        PALETTE
            .iter()
            .enumerate()
            .map(|(i, name)| (*name, format!("palette.{i}"))),
    );
    let colors = names
        .filter_map(|(theirs, ours)| {
            let color = kukka_vt::parse_color(object.get(theirs)?.as_str()?)?;
            Some((ours, color.to_hex()))
        })
        .collect();
    layer_from(&colors)
}

fn layer_from(colors: &BTreeMap<String, String>) -> ColorLayer {
    let get = |key: &str| colors.get(key).cloned();
    let mut palette: Vec<String> = Vec::new();
    let mut palette_overrides = BTreeMap::new();
    for i in 0..16u8 {
        match get(&format!("palette.{i}")) {
            Some(c) if palette.len() == usize::from(i) => palette.push(c),
            Some(c) => {
                palette_overrides.insert(i, c);
            }
            None => {}
        }
    }
    ColorLayer {
        foreground: get("foreground"),
        background: get("background"),
        cursor: get("cursor"),
        cursor_text: get("cursor_text"),
        selection_foreground: get("selection_foreground"),
        selection_background: get("selection_background"),
        palette,
        palette_overrides,
        ..ColorLayer::default()
    }
}

/// An iTerm2 colour dictionary (`Red Component`... in 0..1, `Color Space`) as sRGB.
fn component_color(dict: &plist::Dictionary) -> Option<Rgb> {
    let component = |name: &str| dict.get(name).and_then(plist::Value::as_real);
    let mut rgb = [
        component("Red Component")?,
        component("Green Component")?,
        component("Blue Component")?,
    ];
    if dict.get("Color Space").and_then(plist::Value::as_string) == Some("P3") {
        rgb = display_p3_to_srgb(rgb);
    }
    // "sRGB", "Calibrated" (generic RGB) and "Device" are taken as sRGB, as most importers do.
    // Clamped to 0..=255 first, so the cast is exact.
    let byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Some(Rgb::new(byte(rgb[0]), byte(rgb[1]), byte(rgb[2])))
}

fn display_p3_to_srgb([r, g, b]: [f64; 3]) -> [f64; 3] {
    let decode = |v: f64| {
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let encode = |v: f64| {
        let v = v.clamp(0.0, 1.0);
        if v <= 0.003_130_8 {
            v * 12.92
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        }
    };
    let (r, g, b) = (decode(r), decode(g), decode(b));
    [
        encode(1.224_940_2 * r - 0.224_940_2 * g),
        encode(-0.042_056_9 * r + 1.042_056_9 * g),
        encode(-0.019_637_6 * r - 0.078_636_1 * g + 1.098_273_5 * b),
    ]
}

/// Import an iTerm2 `.itermcolors` preset into `themes_dir` as kukka TOML scheme files and
/// return the scheme names to put in `theme.dark` / `theme.light`: one name, or for
/// presets with light and dark colours `<name>` (dark) and `<name>-light`.
pub fn import_scheme(file: &Path, themes_dir: &Path) -> Result<Vec<String>, ConfigError> {
    let invalid = |message: String| ConfigError::Invalid {
        key: file.display().to_string(),
        message,
    };
    let data = std::fs::read(file).map_err(|source| ConfigError::Read {
        path: file.to_owned(),
        source,
    })?;
    let scheme = import_itermcolors(&data).map_err(invalid)?;
    let stem = file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("imported");
    let name: String = stem
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let name = if name.trim_matches('-').is_empty() {
        "imported".to_owned()
    } else {
        name
    };
    let source = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut written = vec![(name.clone(), scheme.colors)];
    if let Some(light) = scheme.light {
        written.push((format!("{name}-light"), light));
    }
    std::fs::create_dir_all(themes_dir).map_err(|source| ConfigError::Write {
        path: themes_dir.to_owned(),
        source,
    })?;
    for (name, colors) in &written {
        let path: PathBuf = themes_dir.join(format!("{name}.toml"));
        let text = format!("# Imported from {source}.\n\n{}", colors.to_toml());
        super::file::write_atomically(&path, &text)?;
    }
    Ok(written.into_iter().map(|(name, _)| name).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_parse_and_cover_both_appearances() {
        let list = color_schemes(None);
        assert_eq!(list.len(), BUILTIN.len());
        for info in &list {
            let scheme = builtin_scheme(&info.name).unwrap();
            assert!(scheme.colors.background.is_some(), "{}", info.name);
            assert_eq!(scheme.colors.palette.len(), 16, "{}", info.name);
            for c in scheme
                .colors
                .palette
                .iter()
                .chain(scheme.colors.foreground.iter())
            {
                assert!(kukka_vt::parse_color(c).is_some(), "{}: {c}", info.name);
            }
        }
        let appearance = |name: &str| list.iter().find(|s| s.name == name).unwrap().appearance;
        assert_eq!(appearance("kukka-dark"), Appearance::Dark);
        assert_eq!(appearance("kukka-light"), Appearance::Light);
        assert_eq!(appearance("solarized-light"), Appearance::Light);
    }

    #[test]
    fn kukka_dark_is_the_default_theme() {
        let mut theme = Theme::default();
        let mut warnings = Vec::new();
        builtin_scheme("kukka-dark")
            .unwrap()
            .colors
            .apply(&mut theme, &mut warnings);
        assert!(warnings.is_empty());
        assert_eq!(theme, Theme::default());
    }

    const PRESET: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Ansi 0 Color</key>
  <dict>
    <key>Color Space</key><string>sRGB</string>
    <key>Red Component</key><real>0.0</real>
    <key>Green Component</key><real>0.0</real>
    <key>Blue Component</key><real>0.0</real>
  </dict>
  <key>Ansi 1 Color</key>
  <dict>
    <key>Red Component</key><real>1</real>
    <key>Green Component</key><real>0.0</real>
    <key>Blue Component</key><real>0.0</real>
  </dict>
  <key>Background Color (Dark)</key>
  <dict>
    <key>Red Component</key><real>0.1</real>
    <key>Green Component</key><real>0.1</real>
    <key>Blue Component</key><real>0.1</real>
  </dict>
  <key>Background Color (Light)</key>
  <dict>
    <key>Color Space</key><string>P3</string>
    <key>Red Component</key><real>1</real>
    <key>Green Component</key><real>1</real>
    <key>Blue Component</key><real>1</real>
  </dict>
  <key>Ansi 9 Color</key>
  <dict>
    <key>Red Component</key><real>1</real>
    <key>Green Component</key><real>0.5</real>
    <key>Blue Component</key><real>0.5</real>
  </dict>
  <key>Selection Color</key>
  <dict>
    <key>Red Component</key><real>0.2</real>
    <key>Green Component</key><real>0.3</real>
    <key>Blue Component</key><real>0.4</real>
  </dict>
</dict>
</plist>"#;

    #[test]
    fn imports_itermcolors() {
        let scheme = import_itermcolors(PRESET.as_bytes()).unwrap();
        let dark = &scheme.colors;
        assert_eq!(dark.palette, vec!["#000000", "#ff0000"]);
        assert_eq!(
            dark.palette_overrides.get(&9).map(String::as_str),
            Some("#ff8080")
        );
        assert_eq!(dark.background.as_deref(), Some("#1a1a1a"));
        assert_eq!(dark.selection_background.as_deref(), Some("#334d66"));
        let light = scheme.light.as_ref().unwrap();
        assert_eq!(
            light.background.as_deref(),
            Some("#ffffff"),
            "P3 white is sRGB white"
        );
        assert_eq!(
            light.palette, dark.palette,
            "shared colours in both variants"
        );
        assert_eq!(scheme.variant(Appearance::Light), light);
        assert!(import_itermcolors(b"<plist><dict/></plist>").is_err());
        assert!(import_itermcolors(b"garbage").is_err());
    }

    #[test]
    fn imports_into_the_themes_dir() {
        let dir = std::env::temp_dir().join(format!("kukka-schemes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let preset = dir.join("My Theme.itermcolors");
        std::fs::write(&preset, PRESET).unwrap();
        let themes = dir.join("themes");
        let names = import_scheme(&preset, &themes).unwrap();
        assert_eq!(names, vec!["my-theme", "my-theme-light"]);
        let loaded = find_scheme("my-theme", Some(&themes)).unwrap();
        assert_eq!(
            loaded.colors,
            import_itermcolors(PRESET.as_bytes()).unwrap().colors
        );
        // .itermcolors files in the themes dir work directly, with both variants.
        std::fs::copy(&preset, themes.join("raw.itermcolors")).unwrap();
        let raw = find_scheme("raw", Some(&themes)).unwrap();
        assert!(raw.light.is_some());
        let listed = color_schemes(Some(&themes));
        let names: Vec<_> = listed
            .iter()
            .filter(|s| !s.builtin)
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(names, ["my-theme", "my-theme-light", "raw"]);
        assert!(find_scheme("../x", Some(&themes)).is_err());
        let light = scheme_theme("raw", Some(&themes), Appearance::Light).unwrap();
        assert_eq!(light.background, Rgb::new(255, 255, 255));
        assert_eq!(light.palette[1], Rgb::new(255, 0, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn creates_edits_and_deletes_user_schemes() {
        let dir = std::env::temp_dir().join(format!("kukka-scheme-edit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let themes = dir.join("themes");
        let nord = scheme_colors("nord", None, Appearance::Dark).unwrap();
        create_scheme(&themes, "My Nord", &nord).unwrap();
        assert_eq!(
            scheme_colors("My Nord", Some(&themes), Appearance::Dark).unwrap(),
            nord
        );
        let info = color_schemes(Some(&themes))
            .into_iter()
            .find(|s| s.name == "My Nord")
            .unwrap();
        assert_eq!(info.path, Some(themes.join("My Nord.toml")));
        assert!(!info.builtin);

        // A new scheme never replaces a file or a built-in scheme, even an unreadable file
        // that `color_schemes` leaves out.
        std::fs::write(themes.join("broken.toml"), "not toml [").unwrap();
        std::fs::write(themes.join("preset.itermcolors"), "garbage").unwrap();
        assert!(
            color_schemes(Some(&themes))
                .iter()
                .all(|s| s.name != "broken")
        );
        for taken in ["My Nord", "broken", "preset", "nord"] {
            assert!(check_new_scheme(&themes, taken).is_err(), "{taken}");
            assert!(create_scheme(&themes, taken, &ColorLayer::default()).is_err());
        }
        assert_eq!(
            std::fs::read_to_string(themes.join("broken.toml")).unwrap(),
            "not toml ["
        );
        // An edit replaces the file.
        save_scheme(&themes, "broken", &nord).unwrap();
        assert_eq!(
            scheme_colors("broken", Some(&themes), Appearance::Dark).unwrap(),
            nord
        );

        let red = Rgb::new(255, 0, 0);
        set_scheme_color(&themes, "My Nord", SchemeColor::Cursor, Rgb::new(1, 2, 3)).unwrap();
        set_scheme_color(&themes, "My Nord", SchemeColor::Ansi(9), red).unwrap();
        let theme = scheme_theme("My Nord", Some(&themes), Appearance::Dark).unwrap();
        assert_eq!(theme.cursor, Some(Rgb::new(1, 2, 3)));
        assert_eq!(theme.palette[9], red);
        let written = scheme_colors("My Nord", Some(&themes), Appearance::Dark).unwrap();
        assert_eq!(SchemeColor::Ansi(9).written(&written), Some("#ff0000"));
        assert_eq!(SchemeColor::Cursor.resolve(&theme), Rgb::new(1, 2, 3));
        assert!(set_scheme_color(&themes, "My Nord", SchemeColor::Ansi(16), red).is_err());
        assert!(set_scheme_color(&themes, "nord", SchemeColor::Cursor, red).is_err());

        // A short palette with an override is filled up to the edited entry.
        std::fs::write(
            themes.join("short.toml"),
            "palette = [\"#010101\"]\npalette_overrides = { 0 = \"#020202\", 5 = \"#050505\" }\n",
        )
        .unwrap();
        set_scheme_color(&themes, "short", SchemeColor::Ansi(3), Rgb::new(3, 3, 3)).unwrap();
        let short = scheme_colors("short", Some(&themes), Appearance::Dark).unwrap();
        let defaults = Theme::default();
        assert_eq!(short.palette.len(), 4);
        assert_eq!(short.palette[0], "#020202");
        assert_eq!(short.palette[1], defaults.palette[1].to_hex());
        assert_eq!(short.palette[3], "#030303");
        assert_eq!(SchemeColor::Ansi(5).written(&short), Some("#050505"));

        for bad in ["", "../x", ".hidden", "a/b", "a\\b", "tab\t", "..", "x/"] {
            assert!(check_scheme_name(bad).is_err(), "{bad:?}");
            assert!(save_scheme(&themes, bad, &nord).is_err(), "{bad:?}");
        }
        // Only the listed file goes: the TOML one, then the preset of the same name.
        std::fs::copy(
            themes.join("preset.itermcolors"),
            themes.join("My Nord.itermcolors"),
        )
        .unwrap();
        assert_eq!(
            delete_scheme(&themes, "My Nord").unwrap(),
            themes.join("My Nord.toml")
        );
        assert!(themes.join("My Nord.itermcolors").exists());
        delete_scheme(&themes, "My Nord").unwrap();
        assert!(find_scheme("My Nord", Some(&themes)).is_err());
        assert!(delete_scheme(&themes, "My Nord").is_err());
        assert!(delete_scheme(&themes, "../config").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An empty directory for one test, removed at the end of the test.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(test: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("kukka-{test}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl std::ops::Deref for TempDir {
        type Target = Path;

        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_ansi_edit_keeps_overrides_above_the_16_colours() {
        let themes = TempDir::new("scheme-long-palette");
        let palette = vec!["\"#010101\""; 17].join(", ");
        std::fs::write(
            themes.join("long.toml"),
            format!("palette = [{palette}]\npalette_overrides = {{ 16 = \"#ff0000\" }}\n"),
        )
        .unwrap();

        set_scheme_color(&themes, "long", SchemeColor::Ansi(1), Rgb::new(2, 2, 2)).unwrap();

        let theme = scheme_theme("long", Some(&themes), Appearance::Dark).unwrap();
        assert_eq!(theme.palette[1], Rgb::new(2, 2, 2));
        assert_eq!(theme.palette[16], Rgb::new(255, 0, 0));
    }

    #[test]
    fn an_ansi_edit_accepts_a_palette_longer_than_256_entries() {
        let themes = TempDir::new("scheme-huge-palette");
        let palette = vec!["\"#010101\""; 300].join(", ");
        std::fs::write(themes.join("huge.toml"), format!("palette = [{palette}]\n")).unwrap();

        set_scheme_color(&themes, "huge", SchemeColor::Ansi(0), Rgb::new(2, 2, 2)).unwrap();

        let theme = scheme_theme("huge", Some(&themes), Appearance::Dark).unwrap();
        assert_eq!(theme.palette[0], Rgb::new(2, 2, 2));
    }

    #[test]
    fn scheme_names_are_plain_file_names_on_every_platform() {
        for bad in [
            "", " ", "..", ".hidden", "../x", "a/b", "x/", "a\\b", "tab\t", "C:", "C:x", "ab:cd",
            "a<b", "a>b", "a\"b", "a|b", "a?b", "a*b",
        ] {
            assert!(check_scheme_name(bad).is_err(), "{bad:?}");
        }
        for good in ["nord", "My Nord", "my-theme_2", "a.b", "Väri"] {
            assert!(check_scheme_name(good).is_ok(), "{good:?}");
        }
        for (name, ..) in builtins() {
            assert!(check_scheme_name(name).is_ok(), "{name}");
        }
    }

    #[test]
    fn the_list_leaves_out_files_whose_name_is_not_a_scheme_name() {
        let themes = TempDir::new("scheme-hidden-name");
        std::fs::write(themes.join(".hidden.toml"), "").unwrap();

        let listed = color_schemes(Some(&themes));

        assert!(listed.iter().all(|s| s.builtin), "{listed:?}");
    }
}
