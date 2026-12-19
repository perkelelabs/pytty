//! GNOME's own keyboard shortcuts, read and changed with the host's `gsettings` (through
//! `flatpak-spawn --host` inside Flatpak, see docs/linux.md#packaging-and-flatpak). The
//! shortcut editor shows the GNOME shortcuts that take a pytty shortcut first, and can
//! remove one accelerator from such a GNOME setting. The same schemas as the Rektangel
//! extension. Where the desktop has no GlobalShortcuts portal, the hotkey window gets a
//! custom shortcut of GNOME Settings that only pytty changes ([`set_hotkey`]). Every function
//! here that runs `gsettings` blocks: call it through `gio::spawn_blocking`.

use std::process::Command;
use std::sync::Mutex;

use gtk::gdk;
use gtk::glib::{self, prelude::ToVariant, translate::IntoGlib};
use pytty_core::{KeyChord, Mods};

use super::keys;

/// The schemas with lists of accelerators (`as` keys).
const SCHEMAS: &[&str] = &[
    "org.gnome.desktop.wm.keybindings",
    "org.gnome.mutter.keybindings",
    "org.gnome.mutter.wayland.keybindings",
    "org.gnome.shell.keybindings",
    "org.gnome.settings-daemon.plugins.media-keys",
    "org.freedesktop.ibus.panel.emoji",
];
const MEDIA_KEYS: &str = "org.gnome.settings-daemon.plugins.media-keys";
/// Relocatable: one path per custom shortcut of GNOME Settings, each with one binding.
const CUSTOM: &str = "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding";
/// The key of `MEDIA_KEYS` that lists the paths of the custom shortcuts.
const CUSTOM_LIST: &str = "custom-keybindings";
/// The custom shortcut of the hotkey window. pytty changes no other custom shortcut.
const HOTKEY_PATH: &str =
    "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/pytty-hotkey-window/";
/// Its name in Settings > Keyboard > Custom Shortcuts.
const HOTKEY_NAME: &str = "pytty Hotkey Window";
/// One change of the hotkey shortcut at a time: each one reads and writes the list.
static HOTKEY_LOCK: Mutex<()> = Mutex::new(());

/// One GNOME setting that holds accelerators.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GnomeBinding {
    /// Schema, with `:<path>` for a custom shortcut.
    pub schema: String,
    pub key: String,
    /// What GNOME calls it, for example "Hide all normal windows".
    pub title: String,
    pub accels: Vec<String>,
}

impl GnomeBinding {
    /// A custom shortcut of GNOME Settings. The editor does not change these: the user
    /// knows them by name, in Settings > Keyboard.
    pub fn is_custom(&self) -> bool {
        self.schema.starts_with(CUSTOM)
    }

    /// The custom shortcut that pytty keeps for the hotkey window ([`set_hotkey`]).
    pub fn is_pytty_hotkey(&self) -> bool {
        self.schema == hotkey_schema()
    }
}

/// The GNOME shortcuts as last read.
#[derive(Clone, Debug, Default)]
pub struct GnomeKeys {
    pub bindings: Vec<GnomeBinding>,
    /// The key name of the key above Tab, which GNOME calls `Above_Tab`.
    pub above_tab: Option<String>,
}

impl GnomeKeys {
    /// The GNOME settings that have `chord` as one of their accelerators.
    pub fn conflicts(&self, chord: &KeyChord) -> Vec<&GnomeBinding> {
        let Some(wanted) = chord_accel(chord) else {
            return Vec::new();
        };
        self.bindings
            .iter()
            .filter(|b| {
                b.accels
                    .iter()
                    .any(|a| parse_accel(a, self.above_tab.as_deref()) == Some(wanted))
            })
            .collect()
    }
}

/// An accelerator as compared: core modifiers and the lowercase keyval.
type Accel = (Mods, u32);

fn chord_accel(chord: &KeyChord) -> Option<Accel> {
    Some((chord.mods, keys::keyval(chord)?.to_lower().into_glib()))
}

