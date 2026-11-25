//! kukka's GNOME Shell extension "kukka Hotkey Window" (`apps/linux/gnome-shell-extension/`,
//! docs/linux.md "GNOME Shell extension"). GNOME places every new window itself; the
//! extension runs in GNOME Shell and puts the hotkey window where `[hotkey]` says.
//!
//! This module serves the D-Bus object that the extension reads, knows when the extension
//! is active, and installs, updates, turns on and removes it, each only after a click in
//! Preferences > Hotkey Window. All of it happens only where
//! [`Desktop::uses_extension`](super::quick::Desktop::uses_extension) says so: on any
//! other desktop there is no object, no host command, no row and no log line.

use std::cell::{Cell, RefCell};
use std::process::Stdio;
use std::rc::Rc;
use std::sync::Mutex;

use adw::prelude::*;
use gtk::{gio, glib};
use kukka_core::config::HotkeyConfig;
use kukka_core::hotkey_frame::Length;

use super::app::{KukkaApplication, with_ws};
use super::quick::{self, Desktop, Lengths};
use super::{gnome_keys, hotkey};

pub const UUID: &str = "hotkey-window@kukka.dev";
const OBJECT_PATH: &str = "/dev/kukka/Kukka/QuickTerminal";
const INTERFACE: &str = "dev.kukka.Kukka.QuickTerminal";
/// The `Version` property: the D-Bus contract (`CONTRACT` in extension.js). 2: the
/// placement has `height` and `width` (a share or pixels) in place of a percentage.
const CONTRACT: u32 = 2;
/// The version of the bundled extension (`VERSION` in extension.js).
const VERSION: u32 = 1;
/// The major versions of GNOME Shell in metadata.json.
const SHELL_VERSIONS: &[u32] = &[46, 47, 48, 49, 50];
/// The files of the extension, in the binary until the user selects Install.
const FILES: &[(&str, &str)] = &[
    (
        "metadata.json",
        include_str!("../../gnome-shell-extension/metadata.json"),
    ),
    (
        "extension.js",
        include_str!("../../gnome-shell-extension/extension.js"),
    ),
    (
        "frame.js",
        include_str!("../../gnome-shell-extension/frame.js"),
    ),
];

const INTROSPECTION: &str = r#"<node>
  <interface name="dev.kukka.Kukka.QuickTerminal">
    <property name="Version" type="u" access="read"/>
    <method name="GetPlacement"><arg name="placement" type="a{sv}" direction="out"/></method>
    <method name="Hello"><arg name="extension" type="a{sv}" direction="in"/></method>
    <method name="Goodbye"/>
    <signal name="PlacementChanged"><arg name="placement" type="a{sv}"/></signal>
  </interface>
</node>"#;

/// The extension between its `Hello` and its `Goodbye` (or until it leaves the bus).
struct Peer {
    name: String,
    version: u32,
    /// The contract that it reads. An extension of contract 1 says no contract: it does not
    /// read the placement of this kukka and stays idle until the user updates it.
    contract: u32,
    /// Ends the watch of its bus name (gio does not export the type of the watch id).
    unwatch: Box<dyn FnOnce()>,
}

struct Service {
    connection: gio::DBusConnection,
    peer: Option<Peer>,
    /// The last placement sent, so that a change goes out once.
    sent: Option<glib::Variant>,
    /// Called when the extension comes or goes.
    listeners: Vec<Box<dyn Fn()>>,
}

thread_local! {
    static SERVICE: RefCell<Option<Service>> = const { RefCell::new(None) };
}

/// Serves the D-Bus object, on the desktop that uses the extension only.
pub fn start(app: &KukkaApplication) {
    if !Desktop::current().uses_extension() {
        return;
    }
    let Some(connection) = app.dbus_connection() else {
        return;
    };
    let info = gio::DBusNodeInfo::for_xml(INTROSPECTION)
        .ok()
        .and_then(|node| node.lookup_interface(INTERFACE))
        .expect("a valid interface description");
    let registered = connection
        .register_object(OBJECT_PATH, &info)
        .method_call(|_, sender, _, _, method, parameters, invocation| {
            method_call(sender, method, &parameters, invocation);
        })
        .property(|_, _, _, _, _| CONTRACT.to_variant())
        .build();
    match registered {
        Ok(_) => {
            SERVICE.set(Some(Service {
                connection,
                peer: None,
                sent: None,
                listeners: Vec::new(),
            }));
            // An extension that asked before the object was there waits for this signal.
            placement_changed();
        }
        Err(err) => glib::g_warning!("kukka", "GNOME Shell extension object: {err}"),
    }
}