/// `<Super><Shift>d` or `<Primary>Page_Down` as compared. `None` when the accelerator has
/// a modifier that pytty shortcuts never have (Hyper, Meta, Mod3...) or an unknown key.
fn parse_accel(accel: &str, above_tab: Option<&str>) -> Option<Accel> {
    let mut mods = Mods::empty();
    let mut rest = accel.trim();
    while let Some(after) = rest.strip_prefix('<') {
        let (name, tail) = after.split_once('>')?;
        mods |= match name.to_ascii_lowercase().as_str() {
            "control" | "ctrl" | "primary" => Mods::CTRL,
            "shift" => Mods::SHIFT,
            "alt" | "mod1" => Mods::ALT,
            "super" | "mod4" => Mods::SUPER,
            _ => return None,
        };
        rest = tail;
    }
    let name = match above_tab {
        Some(key) if rest.eq_ignore_ascii_case("Above_Tab") => key,
        _ => rest,
    };
    let keyval = gdk::Key::from_name(name)?;
    (keyval != gdk::Key::VoidSymbol).then(|| (mods, keyval.to_lower().into_glib()))
}

/// `accels` without the entries that are `chord`.
fn without(accels: &[String], chord: &KeyChord, above_tab: Option<&str>) -> Vec<String> {
    let wanted = chord_accel(chord);
    accels
        .iter()
        .filter(|a| parse_accel(a, above_tab) != wanted)
        .cloned()
        .collect()
}

/// The `as` keys of `gsettings list-recursively` output: `schema key ['<Super>d']`.
fn parse_list(output: &str) -> Vec<(String, String, Vec<String>)> {
    output
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, ' ');
            let (schema, key, value) = (parts.next()?, parts.next()?, parts.next()?);
            let accels = parse_strv(value)?;
            Some((schema.to_owned(), key.to_owned(), accels))
        })
        .collect()
}

pub fn parse_strv(value: &str) -> Option<Vec<String>> {
    glib::Variant::parse(Some(glib::VariantTy::STRING_ARRAY), value.trim())
        .ok()?
        .get::<Vec<String>>()
}

fn parse_string(value: &str) -> Option<String> {
    glib::Variant::parse(Some(glib::VariantTy::STRING), value.trim())
        .ok()?
        .get::<String>()
}