fn method_call(
    sender: Option<&str>,
    method: &str,
    parameters: &glib::Variant,
    invocation: gio::DBusMethodInvocation,
) {
    match method {
        "GetPlacement" => {
            invocation.return_value(Some(&glib::Variant::tuple_from_iter([placement()])));
        }
        "Hello" => {
            let extension = glib::VariantDict::new(Some(&parameters.child_value(0)));
            let number = |key| extension.lookup::<u32>(key).ok().flatten();
            let (version, contract) = (number("version").unwrap_or(0), number("contract"));
            invocation.return_value(None);
            if let Some(sender) = sender {
                hello(sender, version, contract.unwrap_or(1));
            }
        }
        "Goodbye" => {
            invocation.return_value(None);
            if let Some(sender) = sender {
                goodbye(sender);
            }
        }
        _ => invocation.return_dbus_error(
            "org.freedesktop.DBus.Error.UnknownMethod",
            &format!("no method {method}"),
        ),
    }
}

fn hello(sender: &str, version: u32, contract: u32) {
    let name = sender.to_owned();
    SERVICE.with_borrow_mut(|service| {
        let Some(service) = service else { return };
        if let Some(old) = service.peer.take() {
            (old.unwatch)();
        }
        let watch = gio::bus_watch_name_on_connection(
            &service.connection,
            &name,
            gio::BusNameWatcherFlags::NONE,
            |_, _, _| {},
            |_, name| goodbye(name),
        );
        service.peer = Some(Peer {
            name,
            version,
            contract,
            unwatch: Box::new(move || gio::bus_unwatch_name(watch)),
        });
    });
    changed();
}

fn goodbye(sender: &str) {
    let left = SERVICE.with_borrow_mut(|service| {
        let service = service.as_mut()?;
        if service
            .peer
            .as_ref()
            .is_some_and(|peer| peer.name == sender)
        {
            service.peer.take()
        } else {
            None
        }
    });
    if let Some(peer) = left {
        (peer.unwatch)();
        changed();
    }
}

/// Tells the listeners that the extension came or went (after the borrow ends: they read
/// the state).
fn changed() {
    let listeners = SERVICE.with_borrow_mut(|service| {
        service
            .as_mut()
            .map(|s| std::mem::take(&mut s.listeners))
            .unwrap_or_default()
    });
    for listener in &listeners {
        listener();
    }
    SERVICE.with_borrow_mut(|service| {
        if let Some(service) = service {
            let added = std::mem::replace(&mut service.listeners, listeners);
            service.listeners.extend(added);
        }
    });
}

/// Calls `listener` when the extension comes or goes.
pub fn connect_changed(listener: impl Fn() + 'static) {
    SERVICE.with_borrow_mut(|service| {
        if let Some(service) = service {
            service.listeners.push(Box::new(listener));
        }
    });
}

/// The version of the active extension; `None` when no extension is active, also when an
/// extension of an older contract is there: it does not place the window.
pub fn active() -> Option<u32> {
    SERVICE.with_borrow(|service| {
        let peer = service.as_ref()?.peer.as_ref()?;
        (peer.contract == CONTRACT).then_some(peer.version)
    })
}

/// Sends `PlacementChanged` when the placement differs from the last one sent.
pub fn placement_changed() {
    if SERVICE.with_borrow(Option::is_none) {
        return;
    }
    let placement = placement();
    SERVICE.with_borrow_mut(|service| {
        let Some(service) = service else { return };
        if service.sent.as_ref() == Some(&placement) {
            return;
        }
        if let Err(err) = service.connection.emit_signal(
            None,
            OBJECT_PATH,
            INTERFACE,
            "PlacementChanged",
            Some(&glib::Variant::tuple_from_iter([placement.clone()])),
        ) {
            glib::g_warning!("kukka", "GNOME Shell extension signal: {err}");
        }
        service.sent = Some(placement);
    });
}

/// The placement of the hotkey window now.
fn placement() -> glib::Variant {
    let config = with_ws(|ws| ws.config().hotkey.clone());
    let window = KukkaApplication::get()
        .and_then(|app| {
            let path = app.dbus_object_path()?;
            let id = gtk::prelude::ApplicationWindowExt::id(&app.quick_window()?);
            Some(format!("{path}/window/{id}"))
        })
        .unwrap_or_default();
    placement_variant(&config, &window, quick::lengths_now())
}

/// The `a{sv}` of `GetPlacement` and `PlacementChanged`: `window` is the GTK object path of
/// the hotkey window (empty when there is none); `height` and `width` are `a{sv}` with
/// `share` (`d`, of the work area) or `pixels` (`d`, logical pixels of the rows or columns).
fn placement_variant(
    config: &HotkeyConfig,
    window: &str,
    (height, width): Lengths,
) -> glib::Variant {
    let length = |length| {
        let dict = glib::VariantDict::new(None);
        match length {
            Length::Share(share) => dict.insert("share", share),
            Length::Pixels(pixels) => dict.insert("pixels", pixels),
        }
        dict.end()
    };
    let dict = glib::VariantDict::new(None);
    dict.insert("window", window);
    dict.insert("position", config.position.as_str());
    dict.insert("screen", config.screen.as_str());
    dict.insert_value("height", &length(height));
    dict.insert_value("width", &length(width));
    dict.insert("animation_ms", config.animation_ms);
    dict.insert("all_workspaces", config.all_workspaces);
    dict.end()
}

// ---- The extension on the host -------------------------------------------------------

/// Whether the installed files are the ones of this kukka.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Files {
    Missing,
    Same,
    Different,
}

/// What GNOME Shell says about the extension (`gnome-extensions info`, `State:`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loaded {
    /// The running GNOME Shell does not know it: installed after the login.
    No,
    Active,
    Inactive,
    Error,
    OutOfDate,
    /// Another state (initialized, activating...).
    Other,
}

/// The state of the extension on the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    /// The major version of GNOME Shell.
    pub shell: Option<u32>,
    pub files: Files,
    /// In `org.gnome.shell enabled-extensions`.
    pub enabled: bool,
    /// `org.gnome.shell disable-user-extensions`: GNOME runs no extension of the user.
    pub all_off: bool,
    pub loaded: Loaded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Install,
    Update,
    TurnOn,
    Remove,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Action::Install => "Install",
            Action::Update => "Update",
            Action::TurnOn => "Turn On",
            Action::Remove => "Remove",
        }
    }
}

/// What the row says, and its button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowState {
    pub text: String,
    pub action: Option<Action>,
}

fn state(text: &str, action: Option<Action>) -> RowState {
    RowState {
        text: text.to_owned(),
        action,
    }
}

/// The row for the state on the host (or the error of its check) and the version of the
/// active extension.
pub fn row_state(report: Result<&Report, &str>, active: Option<u32>) -> RowState {
    let report = match report {
        Ok(report) => report,
        Err(err) => {
            return RowState {
                text: format!("Cannot check the extension: {err}"),
                action: Some(Action::Install),
            };
        }
    };
    if let Some(version) = active {
        return if version < VERSION || report.files == Files::Different {
            state(
                "An update of the extension is available.",
                Some(Action::Update),
            )
        } else {
            state("The extension places the window.", Some(Action::Remove))
        };
    }
    let supported = report.shell.is_some_and(|v| SHELL_VERSIONS.contains(&v));
    if !supported || report.loaded == Loaded::OutOfDate {
        return state("This GNOME version cannot use the extension.", None);
    }
    match (report.files, report.loaded) {
        (Files::Missing, _) => state(
            "GNOME chooses the place of this window. With the kukka extension for GNOME Shell, kukka puts it at the screen edge.",
            Some(Action::Install),
        ),
        (Files::Different, _) => state(
            "An update of the extension is available.",
            Some(Action::Update),
        ),
        _ if report.all_off => state(
            "GNOME has all extensions turned off. Turn them on in the Extensions app.",
            None,
        ),
        (_, Loaded::Error) => state(
            "GNOME reports an error in the extension. Install it again.",
            Some(Action::Install),
        ),
        _ if !report.enabled => state("The extension is turned off.", Some(Action::TurnOn)),
        (_, Loaded::Inactive) => state("The extension is turned off.", Some(Action::TurnOn)),
        _ => state(
            "Log out and log in again to start the extension.",
            Some(Action::Remove),
        ),
    }
}

/// One change of the extension at a time: each one reads and writes GNOME's list.
static CHANGE_LOCK: Mutex<()> = Mutex::new(());

/// The extension directory on the host, as GNOME Shell finds it.
const DIRECTORY: &str =
    r#"dir="${XDG_DATA_HOME:-$HOME/.local/share}/gnome-shell/extensions/$1"; shift"#;