/// "switch-to-workspace-left" -> "Switch to workspace left": for keys whose schema is not
/// installed here (inside Flatpak only the desktop schemas of the runtime are).
fn title_from_key(key: &str) -> String {
    let words = key.replace('-', " ");
    let mut chars = words.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// The summary of the key in its schema, if this process has the schema.
fn summary(schema: &str, key: &str) -> Option<String> {
    let source = gtk::gio::SettingsSchemaSource::default()?;
    let schema = source.lookup(schema, true)?;
    schema
        .has_key(key)
        .then(|| schema.key(key).summary())
        .flatten()
        .map(|s| s.to_string())
}

/// The directories of the desktop's own `gsettings` (the last one is for NixOS). The
/// user's `PATH` can have another one first. Homebrew's has no dconf: it shows the schema
/// defaults and writes a keyfile that GNOME does not read.
const SYSTEM_PATH: &str = "/usr/bin:/bin:/run/current-system/sw/bin";

/// `gsettings` on the host.
fn gsettings(args: &[&str]) -> Command {
    command(std::path::Path::new("/.flatpak-info").exists(), args)
}

/// `env PATH=... gsettings`, because `flatpak-spawn --env=PATH=...` does not change where
/// the Flatpak session helper finds the program.
fn command(flatpak: bool, args: &[&str]) -> Command {
    system_command(flatpak, "gsettings", args)
}

/// `program` of the desktop (found in [`SYSTEM_PATH`]) on the host.
fn system_command(flatpak: bool, program: &str, args: &[&str]) -> Command {
    let mut command = if flatpak {
        let mut command = Command::new("flatpak-spawn");
        command.args(["--host", "env"]);
        command
    } else {
        Command::new("env")
    };
    command.arg(format!("PATH={SYSTEM_PATH}")).arg(program);
    command.args(args);
    command
}

/// `program` of the desktop on the host, as `gsettings` runs here.
pub fn host_program(program: &str, args: &[&str]) -> Command {
    system_command(
        std::path::Path::new("/.flatpak-info").exists(),
        program,
        args,
    )
}

/// The standard output of a successful `gsettings` run.
pub fn run(args: &[&str]) -> Result<String, String> {
    let output = gsettings(args)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|err| format!("cannot run gsettings: {err}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Reads the GNOME shortcuts. Blocks. A schema that the host does not have is left out,
/// so outside GNOME the list is empty.
pub fn read(above_tab: Option<String>) -> GnomeKeys {
    let mut bindings = Vec::new();
    for schema in SCHEMAS {
        let Ok(output) = run(&["list-recursively", schema]) else {
            continue;
        };
        for (found, key, accels) in parse_list(&output) {
            if found != *schema {
                continue;
            }
            if key == "custom-keybindings" {
                bindings.extend(accels.iter().filter_map(|path| read_custom(path)));
                continue;
            }
            let title = summary(schema, &key).unwrap_or_else(|| title_from_key(&key));
            bindings.push(GnomeBinding {
                schema: found,
                key,
                title,
                accels,
            });
        }
    }
    GnomeKeys {
        bindings,
        above_tab,
    }
}

fn read_custom(path: &str) -> Option<GnomeBinding> {
    let valid = path.starts_with('/')
        && path.ends_with('/')
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/_-".contains(c));
    if !valid {
        return None;
    }
    let schema = format!("{CUSTOM}:{path}");
    let get = |key: &str| {
        run(&["get", &schema, key])
            .ok()
            .as_deref()
            .and_then(parse_string)
    };
    let binding = get("binding").filter(|b| !b.is_empty())?;
    let name = get("name").unwrap_or_default();
    Some(GnomeBinding {
        schema,
        key: "binding".to_owned(),
        title: name,
        accels: vec![binding],
    })
}

/// Removes `chord` from the accelerators of `binding` and keeps the others. Blocks.
/// Returns the old list, for an undo with [`write`].
pub fn remove(
    binding: &GnomeBinding,
    chord: &KeyChord,
    above_tab: Option<&str>,
) -> Result<Vec<String>, String> {
    let output = run(&["get", &binding.schema, &binding.key])?;
    let old = parse_strv(&output).ok_or("the setting is not a list of accelerators")?;
    write(binding, &without(&old, chord, above_tab))?;
    Ok(old)
}

/// Sets the accelerators of `binding`. Blocks.
pub fn write(binding: &GnomeBinding, accels: &[String]) -> Result<(), String> {
    let value = accels.to_variant().print(false);
    run(&["set", &binding.schema, &binding.key, &value])?;
    apply_static_media_key(binding);
    Ok(())
}

/// gnome-settings-daemon reads `<name>` and `<name>-static` of media-keys as one
/// shortcut, but applies a change only when `<name>` changes (GNOME 46). So write the
/// sibling again with its own value: the reset and the set each change the stored value.
fn apply_static_media_key(binding: &GnomeBinding) {
    let Some(sibling) = binding.key.strip_suffix("-static") else {
        return;
    };
    if binding.schema != MEDIA_KEYS {
        return;
    }
    if let Ok(value) = run(&["get", MEDIA_KEYS, sibling]) {
        let _ = run(&["reset", MEDIA_KEYS, sibling]);
        let _ = run(&["set", MEDIA_KEYS, sibling, value.trim()]);
    }
}

/// True in a GNOME session: `XDG_CURRENT_DESKTOP` (`ubuntu:GNOME`) names GNOME. There
/// gnome-settings-daemon runs the custom shortcuts of GNOME Settings.
pub fn is_gnome(current_desktop: Option<&str>) -> bool {
    current_desktop.is_some_and(|desktops| {
        desktops
            .split(':')
            .any(|desktop| desktop.eq_ignore_ascii_case("GNOME"))
    })
}

fn hotkey_schema() -> String {
    format!("{CUSTOM}:{HOTKEY_PATH}")
}

/// Gives pytty's custom shortcut of GNOME Settings the accelerator `accel` (`<Control>grave`)
/// and `command`, and adds it to the list of custom shortcuts. Safe to repeat. Blocks.
pub fn set_hotkey(accel: &str, command: &str) -> Result<(), String> {
    let _one_at_a_time = HOTKEY_LOCK.lock();
    run_all(set_hotkey_args(&custom_list()?, accel, command))
}

/// Removes pytty's custom shortcut of GNOME Settings, if there is one. Blocks.
pub fn remove_hotkey() -> Result<(), String> {
    let _one_at_a_time = HOTKEY_LOCK.lock();
    run_all(remove_hotkey_args(&custom_list()?))
}

/// The paths of the custom shortcuts of GNOME Settings.
fn custom_list() -> Result<Vec<String>, String> {
    let output = run(&["get", MEDIA_KEYS, CUSTOM_LIST])?;
    parse_strv(&output).ok_or_else(|| "the list of custom shortcuts is not a list".to_owned())
}

fn run_all(runs: Vec<Vec<String>>) -> Result<(), String> {
    for args in runs {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        run(&args)?;
    }
    Ok(())
}

/// The `gsettings` runs that make pytty's custom shortcut run `command` on `accel`, for the
/// list of custom shortcuts `list`. The keys come first, so GNOME never sees the shortcut
/// without its binding. The list keeps every other entry, in its order.
fn set_hotkey_args(list: &[String], accel: &str, command: &str) -> Vec<Vec<String>> {
    let schema = hotkey_schema();
    let mut runs: Vec<Vec<String>> = [
        ("name", HOTKEY_NAME),
        ("command", command),
        ("binding", accel),
    ]
    .into_iter()
    .map(|(key, value)| {
        vec![
            "set".to_owned(),
            schema.clone(),
            key.to_owned(),
            value.to_variant().print(false).to_string(),
        ]
    })
    .collect();
    if !list.iter().any(|path| path == HOTKEY_PATH) {
        let mut with = list.to_vec();
        with.push(HOTKEY_PATH.to_owned());
        runs.push(set_list_args(&with));
    }
    runs
}

/// The `gsettings` runs that remove pytty's custom shortcut from `list` and clear its keys;
/// none when the list does not have it.
fn remove_hotkey_args(list: &[String]) -> Vec<Vec<String>> {
    if !list.iter().any(|path| path == HOTKEY_PATH) {
        return Vec::new();
    }
    let without: Vec<String> = list
        .iter()
        .filter(|path| *path != HOTKEY_PATH)
        .cloned()
        .collect();
    let schema = hotkey_schema();
    std::iter::once(set_list_args(&without))
        .chain(
            ["name", "command", "binding"]
                .map(|key| vec!["reset".to_owned(), schema.clone(), key.to_owned()]),
        )
        .collect()
}

fn set_list_args(list: &[String]) -> Vec<String> {
    vec![
        "set".to_owned(),
        MEDIA_KEYS.to_owned(),
        CUSTOM_LIST.to_owned(),
        // With the type, so an empty list is `@as []`.
        list.to_variant().print(true).to_string(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chord(text: &str) -> KeyChord {
        text.parse().unwrap()
    }

    fn binding(key: &str, accels: &[&str]) -> GnomeBinding {
        GnomeBinding {
            schema: "org.gnome.desktop.wm.keybindings".to_owned(),
            key: key.to_owned(),
            title: title_from_key(key),
            accels: accels.iter().map(|a| (*a).to_owned()).collect(),
        }
    }

    #[test]
    fn reads_gsettings_lists() {
        let output = "org.gnome.desktop.wm.keybindings show-desktop ['<Super>d']\n\
            org.gnome.desktop.wm.keybindings always-on-top @as []\n\
            org.gnome.desktop.wm.keybindings switch-to-workspace-left ['<Super>Page_Up', '<Control><Alt>Left']\n\
            org.gnome.mutter.keybindings toggle-tiled-left ['<Super>Left']\n\
            org.freedesktop.ibus.panel.emoji font 'Monospace 16'\n";
        let list = parse_list(output);
        assert_eq!(list.len(), 4, "{list:?}");
        assert_eq!(list[0].1, "show-desktop");
        assert_eq!(list[0].2, ["<Super>d"]);
        assert!(list[1].2.is_empty());
        assert_eq!(list[2].2, ["<Super>Page_Up", "<Control><Alt>Left"]);
        assert_eq!(parse_string("'<Super>t'").as_deref(), Some("<Super>t"));
    }

    #[test]
    fn finds_the_gnome_settings_that_use_a_chord() {
        let keys = GnomeKeys {
            bindings: vec![
                binding("show-desktop", &["<Super>D"]),
                binding("switch-to-workspace-left", &["<Primary><Alt>Left"]),
                binding("switch-group", &["<Super>Above_Tab"]),
                binding("panel-run-dialog", &["<Hyper>d"]),
                binding("move-to-workspace-1", &["<Shift><Super>Home"]),
            ],
            above_tab: Some("grave".to_owned()),
        };
        let keys_of = |text: &str| -> Vec<String> {
            keys.conflicts(&chord(text))
                .iter()
                .map(|b| b.key.clone())
                .collect()
        };
        assert_eq!(keys_of("super+d"), ["show-desktop"]);
        assert_eq!(keys_of("ctrl+alt+left"), ["switch-to-workspace-left"]);
        assert_eq!(keys_of("super+grave"), ["switch-group"]);
        assert_eq!(keys_of("super+shift+home"), ["move-to-workspace-1"]);
        assert!(keys_of("super+shift+d").is_empty());
        assert!(keys_of("ctrl+alt+right").is_empty());
    }

    #[test]
    fn removes_only_the_chord() {
        let accels: Vec<String> = ["<Super>Page_Up", "<Control><Alt>Left", "<Super><Alt>Left"]
            .map(String::from)
            .to_vec();
        assert_eq!(
            without(&accels, &chord("ctrl+alt+left"), None),
            ["<Super>Page_Up", "<Super><Alt>Left"]
        );
        assert_eq!(without(&accels, &chord("ctrl+x"), None), accels);
    }

    #[test]
    fn runs_gsettings_from_the_system_directories() {
        let argv = |flatpak: bool| -> Vec<String> {
            let command = command(flatpak, &["get", "schema", "key"]);
            std::iter::once(command.get_program())
                .chain(command.get_args())
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect()
        };
        let system = "env PATH=/usr/bin:/bin:/run/current-system/sw/bin gsettings get schema key";
        assert_eq!(argv(false).join(" "), system);
        assert_eq!(
            argv(true).join(" "),
            format!("flatpak-spawn --host {system}")
        );
    }

    const OTHER: &str = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/custom0/";

    fn lines(args: Vec<Vec<String>>) -> Vec<String> {
        args.iter().map(|a| a.join(" ")).collect()
    }

    #[test]
    fn adds_the_hotkey_after_the_other_custom_shortcuts() {
        let schema = format!("{CUSTOM}:{HOTKEY_PATH}");
        let list = vec![OTHER.to_owned()];
        assert_eq!(
            lines(set_hotkey_args(
                &list,
                "<Control>grave",
                "gapplication action com.perkelelabs.PyTTY toggle-quick-terminal"
            )),
            [
                format!("set {schema} name 'pytty Hotkey Window'"),
                format!(
                    "set {schema} command 'gapplication action com.perkelelabs.PyTTY toggle-quick-terminal'"
                ),
                format!("set {schema} binding '<Control>grave'"),
                format!("set {MEDIA_KEYS} custom-keybindings ['{OTHER}', '{HOTKEY_PATH}']"),
            ]
        );
    }

    #[test]
    fn changes_the_hotkey_in_place() {
        let schema = format!("{CUSTOM}:{HOTKEY_PATH}");
        let list = vec![HOTKEY_PATH.to_owned(), OTHER.to_owned()];
        let args = lines(set_hotkey_args(&list, "<Super>F12", "'/opt/my pytty' -q"));
        assert_eq!(args.len(), 3, "the list stays: {args:?}");
        assert_eq!(
            args[1],
            format!(r#"set {schema} command "'/opt/my pytty' -q""#)
        );
        assert_eq!(args[2], format!("set {schema} binding '<Super>F12'"));
    }

    #[test]
    fn removes_only_the_hotkey() {
        let schema = format!("{CUSTOM}:{HOTKEY_PATH}");
        let list = vec![OTHER.to_owned(), HOTKEY_PATH.to_owned()];
        assert_eq!(
            lines(remove_hotkey_args(&list)),
            [
                format!("set {MEDIA_KEYS} custom-keybindings ['{OTHER}']"),
                format!("reset {schema} name"),
                format!("reset {schema} command"),
                format!("reset {schema} binding"),
            ]
        );
        assert_eq!(
            lines(remove_hotkey_args(&[HOTKEY_PATH.to_owned()]))[0],
            format!("set {MEDIA_KEYS} custom-keybindings @as []")
        );
        assert!(remove_hotkey_args(&[OTHER.to_owned()]).is_empty());
        assert!(remove_hotkey_args(&[]).is_empty());
    }

    #[test]
    fn knows_the_hotkey_among_the_custom_shortcuts() {
        let own = GnomeBinding {
            schema: format!("{CUSTOM}:{HOTKEY_PATH}"),
            key: "binding".to_owned(),
            title: HOTKEY_NAME.to_owned(),
            accels: vec!["<Control>grave".to_owned()],
        };
        let other = GnomeBinding {
            schema: format!("{CUSTOM}:{OTHER}"),
            ..own.clone()
        };
        assert!(own.is_pytty_hotkey() && own.is_custom());
        assert!(!other.is_pytty_hotkey() && other.is_custom());
    }

    #[test]
    fn finds_gnome_in_the_current_desktop() {
        assert!(is_gnome(Some("GNOME")));
        assert!(is_gnome(Some("ubuntu:GNOME")));
        assert!(is_gnome(Some("GNOME-Flashback:GNOME")));
        assert!(!is_gnome(Some("KDE")));
        assert!(!is_gnome(Some("sway")));
        assert!(!is_gnome(Some("")));
        assert!(!is_gnome(None));
    }

    #[test]
    fn titles_from_key_names() {
        assert_eq!(
            title_from_key("switch-to-workspace-left"),
            "Switch to workspace left"
        );
    }
}