/// Runs a shell script on the host; its standard output.
fn host_script(script: &str, args: &[&str]) -> Result<String, String> {
    let script = format!("{DIRECTORY}\n{script}");
    let mut all = vec!["-c", script.as_str(), "sh", UUID];
    all.extend_from_slice(args);
    output(gnome_keys::host_program("sh", &all))
}

fn output(mut command: std::process::Command) -> Result<String, String> {
    let output = command
        .stdin(Stdio::null())
        .output()
        .map_err(|err| err.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The installed files as `--- name` and the content, as [`host_files`] prints them.
fn bundled_files() -> String {
    FILES
        .iter()
        .map(|(name, content)| format!("--- {name}\n{content}"))
        .collect()
}

/// Reads the installed files on the host; `absent` when the directory is missing.
fn host_files() -> Result<String, String> {
    let names: Vec<&str> = FILES.iter().map(|(name, _)| *name).collect();
    host_script(
        r#"[ -d "$dir" ] || { echo absent; exit 0; }
for f do echo "--- $f"; cat "$dir/$f" 2>/dev/null || true; done"#,
        &names,
    )
}

fn files_state(installed: &str) -> Files {
    if installed.trim() == "absent" {
        Files::Missing
    } else if installed == bundled_files() {
        Files::Same
    } else {
        Files::Different
    }
}

/// The major version in `gnome-shell --version` ("GNOME Shell 46.0").
fn shell_major(output: &str) -> Option<u32> {
    output
        .split_whitespace()
        .last()?
        .split('.')
        .next()?
        .parse()
        .ok()
}

/// The `State:` of `gnome-extensions info`; `None` output: GNOME Shell does not know it.
fn loaded_state(info: Option<&str>) -> Loaded {
    let Some(info) = info else {
        return Loaded::No;
    };
    let state = info
        .lines()
        .find_map(|line| line.trim().strip_prefix("State:"))
        .map(str::trim);
    match state {
        Some("ACTIVE" | "ENABLED") => Loaded::Active,
        Some("INACTIVE" | "DISABLED") => Loaded::Inactive,
        Some("ERROR") => Loaded::Error,
        Some("OUT OF DATE") => Loaded::OutOfDate,
        Some(_) => Loaded::Other,
        None => Loaded::No,
    }
}

fn shell_list(key: &str) -> Result<Vec<String>, String> {
    let output = gnome_keys::run(&["get", "org.gnome.shell", key])?;
    gnome_keys::parse_strv(&output).ok_or_else(|| format!("{key} is not a list"))
}

/// The state of the extension on the host. Blocks: call it through `gio::spawn_blocking`.
pub fn report() -> Result<Report, String> {
    let shell = output(gnome_keys::host_program("gnome-shell", &["--version"]))
        .ok()
        .as_deref()
        .and_then(shell_major);
    let files = files_state(&host_files()?);
    let enabled = shell_list("enabled-extensions")?.iter().any(|u| u == UUID);
    let all_off =
        gnome_keys::run(&["get", "org.gnome.shell", "disable-user-extensions"])?.trim() == "true";
    let info = output(gnome_keys::host_program(
        "gnome-extensions",
        &["info", UUID],
    ))
    .ok();
    Ok(Report {
        shell,
        files,
        enabled,
        all_off,
        loaded: loaded_state(info.as_deref()),
    })
}

/// Adds or removes the extension in GNOME's list of turned on extensions.
fn set_enabled(on: bool) -> Result<(), String> {
    let mut enabled = shell_list("enabled-extensions")?;
    let mut disabled = shell_list("disabled-extensions")?;
    enabled.retain(|u| u != UUID);
    disabled.retain(|u| u != UUID);
    if on {
        enabled.push(UUID.to_owned());
    }
    for (key, list) in [
        ("disabled-extensions", disabled),
        ("enabled-extensions", enabled),
    ] {
        let value = list.to_variant().print(true).to_string();
        gnome_keys::run(&["set", "org.gnome.shell", key, &value])?;
    }
    Ok(())
}

/// Does `action` on the host. Blocks: call it through `gio::spawn_blocking`.
pub fn perform(action: Action) -> Result<(), String> {
    let _one = CHANGE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    match action {
        Action::Install | Action::Update => {
            let mut args = Vec::new();
            for (name, content) in FILES {
                args.extend([*name, *content]);
            }
            host_script(
                r#"set -e
mkdir -p "$dir"
while [ $# -ge 2 ]; do printf '%s' "$2" > "$dir/$1.new"; mv "$dir/$1.new" "$dir/$1"; shift 2; done"#,
                &args,
            )?;
            set_enabled(true)
        }
        Action::TurnOn => set_enabled(true),
        Action::Remove => {
            set_enabled(false)?;
            host_script(r#"rm -rf -- "$dir""#, &[]).map(drop)
        }
    }
}

// ---- The row of Preferences > Hotkey Window --------------------------------------------

/// The row of the extension and the action of its button.
struct ExtensionRow {
    row: adw::ActionRow,
    button: gtk::Button,
    action: Cell<Option<Action>>,
}

/// The group with the row of the extension, on the desktop that uses it. It shows while
/// the hotkey window is enabled (the Status row says "Active").
pub fn group(app: &KukkaApplication) -> Option<adw::PreferencesGroup> {
    if SERVICE.with_borrow(Option::is_none) {
        return None;
    }
    let shown = Rc::new(ExtensionRow {
        row: adw::ActionRow::builder()
            .title("GNOME Shell Extension")
            .use_markup(false)
            .build(),
        button: gtk::Button::builder()
            .valign(gtk::Align::Center)
            .visible(false)
            .build(),
        action: Cell::new(None),
    });
    shown.row.add_suffix(&shown.button);
    let group = adw::PreferencesGroup::new();
    group.add(&shown.row);
    // The button keeps the row state; GTK drops the handler with the button.
    let state = shown.clone();
    shown.button.connect_clicked(move |_| run(&state));
    let update = |group: &adw::PreferencesGroup, status: &str, shown: &Rc<ExtensionRow>| {
        let on = hotkey::is_active(status);
        group.set_visible(on);
        if on {
            refresh(shown);
        }
    };
    update(&group, &app.hotkey_status(), &shown);
    let weak = Rc::downgrade(&shown);
    app.connect_hotkey_status_notify(glib::clone!(
        #[weak]
        group,
        move |app| {
            if let Some(shown) = weak.upgrade() {
                update(&group, &app.hotkey_status(), &shown);
            }
        }
    ));
    let weak = (group.downgrade(), Rc::downgrade(&shown));
    connect_changed(move || {
        if let (Some(group), Some(shown)) = (weak.0.upgrade(), weak.1.upgrade())
            && group.is_visible()
        {
            refresh(&shown);
        }
    });
    Some(group)
}

/// Does the action of the button on a worker thread, then checks again.
fn run(shown: &Rc<ExtensionRow>) {
    let Some(action) = shown.action.get() else {
        return;
    };
    shown.button.set_sensitive(false);
    shown.row.set_subtitle("Working...");
    let shown = shown.clone();
    glib::spawn_future_local(async move {
        let done = gio::spawn_blocking(move || perform(action))
            .await
            .unwrap_or_else(|_| Err("the worker thread failed".to_owned()));
        shown.button.set_sensitive(true);
        match done {
            Ok(()) => refresh(&shown),
            Err(err) => shown
                .row
                .set_subtitle(&format!("Cannot change the extension: {err}")),
        }
    });
}

/// Checks the extension on the host and shows the result.
fn refresh(shown: &Rc<ExtensionRow>) {
    let shown = shown.clone();
    glib::spawn_future_local(async move {
        let report = gio::spawn_blocking(report)
            .await
            .unwrap_or_else(|_| Err("the worker thread failed".to_owned()));
        let state = row_state(report.as_ref().map_err(String::as_str), active());
        shown.row.set_subtitle(&state.text);
        shown.action.set(state.action);
        match state.action {
            Some(action) => {
                shown.button.set_label(action.label());
                shown.button.set_visible(true);
            }
            None => shown.button.set_visible(false),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(files: Files, enabled: bool, loaded: Loaded) -> Report {
        Report {
            shell: Some(46),
            files,
            enabled,
            all_off: false,
            loaded,
        }
    }

    #[test]
    fn rows_for_each_state() {
        let row = |r: &Report, active| row_state(Ok(r), active);
        let not_installed = row(&report(Files::Missing, false, Loaded::No), None);
        assert_eq!(not_installed.action, Some(Action::Install));
        assert!(not_installed.text.starts_with("GNOME chooses the place"));
        // Installed after the login: GNOME Shell loads it at the next login.
        let waiting = row(&report(Files::Same, true, Loaded::No), None);
        assert_eq!(
            waiting,
            state(
                "Log out and log in again to start the extension.",
                Some(Action::Remove)
            )
        );
        let off = row(&report(Files::Same, false, Loaded::Inactive), None);
        assert_eq!(off.action, Some(Action::TurnOn));
        let active = row(&report(Files::Same, true, Loaded::Active), Some(VERSION));
        assert_eq!(
            active,
            state("The extension places the window.", Some(Action::Remove))
        );
        let old = row(
            &report(Files::Same, true, Loaded::Active),
            Some(VERSION - 1),
        );
        assert_eq!(old.action, Some(Action::Update));
        let changed_files = row(&report(Files::Different, true, Loaded::No), None);
        assert_eq!(changed_files.action, Some(Action::Update));
        let error = row(&report(Files::Same, true, Loaded::Error), None);
        assert_eq!(error.action, Some(Action::Install));
        let unsupported = Report {
            shell: Some(45),
            ..report(Files::Missing, false, Loaded::No)
        };
        assert_eq!(row(&unsupported, None).action, None);
        let all_off = Report {
            all_off: true,
            ..report(Files::Same, true, Loaded::Inactive)
        };
        assert_eq!(row(&all_off, None).action, None);
        let failed = row_state(Err("no gsettings"), None);
        assert_eq!(failed.action, Some(Action::Install));
        assert!(failed.text.contains("no gsettings"));
    }

    #[test]
    fn host_output() {
        assert_eq!(shell_major("GNOME Shell 46.0\n"), Some(46));
        assert_eq!(shell_major("GNOME Shell 50.6"), Some(50));
        assert_eq!(shell_major(""), None);
        assert_eq!(loaded_state(None), Loaded::No);
        let info = "hotkey-window@kukka.dev\n  Name: kukka Hotkey Window\n  State: ACTIVE\n";
        assert_eq!(loaded_state(Some(info)), Loaded::Active);
        assert_eq!(
            loaded_state(Some("  State: OUT OF DATE\n")),
            Loaded::OutOfDate
        );
        assert_eq!(files_state("absent\n"), Files::Missing);
        assert_eq!(files_state(&bundled_files()), Files::Same);
        assert_eq!(files_state("--- metadata.json\n{}"), Files::Different);
    }

    #[test]
    fn placement_content() {
        let config = HotkeyConfig::default();
        let lengths = (Length::Share(0.4), Length::Pixels(1286.0));
        let placement = placement_variant(&config, "/dev/kukka/Kukka/window/2", lengths);
        let dict = glib::VariantDict::new(Some(&placement));
        let get = |key: &str| dict.lookup_value(key, None).expect(key);
        assert_eq!(
            get("window").get::<String>().unwrap(),
            "/dev/kukka/Kukka/window/2"
        );
        assert_eq!(get("position").get::<String>().unwrap(), "top");
        assert_eq!(get("screen").get::<String>().unwrap(), "pointer");
        let length = |key: &str, kind: &str| {
            glib::VariantDict::new(Some(&get(key)))
                .lookup::<f64>(kind)
                .unwrap()
        };
        assert_eq!(length("height", "share"), Some(0.4));
        assert_eq!(length("width", "pixels"), Some(1286.0));
        assert_eq!(length("width", "share"), None);
        assert_eq!(get("height").type_().as_str(), "a{sv}");
        assert_eq!(get("animation_ms").get::<u32>().unwrap(), 150);
        assert!(get("all_workspaces").get::<bool>().unwrap());
        assert_eq!(placement.type_().as_str(), "a{sv}");
    }

    /// The constants here and in the extension's files agree.
    #[test]
    fn same_versions_as_the_extension() {
        let script = FILES[1].1;
        assert!(script.contains(&format!("const CONTRACT = {CONTRACT};")));
        assert!(script.contains(&format!("const VERSION = {VERSION};")));
        assert!(script.contains(&format!("const BUS_NAME = '{}';", crate::APP_ID)));
        assert!(script.contains(&format!("const OBJECT_PATH = '{OBJECT_PATH}';")));
        assert!(script.contains(&format!("const INTERFACE = '{INTERFACE}';")));
        let metadata = FILES[0].1;
        assert!(metadata.contains(&format!("\"uuid\": \"{UUID}\"")));
        let versions: Vec<String> = SHELL_VERSIONS.iter().map(|v| format!("\"{v}\"")).collect();
        assert!(
            metadata.contains(&format!("\"shell-version\": [{}]", versions.join(", "))),
            "{metadata}"
        );
    }
}
